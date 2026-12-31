//! The download list: what to fetch, how many at once, and what survives a restart.

pub mod browser;
mod kind;
mod message;
mod safety;
mod session;
mod store;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use downriver_engine::reqwest::{Url, header::HeaderMap};
use downriver_engine::{self as engine, Connection, Options, Outcome, Progress, Request, Segment};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use browser::{Offer, Video};
use engine::stream;
pub use engine::stream::{Choice, Quality};
pub use kind::{Category, Risk};
pub use safety::Safety;
use safety::Verdict;
pub use session::{Cookie, Session};
use store::Saved;

/// Speed is averaged over this long, so the number is steady enough to read.
const SPEED_WINDOW: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: u64,
    pub url: String,
    pub filename: String,
    pub dir: PathBuf,
    pub status: Status,
    pub error: Option<String>,
    pub total: Option<u64>,
    pub downloaded: u64,
    /// Unknown until the server has answered.
    #[serde(default)]
    pub resumable: Option<bool>,
    /// Empty while a finished file is still being checked.
    #[serde(default)]
    pub safety: Option<Safety>,
    /// Set for videos that arrive as a playlist of pieces. Their size is an estimate until
    /// they finish.
    #[serde(default)]
    pub quality: Option<Quality>,
    /// Milliseconds since 1970.
    pub added_at: u64,
}

impl Item {
    pub fn path(&self) -> PathBuf {
        self.dir.join(&self.filename)
    }
}

/// Figures that only exist while a download runs.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    pub speed: u64,
    pub connections: Vec<Connection>,
    pub segments: Vec<Segment>,
    /// A video's pieces are being made into one file.
    pub combining: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct View {
    #[serde(flatten)]
    pub item: Item,
    #[serde(flatten)]
    pub live: Live,
    pub risk: Option<Risk>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub download_dir: PathBuf,
    pub connections: usize,
    pub max_active: usize,
    /// Keep downloading in the tray after the window closes.
    #[serde(default = "on")]
    pub close_to_tray: bool,
    /// Suggest the browser extension until it connects or the person declines.
    #[serde(default = "on")]
    pub extension_tip: bool,
    /// Give each category its own folder.
    #[serde(default = "on")]
    pub sort_by_type: bool,
    /// Folders chosen for a category instead of the usual one.
    #[serde(default)]
    pub folders: HashMap<Category, PathBuf>,
    /// Ask where to save downloads that come from the browser.
    #[serde(default = "on")]
    pub ask_from_browser: bool,
    /// Open a window for each download that comes from the browser.
    #[serde(default = "on")]
    pub show_details: bool,
    /// Ask GitHub once a day whether there is a new version.
    #[serde(default = "on")]
    pub check_for_updates: bool,
}

impl Settings {
    pub fn folder(&self, category: Category) -> PathBuf {
        if !self.sort_by_type {
            return self.download_dir.clone();
        }
        match self.folders.get(&category) {
            Some(folder) => folder.clone(),
            None if category == Category::Other => self.download_dir.clone(),
            None => self.download_dir.join(category.name()),
        }
    }
}

fn on() -> bool {
    true
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inspection {
    pub filename: String,
    pub total: Option<u64>,
    pub resumable: bool,
    pub category: Category,
    /// For videos that arrive as a playlist, best first.
    pub qualities: Vec<Choice>,
}

/// A browser download waiting for someone to say where it should go.
struct Pending {
    url: Url,
    filename: String,
    total: Option<u64>,
    resumable: bool,
    session: Session,
    qualities: Vec<Choice>,
}

/// What the save window shows.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub risk: Option<Risk>,
    /// Sent over plain HTTP, from another computer.
    pub unencrypted: bool,
    pub url: String,
    pub filename: String,
    pub total: Option<u64>,
    pub resumable: bool,
    pub category: Category,
    pub qualities: Vec<Choice>,
}

/// The answer from the save window.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub filename: String,
    pub dir: PathBuf,
    /// Use this folder for the category from now on.
    pub remember: Option<Category>,
    /// Otherwise it waits in the list.
    pub start: bool,
    /// One of the qualities on offer, if any.
    #[serde(default)]
    pub quality: Option<Quality>,
}

/// A download taken from the browser.
pub struct Accepted {
    pub id: u64,
    pub filename: String,
    /// Whether to open a window for it.
    pub window: bool,
}

/// More open questions than this means a page is misbehaving; the browser keeps the rest.
const MAX_PENDING: usize = 10;

struct Running {
    cancel: CancellationToken,
    finished: CancellationToken,
    live: Live,
}

struct State {
    saved: Saved,
    running: HashMap<u64, Running>,
    pending: HashMap<u64, Pending>,
    closing: bool,
}

impl State {
    fn item(&mut self, id: u64) -> Result<&mut Item, String> {
        let found = self.saved.items.iter_mut().find(|i| i.id == id);
        found.ok_or_else(|| "This download is no longer in the list.".into())
    }
}

pub struct Manager {
    state: Mutex<State>,
    list_file: PathBuf,
    changed: watch::Sender<()>,
}

impl Manager {
    /// Loads the saved list. Nothing starts on its own: unfinished downloads come back paused.
    pub fn open(data_dir: &Path, default_download_dir: PathBuf) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(data_dir)?;
        let list_file = data_dir.join("downloads.json");
        let mut saved =
            store::load(&list_file)?.unwrap_or_else(|| Saved::new(default_download_dir));
        for item in &mut saved.items {
            if matches!(item.status, Status::Queued | Status::Downloading) {
                item.status = Status::Paused;
            }
            if item.status == Status::Completed {
                // The check was cut short, or the file is older than this feature.
                item.safety.get_or_insert(Safety::NotChecked);
            } else {
                item.downloaded = engine::saved_bytes(&item.path()).unwrap_or(0);
            }
        }
        Ok(Arc::new(Self {
            state: Mutex::new(State {
                saved,
                running: HashMap::new(),
                pending: HashMap::new(),
                closing: false,
            }),
            list_file,
            changed: watch::Sender::new(()),
        }))
    }

    /// Fires whenever [`Manager::list`] would return something new.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn list(&self) -> Vec<View> {
        let state = self.lock();
        let live = |id| {
            state
                .running
                .get(&id)
                .map(|r| r.live.clone())
                .unwrap_or_default()
        };
        state
            .saved
            .items
            .iter()
            .map(|i| View {
                item: i.clone(),
                live: live(i.id),
                risk: Risk::of(&i.filename),
            })
            .collect()
    }

    pub fn settings(&self) -> Settings {
        self.lock().saved.settings.clone()
    }

    /// Applies to downloads that start from now on.
    pub fn set_settings(self: &Arc<Self>, settings: Settings) -> Result<(), String> {
        let mut folders = settings.folders.values();
        if !settings.download_dir.is_absolute() || !folders.all(|f| f.is_absolute()) {
            return Err("Choose a full folder path.".into());
        }
        if !(1..=32).contains(&settings.connections) {
            return Err("Connections per download must be between 1 and 32.".into());
        }
        if !(1..=10).contains(&settings.max_active) {
            return Err("Downloads at once must be between 1 and 10.".into());
        }
        let mut state = self.lock();
        state.saved.settings = settings;
        self.commit(state)
    }

    /// Whether the browser extension has ever been in touch.
    pub fn extension_seen(&self) -> bool {
        self.lock().saved.extension_seen
    }

    fn note_extension(self: &Arc<Self>) {
        let mut state = self.lock();
        if !state.saved.extension_seen {
            state.saved.extension_seen = true;
            if let Err(e) = self.commit(state) {
                eprintln!("{e}");
            }
        }
    }

    pub async fn inspect(&self, url: &str) -> Result<Inspection, String> {
        let url = parse_url(url)?;
        let look = async {
            let client = engine::client(&Options::default())?;
            let remote = engine::probe(&client, &url, &HeaderMap::new()).await?;
            let playlist = stream::is_playlist(&url, remote.content_type.as_deref());
            let qualities = match playlist {
                true => stream::look(&client, &url, &HeaderMap::new()).await?,
                false => Vec::new(),
            };
            Ok((remote, qualities))
        };
        let (remote, qualities) = look
            .await
            .map_err(|e: engine::Error| message::describe(&e))?;
        if !qualities.is_empty() {
            return Ok(Inspection {
                filename: video_name(&remote.filename),
                total: None,
                resumable: true,
                category: Category::Video,
                qualities,
            });
        }
        Ok(Inspection {
            category: Category::of(&remote.filename),
            filename: remote.filename,
            total: remote.total,
            resumable: remote.ranges,
            qualities,
        })
    }

    pub fn add(
        self: &Arc<Self>,
        url: &str,
        filename: &str,
        dir: Option<PathBuf>,
        total: Option<u64>,
        quality: Option<Quality>,
    ) -> Result<u64, String> {
        let url = parse_url(url)?;
        let filename = engine::sanitize_filename(filename);
        let mut state = self.lock();
        let dir = dir.unwrap_or_else(|| state.saved.settings.folder(Category::of(&filename)));
        if !dir.is_absolute() {
            return Err("Choose a full folder path.".into());
        }
        let id = state.saved.next_id;
        state.saved.next_id += 1;
        let download = Pending {
            url,
            filename,
            total,
            resumable: false,
            session: Session::default(),
            qualities: Vec::new(),
        };
        push(&mut state, id, download, quality, &dir, Status::Queued);
        self.commit(state)?;
        Ok(id)
    }

    /// Takes over a download from the browser. This first checks
    /// that the server gives us the same file: some links work only once, or only for the
    /// browser, and then the browser had better keep the download.
    pub async fn accept(self: &Arc<Self>, offer: Offer) -> Result<Accepted, String> {
        let client = engine::client_with_cookies(&Options::default(), offer.session.jar())
            .map_err(|e| message::describe(&e))?;
        let headers = offer.session.headers();
        let mut problem = String::new();
        // The original link survives longer than the address it redirects to, so try it first.
        let mut links = vec![offer.url.as_str()];
        links.extend(offer.final_url.as_deref().filter(|u| *u != offer.url));
        for link in links {
            let url = parse_url(link)?;
            let look = tokio::time::timeout(
                Duration::from_secs(6),
                engine::probe(&client, &url, &headers),
            );
            match look.await {
                Err(_) => problem = "The server took too long to answer.".into(),
                Ok(Err(e)) => problem = message::describe(&e),
                Ok(Ok(remote)) if !matches_offer(&remote, &offer) => {
                    problem =
                        "The server sent something other than the file. It may need a sign-in."
                            .into();
                }
                Ok(Ok(remote)) => {
                    let name = offer.filename.as_deref().unwrap_or(&remote.filename);
                    let filename = engine::sanitize_filename(name);
                    return self.take(Pending {
                        url,
                        filename,
                        total: remote.total,
                        resumable: remote.ranges,
                        session: offer.session,
                        qualities: Vec::new(),
                    });
                }
            }
        }
        Err(problem)
    }

    /// Takes a video the extension found on a page. Unlike a file, the browser can't save it
    /// instead, so this explains what is wrong.
    pub async fn accept_video(self: &Arc<Self>, video: Video) -> Result<Accepted, String> {
        let url = parse_url(&video.url)?;
        let options = Options {
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(10),
            ..Options::default()
        };
        let look = async {
            let client = engine::client_with_cookies(&options, video.session.jar())?;
            stream::look(&client, &url, &video.session.page_headers(&url)).await
        };
        let qualities = tokio::time::timeout(Duration::from_secs(25), look)
            .await
            .map_err(|_| "The server took too long to answer.".to_string())?
            .map_err(|e| message::describe(&e))?;
        self.take(Pending {
            filename: video_name(&video.title),
            url,
            total: None,
            resumable: true,
            session: video.session,
            qualities,
        })
    }

    /// Asks where to save the download, or starts it right away if asking is turned off.
    fn take(self: &Arc<Self>, download: Pending) -> Result<Accepted, String> {
        let mut state = self.lock();
        let filename = download.filename.clone();
        if state.saved.settings.ask_from_browser {
            if state.pending.len() >= MAX_PENDING {
                return Err("Too many downloads are waiting for an answer.".into());
            }
            let id = state.saved.next_id;
            state.saved.next_id += 1;
            state.pending.insert(id, download);
            return Ok(Accepted {
                id,
                filename,
                window: true,
            });
        }
        let dir = state.saved.settings.folder(Category::of(&filename));
        let window = state.saved.settings.show_details;
        let id = state.saved.next_id;
        state.saved.next_id += 1;
        let quality = download.qualities.first().map(|c| c.quality);
        let filename = push(&mut state, id, download, quality, &dir, Status::Queued);
        self.commit(state)?;
        Ok(Accepted {
            id,
            filename,
            window,
        })
    }

    pub fn question(&self, id: u64) -> Option<Question> {
        let state = self.lock();
        let p = state.pending.get(&id)?;
        let local = matches!(p.url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        Some(Question {
            risk: Risk::of(&p.filename),
            unencrypted: p.url.scheme() == "http" && !local,
            url: p.url.to_string(),
            filename: p.filename.clone(),
            total: p.total,
            resumable: p.resumable,
            category: Category::of(&p.filename),
            qualities: p.qualities.clone(),
        })
    }

    pub fn answer(self: &Arc<Self>, id: u64, answer: Answer) -> Result<(), String> {
        if !answer.dir.is_absolute() {
            return Err("Choose a full folder path.".into());
        }
        let mut state = self.lock();
        let Some(mut download) = state.pending.remove(&id) else {
            return Err("This download is no longer waiting.".into());
        };
        download.filename = engine::sanitize_filename(&answer.filename);
        if let Some(category) = answer.remember {
            state
                .saved
                .settings
                .folders
                .insert(category, answer.dir.clone());
        }
        let status = if answer.start {
            Status::Queued
        } else {
            Status::Paused
        };
        let best = download.qualities.first().map(|c| c.quality);
        let quality = best.map(|best| answer.quality.unwrap_or(best));
        push(&mut state, id, download, quality, &answer.dir, status);
        self.commit(state)
    }

    /// Forgets a question nobody answered. Does nothing if it was answered.
    pub fn dismiss(&self, id: u64) {
        self.lock().pending.remove(&id);
    }

    pub fn pause(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let mut state = self.lock();
        pause_in(&mut state, id)?;
        self.commit(state)
    }

    pub fn resume(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let mut state = self.lock();
        resume_in(&mut state, id)?;
        self.commit(state)
    }

    pub fn pause_all(self: &Arc<Self>) -> Result<(), String> {
        let mut state = self.lock();
        for id in ids(&state) {
            pause_in(&mut state, id)?;
        }
        self.commit(state)
    }

    pub fn resume_all(self: &Arc<Self>) -> Result<(), String> {
        let mut state = self.lock();
        for id in ids(&state) {
            resume_in(&mut state, id)?;
        }
        self.commit(state)
    }

    /// Takes a download off the list. Finished files stay on disk; unfinished data is deleted.
    pub async fn remove(self: &Arc<Self>, id: u64) -> Result<(), String> {
        loop {
            let finished = {
                let mut state = self.lock();
                pause_in(&mut state, id)?;
                let Some(running) = state.running.get(&id) else {
                    let item = state.item(id)?.clone();
                    if item.status != Status::Completed {
                        engine::discard_partial(&item.path())
                            .map_err(|e| format!("Couldn't delete the partial file: {e}"))?;
                    }
                    state.saved.items.retain(|i| i.id != id);
                    state.saved.sessions.remove(&id);
                    return self.commit(state);
                };
                running.finished.clone()
            };
            finished.cancelled().await;
        }
    }

    /// The finished file, if it is still where it was saved.
    pub fn finished_file(&self, id: u64) -> Result<PathBuf, String> {
        let mut state = self.lock();
        let item = state.item(id)?;
        let path = item.path();
        if item.status == Status::Completed && item.safety.is_none() {
            Err("This file is still being checked for threats.".into())
        } else if item.status == Status::Completed && path.is_file() {
            Ok(path)
        } else {
            Err(format!("{} was moved or deleted.", item.filename))
        }
    }

    /// Pauses everything and waits for the data to reach the disk.
    pub async fn shutdown(self: &Arc<Self>) {
        let waiting: Vec<_> = {
            let mut state = self.lock();
            state.closing = true;
            for id in ids(&state) {
                let _ = pause_in(&mut state, id);
            }
            state.running.values().map(|r| r.finished.clone()).collect()
        };
        for finished in waiting {
            finished.cancelled().await;
        }
        let _ = self.commit(self.lock());
    }

    /// Undoes [`Manager::shutdown`], when the app stays open after all. Downloads stay paused.
    pub fn reopen(&self) {
        self.lock().closing = false;
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Starts whatever the limit allows, saves the list and tells the listeners.
    fn commit(self: &Arc<Self>, mut state: MutexGuard<'_, State>) -> Result<(), String> {
        while !state.closing && state.running.len() < state.saved.settings.max_active {
            // A download paused and resumed quickly may still be stopping; it waits its turn.
            let State { saved, running, .. } = &mut *state;
            let ready = |i: &&mut Item| i.status == Status::Queued && !running.contains_key(&i.id);
            let Some(item) = saved.items.iter_mut().find(ready) else {
                break;
            };
            item.status = Status::Downloading;
            let item = item.clone();
            let session = saved
                .sessions
                .get(&item.id)
                .and_then(|s| Session::unseal(s));
            let options = Options {
                connections: state.saved.settings.connections,
                ..Options::default()
            };
            let (cancel, finished) = (CancellationToken::new(), CancellationToken::new());
            let running = Running {
                cancel: cancel.clone(),
                finished: finished.clone(),
                live: Live::default(),
            };
            state.running.insert(item.id, running);
            let manager = self.clone();
            tokio::spawn(async move {
                manager
                    .run(item, session.unwrap_or_default(), options, cancel)
                    .await;
                finished.cancel();
            });
        }
        let result = store::save(&self.list_file, &state.saved);
        drop(state);
        self.changed.send_replace(());
        result.map_err(|e| format!("Couldn't save the download list: {e}"))
    }

    async fn run(
        self: &Arc<Self>,
        item: Item,
        session: Session,
        options: Options,
        cancel: CancellationToken,
    ) {
        let id = item.id;
        let (tx, rx) = watch::channel(Progress::default());
        let work = async {
            let url: Url = item.url.parse().expect("checked when it was added");
            let client = engine::client_with_cookies(&options, session.jar())?;
            if let Some(quality) = item.quality {
                let request = stream::Request {
                    headers: session.page_headers(&url),
                    url,
                    dest: item.path(),
                    quality,
                };
                return stream::download(&client, &request, &options, cancel, &tx).await;
            }
            let request = Request {
                url,
                dest: item.path(),
                headers: session.headers(),
                sha256: None,
            };
            engine::download(&client, &request, &options, cancel, &tx).await
        };
        tokio::pin!(work);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        let mut samples = VecDeque::new();
        let result = loop {
            tokio::select! {
                result = &mut work => break result,
                _ = tick.tick() => {
                    let progress = rx.borrow().clone();
                    self.record(id, progress, &mut samples);
                }
            }
        };
        let progress = rx.borrow().clone();
        self.record(id, progress, &mut samples);

        let mut state = self.lock();
        state.running.remove(&id);
        if matches!(result, Ok(Outcome::Completed(_))) {
            state.saved.sessions.remove(&id);
        }
        if let Ok(item) = state.item(id) {
            match result {
                Ok(Outcome::Completed(path)) => {
                    let (manager, file) = (self.clone(), path.clone());
                    tokio::spawn(async move { manager.check(id, file).await });
                    item.safety = None;
                    item.status = Status::Completed;
                    item.error = None;
                    // Combining a video changes its size.
                    if let Ok(file) = std::fs::metadata(&path) {
                        item.downloaded = file.len();
                    }
                    item.total = Some(item.downloaded);
                    if let Some(name) = path.file_name() {
                        item.filename = name.to_string_lossy().into_owned();
                    }
                }
                // Pausing already set the status, and it may have been resumed since.
                Ok(Outcome::Paused) => {}
                Err(e) => {
                    item.status = Status::Failed;
                    item.error = Some(message::describe(&e));
                }
            }
        }
        if let Err(e) = self.commit(state) {
            eprintln!("{e}");
        }
    }

    /// Has the antivirus look at a finished file. The list already shows it as complete, but
    /// it can't be opened from there until this is done.
    async fn check(self: &Arc<Self>, id: u64, path: PathBuf) {
        let file = path.clone();
        let verdict = tokio::task::spawn_blocking(move || safety::check(&file)).await;
        let mut state = self.lock();
        let Ok(item) = state.item(id) else { return };
        match verdict {
            Ok(Verdict::Allowed(safety)) => item.safety = Some(safety),
            Ok(Verdict::Blocked) => {
                let _ = std::fs::remove_file(&path);
                item.status = Status::Failed;
                item.downloaded = 0;
                item.error =
                    Some("Your antivirus or Windows blocked this file, so it was deleted.".into());
            }
            Err(_) => item.safety = Some(Safety::NotChecked),
        }
        if let Err(e) = self.commit(state) {
            eprintln!("{e}");
        }
    }

    fn record(&self, id: u64, progress: Progress, samples: &mut VecDeque<(Instant, u64)>) {
        // Until the server answers there is nothing to show; keep the figures from last time.
        if progress.total.is_none() && progress.downloaded == 0 {
            return;
        }
        let now = Instant::now();
        samples.push_back((now, progress.downloaded));
        while samples.len() > 2 && now - samples[0].0 > SPEED_WINDOW {
            samples.pop_front();
        }
        let elapsed = (now - samples[0].0).as_secs_f64();
        let gained = progress.downloaded.saturating_sub(samples[0].1) as f64;
        let mut state = self.lock();
        if let Some(running) = state.running.get_mut(&id) {
            running.live = Live {
                speed: if elapsed > 0.0 {
                    (gained / elapsed) as u64
                } else {
                    0
                },
                connections: progress.connections,
                segments: progress.segments,
                combining: progress.combining,
            };
        }
        if let Ok(item) = state.item(id) {
            item.downloaded = progress.downloaded;
            item.total = progress.total;
            item.resumable = Some(progress.resumable);
        }
        drop(state);
        self.changed.send_replace(());
    }
}

/// Puts a download on the list, under a name that is free, and returns that name.
fn push(
    state: &mut State,
    id: u64,
    download: Pending,
    quality: Option<Quality>,
    dir: &Path,
    status: Status,
) -> String {
    let Pending {
        url,
        filename,
        total,
        session,
        ..
    } = download;
    let filename = match quality {
        Some(_) => video_name(&filename),
        None => filename,
    };
    let filename = free_name(&state.saved.items, dir, &filename);
    let empty =
        session.cookies.is_empty() && session.referrer.is_none() && session.user_agent.is_none();
    if !empty && let Some(sealed) = session.seal() {
        state.saved.sessions.insert(id, sealed);
    }
    state.saved.items.push(Item {
        id,
        url: url.into(),
        filename: filename.clone(),
        dir: dir.to_path_buf(),
        status,
        error: None,
        total,
        downloaded: 0,
        resumable: None,
        safety: None,
        quality,
        added_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64),
    });
    filename
}

/// Videos are always saved as MP4, whatever the playlist or the person called them.
fn video_name(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let known = [".mp4", ".m3u8", ".mpd"]
        .iter()
        .find(|e| lower.ends_with(**e));
    let stem = &name[..name.len() - known.map_or(0, |e| e.len())];
    let stem = if stem.trim().is_empty() {
        "video"
    } else {
        stem
    };
    engine::sanitize_filename(&format!("{stem}.mp4"))
}

fn ids(state: &State) -> Vec<u64> {
    state.saved.items.iter().map(|i| i.id).collect()
}

fn pause_in(state: &mut State, id: u64) -> Result<(), String> {
    let item = state.item(id)?;
    if matches!(item.status, Status::Queued | Status::Downloading) {
        item.status = Status::Paused;
    }
    if let Some(running) = state.running.get(&id) {
        running.cancel.cancel();
    }
    Ok(())
}

fn resume_in(state: &mut State, id: u64) -> Result<(), String> {
    let item = state.item(id)?;
    if matches!(item.status, Status::Paused | Status::Failed) {
        item.status = Status::Queued;
        item.error = None;
    }
    Ok(())
}

/// Compares what the browser saw with what we got.
fn matches_offer(remote: &engine::RemoteFile, offer: &Offer) -> bool {
    match offer.size {
        Some(size) => remote.total == Some(size),
        // The extension never offers web pages, so one of those is an error or sign-in page.
        None => !remote
            .content_type
            .as_deref()
            .is_some_and(|t| t.starts_with("text/html")),
    }
}

fn parse_url(url: &str) -> Result<Url, String> {
    match url.trim().parse::<Url>() {
        Ok(url) if matches!(url.scheme(), "http" | "https") => Ok(url),
        _ => Err("Enter a link that starts with http:// or https://.".into()),
    }
}

/// Avoids files on disk and names other unfinished downloads will use.
fn free_name(items: &[Item], dir: &Path, name: &str) -> String {
    let taken = |name: &str| {
        let path = dir.join(name);
        let promised = |i: &Item| {
            i.status != Status::Completed
                && i.dir == dir
                && i.filename.to_lowercase() == name.to_lowercase()
        };
        path.exists() || engine::part_path(&path).exists() || items.iter().any(promised)
    };
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    let numbered = (1..).map(|n| format!("{stem} ({n}){ext}"));
    std::iter::once(name.to_string())
        .chain(numbered)
        .find(|n| !taken(n))
        .expect("endless names")
}
