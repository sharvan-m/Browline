//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a sidebar of pages with coloured icons, and rows of switches, choices
//! and sliders grouped into glass cards. Every change is
//! written straight into config.toml, which the island already watches, so
//! it applies live.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, KillTimer, SetTimer, WM_TIMER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDC_ARROW, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    SM_CXSMICON, SM_CYSMICON, RegisterClassExW, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_APP, WM_CLOSE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, AppsHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{SaveError, toml_array, toml_string};
use crate::calendar::feeds::{self, Check};
use super::model::{Control, Page, Row, cards, chosen_language, languages, needs, pages, slider_toml, slider_value, toggle_panel};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, white, ground, faint, lit};
use crate::backup;
use crate::config::{self, Config, Idle, Rgba, Nav, Shape};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::update::Status;
use crate::log;
use crate::render::device::RenderDevice;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::touch;

const CLASS: PCWSTR = w!("BrowlineSettings");
const START_W: f32 = 940.0;
const START_H: f32 = 660.0;
const MIN_W: f32 = 780.0;
const MIN_H: f32 = 520.0;
const PAD: f32 = 28.0;
/// The colour of what went wrong.
/// Over a setting that waits for another one: the window's ground, half there.
fn shut() -> Rgba {
    let g = ground();
    Rgba(g.0, g.1, g.2, 0xA8)
}
const TROUBLE: Rgba = Rgba(0xFF, 0x8A, 0x8A, 0xFF);
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 1400.0;
/// Between two cards.
const CARD_GAP: f32 = 18.0;
/// Room left under the last card when scrolled to the end.
const BOTTOM_ROOM: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;
/// The app's name, then the pages in lines under it, then what the page is
/// about, and the page itself.
const NAV_TOP: f32 = 58.0;
const NAV_H: f32 = 34.0;
const NAV_GAP: f32 = 4.0;
const NAV_LEAST: f32 = 118.0;
const NAV_ICON: f32 = 15.0;
const SUBTITLE_H: f32 = 48.0;
/// The island preview at the top of Appearance.
const PREVIEW_H: f32 = 122.0;
/// Windows' message when the pointer leaves the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Set in a mouse message's wparam while the left button is down.
const MK_LBUTTON: usize = 0x0001;

thread_local! {
    /// The open window, so the tray brings it forward instead of opening a second.
    static OPEN: Cell<isize> = const { Cell::new(0) };
    /// True while `Win::handle` runs. Windows calls the window again from
    /// inside it (SetWindowPos, ReleaseCapture), and a second `&mut Win` then
    /// would alias the first (GHSA-rfh6-5x47-2vq6).
    static BUSY: Cell<bool> = const { Cell::new(false) };
    /// Messages that came while busy, handled as soon as it is done.
    static LATER: RefCell<VecDeque<(u32, WPARAM, LPARAM)>> = const { RefCell::new(VecDeque::new()) };
    /// The window's state when it was destroyed while busy: freed once
    /// `handle` has returned.
    static DOOMED: Cell<*mut Win> = const { Cell::new(std::ptr::null_mut()) };
}

/// What `refresh` and `reread` ask for, as messages so they wait their turn.
const WM_REDRAW_NOW: u32 = WM_APP + 1;
const WM_REREAD_NOW: u32 = WM_APP + 2;
/// Enough for a resize's nested messages; anything past it is dropped.
const MAX_LATER: usize = 64;

#[derive(Clone, Debug)]
enum Hit {
    Nav(usize),
    Toggle(&'static str, &'static str, bool),
    Choice(&'static str, &'static str, &'static str),
    Language(&'static str),
    Slider(usize, RectF),
    Panel(&'static str, bool),
    Theme(String),
    Unmute(String),
    /// Keep the clipboard copies of this app again.
    Unskip(String),
    OpenData,
    OpenConfig,
    /// Save a backup, choose one, put the chosen one in place, or not.
    Export,
    ChooseBackup,
    Restore,
    ForgetBackup,
    Project,
    CheckUpdate,
    InstallUpdate,
    /// Ask Claude Code for the limits again, or open its sign-in.
    CheckClaude,
    SignInClaude,
    Licence,
    Cal(CalHit),
    Apps(AppsHit),
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
/// Looks again while the apps on this PC are being read.
const TIMER_APPS: usize = 2;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
/// Looks again while Windows' dialog for a backup is up.
const TIMER_BACKUP: usize = 4;
const SLIDE_FRAME_MS: u32 = 15;

struct Win {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    view: View,
    hits: Vec<(RectF, Hit)>,
    /// A finger down: where, its last height, and whether it has dragged.
    finger: Option<((f32, f32), f32, bool)>,
    /// Windows will say when the mouse leaves.
    tracking: bool,
    scale: f32,
}

/// What the window shows, and everything needed to draw it.
struct View {
    pages: Vec<Page>,
    page: usize,
    cfg: Config,
    scroll: f32,
    /// Slider being dragged: (row index, track, value shown).
    drag: Option<(usize, RectF, f32)>,
    /// Whose steps "Your calendars" shows.
    provider: usize,
    /// What the last Paste link found wrong.
    apps_said: Option<&'static str>,
    /// Why the last change wasn't saved, until one is.
    unsaved: Option<String>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
}

/// Opens the Settings window, or brings it forward if it is already open.
pub fn open(dev: &RenderDevice) {
    let open = OPEN.with(|o| o.get());
    if open != 0 {
        let h = HWND(open as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            raise(h);
        }
        return;
    }
    if let Err(e) = create(dev) {
        log::debug(&format!("settings window failed: {e}"));
    }
}

/// Whether the window is open.
pub fn is_open() -> bool {
    OPEN.get() != 0
}

/// Something it shows has changed elsewhere.
pub fn refresh() {
    tell(WM_REDRAW_NOW);
}

/// The settings themselves mean something else now.
pub fn reread() {
    tell(WM_REREAD_NOW);
}

fn tell(msg: u32) {
    let open = OPEN.get();
    if open != 0 {
        let _ = run(HWND(open as *mut _), msg, WPARAM(0), LPARAM(0));
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The app icon (resource 1) on the title bar and taskbar button.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(tr("Browline Settings")),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_W as i32,
            START_H as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = SetWindowPos(hwnd, None, 0, 0, (START_W * scale) as i32, (START_H * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        glass(hwnd);
        let win = Win::new(hwnd, dev.clone(), scale)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(win)) as isize);
        OPEN.with(|o| o.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        raise(hwnd);
        let _ = run(hwnd, WM_SIZE, WPARAM(0), LPARAM(0));
    }
    Ok(())
}

/// Brings the window to the front. Windows may refuse focus to a process
/// the user isn't using, so it is also lifted in the z-order directly.
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(h);
    }
}

/// The title bar and its title: Windows' own, so the Mica behind the window
/// runs up through it as in Windows' Settings.
/// 0x00BBGGRR, as Windows wants a colour.
fn colorref(c: Rgba) -> u32 {
    u32::from(c.2) << 16 | u32::from(c.1) << 8 | u32::from(c.0)
}

/// A title bar in the window's own colour.
pub fn glass(hwnd: HWND) {
    unsafe {
        let dark = BOOL::from(config::accent::luminance(ground()) < 0.4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Older Windows 11 builds ignore these and keep the dark title bar.
        for (attr, color) in [(DWMWA_CAPTION_COLOR, colorref(ground())), (DWMWA_TEXT_COLOR, colorref(white()))] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&color as *const u32).cast(), size_of::<u32>() as u32);
        }
    }
}

fn state(hwnd: HWND) -> Option<&'static mut Win> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win;
    // SAFETY: set from Box::into_raw in `create`, cleared in WM_NCDESTROY; only
    // `run` calls this, on the one UI thread, and `BUSY` keeps it to one
    // `&mut Win` at a time.
    unsafe { p.as_mut() }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        let p = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut Win;
        if !p.is_null() {
            if BUSY.get() {
                DOOMED.set(p);
            } else {
                drop(unsafe { Box::from_raw(p) });
            }
        }
        OPEN.with(|o| o.set(0));
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_GETMINMAXINFO {
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = (MIN_W * scale) as i32;
        info.ptMinTrackSize.y = (MIN_H * scale) as i32;
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        // Outside `handle`: destroying frees the `Win` it would be using.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }
    run(hwnd, msg, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

/// Hands one message to the window, or keeps it for later when the window is
/// in the middle of another; `None` leaves it to Windows.
fn run(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if BUSY.get() {
        // Only what `handle` does something with; Windows does the rest now.
        // (WM_DPICHANGED's lparam points at a RECT that is gone by then.)
        if matches!(msg, WM_SIZE | WM_CAPTURECHANGED | WM_ACTIVATE | WM_TIMER | WM_REDRAW_NOW | WM_REREAD_NOW) {
            LATER.with_borrow_mut(|q| q.push_back((msg, wparam, lparam)));
        }
        return None;
    }
    BUSY.set(true);
    let answer = state(hwnd).and_then(|w| w.handle(msg, wparam, lparam));
    for _ in 0..MAX_LATER {
        let Some((m, w, l)) = LATER.with_borrow_mut(|q| q.pop_front()) else { break };
        // Losing the mouse is old news once a new drag has taken it again.
        if m == WM_CAPTURECHANGED && unsafe { GetCapture() } == hwnd {
            continue;
        }
        if let Some(win) = state(hwnd) {
            let _ = win.handle(m, w, l);
        }
    }
    LATER.with_borrow_mut(|q| q.clear());
    BUSY.set(false);
    let doomed = DOOMED.replace(std::ptr::null_mut());
    if !doomed.is_null() {
        // SAFETY: from Box::into_raw in `create`, taken out of the window in
        // WM_NCDESTROY, and no `&mut Win` is left now.
        drop(unsafe { Box::from_raw(doomed) });
    }
    answer
}

impl Win {
    fn new(hwnd: HWND, dev: RenderDevice, scale: f32) -> Result<Win> {
        // What an earlier window was told is no news; a dialog still up is.
        backup::forget();
        if backup::state() == backup::State::Choosing {
            unsafe {
                SetTimer(Some(hwnd), TIMER_BACKUP, CHECK_MS, None);
            }
        }
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let surface = dev.create_surface(1.0, 1.0)?;
        Ok(Win {
            hwnd,
            dev,
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            view: View { pages: pages(), page: 0, cfg: read_config(), scroll: 0.0, drag: None, provider: 0, apps_said: None, unsaved: None, ptr: Pointer::default(), size: (0.0, 0.0), flip: None },
            hits: Vec::new(),
            finger: None,
            tracking: false,
            scale,
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.layout(),
            WM_DPICHANGED => {
                self.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.layout();
            }
            WM_ACTIVATE => {
                // Pick up edits made in the file or the island meanwhile.
                self.view.cfg = read_config();
                self.redraw();
                return None;
            }
            WM_LBUTTONDOWN => {
                let at = self.dip(lparam);
                // A finger lost on the way never lifted: start afresh.
                self.finger = None;
                self.view.ptr = Pointer { at: Some(at), down: true };
                // A finger may be scrolling: its tap counts when it lifts.
                if touch::from_finger() && !matches!(self.hit_at(at), Some(Hit::Slider(..))) {
                    self.finger = Some((at, at.1, false));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                } else {
                    self.on_down(at);
                }
            }
            WM_MOUSEMOVE if self.finger.is_some() => {
                let (x, y) = self.dip(lparam);
                if let Some(((sx, sy), last, moved)) = self.finger.as_mut() {
                    *moved = *moved || touch::is_drag(x - *sx, y - *sy);
                    if *moved {
                        // The page follows the finger, and nothing stays pressed.
                        self.view.scroll -= y - *last;
                        *last = y;
                        self.view.ptr = Pointer::default();
                        self.redraw();
                    }
                }
            }
            WM_LBUTTONUP if self.finger.is_some() => {
                // Taken first: letting go of the mouse sends WM_CAPTURECHANGED
                // straight away, and that clears it.
                let finger = self.finger.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.view.ptr = Pointer::default();
                match finger {
                    Some((at, _, false)) => self.on_down(at),
                    _ => self.redraw(),
                }
            }
            // Taken away (Alt+Tab, a dialog): no button-up follows.
            WM_CAPTURECHANGED => {
                self.finger = None;
                if self.view.drag.is_some() {
                    self.on_drag_end();
                }
            }
            WM_MOUSEMOVE if self.view.drag.is_some() => self.on_drag(self.dip(lparam).0),
            WM_LBUTTONUP if self.view.drag.is_some() => self.on_drag_end(),
            WM_MOUSEMOVE => self.on_hover(self.dip(lparam), wparam.0 & MK_LBUTTON != 0),
            WM_LBUTTONUP => {
                if self.view.ptr.down {
                    self.view.ptr.down = false;
                    self.redraw();
                }
            }
            WM_MOUSELEAVE => self.on_leave(),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                self.view.scroll -= delta / 120.0 * WHEEL_STEP;
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_APPS => {
                if !apps::looking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_APPS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                let done = self.view.flip.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(widgets::SWITCH_MS));
                if done {
                    self.view.flip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_CHECK => {
                if feeds::check() != Check::Checking {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CHECK);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_BACKUP => {
                if backup::state() != backup::State::Choosing {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_BACKUP);
                    }
                }
                self.redraw();
            }
            WM_REDRAW_NOW => self.redraw(),
            WM_REREAD_NOW => {
                self.view.cfg = read_config();
                self.retitle();
                self.redraw();
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    /// The mouse moved: redraws only when it is over something else now.
    fn on_hover(&mut self, at: (f32, f32), down: bool) {
        if touch::from_finger() {
            return;
        }
        self.track_leave();
        let was = (under(&self.hits, self.view.ptr.at), self.view.ptr.down);
        self.view.ptr = Pointer { at: Some(at), down };
        if (under(&self.hits, self.view.ptr.at), down) != was {
            self.redraw();
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        let was = under(&self.hits, self.view.ptr.at);
        self.view.ptr = Pointer::default();
        if was.is_some() {
            self.redraw();
        }
    }

    /// Asks Windows for WM_MOUSELEAVE, once each time the mouse comes in.
    fn track_leave(&mut self) {
        if self.tracking {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        self.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
    }

    /// Matches the drawing surface to the client area and redraws.
    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (pw, ph) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
        if (pw, ph) != (self.view.size.0 * self.scale, self.view.size.1 * self.scale) || self.view.size.0 == 0.0 {
            if let Err(e) = self.resize(pw, ph) {
                log::debug(&format!("settings resize failed: {e}"));
                return;
            }
            self.view.size = (pw / self.scale, ph / self.scale);
        }
        self.redraw();
    }

    fn resize(&mut self, pw: f32, ph: f32) -> Result<()> {
        self.surface = self.dev.create_surface(pw, ph)?;
        let brush = self.dev.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(Vector2 { x: pw, y: ph })
    }

    /// Slides the switch for `table`.`key` over to `on`.
    fn start_slide(&mut self, table: &'static str, key: &'static str, on: bool) {
        self.view.flip = Some((table, key, on, Instant::now()));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
        }
    }

    fn redraw(&mut self) {
        let theme = widgets::wear(self.view.cfg.active_theme());
        glass(self.hwnd);
        let mut hits = Vec::new();
        let surface = self.surface.clone();
        let dwrite = self.dev.dwrite.clone();
        self.view.clamp_scroll();
        let view = &self.view;
        let res = draw_on(&surface, &dwrite, &self.text, &theme, self.scale, |p| view.draw(p, &mut hits));
        if let Err(e) = res {
            log::debug(&format!("settings draw failed: {e}"));
        }
        self.hits = hits;
    }

    /// What is under (`x`, `y`): the topmost hit.
    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).map(|(_, h)| h.clone())
    }

    fn on_down(&mut self, (x, y): (f32, f32)) {
        let Some(hit) = self.hit_at((x, y)) else {
            return;
        };
        match hit {
            Hit::Nav(i) => {
                self.view.page = i;
                self.view.scroll = 0.0;
                self.view.apps_said = None;
                if self.view.pages[i].rows.iter().any(|r| matches!(r.control, Control::AiAdd)) {
                    // What was installed since is found too.
                    apps::look_again();
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_APPS, CHECK_MS, None);
                    }
                }
            }
            Hit::Toggle(t, k, on) => {
                self.start_slide(t, k, on);
                let value = on.to_string();
                match needs(t, k, on) {
                    Some(other) => self.write_all(t, &[(k, &value), (other, "true")]),
                    None => self.write(t, k, &value),
                }
            }
            Hit::Choice(t, k, v) => self.write(t, k, &toml_string(v)),
            Hit::Panel(name, on) => {
                let list = toggle_panel(&self.view.cfg.panels, name, on);
                if list.is_empty() {
                    // At least one tab stays.
                    self.redraw();
                    return;
                }
                self.start_slide("panels", name, on);
                self.write_all("", &[("panels", &toml_array(&list)), ("panels_version", &config::PANELS_VERSION.to_string())]);
            }
            Hit::Theme(name) => self.write("", "theme", &toml_string(&name)),
            Hit::Language(code) => self.write("general", "language", &toml_string(code)),
            Hit::Unmute(app) => {
                let list: Vec<String> = self.view.cfg.notifications.muted_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("notifications", "muted_apps", &toml_array(&list));
            }
            Hit::Unskip(app) => {
                let list: Vec<String> = self.view.cfg.clipboard.skip_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("clipboard", "skip_apps", &toml_array(&list));
            }
            Hit::OpenData => shell_open(&config::data_dir().to_string_lossy()),
            Hit::OpenConfig => shell_open(&config::config_path().to_string_lossy()),
            Hit::Export | Hit::ChooseBackup => {
                if matches!(hit, Hit::Export) { backup::export() } else { backup::choose() }
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_BACKUP, CHECK_MS, None);
                }
            }
            Hit::Restore => {
                if backup::restore() {
                    crate::update::ask_restart();
                }
            }
            Hit::ForgetBackup => backup::forget(),
            Hit::CheckUpdate => {
                crate::update::check_now();
                self.redraw();
            }
            Hit::InstallUpdate => crate::update::ask_install(),
            Hit::CheckClaude => crate::usage::ask::check_now(),
            Hit::SignInClaude => crate::usage::ask::sign_in(),
            Hit::Project => shell_open(crate::update::PAGE),
            Hit::Licence => show_licence(),
            Hit::Slider(i, track) => {
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.view.drag = Some((i, track, 0.0));
                self.on_drag(x);
                return;
            }
            Hit::Cal(h) => self.on_calendar(h),
            Hit::Apps(h) => self.on_apps(h),
        }
        self.redraw();
    }

    fn on_apps(&mut self, h: AppsHit) {
        let cfg = &self.view.cfg;
        let add = |w: &mut Self, new: config::AiApp| match apps::apps_after_adding(&w.view.cfg, new) {
            Some(list) => {
                w.write("ai", "apps", &crate::ai::apps_toml(&list));
                w.view.apps_said = None;
            }
            None => w.view.apps_said = Some(k!("It is under Ask already.")),
        };
        match h {
            AppsHit::Show(id, show) => {
                if let Some(list) = apps::hidden_after(cfg, id, show) {
                    self.write("ai", "hidden", &toml_array(&list));
                }
            }
            AppsHit::Remove(i) => {
                let list: Vec<config::AiApp> = cfg.ai.apps.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, a)| a.clone()).collect();
                self.write("ai", "apps", &crate::ai::apps_toml(&list));
            }
            AppsHit::Add(new) => add(self, new),
            AppsHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => add(self, new),
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
            AppsHit::Player(id) => self.write("music", "player", &toml_string(&id)),
        }
    }

    fn on_calendar(&mut self, h: CalHit) {
        match h {
            CalHit::Provider(i) => self.view.provider = i,
            CalHit::Open(i) => shell_open(PROVIDERS[i.min(PROVIDERS.len() - 1)].page),
            CalHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                feeds::add(&text);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_CHECK, CHECK_MS, None);
                }
            }
            CalHit::Remove(i) => feeds::remove(i),
        }
    }

    fn on_drag(&mut self, x: f32) {
        let Some((i, track, _)) = self.view.drag else { return };
        let Some((_, _, min, max, step)) = self.view.slider_of(i) else { return };
        let v = slider_value((x - track.x) / track.w, min, max, step);
        self.view.drag = Some((i, track, v));
        self.redraw();
    }

    fn on_drag_end(&mut self) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let drag = self.view.drag.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        // A finger leaves nothing under it to light up.
        self.view.ptr = if touch::from_finger() { Pointer::default() } else { Pointer { down: false, ..self.view.ptr } };
        let Some((i, _, v)) = drag else { return };
        if let Some((t, k, _, _, step)) = self.view.slider_of(i) {
            self.write(t, k, &slider_toml(v, step));
        }
        self.redraw();
    }

    /// Sets one key in config.toml (the island reloads it by itself).
    fn write(&mut self, table: &str, key: &str, value: &str) {
        self.write_all(table, &[(key, value)]);
    }

    /// The title bar, in the current language.
    fn retitle(&self) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(tr("Browline Settings")));
        }
    }

    fn write_all(&mut self, table: &str, keys: &[(&str, &str)]) {
        match super::edit::save_keys(table, keys) {
            Ok(c) => {
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.cfg = c;
                self.view.unsaved = None;
            }
            Err(e) => {
                log::debug(&format!("settings: {e}"));
                self.view.unsaved = Some(why_unsaved(&e));
            }
        }
    }
}

impl View {
    /// The whole window; `backdrop` when Windows paints no glass behind it.
    fn draw(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = self.size;
        p.block(RectF { x: 0.0, y: 0.0, w, h }, ground());
        if p.look().brow { p.block(RectF { x: 0.0, y: 0.0, w, h: 4.0 }, p.theme.accent); }
        draw_brand(p);
        for (i, (page, r)) in self.pages.iter().zip(nav_places(self.pages.len(), w)).enumerate() {
            nav_item(p, r, self.ptr.look(r), i == self.page, page.glyph, tr(page.title));
            hits.push((r, Hit::Nav(i)));
        }
        self.draw_page(p, RectF { x: 0.0, y: 0.0, w, h }, hits);
    }

    /// Where the page's cards start to show; they scroll under what is above.
    fn top(&self) -> f32 {
        nav_places(self.pages.len(), self.size.0).last().map_or(NAV_TOP, |r| r.y + r.h) + SUBTITLE_H
    }

    fn row_height(&self, r: &Row) -> f32 {
        row_height(r, self.content_w(), &self.cfg)
    }

    /// How wide the page's cards are.
    fn content_w(&self) -> f32 {
        (self.size.0 - 2.0 * PAD).min(CONTENT_MAX_W)
    }

    /// The preview's height and the gap under it, on the page that has one
    /// (the one with the themes).
    fn preview_room(page: &Page) -> f32 {
        if page.rows.iter().any(|r| matches!(r.control, Control::Themes)) { PREVIEW_H + CARD_GAP } else { 0.0 }
    }

    /// How tall each row of the page is.
    fn row_heights(&self) -> Vec<f32> {
        self.pages[self.page].rows.iter().map(|r| self.row_height(r)).collect()
    }

    /// Keeps the page's scroll within its content.
    fn clamp_scroll(&mut self) {
        let page = &self.pages[self.page];
        let (_, rows) = stack(&self.row_heights(), &cards(&page.rows));
        let total = Self::preview_room(page) + rows;
        let view_h = self.size.1 - self.top();
        self.scroll = self.scroll.clamp(0.0, (total - view_h + BOTTOM_ROOM).max(0.0));
    }

    fn draw_page(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let page = &self.pages[self.page];
        let (x, w) = (area.x + PAD, self.content_w());
        let top = self.top();
        draw_head(p, page, self.unsaved.as_deref(), RectF { x, y: top - SUBTITLE_H + 14.0, w, h: 20.0 });
        let view = RectF { x: area.x, y: top, w: area.w, h: area.h - top };
        if self.scroll > 0.0 {
            // A fine line where the cards slide under the title.
            widgets::hairline(p, area.x, top - 1.0, area.w);
        }
        p.push_clip(view);
        let mut y = top - self.scroll;
        if Self::preview_room(page) > 0.0 {
            self.draw_preview(p, RectF { x, y, w, h: PREVIEW_H });
            y += Self::preview_room(page);
        }
        let heights = self.row_heights();
        let groups = cards(&page.rows);
        let (ys, _) = stack(&heights, &groups);
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        for g in groups {
            // One frame around the settings that belong together.
            let (first, last) = (g.start, g.end - 1);
            let frame = RectF { x, y: y + ys[first], w, h: ys[last] + heights[last] - ys[first] };
            if shows(frame) {
                widgets::card(p, frame);
            }
            for i in g.clone() {
                let r = RectF { x, y: y + ys[i], w, h: heights[i] };
                if !shows(r) {
                    continue;
                }
                if i > first {
                    widgets::hairline(p, r.x + INSET, r.y, r.w - 2.0 * INSET);
                }
                if page.rows[i].control.flips() && !page.rows[i].locked(&self.cfg) {
                    widgets::card_lit(p, r, self.ptr.look(r));
                }
                self.draw_row(p, r, i, &page.rows[i], hits);
            }
        }
        p.pop_clip();
        hits.retain(|(r, h)| matches!(h, Hit::Nav(_)) || shows(*r));
    }

    /// The island as it will look: closed and open, in the current theme.
    fn draw_preview(&self, p: &mut Painter, r: RectF) {
        widgets::card(p, r);
        let theme = self.cfg.active_theme();
        let isl = &self.cfg.island;
        let fill = Rgba(theme.tint.0, theme.tint.1, theme.tint.2, theme.tint.3.max(0xC0));
        let cw = isl.collapsed_w.min(r.w / 2.0 - 40.0);
        let hangs = isl.shape == Shape::Hanging;
        // A notch hangs from the frame, as from the screen's edge.
        let cw = if matches!(isl.idle, Idle::Logo | Idle::Both) { cw.min(140.0) } else { cw };
        let y = if hangs { r.y } else { r.y + r.h / 2.0 - isl.collapsed_h / 2.0 };
        let closed = RectF { x: r.x + r.w * 0.25 - cw / 2.0, y, w: cw, h: isl.collapsed_h };
        let radius = isl.radius_collapsed.min(closed.h / 2.0);
        if hangs {
            let notch = crate::render::shoulder::outline(closed, crate::layout::SHOULDER_DIP, radius);
            p.fill_polygon(&notch, fill);
            if let Some(c) = config::accent::edge(theme) {
                p.stroke(&notch, 1.0, Rgba(c.0, c.1, c.2, 0xC0));
            }
        } else {
            p.round_rect(closed, closed.h / 2.0, fill);
            if let Some(c) = config::accent::edge(theme) {
                p.round_rect_stroke(closed, closed.h / 2.0, 1.0, Rgba(c.0, c.1, c.2, 0xC0));
            }
        }
        let face = crate::ui::timeface::Face::of(isl);
        match isl.idle {
            Idle::Logo => p.glasses(closed.x + closed.w / 2.0 - 18.0, closed.y + closed.h / 2.0 - 7.0, 36.0, theme.accent, theme.text),
            Idle::Clock => crate::app::draw_idle(p, closed, theme, isl.clock_date, face, None, None, 1.0),
            Idle::Both => crate::app::draw_logo(p, closed, theme, [(0.0, theme.accent); 2], None, None, Some(face), 1.0),
            _ => {}
        }
        let (w, h) = crate::layout::island_size_dip(isl, crate::layout::SizeClass::Expanded);
        let k = (r.h - 24.0) / h;
        let open = RectF { w: w * k, h: h * k, x: r.x + r.w * 0.72 - w * k / 2.0, y: if hangs { r.y } else { r.y + 12.0 } };
        p.in_theme(theme, |p| draw_mini(p, open, isl.radius_expanded * k, None, hangs));
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row) -> f32 {
        match &row.control {
            Control::Toggle { .. } | Control::Panel(_) => {
                widgets::SWITCH_W
            }
            Control::Choice { options, .. } => widgets::segments_width(p, &labels(options)),
            Control::Slider { .. } => SLIDER_W + VALUE_W,
            _ => 0.0,
        }
    }

    /// How far on the switch for `table`.`key` is drawn, from 0 to 1: `on`,
    /// unless it was just flipped there and is still sliding.
    fn slid(&self, table: &str, key: &str, on: bool) -> f32 {
        let settled = if on { 1.0 } else { 0.0 };
        match self.flip {
            Some((t, k, to, at)) if t == table && k == key && to == on => {
                let s = widgets::slide(at.elapsed().as_millis() as u64);
                if on { s } else { 1.0 - s }
            }
            _ => settled,
        }
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let locked = row.locked(&self.cfg);
        // Nothing of a locked row lights up, and nothing in it can be pressed.
        let (ptr, live) = (&if locked { Pointer::default() } else { self.ptr }, hits.len());
        // A switch's whole card is pressed to flip it, so the whole card lights up.
        let look = if row.control.flips() { ptr.look(r) } else { Look::Idle };
        self.draw_label(p, r, row);
        let cy = r.y + r.h / 2.0;
        let right = r.x + r.w - INSET;
        match &row.control {
            Control::Toggle { table, key, get } => {
                let on = get(&self.cfg);
                widgets::switch_at(p, right, cy, self.slid(table, key, on), look);
                hits.push((r, Hit::Toggle(table, key, !on)));
            }
            Control::Panel(name) => {
                let on = self.cfg.panels.iter().any(|p| p == name);
                widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
                hits.push((r, Hit::Panel(name, !on)));
            }
            Control::Choice { table, key, options, get } => {
                let names = labels(options);
                let cur = get(&self.cfg);
                let chosen = options.iter().position(|(v, _)| *v == cur);
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v))));
            }
            Control::Slider { .. } => self.draw_slider(p, ptr, right, cy, i, row, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::DataFolder => draw_data(p, ptr, r, hits),
            Control::Backup => draw_backup(p, ptr, r, &backup::state(), hits),
            Control::Updates => draw_updates(p, ptr, r, &crate::update::status(), hits),
            // Switched off, there is only its name.
            Control::ClaudeUsage if !self.cfg.island.claude_usage => {}
            Control::ClaudeUsage => draw_claude(p, ptr, r, &crate::usage::lines(), crate::usage::ask::say() == crate::usage::ask::Say::SignedOut, hits),
            Control::Language => self.draw_languages(p, r, hits),
            Control::Calendars => {
                let mut cal = Vec::new();
                calendars::draw(p, ptr, r, self.provider, &mut cal);
                hits.extend(cal.into_iter().map(|(r, h)| (r, Hit::Cal(h))));
            }
            Control::AiAssistants | Control::AiAdd | Control::Player => {
                let mut got = Vec::new();
                match row.control {
                    Control::AiAssistants => apps::draw_assistants(p, ptr, r, &self.cfg, &mut got),
                    Control::AiAdd => apps::draw_add(p, ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    _ => apps::draw_player(p, ptr, r, &self.cfg, &mut got),
                }
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
        }
        if locked {
            hits.truncate(live);
            // The window's own colour over it, to fade it.
            p.block(RectF { x: r.x + 1.0, y: r.y + 1.0, w: r.w - 2.0, h: r.h - 2.0 }, shut());
        }
    }

    /// The row's name, and what it does under it; a block's sit at its top.
    fn draw_label(&self, p: &mut Painter, r: RectF, row: &Row) {
        let room = self.control_w(p, row);
        let w = r.w - 2.0 * INSET - if room > 0.0 { room + 16.0 } else { 0.0 };
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc { r.y + 12.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 14.0, color: white(), ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let d = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
            p.text(tr(row.desc), RectF { x: r.x + INSET, y: top + 21.0, w, h: 18.0 }, &d);
        }
    }

    fn draw_slider(&self, p: &mut Painter, ptr: &Pointer, right: f32, cy: f32, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Slider { min, max, step, unit, get, .. } = &row.control else { return };
        let dragged = matches!(self.drag, Some((di, _, _)) if di == i);
        let v = match self.drag {
            Some((di, _, dv)) if di == i => dv,
            _ => get(&self.cfg),
        };
        let track = RectF { x: right - SLIDER_W, y: cy - 10.0, w: SLIDER_W, h: 20.0 };
        let hit = RectF { x: track.x - 10.0, y: cy - 14.0, w: track.w + 20.0, h: 28.0 };
        let look = if dragged { Look::Pressed } else { ptr.look(hit) };
        widgets::slider(p, track, (v - min) / (max - min), look);
        let st = TextStyle { size: 12.0, color: faint(0xC8), align: Align::Right, mono: true, ..TextStyle::default() };
        p.text(&format!("{}{unit}", slider_toml(v, *step)), RectF { x: track.x - VALUE_W, y: cy - 9.0, w: VALUE_W - 16.0, h: 18.0 }, &st);
        hits.push((hit, Hit::Slider(i, track)));
    }

    fn draw_themes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = themes_in_row(r.w);
        for (i, name) in self.cfg.theme_names().into_iter().enumerate() {
            let Some(t) = self.cfg.themes.get(name) else { continue };
            let x = r.x + INSET + (i % in_row) as f32 * (SWATCH_W + SWATCH_GAP);
            let card = RectF { x, y: r.y + 60.0 + (i / in_row) as f32 * SWATCH_STEP, w: SWATCH_W, h: 72.0 };
            let look = self.ptr.look(card);
            let ring = RectF { x: card.x - 3.5, y: card.y - 3.5, w: card.w + 7.0, h: card.h + 7.0 };
            if *name == self.cfg.theme {
                p.round_rect_stroke(ring, t.look.parts().radius.1 * 0.4 + 3.5, 2.0, p.theme.accent);
            } else if look != Look::Idle {
                p.round_rect_stroke(ring, t.look.parts().radius.1 * 0.4 + 3.5, 1.5, lit(0x40, look));
            }
            p.in_theme(t, |p| draw_mini(p, card, t.look.parts().radius.1 * 0.4, Some(&theme_name(name)), false));
            if look == Look::Pressed {
                p.round_rect(card, R_CARD - 1.0, Rgba(0, 0, 0, 0x30));
            }
            hits.push((card, Hit::Theme(name.to_string())));
        }
    }

    /// Every language as a chip; "Same as Windows" says which one that is.
    fn draw_languages(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = languages_in_row(r.w);
        // The chips share the card's width.
        let w = (r.w - 2.0 * INSET - (in_row - 1) as f32 * LANG_GAP) / in_row as f32;
        let chosen = chosen_language(&self.cfg.general.language);
        for (i, (code, name)) in languages().into_iter().enumerate() {
            let x = r.x + INSET + (i % in_row) as f32 * (w + LANG_GAP);
            let chip = RectF { x, y: r.y + LANG_TOP + (i / in_row) as f32 * LANG_STEP, w, h: LANG_H };
            let system = code == crate::i18n::SYSTEM;
            let sub = system.then(|| crate::i18n::windows_lang().native_name());
            widgets::chip(p, &self.ptr, chip, if system { tr(name) } else { name }, sub, code == chosen);
            hits.push((chip, Hit::Language(code)));
        }
    }

    /// A list of apps as chips, each with × to take it off; `hint` when empty.
    fn draw_chips(&self, p: &mut Painter, r: RectF, list: &[String], hint: &str, off: fn(String) -> Hit, hits: &mut Vec<(RectF, Hit)>) {
        let y = r.y + 58.0;
        if list.is_empty() {
            let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 12.0, color: white(), ..TextStyle::default() };
        let mut x = r.x + INSET;
        for app in list {
            let w = p.text_width(app, &st).ceil() + 40.0;
            let chip = RectF { x, y, w, h: 28.0 };
            p.round_rect(chip, R_CONTROL, faint(0x14));
            p.round_rect_stroke(chip, R_CONTROL, 1.0, faint(0x14));
            p.text(app, RectF { x: chip.x + 12.0, w: chip.w - 34.0, ..chip }, &st);
            let x_btn = RectF { x: chip.x + chip.w - 26.0, w: 24.0, ..chip };
            widgets::cross(p, &self.ptr, x_btn, 9.0);
            hits.push((x_btn, off(app.clone())));
            x += w + 8.0;
        }
    }

    fn slider_of(&self, i: usize) -> Option<(&'static str, &'static str, f32, f32, f32)> {
        match self.pages[self.page].rows.get(i)?.control {
            Control::Slider { table, key, min, max, step, .. } => Some((table, key, min, max, step)),
            _ => None,
        }
    }
}

/// Where the pages' names go in a window `w` wide: as many to a line as have
/// room, all as wide as each other.
fn nav_places(n: usize, w: f32) -> Vec<RectF> {
    let room = w - 2.0 * PAD;
    let fit = (((room + NAV_GAP) / (NAV_LEAST + NAV_GAP)) as usize).clamp(1, n.max(1));
    // Full lines rather than a last one with one or two.
    let across = n.div_ceil(n.div_ceil(fit).max(1)).max(1);
    let cell = (room + NAV_GAP) / across as f32 - NAV_GAP;
    (0..n).map(|i| RectF { x: PAD + (i % across) as f32 * (cell + NAV_GAP), y: NAV_TOP + (i / across) as f32 * (NAV_H + NAV_GAP), w: cell, h: NAV_H }).collect()
}

/// A page's name with its icon: on a block of the accent when chosen.
fn nav_item(p: &mut Painter, r: RectF, look: Look, on: bool, glyph: char, name: &str) {
    let accent = p.theme.accent;
    if on {
        p.round_rect(r, r.h / 2.0, accent);
    } else {
        p.round_rect(r, r.h / 2.0, lit(0x08, look));
    }
    let ink = if on { p.ink_on(p.theme.accent) } else { white() };
    p.icon(glyph, RectF { x: r.x + 10.0, w: NAV_ICON, ..r }, NAV_ICON, if on { ink } else { accent });
    let st = TextStyle { size: 13.0, weight: if on { 700 } else { 400 }, color: ink, ..TextStyle::default() };
    p.text(name, RectF { x: r.x + 33.0, w: r.w - 37.0, ..r }, &st);
}

/// The app's glasses, its name and "Settings" on one line.
fn draw_brand(p: &mut Painter) {
    let accent = p.theme.accent;
    p.glasses(PAD, 22.0, 46.0, accent, faint(0xD0));
    let title = TextStyle { size: 20.0, weight: 700, color: white(), ..TextStyle::default() };
    let x = PAD + 60.0;
    let w = p.text_width("Browline", &title).ceil() + 2.0;
    p.text("Browline", RectF { x, y: 16.0, w, h: 30.0 }, &title);
    let sub = TextStyle { size: 14.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Settings"), RectF { x: x + w + 10.0, y: 18.0, w: 200.0, h: 28.0 }, &sub);
}

/// What the window says when a change couldn't be saved.
fn why_unsaved(e: &SaveError) -> String {
    match e {
        SaveError::Disk(_) => trf("Not saved. Browline can't write to its folder: {}", &[&config::data_dir().display()]),
        SaveError::Refused(_) => tr("Not saved. There is a mistake in config.toml.").into(),
    }
}

/// What the page is about, or `trouble` in its place.
fn draw_head(p: &mut Painter, page: &Page, trouble: Option<&str>, r: RectF) {
    let sub = TextStyle { size: 14.0, weight: 600, color: if trouble.is_some() { TROUBLE } else { white() }, ..TextStyle::default() };
    p.block(RectF { w: 3.0, ..r }, if trouble.is_some() { TROUBLE } else { p.theme.accent });
    p.text(trouble.unwrap_or(tr(page.subtitle)), RectF { x: r.x + 12.0, w: r.w - 12.0, ..r }, &sub);
}

/// A row: without a description, and with one.
const ROW_H: f32 = 50.0;
const ROW_DESC_H: f32 = 64.0;

/// A slider's track, and the room for its value to its left.
const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 80.0;

/// Theme cards.
const SWATCH_W: f32 = 118.0;
const SWATCH_GAP: f32 = 14.0;
const SWATCH_STEP: f32 = 88.0;

/// Language chips: from the row's top to the first, their least width and
/// their height, and the step from one line of them to the next.
const LANG_TOP: f32 = 60.0;
const LANG_W: f32 = 130.0;
const LANG_H: f32 = 42.0;
const LANG_GAP: f32 = 10.0;
const LANG_STEP: f32 = LANG_H + LANG_GAP;

fn languages_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + LANG_GAP) / (LANG_W + LANG_GAP)).max(1.0) as usize
}

/// The language row's height in a card this wide.
fn language_height(w: f32) -> f32 {
    LANG_TOP + languages().len().div_ceil(languages_in_row(w)) as f32 * LANG_STEP - LANG_GAP + 20.0
}

/// How many fit side by side in a row this wide.
fn themes_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + SWATCH_GAP) / (SWATCH_W + SWATCH_GAP)).max(1.0) as usize
}

fn row_height(r: &Row, w: f32, cfg: &Config) -> f32 {
    match r.control {
        Control::Themes => 66.0 + cfg.themes.len().div_ceil(themes_in_row(w)) as f32 * SWATCH_STEP,
        Control::AiAssistants => apps::assistants_height(cfg, w),
        Control::AiAdd => apps::add_height(cfg, w),
        Control::Player => apps::player_height(cfg, w),
        Control::Muted | Control::Skipped => 100.0,
        Control::DataFolder => 150.0,
        // As high with one line as with three: nothing jumps when they come.
        Control::ClaudeUsage => if cfg.island.claude_usage { 152.0 } else { ROW_H },
        Control::Backup => if backup_words(&backup::state()).is_some() { 134.0 } else { 108.0 },
        Control::Updates => {
            let rows = button_rows(&update_buttons(&crate::update::status()).map(|(label, _)| label), w - 2.0 * INSET).last().map_or(0, |last| *last);
            112.0 + rows as f32 * BUTTON_ROW
        }
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::Language => language_height(w),
        _ if r.desc.is_empty() => ROW_H,
        _ => ROW_DESC_H,
    }
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() { tr("Notifications: set up") } else { tr("Notifications: not set up yet: see Catch up") };
    let st = TextStyle { size: 11.5, color: faint(0x88), ..TextStyle::default() };
    p.text(ident, RectF { x: r.x + INSET, y: r.y + 124.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
}

fn draw_buttons<const N: usize>(p: &mut Painter, ptr: &Pointer, mut x: f32, y: f32, all: [(&str, Hit); N], hits: &mut Vec<(RectF, Hit)>) {
    for (label, hit) in all {
        let b = widgets::button(p, ptr, x, y, label);
        hits.push((b, hit));
        x += b.w + 10.0;
    }
}

fn backup_words(s: &backup::State) -> Option<&'static str> {
    use backup::State;
    match s {
        State::Idle | State::Choosing => None,
        State::Saved => Some(tr("Saved. Anyone who has the file can read the notes in it.")),
        State::Ready => Some(tr("This replaces your settings, notes, tasks and reminders.")),
        State::Trouble(t) => Some(tr(t)),
    }
}

fn draw_backup(p: &mut Painter, ptr: &Pointer, r: RectF, s: &backup::State, hits: &mut Vec<(RectF, Hit)>) {
    let buttons = match s {
        backup::State::Ready => [(tr("Restore and restart"), Hit::Restore), (tr("Cancel"), Hit::ForgetBackup)],
        _ => [(tr("Export"), Hit::Export), (tr("Restore"), Hit::ChooseBackup)],
    };
    draw_buttons(p, ptr, r.x + INSET, r.y + 62.0, buttons, hits);
    if let Some(words) = backup_words(s) {
        let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
        p.text(words, RectF { x: r.x + INSET, y: r.y + 104.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    }
}

/// What to say about updates, and the button for it.
fn update_words(s: &Status) -> (Option<String>, &'static str, Hit) {
    let check = |words: &str| ((!words.is_empty()).then(|| words.to_string()), tr("Check for updates"), Hit::CheckUpdate);
    match s {
        Status::Unknown => check(""),
        Status::Looking => check(tr("Looking…")),
        Status::Latest => check(tr("This is the newest")),
        Status::Trouble => check(tr("GitHub couldn't be asked")),
        Status::Ready(o) => (Some(trf("{} is ready", &[&o.version])), tr("Install and restart"), Hit::InstallUpdate),
    }
}

fn draw_updates(p: &mut Painter, ptr: &Pointer, r: RectF, status: &Status, hits: &mut Vec<(RectF, Hit)>) {
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let mut line = trf("Version {}", &[&env!("CARGO_PKG_VERSION")]);
    if let Some(words) = update_words(status).0 {
        line = format!("{line}  ·  {words}");
    }
    p.text(&line, RectF { x: r.x + INSET, y: r.y + 40.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    let all = update_buttons(status);
    let rows = button_rows(&all.each_ref().map(|(label, _)| *label), r.w - 2.0 * INSET);
    let mut x = r.x + INSET;
    for (i, (label, hit)) in all.into_iter().enumerate() {
        if i > 0 && rows[i] != rows[i - 1] {
            x = r.x + INSET;
        }
        let b = widgets::button(p, ptr, x, r.y + 68.0 + rows[i] as f32 * BUTTON_ROW, label);
        hits.push((b, hit));
        x += b.w + BUTTON_GAP;
    }
}

/// The limits line by line, and what can be done about them.
fn draw_claude(p: &mut Painter, ptr: &Pointer, r: RectF, lines: &[String], signed_out: bool, hits: &mut Vec<(RectF, Hit)>) {
    for (i, line) in lines.iter().enumerate() {
        let last = i + 1 == lines.len();
        let st = TextStyle { size: 12.0, color: faint(if last { 0x98 } else { 0xD8 }), ellipsis: true, ..TextStyle::default() };
        p.text(line, RectF { x: r.x + INSET, y: r.y + 38.0 + i as f32 * 20.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    }
    let (x, y) = (r.x + INSET, r.y + 104.0);
    if signed_out {
        draw_buttons(p, ptr, x, y, [(tr("Sign in"), Hit::SignInClaude), (tr("Check now"), Hit::CheckClaude)], hits);
    } else {
        draw_buttons(p, ptr, x, y, [(tr("Check now"), Hit::CheckClaude)], hits);
    }
}

const BUTTON_GAP: f32 = 10.0;
/// From one line of buttons to the next.
const BUTTON_ROW: f32 = 40.0;

/// The buttons under the version.
fn update_buttons(status: &Status) -> [(&'static str, Hit); 3] {
    let (_, label, hit) = update_words(status);
    [(label, hit), (tr("Project page"), Hit::Project), (tr("Licence"), Hit::Licence)]
}

/// Which line each button goes on in a card `w` wide. The widths are
/// estimates on the large side, so none reaches past the card.
fn button_rows(labels: &[&str], w: f32) -> Vec<usize> {
    let width = |s: &str| 40.0 + s.chars().map(|c| if c as u32 >= 0x2E80 { 13.5 } else { 7.5 }).sum::<f32>();
    let (mut x, mut row) = (0.0, 0);
    labels
        .iter()
        .map(|s| {
            let b = width(s);
            if x > 0.0 && x + b > w {
                (x, row) = (0.0, row + 1);
            }
            x += b + BUTTON_GAP;
            row
        })
        .collect()
}

/// A small picture of the open island at `r`, in the painter's theme: where
/// its tabs are, its corners and lettering, how it marks and slides.
fn draw_mini(p: &mut Painter, r: RectF, radius: f32, name: Option<&str>, hangs: bool) {
    let t = p.theme.clone();
    let look = p.look();
    let light = |a: u8| Rgba(t.text.0, t.text.1, t.text.2, a);
    let fill = Rgba(t.tint.0, t.tint.1, t.tint.2, t.tint.3.max(0xE8));
    let line = config::accent::edge(&t).map_or(light(0x30), |c| Rgba(c.0, c.1, c.2, 0x90));
    if hangs {
        let shape = crate::render::shoulder::outline(r, crate::layout::SHOULDER_DIP * 0.6, radius);
        p.fill_polygon(&shape, fill);
        p.stroke(&shape, 1.0, line);
    } else {
        p.round_rect(r, radius, fill);
        p.round_rect_stroke(r, radius, 1.0, line);
    }
    if look.brow {
        p.block(RectF { x: r.x + 6.0, w: r.w - 12.0, h: 2.0, ..r }, t.accent);
    }
    const TABS: usize = 5;
    let side = look.nav.is_side();
    let room = if side { r.w * 0.15 } else { r.h * 0.2 };
    let (step, start) = if side { ((r.h - 12.0) / TABS as f32, r.y + 7.0) } else { ((r.w * 0.62) / TABS as f32, r.x + 9.0) };
    for i in 0..TABS {
        let along = start + i as f32 * step;
        let across = match look.nav {
            Nav::Left => r.x + 4.0,
            Nav::Right => r.x + r.w - room,
            Nav::Top => r.y + 5.0,
            Nav::Bottom => r.y + r.h - room - 1.0,
        };
        let cell = if side { RectF { x: across, y: along, w: room - 4.0, h: step - 2.0 } } else { RectF { x: along, y: across, w: step - 2.0, h: room - 3.0 } };
        let ink = if i == 1 { p.mark(cell, 4.0, RectF { y: cell.y + cell.h - 2.0, h: 2.0, ..cell }) } else { light(0x90) };
        p.circle(cell.x + cell.w / 2.0, cell.y + cell.h / 2.0, 1.8, ink);
    }
    let body = match look.nav {
        Nav::Left => RectF { x: r.x + room, w: r.w - room, ..r },
        Nav::Right => RectF { w: r.w - room, ..r },
        Nav::Top => RectF { y: r.y + room, h: r.h - room, ..r },
        Nav::Bottom => RectF { h: r.h - room, ..r },
    };
    let body = RectF { x: body.x + 9.0, w: body.w - 18.0, y: body.y + 6.0, h: body.h - 10.0 };
    match name {
        Some(name) => {
            let st = TextStyle { size: 12.0, weight: 600, color: t.text, ..TextStyle::default() };
            p.text(name, RectF { h: 18.0, ..body }, &st);
        }
        None => {
            for (i, part) in [0.55, 0.8].into_iter().enumerate() {
                let line = RectF { x: body.x, y: body.y + 4.0 + i as f32 * 12.0, w: body.w * part, h: 5.0 };
                p.round_rect(line, 2.5, light(if i == 0 { 0xD0 } else { 0x60 }));
            }
        }
    }
    p.slider(RectF { y: body.y + body.h - 13.0, h: 10.0, ..body }, 0.45, t.accent);
}

/// What a theme card says: the built-in ones in the current language,
/// one of the user's own as it is named.
fn theme_name(name: &str) -> String {
    let builtin = match name {
        config::WALLPAPER_THEME => k!("Wallpaper"),
        "glass" => k!("Glass"),
        "mono" => k!("Mono"),
        "black" => k!("Black"),
        "graphite" => k!("Graphite"),
        "light" => k!("Light"),
        "ocean" => k!("Ocean"),
        "forest" => k!("Forest"),
        "sunset" => k!("Sunset"),
        "rose" => k!("Rose"),
        "violet" => k!("Violet"),
        _ => return capitalise(name),
    };
    tr(builtin).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn read_config() -> Config {
    let text = std::fs::read_to_string(config::config_path()).unwrap_or_default();
    config::parse(&text).unwrap_or_default()
}

/// Puts the licence beside the app's data and opens it.
fn show_licence() {
    let file = config::data_dir().join("LICENSE.txt");
    match std::fs::write(&file, include_str!("../../LICENSE")) {
        Ok(()) => shell_open(&file.to_string_lossy()),
        Err(e) => log::debug(&format!("licence not written: {e}")),
    }
}

fn shell_open(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Where each row starts below the top of the page's content, and how tall
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart.
fn stack(heights: &[f32], cards: &[Range<usize>]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        for i in card.clone() {
            ys[i] = y;
            y += heights[i];
        }
    }
    (ys, y)
}

/// The place of the topmost thing under the pointer, if any.
fn under(hits: &[(RectF, Hit)], at: Option<(f32, f32)>) -> Option<RectF> {
    let (x, y) = at?;
    hits.iter().rev().map(|(r, _)| *r).find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window at its first size, less the title bar.
    const W: f32 = START_W;
    const H: f32 = START_H - 32.0;

    fn view(title: &str, ptr: Pointer) -> View {
        let pages = pages();
        let page = pages.iter().position(|p| p.title == title).expect("page");
        let mut v = View { pages, page, cfg: crate::ui::painter::shot::config(), scroll: 0.0, drag: None, provider: 0, apps_said: None, unsaved: None, ptr, size: (W, H), flip: None };
        v.clamp_scroll();
        v
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| p.in_theme(&widgets::wear(v.cfg.active_theme()), |p| v.draw(p, &mut hits)));
        hits
    }

    #[test]
    fn the_pages_names_stay_apart_and_inside_at_any_width() {
        let n = pages().len();
        for w in [MIN_W, START_W, 1600.0] {
            let all = nav_places(n, w);
            assert_eq!(all.len(), n);
            assert!(all.iter().all(|r| r.w >= NAV_LEAST - 1.0 && r.x >= PAD && r.x + r.w <= w - PAD + 0.01), "{w}");
            assert!(all.windows(2).all(|p| p[1].x >= p[0].x + p[0].w || p[1].y >= p[0].y + p[0].h), "{w}");
            assert!(all[n - 1].y + NAV_H < MIN_H / 2.0, "room for the page: {w}");
        }
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for page in pages() {
            let hits = drawn("settings-any", &view(page.title, Pointer::default()));
            assert!(hits.iter().any(|(_, h)| !matches!(h, Hit::Nav(_))), "{}", page.title);
            for (r, h) in &hits {
                assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{}: {h:?} at {r:?}", page.title);
            }
        }
    }

    #[test]
    fn a_change_that_was_not_saved_says_why() {
        assert!(why_unsaved(&SaveError::Disk("denied".into())).contains("folder"));
        assert!(why_unsaved(&SaveError::Refused("bad".into())).contains("config.toml"));
        let mut v = view("General", Pointer::default());
        v.unsaved = Some("Not saved. Browline can't write to its folder: C:\\Program Files\\Browline\\data".into());
        crate::ui::painter::shot::take("settings-unsaved", 900, 300, |p| v.draw(p, &mut Vec::new()));
    }

    #[test]
    fn a_flipped_switch_slides_from_its_old_side() {
        let mut v = view("General", Pointer::default());
        v.flip = Some(("general", "start_with_windows", true, Instant::now()));
        assert!(v.slid("general", "start_with_windows", true) < 0.2, "just flipped: still near off");
        assert_eq!(v.slid("general", "other", true), 1.0, "other switches stay put");
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "the change did not take: no slide");
        v.flip = Some(("general", "start_with_windows", false, Instant::now() - Duration::from_secs(1)));
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "settled off");
    }

    #[test]
    fn the_docks_settings_wait_until_it_is_on() {
        let mut v = view("Taskbar", Pointer::default());
        let on_page = |h: &Vec<(RectF, Hit)>| h.iter().filter(|(_, h)| !matches!(h, Hit::Nav(_))).count();
        let off = drawn("settings-taskbar-off", &v);
        assert!(on_page(&off) == 1 && off.iter().any(|(_, h)| matches!(h, Hit::Toggle("taskbar", "enabled", true))), "only its own switch");
        v.cfg.taskbar.enabled = true;
        assert!(on_page(&drawn("settings-taskbar-on", &v)) > 8);
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - 2.0 * PAD - 1.0 && r.h >= ROW_H, "{r:?}");
    }

    /// Run with NP_SHOTS set to look at them.
    /// Long and non-Latin text in the Settings window. Run alone with NP_SHOTS
    /// set: it changes the app's language while it draws.
    #[test]
    #[ignore]
    fn picture_settings_languages() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::Ja, "ja"), (Lang::Hi, "hi"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::ZhCn, "zh"), (Lang::Ko, "ko"), (Lang::Es, "es"), (Lang::He, "he")] {
            set(lang);
            drawn(&format!("settings-taskbar-{name}"), &view("Taskbar", Pointer::default()));
        }
        set(Lang::En);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_claude() {
        let mut v = view("General", Pointer::default());
        v.cfg.island.claude_usage = true;
        v.scroll = f32::MAX;
        v.clamp_scroll();
        drawn("settings-claude", &v);
        let some = ["5-hour limit: 67% used, resets 21:40", "Weekly limit: 40% used, resets Mon 11:30", "Updated 2 min ago"].map(String::from);
        crate::ui::painter::shot::take("settings-claude-cards", 700, 340, |p| {
            p.block(RectF { x: 0.0, y: 0.0, w: 700.0, h: 340.0 }, ground());
            for (i, lines) in [&some[..], &["Sign in to Claude".to_string()][..]].into_iter().enumerate() {
                draw_claude(p, &Pointer::default(), RectF { x: 10.0, y: 10.0 + i as f32 * 165.0, w: 680.0, h: 152.0 }, lines, i == 1, &mut Vec::new());
            }
        });
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_about() {
        drawn("settings-about", &view("Data & about", Pointer::default()));
        backup::pretend_chosen(&std::env::temp_dir().join("no-such-folder"));
        crate::i18n::set(crate::i18n::Lang::De);
        let mut narrow = view("Data & about", Pointer::default());
        narrow.size = (MIN_W, MIN_H - 32.0);
        crate::ui::painter::shot::take("settings-backup-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, &mut Vec::new()));
        crate::i18n::set(crate::i18n::Lang::En);
        backup::forget();
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_ai() {
        let mut v = view("AI", Pointer::default());
        v.cfg.ai.hidden = vec!["poe".into(), "kimi".into()];
        v.cfg.ai.apps = vec![
            config::AiApp { name: "Claude".into(), target: r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into() },
            config::AiApp { name: "Phind".into(), target: "https://www.phind.com/".into() },
        ];
        v.apps_said = Some("The clipboard has no link or program path.");
        drawn("settings-ai", &v);
        v.scroll = f32::MAX;
        v.clamp_scroll();
        drawn("settings-ai-end", &v);
        let mut m = view("Music", Pointer::default());
        m.cfg.music.player = "Spotify.exe".into();
        drawn("settings-music", &m);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        drawn("settings-general", &view("General", at(600.0, 140.0)));
        let mut language = view("General", at(560.0, 560.0));
        language.scroll = f32::MAX;
        language.clamp_scroll();
        drawn("settings-language", &language);
        drawn("settings-appearance", &view("Appearance", at(120.0, 98.0)));
        drawn("settings-taskbar", &view("Taskbar", Pointer { at: Some((697.0, 282.0)), down: true }));
        drawn("settings-tabs", &view("Tabs", at(780.0, 190.0)));
        drawn("settings-data", &view("Data & about", at(330.0, 205.0)));
        drawn("settings-calendar", &view("Calendar", Pointer::default()));
        let mut narrow = view("Taskbar", at(330.0, 210.0));
        narrow.size = (MIN_W, MIN_H - 32.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, &mut hits));
    }

    #[test]
    fn buttons_that_dont_fit_go_on_the_next_line() {
        let labels = ["Check for updates", "Project page", "YouTube", "Support Browline"];
        assert_eq!(button_rows(&labels, 900.0), [0, 0, 0, 0]);
        assert_eq!(button_rows(&labels, 460.0), [0, 0, 0, 1]);
        assert_eq!(button_rows(&labels, 10.0), [0, 1, 2, 3], "one a line at worst, never an empty line");
    }

    #[test]
    fn rows_of_a_card_touch_and_cards_stand_apart() {
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[]), (vec![], 0.0));
    }

    #[test]
    fn the_pointer_is_over_the_topmost_thing() {
        let a = RectF { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let b = RectF { x: 60.0, y: 10.0, w: 20.0, h: 20.0 };
        let hits = [(a, Hit::Nav(0)), (b, Hit::OpenData)];
        assert_eq!(under(&hits, Some((70.0, 20.0))), Some(b));
        assert_eq!(under(&hits, Some((10.0, 20.0))), Some(a));
        assert_eq!(under(&hits, Some((10.0, 50.0))), None);
        assert_eq!(under(&hits, None), None);
    }
}
