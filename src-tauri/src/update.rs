//! Finds newer versions of Downriver on GitHub, and installs one when asked to.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use downriver_manager::Manager;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager as _, State};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::Notify;

/// Given to the new version when it starts, so that it opens its window.
pub const UPDATED: &str = "--updated";

const EVERY: Duration = Duration::from_secs(4 * 60 * 60);
/// Opening the window checks too, unless the last time was this recent.
const RECENT: Duration = Duration::from_secs(30 * 60);
/// After a failed check. Perhaps the PC is offline.
const RETRY: Duration = Duration::from_secs(10 * 60);
const RELEASES: &str = "https://github.com/Haniel023/Downriver/releases/tag/v";

#[derive(Default)]
pub struct Updates {
    found: Mutex<Option<Update>>,
    /// The version someone said "Not now" to. It is offered again after a restart.
    declined: Mutex<Option<String>>,
    installing: AtomicBool,
    opened: Notify,
}

#[derive(Clone, Serialize)]
struct Progress {
    downloaded: usize,
    total: Option<u64>,
}

impl Updates {
    fn version(&self) -> Option<String> {
        self.found
            .lock()
            .unwrap()
            .as_ref()
            .map(|u| u.version.clone())
    }

    /// Call this when the main window opens, which is a good moment to offer a new version.
    pub fn window_opened(&self) {
        self.opened.notify_one();
    }

    /// The version to offer, if any.
    fn offer(&self) -> Option<String> {
        let version = self.version()?;
        let declined = self.declined.lock().unwrap();
        (declined.as_ref() != Some(&version)).then_some(version)
    }
}

/// Looks for a new version soon after the start, every few hours and when the window opens.
pub async fn watch(app: AppHandle, downloads: Arc<Manager>) {
    let updates = app.state::<Updates>();
    // Let the app finish starting first.
    tokio::time::sleep(Duration::from_secs(10)).await;
    loop {
        let (mut wait, mut recent) = (RETRY, Duration::ZERO);
        if downloads.settings().check_for_updates {
            let before = updates.version();
            match check(&app).await {
                Ok(version) => {
                    (wait, recent) = (EVERY, RECENT);
                    if version != before
                        && let Some(version) = version
                    {
                        announce(&app, &version);
                    }
                }
                Err(e) => eprintln!("Couldn't check for updates: {e}"),
            }
        }
        let checked = Instant::now();
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until((checked + wait).into()) => break,
                _ = updates.opened.notified() => {
                    if checked.elapsed() >= recent {
                        break;
                    }
                }
            }
        }
    }
}

/// The main window shows a message of its own.
fn announce(app: &AppHandle, version: &str) {
    if app.get_webview_window(crate::MAIN).is_some() {
        return;
    }
    let shown = app
        .notification()
        .builder()
        .title(format!("Downriver {version} is available"))
        .body("Open Downriver to update.")
        .show();
    if let Err(e) = shown {
        eprintln!("Couldn't show a notification: {e}");
    }
}

async fn check(app: &AppHandle) -> Result<Option<String>, String> {
    let updater = app
        .updater_builder()
        .configure_client(|c| {
            c.connect_timeout(Duration::from_secs(20))
                .read_timeout(Duration::from_secs(60))
        })
        // The arguments of this run are passed on, which can include the one for starting
        // without a window.
        .installer_arg(UPDATED)
        .build()
        .map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| e.to_string())?;
    let version = found.as_ref().map(|u| u.version.clone());
    let updates = app.state::<Updates>();
    *updates.found.lock().unwrap() = found;
    let _ = app.emit("update", updates.offer());
    Ok(version)
}

#[tauri::command]
pub async fn update_offer(updates: State<'_, Updates>) -> Result<Option<String>, String> {
    Ok(updates.offer())
}

#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> Result<Option<String>, String> {
    // Asking again takes back an earlier "Not now".
    app.state::<Updates>().declined.lock().unwrap().take();
    check(&app).await.map_err(|e| {
        eprintln!("Couldn't check for updates: {e}");
        "Couldn't check for updates. Check your internet connection and try again.".into()
    })
}

#[tauri::command]
pub async fn decline_update(app: AppHandle, updates: State<'_, Updates>) -> Result<(), String> {
    *updates.declined.lock().unwrap() = updates.version();
    let _ = app.emit("update", updates.offer());
    Ok(())
}

#[tauri::command]
pub async fn open_release_notes(updates: State<'_, Updates>) -> Result<(), String> {
    let version = updates.version().ok_or(GONE)?;
    tauri_plugin_opener::open_url(format!("{RELEASES}{version}"), None::<&str>)
        .map_err(|e| format!("Couldn't open the page: {e}"))
}

const GONE: &str = "This update is no longer available.";

/// Doesn't return if it works: the installer replaces the app and starts it again.
#[tauri::command]
pub async fn install_update(app: AppHandle, updates: State<'_, Updates>) -> Result<(), String> {
    if updates.installing.swap(true, Ordering::SeqCst) {
        return Err("The update is already being installed.".into());
    }
    let result = install(&app, &updates).await;
    updates.installing.store(false, Ordering::SeqCst);
    result
}

async fn install(app: &AppHandle, updates: &Updates) -> Result<(), String> {
    let update = updates.found.lock().unwrap().clone().ok_or(GONE)?;
    let mut downloaded = 0;
    let mut told = Instant::now();
    let on_chunk = |size, total| {
        downloaded += size;
        if told.elapsed() >= Duration::from_millis(100) {
            told = Instant::now();
            let _ = app.emit("update-progress", Progress { downloaded, total });
        }
    };
    // This also checks the signature, so only installers made by us get any further.
    let installer = update.download(on_chunk, || ()).await.map_err(|e| {
        use tauri_plugin_updater::Error;
        eprintln!("Couldn't download the update: {e}");
        match e {
            Error::Reqwest(_) | Error::Network(_) => {
                "Couldn't download the update. Check your internet connection and try again."
            }
            _ => "The update didn't pass its security check, so it wasn't installed.",
        }
    })?;
    let downloads = app.state::<Arc<Manager>>().inner().clone();
    let _ = tokio::time::timeout(Duration::from_secs(10), downloads.shutdown()).await;
    let result = update.install(installer);
    // Still here, so the installer didn't start.
    downloads.reopen()?;
    result.map_err(|e| format!("Couldn't start the installer: {e}"))
}
