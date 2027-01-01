use std::io::ErrorKind;

use downriver_engine::Error;

/// Says what happened and what to do, in words meant for the person downloading.
pub fn describe(error: &Error) -> String {
    match error {
        Error::Network(e) if e.is_timeout() => {
            "The server stopped responding. Try again later.".into()
        }
        Error::Network(e) if e.is_redirect() => {
            "The link redirects too often, or to an address that isn't encrypted, so it wasn't followed.".into()
        }
        Error::Network(_) => {
            "Couldn't reach the server. Check the link and your connection.".into()
        }
        Error::Truncated => "The connection kept dropping. Try again later.".into(),
        Error::Status { status, .. } => match status {
            401 | 403 => format!(
                "The server refused access ({status}). The link may have expired or need a sign-in."
            ),
            404 | 410 => format!("The file isn't on the server ({status}). Check the link."),
            429 | 503 => format!("The server is too busy ({status}). Try again later."),
            _ => format!("The server answered with an error ({status})."),
        },
        Error::RemoteChanged => {
            "The file changed on the server. Try again to download the new version.".into()
        }
        Error::ChecksumMismatch { .. } => {
            "The file arrived damaged. Try again to download it from the start.".into()
        }
        Error::DifferentFile => {
            "That link leads to a different file, so it can't continue this download.".into()
        }
        Error::Busy => "Another program is already downloading this file.".into(),
        Error::Io(e) => match e.kind() {
            ErrorKind::StorageFull => "The disk is full. Free some space, then try again.".into(),
            ErrorKind::PermissionDenied => {
                "Windows denied access to the download folder. Choose another folder.".into()
            }
            _ => format!("Couldn't write to the disk: {e}"),
        },
        Error::Unsupported(why) => why.clone(),
        Error::Cancelled => "Cancelled.".into(),
    }
}
