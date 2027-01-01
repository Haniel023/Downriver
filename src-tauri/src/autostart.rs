//! Opening Downriver in the tray when Windows starts.

use windows_registry::{CURRENT_USER, Result, Type};

const NAME: &str = "Downriver";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager and Windows Settings note which of those are turned off.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

pub fn is_on() -> bool {
    let listed = CURRENT_USER
        .open(RUN)
        .is_ok_and(|key| key.get_string(NAME).is_ok());
    // An odd first byte means off.
    let turned_off = CURRENT_USER
        .open(APPROVED)
        .and_then(|key| key.get_value(NAME))
        .is_ok_and(|v| v.ty() == Type::Bytes && v.first().is_some_and(|b| b % 2 == 1));
    listed && !turned_off
}

pub fn set(on: bool) -> std::result::Result<(), String> {
    let change = || -> Result<()> {
        let key = CURRENT_USER.create(RUN)?;
        if !on {
            return key.remove_value(NAME);
        }
        let app = std::env::current_exe()?;
        key.set_string(NAME, format!("\"{}\" {}", app.display(), crate::BACKGROUND))?;
        // Otherwise an earlier "off" in Task Manager would win.
        if let Ok(key) = CURRENT_USER.options().read().write().open(APPROVED) {
            let _ = key.remove_value(NAME);
        }
        Ok(())
    };
    if on == is_on() {
        return Ok(());
    }
    change().map_err(|e| format!("Couldn't change what opens with Windows: {e}"))
}
