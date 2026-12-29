//! Alt+Tab, our own: the open windows on one line of glass in the middle of
//! the screen, by last use, each with its live picture. A quick Alt+Tab
//! switches and draws nothing.
//!
//! Three threads: the keyboard hook only decides which keys are ours
//! (`keys`), the worker knows the windows and switches (`worker`), and the
//! main thread draws (`window`). Whenever ours can't be there (switched off,
//! a fullscreen game, nothing drawn, Browline gone) the keys go to Windows,
//! whose own switcher then answers.

mod home;
mod keys;
mod layout;
mod order;
mod pulse;
mod swipes;
mod touch;
mod window;
mod worker;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::layout::RectF;
use crate::taskbar::tasks::TaskWindow;
use crate::ui::glide::now_ms;

pub use pulse::watch as watch_pulse;
pub use swipes::give_back as give_back_swipes;
pub use window::{shutdown, sync};

/// An open window.
#[derive(Clone, Debug, Default)]
pub struct Item {
    pub hwnd: isize,
    pub title: String,
    /// Its app's name.
    pub app: String,
    pub minimised: bool,
    /// None until it is known.
    pub window: Option<TaskWindow>,
}

/// What there is to draw.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub items: Vec<Item>,
    pub chosen: usize,
    pub typed: String,
    /// The window in front: the switcher comes on its screen.
    pub front: isize,
    /// As it opens, this one is large, and from it the choice moves on to
    /// `chosen`: with a swipe there is no second Tab to see it by.
    pub from: Option<usize>,
    /// With a swipe: how many windows on the choice has gone (back: less).
    /// The fingers are usually a little further (see `lean`).
    pub steps: Option<i32>,
}

/// How far the fingers have slid since it opened, in windows: f32 bits.
static TRAVEL: AtomicU32 = AtomicU32::new(0);
/// The window is about to look at `TRAVEL`.
static NUDGED: AtomicBool = AtomicBool::new(false);
/// Whether there is a window before the chosen one, and one after it.
static ROOM: [AtomicBool; 2] = [const { AtomicBool::new(true) }; 2];

fn travelled() -> f32 {
    f32::from_bits(TRAVEL.load(Ordering::Acquire))
}

/// The window is told once, however often the fingers are heard until it
/// looks.
fn travel(to: f32) {
    if TRAVEL.swap(to.to_bits(), Ordering::AcqRel) != to.to_bits() && !NUDGED.swap(true, Ordering::AcqRel) {
        let on = HWND(WINDOW.load(Ordering::Acquire) as *mut _);
        if on.is_invalid() || unsafe { PostMessageW(Some(on), window::LEANS, WPARAM(0), LPARAM(0)) }.is_err() {
            NUDGED.store(false, Ordering::Release);
        }
    }
}

/// The newest view, from the worker for the window; None: go away.
static VIEW: Mutex<Option<View>> = Mutex::new(None);
/// The window that draws it.
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static SHOWN: AtomicBool = AtomicBool::new(false);
/// Where the pictures are, for the up and down keys.
static PLACES: Mutex<(Vec<RectF>, Vec<usize>)> = Mutex::new((Vec::new(), Vec::new()));
/// Until when Windows' own switcher is used, after ours couldn't be shown.
static NOT_BEFORE: AtomicU64 = AtomicU64::new(0);
const AFTER_FAILURE_MS: u64 = 3_000;

fn publish(v: Option<View>) {
    if let Ok(mut view) = VIEW.lock() {
        *view = v;
    }
    let to = HWND(WINDOW.load(Ordering::Acquire) as *mut _);
    if let Err(e) = unsafe { PostMessageW(Some(to), window::NEWS, WPARAM(0), LPARAM(0)) } {
        crate::log::keep(&format!("line-up: {e}"));
        failed();
    }
}

fn failed() {
    NOT_BEFORE.store(now_ms() + AFTER_FAILURE_MS, Ordering::Release);
}

fn failed_lately() -> bool {
    now_ms() < NOT_BEFORE.load(Ordering::Acquire)
}

fn is_shown() -> bool {
    SHOWN.load(Ordering::Acquire)
}
