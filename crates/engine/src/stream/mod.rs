//! Videos that websites send as a playlist of short pieces, in the HLS or DASH format.
//!
//! The pieces are appended to one file per track inside the folder `<dest>.downriver`, then
//! combined into one MP4. `stream.json` in that folder records how far it got.

mod adts;
mod dash;
mod hls;
mod mux;
mod ts;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::{Client, Url, header::HeaderMap};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::storage::{self, Segment};
use crate::{
    Connection, ConnectionState, Error, Options, Outcome, Progress, back_off, blocking, http,
};

const MAX_PLAYLIST: usize = 16 << 20;
pub(crate) const MAX_PIECES: usize = 100_000;
/// Pieces are held in memory until their turn to be written.
const MAX_PIECE: usize = 128 << 20;
/// Long files are fetched in pieces of this size.
const SLICE: u64 = 4 << 20;

/// Tells the qualities of a video apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    pub height: Option<u32>,
    /// Bits per second, sound included.
    pub bandwidth: u64,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Choice {
    #[serde(flatten)]
    pub quality: Quality,
    /// Roughly how large the file will be.
    pub size: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub url: Url,
    pub dest: PathBuf,
    pub headers: HeaderMap,
    pub quality: Quality,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Piece {
    pub url: Url,
    /// Only the bytes from start up to end.
    pub range: Option<(u64, u64)>,
    pub seconds: f64,
}

/// Picture, sound, or both. The pieces of one group form one continuous file.
#[derive(Clone, Debug)]
pub(crate) struct Track {
    pub groups: Vec<Vec<Piece>>,
}

impl Track {
    fn seconds(&self) -> f64 {
        self.groups.iter().flatten().map(|p| p.seconds).sum()
    }
}

/// How to get to the pieces.
pub(crate) enum Load {
    Playlist(Url),
    Ready(Track),
    /// One long file, and its length in seconds.
    File(Url, f64),
}

pub(crate) struct Variant {
    pub quality: Quality,
    pub codecs: String,
    pub video: Load,
    pub audio: Option<Load>,
}

pub(crate) enum Playlist {
    Choices(Vec<Variant>),
    Single(Track),
}

pub(crate) fn unsupported(why: &str) -> Error {
    Error::Unsupported(why.into())
}

/// Resolves an address from a playlist, which comes from the website and isn't trusted.
pub(crate) fn join(base: &Url, address: &str) -> Result<Url, Error> {
    let url = base.join(address).ok();
    let fine = |u: &Url| match u.scheme() {
        "https" => true,
        // Browsers refuse to mix unencrypted pieces into an encrypted page too.
        "http" => base.scheme() == "http",
        _ => false,
    };
    url.filter(fine)
        .ok_or_else(|| unsupported("This video uses an address Downriver won't open."))
}

/// Whether a link leads to a playlist rather than to a file.
pub fn is_playlist(url: &Url, content_type: Option<&str>) -> bool {
    let path = url.path().to_ascii_lowercase();
    let kind = content_type.unwrap_or_default().to_ascii_lowercase();
    path.ends_with(".m3u8")
        || path.ends_with(".mpd")
        || kind.contains("mpegurl")
        || kind.starts_with("application/dash+xml")
}

/// Lists the qualities, best first. Fails if the video can't be saved, for example because
/// it is protected or live.
pub async fn look(client: &Client, url: &Url, headers: &HeaderMap) -> Result<Vec<Choice>, Error> {
    let variants = open(client, url, headers).await?;
    let (video, _) = tracks(client, headers, &variants[0]).await?;
    let seconds = video.seconds();
    let choice = |v: &Variant| Choice {
        quality: v.quality,
        size: Some((v.quality.bandwidth as f64 / 8.0 * seconds) as u64).filter(|s| *s > 0),
    };
    Ok(variants.iter().map(choice).collect())
}

async fn open(client: &Client, url: &Url, headers: &HeaderMap) -> Result<Vec<Variant>, Error> {
    let (text, base) = http::get_text(client, url, headers, MAX_PLAYLIST).await?;
    let mut variants = if text
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
    {
        dash::parse(&text, &base)?
    } else {
        match hls::parse(&text, &base)? {
            Playlist::Choices(variants) => variants,
            Playlist::Single(track) => vec![Variant {
                quality: Quality {
                    height: None,
                    bandwidth: 0,
                },
                codecs: String::new(),
                video: Load::Ready(track),
                audio: None,
            }],
        }
    };
    // Playlists often include a version with sound only.
    if variants.iter().any(|v| v.quality.height.is_some()) {
        variants.retain(|v| v.quality.height.is_some());
    }
    // H.264 plays everywhere, so prefer it among versions of the same size.
    let rank = |v: &Variant| {
        let known = |names: &[&str]| names.iter().any(|n| v.codecs.contains(n));
        match () {
            _ if known(&["avc"]) => 2,
            _ if known(&["hvc", "hev"]) => 1,
            _ => 0,
        }
    };
    variants.sort_by_key(|v| std::cmp::Reverse((v.quality.height, rank(v), v.quality.bandwidth)));
    variants.dedup_by(|b, a| a.quality.height.is_some() && a.quality.height == b.quality.height);
    match variants.is_empty() {
        true => Err(unsupported("There is no video in this playlist.")),
        false => Ok(variants),
    }
}

async fn tracks(
    client: &Client,
    headers: &HeaderMap,
    variant: &Variant,
) -> Result<(Track, Option<Track>), Error> {
    let video = load(client, headers, &variant.video).await?;
    let audio = match &variant.audio {
        Some(audio) => Some(load(client, headers, audio).await?),
        None => None,
    };
    Ok((video, audio))
}

async fn load(client: &Client, headers: &HeaderMap, from: &Load) -> Result<Track, Error> {
    let track = match from {
        Load::Ready(track) => track.clone(),
        Load::Playlist(url) => {
            let (text, base) = http::get_text(client, url, headers, MAX_PLAYLIST).await?;
            hls::media(&text, &base)?
        }
        Load::File(url, seconds) => {
            let remote = http::probe(client, url, headers).await?;
            let total = remote.total.filter(|_| remote.ranges).ok_or_else(|| {
                unsupported(
                    "This video's server only sends it in one go, which Downriver can't use.",
                )
            })?;
            let slices = (0..total).step_by(SLICE as usize).map(|start| {
                let end = (start + SLICE).min(total);
                Piece {
                    url: url.clone(),
                    range: Some((start, end)),
                    seconds: seconds * (end - start) as f64 / total as f64,
                }
            });
            Track {
                groups: vec![slices.collect()],
            }
        }
    };
    match track.groups.iter().map(Vec::len).sum() {
        0 => Err(unsupported("There is no video in this playlist.")),
        n if n > MAX_PIECES => Err(unsupported("This video has too many pieces.")),
        _ => Ok(track),
    }
}

/// One piece and the file it belongs in.
struct Job {
    track: usize,
    file: usize,
    piece: Piece,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    url: String,
    quality: Option<Quality>,
    pieces: usize,
    /// Pieces written so far, and the size of the file the last one went into.
    done: usize,
    file_len: u64,
    bytes: u64,
    /// What `bytes` was when the current track began.
    track_start: u64,
}

const STATE: &str = "stream.json";
const LOCK: &str = "lock";

/// Bytes already saved for an unfinished video.
pub(crate) fn saved_bytes(dir: &Path) -> Option<u64> {
    read_state(dir).map(|s| s.bytes)
}

fn read_state(dir: &Path) -> Option<Saved> {
    serde_json::from_slice(&std::fs::read(dir.join(STATE)).ok()?).ok()
}

pub async fn download(
    client: &Client,
    request: &Request,
    options: &Options,
    cancel: CancellationToken,
    progress: &watch::Sender<Progress>,
) -> Result<Outcome, Error> {
    match run(client, request, options, cancel, progress).await {
        Err(Error::Cancelled) => Ok(Outcome::Paused),
        other => other.map(Outcome::Completed),
    }
}

async fn run(
    client: &Client,
    request: &Request,
    options: &Options,
    cancel: CancellationToken,
    progress: &watch::Sender<Progress>,
) -> Result<PathBuf, Error> {
    let dir = storage::part_path(&request.dest);
    let folder = dir.clone();
    let _lock = blocking(move || {
        std::fs::create_dir_all(&folder)?;
        storage::open_locked(&folder.join(LOCK))
    })
    .await?;

    let mut attempt = 0;
    let (video, audio) = loop {
        let find = async {
            let variants = open(client, &request.url, &request.headers).await?;
            tracks(client, &request.headers, pick(&variants, request.quality)).await
        };
        let result = tokio::select! {
            r = find => r,
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        };
        match result {
            Ok(found) => break found,
            Err(e) => {
                attempt += 1;
                back_off(e, attempt, options, &cancel).await?;
            }
        }
    };

    let (jobs, layout) = plan(&dir, video, audio);

    fetch_all(client, request, options, &cancel, progress, &dir, &jobs).await?;

    let mut last = progress.borrow().clone();
    last.combining = true;
    last.connections.clear();
    progress.send_replace(last);
    let dest = request.dest.clone();
    blocking(move || {
        let (made, extension) = mux::combine(&layout, &dir, &cancel)?;
        let target = storage::place(&made, &dest.with_extension(extension))?;
        drop(_lock);
        // The video is safe by now; leftovers are only untidy.
        let _ = std::fs::remove_dir_all(&dir);
        Ok(target)
    })
    .await
}

/// Every group of every track gets a file of its own.
fn plan(dir: &Path, video: Track, audio: Option<Track>) -> (Vec<Job>, Vec<Vec<mux::Part>>) {
    let mut jobs = Vec::new();
    let mut files = 0;
    let mut layout = Vec::new();
    for (number, track) in [Some(video), audio].into_iter().flatten().enumerate() {
        let mut start = 0.0;
        let mut parts = Vec::new();
        for group in track.groups {
            parts.push(mux::Part {
                path: dir.join(format!("{files}")),
                start,
            });
            start += group.iter().map(|p| p.seconds).sum::<f64>();
            jobs.extend(group.into_iter().map(|piece| Job {
                track: number,
                file: files,
                piece,
            }));
            files += 1;
        }
        layout.push(parts);
    }
    (jobs, layout)
}

/// Continues an unfinished video from a new link, after checking that it is the same video.
/// Call this while the download isn't running.
pub async fn relink(client: &Client, request: &Request) -> Result<(), Error> {
    let dir = storage::part_path(&request.dest);
    let Some(mut saved) = read_state(&dir) else {
        // Nothing to keep, but the link should still lead to a video.
        return look(client, &request.url, &request.headers).await.map(drop);
    };
    let _lock = storage::open_locked(&dir.join(LOCK))?;
    let variants = open(client, &request.url, &request.headers).await?;
    let variant = pick(&variants, request.quality);
    let (video, audio) = tracks(client, &request.headers, variant).await?;
    let (jobs, _) = plan(&dir, video, audio);
    if jobs.len() != saved.pieces {
        return Err(Error::DifferentFile);
    }
    if let Some(last) = saved.done.checked_sub(1).map(|i| &jobs[i]) {
        let Piece { url, range, .. } = &last.piece;
        let mut response = http::get_piece(client, url, &request.headers, *range).await?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            data.extend_from_slice(&chunk);
            if data.len() as u64 > saved.file_len {
                return Err(Error::DifferentFile);
            }
        }
        let path = dir.join(last.file.to_string());
        let end = saved.file_len;
        let same = blocking(move || {
            let mut ours = vec![0; data.len()];
            storage::read_at(&File::open(path)?, &mut ours, end - data.len() as u64)?;
            Ok(ours == data)
        });
        if !same.await? {
            return Err(Error::DifferentFile);
        }
    }
    saved.url = request.url.to_string();
    Ok(storage::write_json(&dir.join(STATE), &saved)?)
}

/// The same quality as before, or the nearest if the website changed its list.
fn pick(variants: &[Variant], wanted: Quality) -> &Variant {
    let distance = |v: &&Variant| {
        let height = |q: Quality| q.height.unwrap_or(0);
        (
            height(v.quality).abs_diff(height(wanted)),
            v.quality.bandwidth.abs_diff(wanted.bandwidth),
        )
    };
    variants.iter().min_by_key(distance).expect("never empty")
}

async fn fetch_all(
    client: &Client,
    request: &Request,
    options: &Options,
    cancel: &CancellationToken,
    progress: &watch::Sender<Progress>,
    dir: &Path,
    jobs: &[Job],
) -> Result<(), Error> {
    let fresh = Saved {
        url: request.url.to_string(),
        quality: Some(request.quality),
        pieces: jobs.len(),
        ..Saved::default()
    };
    let same =
        |s: &Saved| s.url == fresh.url && s.quality == fresh.quality && s.pieces == fresh.pieces;
    let mut saved = read_state(dir)
        .filter(|s| same(s) && s.done <= s.pieces)
        .unwrap_or_else(|| fresh.clone());
    if saved.done == jobs.len() {
        report(progress, saved.bytes, &Meter::new(0, saved.bytes));
        return Ok(());
    }
    let mut file = None;
    if saved.done > 0 {
        let number = jobs[saved.done - 1].file;
        match open_track(dir, number, saved.file_len) {
            Ok(f) => file = Some((number, Arc::new(f))),
            Err(_) => saved = fresh,
        }
    }

    let meter = Mutex::new(Meter::new(options.connections, saved.bytes));
    // Owned copies, because borrowed ones would tie this task to one thread.
    let left: Vec<Piece> = jobs[saved.done..].iter().map(|j| j.piece.clone()).collect();
    // Fetches several at a time and hands them over in order.
    let mut pieces = futures_util::stream::iter(left)
        .map(|piece| fetch(client, request, options, cancel, &meter, piece))
        .buffered(options.connections);
    let mut tick = tokio::time::interval(Duration::from_millis(200));
    let mut checkpoint = Instant::now();
    let result = loop {
        let next = tokio::select! {
            next = pieces.next() => next,
            _ = tick.tick() => {
                report(progress, estimate(jobs, &saved), &lock(&meter));
                continue;
            }
            _ = cancel.cancelled() => break Err(Error::Cancelled),
        };
        let data = match next {
            None => break Ok(()),
            Some(Err(e)) => break Err(e),
            Some(Ok(data)) => data,
        };
        let job = &jobs[saved.done];
        if saved.done > 0 && jobs[saved.done - 1].track != job.track {
            saved.track_start = saved.bytes;
        }
        let output = match &file {
            Some((number, f)) if *number == job.file => f.clone(),
            _ => {
                if let Some((_, old)) = file.take() {
                    blocking(move || Ok(old.sync_data()?)).await?;
                }
                let f = Arc::new(open_track(dir, job.file, 0)?);
                file = Some((job.file, f.clone()));
                saved.file_len = 0;
                f
            }
        };
        let length = data.len() as u64;
        crate::write(&output, data, saved.file_len).await?;
        saved.file_len += length;
        saved.bytes += length;
        saved.done += 1;

        if checkpoint.elapsed() >= options.checkpoint_every {
            save(dir, &output, &saved).await?;
            checkpoint = Instant::now();
        }
    };
    drop(pieces);
    if let Some((_, f)) = &file {
        save(dir, f, &saved).await?;
    }
    report(
        progress,
        estimate(jobs, &saved),
        &Meter::new(0, saved.bytes),
    );
    result
}

/// Opens a track's file for writing after its first `len` bytes.
fn open_track(dir: &Path, number: usize, len: u64) -> Result<File, Error> {
    let file = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join(number.to_string()))?;
    if file.metadata()?.len() < len {
        return Err(Error::Truncated);
    }
    file.set_len(len)?;
    Ok(file)
}

/// The data first, so the record never claims bytes a power cut could lose.
async fn save(dir: &Path, file: &Arc<File>, saved: &Saved) -> Result<(), Error> {
    let (file, path, saved) = (file.clone(), dir.join(STATE), saved.clone());
    blocking(move || {
        file.sync_data()?;
        Ok(storage::write_json(&path, &saved)?)
    })
    .await
}

/// What the connections are doing.
struct Meter {
    received: u64,
    connections: Vec<Connection>,
    busy: Vec<bool>,
}

impl Meter {
    fn new(connections: usize, received: u64) -> Self {
        Self {
            received,
            connections: vec![Connection::default(); connections],
            busy: vec![false; connections],
        }
    }
}

fn lock(meter: &Mutex<Meter>) -> MutexGuard<'_, Meter> {
    meter.lock().unwrap()
}

/// Playlists don't say how large the video is, so this works it out from the part we have.
fn estimate(jobs: &[Job], saved: &Saved) -> u64 {
    /// Common for sound, whose size is unknown while the picture is still coming.
    const SOUND_PER_SECOND: f64 = 16_000.0;
    let Some(last) = saved.done.checked_sub(1).map(|i| jobs[i].track) else {
        return 0;
    };
    let (mut done, mut all, mut later) = (0.0, 0.0, 0.0);
    for (i, job) in jobs.iter().enumerate() {
        let seconds = job.piece.seconds;
        if job.track > last {
            later += seconds;
        } else if job.track == last {
            all += seconds;
            done += if i < saved.done { seconds } else { 0.0 };
        }
    }
    let track = (saved.bytes - saved.track_start) as f64;
    let whole = if done > 0.0 {
        track * all / done
    } else {
        track
    };
    saved.track_start + (whole + later * SOUND_PER_SECOND) as u64
}

fn report(progress: &watch::Sender<Progress>, estimate: u64, meter: &Meter) {
    let total = (estimate > 0).then_some(estimate.max(meter.received));
    progress.send_replace(Progress {
        downloaded: meter.received,
        total,
        connections: meter.connections.clone(),
        resumable: true,
        segments: total
            .map(|end| Segment {
                start: 0,
                pos: meter.received,
                end,
            })
            .into_iter()
            .collect(),
        combining: false,
    });
}

async fn fetch(
    client: &Client,
    request: &Request,
    options: &Options,
    cancel: &CancellationToken,
    meter: &Mutex<Meter>,
    piece: Piece,
) -> Result<Vec<u8>, Error> {
    let slot = {
        let mut m = lock(meter);
        // As many slots as there are fetches at a time, so one is always free.
        let slot = m.busy.iter().position(|b| !b).expect("a free slot");
        m.busy[slot] = true;
        slot
    };
    let set = |state| lock(meter).connections[slot].state = state;
    let mut attempt = 0;
    let result = loop {
        set(ConnectionState::Connecting);
        let mut got = 0;
        let try_once = async {
            let mut response =
                http::get_piece(client, &piece.url, &request.headers, piece.range).await?;
            set(ConnectionState::Receiving);
            let mut data = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                data.extend_from_slice(&chunk);
                if data.len() > MAX_PIECE {
                    return Err(unsupported("This video has a piece that is too large."));
                }
                got += chunk.len() as u64;
                {
                    let mut m = lock(meter);
                    m.received += chunk.len() as u64;
                    m.connections[slot].downloaded += chunk.len() as u64;
                }
                options.limiter.take(chunk.len()).await;
            }
            match piece.range {
                Some((start, end)) if data.len() as u64 != end - start => Err(Error::Truncated),
                _ => Ok(data),
            }
        };
        match try_once.await {
            Ok(data) => break Ok(data),
            Err(e) => {
                lock(meter).received -= got;
                set(ConnectionState::Retrying);
                attempt += 1;
                if let Err(e) = back_off(e, attempt, options, cancel).await {
                    break Err(e);
                }
            }
        }
    };
    let mut m = lock(meter);
    m.busy[slot] = false;
    m.connections[slot].state = ConnectionState::Finished;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_picture_and_sound_apart() {
        let job = |track| Job {
            track,
            file: track,
            piece: Piece {
                url: "https://a.test/".parse().unwrap(),
                range: None,
                seconds: 10.0,
            },
        };
        let jobs = [job(0), job(0), job(1), job(1)];
        let at = |done, bytes, track_start| {
            let saved = Saved {
                done,
                bytes,
                track_start,
                ..Saved::default()
            };
            estimate(&jobs, &saved)
        };
        assert_eq!(at(0, 0, 0), 0);
        assert_eq!(at(1, 1_000_000, 0), 2_000_000 + 320_000);
        assert_eq!(at(3, 2_100_000, 2_000_000), 2_200_000);
        assert_eq!(at(4, 2_200_000, 2_000_000), 2_200_000);
    }
}
