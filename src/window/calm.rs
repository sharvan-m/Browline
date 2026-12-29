//! While fingers swipe, and while Windows brings all windows back from the
//! desktop, Browline stays still: Windows asks and tells it about each one,
//! and whatever it did then would hold up the animation. It catches up once
//! that is over.

use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::System::SystemInformation::GetTickCount64;

/// Windows' own animation goes on for about this long after the fingers are
/// lifted, or after a window has come back.
const AFTER_MS: u64 = 350;

static UNTIL: AtomicU64 = AtomicU64::new(0);

/// From now on, and for a moment after the last time this was called.
pub fn keep() {
    UNTIL.fetch_max(unsafe { GetTickCount64() } + AFTER_MS, Ordering::Relaxed);
}

/// How long to wait yet (ms); `None` when nothing needs to wait.
pub fn left() -> Option<u32> {
    wait(UNTIL.load(Ordering::Relaxed), unsafe { GetTickCount64() })
}

fn wait(until: u64, now: u64) -> Option<u32> {
    // Windows' clock moves in steps of 16 ms.
    (until > now).then(|| (until - now) as u32 + 16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_ends_by_itself() {
        assert_eq!(wait(0, 5000), None);
        assert_eq!(wait(5350, 5000), Some(366));
        assert_eq!(wait(5350, 5350), None);
    }
}
