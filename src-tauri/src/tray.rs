use std::sync::Arc;

use downriver_manager::{Manager, Settings};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager as _, Wry};

const ID: &str = "tray";

struct Limit(CheckMenuItem<Wry>);

pub fn create(app: &App, settings: &Settings) -> tauri::Result<()> {
    let limit = CheckMenuItem::with_id(app, "limit", "", true, false, None::<&str>)?;
    app.manage(Limit(limit.clone()));
    show_limit(app.handle(), settings);
    let item = |id, text| MenuItem::with_id(app, id, text, true, None::<&str>);
    let menu = Menu::with_items(
        app,
        &[
            &item("open", "Open Downriver")?,
            &PredefinedMenuItem::separator(app)?,
            &item("pause", "Pause all")?,
            &item("resume", "Resume all")?,
            &limit,
            &PredefinedMenuItem::separator(app)?,
            &item("quit", "Quit")?,
        ],
    )?;
    let icon = app
        .default_window_icon()
        .expect("the app has an icon")
        .clone();
    TrayIconBuilder::with_id(ID)
        .icon(icon)
        .tooltip("Downriver")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => crate::show_window(app),
            "pause" => with_downloads(app, |d| d.pause_all()),
            "resume" => with_downloads(app, |d| d.resume_all()),
            "limit" => with_downloads(app, |d| {
                let settings = d.settings();
                d.set_settings(Settings {
                    limit_speed: !settings.limit_speed,
                    ..settings
                })
            }),
            "quit" => crate::quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Shows how many downloads are running when the pointer rests on the icon.
pub fn show_count(app: &AppHandle, active: usize) {
    if let Some(tray) = app.tray_by_id(ID) {
        let text = match active {
            0 => "Downriver".to_string(),
            n => format!("Downriver: {n} downloading"),
        };
        let _ = tray.set_tooltip(Some(text));
    }
}

pub fn show_limit(app: &AppHandle, settings: &Settings) {
    let Limit(item) = &*app.state::<Limit>();
    let megabytes = settings.speed_limit as f64 / (1 << 20) as f64;
    // Two decimals at most, without trailing zeros.
    let megabytes = (megabytes * 100.0).round() / 100.0;
    let _ = item.set_text(format!("Limit speed to {megabytes} MB/s"));
    let _ = item.set_checked(settings.limit_speed);
}

/// Starting downloads needs the async runtime, which menu events run outside of.
fn with_downloads(app: &AppHandle, action: fn(&Arc<Manager>) -> Result<(), String>) {
    let downloads = app.state::<Arc<Manager>>().inner().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = action(&downloads) {
            eprintln!("{e}");
        }
    });
}
