//! What a press of a button that opens and closes something is for.
//!
//! A press can be handled late, when the PC is busy, and people press again
//! when nothing seems to happen. So a press never just turns things round: it
//! asks for the opposite of what was on the screen when it was made. Presses
//! that pile up all ask for the same, and the newest has the last word.

use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::GetMessageTime;

/// Which thing is open now, was before, and since when. `T` names it (a tab).
#[derive(Debug)]
pub struct Turns<T> {
    before: Option<T>,
    at: u64,
    /// The last press that was acted on: for what, when it was made, and
    /// whether that was to open.
    acted: Option<(T, u64, bool)>,
}

impl<T> Default for Turns<T> {
    fn default() -> Turns<T> {
        Turns { before: None, at: 0, acted: None }
    }
}

impl<T: Copy + PartialEq> Turns<T> {
    /// What is open changed at `now`; `before` was open until then.
    pub fn changed(&mut self, before: Option<T>, now: u64) {
        (self.before, self.at) = (before, now);
    }

    /// Whether a press made at `pressed` is to open `what` (else to close
    /// it), when `open` is what is open now. `double`: Windows' double-click
    /// time.
    pub fn wants_open(&self, what: T, open: Option<T>, pressed: u64, double: u64) -> bool {
        // The second press of a double-click is part of the first.
        if let Some((w, t, opened)) = self.acted
            && w == what
            && pressed.saturating_sub(t) <= double
        {
            return opened;
        }
        let seen = if pressed <= self.at { self.before } else { open };
        seen != Some(what)
    }

    /// A press made at `pressed` was acted on.
    pub fn acted(&mut self, what: T, pressed: u64, opened: bool) {
        // Not for the second of a double-click: a third later is its own.
        if self.acted.is_none_or(|(w, _, o)| w != what || o != opened) {
            self.acted = Some((what, pressed, opened));
        }
    }
}

/// Now, on the clock presses are compared by (ms since the PC started).
pub fn now() -> u64 {
    unsafe { GetTickCount64() }
}

/// Windows' double-click time (ms).
pub fn double_click_ms() -> u64 {
    u64::from(unsafe { GetDoubleClickTime() })
}

/// When the message being handled was made, on `GetTickCount64`'s clock.
pub fn message_time() -> u64 {
    let now = unsafe { GetTickCount64() };
    made_at(now, unsafe { GetMessageTime() } as u32)
}

/// `at` is on the 32-bit clock, which starts over every 49 days.
fn made_at(now: u64, at: u32) -> u64 {
    let ago = (now as u32).wrapping_sub(at);
    // A little ahead: the two clocks aren't read at the same moment.
    if ago > u32::MAX / 2 { now } else { now.saturating_sub(u64::from(ago)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOUBLE: u64 = 500;

    /// What is open after presses made at `times`, all handled at `late`,
    /// one after another; `open` is what was open.
    fn after(open: bool, times: &[u64], late: u64) -> bool {
        let mut turns = Turns::default();
        let mut now = open.then_some('w');
        for (k, t) in times.iter().enumerate() {
            let want = turns.wants_open('w', now, *t, DOUBLE);
            if want != now.is_some() {
                turns.changed(now, late + k as u64);
                now = want.then_some('w');
            }
            turns.acted('w', *t, want);
        }
        now.is_some()
    }

    #[test]
    fn presses_that_piled_up_open_it_once() {
        // Nothing for 3 s, pressed again, and again.
        assert!(after(false, &[1_000, 3_000], 4_000));
        assert!(after(false, &[1_000, 2_000, 3_000], 4_000));
        // The same when it was open and they meant to close it.
        assert!(!after(true, &[1_000, 3_000], 4_000));
        assert!(!after(true, &[1_000, 2_000, 3_000], 4_000));
    }

    #[test]
    fn a_double_click_leaves_it_open_and_a_slow_second_click_closes_it() {
        let mut t = Turns::default();
        assert!(t.wants_open('w', None, 1_000, DOUBLE));
        t.changed(None, 1_010);
        t.acted('w', 1_000, true);
        assert!(t.wants_open('w', Some('w'), 1_300, DOUBLE), "a double-click");
        t.acted('w', 1_300, true);
        assert!(!t.wants_open('w', Some('w'), 1_600, DOUBLE), "counted from the first");
    }

    #[test]
    fn another_button_is_not_part_of_the_double_click() {
        let mut t = Turns::default();
        t.changed(None, 1_010);
        t.acted('w', 1_000, true);
        assert!(t.wants_open('s', Some('w'), 1_200, DOUBLE), "goes over to it");
        t.changed(Some('w'), 1_210);
        t.acted('s', 1_200, true);
        assert!(t.wants_open('w', Some('s'), 1_300, DOUBLE), "and back");
    }

    #[test]
    fn a_press_that_crosses_its_closing_is_still_to_close() {
        let mut t = Turns::default();
        // It closed by itself between the press and its handling.
        t.changed(Some('w'), 5_000);
        assert!(!t.wants_open('w', None, 4_990, DOUBLE));
        assert!(t.wants_open('w', None, 5_010, DOUBLE));
        // Another tab was open: the press was to open this one.
        t.changed(Some('m'), 6_000);
        assert!(t.wants_open('w', None, 5_990, DOUBLE));
    }

    #[test]
    fn the_message_clock_starts_over_without_harm() {
        let day50 = u64::from(u32::MAX) + 1_000;
        assert_eq!(made_at(day50, u32::MAX - 99), day50 - 1_099);
        assert_eq!(made_at(5_000, 4_000), 4_000);
        assert_eq!(made_at(5_000, 5_016), 5_000, "never in the future");
    }
}
