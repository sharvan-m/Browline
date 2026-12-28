//! Panels shown in the expanded island, and their order from config.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use crate::config::{Config, Rgba};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::render::device::RenderDevice;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::Painter;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelId {
    Music,
    Calendar,
    Todo,
    Notes,
    Widgets,
    Wallpapers,
    Search,
    Tools,
    Shelf,
    TaskMgr,
    ScreenTime,
    Clipboard,
    Notifications,
    Controls,
}

impl PanelId {
    pub fn config_name(self) -> &'static str {
        match self {
            PanelId::Music => "music",
            PanelId::Calendar => "calendar",
            PanelId::Todo => "todo",
            PanelId::Notes => "notes",
            PanelId::Widgets => "widgets",
            PanelId::Wallpapers => "wallpapers",
            PanelId::Search => "search",
            PanelId::Tools => "tools",
            PanelId::Shelf => "shelf",
            PanelId::TaskMgr => "taskmgr",
            PanelId::ScreenTime => "screentime",
            PanelId::Clipboard => "clipboard",
            PanelId::Notifications => "notifications",
            PanelId::Controls => "controls",
        }
    }

    pub fn from_config_name(s: &str) -> Option<PanelId> {
        match s.to_ascii_lowercase().as_str() {
            "music" => Some(PanelId::Music),
            "calendar" => Some(PanelId::Calendar),
            "todo" => Some(PanelId::Todo),
            "notes" => Some(PanelId::Notes),
            "widgets" => Some(PanelId::Widgets),
            "wallpapers" => Some(PanelId::Wallpapers),
            "search" => Some(PanelId::Search),
            "tools" => Some(PanelId::Tools),
            "shelf" => Some(PanelId::Shelf),
            "taskmgr" => Some(PanelId::TaskMgr),
            "screentime" => Some(PanelId::ScreenTime),
            "clipboard" => Some(PanelId::Clipboard),
            "notifications" => Some(PanelId::Notifications),
            "controls" => Some(PanelId::Controls),
            _ => None,
        }
    }

    /// The tab's name, in English: what is done there. Translate it with `tr`
    /// where it is shown.
    pub fn title(self) -> &'static str {
        match self {
            PanelId::Music => k!("Listen"),
            PanelId::Calendar => k!("Plan"),
            PanelId::Todo => k!("Do"),
            PanelId::Notes => k!("Jot"),
            PanelId::Widgets => k!("Glance"),
            PanelId::Wallpapers => k!("Decorate"),
            PanelId::Search => k!("Find"),
            PanelId::Tools => k!("Make"),
            PanelId::Shelf => k!("Keep"),
            PanelId::TaskMgr => k!("Watch"),
            PanelId::ScreenTime => k!("Look back"),
            PanelId::Clipboard => k!("Paste"),
            PanelId::Notifications => k!("Catch up"),
            PanelId::Controls => k!("Adjust"),
        }
    }

    /// What is in the tab, for Settings.
    pub fn about(self) -> &'static str {
        match self {
            PanelId::Music => k!("What is playing"),
            PanelId::Calendar => k!("Calendar and reminders"),
            PanelId::Todo => k!("Tasks with days"),
            PanelId::Notes => k!("Notes"),
            PanelId::Widgets => k!("Weather, drives and a timer"),
            PanelId::Wallpapers => k!("Wallpapers"),
            PanelId::Search => k!("Apps, settings, files, sums and commands"),
            PanelId::Tools => k!("Screenshots, text from the screen, file converter"),
            PanelId::Shelf => k!("Files to hand for later"),
            PanelId::TaskMgr => k!("Apps, processor and memory"),
            PanelId::ScreenTime => k!("Screen time. Off: nothing is counted, and it never leaves your PC."),
            PanelId::Clipboard => k!("What you copied"),
            PanelId::Notifications => k!("Notifications"),
            PanelId::Controls => k!("Volume, brightness, Wi-Fi and more"),
        }
    }

    /// Segoe Fluent Icons glyph for the tab.
    pub fn glyph(self) -> char {
        match self {
            PanelId::Music => '\u{E8D6}',
            PanelId::Calendar => '\u{E787}',
            PanelId::Todo => '\u{E73A}',
            PanelId::Notes => '\u{E70B}',
            PanelId::Widgets => '\u{ECA5}',
            PanelId::Wallpapers => '\u{E91B}',
            PanelId::Search => '\u{E721}',
            PanelId::Tools => '\u{E90F}',
            PanelId::Shelf => '\u{E7B8}',
            PanelId::TaskMgr => '\u{E9D9}',
            PanelId::ScreenTime => '\u{E823}',
            PanelId::Clipboard => '\u{E77F}',
            PanelId::Notifications => '\u{EA8F}',
            PanelId::Controls => '\u{E713}',
        }
    }
}

/// Panels in config order; unknown names and duplicates are dropped.
pub fn panel_order(names: &[String]) -> Vec<PanelId> {
    let mut out = Vec::new();
    for id in names.iter().filter_map(|n| PanelId::from_config_name(n)) {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// `names` with the tabs in `shown` put in that order; the others (hidden on
/// this PC, unknown) stay where they are.
pub fn reordered(names: &[String], shown: &[PanelId]) -> Vec<String> {
    let mut next = shown.iter().map(|id| id.config_name().to_string());
    let mut out = Vec::new();
    for name in names {
        match PanelId::from_config_name(name) {
            Some(id) if shown.contains(&id) => out.extend(next.next()),
            _ => out.push(name.clone()),
        }
    }
    out.extend(next);
    out
}

/// What a panel may use while handling input or events.
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub tx: &'a EventSender,
    pub hwnd: HWND,
    pub dev: &'a RenderDevice,
}

/// A small live indicator shown on the collapsed strip (music playing, unread dot).
#[derive(Clone, Debug, PartialEq)]
pub struct StripIndicator {
    pub glyph: char,
    pub color: Rgba,
    /// A small count in the accent colour, drawn in place of the glyph.
    pub badge: Option<String>,
}

/// One tab of the expanded island. Bool returns mean "needs redraw".
pub trait Panel {
    fn id(&self) -> PanelId;
    fn on_open(&mut self, ctx: &mut Ctx);
    fn on_close(&mut self, ctx: &mut Ctx);
    /// The pointer has come to the closed island, or it opens on another tab:
    /// what takes long at the first opening can start now. May come often.
    fn on_near(&mut self, _ctx: &mut Ctx) {}
    /// Once, a few seconds after the start: read the small files the first
    /// opening would otherwise wait for.
    fn prepare(&mut self, _ctx: &mut Ctx) {}
    /// The island has closed and is still: what it left for later, such as
    /// writing a file, is done now.
    fn put_away(&mut self) {}
    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>);
    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool;
    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool;
    fn strip_indicator(&self) -> Option<StripIndicator> {
        None
    }
    /// Whether it still waits for what it shows (for the speed test).
    #[cfg(test)]
    fn waits(&self) -> bool {
        false
    }
    /// How often the open panel needs redrawing (e.g. a moving seek wave);
    /// `None` when it only changes on events.
    fn tick_ms(&self) -> Option<u32> {
        None
    }
    /// A typed character while the panel has keyboard focus.
    fn on_char(&mut self, _c: char, _ctx: &mut Ctx) -> bool {
        false
    }
    /// A key that types nothing (arrows) while the panel has the keyboard.
    fn on_key(&mut self, _key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        false
    }
    /// The mouse button went down at a point of the island; true: the panel
    /// wants to know where it goes (`on_press_move`) until it is up.
    fn on_press(&mut self, _x: f32, _y: f32, _ctx: &mut Ctx) -> bool {
        false
    }
    fn on_press_move(&mut self, _x: f32, _y: f32) {}
    /// The press `on_press` took is over: let go (`let_go`), or lost to
    /// another window. True: draw again.
    fn on_press_end(&mut self, _let_go: bool, _ctx: &mut Ctx) -> bool {
        false
    }
    /// Where the pointer is (before a wheel turn).
    fn on_hover(&mut self, _x: f32, _y: f32) {}
    /// Where the pointer is now, or that it has left; true: draw again.
    fn on_point(&mut self, _at: Option<(f32, f32)>) -> bool {
        false
    }
    /// The menu of what is at a point, for a right click there: words and what
    /// each does. Empty: the app's own menu.
    fn menu_at(&self, _x: f32, _y: f32) -> Vec<(String, Action)> {
        Vec::new()
    }
    /// In use though the pointer is elsewhere: the island stays open.
    fn holds_open(&self) -> bool {
        false
    }
    /// The wheel scrolls smoothly here (a list or strip with a pixel offset
    /// that `on_wheel` may be given in small steps). Such a panel also
    /// reports its extent while drawing (`ui::scroll::report`) and takes
    /// `set_scroll` from the scrollbar.
    fn smooth_wheel(&self) -> bool {
        false
    }
    /// The scrollbar was dragged, or the glide moved: the offset it asks for.
    fn set_scroll(&mut self, _offset: f32) {}
    /// What a click asks of the glide (a month button takes it on), once.
    fn glide_request(&mut self) -> Option<crate::ui::glide::Request> {
        None
    }
    /// Mouse wheel over the open panel (120 per notch, positive = away).
    fn on_wheel(&mut self, _delta: i32) -> bool {
        false
    }
    /// The wheel turned at a point (120 per notch, positive: more). `None`
    /// when nothing there takes it, else whether to draw again; then nothing
    /// scrolls.
    fn on_turn(&mut self, _x: f32, _y: f32, _delta: i32) -> Option<bool> {
        None
    }
    /// The island was shown or hidden (fullscreen app, paused).
    fn on_visibility(&mut self, _visible: bool) {}
    /// Popups the panel wants shown (new notifications).
    fn take_popups(&mut self) -> Vec<crate::popups::PopupKind> {
        Vec::new()
    }
    /// A countdown to show on the closed island while nothing plays.
    fn countdown(&self) -> Option<String> {
        None
    }
    /// Something live to show on the closed island (music playing).
    fn live(&self) -> Option<Live> {
        None
    }
}

/// What the closed island shows for a live activity.
pub struct Live {
    pub art: Option<windows::Win32::Graphics::Direct2D::ID2D1Bitmap1>,
    pub color: crate::config::Rgba,
    /// `color` is a cover's: not where there is no picture, or only the
    /// player's logo.
    pub coloured: bool,
    pub playing: bool,
    /// The song and who sings it, for the wider closed island.
    pub title: String,
    pub artist: String,
    /// Current synced lyric line for the closed island, when enabled.
    pub lyric: Option<String>,
    /// Delay until the next lyric timestamp (ms), for a one-shot redraw.
    pub next_lyric_ms: Option<u32>,
    /// How much of the song has played (0 to 1), when the player says, and
    /// how long until that is worth drawing again (ms).
    pub played: Option<(f32, u32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_order_keeps_config_order_drops_unknown_and_dupes() {
        let names = ["clipboard", "bogus", "music", "clipboard"].map(String::from);
        assert_eq!(panel_order(&names), [PanelId::Clipboard, PanelId::Music]);
    }

    #[test]
    fn reordering_leaves_tabs_not_shown_in_place() {
        let names = ["music", "controls", "notes"].map(String::from);
        assert_eq!(reordered(&names, &[PanelId::Notes, PanelId::Music]), ["notes", "controls", "music"]);
    }

    #[test]
    fn config_names_round_trip() {
        let names = crate::config::Config::default().panels;
        let order = panel_order(&names);
        assert_eq!(order.len(), names.len());
        assert_eq!(order.iter().map(|id| id.config_name()).collect::<Vec<_>>(), names);
        assert_eq!(PanelId::from_config_name("MUSIC"), Some(PanelId::Music));
    }
}