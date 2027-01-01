//! Downloads that wait for a time of day.

use std::time::{SystemTime, UNIX_EPOCH};

/// Minutes since midnight, on the clock on the wall.
pub type TimeOfDay = u16;

pub const DAY: TimeOfDay = 24 * 60;
const MINUTE: u64 = 60_000;

/// The same moment in milliseconds since 1970 and on the clock on the wall.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub unix: u64,
    /// Milliseconds since midnight.
    pub today: u64,
}

impl Now {
    pub fn get() -> Self {
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        Self {
            unix,
            today: milliseconds_today(unix),
        }
    }
}

#[cfg(windows)]
fn milliseconds_today(_: u64) -> u64 {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    // SAFETY: all zeros is a valid value, which the call then fills in.
    let t = unsafe {
        let mut t: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    let seconds = (t.wHour as u64 * 60 + t.wMinute as u64) * 60 + t.wSecond as u64;
    seconds * 1000 + t.wMilliseconds as u64
}

#[cfg(not(windows))]
fn milliseconds_today(unix: u64) -> u64 {
    unix % (DAY as u64 * MINUTE)
}

/// Every day from one time until another. Without an end, whatever starts keeps going.
#[derive(Clone, Copy, Debug)]
pub struct Schedule {
    pub from: TimeOfDay,
    pub until: Option<TimeOfDay>,
}

impl Schedule {
    /// Whether scheduled downloads may run now, if that depends on the time alone.
    fn open(&self, now: Now) -> Option<bool> {
        let until = self.until?;
        let since = |from: TimeOfDay, to: TimeOfDay| (to + DAY - from) % DAY;
        let minute = (now.today / MINUTE) as TimeOfDay % DAY;
        Some(since(self.from, minute) < since(self.from, until))
    }

    fn next(&self, now: Now) -> u64 {
        let day = DAY as u64 * MINUTE;
        let from = self.from as u64 * MINUTE;
        // Picking the current minute means now, not tomorrow.
        if now.today / MINUTE == self.from as u64 {
            return now.unix;
        }
        // The two clocks are read a moment apart; whole minutes even that out.
        let next = now.unix + (from + day - now.today % day) % day;
        (next + MINUTE / 2) / MINUTE * MINUTE
    }

    /// When a download may start. `start` is the answer from before, if there is one: without
    /// an end, a start that has passed still counts, even if the PC was off at the time.
    pub fn start(&self, start: Option<u64>, now: Now) -> u64 {
        let passed = start.filter(|s| *s <= now.unix);
        match self.open(now) {
            Some(true) => passed.unwrap_or(now.unix),
            None if let Some(start) = passed => start,
            _ => self.next(now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 60 * MINUTE;
    const MIDNIGHT: u64 = 1_800_000_000_000;

    fn at(hours: u64, minutes: u64) -> Now {
        let today = hours * HOUR + minutes * MINUTE;
        Now {
            unix: MIDNIGHT + today,
            today: today % (24 * HOUR),
        }
    }

    fn schedule(from: u16, until: Option<u16>) -> Schedule {
        Schedule {
            from: from * 60,
            until: until.map(|u| u * 60),
        }
    }

    #[test]
    fn waits_runs_and_stops_past_midnight() {
        let night = schedule(22, Some(6));
        let ten = MIDNIGHT + 22 * HOUR;
        let start = night.start(None, at(15, 0));
        assert_eq!(start, ten);
        // Nothing changes while it waits.
        assert_eq!(night.start(Some(start), at(21, 59)), ten);
        assert_eq!(night.start(Some(start), at(22, 0)), ten);
        assert_eq!(night.start(Some(start), at(24 + 5, 59)), ten);
        // At six it stops until the next evening.
        assert_eq!(night.start(Some(start), at(24 + 6, 0)), ten + 24 * HOUR);
    }

    #[test]
    fn evens_out_the_clocks() {
        let night = schedule(22, Some(6));
        for (unix, today) in [(0, 7), (7, 0), (59_990, 59_999)] {
            let Now { unix: u, today: t } = at(15, 0);
            let now = Now {
                unix: u + unix,
                today: t + today,
            };
            assert_eq!(night.start(None, now), MIDNIGHT + 22 * HOUR);
        }
    }

    #[test]
    fn starts_right_away_during_the_schedule() {
        let now = at(1, 30);
        assert_eq!(schedule(0, Some(6)).start(None, now), now.unix);
        // Also when the schedule was just changed to include this moment.
        assert_eq!(
            schedule(0, Some(6)).start(Some(now.unix + HOUR), now),
            now.unix
        );
    }

    #[test]
    fn without_an_end_it_keeps_going() {
        let open = schedule(0, None);
        let start = open.start(None, at(15, 0));
        assert_eq!(start, MIDNIGHT + 24 * HOUR);
        // The PC was off at midnight.
        assert_eq!(open.start(Some(start), at(24 + 9, 0)), start);
        // A new time moves only what still waits.
        assert_eq!(
            schedule(18, None).start(Some(start), at(15, 0)),
            MIDNIGHT + 18 * HOUR
        );
        assert_eq!(schedule(18, None).start(Some(start), at(24 + 1, 0)), start);
        // The very minute.
        let now = at(0, 0);
        assert_eq!(open.start(None, now), now.unix);
    }
}
