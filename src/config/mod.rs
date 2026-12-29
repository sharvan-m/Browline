//! Configuration: types, defaults, parsing and live-reload holder.
//!
//! The config file is `<exe dir>\data\config.toml`. Every key is optional;
//! an empty file means "all defaults". Unknown keys are errors so typos are
//! reported instead of silently ignored.

pub mod accent;
pub mod look;

pub use look::{Look, Nav};

pub mod watch;

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Deserializer};

use crate::wallpaper::sources::Section;
use crate::window::hotkeys::Hotkey;

/// An RGBA colour, written in the config as `"#RRGGBB"` or `"#RRGGBBAA"`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub fn parse(s: &str) -> Option<Rgba> {
        let hex = s.strip_prefix('#')?;
        if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        match hex.len() {
            6 => Some(Rgba(byte(0)?, byte(2)?, byte(4)?, 0xFF)),
            8 => Some(Rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgba::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("invalid colour {s:?}, expected \"#RRGGBB\" or \"#RRGGBBAA\""))
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FollowMode {
    #[default]
    Follow,
    Primary,
    /// The first screen that isn't the main one.
    Other,
    Fixed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    /// A little below the top edge.
    #[default]
    Floating,
    /// Flush with the top edge.
    Hanging,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OpenOn {
    #[default]
    Hover,
    Click,
}

/// How see-through the island and the dock are.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Transparency {
    /// One solid colour.
    Off,
    /// As the theme has it.
    #[default]
    Some,
    /// As much as words allow.
    More,
}

/// How the closed island writes the time (`ui/timeface.rs`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClockStyle {
    /// In the theme's lettering.
    #[default]
    Simple,
    /// Seven segments, as on an alarm clock.
    Digital,
    /// A book's slanted digits.
    Serif,
    /// Glowing tubes.
    Neon,
    Thin,
}

impl ClockStyle {
    #[cfg(test)]
    pub const ALL: [ClockStyle; 5] = [ClockStyle::Simple, ClockStyle::Digital, ClockStyle::Serif, ClockStyle::Neon, ClockStyle::Thin];
}

/// What the closed island shows while nothing is going on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Idle {
    /// The Browline glasses.
    #[default]
    Logo,
    /// The time and the day.
    Clock,
    /// The glasses and the time.
    Both,
    /// Only the thin line at the top edge.
    Line,
    /// The empty pill.
    Pill,
    /// Nothing at all, over maximised windows too: no part of the screen
    /// stays lit (OLED). The pointer at the top still opens it.
    Hidden,
}

/// "1:47 PM" or "13:47".
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
pub enum Hours {
    /// As Windows' own clock.
    #[default]
    #[serde(rename = "windows")]
    Windows,
    #[serde(rename = "12")]
    Twelve,
    #[serde(rename = "24")]
    TwentyFour,
}

/// What stands beside the time on the closed island's clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ClockDate {
    /// Only the time.
    None,
    /// "Wed"
    Weekday,
    /// "Wed 16 Dec"
    #[default]
    Day,
    /// The short date as Windows writes it.
    Short,
    /// "2026-12-16"
    Iso,
}

/// When the closed island slides away.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Dodge {
    /// Always: only a thin line is left at the top edge; pointing there
    /// brings it back.
    Always,
    /// While any window is open on its screen: the desktop shows all of it.
    #[default]
    Windows,
    /// Only while a maximized window is under it.
    Slim,
    /// Never: it stays as the normal pill.
    Off,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    #[default]
    Glass,
    Solid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SortBy {
    #[default]
    Cpu,
    Memory,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub start_with_windows: bool,
    /// Look for new versions on GitHub, and put them in place while nobody
    /// is at the PC.
    pub updates: bool,
    /// The tray (notification area) icon. Off: the commands it offers stay on
    /// the dock's right-click menu.
    pub show_tray_icon: bool,
    pub follow: FollowMode,
    pub fixed_monitor: Option<String>,
    /// The words' language: `system` (Windows' own), or `en`, `pt-BR`,
    /// `zh-CN`, `es`, `fr`, `de`, `hi`, `ja`, `ko`, `ru`, `vi`, `tr`. Anything else
    /// follows Windows too.
    pub language: String,
    /// How every time of day is written.
    pub hours: Hours,
    /// Themes that don't choose an accent of their own use Windows' accent
    /// colour, and follow it when it changes. Off: the usual cyan.
    pub windows_accent: bool,
}

impl Default for General {
    fn default() -> Self {
        Self { start_with_windows: false, updates: true, show_tray_icon: true, follow: FollowMode::Follow, fixed_monitor: None, language: crate::i18n::SYSTEM.to_string(), hours: Hours::Windows, windows_accent: false }
    }
}

/// Island geometry. All sizes are in DIPs (scaled by monitor DPI at runtime).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IslandCfg {
    pub shape: Shape,
    /// The switch in Settings for a floating pill. Not there: as `shape` says.
    pub dynamic_island: Option<bool>,
    /// Win+A opens Adjust instead of Windows' quick settings.
    pub win_a: bool,
    pub collapsed_w: f32,
    pub collapsed_h: f32,
    pub expanded_w: f32,
    pub expanded_h: f32,
    pub radius_collapsed: f32,
    pub radius_expanded: f32,
    /// Gap from the top edge; ignored when `shape = "hanging"`.
    pub top_offset: f32,
    pub collapse_delay_ms: u32,
    pub open_on: OpenOn,
    pub key: Hotkey,
    /// How long the pointer must rest on the closed island before it opens.
    pub hover_delay_ms: u32,
    pub hide_in_fullscreen: bool,
    /// Keeps the clock pill visible even when a fullscreen app is open.
    pub fullscreen_clock: bool,
    pub dodge: Dodge,
    pub idle: Idle,
    pub clock_date: ClockDate,
    pub slim_w: f32,
    pub slim_h: f32,
    /// The closed island in its theme's colour, solid: what is behind it
    /// doesn't show through (the music's colour still does).
    pub solid: bool,
    /// How solid the island and the dock are, in percent, whatever the theme
    /// says. Not there: as the theme has it.
    pub opacity: Option<f32>,
    /// Goes before `opacity`. Not there: `some`.
    pub transparency: Option<Transparency>,
    /// The closed island stays a thin line while music plays too.
    pub music_line: bool,
    /// While music plays, the closed island is wider and shows the song's
    /// title and artist between the cover and the bars.
    pub music_title: bool,
    /// Windows keeps a strip at the top free for the island, so maximised
    /// and snapped windows stop below it.
    pub reserve: bool,
    /// Size of the closed idle clock, in percent (`100..=150`).
    pub clock_size: f32,
    pub clock_style: ClockStyle,
    /// The style's own colour, not the theme's.
    pub clock_tint: bool,
    /// Claude's 5-hour and weekly limits beside the clock (`usage.rs`).
    pub claude_usage: bool,
    /// The lenses show memory in use and the battery.
    pub gauges: bool,
    /// Where the theme has the tabs, and whether they are too many for one
    /// column: what the open island needs beside its content.
    #[serde(skip)]
    pub nav: Nav,
    #[serde(skip)]
    pub many_tabs: bool,
}

/// Bounds for `[island] clock_size` (percent).
pub const CLOCK_SIZE_MIN: f32 = 100.0;
pub const CLOCK_SIZE_MAX: f32 = 150.0;

impl IslandCfg {
    /// Scale factor for the closed idle clock pill (`1.0..=1.5`).
    pub fn clock_scale(&self) -> f32 {
        self.clock_size.clamp(CLOCK_SIZE_MIN, CLOCK_SIZE_MAX) / 100.0
    }
}

impl Default for IslandCfg {
    fn default() -> Self {
        Self {
            shape: Shape::Hanging,
            dynamic_island: None,
            win_a: true,
            collapsed_w: 216.0,
            collapsed_h: 36.0,
            expanded_w: crate::layout::OPEN_WIDTH_MIN,
            expanded_h: 244.0,
            radius_collapsed: Look::Browline.parts().radius.0,
            radius_expanded: Look::Browline.parts().radius.1,
            top_offset: 8.0,
            collapse_delay_ms: 60,
            open_on: OpenOn::Hover,
            key: Hotkey::default(),
            hover_delay_ms: 60,
            hide_in_fullscreen: true,
            fullscreen_clock: false,
            dodge: Dodge::Windows,
            idle: Idle::Logo,
            clock_date: ClockDate::Day,
            slim_w: 120.0,
            slim_h: 6.0,
            solid: false,
            opacity: None,
            transparency: None,
            music_line: false,
            music_title: true,
            reserve: false,
            clock_size: CLOCK_SIZE_MIN,
            clock_style: ClockStyle::Simple,
            clock_tint: true,
            claude_usage: false,
            gauges: false,
            nav: Look::Browline.parts().nav,
            many_tabs: crate::ui::tabs::many(DEFAULT_PANELS.len()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Theme {
    pub backdrop: Backdrop,
    pub tint: Rgba,
    pub text: Rgba,
    pub subtext: Rgba,
    pub accent: Rgba,
    /// The line round the island. Not there: the accent, on a dark theme.
    pub edge: Option<Rgba>,
    /// Everything but the colours.
    pub look: Look,
    /// The user chose how solid it is: used as it is, even without a blur.
    #[serde(skip)]
    pub chosen: bool,
}

const ACCENT: Rgba = Rgba(0x2B, 0xE4, 0xEA, 0xFF);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);
const WHITE_DIM: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0x99);
const INK: Rgba = Rgba(0x1C, 0x1C, 0x1E, 0xFF);
const INK_DIM: Rgba = Rgba(0x1C, 0x1C, 0x1E, 0x99);

impl Default for Theme {
    /// A dark glass theme; user themes fill missing fields from this.
    fn default() -> Self {
        Self {
            backdrop: Backdrop::Glass,
            tint: Rgba(0x1C, 0x1C, 0x1E, 0x80),
            text: WHITE,
            subtext: WHITE_DIM,
            accent: ACCENT,
            edge: None,
            look: Look::Browline,
            chosen: false,
        }
    }
}

/// The least of `[island] opacity`: below it words get hard to read.
pub const OPACITY_MIN: f32 = 20.0;

/// The least tint with which words still read over a white window.
const MORE_ALPHA: u8 = 0xB2;

impl Theme {
    /// How solid it is, in percent.
    pub fn opacity(&self) -> f32 {
        (f32::from(self.tint.3) / 2.55).round()
    }

    /// The same colours, `percent` solid: all of it is one plain colour, less
    /// is glass, also for a theme that was plain.
    fn with_opacity(&self, percent: f32) -> Theme {
        let a = (percent.clamp(OPACITY_MIN, 100.0) * 2.55).round() as u8;
        let backdrop = if a == 0xFF { Backdrop::Solid } else { Backdrop::Glass };
        Theme { backdrop, tint: Rgba(self.tint.0, self.tint.1, self.tint.2, a), chosen: true, ..self.clone() }
    }

    /// The same colours, as see-through as chosen.
    fn see_through(&self, how: Transparency) -> Theme {
        let Rgba(r, g, b, a) = self.tint;
        let soft = self.subtext;
        match how {
            Transparency::Some => self.clone(),
            Transparency::Off => Theme { backdrop: Backdrop::Solid, tint: Rgba(r, g, b, 0xFF), ..self.clone() },
            // The softer words get stronger, or a bright window swallows them.
            Transparency::More => Theme { backdrop: Backdrop::Glass, tint: Rgba(r, g, b, a.min(MORE_ALPHA)), subtext: Rgba(soft.0, soft.1, soft.2, soft.3.max(0xD9)), ..self.clone() },
        }
    }
}

/// Every tab, in the usual order.
pub const PANELS: [&str; 14] = [
    "music", "search", "calendar", "todo", "notes", "widgets", "wallpapers", "tools", "shelf", "taskmgr", "screentime", "clipboard", "notifications", "controls",
];

/// The tabs that are on at first; the others wait in Settings.
pub const DEFAULT_PANELS: [&str; 8] = ["music", "search", "widgets", "tools", "shelf", "taskmgr", "clipboard", "controls"];
/// Which tabs there were when `panels` was written.
pub const PANELS_VERSION: u32 = 2;

/// Tabs that came later, and with which version.
const LATER_PANELS: [(&str, u32); 4] = [("notes", 1), ("shelf", 1), ("screentime", 1), ("todo", 2)];

/// `list` with the tab `name` after the one it usually comes after (or the
/// next one before that which is there).
pub fn with_panel(list: &[String], name: &str) -> Vec<String> {
    let mut out: Vec<String> = list.iter().filter(|p| p.as_str() != name).cloned().collect();
    let before = PANELS.iter().position(|p| *p == name).unwrap_or(PANELS.len());
    let at = PANELS[..before].iter().rev().find_map(|b| out.iter().position(|p| p == b)).map_or(0, |i| i + 1);
    out.insert(at, name.to_string());
    out
}

/// The theme whose colours come from the desktop's picture.
pub const WALLPAPER_THEME: &str = "wallpaper";

/// Those colours, once the picture has been looked at.
static FROM_WALLPAPER: Mutex<Option<Theme>> = Mutex::new(None);

/// Keeps them for every config read from now on; whether they are new.
pub fn set_wallpaper_theme(t: Theme) -> bool {
    let mut kept = FROM_WALLPAPER.lock().unwrap_or_else(|e| e.into_inner());
    let new = kept.as_ref() != Some(&t);
    *kept = Some(t);
    new
}

fn wallpaper_theme() -> Theme {
    FROM_WALLPAPER.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// In the order Settings shows them.
fn builtin_themes() -> [(&'static str, Theme); 13] {
    let solid = |tint, accent, look| Theme { backdrop: Backdrop::Solid, tint, accent, look, ..Theme::default() };
    let glass = |(r, g, b), accent, look| Theme { tint: Rgba(r, g, b, 0xD8), accent, look, ..Theme::default() };
    [
        (
            // Near-black glass, white on it, and nothing else.
            "browline",
            Theme {
                tint: Rgba(0x12, 0x12, 0x14, 0xCC),
                subtext: Rgba(0xFF, 0xFF, 0xFF, 0xB8),
                accent: Rgba(0xF2, 0xF2, 0xF5, 0xFF),
                edge: Some(Rgba(0xFF, 0xFF, 0xFF, 0x59)),
                ..Theme::default()
            },
        ),
        (WALLPAPER_THEME, Theme { look: Look::Wallpaper, ..wallpaper_theme() }),
        ("glass", Theme { look: Look::Glass, ..Theme::default() }),
        // Greys only, as an old terminal: no colour at all.
        ("mono", solid(Rgba(0x10, 0x10, 0x11, 0xFF), Rgba(0xE5, 0xE5, 0xEA, 0xFF), Look::Mono)),
        ("black", solid(Rgba(0x00, 0x00, 0x00, 0xFF), Rgba(0xC6, 0xF1, 0x35, 0xFF), Look::Black)),
        ("graphite", solid(Rgba(0x2B, 0x2B, 0x2E, 0xFF), ACCENT, Look::Graphite)),
        // A page of a book.
        (
            "light",
            Theme { backdrop: Backdrop::Solid, tint: Rgba(0xF7, 0xF1, 0xE6, 0xFF), text: INK, subtext: INK_DIM, accent: Rgba(0xB2, 0x3A, 0x1C, 0xFF), look: Look::Light, ..Theme::default() },
        ),
        // What Browline looked like until 0.6.
        (
            "amber",
            Theme { tint: Rgba(0x36, 0x30, 0x2C, 0xF5), text: Rgba(0xFF, 0xF7, 0xEC, 0xFF), subtext: Rgba(0xF0, 0xE4, 0xD6, 0xA8), accent: Rgba(0xFF, 0xB0, 0x3A, 0xFF), ..Theme::default() },
        ),
        ("ocean", glass((0x0E, 0x44, 0x6B), Rgba(0x74, 0xD4, 0xFF, 0xFF), Look::Ocean)),
        ("forest", glass((0x1B, 0x48, 0x30), Rgba(0x8F, 0xEB, 0xAD, 0xFF), Look::Forest)),
        ("sunset", glass((0x70, 0x2A, 0x1C), Rgba(0xFF, 0xB0, 0x78, 0xFF), Look::Sunset)),
        ("rose", glass((0x64, 0x20, 0x43), Rgba(0xFF, 0xA3, 0xCE, 0xFF), Look::Rose)),
        ("violet", glass((0x3D, 0x2B, 0x7A), Rgba(0xC6, 0xB2, 0xFF, 0xFF), Look::Violet)),
    ]
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PopupsCfg {
    pub volume: bool,
    pub mic: bool,
    pub caps_lock: bool,
    pub brightness: bool,
    pub bluetooth: bool,
    /// A Bluetooth device went away. Off at first: devices leave on
    /// every sleep.
    pub bluetooth_gone: bool,
    pub notifications: bool,
    /// A Wi-Fi network joined or left. Off at first: waking from sleep
    /// leaves and joins it again.
    pub wifi: bool,
    /// The PC's memory is nearly full.
    pub memory: bool,
    /// The laptop has stayed very hot for minutes.
    pub heat: bool,
    /// Something was copied: its kind, never its content.
    pub copied: bool,
    /// The charger went in or out.
    pub power: bool,
    pub duration_ms: u32,
}

impl Default for PopupsCfg {
    fn default() -> Self {
        Self { volume: true, mic: true, caps_lock: true, brightness: true, bluetooth: true, bluetooth_gone: false, notifications: true, wifi: false, memory: true, heat: true, copied: true, power: true, duration_ms: 1500 }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct MusicCfg {
    /// Synced lyrics from LRCLIB. The only network feature; off by default.
    pub lyrics: bool,
    /// Show the current synced lyric line on the closed island while playing.
    pub closed_lyrics: bool,
    /// The island takes on the music's colour while it plays.
    pub tint: bool,
    /// The player the island follows when several have music: its
    /// AppUserModelID as Windows' media controls give it; "" = the one
    /// playing.
    pub player: String,
    /// Apps whose sound never shows, by the same names.
    pub hidden: Vec<String>,
    /// The buttons under the record show only the app icons, no names.
    pub icons_only: bool,
    /// The time between the cover and the bars on the closed island.
    pub clock: bool,
}

/// Which assistant's website "ask ..." in Find goes to. This was written by
/// the Ask tab, gone since 0.7; what else it wrote is passed over.
#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
#[serde(default)]
pub struct AiCfg {
    /// Those left out.
    pub hidden: Vec<String>,
    /// The first of them is asked.
    pub order: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CalendarCfg {
    /// A note on the island shortly before a followed calendar's events.
    pub notes: bool,
}

impl Default for CalendarCfg {
    fn default() -> Self {
        Self { notes: true }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ClipboardCfg {
    pub enabled: bool,
    pub max_items: usize,
    /// Also keep copies from password managers (masked, encrypted on disk).
    pub capture_private: bool,
    /// Clicking a card also pastes it into the app you were typing in.
    pub paste_on_click: bool,
    /// Programs (file names) whose copies aren't kept.
    pub skip_apps: Vec<String>,
}

impl Default for ClipboardCfg {
    fn default() -> Self {
        Self { enabled: true, max_items: 200, capture_private: !crate::store::STORE, paste_on_click: true, skip_apps: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsCfg {
    pub enabled: bool,
    pub muted_apps: Vec<String>,
    /// Pops up also for apps whose banners are off in Windows, so they
    /// show only on the island.
    pub without_banners: bool,
}

impl Default for NotificationsCfg {
    fn default() -> Self {
        Self { enabled: true, muted_apps: Vec::new(), without_banners: false }
    }
}

/// Where a dock down a side starts its icons (its length is the same).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VerticalAlign {
    /// Centred along the side, as a floating dock is.
    #[default]
    Centre,
    /// From the top: new apps are added below the last one.
    Top,
}

/// Which monitors get a taskbar (or its tray icons).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarMonitors {
    #[default]
    All,
    Primary,
}

/// Which screen edge the taskbar sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarEdge {
    /// The same edge as Windows' own taskbar.
    #[default]
    Auto,
    Bottom,
    Top,
    Left,
    Right,
}

/// When the dock tucks itself into its edge. (It always makes way for a
/// fullscreen app.)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarHide {
    /// Never: maximised windows stop beside it.
    Off,
    /// While a window is maximised, or snapped under the dock.
    #[default]
    Maximized,
    /// Always, until the pointer calls it.
    Always,
}

/// What a click on the dock's battery opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BatteryOpens {
    /// Browline's own panel, out of the dock.
    Panel,
    /// The island's quick controls.
    #[default]
    Island,
    /// Windows' own quick settings.
    Windows,
}

/// What the search button on the dock opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SearchOpens {
    /// The island's Find tab, ready to type.
    #[default]
    Browline,
    /// Windows' own search.
    Windows,
}

/// How long the dock is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarWidth {
    /// As long as what is on it.
    #[default]
    Fit,
    /// The screen's whole edge, flat, like Windows' taskbar.
    Full,
    /// Full while a window on its screen is maximised; fitted otherwise.
    Maximized,
}

/// When the dock has a quick settings button.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum QuickButton {
    /// In the battery's place, on PCs without one.
    #[default]
    Auto,
    Always,
    Never,
}

impl QuickButton {
    pub fn shows(self, has_battery: bool) -> bool {
        match self {
            QuickButton::Auto => !has_battery,
            QuickButton::Always => true,
            QuickButton::Never => false,
        }
    }
}

/// The Start button's colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StartLogo {
    /// In the accent colour, like the rest of Browline.
    #[default]
    Accent,
    /// Windows' own blue.
    Windows,
}

/// How fast the dock moves: its springs, fades and growing icons.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarSpeed {
    Calm,
    #[default]
    Normal,
    Quick,
}

impl BarSpeed {
    /// How long its animations take next to the usual ones.
    pub fn pace(self) -> f32 {
        match self {
            BarSpeed::Calm => 1.5,
            BarSpeed::Normal => 1.0,
            BarSpeed::Quick => 0.6,
        }
    }
}

/// Which running apps each screen's dock shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarApps {
    #[default]
    All,
    /// Only those with a window on that screen (and the pinned ones).
    Screen,
    /// Only those with a window on that screen, pinned or not.
    Open,
}

/// How the dock meets its screen edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BarShape {
    /// Hangs flush from the edge with curved shoulders, like the island's notch.
    #[default]
    Notch,
    /// A rounded pill floating `gap` away from the edge.
    Island,
    /// Two lenses joined by the glasses, floating like the island: what the
    /// taskbar gets when it is switched on anew (see `settings::model`).
    Frame,
}

/// The tray icons and their "^" button move together.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusItem {
    Tray,
    Mic,
    Network,
    Sound,
    Language,
    /// The processor and the memory.
    Load,
    Battery,
    /// The batteries of connected Bluetooth devices.
    Devices,
    Quick,
    Clock,
}

/// What the dock's processor and memory button shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LoadShow {
    Off,
    Processor,
    Memory,
    #[default]
    Both,
}

pub const DEFAULT_STATUS_ORDER: [StatusItem; 10] = [
    StatusItem::Tray, StatusItem::Mic, StatusItem::Language, StatusItem::Load, StatusItem::Network,
    StatusItem::Sound, StatusItem::Quick, StatusItem::Battery, StatusItem::Devices, StatusItem::Clock,
];

/// Keep the first mention of each item, then fill in any left out.
pub fn normalize_status_order(configured: &[StatusItem]) -> Vec<StatusItem> {
    let mut order = Vec::with_capacity(DEFAULT_STATUS_ORDER.len());
    for &item in configured.iter().chain(&DEFAULT_STATUS_ORDER) {
        if !order.contains(&item) {
            order.push(item);
        }
    }
    order
}

pub fn resolved_status_order(configured: &[StatusItem]) -> [StatusItem; 10] {
    normalize_status_order(configured).try_into().expect("each status item appears once")
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskbarCfg {
    /// Replace Windows' taskbar with ours (hides Windows' while on).
    pub enabled: bool,
    /// Draw our bars over Windows' taskbar without hiding it or taking over
    /// its jobs: for checking the look only.
    pub preview: bool,
    pub monitors: BarMonitors,
    pub shape: BarShape,
    pub edge: BarEdge,
    /// Off: the dock stays, and maximised windows stop beside it.
    pub autohide: bool,
    /// With `autohide` off: maximised windows fill the screen, and the dock
    /// floats over them.
    pub under: bool,
    /// When it hides, with `autohide` on.
    pub hide: BarHide,
    pub apps: BarApps,
    /// Which screens show the tray icons and "^" button.
    pub tray: BarMonitors,
    /// Unread notifications counted on the app icons.
    pub badges: bool,
    /// An app that asks for attention brings a hidden dock out for a moment.
    pub attention: bool,
    /// Icons grow under the pointer.
    pub zoom: bool,
    /// How fast it moves.
    pub speed: BarSpeed,
    /// On a dock down a side: start its icons at the top or centre them.
    pub vertical_align: VerticalAlign,
    /// A thin strip at the end that shows the desktop.
    pub desktop: bool,
    /// The short line on that strip; it lights up under the pointer either way.
    pub desktop_line: bool,
    /// The button for searching, after Start.
    pub search: bool,
    /// What a click on it opens.
    pub search_opens: SearchOpens,
    /// The microphone's button; a click opens its settings.
    pub mic: bool,
    /// The network's button; a click shows its speed.
    pub network: bool,
    /// The network's speed always shows beside its icon, not only on a click.
    pub net_speed: bool,
    /// How busy the processor and the memory are; a click opens Watch.
    pub load: LoadShow,
    /// A ring for the battery of connected Bluetooth devices.
    pub devices: bool,
    /// The speaker's button; a click opens the volume, the wheel turns it.
    pub sound: bool,
    /// The quick settings button; a click does what the battery's does.
    pub quick: QuickButton,
    /// What a click on the battery opens.
    pub battery: BatteryOpens,
    /// The keyboard language, when there is more than one.
    pub language: bool,
    /// What a Chinese, Japanese or Korean keyboard types now: its own
    /// letters or English.
    pub ime: bool,
    /// The Start button's colours.
    pub start_logo: StartLogo,
    /// The Start button on the dock; off, the Windows key still opens Start.
    pub start: bool,
    /// Fitted to its contents, or the screen's whole width.
    pub width: BarWidth,
    /// The time and date on the dock too (the notch shows them when idle).
    pub clock: bool,
    /// The mouse wheel over the dock turns the volume.
    pub wheel_volume: bool,
    /// Dock thickness in DIPs (32..=72): its height, or its width on a side edge.
    pub height: f32,
    /// Gap between the dock and the screen edge in DIPs (0..=24).
    pub gap: f32,
    /// The app icons' size in percent (100..=150).
    pub icons: f32,
    /// Pinned apps: paths or `shell:AppsFolder\<id>`. Absent until imported
    /// once from Windows' own pins.
    pub pinned: Option<Vec<String>>,
    /// Windows' own pins as the dock last saw them, so only pins made there
    /// since are added to the dock.
    pub windows_pins: Option<Vec<String>>,
    /// The tray icons on the dock in the order they were dragged into.
    pub tray_order: Vec<String>,
    /// Items after the divider, before the Show desktop strip.
    pub status_order: Vec<StatusItem>,
}

impl Default for TaskbarCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            preview: false,
            monitors: BarMonitors::All,
            shape: BarShape::Notch,
            edge: BarEdge::Auto,
            autohide: true,
            under: false,
            hide: BarHide::Maximized,
            apps: BarApps::All,
            tray: BarMonitors::Primary,
            badges: true,
            attention: false,
            zoom: true,
            speed: BarSpeed::Normal,
            vertical_align: VerticalAlign::Centre,
            desktop: false,
            desktop_line: true,
            search: true,
            search_opens: SearchOpens::Browline,
            mic: true,
            network: true,
            net_speed: false,
            load: LoadShow::Both,
            devices: true,
            sound: true,
            quick: QuickButton::Auto,
            battery: BatteryOpens::Island,
            language: true,
            ime: false,
            start_logo: StartLogo::Accent,
            start: true,
            width: BarWidth::Fit,
            clock: false,
            wheel_volume: false,
            height: 48.0,
            gap: 8.0,
            icons: 100.0,
            pinned: None,
            windows_pins: None,
            tray_order: Vec::new(),
            status_order: Vec::new(),
        }
    }
}

/// Our own Alt+Tab (see `lineup`).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecentCfg {
    pub enabled: bool,
    /// Alt and the key above Tab: the windows of the app in front.
    pub same_app: bool,
    /// Three-finger swipes on the touchpad open it too; Windows' own rest
    /// meanwhile (`lineup::swipes`).
    pub swipe: bool,
}

impl Default for RecentCfg {
    fn default() -> Self {
        Self { enabled: false, same_app: true, swipe: true }
    }
}

impl TaskbarCfg {
    /// Whether maximised windows stop beside the dock: it stays, and isn't
    /// floated over them.
    pub fn keeps_room(&self) -> bool {
        self.hiding() == BarHide::Off && !self.under
    }

    pub fn hiding(&self) -> BarHide {
        if self.autohide { self.hide } else { BarHide::Off }
    }

    pub fn height_dip(&self) -> f32 {
        self.height.clamp(32.0, 72.0)
    }

    /// How much larger than usual the app icons are drawn (1..=1.5).
    pub fn icon_scale(&self) -> f32 {
        self.icons.clamp(100.0, 150.0) / 100.0
    }

    /// The space between the dock and its edge: none for a notch.
    pub fn gap_dip(&self) -> f32 {
        match self.shape {
            BarShape::Notch => 0.0,
            BarShape::Island | BarShape::Frame => self.gap.clamp(0.0, 24.0),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TaskMgrCfg {
    pub rows: usize,
    pub sort: SortBy,
}

impl Default for TaskMgrCfg {
    fn default() -> Self {
        Self { rows: 8, sort: SortBy::Cpu }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TempUnit {
    /// As they do where the weather is.
    #[default]
    Auto,
    Celsius,
    Fahrenheit,
}

impl TempUnit {
    pub fn name(self) -> &'static str {
        match self {
            TempUnit::Auto => "auto",
            TempUnit::Celsius => "celsius",
            TempUnit::Fahrenheit => "fahrenheit",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WidgetsCfg {
    /// The town whose weather to show; none is asked for while empty.
    pub place: String,
    pub units: TempUnit,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WallpapersCfg {
    /// Put a new picture on the desktop every day by itself.
    pub daily: bool,
    /// The section of the Wallpapers tab it comes from.
    pub from: Section,
}

impl WallpapersCfg {
    /// Where a new picture comes from every day, if that is on.
    pub fn section(&self) -> Option<Section> {
        self.daily.then_some(self.from)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PreviewCfg {
    /// Space on a file in Explorer shows what is in it.
    pub enabled: bool,
}

impl Default for PreviewCfg {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchCfg {
    /// Opens the Search tab from any app.
    pub key: Hotkey,
    /// Programs that open a new window from Search while they run, besides
    /// the well-known ones: `["notepad.exe"]`.
    pub new_window: Vec<String>,
}

impl Default for SearchCfg {
    fn default() -> Self {
        Self { key: Hotkey::parse("alt+space").unwrap_or_default(), new_window: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenshotsCfg {
    /// Takes one from any app.
    pub key: Hotkey,
    /// Each one goes on the clipboard too, ready to paste.
    pub copy: bool,
}

impl Default for ScreenshotsCfg {
    fn default() -> Self {
        Self { key: Hotkey::parse("ctrl+printscreen").unwrap_or_default(), copy: true }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub island: IslandCfg,
    pub theme: String,
    pub themes: BTreeMap<String, Theme>,
    pub panels: Vec<String>,
    /// `PANELS_VERSION` when `panels` was written: tabs that came later are
    /// added to it, those left out on purpose aren't.
    pub panels_version: u32,
    pub popups: PopupsCfg,
    pub music: MusicCfg,
    pub calendar: CalendarCfg,
    pub clipboard: ClipboardCfg,
    pub notifications: NotificationsCfg,
    pub taskmgr: TaskMgrCfg,
    pub taskbar: TaskbarCfg,
    pub recent: RecentCfg,
    pub widgets: WidgetsCfg,
    pub wallpapers: WallpapersCfg,
    pub search: SearchCfg,
    pub preview: PreviewCfg,
    pub screenshots: ScreenshotsCfg,
    pub ai: AiCfg,
}

impl Default for Config {
    fn default() -> Self {
        let mut c = Self {
            general: General::default(),
            island: IslandCfg::default(),
            theme: "browline".into(),
            themes: BTreeMap::new(),
            panels: DEFAULT_PANELS.map(String::from).to_vec(),
            panels_version: 0,
            popups: PopupsCfg::default(),
            music: MusicCfg::default(),
            calendar: CalendarCfg::default(),
            clipboard: ClipboardCfg::default(),
            notifications: NotificationsCfg::default(),
            taskmgr: TaskMgrCfg::default(),
            taskbar: TaskbarCfg::default(),
            recent: RecentCfg::default(),
            widgets: WidgetsCfg::default(),
            wallpapers: WallpapersCfg::default(),
            search: SearchCfg::default(),
            preview: PreviewCfg::default(),
            screenshots: ScreenshotsCfg::default(),
            ai: AiCfg::default(),
        };
        c.add_builtin_themes();
        c
    }
}

impl Config {
    /// Adds built-in themes that the user hasn't overridden.
    fn add_builtin_themes(&mut self) {
        for (name, theme) in builtin_themes() {
            self.themes.entry(name.to_string()).or_insert(theme);
        }
    }

    /// The island as the chosen theme has it: where the tabs are, and its
    /// corners, unless the file says how round they are.
    fn follow_look(&mut self, text: &str) {
        if let Some(on) = self.island.dynamic_island.take() {
            self.island.shape = if on { Shape::Floating } else { Shape::Hanging };
        }
        let table: toml::Table = toml::from_str(text).unwrap_or_default();
        let says = |key: &str| table.get("island").and_then(|t| t.get(key)).is_some();
        let look = self.active_theme().look.parts();
        self.island.nav = look.nav;
        self.island.many_tabs = crate::ui::tabs::many(self.panels.len());
        if !says("radius_collapsed") {
            self.island.radius_collapsed = look.radius.0;
        }
        if !says("radius_expanded") {
            self.island.radius_expanded = look.radius.1;
        }
    }

    /// Every theme's name: the built-in ones, then the user's own.
    pub fn theme_names(&self) -> Vec<&str> {
        let built_in = builtin_themes().map(|(n, _)| n);
        let own = self.themes.keys().map(String::as_str).filter(|n| !built_in.contains(n));
        built_in.into_iter().chain(own).collect()
    }

    /// Adds the tabs that are newer than the user's list of them.
    /// The Ask tab is gone: a list that still has it keeps the others.
    fn drop_gone_panels(&mut self) {
        let before = self.panels.len();
        self.panels.retain(|p| !p.eq_ignore_ascii_case("ai"));
        if self.panels.is_empty() && before > 0 {
            self.panels = DEFAULT_PANELS.map(String::from).to_vec();
        }
    }

    fn add_later_panels(&mut self) {
        // Browline's own first list lacks them on purpose.
        if self.panels.is_empty() || self.panels == DEFAULT_PANELS {
            return;
        }
        for (name, since) in LATER_PANELS {
            if since > self.panels_version && !self.panels.iter().any(|p| p.eq_ignore_ascii_case(name)) {
                self.panels = with_panel(&self.panels, name);
            }
        }
    }

    /// The selected theme, or `glass` when the name is unknown.
    pub fn active_theme(&self) -> &Theme {
        self.themes
            .get(&self.theme)
            .or_else(|| self.themes.get("glass"))
            // `add_builtin_themes` always inserts "glass", so this cannot fail.
            .expect("built-in glass theme is always present")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigError {
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(l) => write!(f, "config.toml line {l}: {}", self.message),
            None => write!(f, "config.toml: {}", self.message),
        }
    }
}

/// Parses config text. Missing keys take defaults; built-in themes are always present.
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut cfg: Config = toml::from_str(text).map_err(|e| ConfigError {
        line: e.span().map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1),
        message: e.message().to_string(),
    })?;
    cfg.add_builtin_themes();
    accent::apply(&mut cfg, text);
    if let Some(how) = cfg.island.transparency {
        cfg.themes = cfg.themes.iter().map(|(name, t)| (name.clone(), t.see_through(how))).collect();
    } else if let Some(percent) = cfg.island.opacity {
        cfg.themes = cfg.themes.iter().map(|(name, t)| (name.clone(), t.with_opacity(percent))).collect();
    }
    cfg.drop_gone_panels();
    cfg.add_later_panels();
    cfg.follow_look(text);
    Ok(cfg)
}

/// `<dir of current exe>\data`, created if missing. Never under %APPDATA%,
/// except for the copy from the Store, which has its own folder there.
pub fn data_dir() -> PathBuf {
    // Windows made that one; after an uninstall it must not come back.
    if let Some(dir) = crate::store::folder() {
        return dir;
    }
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("data")));
    let dir = beside.unwrap_or_else(|| PathBuf::from("data"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

/// Holds the live config; a failed reload keeps the last good one.
pub struct ConfigHolder {
    pub current: Config,
}

impl ConfigHolder {
    pub fn reload(&mut self, text: &str) -> Result<(), ConfigError> {
        self.current = parse(text)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_opacity_goes_for_every_theme_and_keeps_its_colours() {
        let plain = parse("theme = \"black\"").unwrap();
        assert_eq!((plain.active_theme().opacity(), plain.active_theme().chosen), (100.0, false));
        let c = parse("theme = \"black\"\n[island]\nopacity = 60").unwrap();
        // A plain theme becomes see-through; its colour stays.
        assert_eq!((c.active_theme().backdrop, c.active_theme().tint), (Backdrop::Glass, Rgba(0, 0, 0, 153)));
        assert!(c.themes.values().all(|t| t.opacity() == 60.0 && t.chosen));
        // All of it: one plain colour, with nothing to blur behind it.
        assert_eq!(parse("[island]\nopacity = 100").unwrap().active_theme().backdrop, Backdrop::Solid);
        // Never so little that the words can't be read.
        assert_eq!(parse("[island]\nopacity = 0").unwrap().active_theme().opacity(), OPACITY_MIN);
    }

    #[test]
    fn transparency_is_off_some_or_more_for_every_theme() {
        let at = |how: &str, theme: &str| parse(&format!("theme = \"{theme}\"\n[island]\ntransparency = \"{how}\"\nopacity = 40")).unwrap().active_theme().clone();
        let plain = parse("").unwrap().active_theme().clone();
        assert_eq!(at("some", "browline"), plain, "as the theme is, and before an old opacity");
        assert_eq!((at("off", "browline").backdrop, at("off", "browline").tint.3), (Backdrop::Solid, 0xFF));
        assert!(at("more", "browline").tint.3 < plain.tint.3);
        // A plain theme turns to glass only when more is asked for.
        assert_eq!(at("some", "black").backdrop, Backdrop::Solid);
        assert_eq!(at("more", "black").backdrop, Backdrop::Glass);
        assert!(parse("[island]\ntransparency = \"lots\"").is_err());
    }

    #[test]
    fn a_file_without_a_theme_has_the_new_look_and_the_old_one_is_a_choice() {
        // As the installed copies have it: other settings, no theme.
        let c = parse("[island]\nslim_h = 4\nidle = \"logo\"").unwrap();
        let t = c.active_theme();
        assert_eq!((c.theme.as_str(), t.backdrop), ("browline", Backdrop::Glass));
        // Not a trace of colour in it.
        for x in [t.tint, t.text, t.accent] {
            assert!(x.0.abs_diff(x.2) <= 4 && x.0.abs_diff(x.1) <= 4, "{x:?}");
        }
        assert_eq!(parse("theme = \"amber\"").unwrap().active_theme().accent, Rgba(0xFF, 0xB0, 0x3A, 0xFF));
    }

    #[test]
    fn taskbar_defaults_off_48_all_monitors_not_imported() {
        let t = Config::default().taskbar;
        assert!(!t.enabled && !t.preview);
        assert_eq!((t.monitors, t.edge, t.height, t.pinned.clone()), (BarMonitors::All, BarEdge::Auto, 48.0, None));
    }

    #[test]
    fn an_empty_status_order_keeps_the_usual_dock_order() {
        for text in ["", "[taskbar]\nstatus_order = []"] {
            let order = parse(text).unwrap().taskbar.status_order;
            assert!(order.is_empty());
            assert_eq!(resolved_status_order(&order), DEFAULT_STATUS_ORDER);
        }
    }

    #[test]
    fn the_dock_accepts_a_new_order_for_all_its_status_items() {
        use StatusItem::*;
        let t = parse("[taskbar]\nstatus_order = ['clock', 'sound', 'network', 'battery', 'mic', 'tray', 'quick', 'language', 'devices', 'load']").unwrap().taskbar;
        let order = [Clock, Sound, Network, Battery, Mic, Tray, Quick, Language, Devices, Load];
        assert_eq!(t.status_order, order);
        assert_eq!(resolved_status_order(&t.status_order), order);
    }

    #[test]
    fn a_repeated_status_item_keeps_its_first_place() {
        use StatusItem::*;
        let t = parse("[taskbar]\nstatus_order = ['sound', 'clock', 'sound', 'tray', 'clock']").unwrap().taskbar;
        assert_eq!(normalize_status_order(&t.status_order), [Sound, Clock, Tray, Mic, Language, Load, Network, Quick, Battery, Devices]);
    }

    #[test]
    fn missing_status_items_follow_in_their_usual_order() {
        use StatusItem::*;
        let t = parse("[taskbar]\nstatus_order = ['battery', 'network']").unwrap().taskbar;
        assert_eq!(normalize_status_order(&t.status_order), [Battery, Network, Tray, Mic, Language, Load, Sound, Quick, Devices, Clock]);
    }

    #[test]
    fn an_unknown_status_item_is_rejected() {
        assert!(parse("[taskbar]\nstatus_order = ['clock', 'unknown']").is_err());
    }

    #[test]
    fn an_island_dock_gap_defaults_to_8_and_is_clamped() {
        let island = TaskbarCfg { shape: BarShape::Island, ..TaskbarCfg::default() };
        assert_eq!(island.gap_dip(), 8.0);
        assert_eq!(TaskbarCfg { gap: 99.0, ..island }.gap_dip(), 24.0);
    }

    #[test]
    fn the_dock_hangs_flush_from_its_edge_by_default() {
        let t = TaskbarCfg::default();
        assert_eq!((t.shape, t.gap_dip()), (BarShape::Notch, 0.0));
        assert_eq!(parse("[taskbar]\nshape = \"island\"\n").unwrap().taskbar.shape, BarShape::Island);
    }

    #[test]
    fn the_dock_hides_over_maximised_windows_by_default() {
        assert_eq!(TaskbarCfg::default().hiding(), BarHide::Maximized);
        let hiding = |text: &str| parse(text).unwrap().taskbar.hiding();
        assert_eq!(hiding("[taskbar]\nhide = \"always\"\n"), BarHide::Always);
        assert_eq!(hiding("[taskbar]\nautohide = false\nhide = \"always\"\n"), BarHide::Off);
    }

    #[test]
    fn edge_parses_and_defaults_to_auto() {
        assert_eq!(TaskbarCfg::default().edge, BarEdge::Auto);
        assert_eq!(parse("[taskbar]\nedge = \"left\"\n").unwrap().taskbar.edge, BarEdge::Left);
    }

    #[test]
    fn the_dock_fits_its_apps_until_chosen_otherwise() {
        assert_eq!(TaskbarCfg::default().width, BarWidth::Fit);
        for (text, w) in [("fit", BarWidth::Fit), ("full", BarWidth::Full), ("maximized", BarWidth::Maximized)] {
            assert_eq!(parse(&format!("[taskbar]\nwidth = \"{text}\"\n")).unwrap().taskbar.width, w);
        }
    }

    #[test]
    fn the_keyboard_language_shows_and_start_keeps_the_accent_until_chosen() {
        let t = TaskbarCfg::default();
        assert!(t.language);
        assert_eq!(t.start_logo, StartLogo::Accent);
        let c = parse("[taskbar]\nlanguage = false\nstart_logo = \"windows\"\n").unwrap();
        assert!(!c.taskbar.language);
        assert_eq!(c.taskbar.start_logo, StartLogo::Windows);
    }

    #[test]
    fn wifi_popups_are_off_until_chosen() {
        // Waking from sleep drops and finds the network again: two popups.
        assert!(!PopupsCfg::default().wifi);
        assert!(PopupsCfg::default().bluetooth);
        // A device going away is new: asked for, not given to everyone.
        assert!(!PopupsCfg::default().bluetooth_gone);
    }

    #[test]
    fn the_clock_beside_the_music_is_off_until_chosen() {
        assert!(!MusicCfg::default().clock);
        assert!(parse("[music]
clock = true
").unwrap().music.clock);
    }

    #[test]
    fn the_music_colour_on_the_island_is_off_until_chosen() {
        assert!(!MusicCfg::default().tint);
        assert!(parse("[music]
tint = true
").unwrap().music.tint);
    }

    #[test]
    fn the_docks_speed_and_show_desktop_are_read() {
        let d = TaskbarCfg::default();
        assert_eq!((d.speed, d.desktop), (BarSpeed::Normal, false));
        let c = parse("[taskbar]
speed = \"calm\"
desktop = true
").unwrap();
        assert_eq!((c.taskbar.speed, c.taskbar.desktop), (BarSpeed::Calm, true));
        assert_eq!(parse("[taskbar]
speed = \"quick\"
").unwrap().taskbar.speed, BarSpeed::Quick);
        assert!(BarSpeed::Calm.pace() > BarSpeed::Normal.pace() && BarSpeed::Normal.pace() > BarSpeed::Quick.pace());
        assert_eq!(BarSpeed::Normal.pace(), 1.0);
    }

    #[test]
    fn the_quick_settings_button_takes_the_place_of_a_missing_battery_unless_told() {
        let t = parse("").unwrap().taskbar;
        assert_eq!(t.quick, QuickButton::Auto);
        assert_eq!((QuickButton::Auto.shows(true), QuickButton::Auto.shows(false)), (false, true));
        assert_eq!((QuickButton::Always.shows(true), QuickButton::Never.shows(false)), (true, false));
        let always = parse("[taskbar]\nquick = \"always\"\n").unwrap().taskbar;
        assert_eq!(always.quick, QuickButton::Always);
    }

    #[test]
    fn taskbar_section_parses() {
        let c = parse("[taskbar]\nenabled = true\nmonitors = \"primary\"\ngap = 4\nheight = 100\npinned = ['C:\\x.exe']\n").unwrap();
        assert!(c.taskbar.enabled);
        assert_eq!((c.taskbar.monitors, c.taskbar.gap), (BarMonitors::Primary, 4.0));
        assert_eq!(c.taskbar.height_dip(), 72.0);
        assert_eq!(c.taskbar.pinned, Some(vec!["C:\\x.exe".to_string()]));
    }

    #[test]
    fn the_new_dock_and_island_options_default_to_todays_look() {
        let d = parse("").unwrap();
        assert!(d.taskbar.desktop_line, "Show desktop keeps its line");
        assert!(!d.taskbar.under, "maximised windows stop beside a dock that stays");
        assert!(!d.taskbar.wheel_volume, "the wheel over the dock does nothing");
        assert!(!d.island.music_line, "music shows on the closed island");
        let c = parse("[taskbar]\ndesktop_line = false\nunder = true\nwheel_volume = true\n[island]\nmusic_line = true").unwrap();
        assert!(!c.taskbar.desktop_line && c.taskbar.under && c.taskbar.wheel_volume && c.island.music_line);
    }

    #[test]
    fn only_a_dock_that_stays_and_is_not_floated_over_keeps_room() {
        let room = |toml: &str| parse(toml).unwrap().taskbar.keeps_room();
        assert!(!room(""), "auto-hide gives windows the whole screen");
        assert!(room("[taskbar]\nautohide = false"));
        assert!(!room("[taskbar]\nautohide = false\nunder = true"));
    }

    #[test]
    fn the_battery_opens_the_island_unless_windows_is_chosen() {
        assert_eq!(parse("").unwrap().taskbar.search_opens, SearchOpens::Browline);
        assert_eq!(parse("[taskbar]\nsearch_opens = \"windows\"").unwrap().taskbar.search_opens, SearchOpens::Windows);
        assert_eq!(parse("").unwrap().taskbar.battery, BatteryOpens::Island);
        assert_eq!(parse("[taskbar]\nbattery = \"windows\"").unwrap().taskbar.battery, BatteryOpens::Windows);
    }

    #[test]
    fn the_tray_icon_shows_until_it_is_turned_off() {
        assert!(parse("").unwrap().general.show_tray_icon);
        assert!(!parse("[general]\nshow_tray_icon = false\n").unwrap().general.show_tray_icon);
    }

    #[test]
    fn taskbar_vertical_align_defaults_to_centre_and_parses_top() {
        assert_eq!(parse("").unwrap().taskbar.vertical_align, VerticalAlign::Centre);
        assert_eq!(parse("[taskbar]\nvertical_align = \"top\"\n").unwrap().taskbar.vertical_align, VerticalAlign::Top);
    }

    #[test]
    fn taskbar_tray_defaults_to_primary_and_parses_all() {
        assert_eq!(parse("").unwrap().taskbar.tray, BarMonitors::Primary);
        assert_eq!(parse("[taskbar]\ntray = \"all\"\n").unwrap().taskbar.tray, BarMonitors::All);
        assert_eq!(parse("[taskbar]\ntray = \"primary\"\n").unwrap().taskbar.tray, BarMonitors::Primary);
    }

    #[test]
    fn the_language_follows_windows_unless_chosen() {
        assert_eq!(parse("").unwrap().general.language, "system");
        assert_eq!(parse("[general]\nlanguage = \"pt-BR\"").unwrap().general.language, "pt-BR");
        // A language we don't have isn't an error: it follows Windows.
        let odd = parse("[general]\nlanguage = \"tlh\"").expect("unknown language still loads");
        assert_eq!(crate::i18n::resolve(&odd.general.language, "ja-JP"), crate::i18n::Lang::Ja);
        assert!(parse("[general]\nlanguage = 3").is_err());
    }

    #[test]
    fn empty_text_gives_defaults() {
        let c = parse("").unwrap();
        assert_eq!(c.panels, DEFAULT_PANELS);
        assert_eq!(c.theme, "browline");
        assert!(!c.general.start_with_windows && !c.taskbar.enabled && !c.island.claude_usage);
        assert!(!c.music.lyrics);
        assert_eq!(c.clipboard.max_items, 200);
        assert_eq!(c.island.collapsed_w, 216.0);
        assert_eq!((c.island.shape, c.island.idle), (Shape::Hanging, Idle::Logo));
    }

    #[test]
    fn new_tabs_join_an_older_list_once() {
        let panels = |text: &str| parse(text).unwrap().panels;
        // The Ask tab was taken out.
        assert_eq!(panels("panels = [\"tools\", \"ai\", \"music\"]\npanels_version = 2"), ["tools", "music"]);
        assert_eq!(panels("panels = [\"AI\"]\npanels_version = 2"), DEFAULT_PANELS);
        let old = parse("[ai]\nhidden = [\"chatgpt\"]\norder = [\"grok\"]\napps = [{ name = \"X\", target = \"https://x.example\" }]\n[music]\nlyrics = true").unwrap();
        assert!(old.music.lyrics && old.ai.order == ["grok"]);
        assert_eq!(panels("panels = [\"controls\", \"calendar\", \"clipboard\"]"), ["controls", "calendar", "todo", "notes", "shelf", "screentime", "clipboard"]);
        assert_eq!(panels("panels = [\"music\", \"tools\"]"), ["music", "todo", "notes", "tools", "shelf", "screentime"]);
        assert_eq!(panels("panels = [\"music\", \"tools\"]\npanels_version = 1"), ["music", "todo", "tools"]);
        assert_eq!(panels("panels = [\"music\", \"tools\"]\npanels_version = 2"), ["music", "tools"]);
    }

    #[test]
    fn user_theme_overrides_builtin_and_builtins_remain() {
        let c = parse("[themes.black]\nbackdrop=\"solid\"\ntint=\"#101010\"").unwrap();
        assert_eq!(c.themes["black"].tint, Rgba(0x10, 0x10, 0x10, 0xFF));
        assert!(c.themes.contains_key("glass"));
    }

    #[test]
    fn themes_are_listed_built_in_ones_first() {
        let c = parse("[themes.aqua]\ntint=\"#101010\"").unwrap();
        let names = c.theme_names();
        assert_eq!((names[0], names[1], *names.last().unwrap()), ("browline", "wallpaper", "aqua"));
        assert_eq!(names.len(), c.themes.len());
        assert_eq!(parse("theme = \"ocean\"").unwrap().active_theme().accent, Rgba(0x74, 0xD4, 0xFF, 0xFF));
    }

    #[test]
    fn unknown_key_is_error_with_line() {
        let e = parse("theme = \"glass\"\ntheem = \"x\"").unwrap_err();
        assert_eq!(e.line, Some(2));
    }

    #[test]
    fn bad_color_is_error() {
        assert!(parse("[themes.x]\ntint=\"blue\"").is_err());
    }

    #[test]
    fn reload_keeps_last_good_on_error() {
        let mut h = ConfigHolder { current: parse("theme=\"black\"").unwrap() };
        assert!(h.reload("theme = ").is_err());
        assert_eq!(h.current.theme, "black");
    }

    #[test]
    fn the_island_opens_on_hover_without_a_key_by_default() {
        let island = parse("").unwrap().island;
        assert_eq!(island.open_on, OpenOn::Hover);
        assert!(island.key.is("off"));
        assert_eq!(parse("[island]\nopen_on = \"hover\"\nkey = \"off\"").unwrap().island, island);
    }

    #[test]
    fn the_island_can_open_with_a_click_or_a_key() {
        let island = parse("[island]\nopen_on = \"click\"\nkey = \"alt+`\"").unwrap().island;
        assert_eq!(island.open_on, OpenOn::Click);
        assert!(island.key.is("alt+`"));
    }

    #[test]
    fn the_island_rejects_unknown_ways_to_open() {
        for value in ["double", "Click", ""] {
            assert!(parse(&format!("[island]\nopen_on = \"{value}\"")).is_err());
        }
    }

    #[test]
    fn island_defaults_include_hover_dwell_and_sliding_away() {
        let i = parse("").unwrap().island;
        assert_eq!((i.hover_delay_ms, i.collapse_delay_ms), (60, 60));
        assert_eq!(i.dodge, Dodge::Windows);
        assert_eq!((i.slim_w, i.slim_h), (120.0, 6.0));
        assert_eq!(parse("[island]
dodge = \"off\"").unwrap().island.dodge, Dodge::Off);
    }

    #[test]
    fn parse_accepts_utf8_bom_from_editors() {
        assert_eq!(parse("\u{FEFF}theme = \"black\"").unwrap().theme, "black");
    }

    #[test]
    fn unknown_theme_name_falls_back_to_glass() {
        let c = parse("theme=\"nope\"").unwrap();
        assert_eq!(c.active_theme().backdrop, Backdrop::Glass);
    }

    #[test]
    fn clock_size_defaults_to_100_and_clamps_to_100_150() {
        let def = parse("").unwrap().island;
        assert_eq!(def.clock_size, 100.0);
        assert_eq!(def.clock_scale(), 1.0);
        assert_eq!(parse("[island]\nclock_size = 135").unwrap().island.clock_scale(), 1.35);
        assert_eq!(parse("[island]\nclock_size = 50").unwrap().island.clock_scale(), 1.0);
        assert_eq!(parse("[island]\nclock_size = 250").unwrap().island.clock_scale(), 1.5);
    }

    #[test]
    fn the_dynamic_island_is_a_switch_that_is_off_at_first() {
        let shape = |t: &str| parse(t).unwrap().island.shape;
        assert_eq!(shape(""), Shape::Hanging);
        assert_eq!(shape("[island]\ndynamic_island = true\n"), Shape::Floating);
        // The switch wins over the older setting, or it could not be turned off.
        assert_eq!(shape("[island]\nshape = \"floating\"\ndynamic_island = false\n"), Shape::Hanging);
        assert_eq!(shape("[island]\nshape = \"floating\"\n"), Shape::Floating);
    }

    #[test]
    fn closed_lyrics_defaults_off_and_parses() {
        assert!(!parse("").unwrap().music.closed_lyrics);
        assert!(parse("[music]\nclosed_lyrics = true\n").unwrap().music.closed_lyrics);
    }
}
