//! A focus session: a countdown that fills the glasses on the closed island,
//! first the left lens, then the right one. UI thread only.

use std::cell::Cell;

use crate::events::{AppEvent, EventSender};
use crate::widgets::timer::{self, State, Timer, now_ms};

/// The minutes of a session nobody gave a length.
pub const USUAL: u32 = 25;
/// The longest one (minutes).
pub const MOST: u32 = 600;

thread_local! {
    static SESSION: Cell<Timer> = const { Cell::new(Timer { state: State::Idle, minutes: 0, run: 0 }) };
}

pub fn start(minutes: u32, tx: EventSender) {
    let t = SESSION.get().start(minutes.clamp(1, MOST), now_ms());
    SESSION.set(t);
    timer::wait(t, tx, AppEvent::FocusEnded);
}

pub fn stop() {
    SESSION.set(SESSION.get().stop());
}

/// The wait begun as `run` is over: the session's minutes, unless it was
/// stopped or started again since.
pub fn ended(run: u64) -> Option<u32> {
    let t = SESSION.get().ended(run)?;
    stop();
    Some(t.minutes)
}

/// Whole minutes left; a started one counts.
pub fn minutes_left() -> Option<u32> {
    SESSION.get().left(now_ms()).map(|ms| ms.div_ceil(60_000) as u32)
}

/// How full the lenses are while there is a session.
pub fn lenses() -> Option<[f32; 2]> {
    let t = SESSION.get();
    t.left(now_ms()).map(|_| filled(1.0 - t.fraction(now_ms())))
}

/// `done` (0 to 1) of a session: the left lens is its first half.
fn filled(done: f32) -> [f32; 2] {
    [(done * 2.0).clamp(0.0, 1.0), (done * 2.0 - 1.0).clamp(0.0, 1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_left_lens_fills_before_the_right_one() {
        assert_eq!(filled(0.0), [0.0, 0.0]);
        assert_eq!(filled(0.25), [0.5, 0.0]);
        assert_eq!(filled(0.75), [1.0, 0.5]);
        assert_eq!(filled(1.0), [1.0, 1.0]);
    }

    #[test]
    fn a_session_ends_once_and_an_old_wait_ends_nothing() {
        SESSION.set(SESSION.get().start(25, now_ms()));
        let run = SESSION.get().run;
        assert_eq!(minutes_left(), Some(25));
        assert_eq!(ended(run + 1), None);
        assert_eq!(ended(run), Some(25));
        assert!(ended(run).is_none() && minutes_left().is_none() && lenses().is_none());
    }
}
