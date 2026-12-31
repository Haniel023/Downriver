//! Has Windows check finished files, the way browsers do.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Safety {
    /// The antivirus found nothing. That is not a guarantee.
    NoThreats,
    /// No working antivirus, or it gave no answer.
    NotChecked,
}

pub enum Verdict {
    Allowed(Safety),
    Blocked,
}

/// Hands the file to Windows' attachment service, which asks whichever antivirus is
/// installed and applies the organisation's rules. Can take a while for large files.
#[cfg(windows)]
pub fn check(path: &Path) -> Verdict {
    match save_attachment(path) {
        Err(e) if is_block(e.code().0) => Verdict::Blocked,
        // Some antivirus programs remove the file instead of answering.
        _ if !path.exists() => Verdict::Blocked,
        Ok(()) if antivirus_is_on() => Verdict::Allowed(Safety::NoThreats),
        _ => Verdict::Allowed(Safety::NotChecked),
    }
}

#[cfg(not(windows))]
pub fn check(_: &Path) -> Verdict {
    Verdict::Allowed(Safety::NotChecked)
}

#[cfg(windows)]
fn save_attachment(path: &Path) -> windows::core::Result<()> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::{AttachmentServices, IAttachmentExecute};
    use windows::core::{GUID, HSTRING, w};

    /// Identifies Downriver to the service. Any fixed random value will do.
    const CLIENT: GUID = GUID::from_u128(0x6f1d0c52_93a7_4b0e_8a55_2f0c7be1d94a);

    let path = HSTRING::from(path);
    // SAFETY: COM is started for this thread, and stopped only after the service, which
    // lives in the inner function, has been released.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let run = || {
            let service: IAttachmentExecute =
                CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER)?;
            service.SetClientGuid(&CLIENT)?;
            service.SetLocalPath(&path)?;
            // Means "from the internet". The real link could hold a private token, and Windows
            // would store it beside the file.
            service.SetSource(w!("about:internet"))?;
            service.Save()
        };
        let result = run();
        CoUninitialize();
        result
    }
}

#[cfg(windows)]
fn is_block(code: i32) -> bool {
    matches!(
        code as u32,
        0x8007_00E1 // ERROR_VIRUS_INFECTED
        | 0x8007_00E2 // ERROR_VIRUS_DELETED
        | 0x800C_000E // INET_E_SECURITY_PROBLEM: blocked by policy
    )
}

#[cfg(windows)]
fn antivirus_is_on() -> bool {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows::Win32::System::SecurityCenter::{
        WSC_SECURITY_PROVIDER_ANTIVIRUS, WSC_SECURITY_PROVIDER_HEALTH,
        WSC_SECURITY_PROVIDER_HEALTH_GOOD, WscGetSecurityProviderHealth,
    };
    use windows::core::w;

    // Windows Server lacks it, and calling it there would crash.
    // SAFETY: this is Windows' own library, loaded from its system folder.
    if unsafe { LoadLibraryExW(w!("wscapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_err() {
        return false;
    }
    let mut health = WSC_SECURITY_PROVIDER_HEALTH(-1);
    // SAFETY: `health` is a valid place for the answer.
    let asked = unsafe {
        WscGetSecurityProviderHealth(WSC_SECURITY_PROVIDER_ANTIVIRUS.0 as u32, &mut health)
    };
    asked.is_ok() && health == WSC_SECURITY_PROVIDER_HEALTH_GOOD
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn harmless_files_pass_and_threat_codes_block() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "hello").unwrap();
        assert!(matches!(check(&file), Verdict::Allowed(_)));
        assert!(file.exists());
        let zone = std::fs::read_to_string(dir.path().join("notes.txt:Zone.Identifier")).unwrap();
        assert!(zone.contains("ZoneId=3"), "{zone}");
        assert!(matches!(
            check(&dir.path().join("gone.txt")),
            Verdict::Blocked
        ));
        assert!(is_block(0x8007_00E1u32 as i32) && !is_block(0x8000_4005u32 as i32));
    }
}
