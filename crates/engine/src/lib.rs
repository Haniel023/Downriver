//! Segmented, resumable HTTP downloads.
//!
//! Data goes to `<dest>.downriver`, with a checkpoint in `<dest>.downriver.json`. The final
//! name only appears once the file is complete. Pausing is cancelling the token; calling
//! [`download`] again with the same request resumes.

mod error;
mod filename;
mod http;
mod limit;
mod relink;
mod segmented;
mod storage;
pub mod stream;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::{Client, Url, header::HeaderMap};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub use error::Error;
pub use filename::sanitize as sanitize_filename;
pub use http::{RemoteFile, client, client_with_cookies, probe};
pub use limit::Limiter;
pub use relink::relink;
pub use reqwest;
pub use storage::{Segment, discard_partial, part_path, saved_bytes};

#[derive(Clone, Debug)]
pub struct Options {
    pub connections: usize,
    /// Segments are never split into pieces smaller than this.
    pub min_segment: u64,
    /// Consecutive failures without progress before giving up.
    pub max_retries: u32,
    pub retry_base: Duration,
    pub connect_timeout: Duration,
    /// Longest silence from the server before reconnecting.
    pub read_timeout: Duration,
    pub checkpoint_every: Duration,
    /// Share one between downloads to limit them together.
    pub limiter: Arc<Limiter>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            connections: 8,
            min_segment: 1 << 20,
            max_retries: 8,
            retry_base: Duration::from_millis(500),
            connect_timeout: Duration::from_secs(20),
            read_timeout: Duration::from_secs(30),
            checkpoint_every: Duration::from_secs(2),
            limiter: Arc::default(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub url: Url,
    pub dest: PathBuf,
    /// Extra headers, such as cookies handed over by a browser.
    pub headers: HeaderMap,
    pub sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionState {
    #[default]
    Connecting,
    Receiving,
    /// Waiting to try again after a failure.
    Retrying,
    Finished,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct Connection {
    pub state: ConnectionState,
    /// Bytes fetched since this run started.
    pub downloaded: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub connections: Vec<Connection>,
    pub resumable: bool,
    pub segments: Vec<Segment>,
    /// All pieces of a video have arrived and are being made into one file.
    pub combining: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The path can differ from the requested one if that name was taken.
    Completed(PathBuf),
    Paused,
}

pub(crate) const WRITE_BUFFER: usize = 256 * 1024;
/// Slow connections write before the buffer is full, so that progress stays visible.
pub(crate) const WRITE_EVERY: Duration = Duration::from_millis(500);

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
    let dest = request.dest.clone();
    let file = Arc::new(blocking(move || storage::open_part(&dest)).await?);

    let mut attempt = 0;
    let remote = loop {
        let result = tokio::select! {
            r = probe(client, &request.url, &request.headers) => r,
            _ = cancel.cancelled() => return Err(Error::Cancelled),
        };
        match result {
            Ok(remote) => break remote,
            Err(e) => {
                attempt += 1;
                back_off(e, attempt, options, &cancel).await?;
            }
        }
    };

    match remote.total {
        Some(total) if remote.ranges && total > 0 => {
            segmented::run(
                client,
                request,
                options,
                &remote,
                total,
                file.clone(),
                cancel,
                progress,
            )
            .await?
        }
        _ => {
            single(
                client,
                request,
                options,
                &remote,
                file.clone(),
                cancel,
                progress,
            )
            .await?
        }
    }

    let (dest, expected) = (request.dest.clone(), request.sha256.clone());
    blocking(move || {
        if let Some(expected) = expected {
            let actual = storage::sha256(&file)?;
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                // Drop the checkpoint so the next attempt fetches everything again.
                storage::remove_checkpoint(&dest)?;
                return Err(Error::ChecksumMismatch { expected, actual });
            }
        }
        let file = Arc::into_inner(file).expect("all writers have finished");
        Ok(storage::finish(file, &dest)?)
    })
    .await
}

/// For servers that cannot send ranges: one connection, and any failure starts over.
async fn single(
    client: &Client,
    request: &Request,
    options: &Options,
    remote: &RemoteFile,
    file: Arc<std::fs::File>,
    cancel: CancellationToken,
    progress: &watch::Sender<Progress>,
) -> Result<(), Error> {
    let dest = request.dest.clone();
    blocking(move || Ok(storage::remove_checkpoint(&dest)?)).await?;
    let mut attempt = 0;
    loop {
        let result = tokio::select! {
            r = single_attempt(client, request, options, remote, &file, progress) => r,
            _ = cancel.cancelled() => Err(Error::Cancelled),
        };
        match result {
            Ok(()) => return Ok(()),
            Err(e) => {
                attempt += 1;
                back_off(e, attempt, options, &cancel).await?;
            }
        }
    }
}

async fn single_attempt(
    client: &Client,
    request: &Request,
    options: &Options,
    remote: &RemoteFile,
    file: &Arc<std::fs::File>,
    progress: &watch::Sender<Progress>,
) -> Result<(), Error> {
    let f = file.clone();
    blocking(move || Ok(f.set_len(0)?)).await?;
    let mut response = http::get_whole(client, &request.url, &request.headers).await?;
    let total = response.content_length().or(remote.total);
    let mut pos = 0u64;
    let mut buf = Vec::with_capacity(WRITE_BUFFER);
    let mut written = Instant::now();
    loop {
        let chunk = response.chunk().await?;
        let ended = chunk.is_none();
        let chunk = chunk.unwrap_or_default();
        buf.extend_from_slice(&chunk);
        options.limiter.take(chunk.len()).await;
        let due = buf.len() >= WRITE_BUFFER || written.elapsed() >= WRITE_EVERY;
        if (due || ended) && !buf.is_empty() {
            written = Instant::now();
            let n = buf.len() as u64;
            buf = write(file, buf, pos).await?;
            pos += n;
            progress.send_replace(Progress {
                downloaded: pos,
                total,
                connections: vec![Connection {
                    state: ConnectionState::Receiving,
                    downloaded: pos,
                }],
                ..Default::default()
            });
        }
        if ended {
            break;
        }
    }
    progress.send_replace(Progress {
        downloaded: pos,
        total,
        ..Default::default()
    });
    match response_length_ok(total, pos) {
        true => Ok(()),
        false => Err(Error::Truncated),
    }
}

fn response_length_ok(total: Option<u64>, got: u64) -> bool {
    total.is_none_or(|t| t == got)
}

/// Writes on the blocking pool and hands the emptied buffer back for reuse.
pub(crate) async fn write(
    file: &Arc<std::fs::File>,
    mut buf: Vec<u8>,
    offset: u64,
) -> Result<Vec<u8>, Error> {
    let file = file.clone();
    blocking(move || {
        storage::write_at(&file, &buf, offset)?;
        buf.clear();
        Ok(buf)
    })
    .await
}

pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(f)
        .await
        .expect("disk task panicked")
}

/// Waits before retry number `attempt`, or returns the error if retrying is pointless.
pub(crate) async fn back_off(
    error: Error,
    attempt: u32,
    options: &Options,
    cancel: &CancellationToken,
) -> Result<(), Error> {
    if !error.is_transient() || attempt > options.max_retries {
        return Err(error);
    }
    let backoff = options.retry_base * 2u32.pow((attempt - 1).min(6));
    let wait = error
        .retry_after()
        .unwrap_or(backoff)
        .min(Duration::from_secs(120));
    tokio::select! {
        _ = tokio::time::sleep(wait) => Ok(()),
        _ = cancel.cancelled() => Err(Error::Cancelled),
    }
}
