//! Windows' own three-finger swipes to the left and right rest while ours are
//! on: Windows gives every swipe to its own switcher too, and offers no other
//! way to stop that. Up and down stay Windows' own. These are settings of the
//! touchpad ("Advanced gestures", three fingers: left and right "Nothing").
//!
//! What they were is written to a file first, and put back when ours are
//! switched off or Browline ends: by itself, by the watchdog after a crash,
//! or at the latest by the next start. While Browline is frozen the watchdog
//! lends them to Windows (see `pulse`). Whoever switches Windows' swipes on
//! again meanwhile keeps them; ours then wait until they are switched off
//! and on in Settings.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{GUID, HRESULT, IUnknown, PCWSTR, interface, w};

use crate::log;

pub const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\PrecisionTouchPad");
/// The settings, and the number each has when the shell is told of it (both
/// from a table in Windows' own Settings): the choice for all four ways, then
/// left, right, up and down, which count when that is `EACH`.
const NAMES: [(PCWSTR, u32); 5] = [
    (w!("ThreeFingerSlideEnabled"), 0x11),
    (w!("ThreeFingerLeft"), 0x14),
    (w!("ThreeFingerRight"), 0x18),
    (w!("ThreeFingerUp"), 0x16),
    (w!("ThreeFingerDown"), 0x1A),
];
/// What they are set to (None: never chosen).
type Set = [Option<u32>; 5];

const NOTHING: Option<u32> = Some(0);
/// Windows' usual choice for all, and the one with virtual desktops to the
/// sides. Both have Task View up and the desktop down.
const APPS: u32 = 1;
const DESKTOPS: u32 = 2;
/// Each way has its own.
const EACH: Option<u32> = Some(0xFFFF);
const TASK_VIEW: Option<u32> = Some(2);
const DESKTOP: Option<u32> = Some(3);

/// What we set where it `was` that: up and down go on as before. Of a choice
/// we don't know (the volume) nothing is left, as its parts are unknown.
fn ours(was: &Set) -> Set {
    match was[0] {
        None | Some(APPS | DESKTOPS) => [EACH, NOTHING, NOTHING, TASK_VIEW, DESKTOP],
        EACH => [EACH, NOTHING, NOTHING, was[3], was[4]],
        _ => [NOTHING, was[1], was[2], was[3], was[4]],
    }
}

/// Windows does nothing for a swipe to the left or right.
fn is_free(now: &Set) -> bool {
    now[0] == NOTHING || now[0] == EACH && now[1] == NOTHING && now[2] == NOTHING
}

/// They are as we set them; up and down are the user's to change.
fn held(now: &Set, was: &Set) -> bool {
    is_free(now) && now[0] == ours(was)[0]
}

/// Cut off while they were being set, or set by a Browline before 2.1.3,
/// which switched off all four ways.
fn halfway(now: &Set, was: &Set) -> bool {
    let to = ours(was);
    now[0] == NOTHING && now[1..] == was[1..] || (0..5).all(|i| now[i] == was[i] || now[i] == to[i])
}

/// What to put back: what it was, but for a new choice for up or down.
fn back(now: &Set, was: &Set) -> Set {
    let to = ours(was);
    let mut b = *was;
    for i in [3, 4] {
        if now[i] != to[i] && now[i] != was[i] {
            b[i] = now[i];
        }
    }
    b
}

fn setting(name: PCWSTR) -> Option<u32> {
    let (mut v, mut len) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_DWORD, None, Some((&mut v as *mut u32).cast()), Some(&mut len)) }.is_ok().then_some(v)
}

/// What the file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Note {
    /// We switched them off; they were this before.
    Was(Set),
    /// Browline is frozen: Windows has them back for now, as they were.
    Lent(Set),
    /// The user switched them on again while ours were on.
    Theirs,
}

impl Note {
    fn text(self) -> String {
        let all = |s: Set| s.map(|v| v.map_or("none".into(), |v| v.to_string())).join(" ");
        match self {
            Note::Was(s) => all(s),
            Note::Lent(s) => format!("lent {}", all(s)),
            Note::Theirs => "theirs".into(),
        }
    }

    /// One that can't be read: Windows' default. Before 2.1.3 it had only the
    /// first setting, and the others were as they are `now`.
    fn parse(s: &str, now: Set) -> Note {
        let set = |s: &str| {
            let mut all = now;
            all[0] = None;
            s.split_whitespace().take(5).enumerate().for_each(|(i, v)| all[i] = v.parse().ok());
            all
        };
        match s.trim() {
            "theirs" => Note::Theirs,
            v => match v.strip_prefix("lent ") {
                Some(v) => Note::Lent(set(v)),
                None => Note::Was(set(v)),
            },
        }
    }
}

/// The settings and the file; the tests have made-up ones.
trait Place {
    fn now(&self) -> Set;
    fn set(&self, s: Set) -> bool;
    fn note(&self) -> Option<Note>;
    /// False when it couldn't be written.
    fn keep(&self, n: Option<Note>) -> bool;
}

struct Pc;

fn file() -> PathBuf {
    crate::config::data_dir().join("touchpad-swipes.txt")
}

fn write(to: &Path, text: &str) -> std::io::Result<()> {
    let tmp = to.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, to)
}

impl Place for Pc {
    fn now(&self) -> Set {
        NAMES.map(|(name, _)| setting(name))
    }
    fn set(&self, s: Set) -> bool {
        let one = |i: usize| {
            let name = NAMES[i].0;
            let r = match s[i] {
                now if now == setting(name) => return true,
                Some(v) => unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_DWORD.0, Some((&v as *const u32).cast()), 4) },
                None => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, name) },
            };
            r.is_ok() || s[i].is_none() && r == ERROR_FILE_NOT_FOUND
        };
        // The one for all last: only then do the others count.
        [1, 2, 3, 4, 0].into_iter().all(one)
    }
    fn note(&self) -> Option<Note> {
        std::fs::read(file()).ok().map(|b| Note::parse(&String::from_utf8_lossy(&b), self.now()))
    }
    fn keep(&self, n: Option<Note>) -> bool {
        match n {
            Some(n) => write(&file(), &n.text()).is_ok(),
            None => !file().exists() || std::fs::remove_file(file()).is_ok(),
        }
    }
}

/// Switches Windows' swipes off; true when they are off because of us.
fn take_from(p: &impl Place) -> bool {
    let now = p.now();
    let was = match p.note() {
        Some(Note::Theirs) => return false,
        // From a run that ended early.
        Some(Note::Was(was)) if held(&now, &was) => return true,
        // Off all the same: what it was before stays noted.
        Some(Note::Lent(was)) if held(&now, &was) => return p.keep(Some(Note::Was(was))),
        Some(Note::Was(was) | Note::Lent(was)) if halfway(&now, &was) => was,
        // Changed while they were lent: that was the user.
        Some(Note::Lent(_)) => {
            p.keep(Some(Note::Theirs));
            return false;
        }
        // Off already, by the user: nothing to give back later.
        _ if is_free(&now) => return false,
        _ => now,
    };
    // Without a note of what it was, it stays.
    if !p.keep(Some(Note::Was(was))) {
        return false;
    }
    if !p.set(ours(&was)) {
        if p.set(was) {
            p.keep(None);
        }
        return false;
    }
    true
}

/// Puts back what it was; true when that changed something.
fn give_back_to(p: &impl Place) -> bool {
    let Some(Note::Was(was) | Note::Lent(was)) = p.note() else { return false };
    let now = p.now();
    // Changed meanwhile: that stays.
    let mine = now != was && (held(&now, &was) || halfway(&now, &was));
    let changed = mine && p.set(back(&now, &was));
    if changed || !mine {
        p.keep(None);
    }
    changed
}

/// Windows gets them back for as long as Browline is frozen; true when it
/// did. The note says so first: then nobody takes it for the user's doing.
fn lend_to(p: &impl Place) -> bool {
    let Some(Note::Was(was)) = p.note() else { return false };
    let now = p.now();
    let lent = back(&now, &was);
    if !held(&now, &was) || !p.keep(Some(Note::Lent(lent))) {
        return false;
    }
    if !p.set(lent) {
        p.keep(Some(Note::Was(was)));
        return false;
    }
    true
}

/// Browline answers again; true when they are off because of us.
fn take_again_from(p: &impl Place) -> bool {
    match p.note() {
        Some(Note::Lent(_)) => take_from(p),
        // Taken already, but the shell hadn't heard it.
        Some(Note::Was(was)) => held(&p.now(), &was),
        _ => false,
    }
}

/// Windows' swipes were switched on while ours had them off: they stay on.
fn look_at(p: &impl Place) {
    if let Some(Note::Was(was)) = p.note()
        && !held(&p.now(), &was)
    {
        p.keep(Some(Note::Theirs));
    }
}

/// One at a time: what is just being given back is no change of the user's.
/// The watchdog is another process, so it is Windows' own lock.
fn alone<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let lock = CreateMutexW(None, false, w!("Local\\BrowlineTouchpadSwipes"));
        // A process frozen in here must not stop the other one for good.
        let held = lock.as_ref().is_ok_and(|h| matches!(WaitForSingleObject(*h, 2000), WAIT_OBJECT_0 | WAIT_ABANDONED));
        let r = f();
        if let Ok(h) = lock {
            if held {
                let _ = ReleaseMutex(h);
            }
            let _ = CloseHandle(h);
        }
        r
    }
}

/// Switches them off. False while the shell doesn't listen yet (Browline can
/// be there before it as Windows starts): then it may still answer a swipe,
/// and this is to be tried again.
pub fn take() -> bool {
    !alone(|| take_from(&Pc)) || tell().is_ok()
}

pub fn give_back() {
    if alone(|| give_back_to(&Pc)) {
        tell_shell();
    }
}

/// By the watchdog, while Browline is frozen; true when Windows has them.
pub fn lend() -> bool {
    let lent = alone(|| lend_to(&Pc));
    if lent {
        tell_shell();
    }
    lent
}

/// It answers again. False: to be tried again.
pub fn take_again() -> bool {
    !alone(|| take_again_from(&Pc)) || tell().is_ok()
}

/// Whether Windows has them only for now.
pub fn lent() -> bool {
    matches!(Pc.note(), Some(Note::Lent(_)))
}

/// Whether they are off because of us (cheap: asked every few seconds).
pub fn taken() -> bool {
    let now = Pc.now();
    is_free(&now) && matches!(Pc.note(), Some(Note::Was(was)) if held(&now, &was))
}

/// Whether swipes to the left and right are left to us.
pub fn free() -> bool {
    is_free(&Pc.now())
}

/// While Windows ends: it reads the setting again at the next start.
pub fn give_back_quietly() {
    alone(|| give_back_to(&Pc));
}

/// Ours were switched off in Settings: the next time counts anew.
pub fn forget() {
    give_back();
    alone(|| {
        if Pc.note() == Some(Note::Theirs) {
            Pc.keep(None);
        }
    });
}

pub fn look() {
    alone(|| look_at(&Pc));
}

/// Whether there is anything to put back or forget.
pub fn noted() -> bool {
    file().exists()
}

/// Windows' touchpad settings in the shell. Not documented.
#[interface("4214f6fa-eb36-4e2f-9ca2-23fdc1832df7")]
unsafe trait ITouchpadSettings: IUnknown {
    fn changed(&self, which: u32) -> HRESULT;
}

const SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);
const TOUCHPAD: GUID = GUID::from_u128(0x53660488_8855_460b_a9ab_5cfc6b5012ca);
/// The shell remembers the setting and reads it again when it is told, as
/// Windows' own Settings do. Where that fails it counts from the next
/// sign-in.
fn tell_shell() {
    if let Err(e) = tell() {
        log::keep(&format!("three-finger swipes: Windows takes them on at the next sign-in ({:#x})", e.code().0));
    }
}

fn tell() -> windows::core::Result<()> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let told = (|| {
            let shell: IServiceProvider = CoCreateInstance(&SHELL, None, CLSCTX_LOCAL_SERVER)?;
            let touchpad: ITouchpadSettings = shell.QueryService(&TOUCHPAD)?;
            // The one for all last, as they are set.
            NAMES.iter().rev().try_for_each(|(_, which)| touchpad.changed(*which).ok())
        })();
        if com {
            CoUninitialize();
        }
        told
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[derive(Default)]
    struct Fake {
        now: Cell<Set>,
        note: Cell<Option<Note>>,
        full_disk: bool,
    }

    impl Place for Fake {
        fn now(&self) -> Set {
            self.now.get()
        }
        fn set(&self, s: Set) -> bool {
            self.now.set(s);
            true
        }
        fn note(&self) -> Option<Note> {
            // By way of the file's text.
            self.note.get().map(|n| Note::parse(&n.text(), self.now()))
        }
        fn keep(&self, n: Option<Note>) -> bool {
            if self.full_disk && n.is_some() {
                return false;
            }
            self.note.set(n);
            true
        }
    }

    const NEVER: Set = [None; 5];
    const USUAL: Set = [Some(1), Some(1), Some(1), Some(2), Some(3)];
    const OWN: Set = [EACH, Some(4), Some(4), Some(9), NOTHING];
    const VOLUME: Set = [Some(3), Some(1), None, Some(2), Some(3)];
    const ANY: [Set; 5] = [NEVER, USUAL, [Some(2), None, None, None, None], OWN, VOLUME];

    fn pc(now: Set) -> Fake {
        Fake { now: Cell::new(now), ..Fake::default() }
    }

    #[test]
    fn only_left_and_right_are_taken() {
        for was in [NEVER, USUAL] {
            let p = pc(was);
            assert!(take_from(&p));
            assert_eq!(p.now(), [EACH, NOTHING, NOTHING, TASK_VIEW, DESKTOP]);
        }
        let p = pc(OWN);
        assert!(take_from(&p));
        assert_eq!(p.now(), [EACH, NOTHING, NOTHING, Some(9), NOTHING], "the user's own up and down");
        let p = pc(VOLUME);
        assert!(take_from(&p) && is_free(&p.now()) && p.now()[0] == NOTHING);
        assert!(!is_free(&NEVER) && !is_free(&USUAL) && !is_free(&OWN));
        assert!(!is_free(&[Some(1), NOTHING, NOTHING, None, None]), "they count only when each has its own");
    }

    #[test]
    fn exactly_what_it_was_comes_back() {
        for was in ANY {
            let p = pc(was);
            assert!(take_from(&p));
            // It crashed, and starts again: still the first one counts.
            assert!(take_from(&p));
            look_at(&p);
            assert!(give_back_to(&p));
            assert_eq!((p.now(), p.note()), (was, None));
            assert!(!give_back_to(&p), "once");
        }
    }

    #[test]
    fn cut_off_at_any_moment_it_comes_back_or_goes_on() {
        for was in ANY {
            let to = ours(&was);
            for done in 0..5 {
                let mut now = was;
                [1, 2, 3, 4, 0].into_iter().take(done).for_each(|i| now[i] = to[i]);
                for note in [Note::Was(was), Note::Lent(was)] {
                    let p = Fake { now: Cell::new(now), note: Cell::new(Some(note)), ..Fake::default() };
                    give_back_to(&p);
                    assert_eq!((p.now(), p.note()), (was, None));
                    let p = Fake { now: Cell::new(now), note: Cell::new(Some(note)), ..Fake::default() };
                    assert!(take_from(&p) && give_back_to(&p));
                    assert_eq!((p.now(), p.note()), (was, None));
                }
            }
        }
    }

    #[test]
    fn what_an_older_browline_left_is_understood() {
        for (text, first) in [("1", Some(1)), ("none", None), ("lent 1", Some(1))] {
            let now = [NOTHING, Some(1), Some(1), Some(2), Some(3)];
            let was = [first, Some(1), Some(1), Some(2), Some(3)];
            let p = Fake { now: Cell::new(now), note: Cell::new(Some(Note::parse(text, now))), ..Fake::default() };
            assert!(take_from(&p));
            assert_eq!(p.now(), [EACH, NOTHING, NOTHING, TASK_VIEW, DESKTOP], "down works again");
            assert!(give_back_to(&p));
            assert_eq!(p.now(), was);
        }
        assert_eq!(Note::parse("theirs", NEVER), Note::Theirs);
    }

    #[test]
    fn swipes_the_user_switched_off_stay_off() {
        for off in [[NOTHING, None, None, None, None], [EACH, NOTHING, NOTHING, Some(2), Some(3)]] {
            let p = pc(off);
            assert!(!take_from(&p) && !give_back_to(&p));
            assert_eq!((p.now(), p.note()), (off, None));
        }
    }

    #[test]
    fn whoever_switches_windows_swipes_on_again_keeps_them() {
        let p = pc(USUAL);
        take_from(&p);
        p.now.set(USUAL);
        look_at(&p);
        assert!(!give_back_to(&p) && !take_from(&p), "also at the next start");
        assert_eq!(p.now(), USUAL);
        // Changed while Browline was gone.
        let p = Fake { now: Cell::new(OWN), note: Cell::new(Some(Note::Was(USUAL))), ..Fake::default() };
        assert!(!give_back_to(&p));
        assert_eq!((p.now(), p.note()), (OWN, None));
    }

    #[test]
    fn a_new_choice_for_down_stays_and_ours_go_on() {
        let p = pc(USUAL);
        take_from(&p);
        let mut now = p.now();
        now[4] = Some(9);
        p.now.set(now);
        look_at(&p);
        assert!(take_again_from(&p) && lend_to(&p) && take_again_from(&p) && give_back_to(&p));
        assert_eq!(p.now(), [Some(1), Some(1), Some(1), Some(2), Some(9)]);
    }

    #[test]
    fn a_freeze_lends_them_and_what_it_was_survives_the_whole_cycle() {
        for was in ANY {
            let p = pc(was);
            take_from(&p);
            let taken = p.now();
            for _ in 0..3 {
                assert!(lend_to(&p));
                assert_eq!(p.now(), was);
                // Browline hears of the change, also in the middle of it.
                look_at(&p);
                assert_eq!(p.note(), Some(Note::Lent(was)), "not the user's doing");
                assert!(!lend_to(&p));
                assert!(take_again_from(&p));
                look_at(&p);
                assert_eq!((p.now(), p.note()), (taken, Some(Note::Was(was))));
            }
            // The watchdog sees it end while they are lent.
            lend_to(&p);
            give_back_to(&p);
            assert_eq!((p.now(), p.note()), (was, None));
            assert!(!take_again_from(&p), "nothing is taken for a Browline that is gone");
        }
    }

    #[test]
    fn only_a_change_of_the_users_during_a_freeze_is_theirs() {
        let p = pc(USUAL);
        take_from(&p);
        lend_to(&p);
        p.now.set(OWN);
        assert!(!take_again_from(&p));
        assert_eq!((p.now(), p.note()), (OWN, Some(Note::Theirs)));
        // Swipes that are theirs, or off by them, are never lent.
        assert!(!lend_to(&p));
        let p = pc([NOTHING, None, None, None, None]);
        assert!(!lend_to(&p) && !take_again_from(&p) && p.note().is_none());
    }

    #[test]
    fn without_a_note_nothing_is_touched() {
        let p = Fake { now: Cell::new(USUAL), full_disk: true, ..Fake::default() };
        assert!(!take_from(&p));
        assert_eq!(p.now(), USUAL);
    }

    /// Changes nothing: the shell only reads the settings again.
    #[test]
    #[ignore = "asks this PC's shell"]
    fn live_the_shell_listens() {
        let was = Pc.now();
        tell().unwrap();
        assert_eq!(Pc.now(), was);
    }
}
