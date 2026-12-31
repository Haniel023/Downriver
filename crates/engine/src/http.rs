//! Requests, and the checks that decide whether a response can be trusted.

use std::sync::Arc;
use std::time::Duration;

use reqwest::cookie::Jar;
use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode, Url};

use crate::{Error, Options, filename};

/// What the server said about a file.
#[derive(Clone, Debug)]
pub struct RemoteFile {
    pub filename: String,
    pub total: Option<u64>,
    /// True if the server can send parts of the file, which allows segments and resuming.
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
}

impl RemoteFile {
    fn if_range(&self) -> Option<&str> {
        // Weak ETags are not allowed in If-Range.
        self.etag
            .as_deref()
            .filter(|e| !e.starts_with("W/"))
            .or(self.last_modified.as_deref())
    }
}

pub fn client(options: &Options) -> Result<Client, Error> {
    client_with_cookies(options, Arc::default())
}

pub fn client_with_cookies(options: &Options, cookies: Arc<Jar>) -> Result<Client, Error> {
    Ok(Client::builder()
        .cookie_provider(cookies)
        .user_agent(concat!("Downriver/", env!("CARGO_PKG_VERSION")))
        // Browsers refuse this too: anyone on the network could swap the file.
        .redirect(Policy::custom(|attempt| {
            let from = attempt.previous().last().map(Url::scheme);
            if loses_encryption(from, attempt.url().scheme()) {
                attempt.error("the link redirects to an unencrypted address")
            } else {
                Policy::default().redirect(attempt)
            }
        }))
        // HTTP/2 would put every segment on one connection and defeat the purpose.
        .http1_only()
        .connect_timeout(options.connect_timeout)
        .read_timeout(options.read_timeout)
        .build()?)
}

fn loses_encryption(from: Option<&str>, to: &str) -> bool {
    from == Some("https") && to != "https"
}

async fn get(
    client: &Client,
    url: &Url,
    headers: &HeaderMap,
    range: Option<String>,
    if_range: Option<&str>,
) -> Result<Response, Error> {
    let mut headers = headers.clone();
    // Offsets must refer to the stored file, not a compressed copy of it.
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    headers.remove(header::RANGE);
    headers.remove(header::IF_RANGE);
    if let Some(range) = range {
        headers.insert(header::RANGE, HeaderValue::from_str(&range).expect("ASCII"));
        if let Some(v) = if_range.and_then(|v| HeaderValue::from_str(v).ok()) {
            headers.insert(header::IF_RANGE, v);
        }
    }
    Ok(client.get(url.clone()).headers(headers).send().await?)
}

fn text(r: &Response, name: header::HeaderName) -> Option<String> {
    Some(r.headers().get(name)?.to_str().ok()?.to_string())
}

fn status_error(r: &Response) -> Error {
    Error::Status {
        status: r.status().as_u16(),
        retry_after: text(r, header::RETRY_AFTER)
            .and_then(|v| v.trim().parse().ok())
            .map(Duration::from_secs),
    }
}

/// Parses `bytes 0-99/1234` into (0, 99, Some(1234)).
fn content_range(r: &Response) -> Option<(u64, u64, Option<u64>)> {
    let value = text(r, header::CONTENT_RANGE)?;
    let (span, total) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    Some((
        first.trim().parse().ok()?,
        last.trim().parse().ok()?,
        total.trim().parse().ok(),
    ))
}

/// Asks for one byte to learn the size, name and range support. HEAD is less reliable:
/// many servers reject it or answer it differently.
pub async fn probe(client: &Client, url: &Url, headers: &HeaderMap) -> Result<RemoteFile, Error> {
    let r = get(client, url, headers, Some("bytes=0-0".into()), None).await?;
    let (total, ranges) = match r.status() {
        StatusCode::PARTIAL_CONTENT => match content_range(&r) {
            Some((0, _, Some(total))) => (Some(total), true),
            _ => (None, false),
        },
        // An empty file has no first byte to send.
        StatusCode::RANGE_NOT_SATISFIABLE => (None, false),
        s if s.is_success() => (r.content_length(), false),
        _ => return Err(status_error(&r)),
    };
    Ok(RemoteFile {
        filename: filename::choose(
            r.headers()
                .get(header::CONTENT_DISPOSITION)
                .map(|v| v.as_bytes()),
            r.url(),
        ),
        total,
        ranges,
        etag: text(&r, header::ETAG),
        last_modified: text(&r, header::LAST_MODIFIED),
        content_type: text(&r, header::CONTENT_TYPE),
    })
}

/// Requests `from..to` and refuses anything that is not exactly those bytes of that file.
pub async fn get_range(
    client: &Client,
    url: &Url,
    headers: &HeaderMap,
    remote: &RemoteFile,
    from: u64,
    to: u64,
) -> Result<Response, Error> {
    let r = get(
        client,
        url,
        headers,
        Some(format!("bytes={from}-{}", to - 1)),
        remote.if_range(),
    )
    .await?;
    match r.status() {
        StatusCode::PARTIAL_CONTENT => {}
        StatusCode::RANGE_NOT_SATISFIABLE | StatusCode::PRECONDITION_FAILED => {
            return Err(Error::RemoteChanged);
        }
        s if s.is_success() => return Err(Error::RemoteChanged),
        _ => return Err(status_error(&r)),
    }
    let same_span = matches!(content_range(&r), Some((f, _, t)) if f == from && (t.is_none() || t == remote.total));
    // Some servers ignore If-Range, so compare the ETag as well.
    let same_etag = match (&remote.etag, text(&r, header::ETAG)) {
        (Some(a), Some(b)) => *a == b,
        _ => true,
    };
    if same_span && same_etag {
        Ok(r)
    } else {
        Err(Error::RemoteChanged)
    }
}

pub async fn get_whole(client: &Client, url: &Url, headers: &HeaderMap) -> Result<Response, Error> {
    let r = get(client, url, headers, None, None).await?;
    if r.status().is_success() {
        Ok(r)
    } else {
        Err(status_error(&r))
    }
}

/// Fetches one piece of a video, either a whole file or part of one.
pub async fn get_piece(
    client: &Client,
    url: &Url,
    headers: &HeaderMap,
    range: Option<(u64, u64)>,
) -> Result<Response, Error> {
    let Some((start, end)) = range else {
        return get_whole(client, url, headers).await;
    };
    let range = format!("bytes={start}-{}", end.saturating_sub(1));
    let r = get(client, url, headers, Some(range), None).await?;
    match r.status() {
        StatusCode::PARTIAL_CONTENT if content_range(&r).is_some_and(|c| c.0 == start) => Ok(r),
        s if s.is_success() => Err(Error::Truncated),
        _ => Err(status_error(&r)),
    }
}

/// Reads a small text file. Also returns its address after redirects.
pub async fn get_text(
    client: &Client,
    url: &Url,
    headers: &HeaderMap,
    limit: usize,
) -> Result<(String, Url), Error> {
    let mut r = get_whole(client, url, headers).await?;
    let mut text = Vec::new();
    while let Some(chunk) = r.chunk().await? {
        text.extend_from_slice(&chunk);
        if text.len() > limit {
            return Err(Error::Unsupported("This playlist is too large.".into()));
        }
    }
    Ok((String::from_utf8_lossy(&text).into_owned(), r.url().clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_must_not_lose_encryption() {
        assert!(loses_encryption(Some("https"), "http"));
        assert!(!loses_encryption(Some("https"), "https"));
        assert!(!loses_encryption(Some("http"), "http"));
        assert!(!loses_encryption(Some("http"), "https"));
    }
}
