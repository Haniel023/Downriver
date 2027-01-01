//! Lets the browser extension reach the app.

use std::path::Path;
use std::sync::Arc;

use downriver_manager::Manager;
use downriver_manager::browser::{EXTENSION_ID, HOST_NAME, Show, pipe_name, serve};
use tauri::AppHandle;

pub fn connect(app: &AppHandle, downloads: Arc<Manager>, data_dir: &Path) {
    if let Err(e) = register(data_dir) {
        eprintln!("Couldn't register with the browsers: {e}");
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let show = move |what| match what {
            Show::Main => crate::show_window(&app),
            Show::Download(id) => crate::show_download(&app, id),
        };
        if let Err(e) = serve(downloads, &pipe_name(), env!("CARGO_PKG_VERSION"), show).await {
            eprintln!("Couldn't listen for the browser: {e}");
        }
    });
}

/// Tells Chrome and Edge where the helper is. Runs at every start, so moving the app to
/// another folder fixes itself.
fn register(data_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let host = std::env::current_exe()?.with_file_name("downriver-host.exe");
    if !host.exists() {
        return Err("downriver-host.exe is missing".into());
    }
    let manifest = data_dir.join("browser-host.json");
    let content = serde_json::json!({
        "name": HOST_NAME,
        "description": "Sends downloads to Downriver",
        "path": host,
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{EXTENSION_ID}/")],
    });
    std::fs::write(&manifest, serde_json::to_vec_pretty(&content)?)?;
    for browser in [r"Google\Chrome", r"Microsoft\Edge"] {
        let key = format!(r"Software\{browser}\NativeMessagingHosts\{HOST_NAME}");
        windows_registry::CURRENT_USER
            .create(key)?
            .set_string("", manifest.to_string_lossy().as_ref())?;
    }
    Ok(())
}
