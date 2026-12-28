//! Which keys the switcher takes. A low-level keyboard hook sees every key on
//! the system before anyone else, so this only decides and passes on; the
//! work is done by the switcher's own thread (see `worker`).
//!
//! No key may ever seem held down: a press that was taken takes its release
//! too, and a release whose press got through always gets through.
//!
//! Nothing here waits. As Alt goes down the worker is asked whether it may
//! open; without an answer by the time Tab comes, its last one counts. A
//! worker that stops answering loses the keyboard (see `Line::stuck`).
//!
//! Only one switcher is ever on the screen: once Windows got a Tab, it keeps
//! them all until Alt comes up.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_UP, PostThreadMessageW, WM_APP};

/// What the worker is told (its thread message is `SAY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Say {
    /// Alt+Tab, or the key above Tab for the windows of one app.
    Start { back: bool, same: bool },
    /// Tab again; `held`: the key repeats by itself.
    Step { back: bool, held: bool },
    /// Any other key while it is open.
    Key { vk: u16, scan: u16, shift: bool },
    /// Alt was let go.
    Commit,
    /// Alt went down: is the worker there, and may it open? It answers with
    /// this number.
    Ready(u32),
    /// Three fingers on the touchpad (see `touch`): as Alt+Tab, but nobody
    /// holds Alt.
    Swipe { back: bool },
}

pub const SAY: u32 = WM_APP + 1;

impl Say {
    pub fn pack(self) -> (usize, isize) {
        match self {
            Say::Start { back, same } => (1, isize::from(back) | isize::from(same) << 1),
            Say::Step { back, held } => (2, isize::from(back) | isize::from(held) << 1),
            Say::Key { vk, scan, shift } => (3, isize::from(shift) | (vk as isize) << 1 | (scan as isize) << 17),
            Say::Commit => (4, 0),
            Say::Ready(n) => (5, n as isize),
            Say::Swipe { back } => (6, isize::from(back)),
        }
    }

    pub fn unpack(kind: usize, v: isize) -> Option<Say> {
        let (a, b) = (v & 1 != 0, v & 2 != 0);
        Some(match kind {
            1 => Say::Start { back: a, same: b },
            2 => Say::Step { back: a, held: b },
            3 => Say::Key { shift: a, vk: (v >> 1) as u16, scan: (v >> 17) as u16 },
            4 => Say::Commit,
            5 => Say::Ready(v as u32),
            6 => Say::Swipe { back: a },
            _ => return None,
        })
    }
}

const TAB: u32 = 0x09;
/// The key above Tab, whatever is printed on it.
const ABOVE_TAB: u32 = 0x29;

#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    pub shift: bool,
    /// Ctrl or Win: Windows' own key combinations.
    pub other: bool,
}

/// One key as the hook gets it.
#[derive(Clone, Copy, Debug)]
pub struct Press {
    pub vk: u32,
    pub scan: u32,
    pub up: bool,
    pub alt: bool,
}

fn is_alt(vk: u32) -> bool {
    matches!(vk, 0x12 | 0xA4 | 0xA5)
}

/// Keys that keep their meaning while it is open: the modifiers, Print
/// Screen, the media keys, and keys that mean nothing.
fn passes(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C | 0x2C | 0x14 | 0xA6..=0xB7 | 0xE8 | 0xFF | 0xE7)
}

/// The keys whose press was taken and that are still down.
#[derive(Default)]
pub struct Keys {
    taken: Vec<u32>,
    /// Those whose press an app has: it gets the release too, whatever
    /// happened in between (Tab held down before Alt).
    through: Vec<u32>,
    /// Windows' own switcher got a Tab, and is open until Alt comes up.
    windows: bool,
}

impl Keys {
    /// Whether this key goes no further, and what the worker hears. `open`
    /// is whether the switcher is; `may` whether it can open now.
    pub fn press(&mut self, k: Press, open: bool, mods: impl Fn() -> Mods, may: impl Fn(bool) -> bool) -> (bool, Option<Say>) {
        let (taken, say) = self.decide(k, open, mods, may);
        if !k.up && !taken {
            self.let_through(k.vk);
            self.windows |= k.alt && k.vk == TAB;
        }
        if is_alt(k.vk) && k.up {
            self.windows = false;
        }
        (taken, say)
    }

    fn let_through(&mut self, vk: u32) {
        self.taken.retain(|t| *t != vk);
        if !self.through.contains(&vk) {
            self.through.push(vk);
        }
    }

    fn decide(&mut self, k: Press, open: bool, mods: impl Fn() -> Mods, may: impl Fn(bool) -> bool) -> (bool, Option<Say>) {
        if k.up {
            if let Some(i) = self.through.iter().position(|t| *t == k.vk) {
                self.through.swap_remove(i);
                self.taken.retain(|t| *t != k.vk);
            } else if let Some(i) = self.taken.iter().position(|t| *t == k.vk) {
                self.taken.swap_remove(i);
                return (true, None);
            }
            return (false, (open && is_alt(k.vk)).then_some(Say::Commit));
        }
        let held = self.taken.contains(&k.vk);
        let (tab, same) = (k.vk == TAB, k.scan == ABOVE_TAB);
        if !open {
            if held {
                // Still down from before it closed.
                return (true, None);
            }
            if !k.alt || !(tab || same) {
                return (false, None);
            }
            let m = mods();
            if m.other || self.windows || !may(same) {
                return (false, None);
            }
            self.taken.push(k.vk);
            return (true, Some(Say::Start { back: m.shift, same }));
        }
        if passes(k.vk) {
            return (false, None);
        }
        if !held {
            self.taken.push(k.vk);
        }
        let shift = mods().shift;
        (true, Some(if tab || same { Say::Step { back: shift, held } } else { Say::Key { vk: k.vk as u16, scan: k.scan as u16, shift } }))
    }
}

/// A key that waits longer than this for the worker (ms) finds it stuck.
const STUCK_MS: u64 = 250;

/// What the hook and the worker know of each other.
pub struct Line {
    /// The worker's thread; 0 while there is none.
    pub worker: AtomicU32,
    /// The choice that is going on, by number; 0: none. The hook or the
    /// touchpad begins one. The hook ends it as Alt comes up, without waiting for the worker, so
    /// the keyboard is free again whatever that one does.
    open: AtomicU32,
    /// The newest choice, going on or not.
    newest: AtomicU32,
    /// The last time Alt went down, by number, and the last one answered.
    asked: AtomicU32,
    answered: AtomicU32,
    /// A fullscreen game held the screen when the worker last looked.
    game: AtomicBool,
    /// Something went to the worker at this time and it hasn't got to the end
    /// of its messages since; 0: it has.
    waiting: AtomicU64,
}

impl Line {
    pub const fn new() -> Self {
        Line { worker: AtomicU32::new(0), open: AtomicU32::new(0), newest: AtomicU32::new(0), asked: AtomicU32::new(0), answered: AtomicU32::new(0), game: AtomicBool::new(false), waiting: AtomicU64::new(0) }
    }

    pub fn is_open(&self, n: u32) -> bool {
        n != 0 && self.open.load(Ordering::Acquire) == n
    }

    /// Choice `n` is over; a newer one stays.
    pub fn close(&self, n: u32) {
        let _ = self.open.compare_exchange(n, 0, Ordering::AcqRel, Ordering::Relaxed);
    }

    /// The worker is there and may open.
    pub fn answer(&self, n: u32) {
        self.answered.store(n, Ordering::Release);
    }

    /// Whether a game holds the screen, whose keys stay Windows'.
    pub fn set_game(&self, on: bool) {
        self.game.store(on, Ordering::Release);
    }

    /// The worker has dealt with every message.
    pub fn caught_up(&self) {
        self.waiting.store(0, Ordering::Release);
    }

    /// The worker ends; a newer one stays.
    pub fn gone(&self, id: u32) {
        if self.worker.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            self.open.store(0, Ordering::Release);
            self.caught_up();
        }
    }

    fn stuck(&self, now: u64) -> bool {
        let since = self.waiting.load(Ordering::Acquire);
        since != 0 && now.saturating_sub(since) > STUCK_MS
    }

    /// It may open. A worker that hasn't got to this Alt yet (a busy PC, a
    /// quick hand) still gets the key: it is dealt with a moment later.
    pub fn ready(&self) -> bool {
        let n = self.asked.load(Ordering::Relaxed);
        self.worker.load(Ordering::Relaxed) != 0 && n != 0 && (self.answered.load(Ordering::Acquire) == n || !self.game.load(Ordering::Acquire))
    }

    fn send(&self, say: Say, n: u32, now: u64) -> bool {
        let id = self.worker.load(Ordering::Relaxed);
        let (a, b) = say.pack();
        let _ = self.waiting.compare_exchange(0, now.max(1), Ordering::AcqRel, Ordering::Relaxed);
        // The number of the choice goes with it.
        let told = id != 0 && unsafe { PostThreadMessageW(id, SAY, WPARAM(a | (n as usize) << 8), LPARAM(b)) }.is_ok();
        if !told {
            self.caught_up();
        }
        told
    }

    /// The number of a new choice.
    fn next(&self) -> u32 {
        let after = |n: u32| (n.wrapping_add(1) & 0xFF_FFFF).max(1);
        after(self.newest.try_update(Ordering::AcqRel, Ordering::Acquire, |n| Some(after(n))).unwrap_or_default())
    }

    /// Opens it without the keyboard; its number. None: it is open already,
    /// a game holds the screen, or nobody is there.
    pub fn begin(&self, say: Say, now: u64) -> Option<u32> {
        if self.worker.load(Ordering::Relaxed) == 0 || self.game.load(Ordering::Acquire) || self.stuck(now) {
            return None;
        }
        let n = self.next();
        self.open.compare_exchange(0, n, Ordering::AcqRel, Ordering::Relaxed).ok()?;
        if !self.send(say, n, now) {
            self.close(n);
            return None;
        }
        Some(n)
    }

    /// Something for choice `n`, while it goes on.
    pub fn tell(&self, say: Say, n: u32, now: u64) {
        if self.is_open(n) {
            self.send(say, n, now);
        }
    }

    /// One key: whether it goes no further. Never waits. `nothing` presses
    /// the key that means nothing.
    pub fn hear(&self, keys: &mut Keys, k: Press, now: u64, mods: impl Fn() -> Mods, may: impl Fn(bool) -> bool, nothing: impl FnOnce()) -> bool {
        let mut n = self.open.load(Ordering::Acquire);
        let stuck = self.stuck(now);
        if n != 0 && stuck {
            // It gets no more keys, and ends its choice when it wakes.
            self.close(n);
            n = 0;
        }
        if is_alt(k.vk) && !k.up && !keys.through.contains(&k.vk) {
            let ask = self.asked.load(Ordering::Relaxed).wrapping_add(1).max(1);
            self.asked.store(ask, Ordering::Relaxed);
            self.send(Say::Ready(ask), 0, now);
        }
        let (taken, say) = keys.press(k, n != 0, mods, |same| !stuck && self.ready() && may(same));
        let Some(say) = say else { return taken };
        if let Say::Start { .. } = say {
            n = self.next();
            self.open.store(n, Ordering::Release);
        }
        let told = self.send(say, n, now);
        if say == Say::Commit || !told {
            // After it was sent: who sees it closed finds the reason waiting.
            self.close(n);
        }
        if !told {
            // Nobody there: Windows' own switcher gets the key.
            if taken && !k.up {
                keys.let_through(k.vk);
                keys.windows |= k.vk == TAB;
            }
            return false;
        }
        if let Say::Start { .. } = say {
            // Alt let go after nothing else would open the app's menu.
            nothing();
        }
        taken
    }
}

pub static LINE: Line = Line::new();
/// Alt and the key above Tab are taken as well.
pub static SAME_APP: AtomicBool = AtomicBool::new(true);

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

thread_local! {
    static KEYS: RefCell<Keys> = RefCell::default();
}

pub unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let press = Press { vk: k.vkCode, scan: k.scanCode, up: k.flags.0 & LLKHF_UP.0 != 0, alt: k.flags.0 & LLKHF_ALTDOWN.0 != 0 };
        let mods = || Mods { shift: down(VK_SHIFT), other: down(VK_CONTROL) || down(VK_LWIN) || down(VK_RWIN) };
        let may = |same: bool| (!same || SAME_APP.load(Ordering::Relaxed)) && !super::failed_lately();
        // The key that means nothing comes through here too, before this
        // returns: the keys are not borrowed by then.
        let mut nothing = false;
        let taken = KEYS.with_borrow_mut(|keys| LINE.hear(keys, press, crate::ui::glide::now_ms(), mods, may, || nothing = true));
        if nothing {
            crate::taskbar::numkeys::press_nothing();
        }
        if taken {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT: u32 = 0xA4;

    /// Feeds keys as the hook would, with the switcher opening and closing.
    struct Board {
        keys: Keys,
        open: bool,
        shift: bool,
        other: bool,
        may: bool,
        alt: bool,
    }

    impl Board {
        fn new() -> Self {
            Self { keys: Keys::default(), open: false, shift: false, other: false, may: true, alt: true }
        }

        fn key(&mut self, vk: u32, up: bool) -> (bool, Option<Say>) {
            let m = Mods { shift: self.shift, other: self.other };
            let may = self.may;
            let scan = if vk == 0xC0 { ABOVE_TAB } else { 0 };
            let r = self.keys.press(Press { vk, scan, up, alt: self.alt }, self.open, || m, |_| may);
            match r.1 {
                Some(Say::Start { .. }) => self.open = true,
                Some(Say::Commit) => self.open = false,
                _ => {}
            }
            r
        }
    }

    #[test]
    fn alt_tab_starts_steps_and_commits_and_alt_itself_is_never_taken() {
        let mut b = Board::new();
        assert_eq!(b.key(TAB, false), (true, Some(Say::Start { back: false, same: false })));
        assert_eq!(b.key(TAB, true), (true, None));
        assert_eq!(b.key(TAB, false), (true, Some(Say::Step { back: false, held: false })));
        assert_eq!(b.key(TAB, false), (true, Some(Say::Step { back: false, held: true })), "it repeats");
        b.shift = true;
        assert_eq!(b.key(TAB, true), (true, None));
        assert_eq!(b.key(TAB, false), (true, Some(Say::Step { back: true, held: false })));
        assert_eq!(b.key(ALT, true), (false, Some(Say::Commit)));
        // Tab came up after Alt: its press was taken, so is this.
        assert_eq!(b.key(TAB, true), (true, None));
        assert!(b.keys.taken.is_empty());
    }

    #[test]
    fn shift_goes_backwards_from_the_first_press() {
        let mut b = Board { shift: true, ..Board::new() };
        assert_eq!(b.key(TAB, false).1, Some(Say::Start { back: true, same: false }));
    }

    #[test]
    fn the_key_above_tab_is_for_one_apps_windows() {
        let mut b = Board::new();
        assert_eq!(b.key(0xC0, false).1, Some(Say::Start { back: false, same: true }));
        assert_eq!(b.key(0xC0, true), (true, None));
        assert_eq!(b.key(0xC0, false).1, Some(Say::Step { back: false, held: false }));
    }

    #[test]
    fn windows_keeps_what_is_its_own() {
        for b in [Board { alt: false, ..Board::new() }, Board { other: true, ..Board::new() }, Board { may: false, ..Board::new() }] {
            let mut b = b;
            assert_eq!(b.key(TAB, false), (false, None));
            assert_eq!(b.key(TAB, true), (false, None), "and its release");
        }
        let mut b = Board::new();
        assert_eq!(b.key(0x46, false), (false, None), "Alt+F is the app's");
    }

    #[test]
    fn once_windows_switcher_is_open_ours_stays_away_until_alt_comes_up() {
        let mut b = Board { may: false, ..Board::new() };
        assert_eq!(b.key(TAB, false), (false, None));
        assert_eq!(b.key(TAB, true), (false, None));
        b.may = true;
        for _ in 0..3 {
            assert_eq!(b.key(TAB, false), (false, None), "never both");
            assert_eq!(b.key(TAB, true), (false, None));
        }
        assert_eq!(b.key(ALT, true), (false, None));
        assert!(matches!(b.key(TAB, false), (true, Some(Say::Start { .. }))), "the next one is ours");
        // A plain Tab in a form says nothing about the next Alt+Tab.
        let mut b = Board { alt: false, ..Board::new() };
        b.key(TAB, false);
        b.key(TAB, true);
        b.alt = true;
        assert!(b.key(TAB, false).0);
    }

    #[test]
    fn a_release_whose_press_got_through_gets_through() {
        let mut b = Board::new();
        // F was down before.
        b.key(TAB, false);
        assert_eq!(b.key(0x46, true), (false, None));
        assert!(matches!(b.key(0x46, false), (true, Some(Say::Key { vk: 0x46, .. }))));
        // Closed with the mouse while the key is down: its release goes too.
        b.open = false;
        assert_eq!(b.key(0x46, false), (true, None), "its repeats write nothing into the app");
        assert_eq!(b.key(0x46, true), (true, None));
        assert_eq!(b.key(0x46, false), (false, None), "the next one is the app's");
    }

    #[test]
    fn volume_and_print_screen_still_work_while_it_is_open() {
        let mut b = Board::new();
        b.key(TAB, false);
        for vk in [0xAF, 0x2C, 0xA0, 0xE8] {
            assert_eq!(b.key(vk, false), (false, None), "{vk:x}");
        }
    }

    /// Whatever is pressed in whatever order, in the end nothing is held.
    #[test]
    fn no_key_is_ever_left_held() {
        let mut seed = 77u32;
        let mut rnd = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let all = [TAB, 0x46, 0x1B, 0x25, 0xC0, 0xAF, 0xA0, ALT];
        for _ in 0..400 {
            let mut b = Board::new();
            // What the hook let through, by key: down or not.
            let mut world = std::collections::HashMap::new();
            let mut real = std::collections::HashSet::new();
            for _ in 0..40 {
                let vk = all[rnd(all.len() as u32) as usize];
                let up = real.contains(&vk) && rnd(3) > 0;
                if up { real.remove(&vk) } else { real.insert(vk) };
                if rnd(9) == 0 {
                    b.open = false;
                }
                b.alt = real.contains(&ALT);
                let (taken, _) = b.key(vk, up);
                if !taken {
                    world.insert(vk, !up);
                }
            }
            for vk in real.drain().collect::<Vec<_>>() {
                if !b.key(vk, true).0 {
                    world.insert(vk, false);
                }
            }
            assert!(world.values().all(|down| !down), "{world:?}");
            assert!(b.keys.taken.is_empty());
        }
    }

    #[test]
    fn what_is_said_survives_the_way() {
        for s in [
            Say::Start { back: true, same: false }, Say::Start { back: false, same: true }, Say::Step { back: true, held: true },
            Say::Key { vk: 0xBF, scan: 0x135, shift: true }, Say::Key { vk: 0x41, scan: 0x1E, shift: false }, Say::Commit, Say::Ready(7), Say::Swipe { back: false }, Say::Swipe { back: true },
        ] {
            let (a, b) = s.pack();
            assert_eq!(Say::unpack(a, b), Some(s));
        }
        assert_eq!(Say::unpack(0, 0), None);
    }
}
