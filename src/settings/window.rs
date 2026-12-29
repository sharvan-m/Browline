//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a column of six groups on the left with a search on top, and rows of
//! switches, choices and sliders beside it. Every change is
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
    WM_APP, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_DPICHANGED, WM_GETMINMAXINFO, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, PlayerHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{Before, Change, SaveError, toml_array, toml_string};
use super::looks;
use super::mine::{self, Idea};
use super::search;
use crate::calendar::feeds::{self, Check};
use super::model::{Control, Page, Row, cards, chosen_language, languages, groups, needs, slider_toml, slider_value, toggle_panel, usual_for};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, white, ground, faint, lit};
use crate::backup;
use crate::config::{self, Config, Nav, Rgba};
use crate::jobs::habits;
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::update::Status;
use crate::log;
use crate::render::device::RenderDevice;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::motion::Spring;
use crate::ui::touch;

const CLASS: PCWSTR = w!("BrowlineSettings");
const START_W: f32 = 1000.0;
const START_H: f32 = 720.0;
const MIN_W: f32 = 860.0;
const MIN_H: f32 = 620.0;
/// The colour of what went wrong.
/// Over a setting that waits for another one: the window's ground, half there.
fn shut() -> Rgba {
    let g = ground();
    Rgba(g.0, g.1, g.2, 0xA8)
}
const TROUBLE: Rgba = Rgba(0xFF, 0x8A, 0x8A, 0xFF);
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 860.0;
/// Between two groups of rows, and before a section after another.
const CARD_GAP: f32 = 20.0;
const SECTION_GAP: f32 = 16.0;
/// A section's name and what it is about.
const HEAD_H: f32 = 66.0;
/// Room left under the last row when scrolled to the end.
const BOTTOM_ROOM: f32 = 32.0;
const WHEEL_STEP: f32 = 60.0;
/// The column on the left, its search field and the groups in it.
const SIDE_W: f32 = 216.0;
const SIDE_PAD: f32 = 12.0;
const FIELD_Y: f32 = 62.0;
const FIELD_H: f32 = 34.0;
const GROUPS_Y: f32 = 112.0;
const GROUP_H: f32 = 38.0;
const SECTION_H: f32 = 28.0;
/// Under the sections of the group that is open.
const SECTIONS_END: f32 = 8.0;
/// The brow beside the current group.
const BROW: (f32, f32) = (3.0, 20.0);
/// The desktop in small on top of Look: it stays while the rest scrolls.
const PREVIEW_H: f32 = 204.0;
const PREVIEW_Y: f32 = 16.0;
/// What the search found: one line each.
const FOUND_H: f32 = 54.0;
/// How long a setting that was gone to stays marked.
const FOUND_MS: u64 = 1800;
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
    /// One habit rests, or works again; or goes.
    PauseHabit(usize, bool),
    RemoveHabit(usize),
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
    /// A section of the current group: its first row.
    Section(usize),
    /// The search field, emptying it, and one thing it found.
    Search,
    ClearSearch,
    Go(usize, usize),
    /// A setting's usual value again.
    Usual(usize),
    Undo,
    /// A complete look (`looks::ALL`).
    Whole(usize),
    /// The small desktop: the pointer over it opens its notch.
    Desk,
    /// "Make it mine": its page, one tick, all that is ticked, and away.
    Mine,
    Tick(usize),
    UseMine,
    LeaveMine,
    /// Ask Claude Code for the limits again, or open its sign-in.
    CheckClaude,
    SignInClaude,
    Licence,
    Cal(CalHit),
    Apps(PlayerHit),
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
/// Looks again while Windows' dialog for a backup is up.
const TIMER_BACKUP: usize = 4;
const SLIDE_FRAME_MS: u32 = crate::ui::motion::FRAME_MS;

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
    /// Why the last change wasn't saved, until one is.
    unsaved: Option<String>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
    /// The settings nobody has changed, for "Back to usual".
    usual: Config,
    /// What the last change replaced.
    undo: Option<Before>,
    /// What is typed in the search field, whether it has the keys, and which
    /// of the found ones Enter takes.
    query: String,
    typing: bool,
    pick: usize,
    /// The setting just gone to, and when.
    found: Option<(usize, Instant)>,
    /// The page's content came up then.
    turned: Option<Instant>,
    /// The group that was open before, and how far this one is unfolded
    /// (0 to 100).
    was: usize,
    unfold: Spring,
    /// Where the brow is, down the column.
    brow: Spring,
    /// How far the small desktop's notch is open (0 to 100).
    desk: Spring,
    /// When the springs last moved.
    stepped: Option<Instant>,
    /// The complete looks as they are.
    looks: Vec<Config>,
    /// What "Make it mine" suggests, while its page is up.
    mine: Option<Vec<Idea>>,
}

impl View {
    fn new(cfg: Config) -> View {
        let usual = usual_for(&cfg);
        let mut v = View {
            pages: groups(), page: 0, cfg, scroll: 0.0, drag: None, provider: 0, unsaved: None, ptr: Pointer::default(), size: (0.0, 0.0), flip: None,
            usual, undo: None, query: String::new(), typing: false, pick: 0, found: None, turned: None, was: 0, unfold: Spring::still(100.0),
            brow: Spring::default(), desk: Spring::default(), stepped: None, looks: looks::ALL.iter().map(looks::Whole::config).collect(), mine: None,
        };
        v.brow.jump(v.brow_place());
        v
    }

    fn set_config(&mut self, cfg: Config) {
        self.usual = usual_for(&cfg);
        self.cfg = cfg;
    }

    /// Where the brow belongs once everything has come to rest.
    fn brow_place(&self) -> f32 {
        let r = self.places(1.0).groups[self.page];
        r.y + r.h / 2.0
    }

    /// Opens a group, at the top.
    fn turn_to(&mut self, page: usize) {
        self.query.clear();
        self.typing = false;
        self.mine = None;
        self.found = None;
        self.scroll = 0.0;
        self.turned = Some(Instant::now());
        if page != self.page {
            self.was = self.page;
            self.page = page;
            self.unfold.jump(0.0);
            self.unfold.send(100.0);
        }
        self.brow.send(self.brow_place());
    }

    /// Goes to one setting and marks it for a moment.
    fn go_to(&mut self, page: usize, row: usize) {
        self.turn_to(page);
        let y = self.stacked().0[row];
        self.scroll = y - if self.pages[page].rows[row].head.is_some() { HEAD_H } else { 60.0 };
        self.clamp_scroll();
        self.found = Some((row, Instant::now()));
    }

    fn results(&self) -> Vec<(usize, usize)> {
        search::find(&self.pages, &self.query)
    }

    /// Something still moves: the next frame will be another.
    fn moving(&self) -> bool {
        let recent = |t: Option<Instant>, ms: u64| t.is_some_and(|t| t.elapsed() < Duration::from_millis(ms));
        self.unfold.moving()
            || self.brow.moving()
            || self.desk.moving()
            || recent(self.flip.map(|f| f.3), widgets::SWITCH_MS)
            || recent(self.found.map(|f| f.1), FOUND_MS)
            || recent(self.turned, TURN_MS)
    }

    /// Moves everything on to now. With Windows' animations off it is there
    /// at once.
    fn step(&mut self) {
        let dt = self.stepped.map_or(1.0 / 60.0, |t| t.elapsed().as_secs_f32());
        let still = !crate::ui::hover::animations_on();
        for s in [&mut self.unfold, &mut self.brow, &mut self.desk] {
            if still {
                s.jump(s.goal());
            } else {
                s.step(dt, 1.0);
            }
        }
        if still {
            self.turned = None;
        }
        if !self.moving() {
            (self.flip, self.found, self.turned) = (None, None, None);
        }
        self.stepped = self.moving().then(Instant::now);
    }
}

/// A page's content comes up a little after it was asked for.
const TURN_MS: u64 = (crate::ui::motion::CONTENT_WAIT_MS + crate::ui::motion::CONTENT_MS) as u64;

/// Where things are in the column.
struct Places {
    groups: Vec<RectF>,
    /// The current group's sections: where, and their first rows.
    sections: Vec<(RectF, usize)>,
    mine: RectF,
    undo: RectF,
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
            view: View::new(read_config()),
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
                self.view.set_config(read_config());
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
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                self.view.step();
                if !self.view.moving() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_CHAR => {
                self.on_char(wparam.0 as u32);
                self.animate();
            }
            WM_KEYDOWN => {
                if !self.on_key(wparam.0 as u16) {
                    return None;
                }
                self.animate();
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
                self.view.set_config(read_config());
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
            let desk = matches!(self.hit_at(at), Some(Hit::Desk));
            self.view.desk.send(if desk { 100.0 } else { 0.0 });
            self.animate();
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        let was = under(&self.hits, self.view.ptr.at);
        self.view.ptr = Pointer::default();
        if was.is_some() {
            self.view.desk.send(0.0);
            self.animate();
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
        self.animate();
    }

    /// Draws frames for as long as something moves.
    fn animate(&mut self) {
        if self.view.moving() {
            self.view.stepped.get_or_insert_with(Instant::now);
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
            }
        }
        self.redraw();
    }

    /// A letter typed anywhere in the window goes into the search.
    fn on_char(&mut self, c: u32) {
        const BACK: u32 = 8;
        const ENTER: u32 = 13;
        const ESC: u32 = 27;
        const CTRL_F: u32 = 6;
        const CTRL_Z: u32 = 26;
        let v = &mut self.view;
        match c {
            BACK => {
                v.query.pop();
            }
            ENTER => {
                if let Some(&(page, row)) = v.results().get(v.pick) {
                    v.go_to(page, row);
                }
                return;
            }
            ESC if v.mine.is_some() => return v.turn_to(v.page),
            ESC => {
                v.query.clear();
                v.typing = false;
            }
            CTRL_F => v.typing = true,
            CTRL_Z => return self.undo(),
            _ => {
                let Some(c) = char::from_u32(c).filter(|c| !c.is_control()) else { return };
                // A space first is no search.
                if c == ' ' && v.query.is_empty() {
                    return;
                }
                if v.query.chars().count() < 60 {
                    v.query.push(c);
                }
                v.typing = true;
                v.mine = None;
            }
        }
        v.pick = 0;
        v.scroll = 0.0;
    }

    /// Whether the key did something.
    fn on_key(&mut self, key: u16) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_UP};
        let v = &mut self.view;
        let page = v.size.1 - v.top() - 60.0;
        match VIRTUAL_KEY(key) {
            k @ (VK_DOWN | VK_UP) if !v.query.is_empty() => {
                let n = v.results().len();
                v.pick = if k == VK_DOWN { (v.pick + 1).min(n.saturating_sub(1)) } else { v.pick.saturating_sub(1) };
                // It stays in sight.
                let y = v.pick as f32 * FOUND_H;
                let room = v.size.1 - v.top() - HEAD_H - FOUND_H;
                v.scroll = v.scroll.clamp((y - room).max(0.0), y.max(0.0));
            }
            VK_DOWN => v.scroll += WHEEL_STEP,
            VK_UP => v.scroll -= WHEEL_STEP,
            VK_NEXT => v.scroll += page,
            VK_PRIOR => v.scroll -= page,
            VK_HOME => v.scroll = 0.0,
            VK_END => v.scroll = f32::MAX,
            _ => return false,
        }
        true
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
            if std::mem::take(&mut self.view.typing) {
                self.redraw();
            }
            return;
        };
        match hit {
            Hit::Nav(i) => self.view.turn_to(i),
            Hit::Section(row) => {
                self.view.go_to(self.view.page, row);
                self.view.found = None;
            }
            Hit::Search => self.view.typing = true,
            Hit::ClearSearch => {
                self.view.query.clear();
                self.view.scroll = 0.0;
            }
            Hit::Go(page, row) => self.view.go_to(page, row),
            Hit::Usual(row) => {
                let r = &self.view.pages[self.view.page].rows[row];
                if let (Some((t, k)), Some(v)) = (r.control.key(), r.usual(&self.view.cfg, &self.view.usual)) {
                    if r.control.flips() {
                        self.start_slide(t, k, v == "true");
                    }
                    self.write(t, k, &v);
                }
            }
            Hit::Undo => self.undo(),
            Hit::Whole(i) => self.save(super::edit::save_all(&looks::ALL[i].changes())),
            Hit::Desk => {}
            Hit::Mine => {
                self.view.turn_to(self.view.page);
                self.view.mine = Some(mine::ideas(mine::look(), &self.view.cfg));
            }
            Hit::Tick(i) => {
                if let Some(idea) = self.view.mine.as_mut().and_then(|m| m.get_mut(i)) {
                    idea.ticked = !idea.ticked;
                }
            }
            Hit::UseMine => {
                let all: Vec<Change> = self.view.mine.iter().flatten().filter(|i| i.ticked).flat_map(|i| i.changes.clone()).collect();
                if !all.is_empty() {
                    self.save(super::edit::save_all(&all));
                    if self.view.unsaved.is_none() {
                        self.view.turn_to(0);
                    }
                }
            }
            Hit::LeaveMine => self.view.turn_to(self.view.page),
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
            Hit::PauseHabit(i, on) => {
                habits::pause(i, on);
                self.redraw();
            }
            Hit::RemoveHabit(i) => {
                habits::remove(i);
                self.redraw();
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
            Hit::Apps(PlayerHit::Follow(id)) => self.write("music", "player", &toml_string(&id)),
            Hit::Apps(PlayerHit::Show(id)) => {
                let left: Vec<String> = self.view.cfg.music.hidden.iter().filter(|h| **h != id).cloned().collect();
                self.write("music", "hidden", &toml_array(&left));
            }
        }
        self.animate();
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
        let all: Vec<Change> = keys.iter().map(|(k, v)| (table.to_string(), k.to_string(), v.to_string())).collect();
        self.save(super::edit::save_all(&all));
    }

    /// Takes back the last change.
    fn undo(&mut self) {
        if let Some(was) = self.view.undo.take() {
            self.save(super::edit::put_back(&was));
            // Back is where it was: nothing left to take back.
            self.view.undo = None;
        }
    }

    fn save(&mut self, saved: std::result::Result<(Config, Before), SaveError>) {
        match saved {
            Ok((c, before)) => {
                crate::taskbar::clock::set_hours(c.general.hours);
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.set_config(c);
                self.view.undo = Some(before);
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
    /// The whole window.
    fn draw(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = self.size;
        p.block(RectF { x: 0.0, y: 0.0, w, h }, ground());
        let turned = self.turned.map_or(1.0, |t| {
            let ms = t.elapsed().as_millis() as i64 - crate::ui::motion::CONTENT_WAIT_MS;
            crate::ui::motion::way(ms.max(0) as u64, crate::ui::motion::CONTENT_MS as u64)
        });
        let area = RectF { x: SIDE_W, y: 0.0, w: w - SIDE_W, h };
        if turned < 1.0 {
            p.moved(area, (0.0, crate::ui::motion::CONTENT_RISE * (1.0 - turned)), turned, |p| self.draw_content(p, hits));
        } else {
            self.draw_content(p, hits);
        }
        self.draw_side(p, hits);
    }

    fn draw_content(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        if let Some(ideas) = &self.mine {
            self.draw_mine(p, ideas, hits);
        } else if !self.query.is_empty() {
            self.draw_found(p, hits);
        } else {
            self.draw_page(p, hits);
        }
        if let Some(trouble) = &self.unsaved {
            let r = RectF { x: SIDE_W + SIDE_PAD, y: self.size.1 - 46.0, w: self.content_w(), h: 34.0 };
            p.round_rect(r, 10.0, ground());
            p.round_rect_stroke(r, 10.0, 1.0, TROUBLE);
            p.text(trouble, RectF { x: r.x + INSET, w: r.w - 2.0 * INSET, ..r }, &TextStyle { size: 13.0, color: TROUBLE, ..TextStyle::default() });
        }
    }

    /// The first rows of a group's sections.
    fn heads(page: &Page) -> impl Iterator<Item = (usize, &'static str)> + '_ {
        page.rows.iter().enumerate().filter_map(|(i, r)| r.head.map(|(name, _)| (i, name)))
    }

    /// The column with the current group unfolded this far (0 to 1).
    fn places(&self, unfold: f32) -> Places {
        let mut y = GROUPS_Y;
        let (x, w) = (SIDE_PAD, SIDE_W - 2.0 * SIDE_PAD);
        let mut out = Places { groups: Vec::new(), sections: Vec::new(), mine: RectF { x, y: self.size.1 - 52.0, w, h: GROUP_H }, undo: RectF { x, y: self.size.1 - 90.0, w, h: GROUP_H } };
        for (i, page) in self.pages.iter().enumerate() {
            out.groups.push(RectF { x, y, w, h: GROUP_H });
            y += GROUP_H + 2.0;
            let heads: Vec<usize> = Self::heads(page).map(|h| h.0).collect();
            // One section has the group's own name.
            if heads.len() < 2 {
                continue;
            }
            let whole = heads.len() as f32 * SECTION_H + SECTIONS_END;
            if i == self.page {
                out.sections = heads.iter().enumerate().map(|(n, row)| (RectF { x: x + 24.0, y: y + n as f32 * SECTION_H, w: w - 24.0, h: SECTION_H }, *row)).collect();
                y += whole * unfold;
            } else if i == self.was {
                y += whole * (1.0 - unfold);
            }
        }
        out
    }

    /// The section at the top of what is seen.
    fn section_now(&self) -> usize {
        let (ys, _) = self.stacked();
        let at = self.scroll + 0.35 * (self.size.1 - self.top());
        let last = self.scroll > 0.0 && self.scroll >= self.most_scroll() - 1.0;
        let heads = Self::heads(&self.pages[self.page]).map(|h| h.0);
        if last { heads.last() } else { heads.filter(|&i| ys[i] - HEAD_H <= at).last() }.unwrap_or(0)
    }

    fn draw_side(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = (SIDE_W, self.size.1);
        p.block(RectF { x: 0.0, y: 0.0, w, h }, ground());
        p.block(RectF { x: w - 1.0, y: 0.0, w: 1.0, h }, faint(0x14));
        draw_brand(p);
        self.draw_field(p, hits);
        let accent = p.theme.accent;
        let unfold = self.unfold.at / 100.0;
        let at = self.places(unfold);
        // While something is searched for, no group is the current one.
        let here = self.query.is_empty() && self.mine.is_none();
        for (i, (page, r)) in self.pages.iter().zip(&at.groups).enumerate() {
            let (look, on) = (self.ptr.look(*r), i == self.page && here);
            if look != Look::Idle {
                p.round_rect(*r, GROUP_H / 2.0, lit(0x00, look));
            }
            p.icon(page.glyph, RectF { x: r.x + 14.0, w: 18.0, ..*r }, 16.0, if on { accent } else { faint(0xB0) });
            let st = TextStyle { size: 15.0, weight: if on { 600 } else { 400 }, color: if on { white() } else { faint(0xD0) }, ..TextStyle::default() };
            p.text(tr(page.title), RectF { x: r.x + 44.0, w: r.w - 50.0, ..*r }, &st);
            hits.push((*r, Hit::Nav(i)));
        }
        if let (Some((first, _)), Some((last, _))) = (at.sections.first(), at.sections.last()) {
            let whole = last.y + last.h - first.y;
            let clip = RectF { h: (whole + SECTIONS_END) * unfold, ..*first };
            let now = self.section_now();
            p.moved(clip, (0.0, -8.0 * (1.0 - unfold)), unfold, |p| {
                for (r, row) in &at.sections {
                    let name = self.pages[self.page].rows[*row].head.map_or("", |h| h.0);
                    let look = self.ptr.look(*r);
                    let a = if *row == now && here { 0xFF } else if look != Look::Idle { 0xE0 } else { 0x98 };
                    p.text(tr(name), RectF { x: r.x + 20.0, w: r.w - 20.0, ..*r }, &TextStyle { size: 13.0, color: faint(a), ..TextStyle::default() });
                }
            });
            if unfold > 0.9 {
                hits.extend(at.sections.iter().map(|(r, row)| (*r, Hit::Section(*row))));
            }
        }
        if here {
            p.bar(RectF { x: 5.0, y: self.brow.at - BROW.1 / 2.0, w: BROW.0, h: BROW.1 }, accent);
        }

        let foot = |p: &mut Painter, r: RectF, words: &str, on: bool, look: Look| {
            if look != Look::Idle {
                p.round_rect(r, GROUP_H / 2.0, lit(0x00, look));
            }
            p.text(words, RectF { x: r.x + 44.0, w: r.w - 50.0, ..r }, &TextStyle { size: 13.0, weight: if on { 600 } else { 400 }, color: faint(if on { 0xFF } else { 0xC8 }), ..TextStyle::default() });
        };
        if self.undo.is_some() {
            let look = self.ptr.look(at.undo);
            foot(p, at.undo, tr("Undo last change"), false, look);
            p.icon('\u{E7A7}', RectF { x: at.undo.x + 14.0, w: 18.0, ..at.undo }, 14.0, faint(0xC8));
            hits.push((at.undo, Hit::Undo));
        }
        let look = self.ptr.look(at.mine);
        foot(p, at.mine, tr("Make it mine"), self.mine.is_some(), look);
        p.glasses(at.mine.x + 11.0, at.mine.y + GROUP_H / 2.0 - 5.0, 25.0, accent, faint(0xD0));
        hits.push((at.mine, Hit::Mine));
    }

    /// The search field on top of the column.
    fn draw_field(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        let r = RectF { x: SIDE_PAD, y: FIELD_Y, w: SIDE_W - 2.0 * SIDE_PAD, h: FIELD_H };
        p.field_line(r, self.typing);
        p.icon('\u{E721}', RectF { x: r.x + 12.0, w: 14.0, ..r }, 12.0, faint(0xA0));
        let st = TextStyle { size: 13.0, color: white(), ..TextStyle::default() };
        let text = RectF { x: r.x + 34.0, w: r.w - 34.0 - 30.0, ..r };
        hits.push((r, Hit::Search));
        if self.query.is_empty() {
            p.text(tr("Find a setting"), text, &TextStyle { color: faint(0x98), ..st });
        } else {
            // The end of a long search stays in sight.
            let mut from = 0;
            while let Some(next) = self.query[from..].chars().next().filter(|_| p.text_width(&self.query[from..], &st) > text.w - 4.0) {
                from += next.len_utf8();
            }
            p.text(&self.query[from..], RectF { w: text.w + 8.0, ..text }, &st);
            if self.typing {
                let x = text.x + p.text_width(&self.query[from..], &st) + 1.5;
                p.block(RectF { x, y: r.y + 9.0, w: 1.5, h: r.h - 18.0 }, p.theme.accent);
            }
            let x = RectF { x: r.x + r.w - 30.0, w: 26.0, ..r };
            widgets::cross(p, &self.ptr, x, 9.0);
            hits.push((x, Hit::ClearSearch));
        }
    }

    /// Where the page's rows start to show; they scroll under what is above.
    fn top(&self) -> f32 {
        if self.has_desk() { PREVIEW_Y + PREVIEW_H + 10.0 } else { 0.0 }
    }

    /// The small desktop stands over the page with the themes.
    fn has_desk(&self) -> bool {
        self.query.is_empty() && self.mine.is_none() && self.pages[self.page].rows.iter().any(|r| matches!(r.control, Control::Themes))
    }

    fn row_height(&self, r: &Row) -> f32 {
        row_height(r, self.content_w(), &self.cfg)
    }

    /// How wide the page's rows are.
    fn content_w(&self) -> f32 {
        (self.size.0 - SIDE_W - 2.0 * SIDE_PAD).min(CONTENT_MAX_W)
    }

    /// How tall each row of the page is.
    fn row_heights(&self) -> Vec<f32> {
        self.pages[self.page].rows.iter().map(|r| self.row_height(r)).collect()
    }

    /// Where the page's rows are from its top, and how tall it is.
    fn stacked(&self) -> (Vec<f32>, f32) {
        let rows = &self.pages[self.page].rows;
        let heads: Vec<bool> = rows.iter().map(|r| r.head.is_some()).collect();
        stack(&self.row_heights(), &cards(rows), &heads)
    }

    fn most_scroll(&self) -> f32 {
        let total = if let Some(ideas) = &self.mine {
            HEAD_H + ideas.len() as f32 * IDEA_H + 60.0
        } else if self.query.is_empty() {
            self.stacked().1
        } else {
            HEAD_H + self.results().len() as f32 * FOUND_H
        };
        (total - (self.size.1 - self.top()) + BOTTOM_ROOM).max(0.0)
    }

    /// Keeps the page's scroll within its content.
    fn clamp_scroll(&mut self) {
        self.scroll = self.scroll.clamp(0.0, self.most_scroll());
    }

    fn draw_page(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        let page = &self.pages[self.page];
        let (x, w) = (SIDE_W + SIDE_PAD, self.content_w());
        let top = self.top();
        if self.has_desk() {
            let r = RectF { x: x + INSET, y: PREVIEW_Y, w: w - 2.0 * INSET, h: PREVIEW_H };
            super::desk::draw(p, r, &self.shown(), (r.w / 720.0).clamp(0.7, 1.0), self.open_desk());
            hits.push((r, Hit::Desk));
        }
        let view = RectF { x: SIDE_W, y: top, w: self.size.0 - SIDE_W, h: self.size.1 - top };
        if self.scroll > 0.0 && top > 0.0 {
            // A fine line where the rows slide under the picture.
            widgets::hairline(p, x + INSET, top - 1.0, w - 2.0 * INSET);
        }
        p.push_clip(view);
        let first = hits.len();
        let y = top - self.scroll;
        let heights = self.row_heights();
        let (ys, _) = self.stacked();
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        for (i, row) in page.rows.iter().enumerate() {
            let r = RectF { x, y: y + ys[i], w, h: heights[i] };
            if let Some((name, about)) = row.head {
                let head = RectF { y: r.y - HEAD_H, h: HEAD_H, ..r };
                if shows(head) {
                    draw_head(p, tr(name), tr(about), head);
                }
            }
            if !shows(r) {
                continue;
            }
            if row.control.flips() && !row.locked(&self.cfg) {
                widgets::card_lit(p, r, self.ptr.look(r));
            }
            if let Some((_, at)) = self.found.filter(|(f, _)| *f == i) {
                let left = 1.0 - at.elapsed().as_millis() as f32 / FOUND_MS as f32;
                let a = (left * 4.0).clamp(0.0, 1.0);
                p.round_rect(r, widgets::R_CARD, faint((a * 20.0) as u8));
                let c = p.theme.accent;
                p.bar(RectF { x: r.x + 5.0, y: r.y + 12.0, w: BROW.0, h: r.h.min(ROW_DESC_H) - 24.0 }, Rgba(c.0, c.1, c.2, (a * 255.0) as u8));
            }
            self.draw_row(p, r, i, row, hits);
        }
        p.pop_clip();
        // Only what is seen can be pressed.
        let rows = hits.split_off(first);
        hits.extend(rows.into_iter().filter_map(|(r, h)| {
            let (y0, y1) = (r.y.max(view.y), (r.y + r.h).min(view.y + view.h));
            let whole = matches!(h, Hit::Slider(..));
            (y1 > y0).then_some((if whole { r } else { RectF { y: y0, h: y1 - y0, ..r } }, h))
        }));
    }

    /// The settings as the small desktop shows them: a slider that is being
    /// moved counts already.
    fn shown(&self) -> Config {
        let mut c = self.cfg.clone();
        if let Some((i, _, v)) = self.drag {
            if let Some(("island", key, ..)) = self.slider_of(i) {
                let isl = &mut c.island;
                match key {
                    "collapsed_w" => isl.collapsed_w = v,
                    "collapsed_h" => isl.collapsed_h = v,
                    "clock_size" => isl.clock_size = v,
                    "expanded_w" => isl.expanded_w = v,
                    "expanded_h" => isl.expanded_h = v,
                    "radius_collapsed" => isl.radius_collapsed = v,
                    "radius_expanded" => isl.radius_expanded = v,
                    "top_offset" => isl.top_offset = v,
                    _ => {}
                }
            }
        }
        c
    }

    /// The small notch opens under the pointer, and while its open size is
    /// being changed.
    fn open_desk(&self) -> f32 {
        let sized = self.drag.and_then(|(i, ..)| self.slider_of(i)).is_some_and(|(_, k, ..)| k.starts_with("expanded") || k == "radius_expanded");
        if sized { 1.0 } else { self.desk.at / 100.0 }
    }

    /// What the search found, best first; a click goes there.
    fn draw_found(&self, p: &mut Painter, hits: &mut Vec<(RectF, Hit)>) {
        let (x, w) = (SIDE_W + SIDE_PAD, self.content_w());
        let found = self.results();
        if found.is_empty() {
            p.empty(RectF { x, y: 0.0, w, h: self.size.1 * 0.7 }, tr("No setting like that"), tr("Try another word for it"));
            return;
        }
        p.push_clip(RectF { x: SIDE_W, y: 0.0, w: self.size.0 - SIDE_W, h: self.size.1 });
        let top = -self.scroll;
        draw_head(p, tr("Found"), tr("Enter goes to the first, the arrow keys choose"), RectF { x, y: top, w, h: HEAD_H });
        for (n, &(g, i)) in found.iter().enumerate() {
            let r = RectF { x, y: top + HEAD_H + n as f32 * FOUND_H, w, h: FOUND_H - 2.0 };
            if r.y > self.size.1 || r.y + r.h < 0.0 {
                continue;
            }
            let look = self.ptr.look(r);
            if n == self.pick || look != Look::Idle {
                p.round_rect(r, widgets::R_CARD, faint(if n == self.pick { 0x12 } else { 0x08 }));
            }
            if n == self.pick {
                p.bar(RectF { x: r.x + 5.0, y: r.y + 15.0, w: BROW.0, h: r.h - 30.0 }, p.theme.accent);
            }
            let (page, row) = (&self.pages[g], &self.pages[g].rows[i]);
            let section = page.rows[..=i].iter().rev().find_map(|r| r.head).map_or("", |h| h.0);
            let place = if tr(section) == tr(page.title) { tr(page.title).to_string() } else { format!("{} \u{203A} {}", tr(page.title), tr(section)) };
            let small = TextStyle { size: 13.0, color: faint(0xA0), align: Align::Right, ..TextStyle::default() };
            let side = p.text_width(&place, &small).ceil() + 2.0;
            p.text(&place, RectF { x: r.x + r.w - INSET - side, w: side, ..r }, &small);
            let words = r.w - 2.0 * INSET - side - 16.0;
            let name = if row.label.is_empty() { section } else { row.label };
            let about = if row.desc.is_empty() { row.head.map_or("", |h| h.1) } else { row.desc };
            let label = TextStyle { size: 15.0, color: white(), ..TextStyle::default() };
            let y = if about.is_empty() { r.y + 16.0 } else { r.y + 6.0 };
            p.text(tr(name), RectF { x: r.x + INSET, y, w: words, h: 20.0 }, &label);
            if !about.is_empty() {
                p.text(tr(about), RectF { x: r.x + INSET, y: r.y + 27.0, w: words, h: 18.0 }, &TextStyle { align: Align::Left, ..small });
            }
            hits.push((r, Hit::Go(g, i)));
        }
        p.pop_clip();
    }

    /// The page of "Make it mine": what would suit this PC, each with why.
    fn draw_mine(&self, p: &mut Painter, ideas: &[Idea], hits: &mut Vec<(RectF, Hit)>) {
        let (x, w) = (SIDE_W + SIDE_PAD, self.content_w());
        if ideas.is_empty() {
            let area = RectF { x, y: 0.0, w, h: self.size.1 * 0.7 };
            let (bx, by) = p.empty(area, tr("Nothing to suggest"), tr("Browline suits this PC already"));
            let b = widgets::button(p, &self.ptr, bx, by + 6.0, tr("Back"));
            hits.push((b, Hit::LeaveMine));
            return;
        }
        p.push_clip(RectF { x: SIDE_W, y: 0.0, w: self.size.0 - SIDE_W, h: self.size.1 });
        let top = -self.scroll;
        draw_head(p, tr("Make it mine"), tr("What suits this PC, from what is on it now. Nothing leaves it, and only what you tick changes."), RectF { x, y: top, w, h: HEAD_H });
        for (i, idea) in ideas.iter().enumerate() {
            let r = RectF { x, y: top + HEAD_H + i as f32 * IDEA_H, w, h: IDEA_H - 2.0 };
            widgets::card_lit(p, r, self.ptr.look(r));
            let tick = RectF { x: r.x + INSET, y: r.y + (r.h - 22.0) / 2.0, w: 22.0, h: 22.0 };
            if idea.ticked {
                let accent = p.theme.accent;
                p.round_rect(tick, 11.0, accent);
                p.icon('\u{E73E}', tick, 12.0, p.ink_on(accent));
            } else {
                p.round_rect_stroke(tick, 11.0, 1.5, faint(0x70));
            }
            let words = RectF { x: tick.x + 38.0, w: r.x + r.w - tick.x - 38.0 - INSET, ..r };
            p.text(&idea.name, RectF { y: r.y + 9.0, h: 20.0, ..words }, &TextStyle { size: 15.0, color: white(), ..TextStyle::default() });
            p.text(&idea.why, RectF { y: r.y + 31.0, h: 18.0, ..words }, &TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() });
            hits.push((r, Hit::Tick(i)));
        }
        let y = top + HEAD_H + ideas.len() as f32 * IDEA_H + 16.0;
        let n = ideas.iter().filter(|i| i.ticked).count();
        let label = trf("Use these {}", &[&n]);
        let mut at = x + INSET;
        if n > 0 {
            let b = widgets::main_button(p, &self.ptr, at, y, &label);
            hits.push((b, Hit::UseMine));
            at += b.w + 10.0;
        }
        draw_buttons(p, &self.ptr, at, y, [(tr("Not now"), Hit::LeaveMine)], hits);
        p.pop_clip();
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row, w: f32) -> f32 {
        match &row.control {
            _ if goes_under(row, w) => 0.0,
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
        self.draw_label(p, r, i, row, hits);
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
                let under = goes_under(row, r.w);
                let x = if under { r.x + INSET } else { right - widgets::segments_width(p, &names) };
                let cy = if under { r.y + r.h - 25.0 } else { cy };
                let segs = widgets::segments(p, ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v))));
            }
            Control::Slider { .. } => self.draw_slider(p, ptr, right, cy, i, row, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Looks => self.draw_looks(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::Habits => draw_habits(p, ptr, r, &habits::all(), hits),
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
            Control::Player => {
                let mut got = Vec::new();
                apps::draw_player(p, ptr, r, &self.cfg, &mut got);
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
            Control::HiddenPlayers => {
                let mut got = Vec::new();
                apps::draw_hidden(p, ptr, r, &self.cfg, &mut got);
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
    fn draw_label(&self, p: &mut Painter, r: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        if row.label.is_empty() {
            return;
        }
        let room = self.control_w(p, row, r.w);
        let w = r.w - 2.0 * INSET - if room > 0.0 { room + 16.0 } else { 0.0 };
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc || goes_under(row, r.w) { r.y + 10.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 15.0, color: white(), ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let d = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
            p.text(tr(row.desc), RectF { x: r.x + INSET, y: top + 21.0, w, h: 18.0 }, &d);
        }
        if row.usual(&self.cfg, &self.usual).is_some() {
            // Beside its name, or only the arrow where words have no room.
            let name = p.text_width(tr(row.label), &label).ceil();
            let st = TextStyle { size: 13.0, ..TextStyle::default() };
            let words = tr("Back to usual");
            let long = p.text_width(words, &st).ceil() + 2.0;
            let left = w - name - 14.0;
            if left < 20.0 {
                return;
            }
            let full = left >= long + 24.0;
            let b = RectF { x: r.x + INSET + name + 10.0, y: top - 1.0, w: if full { long + 26.0 } else { 24.0 }, h: 23.0 };
            let look = self.ptr.look(b);
            if look != Look::Idle {
                p.round_rect(b, b.h / 2.0, lit(0x04, look));
            }
            let ink = faint(if look == Look::Idle { 0x90 } else { 0xF0 });
            p.icon('\u{E7A7}', RectF { x: b.x + 6.0, w: 12.0, ..b }, 10.0, ink);
            if full {
                p.text(words, RectF { x: b.x + 21.0, w: long, ..b }, &TextStyle { color: ink, ..st });
            }
            hits.push((b, Hit::Usual(i)));
        }
    }

    /// The complete looks, each a small desktop with its name.
    fn draw_looks(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = look_size(r.w);
        for (i, (whole, cfg)) in looks::ALL.iter().zip(&self.looks).enumerate() {
            let card = RectF { x: r.x + INSET + (i % LOOKS_ACROSS) as f32 * (w + LOOK_GAP), y: r.y + 4.0 + (i / LOOKS_ACROSS) as f32 * (h + LOOK_NAME), w, h };
            let on = whole.is(&self.cfg);
            let hit = RectF { h: h + LOOK_NAME - 8.0, ..card };
            let look = self.ptr.look(hit);
            super::desk::draw(p, card, cfg, w / 460.0, 0.0);
            if on {
                p.round_rect_stroke(card.inset(-3.5), 15.0, 2.0, p.theme.accent);
            } else if look != Look::Idle {
                p.round_rect_stroke(card.inset(-3.5), 15.0, 1.5, lit(0x40, look));
            }
            let st = TextStyle { size: 13.0, weight: if on { 600 } else { 400 }, color: faint(if on || look != Look::Idle { 0xFF } else { 0xC8 }), ..TextStyle::default() };
            p.text(tr(whole.name), RectF { x: card.x + 2.0, y: card.y + h + 8.0, w: w - 4.0, h: 18.0 }, &st);
            hits.push((hit, Hit::Whole(i)));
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
        let st = TextStyle { size: 13.0, color: faint(0xC8), align: Align::Right, mono: true, ..TextStyle::default() };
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
            let st = TextStyle { size: 13.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 13.0, color: white(), ..TextStyle::default() };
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

/// The complete looks: three beside each other, and what is between them.
const LOOKS_ACROSS: usize = 3;
const LOOK_GAP: f32 = 16.0;
/// A look's name under its picture, and the space to the next line.
const LOOK_NAME: f32 = 42.0;

/// One look's picture in a row this wide.
fn look_size(w: f32) -> (f32, f32) {
    let one = (w - 2.0 * INSET - (LOOKS_ACROSS - 1) as f32 * LOOK_GAP) / LOOKS_ACROSS as f32;
    (one, (one * 0.5).round())
}

/// One suggestion of "Make it mine".
const IDEA_H: f32 = 60.0;

/// A choice with so many words that it stands under its name, not beside it.
fn goes_under(row: &Row, w: f32) -> bool {
    /// What the name and its description keep beside a control.
    const WORDS: f32 = 230.0;
    match &row.control {
        Control::Choice { options, .. } => widgets::segments_guess(&labels(options)) > w - 2.0 * INSET - WORDS,
        _ => false,
    }
}

/// The app's glasses and its name.
fn draw_brand(p: &mut Painter) {
    p.glasses(SIDE_PAD + 8.0, 23.0, 36.0, p.theme.accent, faint(0xD0));
    let title = TextStyle { size: 20.0, weight: 600, color: white(), ..TextStyle::default() };
    p.text("Browline", RectF { x: SIDE_PAD + 54.0, y: 14.0, w: SIDE_W - SIDE_PAD - 60.0, h: 32.0 }, &title);
}

/// What the window says when a change couldn't be saved.
fn why_unsaved(e: &SaveError) -> String {
    match e {
        SaveError::Disk(_) => trf("Not saved. Browline can't write to its folder: {}", &[&config::data_dir().display()]),
        SaveError::Refused(_) => tr("Not saved. There is a mistake in config.toml.").into(),
    }
}

/// A section's name and what it is about, at the bottom of `r`.
fn draw_head(p: &mut Painter, name: &str, about: &str, r: RectF) {
    let (x, w) = (r.x + INSET, r.w - 2.0 * INSET);
    p.text(name, RectF { x, y: r.y + r.h - 54.0, w, h: 26.0 }, &TextStyle { size: 20.0, weight: 600, color: white(), ..TextStyle::default() });
    p.text(about, RectF { x, y: r.y + r.h - 27.0, w, h: 18.0 }, &TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() });
}

/// A row: without a description, and with one.
const ROW_H: f32 = 44.0;
const ROW_DESC_H: f32 = 60.0;
/// More for a choice that stands under its name.
const UNDER_H: f32 = 40.0;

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
        Control::Player => apps::player_height(cfg, w),
        Control::HiddenPlayers => apps::hidden_height(cfg, w),
        Control::Muted | Control::Skipped => 100.0,
        Control::Habits => habits_height(habits::all().len()),
        Control::DataFolder => 150.0,
        // As high with one line as with three: nothing jumps when they come.
        Control::ClaudeUsage => if cfg.island.claude_usage { 152.0 } else { ROW_H },
        Control::Backup => if backup_words(&backup::state()).is_some() { 134.0 } else { 108.0 },
        Control::Updates => {
            let rows = button_rows(&update_buttons(&crate::update::status()).map(|(label, _)| label), w - 2.0 * INSET).last().map_or(0, |last| *last);
            112.0 + rows as f32 * BUTTON_ROW + MAKER_H
        }
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::Language => language_height(w),
        Control::Looks => {
            let (_, h) = look_size(w);
            looks::ALL.len().div_ceil(LOOKS_ACROSS) as f32 * (h + LOOK_NAME)
        }
        _ => (if r.desc.is_empty() { ROW_H } else { ROW_DESC_H }) + if goes_under(r, w) { UNDER_H } else { 0.0 },
    }
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

/// Sentences to start from; Find reads English only, so they stay English.
const HABIT_IDEAS: [&str; 4] = [
    "at 10 pm turn on night light",
    "when headphones connect, open spotify",
    "when battery is below 20, brightness 30",
    "every weekday at 9 open brave",
];
const HABIT_H: f32 = 56.0;

fn habits_height(n: usize) -> f32 {
    62.0 + n as f32 * HABIT_H + if n == 0 { 0.0 } else { 16.0 } + 24.0 + HABIT_IDEAS.len() as f32 * 24.0
}

fn draw_habits(p: &mut Painter, ptr: &Pointer, r: RectF, list: &[habits::Habit], hits: &mut Vec<(RectF, Hit)>) {
    let mut y = r.y + 58.0;
    for (i, h) in list.iter().enumerate() {
        let line = RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: HABIT_H };
        let (strong, soft) = if h.paused { (faint(0x80), faint(0x60)) } else { (white(), faint(0xA8)) };
        p.icon(h.when.glyph(), RectF { w: 24.0, ..line }, 16.0, strong);
        let words = RectF { x: line.x + 36.0, w: line.w - 36.0 - 92.0, ..line };
        p.text(&h.when.say(), RectF { y: y + 8.0, h: 20.0, ..words }, &TextStyle { size: 15.0, color: strong, ..TextStyle::default() });
        p.text(&crate::jobs::say(&h.jobs), RectF { y: y + 29.0, h: 18.0, ..words }, &TextStyle { size: 13.0, color: soft, ..TextStyle::default() });
        let off = RectF { x: line.x + line.w - 28.0, w: 28.0, y: y + 14.0, h: 28.0 };
        let right = off.x - 12.0;
        let turn = RectF { x: right - widgets::SWITCH_W - 8.0, w: widgets::SWITCH_W + 16.0, ..line };
        widgets::switch_as(p, right, y + HABIT_H / 2.0, !h.paused, ptr.look(turn));
        hits.push((turn, Hit::PauseHabit(i, !h.paused)));
        widgets::cross(p, ptr, off, 10.0);
        hits.push((off, Hit::RemoveHabit(i)));
        y += HABIT_H;
    }
    if !list.is_empty() {
        y += 16.0;
    }
    let st = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Some to try"), RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
    for (i, idea) in HABIT_IDEAS.iter().enumerate() {
        let at = RectF { x: r.x + INSET, y: y + 24.0 + i as f32 * 24.0, w: r.w - 2.0 * INSET, h: 20.0 };
        p.text(idea, at, &TextStyle { size: 13.0, color: white(), ..TextStyle::default() });
    }
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 13.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() { tr("Notifications: set up") } else { tr("Notifications: not set up yet: see Catch up") };
    let st = TextStyle { size: 11.0, color: faint(0x88), ..TextStyle::default() };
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
        let st = TextStyle { size: 13.0, color: faint(0xD8), ..TextStyle::default() };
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
    let st = TextStyle { size: 13.0, color: faint(0xD8), ..TextStyle::default() };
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
    draw_maker(p, RectF { y: r.y + r.h - MAKER_H, h: MAKER_H - 12.0, ..r });
}

/// Room for who made it, under the buttons.
const MAKER_H: f32 = 36.0;

/// "by Sharvan", small and in the middle; the name goes from cyan over
/// violet to pink, as in the maker's other apps.
fn draw_maker(p: &mut Painter, r: RectF) {
    const NAME: &str = "Sharvan";
    const TURNS: [(f32, f32, f32); 3] = [(92.0, 225.0, 255.0), (156.0, 124.0, 255.0), (255.0, 122.0, 217.0)];
    let by = TextStyle { size: 12.5, color: faint(0x80), ..TextStyle::default() };
    let name = TextStyle { weight: 600, ..by };
    let gap = p.text_width("by", &by) + 4.0;
    let mut x = r.x + (r.w - gap - p.text_width(NAME, &name)) / 2.0;
    p.text("by", RectF { x, w: gap + 4.0, ..r }, &by);
    x += gap;
    for (i, c) in NAME.char_indices() {
        let t = i as f32 / (NAME.len() - 1) as f32 * 2.0;
        let (a, b, f) = (TURNS[t as usize], TURNS[(t as usize + 1).min(2)], t.fract());
        let mix = |a: f32, b: f32| (a + (b - a) * f) as u8;
        let color = Rgba(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2), 0xFF);
        let at = x + p.text_width(&NAME[..i], &name);
        p.text(c.encode_utf8(&mut [0; 4]), RectF { x: at, w: 20.0, ..r }, &TextStyle { color, ..name });
    }
}

/// The limits line by line, and what can be done about them.
fn draw_claude(p: &mut Painter, ptr: &Pointer, r: RectF, lines: &[String], signed_out: bool, hits: &mut Vec<(RectF, Hit)>) {
    for (i, line) in lines.iter().enumerate() {
        let last = i + 1 == lines.len();
        let st = TextStyle { size: 13.0, color: faint(if last { 0x98 } else { 0xD8 }), ellipsis: true, ..TextStyle::default() };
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
pub(super) fn draw_mini(p: &mut Painter, r: RectF, radius: f32, name: Option<&str>, hangs: bool) {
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
            let st = TextStyle { size: 13.0, weight: 600, color: t.text, ..TextStyle::default() };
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
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart. A
/// row that begins a section has `HEAD_H` over it for its name.
fn stack(heights: &[f32], cards: &[Range<usize>], heads: &[bool]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        if heads.get(card.start) == Some(&true) {
            y += HEAD_H + if k > 0 { SECTION_GAP } else { 0.0 };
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

    /// The window with this section (or group) on top.
    fn view(title: &str, ptr: Pointer) -> View {
        let mut v = View::new(crate::ui::painter::shot::config());
        (v.ptr, v.size) = (ptr, (W, H));
        let at = v.pages.iter().enumerate().find_map(|(g, p)| {
            let row = p.rows.iter().position(|r| r.head.is_some_and(|h| h.0 == title));
            row.or((p.title == title).then_some(0)).map(|row| (g, row))
        });
        let (group, row) = at.expect("a section of this name");
        v.go_to(group, row);
        settle(&mut v);
        v
    }

    fn settle(v: &mut View) {
        for s in [&mut v.unfold, &mut v.brow, &mut v.desk] {
            s.jump(s.goal());
        }
        (v.found, v.turned, v.flip) = (None, None, None);
    }

    /// What can be pressed beside the column.
    fn beside(hits: &[(RectF, Hit)]) -> Vec<&Hit> {
        hits.iter().filter(|(r, _)| r.x >= SIDE_W).map(|(_, h)| h).collect()
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| p.in_theme(&widgets::wear(v.cfg.active_theme()), |p| v.draw(p, &mut hits)));
        hits
    }

    #[test]
    fn the_column_has_room_for_every_group_at_the_least_height() {
        for title in ["Look", "Notch", "Taskbar", "Recent apps", "More"] {
            let mut v = view(title, Pointer::default());
            v.size = (MIN_W, MIN_H - 32.0);
            for unfold in [0.0, 0.5, 1.0] {
                let at = v.places(unfold);
                assert!(at.groups.windows(2).all(|p| p[1].y >= p[0].y + p[0].h), "{title}");
                let end = at.groups.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
                assert!(end <= at.undo.y, "{title}: {end} runs into {}", at.undo.y);
            }
            let at = v.places(1.0);
            assert!(at.sections.iter().all(|(s, _)| !at.groups.iter().any(|g| s.y < g.y + g.h && g.y < s.y + s.h)), "{title}");
        }
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for g in groups() {
            for (_, title) in View::heads(&g) {
                let hits = drawn("settings-any", &view(title, Pointer::default()));
                assert!(!beside(&hits).is_empty() || title == "Habits", "{title}");
                for (r, h) in &hits {
                    assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{title}: {h:?} at {r:?}");
                }
            }
        }
    }

    #[test]
    fn the_search_goes_to_the_setting_and_marks_it() {
        let mut v = view("Look", Pointer::default());
        v.query = "wheel".into();
        let hits = drawn("settings-found", &v);
        let Some(Hit::Go(g, i)) = beside(&hits).first().copied().cloned() else { panic!("nothing found") };
        assert_eq!(v.pages[g].rows[i].label, "Volume with the wheel");
        v.go_to(g, i);
        assert!(v.query.is_empty() && v.found.is_some_and(|f| f.0 == i));
        let y = v.stacked().0[i] - v.scroll;
        assert!(y > 0.0 && y < H - ROW_DESC_H, "in sight at {y}");
    }

    #[test]
    fn a_changed_setting_offers_its_usual_value_and_no_other_does() {
        let mut v = view("Popups", Pointer::default());
        let backs = |v: &View| drawn("settings-usual", v).into_iter().filter(|(_, h)| matches!(h, Hit::Usual(_))).count();
        assert_eq!(backs(&v), 0);
        v.set_config(config::parse("[popups]\nmic = false\n").unwrap());
        assert_eq!(backs(&v), 1);
    }

    #[test]
    fn a_group_unfolds_and_the_brow_goes_there() {
        let mut v = view("Look", Pointer::default());
        let from = v.brow.at;
        v.turn_to(3);
        assert!(v.moving() && v.brow.goal() > from);
        for _ in 0..200 {
            for s in [&mut v.unfold, &mut v.brow] {
                s.step(1.0 / 60.0, 1.0);
            }
        }
        let at = v.places(v.unfold.at / 100.0).groups[3];
        assert_eq!((v.unfold.at, v.brow.at), (100.0, at.y + at.h / 2.0));
    }

    /// "Make it mine", the search, a changed setting and a look: to look at.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_new() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        let mut v = view("Look", Pointer::default());
        v.cfg.taskbar.enabled = true;
        (v.cfg.taskbar.shape, v.cfg.taskbar.battery) = (config::BarShape::Frame, config::BatteryOpens::Panel);
        v.cfg.island.idle = config::Idle::Both;
        drawn("settings-a-look", &v);
        v.desk.jump(100.0);
        v.scroll = 330.0;
        drawn("settings-b-look-open", &v);
        for (i, whole) in looks::ALL.iter().enumerate() {
            let mut l = view("Look", Pointer::default());
            l.set_config(whole.config());
            drawn(&format!("settings-look-{i}"), &l);
        }
        let mut v = view("Look", at(500.0, 180.0));
        (v.query, v.typing) = ("clock".into(), true);
        drawn("settings-c-found", &v);
        v.query = "qqqq".into();
        drawn("settings-d-none", &v);
        let mut v = view("Opening", Pointer::default());
        v.set_config(config::parse("[island]\nhover_delay_ms = 300\nopen_on = \"click\"\n[popups]\nmic = false\n").unwrap());
        v.undo = Some(Vec::new());
        v.found = Some((v.pages[1].rows.iter().position(|r| r.label == "Popup time").unwrap(), Instant::now()));
        drawn("settings-e-usual", &v);
        let mut v = view("Look", at(500.0, 180.0));
        v.mine = Some(mine::ideas(mine::Facts { battery: true, screens: 2, height: 864.0, music: true, pins: 9, hides: true, light: true }, &v.cfg));
        drawn("settings-f-mine", &v);
        v.mine = Some(Vec::new());
        drawn("settings-g-mine-none", &v);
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
        let on_page = |h: &Vec<(RectF, Hit)>| beside(h).len();
        let off = drawn("settings-taskbar-off", &v);
        assert!(on_page(&off) == 1 && off.iter().any(|(_, h)| matches!(h, Hit::Toggle("taskbar", "enabled", true))), "only its own switch");
        v.cfg.taskbar.enabled = true;
        assert!(on_page(&drawn("settings-taskbar-on", &v)) > 8);
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - SIDE_W - 2.0 * SIDE_PAD - 1.0 && r.h >= ROW_H, "{r:?}");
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
    fn picture_settings_music() {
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
        drawn("settings-appearance", &view("Details", at(120.0, 98.0)));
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
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4], &[]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[], &[]), (vec![], 0.0));
        let (ys, total) = stack(&[50.0, 50.0], &[0..1, 1..2], &[true, true]);
        assert_eq!((ys, total), (vec![HEAD_H, 2.0 * HEAD_H + 50.0 + CARD_GAP + SECTION_GAP], 2.0 * HEAD_H + 100.0 + CARD_GAP + SECTION_GAP));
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

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_habits() {
        use crate::jobs::Job;
        use habits::{Days, Habit, When};
        let list = [
            Habit { when: When::At { minute: 1320, days: Days::Every }, jobs: vec![Job::NightLight(true)], paused: false },
            Habit { when: When::Headphones, jobs: vec![Job::Open { id: String::new(), name: "YouTube Music".into() }, Job::Volume(30)], paused: false },
            Habit { when: When::BatteryBelow(20), jobs: vec![Job::Brightness(30)], paused: true },
        ];
        for (name, list) in [("habits-a", &list[..]), ("habits-b", &[])] {
            let h = habits_height(list.len());
            crate::ui::painter::shot::clear(name, 760, h as u32, |p| {
                p.block(RectF { x: 0.0, y: 0.0, w: 760.0, h }, widgets::ground());
                let ptr = Pointer::default();
                draw_habits(p, &ptr, RectF { x: 0.0, y: 0.0, w: 760.0, h }, list, &mut Vec::new());
            });
        }
    }
}
