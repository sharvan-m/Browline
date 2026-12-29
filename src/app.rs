//! App: owns config, devices, the island visual, panels and the tray; reacts
//! to window messages and `AppEvent`s on the UI thread.
//!
//! By default the closed island lets clicks through and opens on hover.
//! In click mode only the visible island takes clicks. The cursor poll
//! still follows the pointer between monitors.

use std::sync::mpsc::Receiver;

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::Ime::{GCS_COMPSTR, GCS_RESULTSTR, IME_COMPOSITION_STRING, ISC_SHOWUICOMPOSITIONWINDOW, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VIRTUAL_KEY, VK_BACK, VK_ESCAPE, VK_LWIN};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HWND_TOPMOST, IDC_HAND, KillTimer, LoadCursorW, SetCursor, WM_SETCURSOR, PostMessageW, RegisterWindowMessageW, SW_HIDE, SW_SHOWNOACTIVATE,
    SPI_SETDESKWALLPAPER, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowPos, ShowWindow, WM_CAPTURECHANGED, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_SETTINGCHANGE, WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    DefWindowProcW, WM_CHAR, WM_CLIPBOARDUPDATE, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_CLOSE, WM_HOTKEY, WM_KEYDOWN, WM_MOUSEMOVE, WM_SYSCHAR, WM_SYSKEYUP, WM_MOUSEWHEEL, WM_MOUSEHWHEEL, WM_RBUTTONUP, WM_TIMER,
};
use windows::core::{HSTRING, Result, w};

use crate::config::Rgba;
use crate::i18n::{tr, trf};
use crate::config::{self, ClockDate, Config, ConfigHolder, Dodge, FollowMode, Idle};
use crate::events::{
    AppEvent, Click, EventSender, WM_APP_ANIM_DONE, WM_APP_EVENT, WM_APP_FOREGROUND, WM_APP_FRAME, WM_APP_GPU_LOST, WM_APP_PICKER, WM_APP_PREVIEW, WM_APP_QUIT, WM_APP_SHOW, WM_APP_TRAY,
};
use crate::layout::{RectF, RectI, SizeClass, corner_radius, frame_rect, island_rect, island_size_dip};
use crate::log;
use crate::monitors::{self, MonitorInfo};
use crate::ui::press::Turns;

use crate::music::panel::MusicPanel;
use crate::panels::{Ctx, Panel, PanelId, panel_order};
use crate::popups::sources::{self, AudioWatch, BluetoothWatch, WifiWatch};
use crate::popups::volume_keys::{self, VolumeKeys};
use crate::setup::identity::Outcome;
use crate::popups::{self as popup, PopupKind, PopupQueue};
use crate::preview::{Preview, Signal};
use crate::presence::{Course, Hold, HoverDwell, LOOK_FAR_MS, LOOK_NEAR_MS, Presence, ToggleDecision, catch_zone, closed_click_through, hover_zone, opens_on_hover, presence, rest_size, toggle_action, unseen};
use crate::render::device::RenderDevice;
use crate::render::island::IslandVisual;
use crate::search::panel::SearchAction;
use crate::taskbar::{self, clock};
use crate::jobs::{Job as Small, habits};
use crate::search::command::Do;
use crate::tools::{self, News, capture, picker::{self, Picked, Picker}};
use crate::ui::motion;
use crate::ui::glint;
use crate::ui::hit::{Action, HitRegion, drag_action, drag_out, hit_test};
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::tabs::{TabSlide, TabWheel, draw_tabs, draw_update, step_tab};
use crate::ui::timeface::Face;
use crate::ui::touch::{self, Lift, TouchDrag};
use crate::update::{self, Finished, Status};
use crate::window::tray::{Tray, TrayCommand};
use crate::window::hotkeys::{Hotkeys, JOBS, Job, Refused};
use crate::window::{calm, foreground, overlay};

/// How strong the highlight under the pointer is (alpha of the text colour).
const HOVER_ALPHA: u8 = 0x1C;

const TIMER_COLLAPSE: usize = 1;
const TIMER_POLL: usize = 2;
const TIMER_POPUP: usize = 3;
/// Twice a second while the open panel shows something that moves (seek bar, lyrics).
const TIMER_TICK: usize = 4;
/// Waits after a clipboard change before reading it, so the copying app
/// can finish writing (reading at once makes its write fail).
const TIMER_CLIP: usize = 5;
const CLIP_SETTLE_MS: u32 = 150;
/// Windows' volume popup can come a little after ours.
const OSD_AWAY_MS: u64 = 2500;
/// The idle island's clock moves on.
const TIMER_IDLE: usize = 6;
/// Now and then, with "Change every day" on: is there a new wallpaper?
const TIMER_DAILY: usize = 7;
/// The file preview follows the selection.
const TIMER_PREVIEW: usize = 8;
/// The island closes before a screenshot asked for in it.
const TIMER_SHOT: usize = 9;
const SHOT_WAIT_MS: u32 = 450;
const GLYPH_UPDATE: char = '\u{E896}';
const GLYPH_HEAT: char = '\u{ECAD}';
const GLYPH_MEMORY: char = '\u{E950}';
const GLYPH_BELL_OFF: char = '\u{E7ED}';
/// Windows have settled after another one came to the front.
const TIMER_SETTLE: usize = 11;
const SETTLE_MS: u32 = 400;
/// A browser can finish going fullscreen late: look again a few times after
/// each window event, then rest.
const TIMER_RECHECK: usize = 12;
const RECHECK_MS: u32 = 500;
const RECHECK_LOOKS: u32 = 6;
/// Asks again for keys another program had.
const TIMER_KEYS: usize = 10;
/// A second look at the work area: Windows can finish moving it a little later.
const TIMER_AREA: usize = 13;
/// Windows has changed its colours: a look at the accent once they have settled.
const TIMER_ACCENT: usize = 15;
/// The graphics device is gone: starts again once there is one.
const TIMER_GPU: usize = 17;
/// What was on the closed island has faded: what is on it now can come.
const TIMER_CONTENT: usize = 20;
/// Windows says that a window goes before it has gone: looks again very soon,
/// a few times.
const TIMER_LOOK: usize = 21;
/// A swipe is over: what waited for it (see `calm`).
const TIMER_CALM: usize = 26;
const LOOK_MS: u32 = 40;
const QUICK_LOOKS: u32 = 6;
const GPU_CHECK_MS: u32 = 2000;
/// The island has been closed for a while: spare memory goes back.
const TIMER_REST: usize = 16;
/// Once: the tabs read their small files, a little after the start.
const TIMER_READY: usize = 24;
const READY_MS: u32 = 3_000;
/// An event that takes longer is noted.
const SLOW_EVENT_MS: u128 = 50;
/// The island is closed and still: the tabs put away what they left.
const TIMER_TIDY: usize = 25;
const TIDY_MS: u32 = 400;
/// How long after it closes (and after the start).
const REST_MS: u32 = 15_000;
const ACCENT_WAIT_MS: u32 = 300;
/// One-shot timer for the next synced lyric line on the closed island.
const TIMER_LYRIC: usize = 18;
/// Now and then: is memory nearly full, may a fetched update go in?
const TIMER_KEEP: usize = 19;
/// Light goes across the notch's glasses.
const TIMER_GLINT: usize = 22;
const GLYPH_DONE: char = '\u{E73E}';
const KEEP_MS: u32 = 20_000;
/// The pointer moving over a scrolling tab wakes its bar this often at most (ms).
const BAR_WAKE_MS: u64 = 500;
const AREA_AGAIN_MS: u32 = 400;
/// Room between a bar along the top and the island below it (DIP): more
/// than a dock grows under the pointer.
const BAR_CLEAR_DIP: f32 = 6.0;
/// How far below such a bar the closed island catches the pointer (DIP).
const BAR_CATCH_DIP: f32 = 30.0;
/// How near the top edge the pointer makes a hidden island look again (DIP).
const HIDDEN_RECHECK_BAND_DIP: f32 = 40.0;
const DAILY_MS: u32 = 30 * 60_000;
/// The idle island while a timer runs.
const COUNTDOWN_MS: u32 = 1000;
/// A focus session shows whole minutes, and its lenses fill slowly.
const FOCUS_MS: u32 = 10_000;
/// The idle island's text (DIP), and the gap between time and day.
const IDLE_TEXT: f32 = 12.5;
/// The time, in whatever style.
const FACE_TEXT: f32 = 13.5;
const IDLE_GAP: f32 = 20.0;
/// Room kept at each end of the closed clock.
const IDLE_PAD: f32 = 8.0;
/// The closed glasses, this wide.
const LOGO_W: f32 = 36.0;
/// The clock gets this much smaller at most before the day is left out.
const IDLE_MIN_SCALE: f32 = 0.82;
/// Pointer travel (DIP) with the button down that turns a click into a drag.
const DRAG_START_DIP: f32 = 6.0;
/// Live activity on the closed island: art at the left, bars at the right (DIP).
const LIVE_ART: f32 = 22.0;
const LIVE_BARS_W: f32 = 19.5;
const LIVE_BARS_H: f32 = 14.0;
const LIVE_PAD: f32 = 7.0;
/// With the song's title: a larger cover, and the ring round the bars.
const SONG_ART: f32 = 28.0;
const RING: f32 = 26.0;
const RING_LINE: f32 = 2.2;
/// How large the bars inside it are, of their usual size.
const RING_BARS: f32 = 0.56;
const WM_INPUT: u32 = 0x00FF;
const WM_POWERBROADCAST: u32 = 0x0218;
const PBT_APMPOWERSTATUSCHANGE: usize = 0xA;
/// After the charger went in or out, the battery is read again this often.
const TIMER_POWER: usize = 23;
const POWER_MS: u32 = 1500;
/// Headphones that connect again this soon are the same.
const PHONES_AGAIN_SECS: u64 = 15;
const POWER_LOOKS: u32 = 3;
/// Room round the open island that still counts as on it (DIP).
const SLIP_DIP: f32 = 12.0;
/// The line round the island (DIP).
const EDGE_DIP: f32 = 1.5;
/// A theme's own quiet line is finer.
const EDGE_FINE_DIP: f32 = 1.0;
/// From Win32_UI_Controls; defined here to avoid pulling in that whole feature.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// One wheel notch: a finger's swipe turns the tabs by this much.
const WHEEL_NOTCH: i32 = 120;

pub struct App {
    pub cfg: ConfigHolder,
    started: std::time::Instant,
    /// The graphics device is gone, and a new start waits for one.
    gpu_lost: bool,
    config_text: String,
    tx: EventSender,
    rx: Receiver<AppEvent>,
    dev: RenderDevice,
    visual: IslandVisual,
    /// The music's colour the island is tinted with, while it plays.
    tinted: Option<crate::config::Rgba>,
    /// Whether the island is solid now (see `solid_closed`).
    solid_now: bool,
    /// Whether there was glass when last looked (`glass_may_change`).
    glass: bool,
    text: TextCache,
    monitor: MonitorInfo,
    monitor_count: usize,
    size: SizeClass,
    presence: Presence,
    dwell: HoverDwell,
    /// Where the window currently is (physical px).
    window_rect: RectI,
    /// Where the island is heading (physical px).
    target_rect: RectI,
    /// An interrupted spring also posts a completion. Only the last one can restore the clip.
    shape_animations: usize,
    /// The closed island's new content is still to be drawn (`TIMER_CONTENT`).
    content_due: bool,
    /// When light last went over the glasses.
    glint: Option<u64>,
    /// How many quick looks at the windows are left (`TIMER_LOOK`).
    quick_looks: u32,
    shrinking: bool,
    /// Where the island may sit: the screen less any bar along its top.
    area: RectI,
    /// The strip Windows keeps free for the island, when it does.
    reserved: Option<RectI>,
    paused: bool,
    polling: bool,
    /// The poll runs faster: the pointer is on the closed island.
    near: bool,
    tracking_leave: bool,
    collapse_pending: bool,
    panels: Vec<Box<dyn Panel>>,
    active: usize,
    hits: Vec<HitRegion>,
    /// What the pointer is over in the open island, lit by the compositor.
    hover: crate::ui::hover::Hover,
    /// Where the wheel is taking the open tab's scroll, and the display's beat
    /// that moves it (only while it moves).
    glide: crate::ui::glide::Glide,
    frames: Option<crate::ui::glide::Frames>,
    last_frame: Option<std::time::Instant>,
    /// Where the glide was when the tab was last drawn.
    glide_drawn: f32,
    /// How the open tab scrolls, from its last drawing, and where its bar is.
    scroll: Option<crate::ui::scroll::ScrollInfo>,
    /// The bar being dragged: how far into the thumb it was taken.
    bar_drag: Option<f32>,
    bar_shown: Option<RectF>,
    /// When the bar last woke (ms): moving over the tab wakes it at most this often.
    bar_woke: u64,
    /// The seek bar being dragged (DIP rect), while the button is down.
    /// A slider or seek bar being dragged: its rect and its action.
    dragging: Option<(RectF, Action)>,
    /// Where charging stops, and whether the charger was in when last asked.
    charge_stop: crate::controls::power::Stop,
    /// When headphones connected last: many do it twice.
    phones_at: Option<std::time::Instant>,
    plugged: Option<bool>,
    power_looks: u32,
    /// The mouse button is held since before the pointer came to the island.
    carrying: bool,
    /// The closed island takes a drop just now.
    takes_drop: bool,
    /// Looks left before the re-check timer stops.
    recheck_looks: u32,
    /// A tab pressed in the rail: which, where, and whether it has moved.
    tab_drag: Option<(PanelId, (f32, f32), bool)>,
    /// Something that can be dragged out is pressed (DIP point): moving
    /// 6 DIP does this.
    press: Option<(f32, f32, Action)>,
    /// The wheel over the tabs (or sideways) going from tab to tab.
    tab_wheel: TabWheel,
    /// Win+A is ours while this is there.
    win_a: Option<taskbar::numkeys::WinA>,
    swipe: crate::ui::tabs::Swipe,
    tab_slide: TabSlide,
    /// Where the open tab's page was last drawn.
    page_area: RectF,
    /// A finger on the open island, from touch-down to lift.
    touch: Option<TouchDrag>,
    /// The active panel follows the pointer until the button is up.
    pressed_in: bool,
    /// The first half of a character that comes in two.
    half_char: Option<u16>,
    /// What a keyboard that composes (Vietnamese Telex, Chinese, Japanese) is
    /// still putting together, as typed into the field so far.
    ime_typed: String,
    popups: PopupQueue,
    /// Popups that wait until the island can show them.
    waiting: Vec<PopupKind>,
    audio: Option<AudioWatch>,
    bluetooth: Option<BluetoothWatch>,
    /// Wi-Fi networks joined and left, while their popup is on.
    wifi: Option<WifiWatch>,
    /// Holds the volume keys so only the notch shows the volume popup.
    volume_keys: Option<VolumeKeys>,
    /// Opened from elsewhere: give the pointer until this tick (ms) to arrive.
    hold: Option<Hold>,
    course: Course,
    /// How often the pointer is looked at now (ms).
    looks: u32,
    /// Where the island that is closing still was, and until when it can be
    /// caught there.
    closing: Option<(RectI, u64)>,
    /// Which tab was open when, for clicks that are heard late.
    turns: Turns<PanelId>,
    brightness: Option<windows::Win32::System::Power::HPOWERNOTIFY>,
    /// The first brightness broadcast after registering is the current value.
    brightness_primed: bool,
    caps_registered: bool,
    hotkeys: Hotkeys,
    refused: Refused,
    preview: Option<Preview>,
    picker: Option<Picker>,
    /// The screenshot waiting for the island to close is of the whole screen.
    shot_for: tools::Take,
    memory: crate::taskmgr::memory::MemoryWatch,
    /// The wallpaper section a new picture comes from every day.
    daily_from: Option<crate::wallpaper::sources::Section>,
    /// The calendar was opened for want of music, not picked.
    stood_in: bool,
    tray: Tray,
    taskbar_created: u32,
    /// Single-instance mutex; released early on Restart.
    mutex: HANDLE,
}

/// Corner radius (px), whether the top is flush with the screen edge, and
/// shoulder width (px) for a state.
/// Whether an event that changed the panels needs the island redrawn. The slim
/// line only shows the music colour, so it redraws just when that changes.
fn needs_redraw(size: SizeClass, changed: bool, before: Option<crate::config::Rgba>, after: Option<crate::config::Rgba>) -> bool {
    changed && (size != SizeClass::Slim || before != after)
}

fn shape_of(island: &crate::config::IslandCfg, size: SizeClass, scale: f32) -> (f32, Option<crate::render::shoulder::Edge>, f32) {
    let hang = island.shape == crate::config::Shape::Hanging || size == SizeClass::Slim;
    let edge = hang.then_some(crate::render::shoulder::Edge::Top);
    // On a whole pixel: the pieces meet there without a seam.
    (corner_radius(island, size, scale), edge, (crate::layout::shoulder_dip(island, size) * scale).round())
}

/// Whether the island brings its window in front of other topmost windows
/// at `size`: open or with a popup, a top bar shown since (a dock sliding
/// out, Windows' taskbar) would cover it, but never over a game.
fn comes_to_front(size: SizeClass, game_holds_screen: bool) -> bool {
    !game_holds_screen && (size == SizeClass::Expanded || size.is_popup())
}

/// What fills the closed island between the cover and the bars while
/// something plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveMiddle {
    Title,
    Clock,
    Empty,
}

/// Whether the time stands between the cover and the bars: when chosen, and
/// always on the Dynamic Island.
fn pill_clock(cfg: &crate::config::Config) -> bool {
    cfg.music.clock || cfg.island.shape == crate::config::Shape::Floating
}

/// The wider island shows the song; the narrow one the time, if chosen.
fn live_middle(size: SizeClass, clock: bool) -> LiveMiddle {
    match (size, clock) {
        (SizeClass::Music, _) => LiveMiddle::Title,
        (_, true) => LiveMiddle::Clock,
        (_, false) => LiveMiddle::Empty,
    }
}

/// Between the cover and the moving bars: where the song's title goes.
fn live_title_area(full: RectF) -> RectF {
    const GAP: f32 = 9.0;
    let x = full.x + LIVE_PAD + LIVE_ART + GAP;
    let end = full.x + full.w - LIVE_PAD - 4.0 - LIVE_BARS_W - GAP;
    RectF { x, w: (end - x).max(0.0), ..full }
}

/// The closed island with a song's title: the cover, the words, and the ring.
fn song_places(full: RectF) -> (RectF, RectF, RectF) {
    let square = |x: f32, s: f32| RectF { x, y: full.y + (full.h - s) / 2.0, w: s, h: s };
    let cover = square(full.x + (full.h - SONG_ART) / 2.0 + 1.0, SONG_ART);
    let ring = square(full.x + full.w - (full.h - RING) / 2.0 - 1.0 - RING, RING);
    let x = cover.x + cover.w + 10.0;
    (cover, RectF { x, w: (ring.x - 10.0 - x).max(0.0), ..full }, ring)
}

/// The subtitle line on the wider closed music island: the active lyric when
/// available, otherwise the artist.
fn live_subtitle(l: &crate::panels::Live) -> &str {
    l.lyric.as_deref().filter(|s| !s.is_empty()).unwrap_or(&l.artist)
}

/// One-shot wait (ms) until the closed island's next lyric line, or until its
/// ring has moved, only while
/// closed in `SizeClass::Music`, visible, not paused, and playing.
fn closed_lyric_delay(size: SizeClass, paused: bool, presence: Presence, live: Option<&crate::panels::Live>) -> Option<u32> {
    if size != SizeClass::Music || paused || presence == Presence::Hidden {
        return None;
    }
    let l = live.filter(|l| l.playing)?;
    // The ring moves too.
    l.next_lyric_ms.into_iter().chain(l.played.map(|(_, ms)| ms)).min()
}

/// The song's title over its artist (or current synced lyric), each cut short with "…".
fn draw_live_title(p: &mut Painter, area: RectF, l: &crate::panels::Live, theme: &crate::config::Theme) {
    let mid = area.y + area.h / 2.0;
    let title = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = live_subtitle(l);
    if sub.is_empty() {
        p.text(&l.title, RectF { y: mid - 8.0, h: 16.0, ..area }, &title);
        return;
    }
    p.text(&l.title, RectF { y: mid - 15.0, h: 15.0, ..area }, &title);
    let artist = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
    p.text(sub, RectF { y: mid, h: 14.0, ..area }, &artist);
}

/// The unread count on the closed island: small, in the accent colour.
const STRIP_BADGE_H: f32 = 13.0;
const STRIP_BADGE_TEXT: f32 = 8.5;
/// Dark text on the accent, as on the island's accent buttons.
const STRIP_BADGE_INK: crate::config::Rgba = crate::config::Rgba(0x10, 0x10, 0x12, 0xFF);

/// A badge whose text is `text_w` wide, from `x`, centred on the line at `mid`.
fn strip_badge_rect(x: f32, mid: f32, text_w: f32) -> RectF {
    let w = (text_w + 6.0).max(STRIP_BADGE_H);
    RectF { x, y: mid - STRIP_BADGE_H / 2.0, w, h: STRIP_BADGE_H }
}

fn strip_badge_style() -> TextStyle {
    TextStyle { size: STRIP_BADGE_TEXT, weight: 600, color: STRIP_BADGE_INK, align: Align::Center, ..TextStyle::default() }
}

/// How wide an indicator is drawn: `glyph_w` for a glyph, else its badge.
fn indicator_width(p: &mut Painter, ind: &crate::panels::StripIndicator, glyph_w: f32) -> f32 {
    match &ind.badge {
        Some(n) => strip_badge_rect(0.0, 0.0, p.text_width(n, &strip_badge_style()).ceil()).w,
        None => glyph_w,
    }
}

/// An indicator in `slot`: its glyph at `size`, or its count as a badge.
fn draw_indicator(p: &mut Painter, ind: &crate::panels::StripIndicator, slot: RectF, size: f32, accent: crate::config::Rgba) {
    match &ind.badge {
        Some(n) => {
            let st = strip_badge_style();
            let r = strip_badge_rect(slot.x, slot.y + slot.h / 2.0, p.text_width(n, &st).ceil());
            p.round_rect(r, STRIP_BADGE_H / 2.0, accent);
            p.text(n, r, &st);
        }
        None => p.icon(ind.glyph, slot, size, ind.color),
    }
}

/// How full each lens of the glasses is, and in what colour.
pub type Lenses = [(f32, Rgba); 2];

/// Memory or the battery in a lens when it wants looking after.
const LENS_WARNS: Rgba = Rgba(0xFF, 0x5A, 0x4A, 0xD8);

/// The lenses as gauges: memory in use (0 to 1), and the battery's percent.
fn gauges(memory: f32, battery: Option<u8>, accent: Rgba) -> Lenses {
    let calm = Rgba(accent.0, accent.1, accent.2, 0xB0);
    let colour = |warns: bool| if warns { LENS_WARNS } else { calm };
    [(memory, colour(memory >= 0.93)), battery.map_or((0.0, calm), |b| (f32::from(b) / 100.0, colour(b <= 20)))]
}

/// What the lenses show now: a focus session, or the gauges if they are on.
fn lenses(on: bool, accent: Rgba) -> Lenses {
    let calm = Rgba(accent.0, accent.1, accent.2, 0xB0);
    if let Some([left, right]) = crate::focus::lenses() {
        return [(left, calm), (right, calm)];
    }
    if !on {
        return [(0.0, calm); 2];
    }
    let (used, total) = crate::taskmgr::sys::memory();
    gauges(used as f32 / total.max(1) as f32, crate::controls::system::battery().map(|b| b.0), accent)
}

/// What a focus session has left, for beside the glasses or the time.
fn focus_text() -> Option<String> {
    crate::focus::minutes_left().map(|m| format!("{m} {}", tr("min")))
}

/// The closed island with nothing going on: the glasses in the middle, the
/// time beside them if asked for (`clock`), what is left of a running timer beside them, and a mark for unread
/// notifications. Returns where the glasses are.
pub fn draw_logo(p: &mut Painter, area: RectF, theme: &crate::config::Theme, lenses: Lenses, dot: Option<crate::panels::StripIndicator>, countdown: Option<String>, clock: Option<Face>, scale: f32) -> RectF {
    let st = TextStyle { size: IDLE_TEXT * scale, weight: 600, color: theme.accent, ..TextStyle::default() };
    let size = FACE_TEXT * scale;
    let gap = if clock.is_some() { 11.0 } else { 7.0 } * scale;
    // A timer that runs stands where the time would.
    let clock = clock.filter(|_| countdown.is_none());
    let time = match clock {
        Some(face) => Some(clock::clock_text().0).map(|t| (face.width(p, &t, size), t)),
        None => countdown.map(|t| (p.text_width(&t, &st).ceil() + 1.0, t)),
    };
    let mark = dot.as_ref().map(|d| indicator_width(p, d, 12.0 * scale));
    let beside = time.as_ref().map_or(0.0, |(w, _)| w + gap) + mark.map_or(0.0, |w| w + gap);
    // Smaller only when it is crowded.
    let w = (LOGO_W * scale).min(area.w - beside - 2.0 * IDLE_PAD).max(20.0);
    let h = w * 0.4;
    let mut x = area.x + (area.w - w - beside) / 2.0;
    let glasses = RectF { x, y: area.y + (area.h - h) / 2.0, w, h };
    p.glasses_filled(glasses, theme.accent, theme.text, lenses);
    x += w + gap;
    if let Some((w, t)) = time {
        let r = RectF { x, w, ..area };
        match clock {
            Some(face) => face.draw(p, &t, r, size, theme),
            None => p.text(&t, r, &st),
        }
        x += w + gap;
    }
    if let (Some(d), Some(w)) = (dot, mark) {
        draw_indicator(p, &d, RectF { x, w, ..area }, 9.0 * scale, theme.accent);
    }
    glasses
}

/// The closed island with nothing going on: the time, the day (or what is
/// left of a running timer), and a dot for unread notifications.
pub fn draw_idle(p: &mut Painter, area: RectF, theme: &crate::config::Theme, date: ClockDate, face: Face, dot: Option<crate::panels::StripIndicator>, countdown: Option<String>, scale: f32) {
    let time = clock::clock_text().0;
    let soft_color = if countdown.is_some() { theme.accent } else { theme.subtext };
    let day = countdown.unwrap_or_else(|| clock::day_text(date));
    let base_text = IDLE_TEXT * scale;
    let base_gap = IDLE_GAP * scale;
    let base_pad = IDLE_PAD * scale;
    let face_text = FACE_TEXT * scale;
    let soft = TextStyle { size: base_text, color: soft_color, ..TextStyle::default() };
    let mark = match &dot {
        Some(d) => indicator_width(p, d, 12.0 * scale) + 2.0,
        None => 0.0,
    };
    let width = |p: &mut Painter, s: &str, st: &TextStyle| p.text_width(s, st).ceil() + 1.0;
    let (tw, dw) = (face.width(p, &time, face_text), if day.is_empty() { 0.0 } else { width(p, &day, &soft) });
    // Longer words in some languages: smaller, then without the day.
    let (k, show_day) = idle_fit_scaled(area.w, tw, dw, mark, base_gap, base_pad);
    let (face_text, soft) = (face_text * k, TextStyle { size: base_text * k, ..soft });
    let tw = face.width(p, &time, face_text);
    if !show_day {
        let x = area.x + ((area.w - tw - mark) / 2.0).max(base_pad);
        face.draw(p, &time, RectF { x, w: tw, ..area }, face_text, theme);
        if let Some(d) = dot {
            draw_indicator(p, &d, RectF { x: x + tw + 2.0, w: mark - 2.0, ..area }, 9.0 * scale, theme.accent);
        }
        return;
    }
    // Two lenses: the time in one, the day in the other, a bridge between.
    let dw = width(p, &day, &soft);
    let spare = ((area.w - tw - base_gap * k - dw - mark) / 4.0).max(0.0);
    let mid = area.x + 2.0 * spare + tw + base_gap * k / 2.0;
    face.draw(p, &time, RectF { x: area.x + spare, w: tw, ..area }, face_text, theme);
    p.block(RectF { x: mid - 4.0 * scale, y: area.y + area.h / 2.0 - 1.0, w: 8.0 * scale, h: 2.0 }, theme.accent);
    let x = area.x + area.w - spare - mark - dw;
    p.text(&day, RectF { x, w: dw, ..area }, &soft);
    if let Some(d) = dot {
        draw_indicator(p, &d, RectF { x: x + dw + 2.0, w: mark - 2.0, ..area }, 9.0 * scale, theme.accent);
    }
}

/// How the closed clock fits in `w`: the text's scale, and whether the day
/// still shows. `tw` and `dw` are the time's and day's widths at full size.
fn idle_fit(w: f32, tw: f32, dw: f32, mark: f32) -> (f32, bool) {
    idle_fit_scaled(w, tw, dw, mark, IDLE_GAP, IDLE_PAD)
}

fn idle_fit_scaled(w: f32, tw: f32, dw: f32, mark: f32, gap: f32, pad: f32) -> (f32, bool) {
    let room = w - 2.0 * pad;
    // Only the time is wanted.
    if dw <= 0.0 {
        return ((room / (tw + mark)).min(1.0), false);
    }
    let all = tw + gap + dw + mark;
    if all <= room {
        return (1.0, true);
    }
    let k = room / all;
    if k >= IDLE_MIN_SCALE {
        return (k, true);
    }
    ((room / (tw + mark)).min(1.0), false)
}

fn make_panel(id: PanelId, tx: &EventSender) -> Box<dyn Panel> {
    match id {
        PanelId::Music => Box::new(MusicPanel::new(tx.clone())),
        PanelId::Calendar => Box::new(crate::calendar::panel::CalendarPanel::new(tx)),
        PanelId::Todo => Box::new(crate::todo::panel::TodoPanel::new()),
        PanelId::Notes => Box::new(crate::notes::panel::NotesPanel::new()),
        PanelId::Shelf => Box::new(crate::shelf::panel::ShelfPanel::new()),
        PanelId::ScreenTime => Box::new(crate::screentime::panel::TimePanel::new()),
        PanelId::Widgets => Box::new(crate::widgets::panel::WidgetsPanel::new()),
        PanelId::Wallpapers => Box::new(crate::wallpaper::panel::WallPanel::new()),
        PanelId::Search => Box::new(crate::search::panel::SearchPanel::new()),
        PanelId::Tools => Box::new(tools::panel::ToolsPanel::new()),
        PanelId::TaskMgr => Box::new(crate::taskmgr::panel::TaskPanel::started(tx)),
        PanelId::Clipboard => Box::new(crate::clipboard::panel::ClipPanel::new()),
        PanelId::Notifications => Box::new(crate::notifications::panel::NotifPanel::new(tx)),
        PanelId::Controls => Box::new(crate::controls::panel::ControlsPanel::new()),
    }
}

/// The tab the island opens on: a notification's own while one shows.
fn tab_on_open(popup: Option<&PopupKind>, ids: &[PanelId], active: usize) -> usize {
    match popup {
        Some(PopupKind::Notification { .. }) => ids.iter().position(|i| *i == PanelId::Notifications).unwrap_or(active),
        _ => active,
    }
}

/// The app (its id and name) a click on `popup` opens: a notification's,
/// when known.
fn app_of_popup(popup: Option<&PopupKind>) -> Option<(&str, &str)> {
    match popup {
        Some(PopupKind::Notification { aumid, app, .. }) if !aumid.is_empty() => Some((aumid, app)),
        _ => None,
    }
}

/// The popup does something when it is clicked.
fn takes_clicks(popup: Option<&PopupKind>) -> bool {
    app_of_popup(popup).is_some() || matches!(popup, Some(PopupKind::Did { undo, .. }) if !undo.is_empty())
}

fn panel_ids(cfg: &Config) -> Vec<PanelId> {
    // The dock's battery opens Windows' quick settings instead.
    let windows_quick = cfg.taskbar.enabled && cfg.taskbar.battery == crate::config::BatteryOpens::Windows;
    let order: Vec<PanelId> = panel_order(&cfg.panels).into_iter().filter(|id| !(windows_quick && *id == PanelId::Controls)).collect();
    if order.is_empty() { vec![PanelId::Music] } else { order }
}

/// Whether the tray icon shows: the setting, or the dock is off. With the
/// dock off there is no other menu, so the icon is the way to Settings,
/// Pause, Restart and Quit. A preview dock counts as on: its menu is there.
/// Without it, a right-click on the island (or the dock) has its menu.
fn tray_visible(cfg: &Config) -> bool {
    cfg.general.show_tray_icon
}

/// Builds panels in config order, reusing existing ones (they keep their
/// state and background services).
fn arrange_panels(ids: &[PanelId], mut old: Vec<Box<dyn Panel>>, tx: &EventSender) -> Vec<Box<dyn Panel>> {
    ids.iter()
        .map(|id| match old.iter().position(|p| p.id() == *id) {
            Some(i) => old.swap_remove(i),
            None => make_panel(*id, tx),
        })
        .collect()
}

fn read_config_text() -> String {
    std::fs::read_to_string(config::config_path()).unwrap_or_default()
}

impl App {
    pub fn new(cfg: Config, tx: EventSender, rx: Receiver<AppEvent>, mutex: HANDLE) -> Result<Self> {
        let hwnd = tx.hwnd();
        let dev = RenderDevice::new()?;
        let mut visual = IslandVisual::new(&dev, hwnd)?;
        visual.content_from_island();
        visual.set_theme(cfg.active_theme())?;
        let monitor = choose_monitor(&cfg).unwrap_or(MonitorInfo {
            id: String::new(),
            rect: RectI { left: 0, top: 0, right: 1920, bottom: 1080 },
            scale: 1.0,
            primary: true,
        });
        let tray = Tray::add(hwnd, tray_visible(&cfg));
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        crate::calendar::feeds::set_notes(cfg.calendar.notes);
        crate::music::session::follow(&cfg.music.player, &cfg.music.hidden);
        let panels = arrange_panels(&panel_ids(&cfg), Vec::new(), &tx);
        config::watch::spawn(config::data_dir(), tx.clone());
        crate::render::lost::tell(hwnd);
        let mut app = App {
            started: std::time::Instant::now(),
            gpu_lost: false,
            cfg: ConfigHolder { current: cfg },
            config_text: read_config_text(),
            tx,
            rx,
            dev,
            visual,
            tinted: None,
            solid_now: false,
            glass: crate::render::glass_on(),
            text: TextCache::default(),
            monitor,
            monitor_count: monitors::enumerate().len(),
            size: SizeClass::Collapsed,
            presence: Presence::Normal,
            dwell: HoverDwell::default(),
            window_rect: RectI::default(),
            target_rect: RectI::default(),
            shape_animations: 0,
            content_due: false,
            glint: None,
            quick_looks: 0,
            shrinking: false,
            area: RectI::default(),
            reserved: None,
            paused: false,
            polling: false,
            near: false,
            tracking_leave: false,
            collapse_pending: false,
            panels,
            active: 0,
            hits: Vec::new(),
            hover: Default::default(),
            glide: Default::default(),
            frames: None,
            last_frame: None,
            glide_drawn: 0.0,
            scroll: None,
            bar_drag: None,
            bar_shown: None,
            bar_woke: 0,
            dragging: None,
            charge_stop: Default::default(),
            phones_at: None,
            plugged: None,
            power_looks: 0,
            carrying: false,
            takes_drop: false,
            recheck_looks: 0,
            tab_drag: None,
            press: None,
            tab_wheel: TabWheel::default(),
            win_a: None,
            swipe: Default::default(),
            tab_slide: TabSlide::default(),
            page_area: RectF::default(),
            touch: None,
            pressed_in: false,
            half_char: None,
            ime_typed: String::new(),
            popups: PopupQueue::default(),
            waiting: Vec::new(),
            audio: None,
            bluetooth: None,
            wifi: None,
            volume_keys: None,
            hold: None,
            course: Course::default(),
            looks: LOOK_FAR_MS,
            closing: None,
            turns: Turns::default(),
            brightness: None,
            brightness_primed: false,
            caps_registered: false,
            hotkeys: Hotkeys::default(),
            refused: Refused::default(),
            preview: None,
            picker: None,
            shot_for: tools::Take::default(),
            memory: Default::default(),
            daily_from: None,
            stood_in: false,
            tray,
            taskbar_created,
            mutex,
        };
        app.resize_content()?;
        taskbar::sync(&app.cfg.current, &app.dev, &app.tx);
        crate::lineup::sync(&app.cfg.current, &app.dev);
        // Adjust and the dock's quick settings open filled in.
        if app.cfg.current.taskbar.enabled || app.panels.iter().any(|p| p.id() == PanelId::Controls) {
            crate::controls::lanes::Shared::global().first_look_later(&app.tx);
        }
        unsafe {
            SetTimer(Some(app.hwnd()), TIMER_READY, READY_MS, None);
        }
        app.update_foreground_watch();
        app.presence = app.compute_presence();
        app.place(app.rest_size(), false)?;
        app.redraw();
        app.apply_visibility();
        app.update_sources();
        crate::controls::system::tell_saver(app.hwnd());
        popup::osd::watch();
        app.tell_tabs();
        crate::shelf::drop::accept(hwnd, app.tx.clone());
        let power = app.charge_stop.read();
        app.plugged = power.as_ref().map(|p| p.plugged);
        habits::load(crate::config::data_dir().join("habits.json"), app.tx.clone());
        if let Some(p) = &power {
            habits::on_battery(p.percent);
        }
        app.update_sources();
        if let Err(e) = crate::clipboard::watch::listen(hwnd) {
            log::debug(&format!("clipboard listener failed: {e}"));
        }
        app.apply_autostart();
        app.look_at_wallpaper(false);
        match update::finish() {
            Some(Finished::New) => app.note(GLYPH_UPDATE, tr("Updated"), &trf("This is Browline {}", &[&env!("CARGO_PKG_VERSION")])),
            Some(Finished::Not) => app.push_popup(PopupKind::Error(tr("The update couldn't be put in place. Nothing has changed.").into())),
            None => {}
        }
        Ok(app)
    }

    /// Starts/stops popup sources to match `popups.*` flags.
    fn update_sources(&mut self) {
        let p = self.cfg.current.popups.clone();
        let hwnd = self.hwnd();
        let t = &self.cfg.current.taskbar;
        if p.volume || p.mic || (t.enabled && t.mic) {
            if self.audio.is_none() {
                self.audio = AudioWatch::new(self.tx.clone())
                    .inspect_err(|e| log::debug(&format!("audio watch failed: {e}")))
                    .ok();
            }
        } else {
            self.audio = None;
        }
        if p.caps_lock != self.caps_registered {
            if p.caps_lock {
                self.caps_registered = sources::register_caps_lock(hwnd).is_ok();
            } else {
                sources::unregister_caps_lock();
                self.caps_registered = false;
            }
        }
        if p.brightness && self.brightness.is_none() {
            self.brightness_primed = false;
            self.brightness = sources::register_brightness(hwnd);
        } else if !p.brightness {
            if let Some(h) = self.brightness.take() {
                sources::unregister_brightness(h);
            }
        }
        let ring = self.cfg.current.taskbar.enabled && self.cfg.current.taskbar.devices;
        if p.bluetooth || p.bluetooth_gone || ring || habits::wants_headphones() {
            if self.bluetooth.is_none() {
                self.bluetooth = BluetoothWatch::new(self.tx.clone())
                    .inspect_err(|e| log::debug(&format!("bluetooth watch failed: {e}")))
                    .ok();
            }
        } else {
            self.bluetooth = None;
        }
        if p.wifi {
            if self.wifi.is_none() {
                self.wifi = WifiWatch::new(self.tx.clone()).inspect_err(|e| log::debug(&format!("wifi watch failed: {e}"))).ok();
            }
        } else {
            self.wifi = None;
        }
        if p.volume {
            if self.volume_keys.is_none() {
                self.volume_keys = VolumeKeys::start().inspect_err(|e| log::debug(e)).ok();
            }
        } else {
            self.volume_keys = None;
        }
        self.update_volume_keys();
        self.update_daily();
        crate::usage::ask::sync(self.cfg.current.island.claude_usage, &self.tx);
        self.rest_later();
        update::sync(self.cfg.current.general.updates, &self.tx);
        self.keep_watch();
        self.update_hotkeys();
        if !self.cfg.current.preview.enabled {
            self.preview = None;
        } else if self.preview.is_none() {
            self.preview = Some(Preview::start(self.tx.clone(), TIMER_PREVIEW));
        }
    }

    /// The timer for what is looked at now and then, only while there is any.
    fn keep_watch(&self) {
        let waits = self.cfg.current.general.updates && matches!(update::status(), Status::Ready(_));
        crate::taskmgr::heat::set_says(self.cfg.current.popups.heat);
        unsafe {
            if self.cfg.current.popups.memory || waits {
                SetTimer(Some(self.hwnd()), TIMER_KEEP, KEEP_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_KEEP);
            }
        }
    }

    fn on_keep(&mut self) {
        if self.cfg.current.popups.memory {
            self.memory.look(Self::now_ms(), &self.tx);
        }
        // Nothing the user has open or running is lost to an update.
        let busy = self.size == SizeClass::Expanded
            || self.picker.is_some()
            || crate::settings::window::is_open()
            || self.presence == Presence::Hidden
            || self.presence == Presence::FullscreenClock
            || crate::focus::lenses().is_some()
            || self.panels.iter().any(|p| p.countdown().is_some() || p.live().is_some());
        if self.cfg.current.general.updates && !busy && update::may_install(crate::screentime::watch::idle_ms()) {
            self.install_update();
        }
    }

    /// The setup takes over, and starts the new version.
    fn install_update(&mut self) {
        match update::install() {
            Ok(()) => self.quit(),
            Err(e) => self.push_popup(PopupKind::Error(e)),
        }
    }

    fn on_update(&mut self, s: Status) {
        let version = match &s {
            Status::Ready(o) => o.version.clone(),
            _ => String::new(),
        };
        if update::note(s) {
            self.note(GLYPH_UPDATE, tr("Update ready"), &trf("{}: open the island and click Update", &[&version]));
        }
        self.keep_watch();
        crate::settings::window::refresh();
        self.redraw();
    }

    /// Asks Windows for the keys in the settings.
    fn update_hotkeys(&mut self) {
        let hwnd = self.hwnd();
        let mut refused = Vec::new();
        for job in JOBS {
            let has = |id| self.panels.iter().any(|p| p.id() == id);
            let key = match job {
                Job::Search if has(PanelId::Search) => self.cfg.current.search.key,
                Job::Screenshot if has(PanelId::Tools) => self.cfg.current.screenshots.key,
                Job::ToggleIsland => self.cfg.current.island.key,
                _ => Default::default(),
            };
            if !self.hotkeys.set(hwnd, job, key) {
                refused.push(key);
            }
        }
        for key in self.refused.note(&refused) {
            self.push_popup(PopupKind::Error(trf("{} is taken by another app. Pick other keys in Settings.", &[&key])));
        }
        unsafe {
            match self.refused.wait() {
                Some(ms) => {
                    SetTimer(Some(hwnd), TIMER_KEYS, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(hwnd), TIMER_KEYS);
                }
            }
        }
    }

    fn toggle_island(&mut self) {
        match toggle_action(self.size == SizeClass::Expanded, self.paused) {
            ToggleDecision::Collapse => self.collapse(),
            ToggleDecision::Expand if self.presence != Presence::Hidden => {
                self.open_from_closed();
                if self.size == SizeClass::Expanded {
                    self.hold = Some(Hold::by_key(Self::now_ms()));
                }
            }
            ToggleDecision::Expand | ToggleDecision::Ignore => {}
        }
    }

    /// The search key: opens the Search tab ready to type, or closes it.
    fn toggle_search(&mut self) {
        let Some(idx) = self.panels.iter().position(|p| p.id() == PanelId::Search) else { return };
        if self.size == SizeClass::Expanded && self.active == idx && self.panels[idx].holds_open() {
            self.collapse();
            return;
        }
        if self.show_tab(PanelId::Search) {
            self.panel_action(&Action::Search(SearchAction::Focus));
        }
    }

    /// The tab the open island shows.
    fn open_tab(&self) -> Option<PanelId> {
        (self.size == SizeClass::Expanded).then(|| self.panels[self.active].id())
    }

    /// A click on a dock's button for tab `id`: opens the notch on it, or
    /// closes it when it was open as the button was pressed. Whether it is
    /// open now.
    fn turn_to(&mut self, id: PanelId, c: Click) -> bool {
        self.turn(id, c, crate::ui::press::double_click_ms())
    }

    /// The same, with presses closer together than `double` counted as one.
    fn turn(&mut self, id: PanelId, c: Click, double: u64) -> bool {
        let (began, late) = (std::time::Instant::now(), Self::now_ms().saturating_sub(c.at));
        let open = self.open_tab();
        let want = self.turns.wants_open(id, open, c.at, double);
        self.turns.acted(id, c.at, want);
        match (want, open == Some(id)) {
            (true, false) if !self.show_tab(id) => return false,
            (false, true) => self.collapse(),
            _ => {}
        }
        if want && !self.panels[self.active].holds_open() {
            // The pointer is down at the dock.
            self.hold = Some(Hold::by_button(c.from, Self::now_ms()));
        }
        self.visual.when_committed(move || {
            log::debug(&format!("click on {id:?}: heard {late} ms after the press, on its way to the screen {:.1} ms later", began.elapsed().as_secs_f64() * 1000.0));
        });
        want
    }

    /// The dock's search button: the Search tab, ready to type; Windows' own
    /// search when the notch can't show its own.
    fn open_search(&mut self, c: Click) {
        let can = self.panels.iter().any(|p| p.id() == PanelId::Search) && allows_island_action(self.paused, self.presence);
        if !can {
            taskbar::winwatch::open_search();
        } else if self.turn_to(PanelId::Search, c) {
            self.panel_action(&Action::Search(SearchAction::Focus));
        }
    }

    /// The dock's processor and memory: the Watch tab, or Windows' Task
    /// Manager when the notch can't show it.
    fn open_watch(&mut self, c: Click) {
        if self.panels.iter().any(|p| p.id() == PanelId::TaskMgr) && allows_island_action(self.paused, self.presence) {
            self.turn_to(PanelId::TaskMgr, c);
        } else {
            crate::controls::system::open("taskmgr.exe");
        }
    }

    /// The screenshot key, or the Tools tab once the island has closed.
    fn take_shot(&mut self, what: tools::Take) {
        self.shot_for = what;
        let whole = what == tools::Take::Screen;
        // Pressed again: never mind.
        if self.picker.take().is_some() {
            return;
        }
        let at = if whole { self.monitor.rect } else { capture::whole() };
        let grabbed = capture::grab(at).and_then(|shot| {
            if whole {
                capture::save(shot, self.tx.clone());
            } else {
                self.picker = Some(Picker::open(shot, self.hwnd(), &self.dev, &self.text, self.cfg.current.active_theme())?);
            }
            Ok(())
        });
        if let Err(e) = grabbed {
            log::debug(&format!("screenshot failed: {e}"));
            self.note(tools::panel::GLYPH_TROUBLE, tr("No screenshot"), tr("Windows didn't allow it just now"));
        }
    }

    fn on_picker(&mut self, s: picker::Signal, lparam: LPARAM) {
        let Some(p) = &mut self.picker else { return };
        let Some(end) = p.on_signal(s, lparam, &self.dev, &self.text, self.cfg.current.active_theme()) else { return };
        self.picker = None;
        if let Picked::Part(shot) = end {
            match self.shot_for {
                tools::Take::Text => tools::ocr::read(shot, self.tx.clone()),
                _ => capture::save(shot, self.tx.clone()),
            }
        }
    }

    fn note(&mut self, glyph: char, title: &str, detail: &str) {
        self.push_popup(PopupKind::Note { glyph, title: title.into(), detail: detail.into() });
    }

    /// The battery's state changed: whether the charger went in or out.
    fn on_power(&mut self) {
        let Some(p) = self.charge_stop.read() else { return };
        self.on_habits(habits::on_battery(p.percent));
        let before = self.plugged.replace(p.plugged);
        if before.is_some_and(|b| b != p.plugged) {
            self.on_habits(habits::on_plug(p.plugged));
        }
        if before.is_none_or(|b| b == p.plugged) || !self.cfg.current.popups.power {
            return;
        }
        self.push_popup(PopupKind::Power(p));
        self.power_looks = 0;
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_POWER, POWER_MS, None);
        }
    }

    /// Something typed into Find.
    fn on_do(&mut self, what: Do) {
        match &what {
            Do::Focus(m) => crate::focus::start(*m, self.tx.clone()),
            Do::StopFocus => crate::focus::stop(),
            Do::Task(text) => {
                self.route_to_panels(&AppEvent::Do(what.clone()));
                self.note(GLYPH_DONE, tr("Task added"), text);
            }
            Do::Note(text) => {
                self.route_to_panels(&AppEvent::Do(what.clone()));
                self.note(GLYPH_DONE, tr("Note written"), text);
            }
            Do::Ask(address) => crate::controls::system::open(address),
            Do::Shot(take) => self.on_event(AppEvent::Screenshot(*take)),
            Do::Lock => {
                if let Err(e) = unsafe { LockWorkStation() } {
                    log::debug(&format!("locking the PC failed: {e}"));
                }
            }
            Do::Jobs(all) => crate::jobs::run::go(all.clone(), None, false, self.tx.clone()),
            Do::Maybe(j) => crate::jobs::run::go(vec![j.clone()], None, false, self.tx.clone()),
            Do::Habit(when, all) => {
                if habits::add(*when, all.clone()) {
                    self.update_sources();
                    self.note(when.glyph(), &when.say(), &crate::jobs::say(all));
                    crate::settings::window::refresh();
                } else {
                    self.note(tools::panel::GLYPH_TROUBLE, tr("Too many habits"), tr("Remove one in Settings first"));
                }
            }
            Do::Told => {}
        }
        self.redraw();
    }

    /// Something happened that habits wait for.
    fn on_habits(&mut self, due: Vec<habits::Habit>) {
        for h in due {
            crate::jobs::run::go(h.jobs, Some(h.when.say()), false, self.tx.clone());
        }
    }

    /// Jobs are done: a habit always says so, a typed one when there is
    /// something to take back or it didn't work.
    fn on_did(&mut self, did: crate::jobs::run::Did) {
        if !did.failed.is_empty() {
            self.note(tools::panel::GLYPH_TROUBLE, tr("That didn't work"), &crate::jobs::say(&did.failed));
        }
        let quiet = did.habit.is_none() && did.undo.is_empty() && !did.done.iter().any(|j| matches!(j, Small::Timer(_) | Small::Remind { .. }));
        let Some(first) = did.done.first().filter(|_| !quiet) else { return };
        let said = crate::jobs::say(&did.done);
        let undo = if did.back { Vec::new() } else { did.undo };
        let click = if undo.is_empty() { None } else { Some(tr("Click to undo")) };
        let (title, detail) = match (did.habit, click) {
            (Some(h), Some(c)) => (h, format!("{said}. {c}")),
            (Some(h), None) => (h, said),
            (None, c) => (said, c.unwrap_or(tr("Done")).to_string()),
        };
        self.push_popup(PopupKind::Did { glyph: first.glyph(), title, detail, undo });
    }

    /// A job that the island's own parts do.
    fn on_job(&mut self, j: &Small) {
        let music = |a| AppEvent::MusicButton(a);
        match j {
            Small::Timer(_) | Small::Remind { .. } => self.route_to_panels(&AppEvent::Job(j.clone())),
            Small::PlayPause => self.on_event(music(crate::music::MusicAction::PlayPause)),
            Small::Next => self.on_event(music(crate::music::MusicAction::Next)),
            Small::Previous => self.on_event(music(crate::music::MusicAction::Prev)),
            Small::Shot => self.on_event(AppEvent::Screenshot(tools::Take::Screen)),
            _ => {}
        }
    }

    /// News for the Tools tab: what the island itself does about it.
    fn on_tool(&mut self, n: &News) {
        match n {
            News::DragIn => {
                self.show_tab(PanelId::Tools);
            }
            News::Files(_) => {
                if self.show_tab(PanelId::Tools) {
                    self.hold = Some(Hold::by_key(Self::now_ms()));
                }
            }
            News::Shot(Ok(s)) => {
                use crate::clipboard::watch::{Payload, write};
                let copied = self.cfg.current.screenshots.copy
                    && write(self.hwnd(), Payload::Image { png: &s.png, dib: &s.dib }, false).inspect_err(|e| log::debug(&format!("screenshot copy failed: {e}"))).is_ok();
                self.push_popup(PopupKind::Shot { copied });
            }
            News::Shot(Err(e)) => {
                log::debug(&format!("screenshot not kept: {e}"));
                self.note(tools::panel::GLYPH_TROUBLE, tr("No screenshot"), tr("It couldn't be saved"));
            }
            News::Text(Ok(t)) if t.trim().is_empty() => self.note(tools::panel::GLYPH_TROUBLE, tr("No text found"), tr("Try a larger area, or zoom in first")),
            News::Text(Ok(t)) => {
                use crate::clipboard::watch::{Payload, write};
                match write(self.hwnd(), Payload::Text(t), false) {
                    Ok(()) => self.note(tools::panel::GLYPH_TEXT, tr("Text copied"), t.lines().next().unwrap_or_default()),
                    Err(e) => self.push_popup(PopupKind::Error(e.to_string())),
                }
            }
            News::Text(Err(e)) => {
                log::debug(&format!("no text read: {e}"));
                self.note(tools::panel::GLYPH_TROUBLE, tr("Text couldn't be read"), tr("Windows needs a language with text recognition"));
            }
            News::Shots(_) | News::Progress { .. } | News::Converted { .. } => {}
        }
    }

    /// Files dragged over the island: the shelf shows where to drop them.
    fn on_shelf(&mut self, n: &crate::shelf::News) {
        use crate::shelf::News;
        let (News::Over { x, y, .. } | News::Dropped { x, y, .. }) = n else { return };
        if !self.show_tab(PanelId::Shelf) {
            return;
        }
        if matches!(n, News::Dropped { .. }) {
            self.hold = Some(Hold::by_key(Self::now_ms()));
        }
        let s = self.monitor.scale;
        let (x, y) = ((x - self.target_rect.left) as f32 / s, (y - self.target_rect.top) as f32 / s);
        self.with_active(|p, _| p.on_hover(x, y));
    }

    /// Opens the island on a tab; false when it can't open now.
    fn show_tab(&mut self, id: PanelId) -> bool {
        if self.size == SizeClass::Expanded {
            self.select_tab(id);
        } else if let Some(idx) = self.panels.iter().position(|p| p.id() == id) {
            // Straight onto the tab (expanding opens it).
            self.active = idx;
            self.stood_in = false;
            self.expand();
        }
        self.size == SizeClass::Expanded && self.panels[self.active].id() == id
    }

    /// Looks for the picture of the day now and then while that is on.
    fn update_daily(&mut self) {
        let from = self.cfg.current.wallpapers.section();
        if from == self.daily_from {
            return;
        }
        self.daily_from = from;
        unsafe {
            if from.is_some() {
                SetTimer(Some(self.hwnd()), TIMER_DAILY, DAILY_MS, None);
                self.tx.send(AppEvent::DailyWallpaper);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_DAILY);
            }
        }
    }

    /// The volume keys are ours exactly while the notch would show their
    /// popup; otherwise Windows handles them and shows its own.
    fn update_volume_keys(&self) {
        let shows = self.cfg.current.popups.volume
            && allows_island_action(self.paused, self.presence)
            && self.size != SizeClass::Expanded;
        volume_keys::set_taking(shows && self.volume_keys.is_some());
    }

    fn now_ms() -> u64 {
        crate::ui::press::now()
    }

    /// Queues a popup and shows it unless the island is open, hidden or paused.
    fn push_popup(&mut self, k: PopupKind) {
        if !allows_island_action(self.paused, self.presence) || self.size == SizeClass::Expanded {
            if k.can_wait() {
                self.waiting.push(k);
            }
            return;
        }
        let dur = self.cfg.current.popups.duration_ms as u64;
        if k.doubles_windows() {
            popup::osd::keep_away(dur.max(OSD_AWAY_MS));
        }
        self.popups.push(k, Self::now_ms(), dur);
        self.show_current_popup();
    }

    /// The island can be seen again, closed: what has waited for that.
    fn show_waiting(&mut self) {
        for k in std::mem::take(&mut self.waiting) {
            self.push_popup(k);
        }
    }

    /// Shows the current popup (growing into popup size if needed) or, when
    /// none is left, returns to the closed island (or opens it if hovered).
    fn show_current_popup(&mut self) {
        let now = Self::now_ms();
        let showing = self.popups.current(now).map(PopupKind::size);
        let Some(size) = showing else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
            }
            if self.size.is_popup() {
                if opens_on_hover(self.cfg.current.island.open_on) && self.cursor_inside() {
                    self.expand();
                } else {
                    self.close_popup();
                }
            }
            return;
        };
        if self.size != size {
            self.drop_closed_content();
            let _ = self.visual.grow_content(false);
            let _ = self.visual.set_content_opacity(0.0);
            let _ = self.visual.set_bars(None);
            // A shrink (from the music's wider island) would show the popup at
            // its old place, on the left, until the shape settled.
            self.visual.snap_content_next_shape();
            if let Err(e) = self.place(size, true) {
                log::debug(&format!("popup place failed: {e}"));
                return;
            }
            self.redraw();
            let _ = self.visual.fade_content(1.0, motion::CONTENT_MS, motion::CONTENT_WAIT_MS);
        } else {
            // A notification can replace a passive popup of the same size.
            self.sync_closed_input(!self.shrinking);
            self.redraw();
        }
        if let Some(deadline) = self.popups.deadline() {
            let wait = deadline.saturating_sub(now).max(1) as u32;
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_POPUP, wait, None);
            }
        }
    }

    /// Back to the closed island from a popup.
    fn close_popup(&mut self) {
        self.go_to_rest(true);
    }

    fn hwnd(&self) -> HWND {
        self.tx.hwnd()
    }

    /// Whether something (music) is going on.
    fn is_live(&self) -> bool {
        self.panels.iter().any(|p| p.live().is_some())
    }

    /// The size the island takes while closed.
    fn rest_size(&self) -> SizeClass {
        let island = &self.cfg.current.island;
        let wide_music = island.music_title || (self.cfg.current.music.lyrics && self.cfg.current.music.closed_lyrics);
        rest_size(self.presence, self.is_live(), island.idle, island.music_line, wide_music)
    }

    /// Whether music started or ended while closed, for another size, or to
    /// be seen or not at the same one.
    fn rest_changed(&self) -> bool {
        let closed = self.size != SizeClass::Expanded && !self.size.is_popup();
        let rest = self.rest_size();
        let seen = !unseen(rest, self.is_live(), &self.cfg.current.island);
        closed && !self.paused && self.presence != Presence::Hidden && (self.size != rest || self.visual.is_seen() != seen)
    }

    /// The closed island takes its new size.
    fn refresh_rest(&mut self) {
        if !self.rest_changed() {
            return;
        }
        self.go_to_rest(true);
    }

    /// The island takes the size it has while closed, and what belongs on it
    /// comes with it: at once when it grows out of the line, else as soon as
    /// what was there has faded. It never waits for the shape to settle, which
    /// a spring does long after it looks still.
    fn go_to_rest(&mut self, animate: bool) {
        let bare = self.size == SizeClass::Slim || !self.visual.is_seen();
        let before = self.shape_animations;
        if !bare {
            let _ = self.visual.fade_content(0.0, motion::CONTENT_OUT_MS, 0);
        }
        let _ = self.visual.set_bars(None);
        if let Err(e) = self.place(self.rest_size(), animate) {
            log::debug(&format!("rest size failed: {e}"));
        }
        let moves = self.shape_animations != before;
        if let Err(e) = self.visual.grow_content(moves && bare) {
            log::debug(&format!("content growth failed: {e}"));
        }
        self.content_due = true;
        if bare || !moves {
            self.show_closed_content();
        } else {
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_CONTENT, motion::CONTENT_OUT_MS as u32, None);
            }
        }
    }

    /// Draws what belongs on the closed island and fades it in.
    fn show_closed_content(&mut self) {
        if !self.drop_closed_content() || self.size == SizeClass::Expanded {
            return;
        }
        if let Err(e) = self.visual.settle_content() {
            log::debug(&format!("content settle failed: {e}"));
        }
        self.redraw();
        let _ = self.visual.fade_content(1.0, motion::CONTENT_MS, 0);
        self.update_bars();
        let now = Self::now_ms();
        if self.size == SizeClass::Idle && self.shows_logo() && self.visual.is_seen() && glint::rested(self.glint, now) && glint::wanted() {
            self.glint = Some(now + u64::from(glint::WAIT_MS));
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_GLINT, glint::WAIT_MS, None);
            }
        }
    }

    /// One picture of the glint; the last one is the glasses without it.
    fn glint_frame(&mut self) {
        let shown = self.size == SizeClass::Idle && !self.content_due;
        let goes_on = shown && glint::at(self.glint, Self::now_ms().max(self.glint.unwrap_or(0))).is_some();
        unsafe {
            if goes_on {
                SetTimer(Some(self.hwnd()), TIMER_GLINT, glint::FRAME_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_GLINT);
            }
        }
        if shown {
            self.redraw();
        }
    }

    /// Something else is drawn now; whether anything was still to come.
    fn drop_closed_content(&mut self) -> bool {
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_CONTENT);
        }
        std::mem::take(&mut self.content_due)
    }

    /// The content surface is always expanded-size; the island clip reveals part of it.
    fn resize_content(&mut self) -> Result<()> {
        let (w, h) = island_size_dip(&self.cfg.current.island, SizeClass::Expanded);
        let s = self.monitor.scale;
        self.visual.resize_content(&self.dev, (w * s).ceil(), (h * s).ceil())
    }

    /// Moves/resizes the island to `size` on the current monitor.
    ///
    /// The window stays where it is (`frame_rect`, room for every size) and
    /// the island springs to its new size and place inside it. The window
    /// moves only for another monitor or island settings.
    pub fn place(&mut self, size: SizeClass, animate: bool) -> Result<()> {
        let island = &self.cfg.current.island;
        let scale = self.monitor.scale;
        let area = self.island_area();
        let target = island_rect(area, scale, island, size);
        let (radius, hang, shoulder) = shape_of(island, size, scale);
        let seen = !unseen(size, self.is_live(), island);
        let tsize = Vector2 { x: target.width() as f32, y: target.height() as f32 };
        let frame = frame_rect(area, scale, island);
        let moved = self.window_rect != frame;
        if moved {
            self.move_window(frame)?;
        } else if comes_to_front(size, crate::monitors::game_holds_screen()) || self.presence == Presence::FullscreenClock {
            self.come_to_front();
        }
        let offset = Vector2 { x: (target.left - frame.left) as f32, y: (target.top - frame.top) as f32 };
        let animate = animate && !moved && crate::ui::hover::animations_on();
        self.visual.set_shape(tsize, offset, radius, hang, shoulder, animate)?;
        if animate {
            self.shape_animations += 1;
        }
        self.visual.set_seen(seen, animate)?;
        self.visual.set_edge(self.edge_at(size))?;
        // Clipping to the smaller target would cut the spring short.
        self.shrinking = animate && size != SizeClass::Expanded
            && (self.shrinking || target.width() < self.target_rect.width() || target.height() < self.target_rect.height());
        self.size = size;
        self.target_rect = target;
        self.area = area;
        self.sync_closed_input(!self.shrinking);
        self.keep_room();
        self.update_volume_keys();
        Ok(())
    }

    /// The line round the island: not on the thin line, which has its own.
    fn edge_at(&self, size: SizeClass) -> Option<(crate::config::Rgba, f32)> {
        let theme = self.island_theme();
        let line = config::accent::edge(&theme)?;
        let wide = if theme.edge.is_some() { EDGE_FINE_DIP } else { EDGE_DIP };
        (size != SizeClass::Slim).then_some((line, wide * self.monitor.scale))
    }

    /// The screen less any bar along its top.
    fn island_area(&self) -> RectI {
        let screen = self.monitor.rect;
        let clear = (BAR_CLEAR_DIP * self.monitor.scale).round() as i32;
        crate::layout::island_space(screen, crate::monitors::work_area(screen), clear, self.cfg.current.island.reserve)
    }

    /// Has Windows keep the strip above the closed island free, or stop.
    fn keep_room(&mut self) {
        let island = &self.cfg.current.island;
        let want = island.reserve.then(|| crate::layout::reserved_strip(self.monitor.rect, self.monitor.scale, island));
        self.reserved = taskbar::appbar::apply(self.hwnd(), taskbar::geometry::Side::Top, self.reserved, want);
        if want.is_some() && self.reserved.is_none() {
            log::debug("island: Windows wouldn't keep room for it");
        }
    }

    /// A bar came, went or moved: the island goes below it, or back up.
    fn follow_work_area(&mut self) {
        let frame = frame_rect(self.island_area(), self.monitor.scale, &self.cfg.current.island);
        if frame != self.window_rect
            && let Err(e) = self.place(self.size, false)
        {
            log::debug(&format!("place after work area change failed: {e}"));
        }
    }

    /// In front of other topmost windows, where it is.
    fn come_to_front(&self) {
        unsafe {
            let _ = SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    fn move_window(&mut self, r: RectI) -> Result<()> {
        unsafe {
            SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), r.left, r.top, r.width(), r.height(), SWP_NOACTIVATE)?;
        }
        self.window_rect = r;
        Ok(())
    }

    fn idle_hidden(&self) -> bool {
        !allows_island_action(self.paused, self.presence) || unseen(self.size, self.is_live(), &self.cfg.current.island)
    }

    /// The window has room for the open island. Only the pill should catch clicks when closed.
    fn sync_closed_input(&mut self, allow_region: bool) {
        let hwnd = self.hwnd();
        let through = if self.size == SizeClass::Expanded {
            false
        } else if !allow_region {
            true
        } else if self.size.is_popup() {
            !takes_clicks(self.popups.current(Self::now_ms()))
        } else {
            closed_click_through(self.cfg.current.island.open_on, false, self.idle_hidden())
        };
        let region = (!through && self.size != SizeClass::Expanded).then(|| island_region(self.target_rect, self.window_rect));
        overlay::set_click_through(hwnd, through);
        overlay::set_region(hwnd, region);
    }

    /// A shape animation finished: the closed island takes clicks again.
    fn finish_shrink(&mut self) {
        self.shape_animations = self.shape_animations.saturating_sub(1);
        if self.shape_animations != 0 {
            return;
        }
        self.shrinking = false;
        self.sync_closed_input(true);
        if let Err(e) = self.visual.settle_content().and_then(|()| self.visual.grow_content(false)) {
            log::debug(&format!("content settle failed: {e}"));
        }
        self.show_closed_content();
    }

    /// Redraws the content surface for the current state.
    fn redraw(&mut self) {
        log::mark("draws");
        self.redraw_now();
        log::mark("drawn");
    }

    fn redraw_now(&mut self) {
        let theme = self.cfg.current.active_theme().clone();
        let (cw, ch) = island_size_dip(&self.cfg.current.island, self.size);
        // Draw inside the body: a hanging notch's shoulders take the outer columns.
        let sh = crate::layout::shoulder_dip(&self.cfg.current.island, self.size);
        let full = RectF { x: sh, y: 0.0, w: cw - 2.0 * sh, h: ch };
        let size = self.size;
        let active = self.active;
        self.tab_slide.at(Self::now_ms());
        let order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        let popup_kind = self.popups.current(Self::now_ms()).cloned();
        let live = self.panels.iter().find_map(|p| p.live());
        // Without a cover there is no colour of the music's own to take.
        let music = live.as_ref().filter(|l| l.coloured).map(|l| l.color);
        let glow = slim_glow(music, self.cfg.current.music.tint);
        // Shrinking to the line, the island is that colour before it is there.
        let line = (!unseen(SizeClass::Slim, live.is_some(), &self.cfg.current.island))
            .then(|| config::accent::readable_on(glow.unwrap_or(theme.accent), LINE_RIM));
        let high = |size| island_size_dip(&self.cfg.current.island, size).1 * self.monitor.scale;
        if let Err(e) = self.visual.set_line(line, high(SizeClass::Slim), high(SizeClass::Idle)) {
            log::debug(&format!("line failed: {e}"));
        }
        self.follow_music_colour(music);
        let date = self.cfg.current.island.clock_date;
        let clock_scale = self.cfg.current.island.clock_scale();
        let usage_w = crate::layout::usage_width(&self.cfg.current.island);
        let hanging = self.cfg.current.island.shape == crate::config::Shape::Hanging;
        let clock_on = pill_clock(&self.cfg.current);
        let logo = self.shows_logo();
        let face = Face::of(&self.cfg.current.island);
        let beside = (self.cfg.current.island.idle == Idle::Both).then_some(face);
        let gauges_on = self.cfg.current.island.gauges;
        let glint = glint::at(self.glint, Self::now_ms());
        let slide = &mut self.tab_slide;
        let panels = &mut self.panels;
        let mut hits = Vec::new();
        let mut shapes = Vec::new();
        let mut page = self.page_area;
        let res = draw_on(self.visual.content_surface(), &self.dev.dwrite, &self.text, &theme, self.monitor.scale, |p| {
            match size {
                SizeClass::Expanded => {
                    p.keep_shapes();
                    let new = matches!(update::status(), Status::Ready(_));
                    let area = draw_tabs(p, full, &order, order[active], slide, new, &mut hits);
                    if new {
                        draw_update(p, full, order.len(), &mut hits);
                    }
                    match slide.pages() {
                        Some((old, (out, old_solid), (rest, solid))) => {
                            // Along the tabs: sideways, or up and down.
                            let by = |d: f32| if p.look().nav.is_side() { (0.0, d) } else { (d, 0.0) };
                            let (out, rest) = (by(out), by(rest));
                            let clip = area.inset(-6.0);
                            if old_solid > 0.0 {
                                p.moved(clip, out, old_solid, |p| p.crisp_image(old, area));
                            }
                            p.moved(clip, rest, solid, |p| panels[active].draw(p, area, &mut hits));
                        }
                        None => panels[active].draw(p, area, &mut hits),
                    }
                    page = area;
                    shapes = p.take_shapes();
                }
                SizeClass::Slim => {
                    // Only the brow is left; it may glow in the music's colour.
                    draw_line(p, full, glow.unwrap_or(theme.accent));
                }
                SizeClass::Idle => {
                    let dot = panels.iter().find_map(|p| p.strip_indicator());
                    let clock = RectF { w: full.w - usage_w, ..full };
                    let countdown = panels.iter().find_map(|p| p.countdown()).or_else(focus_text);
                    if logo {
                        let glasses = draw_logo(p, clock, &theme, lenses(gauges_on, theme.accent), dot, countdown, beside, clock_scale);
                        if let Some(t) = glint {
                            p.glasses_glint(glasses, t);
                        }
                    } else {
                        draw_idle(p, clock, &theme, date, face, dot, countdown, clock_scale);
                    }
                    if usage_w > 0.0 {
                        crate::usage::draw(p, RectF { x: clock.x + clock.w, w: usage_w - 4.0, ..full }, &theme, clock_scale);
                    }
                }
                SizeClass::Level | SizeClass::Popup if popup_kind.is_some() => {
                    if let Some(k) = &popup_kind {
                        popup::draw(p, full, k);
                    }
                }
                SizeClass::Music if live.is_some() => {
                    if let Some(l) = &live {
                        let (cover, words, ring) = song_places(full);
                        match &l.art {
                            Some(bmp) => p.image(bmp, cover, 8.0),
                            None => p.icon('\u{E8D6}', cover, 16.0, l.color),
                        }
                        draw_live_title(p, words, l, &theme);
                        if let Some((played, _)) = l.played {
                            p.ring(ring, played, RING_LINE, l.color);
                        }
                    }
                }
                SizeClass::Collapsed if live.is_some() => {
                    if let Some(l) = &live {
                        let r = RectF { x: full.x + LIVE_PAD, y: full.y + (full.h - LIVE_ART) / 2.0, w: LIVE_ART, h: LIVE_ART };
                        match &l.art {
                            // In a pill, as round as its end.
                            Some(bmp) => p.image(bmp, r, if hanging { 7.0 } else { LIVE_ART / 2.0 }),
                            None => p.icon('\u{E8D6}', r, 13.0, l.color),
                        }
                        match live_middle(size, clock_on) {
                            LiveMiddle::Clock => {
                                let dot = panels.iter().find_map(|p| p.strip_indicator());
                                draw_idle(p, live_title_area(full), &theme, if hanging { date } else { ClockDate::None }, face, dot, panels.iter().find_map(|p| p.countdown()).or_else(focus_text), 1.0);
                            }
                            LiveMiddle::Title | LiveMiddle::Empty => {}
                        }
                    }
                }
                // A popup on its way out has nothing left to show.
                SizeClass::Level | SizeClass::Popup => {}
                SizeClass::Collapsed | SizeClass::Music => {
                    let indicators: Vec<_> = panels.iter().filter_map(|p| p.strip_indicator()).collect();
                    let widths: Vec<f32> = indicators.iter().map(|i| indicator_width(p, i, 16.0).max(16.0)).collect();
                    let mut x = full.x + full.w - 14.0 - widths.iter().sum::<f32>();
                    for (ind, w) in indicators.iter().zip(widths) {
                        draw_indicator(p, ind, RectF { x, w, ..full }, 11.0, theme.accent);
                        x += w;
                    }
                }
            }
        });
        if let Err(e) = res {
            log::debug(&format!("redraw failed: {e}"));
        }
        let seen = crate::ui::scroll::take();
        self.page_area = page;
        self.hits = hits;
        self.hover.set_shapes(shapes);
        // What is under a pointer that stands still may have changed.
        self.apply_hover();
        self.sync_scrollbar(seen, false);
        if let Some(i) = seen {
            self.glide.limit(i.max());
            if !self.glide.moving() {
                self.glide.jump(i.offset);
            }
        }
        self.update_tick();
    }

    /// Moves the scrollbar to the tab's thumb. It shows when the tab has been
    /// scrolled (by anything), or the pointer is over the part that scrolls.
    fn sync_scrollbar(&mut self, now: Option<crate::ui::scroll::ScrollInfo>, hovered: bool) {
        let before = self.scroll;
        self.scroll = now;
        let thumb = now.and_then(|i| i.thumb());
        let moved = before.zip(now).is_some_and(|(a, b)| a.offset != b.offset || a.view != b.view);
        let near = now.zip(self.hover.pointer()).is_some_and(|(i, (x, y))| i.over(x, y));
        let wake = thumb.is_some() && (moved || hovered || near || self.bar_drag.is_some());
        if thumb == self.bar_shown && !wake {
            return;
        }
        if wake {
            self.bar_woke = Self::now_ms();
        }
        self.bar_shown = thumb;
        let s = self.monitor.scale;
        let px = thumb.map(|t| RectF { x: t.x * s, y: t.y * s, w: t.w * s, h: t.h * s });
        let text = self.cfg.current.active_theme().text;
        let col = crate::config::Rgba(text.0, text.1, text.2, 0x8C);
        if let Err(e) = self.visual.set_scrollbar(px, crate::ui::scroll::THICK / 2.0 * s, col, wake, crate::ui::hover::animations_on()) {
            log::debug(&format!("scrollbar failed: {e}"));
        }
    }

    /// The display's beat starts, if it isn't running: the glide moves on each frame.
    fn start_glide(&mut self) {
        if self.frames.is_none() {
            self.glide_drawn = self.glide.pos();
            self.last_frame = Some(std::time::Instant::now());
            self.frames = Some(crate::ui::glide::Frames::start(self.hwnd().0 as isize, WM_APP_FRAME));
        }
    }

    /// Nothing glides any more (or the tab changed): the beat ends.
    fn stop_glide(&mut self) {
        self.frames = None;
        self.last_frame = None;
    }

    /// One frame of the glide: the tab is scrolled to where it has got.
    fn glide_frame(&mut self) {
        let now = std::time::Instant::now();
        let dt = self.last_frame.map_or(0.016, |t| now.duration_since(t).as_secs_f32());
        self.last_frame = Some(now);
        if self.tab_slide.running() && self.size == SizeClass::Expanded {
            self.redraw();
            match &self.frames {
                Some(f) if self.tab_slide.running() || self.glide.moving() => f.done(),
                _ => self.stop_glide(),
            }
            return;
        }
        if self.size != SizeClass::Expanded || !self.glide.moving() {
            self.glide = Default::default();
            return self.stop_glide();
        }
        let at = self.glide.step(dt);
        // Text sits at whole pixels: a move of less than half of one shows
        // nothing, so the tab isn't drawn again for it.
        if self.glide.moving() && (at - self.glide_drawn).abs() * self.monitor.scale < 0.5 {
            if let Some(f) = &self.frames {
                f.done();
            }
            return;
        }
        self.glide_drawn = at;
        self.panels[self.active].set_scroll(at);
        self.redraw();
        match &self.frames {
            Some(f) if self.glide.moving() => f.done(),
            _ => self.stop_glide(),
        }
    }

    /// A press on the scrollbar's thumb starts dragging it.
    fn grab_bar(&mut self, lparam: LPARAM) -> bool {
        let (x, y) = self.dip_from_lparam(lparam);
        let Some(info) = self.scroll.filter(|i| i.grabs(x, y)) else { return false };
        self.bar_drag = Some(info.along(x, y) - info.thumb_start());
        self.press = None;
        self.touch = None;
        unsafe {
            SetCapture(self.hwnd());
        }
        true
    }

    /// The thumb follows the pointer, and so does the tab.
    fn drag_bar(&mut self, x: f32, y: f32) {
        let (Some(info), Some(into)) = (self.scroll, self.bar_drag) else { return };
        let to = info.offset_for(info.along(x, y) - into);
        self.panels[self.active].set_scroll(to);
        self.glide.jump(to);
        self.redraw();
    }

    /// Lights what the pointer is over (or puts the light out), from the hit
    /// regions of the last drawing.
    fn apply_hover(&mut self) {
        if self.size != SizeClass::Expanded {
            self.hover.set_pointer(None);
        }
        let (cw, ch) = island_size_dip(&self.cfg.current.island, self.size);
        self.hover.set_area(RectF { x: 0.0, y: 0.0, w: cw, h: ch });
        if !self.hover.sync(&self.hits) {
            return;
        }
        let s = self.monitor.scale;
        let text = self.cfg.current.active_theme().text;
        let lit = self.hover.lit().map(|(r, radius)| (RectF { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s }, radius * s));
        let (r, radius) = lit.unzip();
        if let Err(e) = self.visual.set_hover(r, radius.unwrap_or(0.0), crate::config::Rgba(text.0, text.1, text.2, HOVER_ALPHA), crate::ui::hover::animations_on()) {
            log::debug(&format!("hover failed: {e}"));
        }
    }

    /// Whether the glasses stand on the closed island. In fullscreen it is
    /// there for the time.
    fn shows_logo(&self) -> bool {
        matches!(self.cfg.current.island.idle, Idle::Logo | Idle::Both) && self.presence != Presence::FullscreenClock
    }

    /// Whether the closed island shows the time, which then moves on each
    /// minute: when idle, or beside the music.
    fn shows_clock(&self) -> bool {
        let live = self.panels.iter().any(|p| p.live().is_some());
        // The glasses alone stand still: nothing to wake up for.
        let moves = !self.shows_logo() || self.cfg.current.island.idle == Idle::Both || self.cfg.current.island.claude_usage || self.cfg.current.island.gauges || crate::focus::lenses().is_some() || self.panels.iter().any(|p| p.countdown().is_some());
        (self.size == SizeClass::Idle && moves)
            || (matches!(self.size, SizeClass::Collapsed | SizeClass::Music) && live && live_middle(self.size, pill_clock(&self.cfg.current)) == LiveMiddle::Clock)
    }

    /// Use the panel rate again as soon as the tab marker settles.
    fn update_tick(&self) {
        let want = if self.size == SizeClass::Expanded {
            let panel = self.panels[self.active].tick_ms();
            // A way to another tab follows the display instead.
            panel
        } else {
            None
        };
        unsafe {
            if let Some(ms) = want {
                SetTimer(Some(self.hwnd()), TIMER_TICK, ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_TICK);
            }
            if self.shows_clock() {
                let counting = self.panels.iter().any(|p| p.countdown().is_some());
                let wait = if counting {
                    COUNTDOWN_MS
                } else if crate::focus::lenses().is_some() {
                    FOCUS_MS
                } else {
                    clock::delay_now()
                };
                SetTimer(Some(self.hwnd()), TIMER_IDLE, wait, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_IDLE);
            }
            let live = (self.size == SizeClass::Music && !self.paused && self.presence != Presence::Hidden)
                .then(|| self.panels.iter().find_map(|p| p.live()))
                .flatten();
            if let Some(ms) = closed_lyric_delay(self.size, self.paused, self.presence, live.as_ref()) {
                SetTimer(Some(self.hwnd()), TIMER_LYRIC, ms, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_LYRIC);
            }
        }
    }

    /// Equaliser bars on the closed pill while something plays.
    fn update_bars(&mut self) {
        let live = self.panels.iter().find_map(|p| p.live());
        let show = matches!(self.size, SizeClass::Collapsed | SizeClass::Music) && allows_island_action(self.paused, self.presence);
        let place = match (show, live) {
            (true, Some(l)) => {
                let (w, h) = island_size_dip(&self.cfg.current.island, self.size);
                let sh = crate::layout::shoulder_dip(&self.cfg.current.island, self.size);
                let s = self.monitor.scale;
                // Inside the ring, or by themselves without one.
                if self.size == SizeClass::Music && l.played.is_some() {
                    let (_, _, ring) = song_places(RectF { x: sh, y: 0.0, w: w - 2.0 * sh, h });
                    let (bw, bh) = (LIVE_BARS_W * RING_BARS, LIVE_BARS_H * RING_BARS * 1.15);
                    Some(((ring.x + (ring.w - bw) / 2.0) * s, (ring.y + (ring.h - bh) / 2.0) * s, bh * s, s * RING_BARS, l.color))
                } else {
                Some(((w - sh - LIVE_PAD - 4.0 - LIVE_BARS_W) * s, (h - LIVE_BARS_H) / 2.0 * s, LIVE_BARS_H * s, s, l.color))
                }
            }
            _ => None,
        };
        if let Err(e) = self.visual.set_bars(place) {
            log::debug(&format!("bars failed: {e}"));
        }
    }

    /// Gives an event to every panel; redraws if any of them changed.
    fn route_to_panels(&mut self, e: &AppEvent) {
        let hwnd = self.tx.hwnd();
        let before = self.panels.iter().find_map(|p| p.live()).filter(|l| l.coloured).map(|l| l.color);
        let mut changed = false;
        for p in self.panels.iter_mut() {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            changed |= p.on_event(e, &mut ctx);
        }
        let live = self.panels.iter().find_map(|p| p.live());
        let after = live.as_ref().filter(|l| l.coloured).map(|l| l.color);
        taskbar::on_song(live);
        // About to change size: drawn again once it has.
        if !self.rest_changed() {
            if needs_redraw(self.size, changed, before, after) {
                self.redraw();
            }
            self.update_bars();
        }
        self.refresh_rest();
        let popups: Vec<PopupKind> = self.panels.iter_mut().flat_map(|p| p.take_popups()).collect();
        for k in popups {
            self.push_popup(k);
        }
    }

    fn open_from_closed(&mut self) {
        self.pick_first_tab();
        let ids: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        self.active = tab_on_open(self.popups.current(Self::now_ms()), &ids, self.active);
        self.expand();
    }

    fn expand(&mut self) {
        if !allows_island_action(self.paused, self.presence) || self.size == SizeClass::Expanded {
            return;
        }
        self.tab_slide = TabSlide::default();
        // Reminders behind the one showing come once it is closed again.
        self.waiting.extend(self.popups.clear());
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
        }
        let mut steps = log::Steps::begin(format!("opening on {:?}", self.panels[self.active].id()));
        self.drop_closed_content();
        let _ = self.visual.grow_content(false);
        let _ = self.visual.set_content_opacity(0.0);
        let _ = self.visual.set_bars(None);
        if let Err(e) = self.place(SizeClass::Expanded, true) {
            log::debug(&format!("expand failed: {e}"));
            return;
        }
        self.turns.changed(None, Self::now_ms());
        self.closing = None;
        steps.done("shape");
        self.with_active(|p, ctx| p.on_open(ctx));
        steps.done("tab");
        crate::usage::ask::opened();
        self.redraw();
        steps.done("drawing");
        self.tell_near();
        steps.done("near");
        self.look_at_wallpaper(false);
        let _ = self.visual.fade_content(1.0, motion::CONTENT_MS, motion::CONTENT_WAIT_MS);
        if crate::ui::hover::animations_on() {
            let _ = self.visual.rise_content(motion::CONTENT_RISE * self.monitor.scale);
        }
    }

    fn collapse(&mut self) {
        self.collapse_pending = false;
        self.hold = None;
        if self.size != SizeClass::Expanded {
            return;
        }
        self.end_tab_drag();
        self.dragging = None;
        self.bar_drag = None;
        self.glide = Default::default();
        self.stop_glide();
        self.press = None;
        self.pressed_in = false;
        self.touch = None;
        unsafe {
            // The toggle key can close the island in the middle of a drag.
            if GetCapture() == self.hwnd() {
                let _ = ReleaseCapture();
            }
            let _ = KillTimer(Some(self.hwnd()), TIMER_TICK);
        }
        let (was, inside) = (self.target_rect, self.cursor_inside());
        let mut steps = log::Steps::begin(format!("closing {:?}", self.panels[self.active].id()));
        self.turns.changed(self.open_tab(), Self::now_ms());
        self.with_active(|p, ctx| p.on_close(ctx));
        steps.done("tab");
        self.go_to_rest(true);
        steps.done("shape");
        // Caught again while it still goes, unless it was asked to go.
        self.closing = (!inside && crate::ui::hover::animations_on()).then(|| (was, Self::now_ms() + motion::CLOSING_MS));
        if inside {
            self.dwell.block_until_leave();
        } else {
            self.dwell = HoverDwell::default();
        }
        if self.closing.is_some() {
            self.look_every(LOOK_NEAR_MS);
        }
        self.tidy_later();
        self.rest_later();
    }

    fn tidy_later(&self) {
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_TIDY, TIDY_MS, None);
        }
    }

    fn rest_later(&self) {
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_REST, REST_MS, None);
        }
    }

    /// Runs `f` on the active panel with a context.
    fn with_active<R>(&mut self, f: impl FnOnce(&mut dyn Panel, &mut Ctx) -> R) -> R {
        let hwnd = self.tx.hwnd();
        let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
        f(self.panels[self.active].as_mut(), &mut ctx)
    }

    /// The dock's battery was clicked: the notch's Quick Controls, or
    /// Windows' own quick settings when the notch can't show them.
    fn open_controls(&mut self, c: Click) {
        let can = self.panels.iter().any(|p| p.id() == PanelId::Controls) && allows_island_action(self.paused, self.presence);
        match controls_action(can) {
            ControlsAction::Notch => {
                self.turn_to(PanelId::Controls, c);
            }
            ControlsAction::WindowsQuickSettings => crate::controls::system::send_keys(&[VK_LWIN.0, u16::from(b'A')]),
        }
    }

    /// Whether the dock's own quick settings are what Win+A opens.
    fn docks_own(&self) -> bool {
        self.cfg.current.taskbar.battery == config::BatteryOpens::Panel && taskbar::enabled()
    }

    fn can_adjust(&self) -> bool {
        self.panels.iter().any(|p| p.id() == PanelId::Controls) && allows_island_action(self.paused, self.presence)
    }

    /// Win+A: Adjust, or close it. Each press counts, also a quick second one.
    fn on_win_a(&mut self, at: u64) {
        // Start and Windows' Search lie over everything of ours: they close
        // first, then it opens (`AppEvent::PanelGone`).
        if self.picker.is_none() && taskbar::winwatch::shell_panel_in_front().is_some() {
            let tx = self.tx.clone();
            std::thread::spawn(move || {
                taskbar::winwatch::close_shell_panel();
                tx.send(AppEvent::PanelGone);
            });
            return;
        }
        self.answer_win_a(at);
    }

    /// Start has closed for Win+A. Adjust was open under it: there it is.
    fn on_panel_gone(&mut self) {
        if self.docks_own() || self.open_tab() != Some(PanelId::Controls) {
            self.answer_win_a(crate::ui::press::now());
        }
    }

    fn answer_win_a(&mut self, at: u64) {
        if self.picker.is_some() {
            return;
        }
        if self.docks_own() {
            taskbar::on_win_a();
        } else if !self.can_adjust() {
            // An app went fullscreen just now.
            taskbar::numkeys::windows_win_a();
        } else if self.turn(PanelId::Controls, Click { at, ..Click::default() }, 0) && !self.panels[self.active].holds_open() {
            self.hold = Some(Hold::by_key(Self::now_ms()));
        }
    }

    /// Takes Win+A, or leaves it to Windows: switched off, paused, or with
    /// nothing of ours that could open.
    fn update_win_a(&mut self) {
        let want = self.cfg.current.island.win_a && !cfg!(test) && (self.can_adjust() || self.docks_own() && !self.paused);
        if !want {
            self.win_a = None;
        } else if self.win_a.is_none() {
            self.win_a = taskbar::numkeys::WinA::start(self.tx.clone()).inspect_err(|e| log::debug(&format!("Win+A: {e}"))).ok();
        }
    }

    /// Show the calendar instead of an empty Music tab.
    fn pick_first_tab(&mut self) {
        let at = |id| self.panels.iter().position(|p| p.id() == id);
        let playing = self.panels.iter().any(|p| p.live().is_some());
        (self.active, self.stood_in) = first_tab(self.active, at(PanelId::Music), at(PanelId::Calendar), playing, self.stood_in);
    }

    /// Wheel steps towards the next tab (`delta` > 0) or the one before.
    /// Whether (`x`, `y`) (DIP, on the open island) is on the tabs.
    fn on_rail(&self, x: f32, y: f32) -> bool {
        let cfg = &self.cfg.current.island;
        let (w, h) = island_size_dip(cfg, SizeClass::Expanded);
        let sh = crate::layout::shoulder_dip(cfg, SizeClass::Expanded);
        crate::ui::tabs::on_tabs(RectF { x: sh, y: 0.0, w: w - 2.0 * sh, h }, cfg.nav, self.panels.len(), x, y)
    }

    fn turn_tabs(&mut self, delta: i32) {
        let step = self.tab_wheel.turn(delta);
        let to = step_tab(self.active, self.panels.len(), step);
        if to != self.active {
            self.select_tab(self.panels[to].id());
        }
    }

    fn select_tab(&mut self, id: PanelId) {
        self.stood_in = false;
        let Some(idx) = self.panels.iter().position(|p| p.id() == id) else { return };
        if idx == self.active {
            return;
        }
        log::mark("tab");
        let slides = self.size == SizeClass::Expanded && !matches!(self.tab_drag, Some((_, _, true))) && crate::ui::hover::animations_on();
        let page = slides.then(|| self.picture_of_page()).flatten();
        self.turns.changed(self.open_tab(), Self::now_ms());
        self.with_active(|p, ctx| p.on_close(ctx));
        self.tidy_later();
        self.glide = Default::default();
        self.stop_glide();
        if slides {
            self.tab_slide.start(self.active, idx, page, Self::now_ms());
        }
        self.active = idx;
        self.with_active(|p, ctx| p.on_open(ctx));
        self.redraw();
        if self.tab_slide.running() {
            self.start_glide();
        }
    }

    /// The open tab's page as it is now, to go while the next one comes.
    fn picture_of_page(&mut self) -> Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1> {
        let area = self.page_area;
        if area.w < 1.0 || area.h < 1.0 {
            return None;
        }
        let theme = self.cfg.current.active_theme().clone();
        let panel = self.panels[self.active].as_mut();
        let made = crate::ui::painter::picture(&self.dev, &self.text, &theme, self.monitor.scale, (area.w, area.h), |p| {
            // Drawn where it is, and taken from there.
            p.moved(RectF { x: 0.0, y: 0.0, w: area.w, h: area.h }, (-area.x, -area.y), 1.0, |p| panel.draw(p, area, &mut Vec::new()));
        });
        // It has said how far it scrolls; that is over.
        crate::ui::scroll::take();
        made.inspect_err(|e| log::debug(&format!("no picture of the tab: {e}"))).ok()
    }

    /// Moves the pressed tab to the place under the pointer.
    fn drag_tab(&mut self, (x, y): (f32, f32)) {
        let Some((id, start, moved)) = self.tab_drag else { return };
        // A shaky click is still a click.
        if !moved && (x - start.0).hypot(y - start.1) < 6.0 {
            return;
        }
        self.tab_drag = Some((id, start, true));
        self.tab_slide = TabSlide::default();
        // The dragged tab is the open one, so the island comes back to it.
        if !moved {
            self.select_tab(id);
        }
        let under = self.hits.iter().find_map(|h| match h.action {
            Action::SelectTab(t) if y >= h.rect.y && y < h.rect.y + h.rect.h && (x >= h.rect.x && x < h.rect.x + h.rect.w || h.rect.w > 60.0) => Some(t),
            _ => None,
        });
        let at = |t| self.panels.iter().position(|p| p.id() == t);
        let (Some(from), Some(to)) = (at(id), under.and_then(at)) else { return };
        if from == to {
            return;
        }
        let active = self.panels[self.active].id();
        let panel = self.panels.remove(from);
        self.panels.insert(to, panel);
        self.active = self.panels.iter().position(|p| p.id() == active).unwrap_or(0);
        self.redraw();
    }

    /// Lets go of a tab and saves the new order; whether it had been dragged.
    fn end_tab_drag(&mut self) -> bool {
        let Some((_, _, moved)) = self.tab_drag.take() else { return false };
        if moved {
            let shown: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
            let list = crate::panels::reordered(&self.cfg.current.panels, &shown);
            let toml = crate::settings::edit::toml_array(&list);
            let version = config::PANELS_VERSION.to_string();
            match crate::settings::edit::save_keys("", &[("panels", &toml), ("panels_version", &version)]) {
                Ok(_) => {
                    self.cfg.current.panels = list;
                    crate::settings::window::reread();
                }
                Err(e) => log::debug(&e.to_string()),
            }
        }
        moved
    }

    /// A mouse message's point, from the island's top-left (pixels).
    fn island_px(&self, lparam: LPARAM) -> (i32, i32) {
        let r = island_region(self.target_rect, self.window_rect);
        ((lparam.0 & 0xFFFF) as i16 as i32 - r.left, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 - r.top)
    }

    fn dip_from_lparam(&self, lparam: LPARAM) -> (f32, f32) {
        let (x, y) = self.island_px(lparam);
        (x as f32 / self.monitor.scale, y as f32 / self.monitor.scale)
    }

    fn drag_to(&mut self, x: f32, done: bool) {
        let Some((r, base)) = &self.dragging else { return };
        let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
        let a = drag_action(base, f, done);
        self.panel_action(&a);
    }

    fn panel_action(&mut self, a: &Action) {
        if self.with_active(|p, ctx| p.on_action(a, ctx)) {
            self.redraw();
        }
        self.glide_request();
    }

    /// A click that scrolls (the month buttons) glides there.
    fn glide_request(&mut self) {
        use crate::ui::glide::Request;
        match self.panels[self.active].glide_request() {
            Some(Request::By(by)) => {
                let Some(info) = self.scroll else { return };
                if !self.glide.moving() {
                    self.glide.jump(info.offset);
                }
                self.glide.shift(by, info.max());
                self.start_glide();
            }
            Some(Request::Stop) => self.glide = Default::default(),
            None => {}
        }
    }

    /// Whether the pointer is on the song, which opens its player.
    fn over_link(&self) -> bool {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt).is_err() || !ScreenToClient(self.hwnd(), &mut pt).as_bool() } {
            return false;
        }
        let s = self.monitor.scale;
        hit_test(&self.hits, pt.x as f32 / s, pt.y as f32 / s).is_some_and(|h| h.action == Action::Music(crate::music::MusicAction::Open))
    }

    fn on_click(&mut self, x_px: i32, y_px: i32) {
        let s = self.monitor.scale;
        let Some(hit) = hit_test(&self.hits, x_px as f32 / s, y_px as f32 / s).cloned() else { return };
        let redraw = match &hit.action {
            Action::SelectTab(id) => {
                self.select_tab(*id);
                // Clicked to search: type at once.
                *id == PanelId::Search && self.with_active(|p, ctx| p.on_action(&Action::Search(SearchAction::Focus), ctx))
            }
            Action::Update => {
                self.install_update();
                false
            }
            #[allow(unreachable_patterns)]
            a => self.with_active(|p, ctx| p.on_action(a, ctx)),
        };
        if redraw {
            self.redraw();
        }
        self.glide_request();
    }

    pub fn on_event(&mut self, e: AppEvent) {
        taskbar::on_event(&e);
        if matches!(e, AppEvent::BluetoothConnected { audio: true, .. }) && self.phones_at.is_none_or(|t| t.elapsed().as_secs() > PHONES_AGAIN_SECS) {
            self.phones_at = Some(std::time::Instant::now());
            self.on_habits(habits::on_headphones());
        }
        // The Quick Controls tab shows these too.
        if matches!(e, AppEvent::Volume { .. } | AppEvent::MicMuted(_) | AppEvent::Brightness(_)) {
            self.route_to_panels(&e);
        }
        match e {
            AppEvent::ConfigChanged => self.reload_config(),
            AppEvent::WorkArea => {
                self.follow_work_area();
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_AREA, AREA_AGAIN_MS, None);
                }
            }
            AppEvent::Run(cmd) => self.run_tray(cmd),
            AppEvent::OpenControls(c) => self.open_controls(c),
            AppEvent::WinA(at) => self.on_win_a(at),
            AppEvent::PanelGone => self.on_panel_gone(),
            AppEvent::OpenSearch(c) => self.open_search(c),
            AppEvent::OpenWatch(c) => self.open_watch(c),
            AppEvent::Batteries => taskbar::on_devices(),
            AppEvent::MusicButton(a) => {
                let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd: self.tx.hwnd(), dev: &self.dev };
                if let Some(p) = self.panels.iter_mut().find(|p| p.id() == PanelId::Music) {
                    p.on_action(&Action::Music(a), &mut ctx);
                }
            }
            AppEvent::CloseIsland => self.collapse(),
            AppEvent::NoPlayer(name) => self.note('\u{E8D6}', &trf("{} isn't open", &[&name]), tr("Start it, then click the song again")),
            AppEvent::Tool(n) => {
                self.on_tool(&n);
                self.route_to_panels(&AppEvent::Tool(n));
            }
            AppEvent::Shelf(n) => {
                self.on_shelf(&n);
                self.route_to_panels(&AppEvent::Shelf(n));
            }
            AppEvent::Do(what) => self.on_do(what),
            AppEvent::Job(j) => self.on_job(&j),
            AppEvent::Did(did) => self.on_did(did),
            AppEvent::Soon(j) => {
                let detail = tr("In a minute. Click to stop it").to_string();
                self.push_popup(PopupKind::Did { glyph: j.glyph(), title: j.say(), detail, undo: vec![Small::Cancel] });
            }
            AppEvent::HabitTime => self.on_habits(habits::on_time()),
            AppEvent::FocusEnded(run) => {
                if let Some(m) = crate::focus::ended(run) {
                    unsafe {
                        let _ = MessageBeep(MB_ICONINFORMATION);
                    }
                    self.push_popup(PopupKind::Focus { minutes: m });
                    self.redraw();
                }
            }
            AppEvent::Update(s) => self.on_update(s),
            AppEvent::ClaudeUsage => {
                crate::settings::window::refresh();
                if self.size == SizeClass::Idle {
                    self.redraw();
                }
            }
            AppEvent::MemoryHigh { percent, app } => {
                let detail = app.map_or(String::new(), |(name, bytes)| trf("{} uses the most: {}", &[&name, &crate::taskmgr::panel::fmt_mem(bytes)]));
                self.note(GLYPH_MEMORY, &trf("Memory is {}% full", &[&percent]), &detail);
            }
            AppEvent::VeryHot(celsius) => {
                let f = crate::widgets::weather::fahrenheit_here(self.cfg.current.widgets.units);
                let t = crate::widgets::weather::degrees_unit(celsius, f);
                self.note(GLYPH_HEAT, tr("Your laptop is very hot"), &trf("{} inside. Watch shows why.", &[&t]));
            }
            AppEvent::Screenshot(what) => {
                self.collapse();
                self.shot_for = what;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SHOT, SHOT_WAIT_MS, None);
                }
            }
            AppEvent::Preview(n) => {
                if let Some(p) = &mut self.preview {
                    p.on_news(n, &self.dev, self.cfg.current.active_theme());
                }
            }
            AppEvent::WallpaperColours => self.on_wallpaper_colours(),
            AppEvent::AppIcon { aumid, size, pixels } => {
                crate::ui::app_icons::add(&self.dev, aumid, size, &pixels);
                // Closed at rest it shows no app's icon.
                if self.size == SizeClass::Expanded || self.size.is_popup() {
                    self.redraw();
                }
            }
            AppEvent::Identity(ref how) => {
                self.on_identity(how);
                self.route_to_panels(&e);
            }
            AppEvent::ShowRequested => self.set_paused(false),
            AppEvent::ConfigError(e) => {
                log::debug(&format!("config.toml: {e}"));
                self.push_popup(PopupKind::Error(e.to_string()));
            }
            AppEvent::AudioDeviceChanged => {
                if let Some(a) = &mut self.audio {
                    a.rebind();
                }
            }
            AppEvent::Volume { level, muted, popup: true } if self.cfg.current.popups.volume => {
                self.push_popup(PopupKind::Volume { level, muted });
            }
            AppEvent::MicMuted(m) if self.cfg.current.popups.mic => self.push_popup(PopupKind::Mic(m)),
            AppEvent::CapsLock(on) if self.cfg.current.popups.caps_lock => self.push_popup(PopupKind::Caps(on)),
            AppEvent::Brightness(b) if self.cfg.current.popups.brightness => {
                self.push_popup(PopupKind::Brightness(b));
            }
            AppEvent::BluetoothConnected { name, battery, audio } if self.cfg.current.popups.bluetooth => {
                self.push_popup(PopupKind::Bluetooth { name, battery, audio });
            }
            AppEvent::BluetoothBattery { name, battery, audio } => {
                if self.popups.renew(PopupKind::Bluetooth { name, battery: Some(battery), audio }) {
                    // It came just before the end: time to read it.
                    self.popups.linger(Self::now_ms());
                    self.show_current_popup();
                    self.redraw();
                }
            }
            AppEvent::BluetoothDisconnected { name } if self.cfg.current.popups.bluetooth_gone => {
                self.push_popup(PopupKind::BluetoothGone { name });
            }
            AppEvent::WifiChanged { name, connected } if self.cfg.current.popups.wifi => {
                self.push_popup(PopupKind::Wifi { name, connected });
            }
            AppEvent::Media(_)
            | AppEvent::Players(_)
            | AppEvent::MusicPlaces
            | AppEvent::Lyrics { .. }
            | AppEvent::Weather { .. }
            | AppEvent::Drives
            | AppEvent::Sounds
            | AppEvent::Places { .. }
            | AppEvent::TimerEnded(_)
            | AppEvent::ReminderDue
            | AppEvent::CalendarsChanged
            | AppEvent::EventSoon { .. }
            | AppEvent::Wallpaper(_)
            | AppEvent::DailyWallpaper
            | AppEvent::Search(_)
            | AppEvent::TaskSample(_)
            | AppEvent::ClipboardChanged
            | AppEvent::ClipThumb { .. }
            | AppEvent::Notifications(_)
            | AppEvent::NotificationAccess(_)
            | AppEvent::Controls(_) => self.route_to_panels(&e),
            AppEvent::Volume { .. }
            | AppEvent::MicMuted(_)
            | AppEvent::CapsLock(_)
            | AppEvent::Brightness(_)
            | AppEvent::BluetoothConnected { .. }
            | AppEvent::BluetoothDisconnected { .. }
            | AppEvent::WifiChanged { .. }
            | AppEvent::TrayChanged => {}
        }
    }

    /// Re-reads config.toml; on a parse error the last good config stays.
    fn reload_config(&mut self) {
        let text = read_config_text();
        if text == self.config_text {
            return;
        }
        self.config_text = text;
        if let Err(e) = self.cfg.reload(&self.config_text) {
            self.on_event(AppEvent::ConfigError(e));
            return;
        }
        self.apply_config();
        self.apply_autostart();
        self.look_at_wallpaper(false);
    }

    /// The desktop's picture has other colours: the config means them now.
    fn on_wallpaper_colours(&mut self) {
        if self.cfg.reload(&self.config_text).is_ok() && self.cfg.current.theme == config::WALLPAPER_THEME {
            self.apply_config();
        }
        crate::settings::window::reread();
    }

    /// Windows' accent colour may have changed: the themes that follow it get
    /// the new one, with no restart.
    fn follow_windows_accent(&mut self) {
        if !self.cfg.current.general.windows_accent || !config::accent::set(config::accent::read()) {
            return;
        }
        if self.cfg.reload(&self.config_text).is_ok() {
            self.apply_config();
            self.redraw();
        }
        crate::settings::window::reread();
    }

    /// Looks whether the island's colours still are the desktop's.
    fn look_at_wallpaper(&self, changed: bool) {
        if self.cfg.current.theme == config::WALLPAPER_THEME {
            crate::wallpaper::colours::look(changed, self.tx.clone());
        }
    }

    fn apply_autostart(&self) {
        // A test's app is never the one Windows starts.
        if cfg!(test) {
            return;
        }
        if let Err(e) = crate::autostart::apply(self.cfg.current.general.start_with_windows) {
            log::debug(&format!("start with windows failed: {e}"));
        }
    }

    /// The island's theme, its tint leaning towards the music's colour
    /// while it plays (with that option on).
    fn island_theme(&self) -> crate::config::Theme {
        let theme = self.cfg.current.active_theme().clone();
        let theme = match self.tinted {
            Some(c) => crate::config::Theme { tint: config::accent::under_text(crate::render::music_tint(theme.tint, c), theme.text), ..theme },
            None => theme,
        };
        if self.solid_now { solid_of(theme) } else { theme }
    }

    fn set_island_theme(&mut self) {
        let edge = self.edge_at(self.size);
        if let Err(e) = self.visual.set_theme(&self.island_theme()).and_then(|()| self.visual.set_edge(edge)) {
            log::debug(&format!("theme failed: {e}"));
        }
    }

    /// Transparency effects or Energy saver, switched on or off: glass, or one
    /// solid colour, on the island and the dock.
    fn glass_may_change(&mut self) {
        let glass = crate::render::glass_on();
        if std::mem::replace(&mut self.glass, glass) != glass {
            self.set_island_theme();
            taskbar::sync(&self.cfg.current, &self.dev, &self.tx);
        }
    }

    /// Tints the island with the playing music's colour, or stops.
    fn follow_music_colour(&mut self, live: Option<crate::config::Rgba>) {
        let want = music_colour(live, self.cfg.current.music.tint, self.size);
        let solid = solid_closed(self.cfg.current.island.solid, self.size);
        if want != self.tinted || solid != self.solid_now {
            self.tinted = want;
            self.solid_now = solid;
            self.set_island_theme();
        }
    }

    fn apply_config(&mut self) {
        crate::taskbar::clock::set_hours(self.cfg.current.general.hours);
        // Settings may have switched it already; the words are drawn again below.
        if crate::i18n::apply(&self.cfg.current.general.language) {
            // Changed in the file: an open Settings window follows too.
            crate::settings::window::reread();
        }
        self.set_island_theme();
        crate::calendar::feeds::set_notes(self.cfg.current.calendar.notes);
        crate::music::session::follow(&self.cfg.current.music.player, &self.cfg.current.music.hidden);
        self.tray.set_visible(tray_visible(&self.cfg.current));
        let cfg = &self.cfg.current;
        taskbar::sync(cfg, &self.dev, &self.tx);
        crate::lineup::sync(cfg, &self.dev);
        let new_order = panel_ids(cfg);
        let old_order: Vec<PanelId> = self.panels.iter().map(|p| p.id()).collect();
        if new_order != old_order {
            self.tab_slide = TabSlide::default();
            let active_id = old_order.get(self.active).copied();
            let old = std::mem::take(&mut self.panels);
            self.panels = arrange_panels(&new_order, old, &self.tx);
            self.active = active_id.and_then(|id| self.panels.iter().position(|p| p.id() == id)).unwrap_or(0);
        }
        self.update_foreground_watch();
        self.tell_tabs();
        let hwnd = self.tx.hwnd();
        for p in self.panels.iter_mut() {
            let mut ctx = Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev };
            p.on_event(&AppEvent::ConfigChanged, &mut ctx);
        }
        self.presence = self.compute_presence();
        if self.size != SizeClass::Expanded && !self.size.is_popup() {
            self.size = self.rest_size();
        }
        self.refresh_monitor();
        self.apply_visibility();
        self.update_sources();
        self.redraw();
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        taskbar::set_paused(paused);
        if paused {
            self.collapse();
        }
        self.apply_visibility();
        self.refresh_rest();
    }

    /// Shows/hides the window for pause and fullscreen, and runs the poll only
    /// while the island is visible.
    fn apply_visibility(&mut self) {
        let show = !self.paused && self.presence != Presence::Hidden;
        self.sync_closed_input(!self.shrinking);
        self.update_volume_keys();
        self.update_win_a();
        let _ = self.visual.set_visible(show);
        unsafe {
            let _ = ShowWindow(self.hwnd(), if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        let follow = self.cfg.current.general.follow == FollowMode::Follow;
        self.set_polling(polls(show, self.paused, self.presence, follow, self.monitor_count));
        for p in self.panels.iter_mut() {
            p.on_visibility(show);
        }
        self.update_tick();
    }

    fn set_polling(&mut self, on: bool) {
        if on == self.polling {
            return;
        }
        self.polling = on;
        self.near = false;
        self.looks = LOOK_FAR_MS;
        unsafe {
            if on {
                SetTimer(Some(self.hwnd()), TIMER_POLL, LOOK_FAR_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POLL);
            }
        }
    }

    fn look_every(&mut self, ms: u32) {
        if ms != self.looks && self.polling {
            self.looks = ms;
            unsafe {
                SetTimer(Some(self.hwnd()), TIMER_POLL, ms, None);
            }
        }
    }

    /// Whether the open island stays though the pointer isn't on it.
    fn held(&mut self) -> bool {
        let (island, now) = (self.target_rect, Self::now_ms());
        self.hold.as_mut().zip(pointer()).is_some_and(|(h, p)| h.holds(p, island, now)) || self.panels[self.active].holds_open()
    }

    /// The pointer came to the closed island, or left it.
    fn set_near(&mut self, near: bool) {
        if near == self.near || !self.polling {
            return;
        }
        self.near = near;
        if near {
            self.tell_near();
            self.rest_later();
        }
    }

    /// The tabs get ready: the island is about to open.
    fn tell_near(&mut self) {
        let hwnd = self.tx.hwnd();
        for p in self.panels.iter_mut() {
            p.on_near(&mut Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev });
        }
    }

    fn refresh_monitor(&mut self) {
        self.monitor_count = monitors::enumerate().len();
        if let Some(m) = choose_monitor(&self.cfg.current) {
            self.monitor = m;
        }
        if let Err(e) = self.resize_content().and_then(|_| self.place(self.size, false)) {
            log::debug(&format!("place failed: {e}"));
        }
        self.redraw();
    }

    /// Dragged files go to the tabs there are.
    fn tell_tabs(&self) {
        let has = |id| self.panels.iter().any(|p| p.id() == id);
        crate::shelf::drop::set_tabs(has(PanelId::Shelf), has(PanelId::Tools));
    }

    /// Foreground hooks run only when something depends on them.
    fn update_foreground_watch(&self) {
        let i = &self.cfg.current.island;
        if i.hide_in_fullscreen || i.fullscreen_clock || i.dodge != Dodge::Off || taskbar::enabled() {
            foreground::start(self.hwnd());
        } else {
            foreground::stop();
        }
    }

    fn compute_presence(&self) -> Presence {
        let cfg = &self.cfg.current.island;
        let screen = self.monitor.rect;
        let windows = foreground::app_windows(screen);
        let (fullscreen, maximized) = foreground::screen_state(&windows, screen);
        presence(fullscreen, maximized, foreground::any_open(&windows), cfg)
    }

    fn on_foreground(&mut self) {
        let new = self.compute_presence();
        if new == self.presence {
            return;
        }
        log::mark(&format!("notices {new:?}"));
        let was_hidden = self.presence == Presence::Hidden;
        self.presence = new;
        if new == Presence::Hidden {
            let _ = self.visual.set_bars(None);
            self.collapse();
            self.dwell = HoverDwell::default();
        } else if new == Presence::FullscreenClock {
            self.collapse();
            self.waiting.extend(self.popups.clear());
            unsafe {
                let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
            }
            if let Err(e) = self.place(self.rest_size(), !was_hidden) {
                log::debug(&format!("presence place failed: {e}"));
            }
            self.drop_closed_content();
            let _ = self.visual.set_bars(None);
            self.redraw();
            let _ = self.visual.set_content_opacity(1.0);
        } else if self.size != SizeClass::Expanded {
            // Coming back from hidden: jump, don't animate from a stale shape.
            self.go_to_rest(!was_hidden);
            if was_hidden {
                if !crate::monitors::game_holds_screen() {
                    self.come_to_front();
                }
                let _ = self.visual.set_content_opacity(1.0);
            }
        }
        self.apply_visibility();
    }

    /// Cursor poll: hover dwell opens the island; follows the cursor across
    /// monitors while closed; collapses if the cursor left without a leave event.
    /// Something is carried onto the closed island, which lets the mouse
    /// through: it takes it for as long as the button is held, so that files
    /// open Keep at once. A window or a browser's tab being moved never asks
    /// the island, so it stays closed for those.
    fn let_drop(&mut self, inside: bool) {
        let (carrying, takes) = drop_step(self.carrying, inside, left_held(), self.panels.iter().any(|p| matches!(p.id(), PanelId::Shelf | PanelId::Tools)));
        self.carrying = carrying;
        if takes == self.takes_drop || self.size == SizeClass::Expanded || self.paused || self.presence == Presence::Hidden {
            return;
        }
        self.takes_drop = takes;
        if takes {
            overlay::set_region(self.hwnd(), Some(island_region(self.target_rect, self.window_rect)));
            overlay::set_click_through(self.hwnd(), false);
        } else {
            self.sync_closed_input(!self.shrinking);
        }
    }

    fn on_poll(&mut self) {
        let Some(at) = pointer() else { return };
        let pt = POINT { x: at.0, y: at.1 };
        if self.presence.blocks_island() {
            // Hidden or clock-only for a fullscreen app: only follow the cursor to a
            // screen without one, and at this screen's top edge look again whether
            // the fullscreen app is still there.
            self.follow_cursor();
            let band = (HIDDEN_RECHECK_BAND_DIP * self.monitor.scale).round() as i32;
            if self.presence.blocks_island()
                && self.monitor.rect.contains(pt.x, pt.y)
                && pt.y <= self.monitor.rect.top + band
            {
                foreground::refresh_hook();
                self.on_foreground();
            }
            if self.presence.blocks_island() {
                return;
            }
        }
        if self.dragging.is_some() || self.bar_drag.is_some() || self.tab_drag.is_some() || self.pressed_in || self.picker.is_some() {
            return;
        }
        let inside = self.hot_zone().contains(pt.x, pt.y);
        let now = unsafe { GetTickCount64() };
        let delay = self.cfg.current.island.hover_delay_ms;
        self.course.look(at, self.started.elapsed().as_micros() as u64, self.monitor.scale);
        // Asked each time, so that "since the last time" means this poll.
        let clicked = mouse_used();
        if self.size == SizeClass::Expanded {
            self.set_near(false);
            self.dwell.update(inside, false, now, delay);
            if inside {
                self.hold = None;
            }
            if !inside && !self.collapse_pending {
                let outside = clicked && self.hold.is_some_and(|h| !h.on_button(at)) && !self.panels[self.active].holds_open();
                if outside {
                    // Clicked elsewhere: it goes at once.
                    return self.collapse();
                }
                if !self.held() {
                    self.schedule_collapse();
                }
            }
            // Just beside it, or on the way to it: its leaving is seen at once.
            let beside = inside && !self.target_rect.contains(at.0, at.1);
            let coming = self.hold.is_some_and(|h| !h.on_button(at));
            self.look_every(if beside || coming { LOOK_NEAR_MS } else { LOOK_FAR_MS });
            return;
        }
        self.let_drop(inside);
        if opens_on_hover(self.cfg.current.island.open_on) {
            // Pointed at while it was closing: it turns round where it is.
            if let Some((r, until)) = self.closing {
                if now >= until {
                    self.closing = None;
                } else if r.contains(at.0, at.1) {
                    return self.expand();
                } else {
                    return self.look_every(LOOK_NEAR_MS);
                }
            }
            if self.dwell.update(inside, self.course.passing(), now, delay) {
                self.set_near(false);
                self.open_from_closed();
                return;
            }
            // A click, or a drag passing by, is for the tab or the window
            // button under the line.
            if inside && clicked && self.size == SizeClass::Slim {
                self.dwell.block_until_leave();
            }
            self.set_near(self.dwell.counting());
            self.look_every(self.course.next_look(self.target_rect, self.dwell.counting(), self.monitor.scale));
        }
        if !self.waiting.is_empty() {
            self.show_waiting();
        }
        if !inside {
            self.follow_cursor();
        }
    }

    /// Moves the island to the cursor's monitor when it follows the cursor.
    fn follow_cursor(&mut self) {
        let follow = self.cfg.current.general.follow == FollowMode::Follow;
        if follow && self.monitor_count > 1 {
            if let Some(m) = monitors::cursor_monitor() {
                if m.id != self.monitor.id {
                    self.refresh_monitor();
                    self.on_foreground();
                }
            }
        }
    }

    fn schedule_collapse(&mut self) {
        self.collapse_pending = true;
        let delay = self.cfg.current.island.collapse_delay_ms;
        unsafe {
            SetTimer(Some(self.hwnd()), TIMER_COLLAPSE, delay, None);
        }
    }

    fn open_settings(&self) {
        crate::settings::window::open(&self.dev);
        // For the card of the theme made from it.
        crate::wallpaper::colours::look(false, self.tx.clone());
    }

    fn run_tray(&mut self, cmd: TrayCommand) {
        match cmd {
            TrayCommand::OpenSettings => self.open_settings(),
            TrayCommand::TogglePause => self.set_paused(!self.paused),
            TrayCommand::Restart => self.restart(),
            TrayCommand::Quit => self.quit(),
            TrayCommand::Update => self.install_update(),
            TrayCommand::ShowWindowsTaskbar | TrayCommand::UseBrowlineTaskbar => {
                let enabled = cmd == TrayCommand::UseBrowlineTaskbar;
                let value = if enabled { "true" } else { "false" };
                let saved = if self.cfg.current.taskbar.preview {
                    crate::settings::edit::save_keys("taskbar", &[("preview", "false"), ("enabled", value)])
                } else {
                    crate::settings::edit::save_key("taskbar", "enabled", value)
                };
                match saved {
                    // Act at once; the config watcher's reload then finds nothing to change.
                    Ok(cfg) => taskbar::sync(&cfg, &self.dev, &self.tx),
                    Err(e) => {
                        log::debug(&format!("taskbar switch failed: {e}"));
                        self.push_popup(PopupKind::Error(e.to_string()));
                    }
                }
            }
        }
    }

    fn restart(&mut self) {
        // Release the single-instance mutex so the new copy can start.
        unsafe {
            let _ = CloseHandle(self.mutex);
        }
        self.mutex = HANDLE::default();
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
        self.quit();
    }

    /// Nothing can be drawn any more: starts again as soon as that helps.
    fn on_gpu_timer(&mut self) {
        if !crate::render::lost::may_restart(self.started.elapsed(), crate::render::device::works()) {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd()), TIMER_GPU);
        }
        log::debug("the graphics device is back: starting again");
        self.restart();
    }

    /// Notifications were set up, or not.
    fn on_identity(&mut self, how: &Outcome) {
        match how {
            // It counts from the next start on.
            Outcome::Done => self.run_tray(TrayCommand::Restart),
            Outcome::Declined => self.note(GLYPH_BELL_OFF, tr("Not set up"), tr("Permission wasn't given")),
            Outcome::Failed(e) => self.push_popup(PopupKind::Error(trf("Notifications couldn't be set up: {}", &[e]))),
        }
    }

    /// Not at once: destroying the window frees what is running here.
    fn quit(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd()), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }

    /// The tray icon's menu, at the cursor.
    /// The menu of what was clicked in the open tab, if it has one.
    fn show_panel_menu(&mut self, at: LPARAM) -> bool {
        if self.size != SizeClass::Expanded {
            return false;
        }
        let s = self.monitor.scale;
        let (x, y) = (f32::from(at.0 as i16) / s, f32::from((at.0 >> 16) as i16) / s);
        let items = self.panels[self.active].menu_at(x, y);
        if items.is_empty() {
            return false;
        }
        let words: Vec<String> = items.iter().map(|i| i.0.clone()).collect();
        // The pointer leaves the notch for the menu: it stays meanwhile.
        self.hold = Some(Hold::while_asked());
        let chosen = self.tray.pick(&words, crate::window::tray::wants_dark_menu(self.cfg.current.active_theme()));
        self.hold = Some(Hold::by_button(self.target_rect, Self::now_ms()));
        if let Some((_, a)) = chosen.and_then(|i| items.get(i)) {
            self.with_active(|p, ctx| p.on_action(a, ctx));
            self.redraw();
        }
        true
    }

    fn show_app_menu(&mut self) {
        if let Some(cmd) = self.tray.show_menu(self.paused, taskbar::enabled(), matches!(update::status(), Status::Ready(_)), crate::window::tray::wants_dark_menu(self.cfg.current.active_theme())) {
            self.run_tray(cmd);
        }
    }

    fn track_leave(&mut self) {
        if self.tracking_leave {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd(),
            dwHoverTime: 0,
        };
        self.tracking_leave = unsafe { TrackMouseEvent(&mut tme).is_ok() };
    }

    /// The area that counts as "on the island" right now.
    fn hot_zone(&self) -> RectI {
        if self.size == SizeClass::Expanded {
            hover_zone(self.target_rect, self.area.top, (SLIP_DIP * self.monitor.scale).round() as i32)
        } else {
            let px = |d: f32| (d * self.monitor.scale).round() as i32;
            catch_zone(self.target_rect, self.area.top, self.monitor.rect.top, px(BAR_CLEAR_DIP), px(BAR_CATCH_DIP))
        }
    }

    fn cursor_inside(&self) -> bool {
        pointer().is_some_and(|(x, y)| self.hot_zone().contains(x, y))
    }

    /// Returns `Some` when the message was fully handled.
    /// Makes the field show `want` where the composition was: Backspace
    /// over the part that changed, then the rest typed, as keys would.
    fn ime_retype(&mut self, want: &str) {
        let (back, add) = ime_steps(&self.ime_typed, want);
        let mut changed = false;
        for _ in 0..back {
            changed |= self.with_active(|p, ctx| p.on_key(VK_BACK, ctx));
            changed |= self.with_active(|p, ctx| p.on_char('\u{8}', ctx));
        }
        for c in add.chars() {
            changed |= self.with_active(|p, ctx| p.on_char(c, ctx));
        }
        self.ime_typed = want.to_string();
        if changed {
            self.redraw();
        }
    }

    pub fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            #[cfg(feature = "measure")]
            crate::events::WM_APP_NEXT_TAB => {
                let to = wparam.0.min(self.panels.len() - 1);
                self.select_tab(self.panels[to].id());
                return Some(LRESULT(0));
            }
            // A hand over what opens another program.
            WM_SETCURSOR if self.size == SizeClass::Expanded && self.over_link() => {
                unsafe {
                    if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                        SetCursor(Some(hand));
                    }
                }
                return Some(LRESULT(1));
            }
            // Whatever the press does, what is under it gives way.
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CAPTURECHANGED | WM_MOUSELEAVE if self.size == SizeClass::Expanded && crate::ui::hover::animations_on() => {
                let _ = self.visual.press(msg == WM_LBUTTONDOWN);
            }
            _ => {}
        }
        match msg {
            WM_APP_EVENT => {
                while let Ok(e) = self.rx.try_recv() {
                    // Its number only: what an event holds is nobody's business.
                    let (kind, began) = (std::mem::discriminant(&e), std::time::Instant::now());
                    self.on_event(e);
                    let ms = began.elapsed().as_millis();
                    if ms >= SLOW_EVENT_MS {
                        log::keep(&format!("an event took {ms} ms: {kind:?}"));
                    }
                }
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                self.glass_may_change();
                // The colours changed (the accent too): look again in a moment.
                if colours_changed(lparam) {
                    if self.cfg.current.general.windows_accent {
                        unsafe {
                            SetTimer(Some(self.hwnd()), TIMER_ACCENT, ACCENT_WAIT_MS, None);
                        }
                    } else {
                        // Forgotten, so switching the option on later reads the new one.
                        config::accent::set(None);
                    }
                }
                if wparam.0 == SPI_SETDESKWALLPAPER.0 as usize {
                    self.look_at_wallpaper(true);
                }
                // A bar along the top came, went or moved: the island goes below it.
                if wparam.0 == windows::Win32::UI::WindowsAndMessaging::SPI_SETWORKAREA.0 as usize {
                    self.follow_work_area();
                }
                None
            }
            WM_APP_SHOW => {
                self.set_paused(false);
                // Only an explicit Settings request or a manual relaunch sends this.
                self.open_settings();
                Some(LRESULT(0))
            }
            WM_APP_ANIM_DONE => {
                log::mark("settled");
                self.finish_shrink();
                Some(LRESULT(0))
            }
            WM_APP_FOREGROUND if let Some(ms) = calm::left() => {
                taskbar::note_desktop();
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_CALM, ms, None);
                }
                Some(LRESULT(0))
            }
            // Windows' animation is over: what came meanwhile.
            WM_TIMER if wparam.0 == TIMER_CALM => {
                unsafe {
                    match calm::left() {
                        Some(ms) => {
                            SetTimer(Some(self.hwnd()), TIMER_CALM, ms, None);
                        }
                        None => {
                            let _ = KillTimer(Some(self.hwnd()), TIMER_CALM);
                            let _ = PostMessageW(Some(self.hwnd()), WM_APP_FOREGROUND, WPARAM(foreground::GONE_OR_COME), LPARAM(0));
                        }
                    }
                }
                Some(LRESULT(0))
            }
            // The looks from before the swipe wait with it.
            WM_TIMER if matches!(wparam.0, TIMER_LOOK | TIMER_RECHECK | TIMER_SETTLE) && calm::left().is_some() => Some(LRESULT(0)),
            WM_APP_FOREGROUND => {
                log::mark("told");
                // Once more in a moment: some change after they have said so.
                self.recheck_looks = RECHECK_LOOKS;
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_SETTLE, SETTLE_MS, None);
                    SetTimer(Some(self.hwnd()), TIMER_RECHECK, RECHECK_MS, None);
                    // Not while one is being dragged about.
                    if wparam.0 == foreground::GONE_OR_COME {
                        self.quick_looks = QUICK_LOOKS;
                        SetTimer(Some(self.hwnd()), TIMER_LOOK, LOOK_MS, None);
                    }
                }
                if self.size != SizeClass::Expanded {
                    self.follow_cursor();
                }
                self.on_foreground();
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN if self.size == SizeClass::Expanded && self.grab_bar(lparam) => Some(LRESULT(0)),
            WM_MOUSEMOVE if self.bar_drag.is_some() => {
                let (x, y) = self.dip_from_lparam(lparam);
                self.drag_bar(x, y);
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.bar_drag.is_some() => {
                self.bar_drag = None;
                unsafe {
                    let _ = ReleaseCapture();
                }
                if !self.cursor_inside() {
                    self.schedule_collapse();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = self.dip_from_lparam(lparam);
                // A mouse may drag a tab; a finger swipes between them.
                if self.size == SizeClass::Expanded && self.on_rail(x, y) && !touch::from_finger() {
                    if let Some(Action::SelectTab(id)) = hit_test(&self.hits, x, y).map(|h| h.action.clone()) {
                        self.tab_drag = Some((id, (x, y), false));
                        self.press = None;
                        self.touch = None;
                        unsafe {
                            SetCapture(self.hwnd());
                        }
                        return Some(LRESULT(0));
                    }
                }
                if let Some(h) = hit_test(&self.hits, x, y).filter(|h| h.drag).cloned() {
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.dragging = Some((h.rect, h.action.clone()));
                    self.drag_to(x, false);
                }
                self.press = hit_test(&self.hits, x, y).and_then(|h| drag_out(&h.action)).map(|a| (x, y, a));
                if self.dragging.is_none() && self.size == SizeClass::Expanded && self.with_active(|p, ctx| p.on_press(x, y, ctx)) {
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.pressed_in = true;
                    self.redraw();
                }
                self.touch = None;
                // A finger may swipe or scroll: it doesn't drag items out.
                if self.size == SizeClass::Expanded && self.dragging.is_none() && !self.pressed_in && touch::from_finger() {
                    self.press = None;
                    self.touch = Some(TouchDrag::new(x, y, self.on_rail(x, y)));
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLIPBOARDUPDATE => {
                unsafe {
                    SetTimer(Some(self.hwnd()), TIMER_CLIP, CLIP_SETTLE_MS, None);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_ACCENT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_ACCENT);
                }
                self.follow_windows_accent();
                Some(LRESULT(0))
            }
            WM_APP_GPU_LOST => {
                // Every failed drawing says so; the first one is enough.
                if !std::mem::replace(&mut self.gpu_lost, true) {
                    log::debug("the graphics device is gone");
                    unsafe {
                        SetTimer(Some(self.hwnd()), TIMER_GPU, GPU_CHECK_MS, None);
                    }
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_GPU => {
                self.on_gpu_timer();
                Some(LRESULT(0))
            }
            WM_APP_FRAME => {
                self.glide_frame();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_AREA => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_AREA);
                }
                self.follow_work_area();
                None
            }
            WM_TIMER if wparam.0 == TIMER_IDLE => {
                // The next minute (redrawing sets the timer again).
                self.redraw();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_KEEP => {
                self.on_keep();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_READY || wparam.0 == TIMER_TIDY => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), wparam.0);
                }
                let hwnd = self.tx.hwnd();
                for p in self.panels.iter_mut() {
                    if wparam.0 == TIMER_TIDY {
                        p.put_away();
                    } else {
                        p.prepare(&mut Ctx { cfg: &self.cfg.current, tx: &self.tx, hwnd, dev: &self.dev });
                    }
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_REST => {
                // Open again: it rests once it is closed.
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_REST);
                }
                if self.size != SizeClass::Expanded {
                    self.dev.rest();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_LYRIC => {
                // One-shot: kill immediately; redraw arms the next boundary if still needed.
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_LYRIC);
                }
                if self.size == SizeClass::Music && !self.paused && self.presence != Presence::Hidden {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_GLINT => {
                self.glint_frame();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_CONTENT => {
                self.show_closed_content();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_LOOK => {
                self.quick_looks = self.quick_looks.saturating_sub(1);
                if self.quick_looks == 0 {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_LOOK);
                    }
                }
                self.on_foreground();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_RECHECK => {
                self.recheck_looks = self.recheck_looks.saturating_sub(1);
                if self.recheck_looks == 0 {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_RECHECK);
                    }
                }
                self.on_foreground();
                taskbar::look_if_gone();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SETTLE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SETTLE);
                }
                foreground::refresh_hook();
                self.on_foreground();
                taskbar::on_foreground();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_DAILY => {
                self.route_to_panels(&AppEvent::DailyWallpaper);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_CLIP => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_CLIP);
                }
                self.route_to_panels(&AppEvent::ClipboardChanged);
                if self.cfg.current.popups.copied {
                    if let Some(what) = crate::clipboard::watch::what(self.hwnd(), &self.cfg.current.clipboard.skip_apps) {
                        self.push_popup(PopupKind::Copied(what));
                    }
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POWER => {
                // What Windows measures comes a moment after the plug.
                self.power_looks += 1;
                let news = self.charge_stop.read();
                if news.is_some_and(|p| self.popups.renew(PopupKind::Power(p))) {
                    self.redraw();
                }
                if self.power_looks >= POWER_LOOKS {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_POWER);
                    }
                }
                Some(LRESULT(0))
            }
            WM_CHAR if self.size == SizeClass::Expanded => {
                let c = joined(&mut self.half_char, wparam.0 as u16);
                if c.is_some_and(|c| self.with_active(|p, ctx| p.on_char(c, ctx))) {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // A keyboard that composes shows what it puts together in a box of
            // its own, away from our drawn field. The box is turned off and
            // the composition is typed into the field as it changes.
            WM_IME_SETCONTEXT => {
                let lp = LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
                Some(unsafe { DefWindowProcW(self.hwnd(), msg, wparam, lp) })
            }
            WM_IME_STARTCOMPOSITION if self.size == SizeClass::Expanded => {
                self.ime_typed.clear();
                Some(LRESULT(0))
            }
            WM_IME_COMPOSITION if self.size == SizeClass::Expanded => {
                let flags = lparam.0 as u32;
                if flags & GCS_RESULTSTR.0 != 0 {
                    let done = ime_string(self.hwnd(), GCS_RESULTSTR);
                    self.ime_retype(&done);
                    self.ime_typed.clear();
                }
                if flags & GCS_COMPSTR.0 != 0 || flags & GCS_RESULTSTR.0 == 0 {
                    // Nothing named: the composition was taken back.
                    let now = if flags & GCS_COMPSTR.0 != 0 { ime_string(self.hwnd(), GCS_COMPSTR) } else { String::new() };
                    self.ime_retype(&now);
                }
                Some(LRESULT(0))
            }
            WM_IME_ENDCOMPOSITION if self.size == SizeClass::Expanded => {
                // Ended with nothing given: what was shown goes.
                self.ime_retype("");
                Some(LRESULT(0))
            }
            WM_APP_PREVIEW => {
                if let (Some(p), Some(s)) = (&mut self.preview, Signal::from_id(wparam.0)) {
                    p.on_signal(s, lparam, &self.dev, self.cfg.current.active_theme());
                }
                Some(LRESULT(0))
            }
            WM_APP_PICKER => {
                if let Some(s) = picker::Signal::from_id(wparam.0) {
                    self.on_picker(s, lparam);
                }
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                // Alt+F4 while typing in the island.
                self.collapse();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_KEYS => {
                self.update_hotkeys();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_SHOT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_SHOT);
                }
                self.take_shot(self.shot_for);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_PREVIEW => {
                if let Some(p) = &mut self.preview {
                    p.on_timer();
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                match Job::from_id(wparam.0) {
                    Some(Job::Search) if self.picker.is_none() => self.toggle_search(),
                    Some(Job::Screenshot) => self.take_shot(tools::Take::Area),
                    Some(Job::ToggleIsland) if self.picker.is_none() => self.toggle_island(),
                    _ => {}
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN if self.size == SizeClass::Expanded => {
                let key = VIRTUAL_KEY(wparam.0 as u16);
                if self.with_active(|p, ctx| p.on_key(key, ctx)) {
                    self.redraw();
                } else if key == VK_ESCAPE {
                    self.collapse();
                }
                Some(LRESULT(0))
            }
            // Alt let go after Alt+Space: no menu to go into.
            WM_SYSKEYUP | WM_SYSCHAR if self.size == SizeClass::Expanded => Some(LRESULT(0)),
            // Sideways (a tilted wheel, two fingers on a touchpad) goes from tab
            // to tab anywhere on the island: right is the next one.
            WM_MOUSEHWHEEL if self.size == SizeClass::Expanded => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let delta = self.swipe.turn(delta, Self::now_ms(), crate::ui::tabs::content_follows_fingers);
                self.turn_tabs(delta);
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL if self.size == SizeClass::Expanded => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                // The wheel tells where on the screen, everything else where in the window.
                let (sx, sy) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let s = self.monitor.scale;
                let (x, y) = ((sx - self.target_rect.left) as f32 / s, (sy - self.target_rect.top) as f32 / s);
                // Over the tabs it goes from tab to tab: down is the next one.
                if self.on_rail(x, y) {
                    self.turn_tabs(-delta);
                    return Some(LRESULT(0));
                }
                // Over a slider it turns that, and nothing scrolls.
                if let Some(draw) = self.panels[self.active].on_turn(x, y, delta) {
                    if draw {
                        self.redraw();
                    }
                    return Some(LRESULT(0));
                }
                self.panels[self.active].on_hover(x, y);
                if let Some(info) = self.scroll.filter(|i| i.over(x, y)).filter(|_| self.panels[self.active].smooth_wheel() && crate::ui::hover::animations_on()) {
                    // The tab glides to where the turn takes it; a turn in the
                    // middle of a glide carries on from the speed it has.
                    if !self.glide.moving() {
                        self.glide.jump(info.offset);
                    }
                    if info.bar {
                        self.glide.wheel(delta, info.step * crate::ui::glide::BOOST, info.max());
                    } else {
                        // Pages (months, Quick Controls' tiles) snap one by one.
                        self.glide.wheel_pages(delta, info.step, info.max(), crate::ui::glide::now_ms());
                    }
                    self.start_glide();
                    return Some(LRESULT(0));
                }
                if self.panels[self.active].on_wheel(delta) {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.touch.is_some() => {
                // A finger still down keeps the island open.
                self.collapse_pending = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                let (x, y) = self.dip_from_lparam(lparam);
                let notches = self.touch.as_mut().map_or(0, |t| t.move_to(x, y));
                if notches != 0 && !self.on_rail(x, y) {
                    self.panels[self.active].on_hover(x, y);
                    if self.panels[self.active].on_wheel(notches) {
                        self.redraw();
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.press.is_some() => {
                let (x, y) = self.dip_from_lparam(lparam);
                if let Some((_, _, a)) = self.press.take_if(|(px, py, _)| (x - *px).hypot(y - *py) >= DRAG_START_DIP) {
                    self.panel_action(&a);
                }
                Some(LRESULT(0))
            }
            // Taken away (another window came up): no button-up follows.
            WM_CAPTURECHANGED => {
                self.end_tab_drag();
                if std::mem::take(&mut self.pressed_in) && self.with_active(|p, ctx| p.on_press_end(false, ctx)) {
                    self.redraw();
                }
                self.dragging = None;
                self.bar_drag = None;
                self.press = None;
                // A finger kept the island open; with it gone, close as a
                // pointer that left would.
                if self.touch.take().is_some() && !self.cursor_inside() {
                    self.schedule_collapse();
                }
                None
            }
            WM_MOUSEMOVE if self.tab_drag.is_some() => {
                let at = self.dip_from_lparam(lparam);
                self.drag_tab(at);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.pressed_in => {
                let (x, y) = self.dip_from_lparam(lparam);
                self.panels[self.active].on_press_move(x, y);
                self.redraw();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE if self.dragging.is_some() => {
                let (x, _) = self.dip_from_lparam(lparam);
                self.drag_to(x, false);
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                self.collapse_pending = false;
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                self.track_leave();
                if self.size == SizeClass::Expanded && !touch::from_finger() {
                    let (x, y) = self.dip_from_lparam(lparam);
                    self.hover.set_pointer(Some((x, y)));
                    if self.panels[self.active].on_point(Some((x, y))) {
                        self.redraw();
                    }
                    self.apply_hover();
                    // The pointer over a scrolling tab shows its bar.
                    if self.scroll.is_some_and(|i| i.over(x, y)) && Self::now_ms().saturating_sub(self.bar_woke) > BAR_WAKE_MS {
                        self.sync_scrollbar(self.scroll, true);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking_leave = false;
                self.hover.set_pointer(None);
                if self.size == SizeClass::Expanded && self.panels[self.active].on_point(None) {
                    self.redraw();
                }
                self.apply_hover();
                self.schedule_collapse();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_COLLAPSE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd()), TIMER_COLLAPSE);
                }
                self.collapse_pending = false;
                if self.tab_drag.is_none() && self.bar_drag.is_none() && !self.cursor_inside()
                    && !self.held()
                {
                    self.collapse();
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POLL => {
                self.on_poll();
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_POPUP => {
                self.show_current_popup();
                Some(LRESULT(0))
            }
            WM_INPUT => {
                if let Some(on) = sources::caps_lock_from_raw_input(lparam) {
                    self.on_event(AppEvent::CapsLock(on));
                }
                // DefWindowProc must still run for WM_INPUT cleanup.
                None
            }
            WM_POWERBROADCAST => {
                if wparam.0 == PBT_APMPOWERSTATUSCHANGE {
                    self.on_power();
                }
                if crate::controls::system::saver_from_broadcast(wparam, lparam) {
                    self.glass_may_change();
                }
                if let Some(b) = sources::brightness_from_broadcast(wparam, lparam) {
                    if self.brightness_primed {
                        self.on_event(AppEvent::Brightness(b));
                    }
                    self.brightness_primed = true;
                }
                Some(LRESULT(1))
            }
            WM_LBUTTONUP if self.size.is_popup() => {
                if let Some((id, name)) = app_of_popup(self.popups.current(Self::now_ms())) {
                    // Checked and opened as a shell item, never as a command line.
                    crate::search::running::go_to(id, name);
                    self.waiting.extend(self.popups.clear());
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
                    }
                    // The app is coming: the island doesn't open under the pointer.
                    self.dwell.block_until_leave();
                    self.close_popup();
                } else if let Some(PopupKind::Did { undo, .. }) = self.popups.current(Self::now_ms()).filter(|p| takes_clicks(Some(p))) {
                    crate::jobs::run::go(undo.clone(), None, true, self.tx.clone());
                    self.waiting.extend(self.popups.clear());
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd()), TIMER_POPUP);
                    }
                    self.dwell.block_until_leave();
                    self.close_popup();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP if self.size != SizeClass::Expanded => {
                let (x, y) = self.island_px(lparam);
                if !opens_on_hover(self.cfg.current.island.open_on) && !self.idle_hidden() && !self.shrinking
                    && (0..self.target_rect.width()).contains(&x) && (0..self.target_rect.height()).contains(&y)
                {
                    self.open_from_closed();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.tab_drag.is_some() {
                    // Saved before letting go, as with sliders below.
                    let moved = self.end_tab_drag();
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if !moved {
                        let (x, y) = self.island_px(lparam);
                        self.on_click(x, y);
                    } else if !self.cursor_inside() {
                        self.schedule_collapse();
                    }
                    return Some(LRESULT(0));
                }
                if let Some(t) = self.touch.take() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let (x, y) = self.dip_from_lparam(lparam);
                    let lift = t.lift(x, y);
                    match lift {
                        Lift::Tap => {}
                        Lift::NextTab => self.turn_tabs(WHEEL_NOTCH),
                        Lift::PreviousTab => self.turn_tabs(-WHEEL_NOTCH),
                        Lift::Close => self.collapse(),
                        Lift::Nothing => {}
                    }
                    // The finger held the close back; lifted off the island,
                    // it closes as a pointer that left would.
                    if !matches!(lift, Lift::Close) && !self.cursor_inside() {
                        self.schedule_collapse();
                    }
                    if t.moved() {
                        self.press = None;
                        return Some(LRESULT(0));
                    }
                }
                if self.dragging.is_some() {
                    // Finished before letting go: that runs WM_CAPTURECHANGED
                    // at once, which drops the drag.
                    let (x, _) = self.dip_from_lparam(lparam);
                    self.drag_to(x, true);
                    self.dragging = None;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    return Some(LRESULT(0));
                }
                self.press = None;
                if std::mem::take(&mut self.pressed_in) {
                    let redraw = self.with_active(|p, ctx| p.on_press_end(true, ctx));
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if redraw {
                        self.redraw();
                    }
                    return Some(LRESULT(0));
                }
                let (x, y) = self.island_px(lparam);
                self.on_click(x, y);
                Some(LRESULT(0))
            }
            WM_TIMER if wparam.0 == TIMER_TICK => {
                if self.size == SizeClass::Expanded {
                    self.redraw();
                }
                Some(LRESULT(0))
            }
            // The tray icon's menu, also when that icon is hidden.
            WM_RBUTTONUP => {
                if !self.show_panel_menu(lparam) {
                    self.show_app_menu();
                }
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let mouse = (lparam.0 as u32) & 0xFFFF;
                if mouse == WM_RBUTTONUP || mouse == WM_LBUTTONUP {
                    self.show_app_menu();
                }
                Some(LRESULT(0))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.picker = None;
                self.refresh_monitor();
                self.on_foreground();
                taskbar::on_displays_changed();
                Some(LRESULT(0))
            }
            m if m == self.taskbar_created && m != 0 => {
                self.tray.readd();
                popup::osd::watch();
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        crate::lineup::shutdown();
        taskbar::shutdown();
        tools::convert::end();
        foreground::stop();
        popup::osd::stop();
        if let Some(h) = self.brightness.take() {
            sources::unregister_brightness(h);
        }
        if !self.mutex.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.mutex);
            }
        }
    }
}

/// The composing keyboard's string of this kind (what it is putting
/// together, or what it gives).
fn ime_string(hwnd: HWND, kind: IME_COMPOSITION_STRING) -> String {
    unsafe {
        let ctx = ImmGetContext(hwnd);
        if ctx.is_invalid() {
            return String::new();
        }
        let bytes = ImmGetCompositionStringW(ctx, kind, None, 0);
        let mut buf = vec![0u16; (bytes.max(0) as usize).div_ceil(2)];
        if !buf.is_empty() {
            ImmGetCompositionStringW(ctx, kind, Some(buf.as_mut_ptr().cast()), bytes as u32);
        }
        let _ = ImmReleaseContext(hwnd, ctx);
        String::from_utf16_lossy(&buf)
    }
}

/// How to get from what is typed (`shown`) to `want`: how many characters
/// to take back, then what to type. Only the part that differs is redone.
fn ime_steps(shown: &str, want: &str) -> (usize, String) {
    let same = shown.chars().zip(want.chars()).take_while(|(a, b)| a == b).count();
    (shown.chars().count() - same, want.chars().skip(same).collect())
}

/// The character a `WM_CHAR` completes: some (emoji) come as two.
fn joined(half: &mut Option<u16>, unit: u16) -> Option<char> {
    let first = half.take();
    if (0xD800..0xDC00).contains(&unit) {
        *half = Some(unit);
        return None;
    }
    char::decode_utf16(first.into_iter().chain([unit])).last()?.ok()
}

fn choose_monitor(cfg: &Config) -> Option<MonitorInfo> {
    let list = monitors::enumerate();
    let cursor = monitors::cursor_monitor().map(|m| m.id);
    let m = monitors::pick_monitor(cfg.general.follow, cfg.general.fixed_monitor.as_deref(), cursor.as_deref(), &list).cloned();
    #[cfg(test)]
    if tests::OUT_OF_SIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        const FAR: i32 = -30_000;
        return m.map(|m| MonitorInfo { rect: RectI { left: FAR, right: FAR + m.rect.width(), top: FAR, bottom: FAR + m.rect.height() }, ..m });
    }
    m
}

/// Opens config.toml in the default editor, creating an empty one if missing.
fn open_settings_file() {
    let path = config::config_path();
    if !path.exists() {
        let _ = std::fs::write(&path, "# Browline settings. Empty = all defaults. See README for every option.\n");
    }
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

/// `WM_SETTINGCHANGE` says "ImmersiveColorSet" when Windows' colours change.
fn colours_changed(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    unsafe { windows::core::PCWSTR(lparam.0 as *const u16).to_string().is_ok_and(|s| s == "ImmersiveColorSet") }
}

/// Loads config at startup; on error returns defaults plus the error.
pub fn load_startup_config() -> (Config, Option<config::ConfigError>) {
    match config::parse(&read_config_text()) {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    }
}

/// The clip and mouse messages both use pixels from the window's top-left.
fn island_region(target: RectI, window: RectI) -> RectI {
    RectI { left: target.left - window.left, top: target.top - window.top, right: target.right - window.left, bottom: target.bottom - window.top }
}

/// Whether popups, expanding the island, Quick Controls and volume-key capture
/// are allowed: blocked while paused or in fullscreen suppression (`Hidden` or
/// clock-only `FullscreenClock`).
fn allows_island_action(paused: bool, presence: Presence) -> bool {
    !paused && !presence.blocks_island()
}

/// Whether the cursor poll runs: while the island shows, and while a
/// fullscreen app hides it on one screen, so it can follow the cursor to another.
fn polls(shown: bool, paused: bool, presence: Presence, follow: bool, monitors: usize) -> bool {
    shown || (!paused && presence == Presence::Hidden && follow && monitors > 1)
}

/// Where the pointer is on the screen (px).
fn pointer() -> Option<(i32, i32)> {
    #[cfg(test)]
    if let Some(p) = *tests::POINTER.lock().unwrap() {
        return Some(p);
    }
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.is_ok().then_some((p.x, p.y))
}

/// The tab to open with `active` last used, and whether the calendar stands
/// in for Music: it does while nothing plays, until music is back.
fn first_tab(active: usize, music: Option<usize>, calendar: Option<usize>, playing: bool, stood_in: bool) -> (usize, bool) {
    match (music, calendar) {
        (Some(m), Some(c)) if active == m && !playing => (c, true),
        (Some(m), Some(c)) if active == c && playing && stood_in => (m, false),
        _ => (active, stood_in),
    }
}

/// What a click on the dock's battery opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ControlsAction {
    /// The notch, on its Quick Controls tab.
    Notch,
    /// Windows' quick settings (Win+A).
    WindowsQuickSettings,
}

/// `notch_can`: the notch has its Quick Controls tab and can open now.
fn controls_action(notch_can: bool) -> ControlsAction {
    if notch_can { ControlsAction::Notch } else { ControlsAction::WindowsQuickSettings }
}

/// The music's colour the island takes (`[music] tint`): closed only, so
/// the open island's text stays easy to read whatever the colour.
/// Whether the island is solid: asked for, and closed (open, it stays glass).
fn solid_closed(on: bool, size: SizeClass) -> bool {
    on && size != SizeClass::Expanded
}

/// `theme` with its tint as one solid colour.
fn solid_of(theme: crate::config::Theme) -> crate::config::Theme {
    let crate::config::Rgba(r, g, b, _) = theme.tint;
    crate::config::Theme { backdrop: crate::config::Backdrop::Solid, tint: crate::config::Rgba(r, g, b, 0xFF), ..theme }
}

/// The thin line's glow: the music's colour, only when the island is asked
/// to take it (Settings, Music); otherwise it keeps its own colour.
fn slim_glow(music: Option<crate::config::Rgba>, on: bool) -> Option<crate::config::Rgba> {
    music.filter(|_| on)
}

/// The rim round the thin line, whatever the theme.
const LINE_RIM: crate::config::Rgba = crate::config::Rgba(0x12, 0x12, 0x14, 0xFF);

/// The thin line that stays of the island: bright, for dark windows, with a
/// dark rim, for light ones.
fn draw_line(p: &mut Painter, r: RectF, c: crate::config::Rgba) {
    p.block(r, LINE_RIM);
    p.block(RectF { x: r.x + 1.0, w: r.w - 2.0, h: r.h - 1.0, ..r }, config::accent::readable_on(c, LINE_RIM));
}

fn left_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // Asked for the button itself, whichever hand it is for.
    let key = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
    let state = unsafe { GetAsyncKeyState(i32::from(key.0)) };
    state < 0
}

/// One look at the mouse: whether something may be carried (the button is
/// held since before the pointer came), and whether the island takes it.
fn drop_step(carrying: bool, inside: bool, held: bool, can: bool) -> (bool, bool) {
    let carrying = held && (carrying || !inside);
    (carrying, can && carrying && inside)
}

/// Whether a mouse button is down, or was since the last time this was asked.
fn mouse_used() -> bool {
    #[cfg(test)]
    if tests::POINTER.lock().unwrap().is_some() {
        return false;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON};
    // All of them, each time: asking is what resets it.
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|k| unsafe { GetAsyncKeyState(i32::from(k.0)) } != 0).contains(&true)
}

fn music_colour(live: Option<crate::config::Rgba>, on: bool, size: SizeClass) -> Option<crate::config::Rgba> {
    live.filter(|_| on && size != SizeClass::Expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole app for real, opened, its tabs turned quickly, and closed:
    /// what each step does to the memory. Nothing of the installed app's is
    /// touched: the dock, the keys and the popups are off, and the data goes
    /// beside the test. Run:
    /// cargo test --release live_memory_of_the_tabs -- --ignored --nocapture
    #[test]
    #[ignore = "opens an island for a minute"]
    fn live_memory_of_the_tabs() {
        use crate::render::device::tests::memory;
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SendMessageW};
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let mut cfg = Config::default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            copied: false,
            power: false,
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, memory: false, heat: false, duration_ms: 1500,
        };
        println!("at first: {}", memory());
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA) as *mut App) };
        wait(3000);
        println!("started: {}", memory());
        let keep = || app().hold = Some(Hold::while_asked());
        app().expand();
        keep();
        wait(1500);
        println!("opened: {}", memory());
        let n = app().panels.len();
        for i in 0..n {
            let id = app().panels[i].id();
            if app().size != SizeClass::Expanded {
                app().expand();
            }
            app().select_tab(id);
            let mut most = (0.0f32, 0);
            for at in 0..75 {
                wait(20);
                let mb = memory().split(' ').nth(1).and_then(|v| v.parse().ok()).unwrap_or(0.0);
                if mb > most.0 {
                    most = (mb, at * 20);
                }
            }
            println!("{id:?}: {} (most {} MB after {} ms)", memory(), most.0, most.1);
        }
        let flush = || unsafe {
            let c = app().dev.d3d.GetImmediateContext().unwrap();
            c.ClearState();
            c.Flush();
            app().dev.rest();
        };
        let open = || {
            if app().size != SizeClass::Expanded {
                app().expand();
            }
        };
        flush();
        println!("flushed: {}", memory());
        for id in [PanelId::Notes, PanelId::Music, PanelId::Search, PanelId::Calendar, PanelId::Widgets, PanelId::Wallpapers, PanelId::Tools, PanelId::Shelf, PanelId::TaskMgr, PanelId::ScreenTime, PanelId::Clipboard, PanelId::Notifications, PanelId::Controls] {
            for _ in 0..40 {
                open();
                app().select_tab(PanelId::Todo);
                wait(50);
                open();
                app().select_tab(id);
                wait(50);
            }
            wait(500);
            flush();
            println!("to {id:?} and back 40 times: {}", memory());
        }
        let turn = |by: i16| unsafe { SendMessageW(hwnd, WM_MOUSEHWHEEL, Some(WPARAM((by as u16 as usize) << 16)), Some(LPARAM(0))) };
        for round in 1..=4 {
            for k in 0..60 {
                // The pointer isn't there, so it closes now and then.
                if app().size != SizeClass::Expanded {
                    app().expand();
                }
                turn(if (k / (n - 1)) % 2 == 0 { -120 } else { 120 });
                wait(60);
            }
            println!("turned {} times: {} (open {})", round * 60, memory(), app().size == SizeClass::Expanded);
            flush();
            println!("   flushed: {}", memory());
        }
        app().hold = None;
        app().collapse();
        wait(1000);
        println!("closed: {}", memory());
        wait(17_000);
        println!("rested: {}", memory());
        unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd).unwrap() };
    }

    /// The island's window far outside every screen, for tests that need the
    /// whole app but must not show anything.
    pub static OUT_OF_SIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Where the pointer is for a test; `None`: where it really is.
    pub static POINTER: std::sync::Mutex<Option<(i32, i32)>> = std::sync::Mutex::new(None);

    /// How soon the notch answers a pointer that comes and goes, one that
    /// turns back, and one still on the button that opened it. The app is
    /// out of sight and the pointer made up: the real one is left alone.
    #[test]
    #[ignore = "runs the whole app out of sight"]
    fn live_how_soon_the_notch_answers() {
        use std::time::Instant;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetWindowLongPtrW, MSG, PM_REMOVE, PeekMessageW};
        OUT_OF_SIGHT.store(true, std::sync::atomic::Ordering::Relaxed);
        let point = |p: (i32, i32)| *POINTER.lock().unwrap() = Some(p);
        let away = (-29_800, -29_100);
        point(away);
        let pump = || {
            let mut m = MSG::default();
            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                let t = Instant::now();
                unsafe { DispatchMessageW(&m) };
                let ms = t.elapsed().as_millis();
                if ms > 40 {
                    println!("held up {ms} ms by message {:#x} {}", m.message, m.wParam.0);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        let wait = |ms: u64| {
            let end = Instant::now() + std::time::Duration::from_millis(ms);
            while Instant::now() < end {
                pump();
            }
        };
        let mut cfg = Config::default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.panels.retain(|p| p != PanelId::Clipboard.config_name() && p != PanelId::Notifications.config_name());
        cfg.popups = crate::config::PopupsCfg {
            copied: false, power: false, volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false,
            notifications: false, wifi: false, memory: false, heat: false, duration_ms: 1500,
        };
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App) };
        assert!(app().window_rect.left < -20_000);
        // How long until it is open, or closed (ms).
        let until = |open: bool| {
            let t = Instant::now();
            while (app().size == SizeClass::Expanded) != open {
                assert!(t.elapsed().as_secs() < 3, "open: {open}, never");
                pump();
            }
            t.elapsed().as_secs_f64() * 1000.0
        };
        let on = || {
            let r = app().target_rect;
            ((r.left + r.right) / 2, r.top + 1)
        };
        wait(1_000);
        let (mut opens, mut closes) = (Vec::new(), Vec::new());
        for k in 0..24 {
            // Seen on its way, 60 px below, as a hand would have it.
            let (x, y) = on();
            for step in (1..=4).rev() {
                point((x, y + step * 60));
                wait(12);
            }
            wait(k % 7);
            point((x, y));
            opens.push(until(true));
            wait(200);
            point(away);
            closes.push(until(false));
            wait(250);
        }
        println!("first: opens after {:.0} ms, closes after {:.0} ms", opens[0], closes[0]);
        for (what, v) in [("opens", &mut opens), ("closes", &mut closes)] {
            v.sort_by(f64::total_cmp);
            println!("{what}: middle {:.0} ms, longest {:.0} ms", v[v.len() / 2], v[v.len() - 1]);
        }
        // Opens (and is then on its way at once) and closes in time.
        assert!(opens[opens.len() / 2] <= 100.0 && closes[closes.len() / 2] <= 100.0);

        // A jump from far away, without a look on the way.
        let mut far = Vec::new();
        for _ in 0..8 {
            wait(400);
            point(on());
            far.push(until(true));
            wait(150);
            point(away);
            until(false);
        }
        far.sort_by(f64::total_cmp);
        println!("from far in one leap: middle {:.0} ms, longest {:.0} ms", far[4], far[7]);

        // Turned back while it closes: it opens again at once.
        wait(400);
        point(on());
        until(true);
        wait(200);
        let inside = (app().target_rect.left + 40, app().target_rect.bottom - 20);
        point(away);
        until(false);
        wait(40);
        point(inside);
        let caught = until(true);
        println!("caught while closing: {caught:.0} ms");
        assert!(caught < 60.0);
        point(away);
        until(false);
        // Long closed, the same place is nothing.
        wait(400);
        point(inside);
        wait(400);
        assert_eq!(app().size == SizeClass::Expanded, false);

        // Opened by a button: it stays while the pointer is on it, and closes
        // about a second after.
        let button = RectI { left: -29_400, top: -29_050, right: -29_350, bottom: -29_000 };
        point((-29_380, -29_020));
        app().tx.send(AppEvent::OpenControls(Click { at: App::now_ms(), from: button }));
        until(true);
        wait(6_500);
        assert_eq!(app().open_tab(), Some(PanelId::Controls), "past the old five seconds");
        point((-29_000, -29_020));
        let left = until(false);
        println!("closes {left:.0} ms after the pointer left the button");
        assert!((900.0..1_400.0).contains(&left));
        *POINTER.lock().unwrap() = None;
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    /// How long the app is held up by opening and closing, tab by tab, for
    /// the first time and later. Nothing shows, and no key or pointer is
    /// used. The clipboard is left alone.
    #[test]
    #[ignore = "runs the whole app out of sight"]
    fn live_opening_out_of_sight() {
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetWindowLongPtrW, MSG, PM_REMOVE, PeekMessageW};
        OUT_OF_SIGHT.store(true, std::sync::atomic::Ordering::Relaxed);
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        };
        let mut cfg = Config::default();
        cfg.taskbar.enabled = false;
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.panels.retain(|p| p != PanelId::Clipboard.config_name() && p != PanelId::Notifications.config_name());
        cfg.popups = crate::config::PopupsCfg {
            copied: false, power: false, volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false,
            notifications: false, wifi: false, memory: false, heat: false, duration_ms: 1500,
        };
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        let app = || unsafe { &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App) };
        assert!(app().window_rect.left < -20_000);
        wait(1500);
        for round in ["first", "second", "rested"] {
            println!("-- {round}");
            if round == "rested" {
                app().dev.rest();
            }
            for i in 0..app().panels.len() {
                app().active = i;
                app().expand();
                app().hold = Some(Hold::while_asked());
                wait(300);
                app().collapse();
                wait(250);
            }
        }
        // Win+A, again and again, also after the notch closed by itself.
        for (i, open) in [true, false, true, false, true].into_iter().enumerate() {
            app().tx.send(taskbar::numkeys::win_a_now());
            wait(300);
            assert_eq!(app().open_tab(), open.then_some(PanelId::Controls), "press {i}");
        }
        app().collapse();
        wait(300);
        app().tx.send(taskbar::numkeys::win_a_now());
        wait(300);
        assert_eq!(app().open_tab(), Some(PanelId::Controls), "after it closed by itself");
        app().collapse();
        wait(600);
        // Clicks that all waited while something held the app up.
        let send = |ago: u64| app().tx.send(AppEvent::OpenControls(Click { at: App::now_ms() - ago, from: RectI::default() }));
        for clicks in [&[3_000u64, 1_000][..], &[3_000, 2_000, 1_000], &[300, 100]] {
            assert_eq!(app().open_tab(), None);
            // Closed for longer than the oldest click has waited.
            wait(clicks[0] + 100);
            clicks.iter().for_each(|ago| send(*ago));
            wait(300);
            assert_eq!(app().open_tab(), Some(PanelId::Controls), "{clicks:?} opens it once");
            // A slow second click closes it.
            wait(600);
            send(0);
            wait(300);
            assert_eq!(app().open_tab(), None);
            wait(600);
        }
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    /// How long the app and each tab at first take: the first and the second
    /// time, and after a rest. Like `live_memory_of_the_tabs`, nothing of the
    /// installed app's is touched. Run:
    /// cargo test --release live_speed_of_the_tabs -- --ignored --nocapture
    #[test]
    #[ignore = "opens an island for half a minute"]
    fn live_speed_of_the_tabs() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GWLP_USERDATA, GetWindowLongPtrW, MSG, PM_REMOVE, PeekMessageW};
        let pump = || {
            let mut m = MSG::default();
            while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&m) };
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        let wait = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                pump();
            }
        };
        let mut cfg = Config::default();
        cfg.preview.enabled = false;
        cfg.general.updates = false;
        cfg.general.show_tray_icon = false;
        cfg.popups = crate::config::PopupsCfg {
            volume: false, mic: false, caps_lock: false, brightness: false, bluetooth: false, bluetooth_gone: false, notifications: false, wifi: false, memory: false, ..cfg.popups
        };
        let _queue = crate::ui_thread().unwrap();
        let hwnd = overlay::create().unwrap();
        let (tx, rx) = EventSender::new(hwnd);
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f32() * 1000.0;
        let t = std::time::Instant::now();
        overlay::attach(hwnd, Box::new(App::new(cfg, tx, rx, HANDLE::default()).unwrap()));
        println!("app ready: {:.0} ms", ms(t));
        let app = || unsafe { &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App) };
        wait(8000);
        let n = app().panels.len();
        for round in ["first", "second", "rested"] {
            if round == "rested" {
                app().dev.rest();
            }
            app().hold = None;
            app().collapse();
            wait(500);
            for i in 0..n {
                let mut t = std::time::Instant::now();
                if app().size == SizeClass::Expanded {
                    let id = app().panels[i].id();
                    app().select_tab(id);
                } else {
                    app().active = i;
                    app().tell_near();
                    wait(350);
                    t = std::time::Instant::now();
                    app().expand();
                }
                app().hold = Some(Hold::while_asked());
                let drawn = ms(t);
                while app().panels[i].waits() && ms(t) < 5000.0 {
                    pump();
                }
                println!("{round} {:?}: drawn {drawn:.1} ms, filled {:.0} ms", app().panels[i].id(), ms(t));
                wait(700);
            }
        }
        unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    fn only_the_closed_island_catches_clicks_inside_the_larger_window() {
        let frame = RectI { left: -1240, top: 50, right: -680, bottom: 318 };
        let pill = RectI { left: -1060, top: 58, right: -860, bottom: 92 };
        let region = island_region(pill, frame);
        assert_eq!(region, RectI { left: 180, top: 8, right: 380, bottom: 42 });
        assert!(region.contains(180, 8) && region.contains(379, 41));
        assert!(!region.contains(179, 8) && !region.contains(380, 8));
        assert!(!region.contains(180, 7) && !region.contains(180, 42));
    }

    #[test]
    fn fullscreen_clock_suppresses_popups_expansion_controls_and_volume_keys() {
        assert!(allows_island_action(false, Presence::Normal));
        assert!(allows_island_action(false, Presence::Slim));
        assert!(!allows_island_action(false, Presence::Hidden));
        assert!(!allows_island_action(false, Presence::FullscreenClock));
        assert!(!allows_island_action(true, Presence::Normal));
        assert_eq!(controls_action(allows_island_action(false, Presence::FullscreenClock)), ControlsAction::WindowsQuickSettings);
    }

    #[test]
    fn only_what_is_carried_in_from_outside_can_be_dropped_on_the_closed_island() {
        assert_eq!(drop_step(false, true, true, true), (false, false), "a press on it");
        let (carrying, takes) = drop_step(false, false, true, true);
        assert!(carrying && !takes);
        assert_eq!(drop_step(carrying, true, true, true), (true, true));
        assert_eq!(drop_step(carrying, true, true, false), (true, false), "no tab for files");
        assert_eq!(drop_step(true, true, false, true), (false, false), "let go");
    }

    #[test]
    fn a_fullscreen_hidden_island_still_follows_the_cursor() {
        // Shown: always polls; paused: never; hidden on one of two screens: polls to follow.
        assert!(polls(true, false, Presence::Normal, false, 1));
        assert!(polls(false, false, Presence::Hidden, true, 2));
        assert!(!polls(false, true, Presence::Hidden, true, 2));
        assert!(!polls(false, true, Presence::Normal, true, 2));
        assert!(!polls(false, false, Presence::Hidden, false, 2));
        assert!(!polls(false, false, Presence::Hidden, true, 1));
    }

    #[test]
    fn a_composition_is_retyped_only_where_it_changed() {
        // Telex: "vie" then "viee" shows "viê", then "vieet" gives "viêt".
        assert_eq!(ime_steps("", "vie"), (0, "vie".into()));
        assert_eq!(ime_steps("vie", "viê"), (1, "ê".into()));
        assert_eq!(ime_steps("viê", "viêt"), (0, "t".into()));
        assert_eq!(ime_steps("viêt", "việt"), (2, "ệt".into()));
        assert_eq!(ime_steps("việt", ""), (4, String::new()));
        assert_eq!(ime_steps("abc", "abc"), (0, String::new()));
    }

    #[test]
    fn the_unread_badge_is_a_small_pill_centred_on_its_line() {
        // Smaller than the old 11 pt dot's line, round for one digit.
        let one = strip_badge_rect(10.0, 17.0, 5.0);
        assert_eq!((one.w, one.h), (STRIP_BADGE_H, STRIP_BADGE_H));
        assert!((one.y + one.h / 2.0 - 17.0).abs() < 0.01);
        let two = strip_badge_rect(10.0, 17.0, 11.0);
        assert!(two.w > two.h, "\"9+\" is a pill");
        assert_eq!(two.x, 10.0);
    }

    #[test]
    fn the_island_comes_to_the_front_when_it_opens_or_shows_a_popup() {
        // A top dock that slid out (or Windows' taskbar) may be in front of
        // it by now; Store review: it opened behind a taskbar on top.
        assert!(comes_to_front(SizeClass::Expanded, false));
        assert!(comes_to_front(SizeClass::Popup, false));
        assert!(comes_to_front(SizeClass::Level, false));
        assert!(!comes_to_front(SizeClass::Collapsed, false), "closed, it stays put");
        assert!(!comes_to_front(SizeClass::Idle, false));
        assert!(!comes_to_front(SizeClass::Expanded, true), "never over a game holding the screen (#37)");
    }

    #[test]
    fn the_middle_of_the_music_island_shows_the_title_the_clock_or_nothing() {
        // With the title off, the clock may fill the empty middle.
        assert_eq!(live_middle(SizeClass::Music, true), LiveMiddle::Title);
        assert_eq!(live_middle(SizeClass::Music, false), LiveMiddle::Title);
        assert_eq!(live_middle(SizeClass::Collapsed, true), LiveMiddle::Clock);
        assert_eq!(live_middle(SizeClass::Collapsed, false), LiveMiddle::Empty);
    }

    #[test]
    fn the_clock_fits_between_the_cover_and_the_bars_of_the_closed_island() {
        let full = RectF { x: 0.0, y: 0.0, w: crate::config::IslandCfg::default().collapsed_w, h: 34.0 };
        let mid = live_title_area(full);
        let (k, _) = idle_fit(mid.w, 40.0, 30.0, 0.0);
        assert!(k >= IDLE_MIN_SCALE, "the time stays readable");
    }

    #[test]
    fn the_song_title_goes_between_the_cover_and_the_bars() {
        let full = RectF { x: 12.0, y: 0.0, w: 326.0, h: 34.0 };
        let t = live_title_area(full);
        assert!(t.x >= full.x + LIVE_PAD + LIVE_ART, "after the cover");
        assert!(t.x + t.w <= full.x + full.w - LIVE_PAD - LIVE_BARS_W, "before the bars");
        assert!(t.w > 200.0, "room for a title");
    }

    #[test]
    fn closed_music_subtitle_prefers_lyric_and_falls_back_to_artist() {
        let mut live = crate::panels::Live {
            coloured: true,
            art: None,
            color: crate::config::Rgba(0xFF, 0xFF, 0xFF, 0xFF),
            playing: true,
            title: "Song".into(),
            artist: "Artist".into(),
            lyric: Some("Current lyric line".into()),
            next_lyric_ms: Some(2_400),
            played: None,
        };
        assert_eq!(live_subtitle(&live), "Current lyric line");
        live.lyric = Some(String::new());
        assert_eq!(live_subtitle(&live), "Artist");
        live.lyric = None;
        assert_eq!(live_subtitle(&live), "Artist");
    }

    #[test]
    fn closed_lyric_timer_only_arms_while_closed_visible_and_playing() {
        let live = crate::panels::Live {
            coloured: true,
            art: None,
            color: crate::config::Rgba(0xFF, 0xFF, 0xFF, 0xFF),
            playing: true,
            title: "Song".into(),
            artist: "Artist".into(),
            lyric: Some("Line".into()),
            next_lyric_ms: Some(1_800),
            played: None,
        };
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Normal, Some(&live)), Some(1_800));
        assert_eq!(closed_lyric_delay(SizeClass::Expanded, false, Presence::Normal, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Collapsed, false, Presence::Normal, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Slim, false, Presence::Slim, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Music, true, Presence::Normal, Some(&live)), None);
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Hidden, Some(&live)), None);
        // The ring moves in between.
        let live = crate::panels::Live { played: Some((0.5, 1_200)), ..live };
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Normal, Some(&live)), Some(1_200));
        let live = crate::panels::Live { next_lyric_ms: None, ..live };
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Normal, Some(&live)), Some(1_200));
        let paused = crate::panels::Live { playing: false, ..live };
        assert_eq!(closed_lyric_delay(SizeClass::Music, false, Presence::Normal, Some(&paused)), None);
    }

    #[test]
    fn a_long_clock_shrinks_to_fit_then_lets_the_day_go() {
        // Fits: as it is.
        assert_eq!(idle_fit(150.0, 50.0, 40.0, 14.0), (1.0, true));
        // A little too long (Spanish "06:43 p. m." and "sab. 12 dic."): smaller.
        let (k, day) = idle_fit(164.0, 70.0, 62.0, 14.0);
        assert!(day && k < 1.0 && k >= IDLE_MIN_SCALE);
        assert!((70.0 + IDLE_GAP + 62.0 + 14.0) * k <= 164.0 - 2.0 * IDLE_PAD + 0.01);
        // Far too long: the day goes, the time and dot stay whole.
        assert_eq!(idle_fit(150.0, 70.0, 140.0, 14.0), (1.0, false));
        // Scaled clock uses scaled gap and padding, and still drops a very long day.
        assert_eq!(idle_fit_scaled(222.0, 75.0, 60.0, 0.0, IDLE_GAP * 1.5, IDLE_PAD * 1.5), (1.0, true));
        assert_eq!(idle_fit_scaled(222.0, 90.0, 180.0, 14.0, IDLE_GAP * 1.5, IDLE_PAD * 1.5), (1.0, false));
        // Only the time is wanted: no room is kept for a day.
        assert_eq!(idle_fit(150.0, 70.0, 0.0, 14.0), (1.0, false));
    }
    use crate::config::Rgba;

    #[test]
    fn the_tray_icon_can_be_hidden_with_or_without_the_dock() {
        let mut cfg = Config::default();
        cfg.general.show_tray_icon = false;
        // A right-click on the island has its menu.
        assert!(!tray_visible(&cfg));
        cfg.general.show_tray_icon = true;
        assert!(tray_visible(&cfg));
    }

    #[test]
    fn the_thin_line_takes_the_music_colour_only_when_asked() {
        let song = Rgba(0xE0, 0xE0, 0xE0, 0xFF);
        assert_eq!(slim_glow(Some(song), true), Some(Rgba(0xE0, 0xE0, 0xE0, 0xFF)));
        assert_eq!(slim_glow(Some(song), false), None, "off: the line keeps the island's own colour");
        assert_eq!(slim_glow(None, true), None, "nothing playing");
    }

    fn notice(aumid: &str) -> PopupKind {
        PopupKind::Notification { app: "App".into(), title: "Hi".into(), body: String::new(), aumid: aumid.into() }
    }

    #[test]
    fn a_notification_showing_opens_the_island_on_its_tab() {
        let ids = [PanelId::Music, PanelId::Notifications];
        assert_eq!(tab_on_open(Some(&notice("a.b")), &ids, 0), 1);
        assert_eq!(tab_on_open(Some(&PopupKind::Error("x".into())), &ids, 0), 0, "other popups keep the tab");
        assert_eq!(tab_on_open(None, &ids, 0), 0);
        assert_eq!(tab_on_open(Some(&notice("a.b")), &[PanelId::Music], 0), 0, "no tab to show it in");
    }

    #[test]
    fn a_click_on_a_notification_opens_the_app_it_came_from() {
        assert_eq!(app_of_popup(Some(&notice("com.squirrel.Discord.Discord"))), Some(("com.squirrel.Discord.Discord", "App")));
        assert_eq!(app_of_popup(Some(&notice(""))), None, "nothing known to open");
        assert_eq!(app_of_popup(Some(&PopupKind::Error("x".into()))), None);
        assert_eq!(app_of_popup(None), None);
    }

    #[test]
    fn the_docks_search_opens_then_closes_and_falls_back_to_windows() {
        // Paused, or a fullscreen app has the screen: Windows' own.
        assert!(!allows_island_action(false, Presence::Hidden) && !allows_island_action(true, Presence::Normal));
    }

    #[test]
    fn windows_quick_settings_on_the_battery_takes_the_controls_tab_off_the_island() {
        use crate::config::BatteryOpens;
        let mut cfg = Config::default();
        assert!(panel_ids(&cfg).contains(&PanelId::Controls));
        cfg.taskbar.battery = BatteryOpens::Windows;
        // With the dock off, the battery button isn't there: the tab stays.
        assert!(panel_ids(&cfg).contains(&PanelId::Controls));
        cfg.taskbar.enabled = true;
        let ids = panel_ids(&cfg);
        assert!(!ids.contains(&PanelId::Controls));
        assert_eq!(ids.len(), panel_ids(&Config::default()).len() - 1);
    }

    #[test]
    fn a_solid_closed_island_hides_what_is_behind_but_the_open_one_stays_glass() {
        use crate::config::{Backdrop, Rgba, Theme};
        for size in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed] {
            assert!(solid_closed(true, size));
            assert!(!solid_closed(false, size));
        }
        assert!(!solid_closed(true, SizeClass::Expanded));
        let glass = Theme { tint: Rgba(0x20, 0x30, 0x40, 0x80), ..Theme::default() };
        let s = solid_of(glass.clone());
        assert_eq!((s.backdrop, s.tint), (Backdrop::Solid, Rgba(0x20, 0x30, 0x40, 0xFF)));
        assert_eq!(s.text, glass.text);
    }

    #[test]
    fn the_music_colour_is_on_the_closed_island_only() {
        let c = Some(Rgba(250, 250, 250, 255));
        for size in [SizeClass::Slim, SizeClass::Idle, SizeClass::Collapsed, SizeClass::Level, SizeClass::Popup] {
            assert_eq!(music_colour(c, true, size), c, "{size:?}");
        }
        assert_eq!(music_colour(c, true, SizeClass::Expanded), None, "open, the text must stay easy to read");
        assert_eq!(music_colour(c, false, SizeClass::Collapsed), None, "not chosen");
        assert_eq!(music_colour(None, true, SizeClass::Collapsed), None);
    }

    #[test]
    fn the_calendar_stands_in_for_silent_music_only() {
        let (m, c) = (Some(0), Some(1));
        assert_eq!(first_tab(0, m, c, false, false), (1, true));
        assert_eq!(first_tab(1, m, c, true, true), (0, false));
        // Picked by hand, it stays; other tabs always do.
        assert_eq!(first_tab(1, m, c, true, false), (1, false));
        assert_eq!(first_tab(4, m, c, false, false), (4, false));
        assert_eq!(first_tab(0, m, None, false, false), (0, false));
    }

    #[test]
    fn battery_opens_the_notch_tab_or_windows_quick_settings() {
        assert_eq!(controls_action(true), ControlsAction::Notch);
        assert_eq!(controls_action(false), ControlsAction::WindowsQuickSettings);
    }

    #[test]
    fn characters_that_come_in_two_are_put_together() {
        let mut half = None;
        assert_eq!(joined(&mut half, u16::from(b'a')), Some('a'));
        assert_eq!(joined(&mut half, 0xD83D), None);
        assert_eq!(joined(&mut half, 0xDC4D), Some('👍'));
        assert_eq!(joined(&mut half, 0xD83D), None);
        assert_eq!(joined(&mut half, u16::from(b'b')), Some('b'));
        assert_eq!(joined(&mut half, 0xDC4D), None);
    }

    #[test]
    fn the_notch_and_its_slanted_ends_meet_on_a_whole_pixel() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.25] {
            let (_, edge, sh) = shape_of(&crate::config::IslandCfg::default(), SizeClass::Idle, scale);
            assert!(edge.is_some() && sh > 0.0 && sh.fract() == 0.0, "{scale}: {sh}");
        }
    }

    #[test]
    fn slim_line_redraws_when_the_music_colour_changes() {
        let (a, b) = (Some(Rgba(1, 2, 3, 255)), Some(Rgba(9, 9, 9, 255)));
        assert!(needs_redraw(SizeClass::Slim, true, a, b));
        assert!(needs_redraw(SizeClass::Slim, true, None, a));
        assert!(!needs_redraw(SizeClass::Slim, true, a, a));
        assert!(needs_redraw(SizeClass::Collapsed, true, a, a));
        assert!(!needs_redraw(SizeClass::Expanded, false, a, b));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_closed() {
        let theme = crate::config::Config::default().active_theme().clone();
        let dot = || Some(crate::panels::StripIndicator { glyph: '\u{E7E7}', color: theme.accent, badge: Some("3".into()) });
        let (none, half) = ([(0.0, theme.accent); 2], Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0xB0));
        let focus = [(1.0, half), (0.4, half)];
        for (name, lens, dot, time) in [
            ("closed", none, None, None),
            ("closed_unread", none, dot(), None),
            ("closed_timer", none, None, Some("24:59".to_string())),
            ("closed_both", none, dot(), Some("24:59".to_string())),
            ("closed_focus", focus, None, Some("8 min".to_string())),
            ("closed_gauges", gauges(0.62, Some(80), theme.accent), None, None),
            ("closed_gauges_warn", gauges(0.95, Some(15), theme.accent), None, None),
        ] {
            crate::ui::painter::shot::clear(name, 112, 30, |p| {
                draw_logo(p, RectF { x: 0.0, y: 0.0, w: 112.0, h: 30.0 }, &theme, lens, dot, time, None, 1.0);
            });
        }
        for t in [2, 4, 6, 8] {
            crate::ui::painter::shot::clear(&format!("closed_glint_{t}"), 112, 30, |p| {
                let at = draw_logo(p, RectF { x: 0.0, y: 0.0, w: 112.0, h: 30.0 }, &theme, none, None, None, None, 1.0);
                p.glasses_glint(at, t as f32 / 10.0);
            });
        }
        // The Dynamic Island while music plays; its bars move by themselves on
        // top of what is drawn, so they stand still here.
        let cfg = crate::config::parse("[island]\ndynamic_island = true\n").unwrap();
        assert_eq!(live_middle(SizeClass::Collapsed, pill_clock(&cfg)), LiveMiddle::Clock);
        let (w, h) = island_size_dip(&cfg.island, SizeClass::Collapsed);
        crate::ui::painter::shot::clear("closed_pill", w as u32, h as u32, |p| {
            let full = RectF { x: 0.0, y: 0.0, w, h };
            let art = crate::ui::painter::shot::landscape(p, 44, 44, 1);
            p.image(&art, RectF { x: LIVE_PAD, y: (h - LIVE_ART) / 2.0, w: LIVE_ART, h: LIVE_ART }, LIVE_ART / 2.0);
            draw_idle(p, live_title_area(full), &theme, ClockDate::None, Face::default(), None, None, 1.0);
            for (i, tall) in [6.0, 12.0, 9.0, 14.0].into_iter().enumerate() {
                let x = w - LIVE_PAD - 4.0 - LIVE_BARS_W + i as f32 * 5.5;
                p.bar(RectF { x, y: (h - tall) / 2.0, w: 3.0, h: tall }, theme.accent);
            }
        });
        crate::ui::painter::shot::clear("closed_clock", 164, 32, |p| draw_idle(p, RectF { x: 0.0, y: 0.0, w: 164.0, h: 32.0 }, &theme, ClockDate::Day, Face::default(), None, None, 1.0));
        // The song on the closed island, its ring, and the bars in it.
        let (w, h) = (island_size_dip(&cfg.island, SizeClass::Music).0, crate::layout::MUSIC_TITLE_H);
        crate::ui::painter::shot::clear("closed_song", w as u32, h as u32, |p| {
            let art = crate::ui::painter::shot::landscape(p, 56, 56, 1);
            let (cover, words, ring) = song_places(RectF { x: 0.0, y: 0.0, w, h });
            p.image(&art, cover, 8.0);
            let live = crate::panels::Live { art: None, coloured: true, color: Rgba(0xFF, 0xA8, 0x8C, 0xFF), playing: true, title: "Evening over the hills".into(), artist: "The Paper Lanterns".into(), lyric: None, next_lyric_ms: None, played: None };
            draw_live_title(p, words, &live, &theme);
            p.ring(ring, 0.38, RING_LINE, live.color);
            for (i, tall) in [4.0, 8.0, 6.0, 9.0].into_iter().enumerate() {
                p.bar(RectF { x: ring.x + ring.w / 2.0 - 5.4 + i as f32 * 3.1, y: (h - tall) / 2.0, w: 1.7, h: tall }, live.color);
            }
        });
        // The styles the time can have, alone and beside the glasses.
        for style in crate::config::ClockStyle::ALL {
            let face = Face { style, tint: true };
            let name = format!("clock_{style:?}").to_lowercase();
            crate::ui::painter::shot::clear(&name, 148, 32, |p| {
                draw_logo(p, RectF { x: 0.0, y: 0.0, w: 148.0, h: 32.0 }, &theme, none, None, None, Some(face), 1.0);
            });
            crate::ui::painter::shot::clear(&format!("{name}_day"), 164, 32, |p| draw_idle(p, RectF { x: 0.0, y: 0.0, w: 164.0, h: 32.0 }, &theme, ClockDate::Day, face, None, None, 1.0));
        }
    }
}