//! Win+1 to Win+9 for the dock's apps, in the dock's order (with Shift, a
//! new window), and Win+A for Adjust. Windows' own taskbar keeps these keys
//! even while hidden and counts by its own order, so one low-level keyboard
//! hook on a thread of its own takes them first. Every other key passes
//! straight through, and so do those Browline sends itself. Keys sent by
//! others count: a touchpad tap can be set to press Win+A.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_UP, PostMessageW};

use crate::events::{AppEvent, EventSender, WM_APP_NUMBER};
use crate::window::keyhook::KeyHook;

/// Which modifier keys are down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub win: bool,
    pub shift: bool,
    pub other: bool,
}

/// The app (counted from 0) `vk` asks for, if the dock takes it: 1 to 9
/// with Win, alone or with Shift.
pub fn number(vk: u32, m: Mods) -> Option<usize> {
    let digit = vk.checked_sub(u32::from(b'1')).filter(|d| *d < 9)?;
    (m.win && !m.other).then_some(digit as usize)
}

/// The window told about a digit (`WM_APP_NUMBER`); 0: Windows keeps them.
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// Who is told about Win+A; None: Windows keeps it.
static WIN_A: Mutex<Option<EventSender>> = Mutex::new(None);
static KEYS: Mutex<Keys> = Mutex::new(Keys { held: None });
/// A key Windows gives no meaning: pressed while Win is down, it keeps
/// Start from opening when Win is let go (the key taken never arrives).
const VK_NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// The one hook, as long as the digits or Win+A are taken.
static HOOK: Mutex<Weak<KeyHook>> = Mutex::new(Weak::new());

fn hook() -> Result<Arc<KeyHook>, String> {
    let mut h = HOOK.lock().map_err(|e| e.to_string())?;
    if let Some(h) = h.upgrade() {
        return Ok(h);
    }
    let new = Arc::new(KeyHook::start("number-keys", hook_proc)?);
    *h = Arc::downgrade(&new);
    Ok(new)
}

/// Takes Win and a digit; dropping it gives them back to Windows.
pub struct NumberKeys(#[allow(dead_code)] Arc<KeyHook>);

impl NumberKeys {
    pub fn start(target: HWND) -> Result<NumberKeys, String> {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        hook().map(NumberKeys)
    }

    /// Presses go to another window from now on.
    pub fn report_to(&self, target: HWND) {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
    }
}

impl Drop for NumberKeys {
    fn drop(&mut self) {
        TARGET.store(0, Ordering::Relaxed);
    }
}

/// Takes Win+A; dropping it gives it back to Windows.
pub struct WinA(#[allow(dead_code)] Arc<KeyHook>);

impl WinA {
    pub fn start(tx: EventSender) -> Result<WinA, String> {
        let h = hook()?;
        if let Ok(mut to) = WIN_A.lock() {
            *to = Some(tx);
        }
        Ok(WinA(h))
    }
}

impl Drop for WinA {
    fn drop(&mut self) {
        if let Ok(mut to) = WIN_A.lock() {
            *to = None;
        }
    }
}

/// A press of Win+A just now, on the clock the notch opens and closes by.
pub fn win_a_now() -> AppEvent {
    AppEvent::WinA(crate::ui::press::now())
}

/// What becomes of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fate {
    Pass,
    /// It never arrives anywhere: a repeat, or the end of a key taken.
    Eat,
    Digit(usize),
    WinA,
}

/// Which keys are taken now.
#[derive(Clone, Copy, Debug, Default)]
struct Takes {
    digits: bool,
    win_a: bool,
}

/// Remembers the key taken and still held, whose repeats do nothing.
struct Keys {
    held: Option<(u32, u32)>,
}

/// A held key repeats sooner than this (ms); a later press is a new one,
/// whose end went elsewhere (the lock screen, say).
const REPEAT_MS: u32 = 1500;

impl Keys {
    /// A press or an end of key `vk` at `now` (ms, Windows' clock).
    fn on(&mut self, vk: u32, up: bool, now: u32, takes: Takes, mods: impl FnOnce() -> Mods) -> Fate {
        if let Some((held, at)) = self.held
            && held == vk
        {
            if up {
                self.held = None;
                return Fate::Eat;
            }
            if now.wrapping_sub(at) < REPEAT_MS {
                self.held = Some((vk, now));
                return Fate::Eat;
            }
            self.held = None;
        }
        let a = vk == u32::from(b'A');
        let digit = (u32::from(b'1')..=u32::from(b'9')).contains(&vk);
        if up || !(a && takes.win_a || digit && takes.digits) {
            return Fate::Pass;
        }
        let m = mods();
        let fate = if a {
            if m == (Mods { win: true, ..Mods::default() }) { Fate::WinA } else { Fate::Pass }
        } else {
            number(vk, m).map_or(Fate::Pass, Fate::Digit)
        };
        if fate != Fate::Pass {
            self.held = Some((vk, now));
        }
        fate
    }
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(i32::from(vk.0)) < 0 }
}

fn mods() -> Mods {
    Mods { win: down(VK_LWIN) || down(VK_RWIN), shift: down(VK_SHIFT), other: down(VK_CONTROL) || down(VK_MENU) }
}

pub(crate) fn press_nothing() {
    crate::support::changes_this_pc("numkeys press nothing");
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_NOTHING, dwFlags: flags, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

/// Escape, also while Win is held: that one is let go for the moment, or it
/// would be Win+Escape, which nobody hears.
pub fn escape_past_win() {
    crate::support::changes_this_pc("numkeys escape past win");
    let held: Vec<VIRTUAL_KEY> = [VK_LWIN, VK_RWIN].into_iter().filter(|k| down(*k)).collect();
    let keys: Vec<INPUT> = escape_keys(&held)
        .into_iter()
        .map(|(vk, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, dwExtraInfo: crate::controls::system::OURS, ..Default::default() },
            },
        })
        .collect();
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
}

/// The keys, and whether each goes up. The one that means nothing keeps Win
/// from opening Start, here and as it is really let go.
fn escape_keys(held: &[VIRTUAL_KEY]) -> Vec<(VIRTUAL_KEY, bool)> {
    let nothing = [(VK_NOTHING, false), (VK_NOTHING, true)];
    let escape = [(VK_ESCAPE, false), (VK_ESCAPE, true)];
    if held.is_empty() {
        return escape.to_vec();
    }
    let all = |up| held.iter().map(move |k| (*k, up));
    nothing.into_iter().chain(all(true)).chain(escape).chain(all(false)).chain(nothing).collect()
}

/// Windows' own quick settings, for a Win+A taken that ours can't answer.
/// Win may still be down: pressed and let go again here, Windows would think
/// it was up while it is held.
pub fn windows_win_a() {
    let keys = windows_keys(mods().win);
    crate::controls::system::send_keys(keys);
}

fn windows_keys(win_down: bool) -> &'static [u16] {
    const KEYS: [u16; 2] = [VK_LWIN.0, b'A' as u16];
    if win_down { &KEYS[1..] } else { &KEYS }
}

/// Runs for every key on the system: only looks closer at a digit or an A.
unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for HC_ACTION, lParam points to the key's KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let ours = (u32::from(b'1')..=u32::from(b'9')).contains(&k.vkCode) || k.vkCode == u32::from(b'A');
        if ours && k.dwExtraInfo != crate::controls::system::OURS {
            let to = WIN_A.lock().ok().and_then(|t| t.clone());
            let target = TARGET.load(Ordering::Relaxed);
            let takes = Takes { digits: target != 0, win_a: to.is_some() };
            let up = k.flags.0 & LLKHF_UP.0 != 0;
            let fate = KEYS.lock().map_or(Fate::Pass, |mut s| s.on(k.vkCode, up, k.time, takes, mods));
            match fate {
                Fate::Pass => {}
                Fate::Eat => return LRESULT(1),
                Fate::Digit(n) => {
                    press_nothing();
                    let shift = down(VK_SHIFT);
                    unsafe {
                        let _ = PostMessageW(Some(HWND(target as *mut _)), WM_APP_NUMBER, WPARAM(n), LPARAM(isize::from(shift)));
                    }
                    return LRESULT(1);
                }
                Fate::WinA => {
                    press_nothing();
                    if let Some(to) = to {
                        to.send(win_a_now());
                    }
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_win_and_a_digit_is_taken() {
        let win = Mods { win: true, ..Mods::default() };
        assert_eq!(number(u32::from(b'1'), win), Some(0));
        assert_eq!(number(u32::from(b'9'), win), Some(8));
        assert_eq!(number(u32::from(b'3'), Mods { shift: true, ..win }), Some(2));
        // Typing a digit, Win+0, Win+D and Win+Alt+1 are not ours.
        assert_eq!(number(u32::from(b'1'), Mods::default()), None);
        assert_eq!(number(u32::from(b'0'), win), None);
        assert_eq!(number(u32::from(b'D'), win), None);
        assert_eq!(number(u32::from(b'1'), Mods { other: true, ..win }), None);
    }

    const A: u32 = b'A' as u32;
    const WIN: Mods = Mods { win: true, shift: false, other: false };
    const ALL: Takes = Takes { digits: true, win_a: true };

    #[test]
    fn win_a_is_one_press_however_long_it_is_held() {
        let mut k = Keys { held: None };
        assert_eq!(k.on(A, false, 1000, ALL, || WIN), Fate::WinA);
        // Windows waits up to a second before the first repeat.
        assert!([2000, 2030, 2060].iter().all(|t| k.on(A, false, *t, ALL, || WIN) == Fate::Eat));
        // Win let go first: the A's repeats and its end still go nowhere.
        assert_eq!(k.on(A, false, 2090, ALL, Mods::default), Fate::Eat);
        assert_eq!(k.on(A, true, 2100, ALL, Mods::default), Fate::Eat);
        assert_eq!(k.on(A, false, 2200, ALL, || WIN), Fate::WinA, "the next press closes it");
        assert_eq!(k.on(A, true, 2250, Takes::default(), || WIN), Fate::Eat, "switched off meanwhile: no end without its press");
    }

    #[test]
    fn win_a_with_another_key_and_a_plain_a_go_through() {
        let mut k = Keys { held: None };
        for m in [Mods::default(), Mods { shift: true, ..WIN }, Mods { other: true, ..WIN }] {
            assert_eq!(k.on(A, false, 1000, ALL, || m), Fate::Pass, "{m:?}");
            assert_eq!(k.on(A, true, 1010, ALL, || m), Fate::Pass, "{m:?}");
        }
        assert_eq!(k.on(A, false, 1000, Takes { win_a: false, ..ALL }, || WIN), Fate::Pass, "Windows has it");
        assert_eq!(k.on(u32::from(b'S'), false, 1000, ALL, || panic!("no other key is looked at")), Fate::Pass);
    }

    #[test]
    fn escape_reaches_start_and_win_is_down_again_after_it() {
        assert_eq!(escape_keys(&[]), [(VK_ESCAPE, false), (VK_ESCAPE, true)]);
        let mut held = std::collections::HashSet::from([VK_LWIN.0]);
        let mut others = 0;
        for (k, up) in escape_keys(&[VK_LWIN]) {
            if k == VK_ESCAPE {
                assert!(held.iter().all(|h| *h == k.0), "alone");
            }
            if k == VK_LWIN {
                assert!(up || others > 0);
                // Win going up with nothing pressed meanwhile opens Start.
                assert!(!up || others > 0);
                others = 0;
            } else {
                others += 1;
            }
            if up { held.remove(&k.0) } else { held.insert(k.0) };
        }
        assert!(held == std::collections::HashSet::from([VK_LWIN.0]) && others > 0);
    }

    #[test]
    fn digits_and_win_a_are_taken_apart() {
        let mut k = Keys { held: None };
        let one = u32::from(b'1');
        assert_eq!(k.on(one, false, 0, Takes { digits: false, win_a: true }, || WIN), Fate::Pass);
        assert_eq!(k.on(one, false, 0, ALL, || WIN), Fate::Digit(0));
        assert_eq!(k.on(A, false, 5, ALL, || WIN), Fate::WinA);
    }

    #[test]
    fn an_end_that_never_came_costs_no_letter() {
        let mut k = Keys { held: None };
        assert_eq!(k.on(A, false, 1000, ALL, || WIN), Fate::WinA);
        assert_eq!(k.on(A, false, 9000, ALL, Mods::default), Fate::Pass, "typed after the lock screen");
        assert_eq!(k.on(A, true, 9050, ALL, Mods::default), Fate::Pass);
    }

    #[test]
    fn windows_own_gets_only_the_a_while_win_is_held() {
        assert_eq!(windows_keys(true), [u16::from(b'A')]);
        assert_eq!(windows_keys(false), [VK_LWIN.0, u16::from(b'A')]);
    }
}
