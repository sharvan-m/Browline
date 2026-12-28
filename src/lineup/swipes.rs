//! Windows' own three-finger swipes rest while ours are on: Windows gives
//! every swipe to its own switcher too, and offers no other way to stop
//! that. It is one setting ("Swipes: Nothing" in the touchpad settings).
//!
//! What it was is written to a file first, and put back when ours are
//! switched off or Browline ends: by itself, by the watchdog after a crash,
//! or at the latest by the next start. Whoever switches Windows' swipes on
//! again meanwhile keeps them; ours then wait until they are switched off
//! and on in Settings.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::core::{GUID, HRESULT, IUnknown, PCWSTR, interface, w};

use crate::log;

pub const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\PrecisionTouchPad");
const SWIPES: PCWSTR = w!("ThreeFingerSlideEnabled");

pub fn setting(name: PCWSTR) -> Option<u32> {
    let (mut v, mut len) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, name, RRF_RT_REG_DWORD, None, Some((&mut v as *mut u32).cast()), Some(&mut len)) }.is_ok().then_some(v)
}

/// What the file says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Note {
    /// We switched them off; it was this before (None: never chosen).
    Was(Option<u32>),
    /// The user switched them on again while ours were on.
    Theirs,
}

impl Note {
    fn text(self) -> String {
        match self {
            Note::Was(Some(v)) => v.to_string(),
            Note::Was(None) => "none".into(),
            Note::Theirs => "theirs".into(),
        }
    }

    /// One that can't be read: Windows' default.
    fn parse(s: &str) -> Note {
        match s.trim() {
            "theirs" => Note::Theirs,
            v => Note::Was(v.parse().ok()),
        }
    }
}

/// The setting and the file; the tests have made-up ones.
trait Place {
    fn now(&self) -> Option<u32>;
    fn set(&self, v: Option<u32>) -> bool;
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
    fn now(&self) -> Option<u32> {
        setting(SWIPES)
    }
    fn set(&self, v: Option<u32>) -> bool {
        let r = match v {
            Some(v) => unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, SWIPES, REG_DWORD.0, Some((&v as *const u32).cast()), 4) },
            None => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, SWIPES) },
        };
        r.is_ok() || v.is_none() && r == ERROR_FILE_NOT_FOUND
    }
    fn note(&self) -> Option<Note> {
        std::fs::read(file()).ok().map(|b| Note::parse(&String::from_utf8_lossy(&b)))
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
    match p.note() {
        Some(Note::Theirs) => return false,
        // From a run that ended early.
        Some(Note::Was(_)) if p.now() == Some(0) => return true,
        _ => {}
    }
    let now = p.now();
    // Off already, by the user: nothing to give back later.
    if now == Some(0) {
        return false;
    }
    // Without a note of what it was, it stays.
    if !p.keep(Some(Note::Was(now))) {
        return false;
    }
    if !p.set(Some(0)) {
        p.keep(None);
        return false;
    }
    true
}

/// Puts back what it was; true when that changed something.
fn give_back_to(p: &impl Place) -> bool {
    let Some(Note::Was(was)) = p.note() else { return false };
    // Changed meanwhile: that stays.
    let changed = p.now() == Some(0) && p.set(was);
    if changed || p.now() != Some(0) {
        p.keep(None);
    }
    changed
}

/// Windows' swipes were switched on while ours had them off: they stay on.
fn look_at(p: &impl Place) {
    if matches!(p.note(), Some(Note::Was(_))) && p.now() != Some(0) {
        p.keep(Some(Note::Theirs));
    }
}

/// One at a time: what is just being given back is no change of the user's.
static BUSY: Mutex<()> = Mutex::new(());

fn alone<T>(f: impl FnOnce() -> T) -> T {
    let _one = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    f()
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
/// The three-finger swipes.
const THREE_SWIPES: u32 = 0x11;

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
            touchpad.changed(THREE_SWIPES).ok()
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
        now: Cell<Option<u32>>,
        note: Cell<Option<Note>>,
        full_disk: bool,
    }

    impl Place for Fake {
        fn now(&self) -> Option<u32> {
            self.now.get()
        }
        fn set(&self, v: Option<u32>) -> bool {
            self.now.set(v);
            true
        }
        fn note(&self) -> Option<Note> {
            // By way of the file's text.
            self.note.get().map(|n| Note::parse(&n.text()))
        }
        fn keep(&self, n: Option<Note>) -> bool {
            if self.full_disk && n.is_some() {
                return false;
            }
            self.note.set(n);
            true
        }
    }

    #[test]
    fn exactly_what_it_was_comes_back() {
        for was in [Some(1), Some(0xFFFF), None] {
            let p = Fake { now: Cell::new(was), ..Fake::default() };
            assert!(take_from(&p));
            assert_eq!(p.now(), Some(0));
            // It crashed, and starts again: still the first one counts.
            assert!(take_from(&p));
            assert!(give_back_to(&p));
            assert_eq!((p.now(), p.note()), (was, None));
            assert!(!give_back_to(&p), "once");
        }
    }

    #[test]
    fn swipes_the_user_switched_off_stay_off() {
        let p = Fake { now: Cell::new(Some(0)), ..Fake::default() };
        assert!(!take_from(&p) && !give_back_to(&p));
        assert_eq!((p.now(), p.note()), (Some(0), None));
    }

    #[test]
    fn whoever_switches_windows_swipes_on_again_keeps_them() {
        let p = Fake { now: Cell::new(Some(1)), ..Fake::default() };
        take_from(&p);
        p.now.set(Some(1));
        look_at(&p);
        assert!(!give_back_to(&p) && !take_from(&p), "also at the next start");
        assert_eq!(p.now(), Some(1));
        // Changed while Browline was gone.
        let p = Fake { now: Cell::new(Some(5)), note: Cell::new(Some(Note::Was(Some(1)))), ..Fake::default() };
        assert!(!give_back_to(&p));
        assert_eq!((p.now(), p.note()), (Some(5), None));
    }

    #[test]
    fn without_a_note_nothing_is_changed() {
        let p = Fake { now: Cell::new(Some(1)), full_disk: true, ..Fake::default() };
        assert!(!take_from(&p));
        assert_eq!(p.now(), Some(1));
    }

    /// Changes nothing: the shell only reads the setting again.
    #[test]
    #[ignore = "asks this PC's shell"]
    fn live_the_shell_listens() {
        let was = setting(SWIPES);
        tell().unwrap();
        assert_eq!(setting(SWIPES), was);
    }
}
