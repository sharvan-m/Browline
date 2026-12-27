//! Which keys the switcher takes. A low-level keyboard hook sees every key on
//! the system before anyone else, so this only decides and passes on; the
//! work is done by the switcher's own thread (see `worker`).
//!
//! No key may ever seem held down: a press that was taken takes its release
//! too, and a release whose press got through always gets through.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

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
}

pub const SAY: u32 = WM_APP + 1;

impl Say {
    pub fn pack(self) -> (usize, isize) {
        match self {
            Say::Start { back, same } => (1, isize::from(back) | isize::from(same) << 1),
            Say::Step { back, held } => (2, isize::from(back) | isize::from(held) << 1),
            Say::Key { vk, scan, shift } => (3, isize::from(shift) | (vk as isize) << 1 | (scan as isize) << 17),
            Say::Commit => (4, 0),
        }
    }

    pub fn unpack(kind: usize, v: isize) -> Option<Say> {
        let (a, b) = (v & 1 != 0, v & 2 != 0);
        Some(match kind {
            1 => Say::Start { back: a, same: b },
            2 => Say::Step { back: a, held: b },
            3 => Say::Key { shift: a, vk: (v >> 1) as u16, scan: (v >> 17) as u16 },
            4 => Say::Commit,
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
}

impl Keys {
    /// Whether this key goes no further, and what the worker hears. `open`
    /// is whether the switcher is; `may` whether it can open now.
    pub fn press(&mut self, k: Press, open: bool, mods: impl Fn() -> Mods, may: impl Fn(bool) -> bool) -> (bool, Option<Say>) {
        let (taken, say) = self.decide(k, open, mods, may);
        if !k.up && !taken {
            self.let_through(k.vk);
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
            if m.other || !may(same) {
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

/// The worker's thread; 0 while there is none.
pub static WORKER: AtomicU32 = AtomicU32::new(0);
/// A choice is going on. The hook sets it, the worker clears it.
pub static OPEN: AtomicBool = AtomicBool::new(false);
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
        let open = OPEN.load(Ordering::Acquire);
        let mods = || Mods { shift: down(VK_SHIFT), other: down(VK_CONTROL) || down(VK_LWIN) || down(VK_RWIN) };
        let may = |same: bool| {
            WORKER.load(Ordering::Relaxed) != 0
                && (!same || SAME_APP.load(Ordering::Relaxed))
                && !super::failed_lately()
                && !crate::monitors::game_holds_screen()
        };
        let (mut taken, say) = KEYS.with_borrow_mut(|keys| keys.press(press, open, mods, may));
        if let Some(say) = say {
            let (a, b) = say.pack();
            if let Say::Start { .. } = say {
                OPEN.store(true, Ordering::Release);
                // Alt let go after nothing else would open the app's menu.
                crate::taskbar::numkeys::press_nothing();
            }
            let told = unsafe { PostThreadMessageW(WORKER.load(Ordering::Relaxed), SAY, WPARAM(a), LPARAM(b)) };
            if told.is_err() {
                // Nobody there: Windows' own switcher gets the key.
                OPEN.store(false, Ordering::Release);
                KEYS.with_borrow_mut(|keys| keys.let_through(press.vk));
                taken = false;
            }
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
            Say::Key { vk: 0xBF, scan: 0x135, shift: true }, Say::Key { vk: 0x41, scan: 0x1E, shift: false }, Say::Commit,
        ] {
            let (a, b) = s.pack();
            assert_eq!(Say::unpack(a, b), Some(s));
        }
        assert_eq!(Say::unpack(0, 0), None);
    }
}
