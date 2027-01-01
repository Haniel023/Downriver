use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

/// A speed limit shared by every connection that uses it. It can change at any time.
#[derive(Debug, Default)]
pub struct Limiter {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Debug, Default)]
struct State {
    /// Bytes per second.
    rate: Option<u64>,
    /// When everything taken so far has been paid for.
    clear: Option<Instant>,
}

impl Limiter {
    pub fn set(&self, rate: Option<u64>) {
        let rate = rate.map(|r| r.max(1));
        let mut state = self.state.lock().unwrap();
        if state.rate != rate {
            *state = State { rate, clear: None };
            // Whoever waits was held up by the old limit.
            self.changed.notify_waiters();
        }
    }

    /// Call this after receiving `bytes`. Reading pauses meanwhile, which makes the server
    /// send more slowly.
    pub async fn take(&self, bytes: usize) {
        /// What may arrive at once after a quiet moment.
        const SLACK: Duration = Duration::from_millis(50);
        let changed = self.changed.notified();
        let until = {
            let mut state = self.state.lock().unwrap();
            let Some(rate) = state.rate else { return };
            let now = Instant::now();
            let from = state.clear.unwrap_or(now).max(now);
            let clear = from + Duration::from_secs_f64(bytes as f64 / rate as f64);
            state.clear = Some(clear);
            if clear <= now + SLACK {
                return;
            }
            clear
        };
        tokio::select! {
            _ = tokio::time::sleep_until(until.into()) => {}
            _ = changed => {}
        }
    }
}
