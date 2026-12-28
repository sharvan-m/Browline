//! Whether the switcher still answers, looked at from outside by the
//! watchdog. A swipe needs three threads: the one that hears the touchpad,
//! the one that switches and the main one, which draws. Each has a window,
//! and a message that asks nothing is put to it. When one says nothing for
//! about five seconds, Windows gets its three-finger swipes back until all
//! of them answer again.

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE, IsWindow, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_NULL,
};
use windows::core::{PCWSTR, w};

use super::swipes;
use crate::log;

pub const TOUCH: PCWSTR = w!("Browline touchpad");
pub const WORKER: PCWSTR = w!("Browline switcher");

/// How long it says nothing before it counts as frozen (ms).
const FROZEN: u64 = 5000;
/// Between two looks, and once one went unanswered.
const NAP: u64 = 2000;
const NAP_IN_DOUBT: u64 = 500;
/// How long one look waits for an answer.
const ANSWER: u64 = 1000;
/// This much later than planned, the PC slept or was far too busy; so long
/// after that nothing counts, while everything wakes up.
const SLEPT: u64 = 3000;
const WAKING: u64 = 10_000;
/// Nobody at the PC for this long: nobody swipes, and nothing is asked.
const AWAY: u32 = 10_000;

/// An unseen window by which a thread can be asked; it goes with the value.
pub struct Ear(pub HWND);

impl Ear {
    pub fn new(name: PCWSTR) -> windows::core::Result<Ear> {
        unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), name, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }.map(Ear)
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Nothing,
    /// Frozen: Windows' swipes come back.
    GiveBack,
    /// It answers again.
    TakeAgain,
}

#[derive(Default)]
struct Pulse {
    /// When the last look ended.
    last: Option<u64>,
    /// Unanswered since.
    silent: Option<u64>,
    /// Nothing counts before this.
    waking: u64,
    /// Windows has its swipes for now.
    given: bool,
}

impl Pulse {
    fn calm(&self) -> bool {
        self.silent.is_none() && !self.given
    }

    fn nap(&self) -> u64 {
        if self.silent.is_some() { NAP_IN_DOUBT } else { NAP }
    }

    /// Nothing was asked this time.
    fn skip(&mut self, now: u64) {
        self.last = Some(now);
    }

    /// A look from `began` to `now`.
    fn seen(&mut self, answered: bool, began: u64, now: u64) -> Next {
        let slept = self.last.is_some_and(|l| began.saturating_sub(l) > self.nap() + SLEPT) || now.saturating_sub(began) > ANSWER + SLEPT;
        self.last = Some(now);
        if slept {
            self.silent = None;
            self.waking = now + WAKING;
        }
        if answered {
            self.silent = None;
            return if self.given { Next::TakeAgain } else { Next::Nothing };
        }
        if self.given || now < self.waking {
            return Next::Nothing;
        }
        if now.saturating_sub(*self.silent.get_or_insert(began)) < FROZEN {
            return Next::Nothing;
        }
        self.silent = None;
        Next::GiveBack
    }
}

/// Whether all three threads of `pid` answer. One that isn't there is not
/// frozen.
fn answers(pid: u32) -> bool {
    [(None, super::window::CLASS, PCWSTR::null()), (Some(HWND_MESSAGE), w!("STATIC"), TOUCH), (Some(HWND_MESSAGE), w!("STATIC"), WORKER)]
        .into_iter()
        .all(|(parent, class, name)| find(parent, class, name, pid).is_none_or(replies))
}

fn find(parent: Option<HWND>, class: PCWSTR, name: PCWSTR, pid: u32) -> Option<HWND> {
    let mut after = None;
    loop {
        let h = unsafe { FindWindowExW(parent, after, class, name) }.ok().filter(|h| !h.is_invalid())?;
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(h, Some(&mut owner)) };
        if owner == pid {
            return Some(h);
        }
        after = Some(h);
    }
}

fn replies(h: HWND) -> bool {
    let r = unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, ANSWER as u32, None) };
    // Gone in the meantime: switched off, not frozen.
    r.0 != 0 || !unsafe { IsWindow(Some(h)) }.as_bool()
}

/// Until `process` (`pid`) ends.
pub fn watch(process: HANDLE, pid: u32) {
    let now = || unsafe { GetTickCount64() };
    // A watchdog before this one may have lent them.
    let mut p = Pulse { given: swipes::lent(), ..Pulse::default() };
    while unsafe { WaitForSingleObject(process, p.nap() as u32) } == WAIT_TIMEOUT {
        let began = now();
        if p.calm() && (crate::screentime::watch::idle_ms() > AWAY || !swipes::taken()) {
            p.skip(began);
            continue;
        }
        let answered = answers(pid);
        match p.seen(answered, began, now()) {
            Next::Nothing => {}
            Next::GiveBack => {
                p.given = swipes::lend();
                if p.given {
                    log::keep("three-finger swipes: Browline doesn't answer; back to Windows for now");
                }
            }
            // Until the shell has heard it.
            Next::TakeAgain => p.given = !swipes::take_again(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Looks one after the other, each unanswered one waiting its second.
    struct Clock {
        p: Pulse,
        t: u64,
    }

    impl Clock {
        fn new() -> Clock {
            Clock { p: Pulse::default(), t: 1_000_000 }
        }

        fn look(&mut self, answered: bool) -> Next {
            self.t += self.p.nap();
            let began = self.t;
            self.t += if answered { 0 } else { ANSWER };
            let n = self.p.seen(answered, began, self.t);
            match n {
                Next::GiveBack => self.p.given = true,
                Next::TakeAgain => self.p.given = false,
                Next::Nothing => {}
            }
            n
        }

        /// How long it is silent until Windows has its swipes back.
        fn freeze(&mut self) -> u64 {
            let since = self.t;
            while self.look(false) != Next::GiveBack {
                assert!(self.t - since < 60_000, "never");
            }
            self.t - since
        }
    }

    #[test]
    fn a_freeze_gives_them_back_after_about_five_seconds_and_once_only() {
        let mut c = Clock::new();
        assert_eq!(c.look(true), Next::Nothing);
        let took = c.freeze();
        assert!((FROZEN..=FROZEN + NAP + ANSWER + NAP_IN_DOUBT).contains(&took), "{took} ms");
        assert!((0..50).all(|_| c.look(false) == Next::Nothing));
        assert_eq!(c.look(true), Next::TakeAgain);
        assert_eq!(c.look(true), Next::Nothing);
        c.freeze();
    }

    #[test]
    fn a_short_busy_moment_is_no_freeze() {
        let mut c = Clock::new();
        for _ in 0..20 {
            assert!((0..3).all(|_| c.look(false) == Next::Nothing));
            assert_eq!(c.look(true), Next::Nothing);
        }
    }

    #[test]
    fn sleep_and_waking_up_are_no_freeze() {
        // Asleep between two looks, right after an unanswered one.
        let mut c = Clock::new();
        c.look(false);
        c.t += 8 * 3_600_000;
        assert_eq!(c.look(false), Next::Nothing);
        assert_eq!(c.look(false), Next::Nothing, "it is still waking up");
        assert_eq!(c.look(true), Next::Nothing);
        // Asleep while it waited for an answer.
        let mut c = Clock::new();
        c.look(true);
        assert_eq!(c.p.seen(false, c.t + NAP, c.t + 3_600_000), Next::Nothing);
        c.t += 3_600_000;
        assert_eq!(c.look(false), Next::Nothing);
        // One that stays frozen after that is noticed all the same.
        assert!(c.freeze() >= FROZEN);
    }

    #[test]
    fn away_or_locked_nothing_is_asked_and_that_is_no_gap() {
        let mut c = Clock::new();
        for _ in 0..1000 {
            c.t += NAP;
            let t = c.t;
            c.p.skip(t);
        }
        assert!(c.freeze() <= FROZEN + NAP + ANSWER + NAP_IN_DOUBT);
    }

    /// Two real threads with unseen windows, one of them stuck.
    #[test]
    fn a_stuck_thread_is_told_from_one_that_answers() {
        use std::sync::mpsc::channel;
        use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, PostThreadMessageW, WM_QUIT};
        let (tx, rx) = channel();
        let (go, stuck) = channel::<()>();
        let a = std::thread::spawn({
            let tx = tx.clone();
            move || {
                let e = Ear::new(w!("Browline test, answers")).unwrap();
                tx.send((0, e.0.0 as isize, unsafe { windows::Win32::System::Threading::GetCurrentThreadId() })).unwrap();
                let mut m = MSG::default();
                while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {}
            }
        });
        let b = std::thread::spawn(move || {
            let e = Ear::new(w!("Browline test, stuck")).unwrap();
            tx.send((1, e.0.0 as isize, 0)).unwrap();
            let _ = stuck.recv();
        });
        let mut got = [rx.recv().unwrap(), rx.recv().unwrap()];
        got.sort();
        let h = |i: usize| HWND(got[i].1 as *mut _);
        assert_eq!(find(Some(HWND_MESSAGE), w!("STATIC"), w!("Browline test, answers"), std::process::id()), Some(h(0)));
        assert_eq!(find(Some(HWND_MESSAGE), w!("STATIC"), w!("Browline test, answers"), 4), None, "another program's");
        assert!(replies(h(0)) && !replies(h(1)));
        go.send(()).unwrap();
        b.join().unwrap();
        assert!(replies(h(1)), "gone is not frozen");
        unsafe { PostThreadMessageW(got[0].2, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        a.join().unwrap();
    }
}
