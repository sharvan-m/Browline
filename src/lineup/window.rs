//! The switcher's window: glass in the middle of the screen, never taking
//! the keyboard. Windows itself draws the live pictures on it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Once;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT, WM_ENDSESSION, 
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WM_APP, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, Result, w};

use super::finder::{Ask, Finder};
use super::layout::{self, Stand};
use super::worker::{self, Worker};
use super::{Item, PLACES, ROWS, SHOWN, VIEW, View, WINDOW, keys};
use crate::config::{Config, Rgba, Theme};
use crate::events::WM_APP_FRAME;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::monitors;
use crate::render::device::RenderDevice;
use crate::render::image::upload_pbgra;
use crate::render::island::IslandVisual;
use crate::taskbar::buttons;
use crate::taskbar::tasks::TaskWindow;
use crate::taskbar::watchdog::{self, Watchdog};
use crate::taskbar::peek::{Thumb, fitted};
use crate::ui::glide::Frames;
use crate::ui::hover::animations_on;
use crate::ui::motion::Spring;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::window::keyhook::KeyHook;

pub(super) const CLASS: PCWSTR = w!("BrowlineLineUp");
/// The worker has something new (see `VIEW`).
pub const NEWS: u32 = WM_APP + 1;
/// An icon was found.
const ICONS: u32 = WM_APP + 3;
/// So long an icon is taken for the right one.
const ICON_AGE: Duration = Duration::from_secs(120);

const RADIUS: f32 = 20.0;
const TILE_RADIUS: f32 = 8.0;
/// How high it is with no window to show.
const LOW: f32 = 88.0;
/// The brow over the chosen one: a share of its width, and its thickness.
const BROW: (f32, f32) = (0.34, 4.0);
const BROW_GAP: f32 = 7.0;
/// It gets there ahead of the pictures, in this much of their time.
const BROW_PACE: f32 = 0.55;
/// The others step back a little.
const OTHERS: f32 = 0.82;
const APP_GLYPH: char = '\u{ECAA}';
const FIND_GLYPH: char = '\u{E721}';

/// Everything of it on the main thread.
struct LineUp {
    hwnd: HWND,
    dev: RenderDevice,
    text: TextCache,
    theme: Theme,
    pace: f32,
    icons: Finder,
    /// Questions asked so far.
    asked: u32,
    /// What was found out about the open windows' icons: that takes a while
    /// for each, so it is kept from one time to the next.
    known: HashMap<isize, Known>,
    shown: Option<Shown>,
    // The hook first, then the thread it talks to.
    _hook: KeyHook,
    _touch: Option<super::touch::Touch>,
    /// Gives Windows' swipes back after a crash, where the taskbar has none.
    _watchdog: Option<Watchdog>,
    _worker: Worker,
}

thread_local! {
    static LINE_UP: RefCell<Option<LineUp>> = const { RefCell::new(None) };
}

/// Switches it on or off as the settings say, and takes a new theme.
pub fn sync(cfg: &Config, dev: &RenderDevice) {
    keys::SAME_APP.store(cfg.recent.same_app, Ordering::Relaxed);
    let old = LINE_UP.with(|l| {
        let Ok(mut l) = l.try_borrow_mut() else { return None };
        if !cfg.recent.enabled {
            return l.take();
        }
        if let Some(l) = l.as_mut() {
            l.theme = cfg.active_theme().clone();
            l.pace = cfg.taskbar.speed.pace();
            l._watchdog = watchdog_for(cfg, l._watchdog.take());
            if cfg.recent.swipe != l._touch.is_some() && !cfg!(test) {
                l._touch = if cfg.recent.swipe && !cfg!(test) { super::touch::Touch::start() } else { None };
            }
            return None;
        }
        match LineUp::start(cfg, dev) {
            Ok(new) => *l = Some(new),
            Err(e) => log::debug(&format!("line-up: {e}")),
        }
        None
    });
    // Its window goes once nothing is borrowed.
    drop(old);
    if !(cfg.recent.enabled && cfg.recent.swipe) && !cfg!(test) && super::swipes::noted() {
        std::thread::spawn(super::swipes::forget);
    }
}

fn watchdog_for(cfg: &Config, have: Option<Watchdog>) -> Option<Watchdog> {
    if !cfg.recent.swipe || cfg.taskbar.enabled || cfg!(test) {
        return None;
    }
    have.or_else(|| watchdog::spawn().map_err(|e| log::debug(&format!("line-up: {e}"))).ok())
}

/// Takes it down: Windows' own switcher answers again.
pub fn shutdown() {
    drop(LINE_UP.with(|l| l.try_borrow_mut().ok().and_then(|mut l| l.take())));
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let Ok(instance) = GetModuleHandleW(None) else { return };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ENDSESSION && wp.0 != 0 {
        super::swipes::give_back_quietly();
    }
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }
    let ours = matches!(msg, NEWS | ICONS | WM_APP_FRAME | WM_LBUTTONUP | WM_MBUTTONUP | WM_MOUSEWHEEL | WM_MOUSEMOVE);
    if ours {
        LINE_UP.with(|l| {
            if let Ok(mut l) = l.try_borrow_mut()
                && let Some(l) = l.as_mut().filter(|l| l.hwnd == hwnd)
            {
                l.on_message(msg, wp, lp);
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl LineUp {
    fn start(cfg: &Config, dev: &RenderDevice) -> std::result::Result<LineUp, String> {
        register_class();
        let ex = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let made = || unsafe { CreateWindowExW(ex, CLASS, w!("Browline windows"), WS_POPUP, 0, 0, 16, 16, None, None, Some(GetModuleHandleW(None)?.into()), None) };
        let hwnd = made().map_err(|e: windows::core::Error| e.to_string())?;
        unsafe {
            let on = BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&on as *const BOOL).cast(), size_of::<BOOL>() as u32);
        }
        WINDOW.store(hwnd.0 as isize, Ordering::Release);
        let keys = Worker::start().and_then(|w| Ok((KeyHook::start("line-up-keys", keys::hook_proc)?, w)));
        let (hook, worker) = keys.inspect_err(|_| unsafe {
            let _ = DestroyWindow(hwnd);
        })?;
        let touch = if cfg.recent.swipe && !cfg!(test) { super::touch::Touch::start() } else { None };
        Ok(LineUp {
            hwnd,
            dev: dev.clone(),
            text: TextCache::default(),
            theme: cfg.active_theme().clone(),
            pace: cfg.taskbar.speed.pace(),
            icons: Finder::start(hwnd, ICONS),
            asked: 0,
            known: HashMap::new(),
            shown: None,
            _hook: hook,
            _touch: touch,
            _watchdog: watchdog_for(cfg, None),
            _worker: worker,
        })
    }

    fn on_message(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) {
        match msg {
            NEWS => {
                let view = VIEW.lock().ok().and_then(|v| v.clone());
                match view {
                    None => self.hide(),
                    Some(v) => {
                        if let Err(e) = self.show(v) {
                            log::debug(&format!("line-up: {e}"));
                            self.hide();
                            super::failed();
                        }
                    }
                }
            }
            WM_APP_FRAME => {
                if let Some(s) = &mut self.shown {
                    s.frame(&self.known, &self.dev, &self.text, &self.theme, self.pace);
                }
                self.ask_icons();
            }
            ICONS => self.learn_icons(),
            WM_MOUSEWHEEL => {
                worker::tell(worker::WHEEL, 0, isize::from((wp.0 >> 16) as u16 as i16));
            }
            WM_LBUTTONUP | WM_MBUTTONUP | WM_MOUSEMOVE => {
                let Some(s) = &mut self.shown else { return };
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as f32 / s.scale, ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / s.scale);
                let at = layout::at(&s.places, x, y);
                match msg {
                    WM_MOUSEMOVE => s.point_at(at, &self.theme),
                    _ => {
                        if let Some(w) = at.and_then(|i| s.view.items.get(i)) {
                            worker::tell(if msg == WM_MBUTTONUP { worker::CLOSE } else { worker::PICK }, 0, w.hwnd);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Asks for the icons that are due: those never seen first.
    fn ask_icons(&mut self) {
        let mut due: Vec<_> = self.known.values_mut().filter(|k| k.asked.is_none() && k.is_due()).collect();
        due.sort_by_key(|k| k.found);
        for k in due {
            self.asked = self.asked.wrapping_add(1);
            let px = |size: f32| (size * k.scale).round() as i32;
            let ask = Ask { number: self.asked, window: k.window.clone(), small: px(layout::ICON), large: k.bare.then(|| px(LARGE_ICON)) };
            if !self.icons.ask(ask) {
                return;
            }
            k.asked = Some(self.asked);
        }
    }

    /// Takes the icons found meanwhile.
    fn learn_icons(&mut self) {
        let mut new = false;
        while let Some(f) = self.icons.next() {
            // Of a window that is gone, or was asked about again since.
            let Some(k) = self.known.get_mut(&f.hwnd).filter(|k| k.asked == Some(f.number)) else { continue };
            let up = |p: Option<(u32, u32, Vec<u8>)>| p.and_then(|(w, h, px)| upload_pbgra(&self.dev, w, h, &px).ok());
            (k.small, k.large) = (up(f.small), up(f.large));
            (k.found, k.asked) = (Some(Instant::now()), None);
            new = true;
        }
        // What moves is drawn again anyway.
        if let Some(s) = self.shown.as_ref().filter(|s| new && s.frames.is_none())
            && let Err(e) = s.draw(&self.known, &self.dev, &self.text, &self.theme)
        {
            log::debug(&format!("line-up draw failed: {e}"));
        }
    }

    /// The windows of a new view; those gone are forgotten.
    fn meet(&mut self) {
        let Some(s) = &self.shown else { return };
        if s.view.typed.is_empty() {
            let there: std::collections::HashSet<isize> = s.view.items.iter().map(|w| w.hwnd).collect();
            self.known.retain(|h, _| there.contains(h));
        }
        for w in &s.view.items {
            let Some(t) = &w.window else { continue };
            let bare = !matches!(s.pictures.get(&w.hwnd), Some(Some(_)));
            let new = || Known { window: t.clone(), scale: s.scale, bare, small: None, large: None, found: None, asked: None };
            let k = self.known.entry(w.hwnd).or_insert_with(new);
            // The number belongs to another window now, or it is on a screen
            // with another scale.
            if k.window.exe != t.exe || k.window.aumid != t.aumid || k.scale != s.scale {
                *k = new();
            }
            if bare && !k.bare {
                (k.bare, k.found, k.asked) = (true, None, None);
            }
        }
    }

    fn hide(&mut self) {
        SHOWN.store(false, Ordering::Release);
        self.shown = None;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.ask_icons();
    }

    fn show(&mut self, view: View) -> Result<()> {
        let fresh = self.shown.is_none();
        if fresh {
            self.shown = Some(Shown::open(self.hwnd, &self.dev, &self.theme, self.pace, &view)?);
        }
        let Some(s) = &mut self.shown else { return Ok(()) };
        let from = view.from.filter(|f| fresh && *f != view.chosen && *f < view.items.len() && animations_on());
        if let Some(chosen) = from {
            s.take(View { chosen, ..view.clone() }, true);
        }
        s.take(view, fresh && from.is_none());
        self.meet();
        let Some(s) = &mut self.shown else { return Ok(()) };
        s.draw(&self.known, &self.dev, &self.text, &self.theme)?;
        if fresh {
            let r = s.rect;
            unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_SHOWWINDOW)? };
        }
        s.start();
        SHOWN.store(true, Ordering::Release);
        self.ask_icons();
        Ok(())
    }
}

impl Drop for LineUp {
    fn drop(&mut self) {
        WINDOW.store(0, Ordering::Release);
        SHOWN.store(false, Ordering::Release);
        self.shown = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// What is known of a window's icon.
struct Known {
    window: TaskWindow,
    scale: f32,
    /// It has no live picture: its icon stands there, large.
    bare: bool,
    small: Option<ID2D1Bitmap1>,
    large: Option<ID2D1Bitmap1>,
    /// When it was looked for.
    found: Option<Instant>,
    /// The question about it that is still out.
    asked: Option<u32>,
}

impl Known {
    fn is_due(&self) -> bool {
        self.found.is_none_or(|f| f.elapsed() > ICON_AGE)
    }
}

/// A window's picture on its way to its place.
struct Moving {
    r: [Spring; 4],
    /// How bright it is (to 100).
    light: Spring,
}

impl Moving {
    fn rect(&self) -> RectF {
        let [x, y, w, h] = self.r.map(|s| s.at);
        RectF { x, y, w, h }
    }

    fn send(&mut self, r: RectF, light: f32, still: bool) {
        for (s, to) in self.r.iter_mut().zip([r.x, r.y, r.w, r.h]) {
            if still { s.jump(to) } else { s.send(to) }
        }
        if still { self.light.jump(light) } else { self.light.send(light) }
    }
}

/// The switcher while it is on the screen.
struct Shown {
    hwnd: HWND,
    visual: IslandVisual,
    scale: f32,
    rect: RECT,
    stand: Stand,
    view: View,
    places: Vec<RectF>,
    moving: HashMap<isize, Moving>,
    /// Their live pictures; None: Windows has none, or it is minimised.
    pictures: HashMap<isize, Option<Thumb>>,
    /// The brow: its left end, its line and its length.
    brow: [Spring; 3],
    /// The window chosen before, and how far the brow had to go from there:
    /// its name stays until the brow is half way, so both change as one.
    before: Option<(Item, f32)>,
    /// The glass's height (DIP).
    tall: Spring,
    pointed: Option<usize>,
    /// The pointer lay there as it came: only a real move counts.
    rested: bool,
    frames: Option<Frames>,
    last: Option<Instant>,
}

/// What `paint` draws of a window.
struct Tile<'a> {
    r: RectF,
    /// It has a live picture there.
    live: bool,
    /// Its icon is still being looked for: nothing stands in for it.
    sought: bool,
    icon: Option<&'a ID2D1Bitmap1>,
    large: Option<&'a ID2D1Bitmap1>,
    light: f32,
}

impl Shown {
    fn open(hwnd: HWND, dev: &RenderDevice, theme: &Theme, pace: f32, view: &View) -> Result<Shown> {
        let front = HWND(view.front as *mut _);
        let mon = monitors::info_for(unsafe { MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) }).ok_or_else(windows::core::Error::empty)?;
        let s = mon.scale;
        let pictures: HashMap<_, _> = view.items.iter().map(|w| (w.hwnd, picture_of(hwnd, w))).collect();
        let shapes = shapes(view, &pictures);
        let stand = layout::stand(&shapes, (mon.rect.width() as f32 / s, mon.rect.height() as f32 / s));
        let (w, h) = ((stand.size.0 * s).round(), (stand.size.1 * s).round());
        let (x, y) = (mon.rect.left + (mon.rect.width() - w as i32) / 2, mon.rect.top + (mon.rect.height() - h as i32) / 2);
        let mut visual = IslandVisual::new(dev, hwnd)?;
        visual.set_pace(pace);
        visual.set_theme(&dense(theme))?;
        visual.resize_content(dev, w, h)?;
        visual.set_lens(Vector2 { x: w, y: h }, RADIUS * s)?;
        Ok(Shown {
            hwnd,
            visual,
            scale: s,
            rect: RECT { left: x, top: y, right: x + w as i32, bottom: y + h as i32 },
            stand,
            view: View::default(),
            places: Vec::new(),
            moving: HashMap::new(),
            pictures,
            brow: Default::default(),
            before: None,
            tall: Spring::still(stand.size.1),
            pointed: None,
            rested: true,
            frames: None,
            last: None,
        })
    }

    /// Everything sets off for where `view` has it.
    fn take(&mut self, view: View, fresh: bool) {
        let shapes = shapes(&view, &self.pictures);
        let (places, rows) = layout::places(&self.stand, &shapes, view.chosen);
        let still = fresh || !animations_on();
        let there: std::collections::HashSet<isize> = view.items.iter().map(|w| w.hwnd).collect();
        self.moving.retain(|h, _| there.contains(h));
        for (h, p) in &self.pictures {
            if !there.contains(h)
                && let Some(p) = p
            {
                p.hide();
            }
        }
        for (w, r) in view.items.iter().zip(&places) {
            // One that comes back starts where it belongs, dark.
            self.moving.entry(w.hwnd).or_insert_with(|| Moving { r: [r.x, r.y, r.w, r.h].map(Spring::still), light: Spring::still(0.0) });
        }
        // With nothing left, the glass closes to a line; the live pictures
        // come back on a whole one.
        match (view.items.is_empty(), still) {
            (true, false) => self.tall.send(LOW),
            (true, true) => self.tall.jump(LOW),
            _ => self.tall.jump(self.stand.size.1),
        }
        self.line();
        let (up, down) = layout::other_rows(&rows, view.chosen);
        ROWS[0].store(up, Ordering::Release);
        ROWS[1].store(down, Ordering::Release);
        if let Ok(mut p) = PLACES.lock() {
            *p = (places.clone(), rows);
        }
        // The windows move on, and the light would stay behind where the
        // pointer's was.
        if self.pointed.is_some() && places != self.places {
            self.pointed = None;
            self.rested = true;
            let _ = self.visual.set_highlight_now(None, 0.0, Rgba(0, 0, 0, 0));
        }
        let before = self.named().map(|n| n.0.clone());
        (self.places, self.view) = (places, view);
        self.aim(still);
        let now = self.view.items.get(self.view.chosen).map(|w| w.hwnd);
        if still || now.is_none() {
            self.before = None;
        } else if before.as_ref().map(|w| w.hwnd) != now {
            self.before = before.map(|w| (w, self.brow_left()));
        } else if self.before.as_ref().is_some_and(|b| Some(b.0.hwnd) == now) {
            // Back again before its name was gone.
            self.before = None;
        }
        if fresh && animations_on() {
            // They come out of the dark.
            self.moving.values_mut().for_each(|m| m.light.at = 0.0);
        }
    }

    /// Sends everything to where the choice has it. Until the next one is
    /// chosen it stays there: following the fingers, it trembled with them.
    fn aim(&mut self, still: bool) {
        let chosen = self.view.chosen;
        for (i, w) in self.view.items.iter().enumerate() {
            let (Some(m), Some(r)) = (self.moving.get_mut(&w.hwnd), self.places.get(i)) else { continue };
            m.send(*r, 100.0 * if i == chosen { 1.0 } else { OTHERS }, still);
        }
        if let Some(r) = self.places.get(chosen) {
            for (s, to) in self.brow.iter_mut().zip(brow_over(*r)) {
                if still { s.jump(to) } else { s.send(to) }
            }
        }
    }

    /// How far the brow still has to go.
    fn brow_left(&self) -> f32 {
        self.brow[..2].iter().map(|s| (s.goal() - s.at).abs()).sum()
    }

    /// Whose name stands at the bottom, and how strongly.
    fn named(&self) -> Option<(&Item, f32)> {
        let now = self.view.items.get(self.view.chosen);
        match &self.before {
            Some((w, whole)) => match handover(self.brow_left(), *whole) {
                (true, light) => Some((w, light)),
                (false, light) => now.map(|n| (n, light)),
            },
            None => now.map(|n| (n, 1.0)),
        }
    }

    fn start(&mut self) {
        if self.frames.is_none() && self.moves() {
            self.last = None;
            self.frames = Some(Frames::start(self.hwnd.0 as isize, WM_APP_FRAME));
        }
    }

    /// The glass, as high as it is now, in the middle.
    fn line(&self) {
        let (s, h) = (self.scale, self.tall.at * self.scale);
        let (w, whole) = ((self.stand.size.0 * s).round(), (self.stand.size.1 * s).round());
        if let Err(e) = self.visual.set_outline(Some(&crate::ui::lens::outline(RectF { x: 0.0, y: (whole - h) / 2.0, w, h }, RADIUS * s))) {
            log::debug(&format!("line-up outline failed: {e}"));
        }
    }

    fn moves(&self) -> bool {
        self.tall.moving() || self.brow.iter().any(Spring::moving) || self.moving.values().any(|m| m.light.moving() || m.r.iter().any(Spring::moving))
    }

    fn frame(&mut self, known: &HashMap<isize, Known>, dev: &RenderDevice, text: &TextCache, theme: &Theme, pace: f32) {
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(1.0 / 60.0, |l| (now - l).as_secs_f32());
        let mut moves = false;
        for s in &mut self.brow {
            moves |= s.step(dt, pace * BROW_PACE);
        }
        for s in self.moving.values_mut().flat_map(|m| m.r.iter_mut().chain([&mut m.light])) {
            moves |= s.step(dt, pace);
        }
        if self.tall.moving() {
            moves |= self.tall.step(dt, pace);
            self.line();
        }
        if let Err(e) = self.draw(known, dev, text, theme) {
            log::debug(&format!("line-up draw failed: {e}"));
        }
        if let Some(f) = &self.frames {
            f.done();
        }
        if !moves {
            self.frames = None;
        }
    }

    fn draw(&self, known: &HashMap<isize, Known>, dev: &RenderDevice, text: &TextCache, theme: &Theme) -> Result<()> {
        let s = self.scale;
        let mut tiles = Vec::with_capacity(self.view.items.len());
        for w in &self.view.items {
            let Some(m) = self.moving.get(&w.hwnd) else { continue };
            let (r, light) = (m.rect(), m.light.at / 100.0);
            let live = self.pictures.get(&w.hwnd).and_then(Option::as_ref);
            if let Some(p) = live {
                let size = p.source_size().unwrap_or((r.w, r.h));
                let k = (r.w / size.0).min(r.h / size.1);
                let at = fitted((size.0 * k, size.1 * k), r);
                let px = |v: f32| (v * s).round() as i32;
                p.place(RECT { left: px(at.x), top: px(at.y), right: px(at.x + at.w), bottom: px(at.y + at.h) }, (light * 255.0) as u8)?;
            }
            let k = known.get(&w.hwnd);
            tiles.push(Tile { r, live: live.is_some(), sought: k.is_none_or(|k| k.found.is_none()), icon: k.and_then(|k| k.small.as_ref()), large: k.and_then(|k| k.large.as_ref()), light });
        }
        let brow = self.brow.map(|b| b.at);
        draw_on(self.visual.content_surface(), &dev.dwrite, text, theme, s, |p| paint(p, self.stand.size, &tiles, brow, &self.view, self.named(), theme))
    }

    /// A soft light behind the window under the pointer; the choice stays.
    fn point_at(&mut self, at: Option<usize>, theme: &Theme) {
        if std::mem::take(&mut self.rested) || at == self.pointed {
            return;
        }
        self.pointed = at;
        let s = self.scale;
        let r = at.and_then(|i| self.places.get(i)).map(|r| RectF { x: (r.x - 6.0) * s, y: (r.y - 6.0) * s, w: (r.w + 12.0) * s, h: (r.h + 12.0 + 26.0) * s });
        if let Err(e) = self.visual.set_highlight_now(r, 10.0 * s, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x1C)) {
            log::debug(&format!("line-up hover failed: {e}"));
        }
    }
}

/// Thicker glass: the titles are read over whatever is behind.
fn dense(theme: &Theme) -> Theme {
    let t = theme.tint;
    Theme { tint: Rgba(t.0, t.1, t.2, t.3.max(0xEC)), ..theme.clone() }
}

const LARGE_ICON: f32 = 48.0;

fn picture_of(on: HWND, w: &Item) -> Option<Thumb> {
    let hwnd = HWND(w.hwnd as *mut _);
    let t = Thumb::new(on, hwnd)?;
    let size = t.source_size()?;
    // Of a minimised one Windows has the last picture, or only a small stub.
    (!w.minimised || is_whole(size, usual_size(hwnd)?)).then_some(t)
}

/// How large a window is when it isn't minimised.
fn usual_size(h: HWND) -> Option<(f32, f32)> {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { GetWindowPlacement(h, &mut p) }.ok()?;
    let r = p.rcNormalPosition;
    Some(((r.right - r.left) as f32, (r.bottom - r.top) as f32))
}

/// The numbers can be of screens with another scale: not to the pixel.
fn is_whole(picture: (f32, f32), usual: (f32, f32)) -> bool {
    picture.0 >= usual.0 * 0.5 && picture.1 >= usual.1 * 0.5
}

fn shapes(view: &View, pictures: &HashMap<isize, Option<Thumb>>) -> Vec<f32> {
    let size = |w: &Item| pictures.get(&w.hwnd)?.as_ref()?.source_size();
    view.items.iter().map(|w| size(w).map_or(1.2, |(w, h)| layout::aspect(w, h))).collect()
}

/// With so much of the `whole` way `left`: whether the old name still stands
/// there, and how strongly the one that does.
fn handover(left: f32, whole: f32) -> (bool, f32) {
    let left = if whole > 0.0 { (left / whole).min(1.0) } else { 0.0 };
    (left > 0.5, (2.0 * left - 1.0).abs())
}

fn brow_over(r: RectF) -> [f32; 3] {
    let w = (r.w * BROW.0).clamp(28.0, 72.0);
    [r.x + (r.w - w) / 2.0, r.y - BROW_GAP - BROW.1 / 2.0, w]
}

fn paint(p: &mut Painter, size: (f32, f32), tiles: &[Tile], brow: [f32; 3], view: &View, named: Option<(&Item, f32)>, theme: &Theme) {
    let tone = |a: f32| Rgba(theme.text.0, theme.text.1, theme.text.2, (a * 255.0) as u8);
    for t in tiles {
        if !t.live {
            p.round_rect(t.r, TILE_RADIUS, tone(0.09 * t.light));
            let side = LARGE_ICON.min(t.r.h * 0.5);
            let at = RectF { x: t.r.x + (t.r.w - side) / 2.0, y: t.r.y + (t.r.h - side) / 2.0, w: side, h: side };
            match t.large {
                Some(b) => p.scaled_image(b, at),
                None if t.sought => {}
                None => p.icon(APP_GLYPH, at, side * 0.8, theme.subtext),
            }
        }
        // One without a picture shows its icon already.
        let at = layout::icon_under(t.r);
        match t.icon.filter(|_| t.live) {
            Some(b) => p.crisp_image(b, at),
            None if t.live && !t.sought => p.icon(APP_GLYPH, at, layout::ICON * 0.8, theme.subtext),
            None => {}
        }
    }
    if !tiles.is_empty() {
        p.bar(RectF { x: brow[0], y: brow[1] - BROW.1 / 2.0, w: brow[2], h: BROW.1 }, theme.accent);
    }
    let foot = RectF { x: layout::PAD, y: size.1 - layout::PAD + 4.0 - layout::FOOT + 8.0, w: size.0 - 2.0 * layout::PAD, h: 24.0 };
    let foot = if tiles.is_empty() { RectF { y: (size.1 - 24.0) / 2.0, ..foot } } else { foot };
    let title = TextStyle { size: 15.0, weight: 600, color: theme.text, ellipsis: true, ..TextStyle::default() };
    let small = TextStyle { size: 13.0, color: theme.subtext, ellipsis: true, ..TextStyle::default() };
    let mut room = foot;
    if !view.typed.is_empty() {
        // What was typed, on the left.
        let w = p.text_width(&view.typed, &title).min(foot.w * 0.4) + 4.0;
        p.icon(FIND_GLYPH, RectF { w: 20.0, ..foot }, 14.0, theme.subtext);
        p.text(&view.typed, RectF { x: foot.x + 24.0, w, ..foot }, &title);
        let side = 24.0 + w + 16.0;
        room = RectF { x: foot.x + side, w: foot.w - 2.0 * side, ..foot };
    }
    let Some((w, light)) = named else {
        p.text(tr("No window by that name"), room, &TextStyle { align: Align::Center, ..small });
        return;
    };
    let name = if w.title.is_empty() { &w.app } else { &w.title };
    let faded = |st: TextStyle| {
        let c = st.color;
        TextStyle { color: Rgba(c.0, c.1, c.2, (f32::from(c.3) * light) as u8), ..st }
    };
    let (title, small) = (faded(title), faded(small));
    // The app beside it, unless the title already says so.
    let app = if name.to_lowercase().contains(&w.app.to_lowercase()) { "" } else { &w.app };
    let app_w = if app.is_empty() { 0.0 } else { p.text_width(app, &small).ceil() + 14.0 };
    let name_w = (p.text_width(name, &title).ceil() + 2.0).min((room.w - app_w).max(40.0));
    let x = room.x + ((room.w - name_w - app_w) / 2.0).max(0.0);
    p.text(name, RectF { x, w: name_w, ..room }, &title);
    if app_w > 0.0 {
        p.text(app, RectF { x: x + name_w + 12.0, y: room.y + 1.0, w: app_w, ..room }, &small);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    /// Made-up windows: a page, a letter, a picture.
    fn page(p: &mut Painter, r: RectF, i: usize) {
        let ground = [Rgba(0xF6, 0xF6, 0xF4, 0xFF), Rgba(0x1E, 0x22, 0x2C, 0xFF), Rgba(0xE8, 0xEE, 0xF8, 0xFF), Rgba(0x24, 0x1F, 0x31, 0xFF)][i % 4];
        let ink = if i.is_multiple_of(2) { Rgba(0x30, 0x36, 0x40, 0x60) } else { Rgba(0xFF, 0xFF, 0xFF, 0x50) };
        p.block(r, ground);
        p.block(RectF { h: r.h * 0.09, ..r }, ink);
        for k in 0..6 {
            let w = r.w * [0.7, 0.62, 0.76, 0.4, 0.68, 0.5][k];
            p.block(RectF { x: r.x + r.w * 0.1, y: r.y + r.h * (0.22 + 0.12 * k as f32), w, h: r.h * 0.045 }, ink);
        }
    }

    fn picture(name: &str, n: usize, chosen: usize, typed: &str, room: (f32, f32)) {
        const APPS: [(&str, &str, char, Rgba, f32); 8] = [
            ("Letters", "Plan for the garden", '\u{E8A5}', Rgba(0x3B, 0x82, 0xF6, 0xFF), 1.78),
            ("Browser", "Weather in Lisbon", '\u{E774}', Rgba(0xEA, 0x6A, 0x2A, 0xFF), 1.6),
            ("Chat", "Chat", '\u{E8BD}', Rgba(0x22, 0xC5, 0x5E, 0xFF), 0.72),
            ("Photos", "Sea.jpg", '\u{E91B}', Rgba(0xA8, 0x55, 0xF7, 0xFF), 1.3),
            ("Files", "Photos from June", '\u{E8B7}', Rgba(0xEA, 0xB3, 0x08, 0xFF), 1.5),
            ("Terminal", "build", '\u{E756}', Rgba(0x33, 0x3C, 0x4E, 0xFF), 1.78),
            ("Music", "Music", '\u{E8D6}', Rgba(0xF9, 0x73, 0x55, 0xFF), 1.2),
            ("Mail", "Inbox", '\u{E715}', Rgba(0x0E, 0xA5, 0xA5, 0xFF), 1.78),
        ];
        let theme = dense(&shot::theme());
        // Every fourth is minimised.
        let away = |i: usize| i % 4 == 3 && typed.is_empty();
        let has = |s: &str| s.to_lowercase().contains(typed);
        let pick: Vec<usize> = (0..n).filter(|i| has(APPS[i % 8].0) || has(APPS[i % 8].1)).collect();
        let n = pick.len();
        let shapes: Vec<f32> = pick.iter().map(|i| if away(*i) { 1.2 } else { APPS[i % 8].4 }).collect();
        let s = layout::stand(&shapes, room);
        let (places, _) = layout::places(&s, &shapes, chosen);
        let items = pick.iter().copied().map(|i| Item { hwnd: i as isize, app: APPS[i % 8].0.into(), title: APPS[i % 8].1.into(), minimised: away(i), window: None }).collect();
        let view = View { items, chosen, typed: typed.into(), front: 0, from: None };
        let m = 24.0;
        shot::clear(name, (s.size.0 + 2.0 * m) as u32, (s.size.1 + 2.0 * m) as u32, |p| {
            p.block(RectF { x: 0.0, y: 0.0, w: s.size.0 + 2.0 * m, h: s.size.1 + 2.0 * m }, Rgba(0x3C, 0x5A, 0x86, 0xFF));
            p.moved(RectF { x: 0.0, y: 0.0, w: s.size.0 + m, h: s.size.1 + m }, (m, m), 1.0, |p| {
                let h = if n == 0 { LOW } else { s.size.1 };
                let glass = RectF { x: 0.0, y: (s.size.1 - h) / 2.0, w: s.size.0, h };
                p.lens(glass, RADIUS, theme.tint);
                p.lens_edge(glass, RADIUS, 1.0, Rgba(255, 255, 255, 0x2A));
                let icons: Vec<_> = pick.iter().map(|i| (shot::app_icon(p, 40, APPS[i % 8].2, APPS[i % 8].3), shot::app_icon(p, 96, APPS[i % 8].2, APPS[i % 8].3))).collect();
                let tiles: Vec<Tile> = places.iter().enumerate().map(|(i, r)| Tile { r: *r, live: !away(pick[i]), sought: false, icon: Some(&icons[i].0), large: Some(&icons[i].1), light: if i == chosen { 1.0 } else { OTHERS } }).collect();
                for (i, t) in tiles.iter().enumerate().filter(|(_, t)| t.live) {
                    p.moved(glass, (0.0, 0.0), t.light, |p| page(p, t.r, pick[i]));
                }
                let brow = places.get(chosen).map_or([0.0; 3], |r| brow_over(*r));
                paint(p, s.size, &tiles, brow, &view, view.items.get(chosen).map(|w| (w, 1.0)), &theme);
            });
        });
    }

    #[test]
    fn the_name_changes_as_the_brow_is_half_way() {
        assert_eq!((handover(100.0, 100.0), handover(0.0, 100.0), handover(0.0, 0.0)), ((true, 1.0), (false, 1.0), (false, 1.0)));
        assert!(handover(51.0, 100.0).0 && !handover(49.0, 100.0).0);
        assert!(handover(51.0, 100.0).1 < 0.03, "the one is gone before the other comes");
        // The brow's time, next to the pictures'.
        let time = |pace: f32| {
            let mut s = Spring::still(0.0);
            s.send(200.0);
            (1..200).find(|_| !s.step(0.004, pace)).unwrap() * 4
        };
        assert!(time(BROW_PACE) * 3 < time(1.0) * 2, "{} {}", time(BROW_PACE), time(1.0));
    }

    #[test]
    fn a_minimised_windows_stub_is_no_picture() {
        assert!(is_whole((1920.0, 1080.0), (1067.0, 800.0)), "it was maximised");
        assert!(is_whole((900.0, 640.0), (1125.0, 800.0)), "another scale");
        assert!(!is_whole((199.0, 34.0), (1125.0, 800.0)));
    }

    /// How long each part of opening takes with this PC's windows; its own
    /// window is never shown, and nothing of the others is printed.
    #[test]
    #[ignore = "looks at this PC's windows"]
    fn live_opening_is_quick() {
        let _queue = crate::ui_thread().unwrap();
        register_class();
        let dev = RenderDevice::new().unwrap();
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = unsafe { CreateWindowExW(ex, CLASS, w!("Browline test"), WS_POPUP, 0, 0, 16, 16, None, None, Some(GetModuleHandleW(None).unwrap().into()), None) }.unwrap();
        let theme = Config::default().active_theme().clone();
        let mut names = buttons::AppNames::default();
        let items: Vec<Item> = crate::taskbar::winwatch::task_handles().into_iter().map(|h| {
            let t = crate::taskbar::winwatch::describe(HWND(h as *mut _));
            Item { hwnd: h, title: "a window".into(), app: t.as_ref().map(|t| names.of(t)).unwrap_or_default(), minimised: crate::taskbar::winwatch::is_minimised(h), window: t }
        }).collect();
        println!("{} windows", items.len());
        let view = View { front: items.first().map_or(0, |i| i.hwnd), items, ..View::default() };
        let (known, text) = (HashMap::new(), TextCache::default());
        for round in 0..4 {
            let t = Instant::now();
            let lap = |what: &str, t: Instant| println!("  {what} {:.1} ms", t.elapsed().as_secs_f32() * 1000.0);
            println!("round {round}");
            let pictures: Vec<_> = view.items.iter().map(|w| picture_of(hwnd, w)).collect();
            lap("pictures", t);
            drop(pictures);
            let t = Instant::now();
            let mut v = IslandVisual::new(&dev, hwnd).unwrap();
            lap("visual", t);
            let t = Instant::now();
            v.set_theme(&dense(&theme)).unwrap();
            lap("theme", t);
            let t = Instant::now();
            v.resize_content(&dev, 1500.0, 400.0).unwrap();
            lap("surface", t);
            let t = Instant::now();
            v.set_lens(Vector2 { x: 1500.0, y: 400.0 }, 20.0).unwrap();
            lap("lens", t);
            drop(v);
            let t = Instant::now();
            let mut s = Shown::open(hwnd, &dev, &theme, 1.0, &view).unwrap();
            lap("OPEN", t);
            let t = Instant::now();
            s.take(view.clone(), true);
            lap("take", t);
            assert!(t.elapsed().as_millis() < 30, "opening is held up");
            let t = Instant::now();
            s.draw(&known, &dev, &text, &theme).unwrap();
            lap("draw", t);
            let t = Instant::now();
            for _ in 0..20 {
                s.draw(&known, &dev, &text, &theme).unwrap();
            }
            lap("20 more draws", t);
            let t = Instant::now();
            drop(s);
            lap("gone", t);
        }
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_line_up() {
        const LAPTOP: (f32, f32) = (1536.0, 864.0);
        picture("lineup-a-five", 5, 1, "", LAPTOP);
        picture("lineup-b-minimised", 5, 3, "", LAPTOP);
        picture("lineup-c-many", 14, 9, "", LAPTOP);
        picture("lineup-d-typed", 8, 1, "pho", LAPTOP);
        picture("lineup-e-one", 1, 0, "", LAPTOP);
        picture("lineup-f-none", 8, 0, "zebra", LAPTOP);
    }
}
