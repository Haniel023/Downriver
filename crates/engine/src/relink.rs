//! Continuing a download from a new link, when the old one no longer works.

use std::sync::Arc;

use reqwest::{Client, header::HeaderMap};

use crate::storage::{self, Checkpoint, Segment};
use crate::{Error, RemoteFile, Request, blocking, http};

/// How much to compare in each place.
const SAMPLE: u64 = 64 * 1024;
const PLACES: usize = 3;

/// Lets an unfinished download continue from the link in `request`. The server may describe
/// the file differently there, so this compares some of the data instead. Call this while the
/// download isn't running.
pub async fn relink(client: &Client, request: &Request) -> Result<RemoteFile, Error> {
    let remote = http::probe(client, &request.url, &request.headers).await?;
    let dest = request.dest.clone();
    let Some(saved) = storage::load(&dest).filter(Checkpoint::is_sound) else {
        return Ok(remote);
    };
    if remote.total != Some(saved.total) || !remote.ranges {
        return Err(Error::DifferentFile);
    }
    let file = Arc::new(blocking(move || storage::open_part(&dest)).await?);
    for (from, to) in samples(&saved.segments) {
        let theirs = bytes(client, request, &remote, from, to).await?;
        let file = file.clone();
        let ours = blocking(move || {
            let mut ours = vec![0; (to - from) as usize];
            storage::read_at(&file, &mut ours, from)?;
            Ok(ours)
        });
        if ours.await? != theirs {
            return Err(Error::DifferentFile);
        }
    }
    let (dest, checkpoint) = (
        request.dest.clone(),
        Checkpoint {
            url: request.url.to_string(),
            etag: remote.etag.clone(),
            last_modified: remote.last_modified.clone(),
            ..saved
        },
    );
    blocking(move || Ok(storage::save(&file, &dest, &checkpoint)?)).await?;
    Ok(remote)
}

/// The last bytes received in the first, a middle and the last segment that has any.
fn samples(segments: &[Segment]) -> Vec<(u64, u64)> {
    let started: Vec<_> = segments.iter().filter(|s| s.pos > s.start).collect();
    let mut places: Vec<_> = (0..PLACES.min(started.len()))
        .map(|i| i * (started.len() - 1) / (PLACES - 1))
        .collect();
    places.dedup();
    let sample = |i: usize| {
        (
            started[i].start.max(started[i].pos.saturating_sub(SAMPLE)),
            started[i].pos,
        )
    };
    places.into_iter().map(sample).collect()
}

async fn bytes(
    client: &Client,
    Request { url, headers, .. }: &Request,
    remote: &RemoteFile,
    from: u64,
    to: u64,
) -> Result<Vec<u8>, Error> {
    let headers: &HeaderMap = headers;
    let mut response = http::get_range(client, url, headers, remote, from, to).await?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        data.extend_from_slice(&chunk);
        if data.len() as u64 > to - from {
            return Err(Error::DifferentFile);
        }
    }
    match data.len() as u64 == to - from {
        true => Ok(data),
        false => Err(Error::Truncated),
    }
}
