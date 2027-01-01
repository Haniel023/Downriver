mod autostart;
mod awake;
mod browser;
mod tray;
mod update;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use downriver_manager::{
    Answer, Category, Inspection, Item, Manager, Quality, Question, Settings, Status, View, When,
};
use tauri::{
    AppHandle, Emitter, Manager as _, RunEvent, State, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

use awake::Awake;
use tauri_plugin_notification::NotificationExt;

/// The window defined in tauri.conf.json.
const MAIN: &str = "main";

/// Starts the app in the tray only.
pub const BACKGROUND: &str = "--background";

type Downloads<'a> = State<'a, Arc<Manager>>;

// These commands are async so that they run inside the async runtime, which starting a
// download needs, and never block the window.

#[tauri::command]
async fn list(downloads: Downloads<'_>) -> Result<Vec<View>, String> {
    Ok(downloads.list())
}

#[tauri::command]
async fn inspect(downloads: Downloads<'_>, url: String) -> Result<Inspection, String> {
    downloads.inspect(&url).await
}

#[tauri::command]
async fn add(
    downloads: Downloads<'_>,
    url: String,
    filename: String,
    dir: PathBuf,
    total: Option<u64>,
    quality: Option<Quality>,
    when: When,
) -> Result<u64, String> {
    downloads.add_for(when, &url, &filename, Some(dir), total, quality)
}

#[tauri::command]
async fn schedule(downloads: Downloads<'_>, id: u64) -> Result<(), String> {
    downloads.schedule(id)
}

#[tauri::command]
async fn replace_link(downloads: Downloads<'_>, id: u64, url: String) -> Result<(), String> {
    downloads.replace_link(id, &url).await
}

/// Answers the question in the window of `id` by continuing another download instead.
#[tauri::command]
async fn answer_with(
    app: AppHandle,
    downloads: Downloads<'_>,
    id: u64,
    unfinished: u64,
) -> Result<(), String> {
    downloads.answer_with(id, unfinished).await?;
    if downloads.settings().show_details {
        show_download(&app, unfinished);
    }
    Ok(())
}

#[tauri::command]
async fn clear_finished(downloads: Downloads<'_>) -> Result<(), String> {
    downloads.clear_finished()
}

#[tauri::command]
async fn autostart() -> bool {
    autostart::is_on()
}

#[tauri::command]
async fn set_autostart(on: bool) -> Result<(), String> {
    autostart::set(on)
}

#[tauri::command]
async fn pause(downloads: Downloads<'_>, id: u64) -> Result<(), String> {
    downloads.pause(id)
}

#[tauri::command]
async fn resume(downloads: Downloads<'_>, id: u64) -> Result<(), String> {
    downloads.resume(id)
}

#[tauri::command]
async fn pause_all(downloads: Downloads<'_>) -> Result<(), String> {
    downloads.pause_all()
}

#[tauri::command]
async fn resume_all(downloads: Downloads<'_>) -> Result<(), String> {
    downloads.resume_all()
}

#[tauri::command]
async fn remove(downloads: Downloads<'_>, id: u64) -> Result<(), String> {
    downloads.remove(id).await
}

// The interface passes an id, never a path, so it can only open files it downloaded.
#[tauri::command]
async fn open_file(downloads: Downloads<'_>, id: u64) -> Result<(), String> {
    let path = downloads.finished_file(id)?;
    tauri_plugin_opener::open_path(path, None::<&str>)
        .map_err(|e| format!("Couldn't open the file: {e}"))
}

#[tauri::command]
async fn show_in_folder(downloads: Downloads<'_>, id: u64) -> Result<(), String> {
    let path = downloads.finished_file(id)?;
    tauri_plugin_opener::reveal_item_in_dir(path)
        .map_err(|e| format!("Couldn't open the folder: {e}"))
}

#[tauri::command]
async fn settings(downloads: Downloads<'_>) -> Result<Settings, String> {
    Ok(downloads.settings())
}

#[tauri::command]
async fn set_settings(downloads: Downloads<'_>, settings: Settings) -> Result<(), String> {
    downloads.set_settings(settings)
}

#[derive(serde::Serialize)]
struct Folder {
    category: Category,
    name: &'static str,
    dir: PathBuf,
}

#[tauri::command]
async fn folders(downloads: Downloads<'_>) -> Result<Vec<Folder>, String> {
    let settings = downloads.settings();
    let folder = |category: Category| Folder {
        category,
        name: category.name(),
        dir: settings.folder(category),
    };
    Ok(Category::ALL.map(folder).into())
}

#[tauri::command]
async fn question(downloads: Downloads<'_>, id: u64) -> Result<Option<Question>, String> {
    Ok(downloads.question(id))
}

#[tauri::command]
async fn answer(downloads: Downloads<'_>, id: u64, answer: Answer) -> Result<(), String> {
    downloads.answer(id, answer)
}

#[tauri::command]
async fn open_details(app: AppHandle, id: u64) -> Result<(), String> {
    show_download(&app, id);
    Ok(())
}

#[derive(serde::Serialize)]
struct ExtensionStatus {
    connected: bool,
    folder: PathBuf,
}

#[tauri::command]
async fn extension_status(
    app: AppHandle,
    downloads: Downloads<'_>,
) -> Result<ExtensionStatus, String> {
    let folder = app
        .path()
        .resource_dir()
        .map_err(|e| e.to_string())?
        .join("extension");
    // Browsers' folder pickers don't accept the long form of a path.
    let folder = folder.to_string_lossy().trim_start_matches(r"\\?\").into();
    Ok(ExtensionStatus {
        connected: downloads.extension_seen(),
        folder,
    })
}

/// How a download ended, once that is certain. A finished file is still being checked for
/// threats at first.
fn ending(item: &Item) -> Option<Status> {
    match item.status {
        Status::Completed => item.safety.map(|_| Status::Completed),
        Status::Failed => Some(Status::Failed),
        _ => None,
    }
}

/// Tells people about downloads that ended while they were looking elsewhere.
fn notify_ended(app: &AppHandle, known: &mut HashMap<u64, Option<Status>>, list: &[View]) {
    let focused = |label: &str| {
        app.get_webview_window(label)
            .is_some_and(|w| w.is_focused().unwrap_or(false))
    };
    for View { item, .. } in list {
        let end = ending(item);
        let before = known.insert(item.id, end).flatten();
        let (title, body) = match end {
            _ if end == before => continue,
            Some(Status::Completed) => ("Download finished", item.filename.clone()),
            Some(_) => (
                "Download failed",
                format!(
                    "{}: {}",
                    item.filename,
                    item.error.as_deref().unwrap_or_default()
                ),
            ),
            None => continue,
        };
        if focused(MAIN) || focused(&item_label(item.id)) {
            continue;
        }
        if let Err(e) = app.notification().builder().title(title).body(body).show() {
            eprintln!("Couldn't show a notification: {e}");
        }
    }
    known.retain(|id, _| list.iter().any(|v| v.item.id == *id));
}

/// Passes changes to the windows, the tray icon and Windows itself, at most four times a second.
async fn publish(app: AppHandle, downloads: Arc<Manager>) {
    let mut changed = downloads.subscribe();
    // Whatever started before this counts as a change too.
    changed.mark_changed();
    let mut shown = None;
    let mut settings = downloads.settings();
    let mut awake = Awake::new();
    let mut known = downloads
        .list()
        .iter()
        .map(|v| (v.item.id, ending(&v.item)))
        .collect();
    while changed.changed().await.is_ok() {
        let list = downloads.list();
        notify_ended(&app, &mut known, &list);
        let active = list
            .iter()
            .filter(|v| v.item.status == Status::Downloading)
            .count();
        if shown != Some(active) {
            tray::show_count(&app, active);
            shown = Some(active);
        }
        let latest = downloads.settings();
        if latest != settings {
            tray::show_limit(&app, &latest);
            let _ = app.emit("settings", &latest);
            settings = latest;
        }
        // One that waits for its server to come back counts too, or the PC could fall asleep
        // before it does.
        let waiting = |v: &View| v.item.status == Status::Queued && v.item.error.is_some();
        let busy = active > 0 || list.iter().any(waiting);
        awake.update(
            busy && settings.keep_awake,
            downloads.next_start().filter(|_| settings.keep_awake),
        );
        if !app.webview_windows().is_empty() {
            let _ = app.emit("downloads", list);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Brings the window forward, or creates it again if it was closed to the tray.
fn show_window(app: &AppHandle) {
    let app = app.clone();
    // Creating a window inside an event handler deadlocks on Windows, so leave it first.
    tauri::async_runtime::spawn(async move {
        if let Some(window) = app.get_webview_window(MAIN) {
            let _ = window.unminimize();
            let _ = window.set_focus();
            return;
        }
        // This fails harmlessly if a second click got here first.
        if let Ok(window) = create_window(&app) {
            let _ = window.set_focus();
        }
    });
}

const ITEM: &str = "item-";

fn item_label(id: u64) -> String {
    format!("{ITEM}{id}")
}

/// Opens the window of one download, or brings it forward.
fn show_download(app: &AppHandle, id: u64) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let label = item_label(id);
        let window = match app.get_webview_window(&label) {
            Some(window) => {
                let _ = window.unminimize();
                window
            }
            None => {
                let built = WebviewWindowBuilder::new(&app, &label, WebviewUrl::default())
                    .title("Downriver")
                    .inner_size(620.0, 740.0)
                    // Small screens get a smaller window.
                    .prevent_overflow()
                    .min_inner_size(440.0, 420.0)
                    // Windows may refuse to give a background app the focus. This at least
                    // puts the window where it can be seen.
                    .always_on_top(true)
                    .build();
                match built {
                    Ok(window) => window,
                    Err(e) => return eprintln!("Couldn't open a window: {e}"),
                }
            }
        };
        let _ = window.set_focus();
        let _ = window.set_always_on_top(false);
    });
}

fn create_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let config = app.config().app.windows.iter().find(|w| w.label == MAIN);
    let config = config.expect("the main window is configured");
    app.state::<update::Updates>().window_opened();
    WebviewWindowBuilder::from_config(app, config)?.build()
}

/// Saves the progress of every download, then exits.
fn quit(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let downloads = app.state::<Arc<Manager>>().inner().clone();
        let _ = tokio::time::timeout(Duration::from_secs(10), downloads.shutdown()).await;
        app.exit(0);
    });
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // The variable keeps test runs away from the real list.
    let data_dir = match std::env::var_os("DOWNRIVER_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir()?,
    };
    let download_dir = app.path().download_dir()?;
    let downloads = Manager::open(&data_dir, download_dir)?;
    app.manage(downloads.clone());
    tray::create(app, &downloads.settings())?;
    browser::connect(app.handle(), downloads.clone(), &data_dir);
    // The browser starts the app this way, to download without a window popping up.
    let given = |arg| std::env::args().any(|a| a == arg);
    if !given(BACKGROUND) || given(update::UPDATED) {
        create_window(app.handle())?;
    }
    tauri::async_runtime::spawn(publish(app.handle().clone(), downloads.clone()));
    let starting = downloads.clone();
    tauri::async_runtime::spawn(async move { starting.start().await });
    // While working on the app, only check when asked.
    if !cfg!(debug_assertions) {
        tauri::async_runtime::spawn(update::watch(app.handle().clone(), downloads));
    }
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        // Two copies would overwrite each other's list, so a second launch shows the first.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_window(app)
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Updates::default())
        .invoke_handler(tauri::generate_handler![
            list,
            inspect,
            add,
            pause,
            resume,
            pause_all,
            resume_all,
            remove,
            open_file,
            show_in_folder,
            settings,
            set_settings,
            extension_status,
            folders,
            question,
            answer,
            open_details,
            schedule,
            replace_link,
            answer_with,
            clear_finished,
            autostart,
            set_autostart,
            update::update_offer,
            update::check_for_update,
            update::decline_update,
            update::open_release_notes,
            update::install_update
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            // The last window closed. The web view, which uses most of the memory, is gone by
            // now; the downloads carry on in this process.
            RunEvent::ExitRequested {
                code: None, api, ..
            } => {
                api.prevent_exit();
                if !app.state::<Arc<Manager>>().settings().close_to_tray {
                    quit(app);
                }
            }
            // Closing the save window without answering means no.
            RunEvent::WindowEvent {
                label,
                event: WindowEvent::Destroyed,
                ..
            } => {
                if let Some(Ok(id)) = label.strip_prefix(ITEM).map(str::parse) {
                    app.state::<Arc<Manager>>().dismiss(id);
                }
            }
            _ => {}
        });
}
