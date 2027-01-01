//! Finds the windows' icons on a thread of its own. The shell, a slow disk or
//! another app can take half a second for one; the switcher moves on
//! meanwhile.

use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::log;
use crate::taskbar::buttons;
use crate::taskbar::icons::{self, Pixels};
use crate::taskbar::tasks::TaskWindow;

/// Whose icon, how large (px), and a number to know the answer by.
pub struct Ask {
    pub number: u32,
    pub window: TaskWindow,
    pub small: i32,
    pub large: Option<i32>,
}

pub struct Found {
    pub number: u32,
    pub hwnd: isize,
    pub small: Option<Pixels>,
    pub large: Option<Pixels>,
}

/// The thread ends once this is gone; nobody waits for it.
pub struct Finder {
    ask: Sender<Ask>,
    found: Receiver<Found>,
}

impl Finder {
    /// `on` gets `msg` whenever there is an answer.
    pub fn start(on: HWND, msg: u32) -> Finder {
        let (ask, asked) = channel::<Ask>();
        let (tx, found) = channel();
        let on = on.0 as isize;
        let run = move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            while let Ok(a) = asked.recv() {
                let from = buttons::window_icon_sources(&a.window);
                let get = |px: i32| icons::first_pixels(&from, px).0;
                let answer = Found { number: a.number, hwnd: a.window.hwnd, small: get(a.small), large: a.large.and_then(get) };
                if tx.send(answer).is_err() {
                    return;
                }
                unsafe {
                    let _ = PostMessageW(Some(HWND(on as *mut _)), msg, WPARAM(0), LPARAM(0));
                }
            }
        };
        if let Err(e) = std::thread::Builder::new().name("line-up-icons".into()).spawn(run) {
            log::debug(&format!("line-up icons: {e}"));
        }
        Finder { ask, found }
    }

    /// False when nobody is there to look.
    pub fn ask(&self, a: Ask) -> bool {
        self.ask.send(a).is_ok()
    }

    pub fn next(&self) -> Option<Found> {
        self.found.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_found_on_the_other_thread() {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let f = Finder::start(HWND::default(), 0);
        let window = TaskWindow { hwnd: 0, title: String::new(), aumid: None, exe: format!(r"{sys}\explorer.exe") };
        assert!(f.ask(Ask { number: 7, window, small: 20, large: Some(48) }));
        let got = f.found.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
        assert_eq!((got.number, got.hwnd), (7, 0));
        assert_eq!((got.small.map(|p| (p.0, p.1)), got.large.map(|p| (p.0, p.1))), (Some((20, 20)), Some((48, 48))));
    }
}
