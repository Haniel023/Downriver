//! The conversation between the browser extension and the app.
//!
//! extension -> `downriver-host` (native messaging) -> named pipe -> app. Each message and
//! each reply is one line of JSON.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::{Manager, Session};

/// The native messaging name, which the extension uses too.
pub const HOST_NAME: &str = "io.github.downriver";
/// Follows from the `key` in extension/manifest.json. Browsers let no other extension connect.
pub const EXTENSION_ID: &str = "ojenhfmaennfmnmkekiplbfapahohbib";
/// Largest message accepted from the browser.
pub const MAX_MESSAGE: usize = 1 << 20;

/// Pipes are shared by everyone on the computer, so the name includes the account.
pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!(r"\\.\pipe\downriver-{}", user.to_lowercase())
}

/// A download the browser started, or a link picked from its menu.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    pub url: String,
    /// Where the link led after redirects.
    pub final_url: Option<String>,
    pub filename: Option<String>,
    pub size: Option<u64>,
    #[serde(flatten)]
    pub session: Session,
}

/// A video playlist the extension saw a page load.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    pub url: String,
    pub title: String,
    #[serde(flatten)]
    pub session: Session,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Message {
    Ping,
    Show,
    Add(Offer),
    Video(Video),
}

/// Something the browser wants on screen.
pub enum Show {
    Main,
    Download(u64),
}

/// Answers the browser until the app exits. `show` opens windows. The extension compares
/// `version` with its own, to load its new files after an update.
#[cfg(windows)]
pub async fn serve(
    manager: Arc<Manager>,
    pipe: &str,
    version: &'static str,
    show: impl Fn(Show) + Clone + Send + 'static,
) -> std::io::Result<()> {
    use tokio::net::windows::named_pipe::ServerOptions;
    // Insisting on the first instance means no other program is already listening here.
    let mut waiting = ServerOptions::new()
        .first_pipe_instance(true)
        .create(pipe)?;
    loop {
        waiting.connect().await?;
        let connected = waiting;
        waiting = ServerOptions::new().create(pipe)?;
        let (manager, show) = (manager.clone(), show.clone());
        tokio::spawn(async move {
            // A browser that gives up halfway is not an error worth reporting.
            let _ = tokio::time::timeout(
                Duration::from_secs(30),
                answer(connected, manager, version, show),
            )
            .await;
        });
    }
}

#[cfg(windows)]
async fn answer(
    pipe: tokio::net::windows::named_pipe::NamedPipeServer,
    manager: Arc<Manager>,
    version: &str,
    show: impl Fn(Show),
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let mut pipe = BufReader::new(pipe);
    let mut line = Vec::new();
    (&mut pipe)
        .take(MAX_MESSAGE as u64 + 1)
        .read_until(b'\n', &mut line)
        .await?;
    let message = serde_json::from_slice(&line);
    if message.is_ok() {
        manager.note_extension();
    }
    let result = match message {
        Ok(Message::Ping) => Ok(None),
        Ok(Message::Show) => {
            show(Show::Main);
            Ok(None)
        }
        Ok(Message::Add(offer)) => manager.accept(offer).await.map(Some),
        Ok(Message::Video(video)) => manager.accept_video(video).await.map(Some),
        Err(_) => Err("The extension and Downriver don't match. Update both.".to_string()),
    };
    if let Ok(Some(accepted)) = &result
        && accepted.window
    {
        show(Show::Download(accepted.id));
    }
    let mut reply = match result {
        Ok(None) => serde_json::json!({ "ok": true }),
        Ok(Some(a)) => {
            serde_json::json!({ "ok": true, "filename": a.filename, "window": a.window })
        }
        Err(error) => serde_json::json!({ "ok": false, "error": error }),
    };
    reply["version"] = version.into();
    pipe.write_all(format!("{reply}\n").as_bytes()).await?;
    pipe.flush().await?;
    // Wait for the other side to hang up; closing first could discard the unread reply.
    let _ = pipe.read_u8().await;
    Ok(())
}
