//! Several connections filling one file, with idle connections taking over unfinished work.

use std::fs::File;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::{Client, Url, header::HeaderMap};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::storage::{self, Checkpoint, Segment};
use crate::{
    Connection, ConnectionState, Error, Options, Progress, RemoteFile, Request, WRITE_BUFFER,
    WRITE_EVERY, back_off, blocking, http, write,
};

struct Slot {
    segment: Segment,
    claimed: bool,
}

struct Plan {
    slots: Vec<Slot>,
    active: usize,
    connections: Vec<Connection>,
}

struct Shared {
    client: Client,
    url: Url,
    headers: HeaderMap,
    remote: RemoteFile,
    options: Options,
    file: Arc<File>,
    cancel: CancellationToken,
    plan: Mutex<Plan>,
}

impl Shared {
    /// Takes unowned work, or the back half of the largest unfinished segment. On `None`
    /// the worker must stop; it is already counted out.
    fn claim(&self) -> Option<usize> {
        let mut plan = self.plan.lock().unwrap();
        if let Some(i) = plan
            .slots
            .iter()
            .position(|s| !s.claimed && s.segment.pos < s.segment.end)
        {
            plan.slots[i].claimed = true;
            return Some(i);
        }
        let left = |s: &Segment| s.end - s.pos;
        let largest = (0..plan.slots.len())
            .max_by_key(|&i| left(&plan.slots[i].segment))
            .filter(|&i| left(&plan.slots[i].segment) >= 2 * self.options.min_segment.max(1));
        let Some(i) = largest else {
            plan.active -= 1;
            return None;
        };
        let victim = &mut plan.slots[i].segment;
        let mid = victim.pos + left(victim) / 2;
        let segment = Segment {
            start: mid,
            end: victim.end,
            pos: mid,
        };
        victim.end = mid;
        plan.slots.push(Slot {
            segment,
            claimed: true,
        });
        Some(plan.slots.len() - 1)
    }

    /// Hands a segment back and stops this worker, unless it is the last one running.
    fn retire(&self, i: usize) -> bool {
        let mut plan = self.plan.lock().unwrap();
        if plan.active <= 1 {
            return false;
        }
        plan.active -= 1;
        plan.slots[i].claimed = false;
        true
    }

    fn set_state(&self, worker: usize, state: ConnectionState) {
        self.plan.lock().unwrap().connections[worker].state = state;
    }

    fn segment(&self, i: usize) -> Segment {
        self.plan.lock().unwrap().slots[i].segment
    }

    /// Writes the buffer and returns true once the segment is complete. The end can move
    /// closer at any time when another worker takes the back half, so it is read each time.
    async fn flush(&self, worker: usize, i: usize, buf: &mut Vec<u8>) -> Result<bool, Error> {
        let Segment { pos, end, .. } = self.segment(i);
        buf.truncate((end - pos).min(buf.len() as u64) as usize);
        let n = buf.len() as u64;
        if n > 0 {
            *buf = write(&self.file, std::mem::take(buf), pos).await?;
        }
        let mut plan = self.plan.lock().unwrap();
        plan.connections[worker].downloaded += n;
        let s = &mut plan.slots[i].segment;
        // If the end moved during the write, the extra bytes were identical to the new
        // owner's, so only the position needs limiting.
        s.pos = (pos + n).min(s.end);
        Ok(s.pos == s.end)
    }

    async fn fetch(&self, worker: usize, i: usize) -> Result<(), Error> {
        let Segment { pos, end, .. } = self.segment(i);
        if pos >= end {
            return Ok(());
        }
        self.set_state(worker, ConnectionState::Connecting);
        let request = http::get_range(
            &self.client,
            &self.url,
            &self.headers,
            &self.remote,
            pos,
            end,
        );
        let mut response = tokio::select! {
            r = request => r?,
            _ = self.cancel.cancelled() => return Err(Error::Cancelled),
        };
        self.set_state(worker, ConnectionState::Receiving);
        let mut buf = Vec::with_capacity(WRITE_BUFFER);
        let mut written = Instant::now();
        loop {
            let next = tokio::select! {
                c = response.chunk() => c.map_err(Error::from),
                _ = self.cancel.cancelled() => Err(Error::Cancelled),
            };
            let stop = match next {
                Ok(Some(chunk)) => {
                    buf.extend_from_slice(&chunk);
                    tokio::select! {
                        _ = self.options.limiter.take(chunk.len()) => {}
                        _ = self.cancel.cancelled() => {}
                    }
                    let s = self.segment(i);
                    let full = buf.len() >= WRITE_BUFFER || written.elapsed() >= WRITE_EVERY;
                    if !full && s.pos + (buf.len() as u64) < s.end {
                        continue;
                    }
                    written = Instant::now();
                    None
                }
                Ok(None) => Some(Error::Truncated),
                Err(e) => Some(e),
            };
            // Keep what arrived even when stopping early.
            if self.flush(worker, i, &mut buf).await? {
                return Ok(());
            }
            if let Some(e) = stop {
                return Err(e);
            }
        }
    }

    async fn work(self: Arc<Self>, worker: usize) -> Result<(), Error> {
        let result = self.fill_segments(worker).await;
        self.set_state(worker, ConnectionState::Finished);
        result
    }

    async fn fill_segments(&self, worker: usize) -> Result<(), Error> {
        while let Some(i) = self.claim() {
            let mut attempt = 0;
            loop {
                let before = self.segment(i).pos;
                let Err(e) = self.fetch(worker, i).await else {
                    break;
                };
                if self.segment(i).pos > before {
                    attempt = 0;
                }
                attempt += 1;
                let give_up = e.is_transient() && attempt > self.options.max_retries;
                if (e.is_connection_limit() || give_up) && self.retire(i) {
                    return Ok(());
                }
                self.set_state(worker, ConnectionState::Retrying);
                back_off(e, attempt, &self.options, &self.cancel).await?;
            }
        }
        Ok(())
    }

    fn progress(&self, total: u64) -> Progress {
        let plan = self.plan.lock().unwrap();
        let mut segments: Vec<_> = plan.slots.iter().map(|s| s.segment).collect();
        segments.sort_by_key(|s| s.start);
        Progress {
            combining: false,
            downloaded: segments.iter().map(|s| s.pos - s.start).sum(),
            total: Some(total),
            connections: plan.connections.clone(),
            resumable: true,
            segments,
        }
    }

    async fn checkpoint(&self, request: &Request, total: u64) -> Result<(), Error> {
        let checkpoint = Checkpoint {
            url: self.url.to_string(),
            total,
            etag: self.remote.etag.clone(),
            last_modified: self.remote.last_modified.clone(),
            segments: self.progress(total).segments,
        };
        let (file, dest) = (self.file.clone(), request.dest.clone());
        blocking(move || Ok(storage::save(&file, &dest, &checkpoint)?)).await
    }
}

/// The saved segments, if they still describe the file on the server.
fn resumable(
    request: &Request,
    remote: &RemoteFile,
    total: u64,
    file: &File,
) -> Option<Vec<Segment>> {
    let saved = storage::load(&request.dest)?;
    let same_version = saved.etag == remote.etag && saved.last_modified == remote.last_modified;
    // With an ETag or date to compare, a refreshed link to the same file can resume too.
    let has_version = remote.etag.is_some() || remote.last_modified.is_some();
    let same_source = has_version || saved.url == request.url.as_str();
    let intact = saved.is_sound() && file.metadata().is_ok_and(|m| m.len() == total);
    (saved.total == total && same_version && same_source && intact).then_some(saved.segments)
}

fn fresh(total: u64, options: &Options) -> Vec<Segment> {
    let n = (total / options.min_segment.max(1)).clamp(1, options.connections.max(1) as u64);
    let at = |i: u64| (total as u128 * i as u128 / n as u128) as u64;
    (0..n)
        .map(|i| Segment {
            start: at(i),
            end: at(i + 1),
            pos: at(i),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    client: &Client,
    request: &Request,
    options: &Options,
    remote: &RemoteFile,
    total: u64,
    file: Arc<File>,
    cancel: CancellationToken,
    progress: &watch::Sender<Progress>,
) -> Result<(), Error> {
    let segments = {
        let (request, remote, options, file) = (
            request.clone(),
            remote.clone(),
            options.clone(),
            file.clone(),
        );
        blocking(move || {
            if let Some(segments) = resumable(&request, &remote, total, &file) {
                return Ok(segments);
            }
            // Remove the old checkpoint first: it must not outlive the data it describes.
            storage::remove_checkpoint(&request.dest)?;
            storage::reset(&file, total)?;
            Ok(fresh(total, &options))
        })
        .await?
    };

    let workers = options.connections.max(1);
    // A child token lets one fatal error stop the other workers without cancelling the caller's.
    let stop = cancel.child_token();
    let shared = Arc::new(Shared {
        client: client.clone(),
        url: request.url.clone(),
        headers: request.headers.clone(),
        remote: remote.clone(),
        options: options.clone(),
        file,
        cancel: stop.clone(),
        plan: Mutex::new(Plan {
            slots: segments
                .into_iter()
                .map(|segment| Slot {
                    segment,
                    claimed: false,
                })
                .collect(),
            active: workers,
            connections: vec![Connection::default(); workers],
        }),
    });
    shared.checkpoint(request, total).await?;

    let mut tasks = JoinSet::new();
    for worker in 0..workers {
        tasks.spawn(shared.clone().work(worker));
    }
    let mut report = tokio::time::interval(Duration::from_millis(200));
    let mut save = tokio::time::interval(options.checkpoint_every);
    save.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut failure = None;
    loop {
        let result = tokio::select! {
            joined = tasks.join_next() => match joined {
                Some(r) => r.expect("download worker panicked"),
                None => break,
            },
            _ = report.tick() => {
                progress.send_replace(shared.progress(total));
                continue;
            }
            _ = save.tick() => shared.checkpoint(request, total).await,
        };
        if let Err(e) = result {
            stop.cancel();
            // The first real error is the cause; the cancellations after it are not.
            if failure.is_none() {
                failure = Some(e);
            }
        }
    }

    let last = shared.progress(total);
    let complete = last.downloaded == total;
    progress.send_replace(last);
    let saved = shared.checkpoint(request, total).await;
    match failure {
        Some(e) => Err(e),
        None if complete => saved,
        None => Err(Error::Truncated),
    }
}
