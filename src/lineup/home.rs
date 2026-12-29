//! Three fingers down and up, while Windows' own swipes rest: down shows the
//! desktop, up brings the windows back or else opens Task View, as Windows
//! does it. It is asked with its own keys.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LWIN, VK_TAB};

use crate::controls::system::send_keys;
use crate::monitors::is_desktop;
use crate::taskbar::winwatch;

/// Task View in front (Windows 11's and 10's window).
const VIEWS: [&str; 2] = ["XamlExplorerHostIslandWindow", "MultitaskingViewFrame"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Do {
    /// Win+D: shows the desktop, or brings back what it put away.
    Desktop,
    /// Win+Tab: opens Task View, or closes it.
    View,
}

/// `view`: Task View is open. `bare`: no window is on the screen. `home`:
/// the last swipe down showed the desktop, and its windows can come back.
fn answer(down: bool, view: bool, bare: bool, home: &mut bool) -> Option<Do> {
    match (down, view) {
        (true, true) => Some(Do::View),
        (false, true) => None,
        // There already: the keys would bring the windows back.
        (true, false) if bare => None,
        (true, false) => {
            *home = true;
            Some(Do::Desktop)
        }
        (false, false) => Some(if std::mem::take(home) && bare { Do::Desktop } else { Do::View }),
    }
}

pub fn swiped(down: bool, home: &mut bool) {
    let class = winwatch::foreground().map(|h| winwatch::class_of(HWND(h as *mut _))).unwrap_or_default();
    // One that stays on top of all others isn't put away with them.
    let bare = *home && is_desktop(&class) || !winwatch::task_handles().into_iter().any(|h| !winwatch::is_minimised(h) && winwatch::is_shown(HWND(h as *mut _)));
    match answer(down, VIEWS.contains(&class.as_str()), bare, home) {
        Some(Do::Desktop) => send_keys(&[VK_LWIN.0, u16::from(b'D')]),
        Some(Do::View) => send_keys(&[VK_LWIN.0, VK_TAB.0]),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn down_goes_home_and_up_comes_back() {
        let mut home = false;
        assert_eq!(answer(true, false, false, &mut home), Some(Do::Desktop));
        assert_eq!(answer(true, false, true, &mut home), None, "down again stays there");
        assert_eq!(answer(false, false, true, &mut home), Some(Do::Desktop), "the windows come back");
        assert_eq!(answer(false, false, false, &mut home), Some(Do::View));
        assert_eq!(answer(false, true, false, &mut home), None, "open already");
        assert_eq!(answer(true, true, false, &mut home), Some(Do::View), "down closes it, and no more");
        // Another window was opened on the desktop meanwhile.
        let mut home = true;
        assert_eq!(answer(false, false, false, &mut home), Some(Do::View));
        assert!(!home);
        // Everything was minimised by hand: nothing of ours to bring back.
        assert_eq!(answer(false, false, true, &mut home), Some(Do::View));
    }
}
