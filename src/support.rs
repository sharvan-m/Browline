//! Features that some PCs or Windows builds don't offer: a control shows
//! greyed out with the reason instead of breaking.

#[derive(Clone, Debug, PartialEq)]
pub enum Support<T> {
    Available(T),
    Unsupported(String),
}

impl<T> Support<T> {
    pub fn ok(self) -> Option<T> {
        match self {
            Support::Available(v) => Some(v),
            Support::Unsupported(_) => None,
        }
    }
}

/// Runs an OS call; a failure becomes `Unsupported` (and is logged).
pub fn guard<T>(f: impl FnOnce() -> windows::core::Result<T>) -> Support<T> {
    match f() {
        Ok(v) => Support::Available(v),
        Err(e) => {
            crate::log::debug(&format!("unsupported: {:#010x} {}", e.code().0, e.message()));
            Support::Unsupported(crate::i18n::tr("Not supported on this Windows build").into())
        }
    }
}

/// Stands before everything that changes the PC itself: its sound, screen,
/// radios, or keys pressed for the user. A test that gets there fails before
/// anything has changed. Those marked `ignored` are for just that, and are
/// only run on purpose.
#[cfg(test)]
pub fn changes_this_pc(what: &str) {
    let on_purpose = std::env::args().any(|a| a == "--ignored" || a == "--include-ignored");
    assert!(on_purpose, "a test would have changed this PC: {what}");
}

#[cfg(not(test))]
#[inline(always)]
pub fn changes_this_pc(_: &str) {}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::E_NOTIMPL;

    #[test]
    fn a_test_never_changes_the_sound_of_this_pc() {
        if std::env::args().any(|a| a.ends_with("ignored")) {
            return;
        }
        assert!(std::panic::catch_unwind(|| changes_this_pc("the sound")).is_err());
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if let Ok(a) = crate::controls::audio::Audio::new() {
            let a = std::panic::AssertUnwindSafe(a);
            assert!(std::panic::catch_unwind(|| a.set_app_volume("no such app", 0.5)).is_err());
        }
    }

    #[test]
    fn guard_maps_error_to_unsupported_with_message() {
        let r: Support<u8> = guard(|| Err(windows::core::Error::from_hresult(E_NOTIMPL)));
        assert_eq!(r, Support::Unsupported("Not supported on this Windows build".into()));
        assert_eq!(guard(|| Ok(5u8)), Support::Available(5));
    }
}
