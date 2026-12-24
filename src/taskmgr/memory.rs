//! Says so when the PC's memory is nearly full, before it gets slow.

use std::collections::HashMap;

use super::calc::group;
use super::sys::{self, ProcReader};
use crate::events::{AppEvent, EventSender};

/// Nearly full, and what it has to fall to before it counts again (percent).
const HIGH: u32 = 93;
const LOW: u32 = 88;
/// Looks in a row it has to be that full: a moment's peak is no news.
const LOOKS: u32 = 3;
/// Not again sooner than this (ms).
const QUIET_MS: u64 = 30 * 60_000;

#[derive(Default)]
pub struct MemoryWatch {
    high: u32,
    said: bool,
    said_at: Option<u64>,
}

impl MemoryWatch {
    /// One look: whether to warn now.
    fn step(&mut self, percent: u32, now: u64) -> bool {
        if percent <= LOW {
            self.said = false;
        }
        self.high = if percent >= HIGH { self.high + 1 } else { 0 };
        if self.said || self.high < LOOKS || self.said_at.is_some_and(|t| now.saturating_sub(t) < QUIET_MS) {
            return false;
        }
        (self.said, self.said_at) = (true, Some(now));
        true
    }

    /// UI thread, now and then: `AppEvent::MemoryHigh` follows if it is time.
    pub fn look(&mut self, now: u64, tx: &EventSender) {
        let (used, total) = sys::memory();
        let percent = (used * 100).checked_div(total).unwrap_or(0) as u32;
        if self.step(percent, now) {
            let tx = tx.clone();
            crate::net::spawn("memory", move || tx.send(AppEvent::MemoryHigh { percent, app: largest() }));
        }
    }
}

/// The app with the most memory, all its processes together.
fn largest() -> Option<(String, u64)> {
    let rows = group(&HashMap::new(), &ProcReader::default().read(), 1, 1);
    rows.into_iter().filter(|r| !r.protected).max_by_key(|r| r.mem).map(|r| (r.display, r.mem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_warns_once_when_memory_stays_nearly_full() {
        let mut w = MemoryWatch::default();
        let said: Vec<bool> = [95, 80, 95, 95, 95, 95, 97].into_iter().map(|p| w.step(p, 1000)).collect();
        assert_eq!(said, [false, false, false, false, true, false, false], "three looks in a row, then quiet");
    }

    #[test]
    fn it_warns_again_only_after_it_got_better_and_a_while_later() {
        let mut w = MemoryWatch::default();
        let full = |w: &mut MemoryWatch, now| (0..5).any(|_| w.step(94, now));
        assert!(full(&mut w, 0));
        assert!(!full(&mut w, 2 * QUIET_MS), "still as full as it was");
        w.step(80, 10);
        assert!(!full(&mut w, QUIET_MS - 1), "too soon");
        w.step(80, 10);
        assert!(full(&mut w, QUIET_MS));
    }

    #[test]
    fn some_app_has_the_most() {
        assert!(largest().is_some_and(|(name, mem)| !name.is_empty() && mem > 0));
    }
}
