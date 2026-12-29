//! What the Settings window shows: pages of rows, each bound to one config
//! key. Pure data plus the small maths the window needs.

use std::ops::Range;

use crate::config::{Backdrop, Rgba, BarApps, BatteryOpens, LoadShow, SearchOpens, QuickButton, StartLogo, BarEdge, BarHide, BarMonitors, BarShape, BarSpeed, BarWidth, ClockDate, Config, Dodge, FollowMode, Hours, Idle, OpenOn, PANELS, Shape, SortBy, Transparency, VerticalAlign, with_panel, ClockStyle};
use crate::i18n::Lang;
use crate::layout::{OPEN_WIDTH_MIN, SLIM_H_MAX, SLIM_H_MIN};
use crate::panels::PanelId;
use super::edit::toml_string;
use crate::window::hotkeys::Hotkey;

const SEARCH_KEYS: &[(&str, &str)] = &[("alt+space", k!("Alt+Space")), ("ctrl+space", k!("Ctrl+Space")), ("off", k!("Off"))];
const SHOT_KEYS: &[(&str, &str)] = &[("ctrl+printscreen", k!("Ctrl+Print Screen")), ("ctrl+shift+s", k!("Ctrl+Shift+S")), ("off", k!("Off"))];
const ISLAND_KEYS: &[(&str, &str)] = &[("alt+`", k!("Alt+`")), ("ctrl+shift+space", k!("Ctrl+Shift+Space")), ("off", k!("Off"))];

/// Which of `options` is in use; none when config.toml has other keys.
fn chosen_key(options: &'static [(&'static str, &'static str)], key: Hotkey) -> &'static str {
    options.iter().find(|(v, _)| key.is(v)).map_or("", |(v, _)| v)
}

pub enum Control {
    Toggle { table: &'static str, key: &'static str, get: fn(&Config) -> bool },
    Choice { table: &'static str, key: &'static str, options: &'static [(&'static str, &'static str)], get: fn(&Config) -> &'static str },
    Slider { table: &'static str, key: &'static str, min: f32, max: f32, step: f32, unit: &'static str, get: fn(&Config) -> f32 },
    /// One tab on or off (the top-level `panels` list).
    Panel(&'static str),
    /// Theme cards with colour swatches (top-level `theme`).
    Themes,
    /// Apps whose copies the clipboard skips, as chips; × keeps them again.
    Skipped,
    /// Muted apps as chips; × unmutes.
    Muted,
    /// Data folder path and buttons.
    DataFolder,
    /// Settings, notes, tasks and reminders into a file and back.
    Backup,
    /// Claude's limits, how asking for them went, and buttons.
    ClaudeUsage,
    /// The version, whether there is a newer one, and a button.
    Updates,
    /// Calendars followed by their link, and how to add one.
    Calendars,
    /// The music player the island follows.
    Player,
    /// The apps that never show in Listen.
    HiddenPlayers,
    /// The languages as chips (`general.language`).
    Language,
    /// The complete looks to click (`super::looks`).
    /// What Browline does by itself: each can be paused, or taken off.
    Habits,
    Looks,
}

pub struct Row {
    pub label: &'static str,
    pub desc: &'static str,
    pub control: Control,
    /// Starts a new card, apart from the rows above.
    pub apart: bool,
    /// When it can be changed; always without one.
    pub needs: Option<fn(&Config) -> bool>,
    /// The section it begins: its name, and what it is about.
    pub head: Option<(&'static str, &'static str)>,
}

impl Row {
    /// The same row, at the top of a card of its own.
    fn apart(self) -> Row {
        Row { apart: true, ..self }
    }

    /// The same row, which can only be changed while `on` says so.
    fn needs(self, on: fn(&Config) -> bool) -> Row {
        Row { needs: Some(on), ..self }
    }

    /// Its usual value when it has another now: what "Back to usual" writes.
    pub fn usual(&self, now: &Config, usual: &Config) -> Option<String> {
        if self.locked(now) {
            return None;
        }
        self.control.value(usual).filter(|u| self.control.value(now).is_some_and(|v| v != *u))
    }

    pub fn locked(&self, cfg: &Config) -> bool {
        self.needs.is_some_and(|on| !on(cfg))
    }
}

impl Control {
    /// A switch: pressing anywhere on its row flips it.
    pub fn flips(&self) -> bool {
        matches!(self, Control::Toggle { .. } | Control::Panel(_))
    }

    /// The key it writes, if it is one key: its table and its name.
    pub fn key(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Control::Toggle { table, key, .. } | Control::Choice { table, key, .. } | Control::Slider { table, key, .. } => Some((table, key)),
            Control::Themes => Some(("", "theme")),
            _ => None,
        }
    }

    /// Its value in `c`, as config.toml writes it.
    pub fn value(&self, c: &Config) -> Option<String> {
        match self {
            Control::Toggle { get, .. } => Some(get(c).to_string()),
            Control::Choice { get, .. } => Some(toml_string(get(c))).filter(|v| v != "\"\""),
            Control::Slider { get, step, .. } => Some(slider_toml(get(c), *step)),
            Control::Themes => Some(toml_string(&c.theme)),
            _ => None,
        }
    }

    /// Shows more than one line of things, so it has a card to itself.
    pub fn is_block(&self) -> bool {
        matches!(
            self,
            Control::Themes
                | Control::Muted
                | Control::Skipped
                | Control::DataFolder
                | Control::Backup
                | Control::Updates
                | Control::ClaudeUsage
                | Control::Calendars
                | Control::Language
                | Control::Player
                | Control::HiddenPlayers
                | Control::Looks
                | Control::Habits
        )
    }
}

pub struct Page {
    pub title: &'static str,
    pub glyph: char,
    /// One line under the page's title.
    pub subtitle: &'static str,
    /// Behind the page's icon in the sidebar.
    pub colour: Rgba,
    pub rows: Vec<Row>,
}

fn row(label: &'static str, desc: &'static str, control: Control) -> Row {
    Row { label, desc, control, apart: false, needs: None, head: None }
}

/// The dock's settings: all but its own switch wait until that is on.
fn on_the_dock(rows: Vec<Row>) -> Vec<Row> {
    rows.into_iter().enumerate().map(|(i, r)| if i > 0 && r.needs.is_none() { r.needs(|c| c.taskbar.enabled) } else { r }).collect()
}

/// Which rows share a card: a block control has one to itself, the tabs
/// switched on and off share one, and a row marked apart starts a new one.
pub fn cards(rows: &[Row]) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let joins = i > 0 && {
            let prev = &rows[i - 1];
            let tab = |c: &Control| matches!(c, Control::Panel(_));
            !r.apart && r.head.is_none() && !r.control.is_block() && !prev.control.is_block() && tab(&r.control) == tab(&prev.control)
        };
        match out.last_mut() {
            Some(card) if joins => card.end = i + 1,
            _ => out.push(i..i + 1),
        }
    }
    out
}

fn toggle(table: &'static str, key: &'static str, get: fn(&Config) -> bool) -> Control {
    Control::Toggle { table, key, get }
}

#[allow(clippy::too_many_arguments)]
fn slider(table: &'static str, key: &'static str, min: f32, max: f32, step: f32, unit: &'static str, get: fn(&Config) -> f32) -> Control {
    Control::Slider { table, key, min, max, step, unit, get }
}

pub fn pages() -> Vec<Page> {
    vec![
        Page {
            title: k!("General"),
            glyph: '\u{E713}',
            subtitle: k!("Startup and where the island shows"),
            colour: Rgba(0x8A, 0x8F, 0x98, 0xFF),
            rows: vec![
                row(k!("Start with Windows"), k!("Open Browline when you sign in"), toggle("general", "start_with_windows", |c| c.general.start_with_windows)),
                row(k!("Update by itself"), k!("New versions from GitHub go in while you are away from the PC"), toggle("general", "updates", |c| c.general.updates)),
                row(
                    k!("Show tray icon"),
                    k!("Without it, right-click the island for Settings and Quit"),
                    toggle("general", "show_tray_icon", |c| c.general.show_tray_icon),
                ),
                row(
                    k!("Screen"),
                    k!("Which monitor shows the island"),
                    Control::Choice {
                        table: "general",
                        key: "follow",
                        options: &[("follow", k!("Follow mouse")), ("primary", k!("Main screen")), ("other", k!("Other screen"))],
                        get: |c| match c.general.follow {
                            FollowMode::Primary => "primary",
                            FollowMode::Other => "other",
                            _ => "follow",
                        },
                    },
                ).apart(),
                row(k!("Hide in fullscreen"), k!("Games and videos get the whole screen"), toggle("island", "hide_in_fullscreen", |c| c.island.hide_in_fullscreen)),
                row(k!("Always show clock in fullscreen"), k!("Keeps the time in view even when a fullscreen app is open"), toggle("island", "fullscreen_clock", |c| c.island.fullscreen_clock)),
                row(
                    k!("Slide away"),
                    k!("Only a thin line stays; point at it and the island comes back"),
                    Control::Choice {
                        table: "island",
                        key: "dodge",
                        options: &[("windows", k!("When a window is open")), ("always", k!("Always")), ("slim", k!("Over maximised windows")), ("off", k!("Never"))],
                        get: |c| match c.island.dodge {
                            Dodge::Windows => "windows",
                            Dodge::Always => "always",
                            Dodge::Slim => "slim",
                            Dodge::Off => "off",
                        },
                    },
                ),
                row(k!("Keep room for the island"), k!("Maximised and snapped windows stop below it"), toggle("island", "reserve", |c| c.island.reserve)),
                row(k!("Thin line thickness"), k!("How thick the line is that stays"), slider("island", "slim_h", SLIM_H_MIN, SLIM_H_MAX, 1.0, "", |c| c.island.slim_h.clamp(SLIM_H_MIN, SLIM_H_MAX))),
                row(
                    k!("When nothing is playing"),
                    k!("What the closed island shows"),
                    Control::Choice {
                        table: "island",
                        key: "idle",
                        options: &[("logo", k!("Glasses")), ("both", k!("Glasses and time")), ("clock", k!("Clock")), ("line", k!("Thin line")), ("pill", k!("Empty")), ("hidden", k!("Hidden"))],
                        get: |c| match c.island.idle {
                            Idle::Logo => "logo",
                            Idle::Clock => "clock",
                            Idle::Both => "both",
                            Idle::Line => "line",
                            Idle::Pill => "pill",
                            Idle::Hidden => "hidden",
                        },
                    },
                ).needs(stays).apart(),
                row(
                    k!("Lenses as gauges"),
                    k!("Left: memory in use. Right: the battery. A focus session fills them instead."),
                    toggle("island", "gauges", |c| c.island.gauges),
                ).needs(|c| stays(c) && matches!(c.island.idle, Idle::Logo | Idle::Both)),
                row(
                    k!("Date on the island's clock"),
                    k!("Shown beside the time; Windows means your short date"),
                    Control::Choice {
                        table: "island",
                        key: "clock_date",
                        options: &[
                            ("none", k!("Off")),
                            ("weekday", k!("Weekday")),
                            ("day", k!("Day and month")),
                            ("short", k!("Windows")),
                            ("iso", "2026-12-31"),
                        ],
                        get: |c| match c.island.clock_date {
                            ClockDate::None => "none",
                            ClockDate::Weekday => "weekday",
                            ClockDate::Day => "day",
                            ClockDate::Short => "short",
                            ClockDate::Iso => "iso",
                        },
                    },
                ).needs(|c| c.island.fullscreen_clock || stays(c) && (c.island.idle == Idle::Clock || c.music.clock)),
                row(
                    k!("Thin line while music plays"),
                    k!("The closed island stays a thin line; hover it to see the music"),
                    toggle("island", "music_line", |c| c.island.music_line),
                ).needs(stays),
                row(
                    k!("Song title on the closed island"),
                    k!("Wider while music plays, with the title and artist beside the cover"),
                    toggle("island", "music_title", |c| c.island.music_title),
                ).needs(stays),
                row(
                    k!("Claude usage on the closed island"),
                    k!("The 5-hour and weekly limits, asked from Claude Code on this PC"),
                    toggle("island", "claude_usage", |c| c.island.claude_usage),
                ).needs(stays),
                row(k!("Claude limits"), "", Control::ClaudeUsage).needs(|c| c.island.claude_usage),
                row(k!("Language"), k!("Of the words in the island, the dock and Settings"), Control::Language),
            ],
        },
        Page {
            title: k!("Appearance"),
            glyph: '\u{E790}',
            subtitle: k!("Theme, shape and size of the island"),
            colour: Rgba(0xC9, 0x4F, 0xE0, 0xFF),
            rows: vec![
                row(
                    k!("Dynamic Island"),
                    k!("A round pill that floats below the top edge, instead of the notch"),
                    toggle("island", "dynamic_island", |c| c.island.shape == Shape::Floating),
                ),
                row(k!("Theme"), k!("Each has its own colours, layout, lettering and controls"), Control::Themes),
                row(
                    k!("Windows accent colour"),
                    k!("Themes without an accent of their own use it, and follow when it changes"),
                    toggle("general", "windows_accent", |c| c.general.windows_accent),
                ),
                row(
                    k!("Transparency"),
                    k!("How much of what is behind the island and the dock shows through"),
                    Control::Choice {
                        table: "island",
                        key: "transparency",
                        options: &[("off", k!("Off")), ("some", k!("Some")), ("more", k!("More"))],
                        get: |c| match c.island.transparency.unwrap_or_default() {
                            Transparency::Off => "off",
                            Transparency::Some => "some",
                            Transparency::More => "more",
                        },
                    },
                ),
                row(k!("Solid when closed"), k!("Windows behind don't show through; music colours still do"), toggle("island", "solid", |c| c.island.solid)),
                row(
                    k!("Time format"),
                    k!("For every time Browline shows, on the dock too"),
                    Control::Choice {
                        table: "general",
                        key: "hours",
                        options: &[("windows", k!("Windows")), ("12", "1:47 PM"), ("24", "13:47")],
                        get: |c| match c.general.hours {
                            Hours::Windows => "windows",
                            Hours::Twelve => "12",
                            Hours::TwentyFour => "24",
                        },
                    },
                ),
                row(
                    k!("Clock style"),
                    k!("How the closed island writes the time"),
                    Control::Choice {
                        table: "island",
                        key: "clock_style",
                        options: &[("simple", k!("Simple")), ("digital", k!("Digital")), ("serif", k!("Serif")), ("neon", k!("Neon")), ("thin", k!("Thin"))],
                        get: |c| match c.island.clock_style {
                            ClockStyle::Simple => "simple",
                            ClockStyle::Digital => "digital",
                            ClockStyle::Serif => "serif",
                            ClockStyle::Neon => "neon",
                            ClockStyle::Thin => "thin",
                        },
                    },
                ).apart(),
                row(k!("Clock in colour"), k!("Off: white, as the other words"), toggle("island", "clock_tint", |c| c.island.clock_tint)).needs(|c| !matches!(c.island.clock_style, ClockStyle::Simple | ClockStyle::Thin)),
                row(k!("Closed width"), "", slider("island", "collapsed_w", 140.0, 320.0, 2.0, "", |c| c.island.collapsed_w)).apart(),
                row(k!("Closed height"), "", slider("island", "collapsed_h", 26.0, 44.0, 1.0, "", |c| c.island.collapsed_h)),
                row(k!("Clock size"), "", slider("island", "clock_size", crate::config::CLOCK_SIZE_MIN, crate::config::CLOCK_SIZE_MAX, 5.0, "%", |c| c.island.clock_size)),
                row(k!("Open width"), "", slider("island", "expanded_w", OPEN_WIDTH_MIN, 800.0, 10.0, "", |c| c.island.expanded_w)),
                row(k!("Open height"), "", slider("island", "expanded_h", 234.0, 404.0, 10.0, "", |c| c.island.expanded_h)),
                row(k!("Closed corners"), "", slider("island", "radius_collapsed", 0.0, 22.0, 1.0, "", |c| c.island.radius_collapsed)).apart(),
                row(k!("Open corners"), "", slider("island", "radius_expanded", 0.0, 40.0, 1.0, "", |c| c.island.radius_expanded)),
                row(k!("Gap from top"), k!("Dynamic Island only"), slider("island", "top_offset", 0.0, 24.0, 1.0, "", |c| c.island.top_offset)).needs(|c| c.island.shape == Shape::Floating),
            ],
        },
        Page {
            title: k!("Behaviour"),
            glyph: '\u{E916}',
            subtitle: k!("How quickly the island opens and closes"),
            colour: Rgba(0xF5, 0x82, 0x2A, 0xFF),
            rows: vec![
                row(
                    k!("Open island"),
                    k!("Point at the closed island, or click it"),
                    Control::Choice {
                        table: "island",
                        key: "open_on",
                        options: &[("hover", k!("Hover")), ("click", k!("Click"))],
                        get: |c| match c.island.open_on {
                            OpenOn::Hover => "hover",
                            OpenOn::Click => "click",
                        },
                    },
                ),
                row(
                    k!("Open island key"),
                    k!("Opens or closes the island from any app"),
                    Control::Choice {
                        table: "island",
                        key: "key",
                        options: ISLAND_KEYS,
                        get: |c| chosen_key(ISLAND_KEYS, c.island.key),
                    },
                ),
                row(k!("Open after hovering"), k!("How long the pointer rests before it opens"), slider("island", "hover_delay_ms", 0.0, 1000.0, 20.0, " ms", |c| c.island.hover_delay_ms as f32)),
                row(k!("Close after leaving"), "", slider("island", "collapse_delay_ms", 0.0, 1500.0, 20.0, " ms", |c| c.island.collapse_delay_ms as f32)),
                row(k!("Popup time"), k!("How long volume, caps lock… popups stay"), slider("popups", "duration_ms", 800.0, 5000.0, 100.0, " ms", |c| c.popups.duration_ms as f32)),
            ],
        },
        Page {
            title: k!("Popups"),
            glyph: '\u{E7E7}',
            subtitle: k!("What drops down from the island"),
            colour: Rgba(0x7C, 0x5C, 0xF5, 0xFF),
            rows: vec![
                row(k!("Volume"), "", toggle("popups", "volume", |c| c.popups.volume)),
                row(k!("Microphone mute"), "", toggle("popups", "mic", |c| c.popups.mic)),
                row(k!("Caps Lock"), "", toggle("popups", "caps_lock", |c| c.popups.caps_lock)),
                row(k!("Brightness"), "", toggle("popups", "brightness", |c| c.popups.brightness)),
                row(k!("Bluetooth devices"), k!("With their battery, when they tell Windows"), toggle("popups", "bluetooth", |c| c.popups.bluetooth)),
                row(k!("Bluetooth devices disconnecting"), "", toggle("popups", "bluetooth_gone", |c| c.popups.bluetooth_gone)),
                row(k!("Wi-Fi"), k!("When a network connects or disconnects"), toggle("popups", "wifi", |c| c.popups.wifi)),
                row(k!("Charger"), k!("When it goes in or out, with the battery"), toggle("popups", "power", |c| c.popups.power)),
                row(k!("Something copied"), k!("Says text, image or file, never what is in it"), toggle("popups", "copied", |c| c.popups.copied)),
                row(k!("Memory nearly full"), k!("With the app that uses the most of it"), toggle("popups", "memory", |c| c.popups.memory)),
                row(k!("Laptop very hot"), k!("After a few minutes, at most once an hour"), toggle("popups", "heat", |c| c.popups.heat)),
                row(k!("Notifications"), k!("New notifications drop down from the island"), toggle("popups", "notifications", |c| c.popups.notifications)),
            ],
        },
        Page {
            title: k!("Taskbar"),
            glyph: '\u{E75B}',
            subtitle: k!("Browline's own dock"),
            colour: Rgba(0x2F, 0x7F, 0xEA, 0xFF),
            rows: on_the_dock(vec![
                row(
                    k!("Use Browline's taskbar"),
                    k!("Turn it on to change the settings below. Windows' own taskbar hides meanwhile."),
                    toggle("taskbar", "enabled", |c| c.taskbar.enabled),
                ),
                row(
                    k!("Shape"),
                    k!("Two lenses joined by the glasses, one that hangs from the edge, or one that floats"),
                    Control::Choice {
                        table: "taskbar",
                        key: "shape",
                        options: &[("frame", k!("Glasses")), ("notch", k!("Notch")), ("island", k!("Island"))],
                        get: |c| match c.taskbar.shape {
                            BarShape::Frame => "frame",
                            BarShape::Notch => "notch",
                            BarShape::Island => "island",
                        },
                    },
                ).apart(),
                row(
                    k!("Length"),
                    k!("Fitted to its apps, or along the whole edge like Windows' taskbar"),
                    Control::Choice {
                        table: "taskbar",
                        key: "width",
                        options: &[("fit", k!("Fit")), ("full", k!("Full width")), ("maximized", k!("Full over maximised windows"))],
                        get: |c| match c.taskbar.width {
                            BarWidth::Fit => "fit",
                            BarWidth::Full => "full",
                            BarWidth::Maximized => "maximized",
                        },
                    },
                ),
                row(
                    k!("Side"),
                    k!("The dock sits in the middle of this edge"),
                    Control::Choice {
                        table: "taskbar",
                        key: "edge",
                        options: &[("auto", k!("Same as Windows")), ("bottom", k!("Bottom")), ("left", k!("Left")), ("right", k!("Right")), ("top", k!("Top"))],
                        get: |c| match c.taskbar.edge {
                            BarEdge::Auto => "auto",
                            BarEdge::Bottom => "bottom",
                            BarEdge::Left => "left",
                            BarEdge::Right => "right",
                            BarEdge::Top => "top",
                        },
                    },
                ),
                row(
                    k!("Icons on a side dock"),
                    k!("Start at the top and add below, or centred along the side"),
                    Control::Choice {
                        table: "taskbar",
                        key: "vertical_align",
                        options: &[("centre", k!("Centred")), ("top", k!("From the top"))],
                        get: |c| match c.taskbar.vertical_align {
                            VerticalAlign::Top => "top",
                            VerticalAlign::Centre => "centre",
                        },
                    },
                ),
                row(
                    k!("Auto-hide"),
                    k!("Push the pointer against the edge to bring the dock back"),
                    toggle("taskbar", "autohide", |c| c.taskbar.hiding() != BarHide::Off),
                ).apart(),
                row(
                    k!("Hide the dock"),
                    k!("With Auto-hide on"),
                    Control::Choice {
                        table: "taskbar",
                        key: "hide",
                        options: &[("maximized", k!("Over maximised windows")), ("always", k!("Always"))],
                        get: |c| match c.taskbar.hide {
                            BarHide::Always => "always",
                            BarHide::Maximized | BarHide::Off => "maximized",
                        },
                    },
                ).needs(|c| c.taskbar.enabled && c.taskbar.hiding() != BarHide::Off),
                row(k!("Windows go under the dock"), k!("With Auto-hide off: maximised windows fill the screen"), toggle("taskbar", "under", |c| c.taskbar.under)).needs(|c| c.taskbar.enabled && c.taskbar.hiding() == BarHide::Off),
                row(
                    k!("Screens"),
                    "",
                    Control::Choice {
                        table: "taskbar",
                        key: "monitors",
                        options: &[("all", k!("Every screen")), ("primary", k!("Main screen"))],
                        get: |c| match c.taskbar.monitors {
                            BarMonitors::All => "all",
                            BarMonitors::Primary => "primary",
                        },
                    },
                ).apart(),
                row(
                    k!("Apps on each screen"),
                    k!("With more than one screen"),
                    Control::Choice {
                        table: "taskbar",
                        key: "apps",
                        options: &[("all", k!("All apps")), ("screen", k!("Only that screen's")), ("open", k!("Only open apps"))],
                        get: |c| match c.taskbar.apps {
                            BarApps::All => "all",
                            BarApps::Screen => "screen",
                            BarApps::Open => "open",
                        },
                    },
                ),
                row(
                    k!("Tray icons"),
                    k!("With more than one screen"),
                    Control::Choice {
                        table: "taskbar",
                        key: "tray",
                        options: &[("primary", k!("Main screen")), ("all", k!("Every screen"))],
                        get: |c| match c.taskbar.tray {
                            BarMonitors::Primary => "primary",
                            BarMonitors::All => "all",
                        },
                    },
                ),
                row(k!("Unread badges"), k!("Counts an app's new notifications on its icon"), toggle("taskbar", "badges", |c| c.taskbar.badges)).apart(),
                row(
                    k!("Come out for attention"),
                    k!("An app that calls for you brings the hidden taskbar out for a moment. Off, it only gets a small mark"),
                    toggle("taskbar", "attention", |c| c.taskbar.attention),
                ),
                row(
                    k!("Start button"),
                    k!("Browline's glasses, or the Windows logo"),
                    Control::Choice {
                        table: "taskbar",
                        key: "start_logo",
                        options: &[("accent", "Browline"), ("windows", "Windows")],
                        get: |c| if c.taskbar.start_logo == StartLogo::Windows { "windows" } else { "accent" },
                    },
                ),
                row(k!("Start on the dock"), k!("Off: the Windows key still opens Start"), toggle("taskbar", "start", |c| c.taskbar.start)),
                row(k!("Search on the dock"), k!("A button to find apps, files and more"), toggle("taskbar", "search", |c| c.taskbar.search)),
                row(
                    k!("Search opens"),
                    k!("Browline's own Find, ready to type, or Windows' search; Win+S stays Windows'"),
                    Control::Choice {
                        table: "taskbar",
                        key: "search_opens",
                        options: &[("browline", k!("Browline")), ("windows", k!("Windows"))],
                        get: |c| if c.taskbar.search_opens == SearchOpens::Windows { "windows" } else { "browline" },
                    },
                ),
                row(k!("Microphone on the dock"), k!("Shows when it's muted or in use; a click opens its settings"), toggle("taskbar", "mic", |c| c.taskbar.mic)),
                row(k!("Network on the dock"), k!("Wi-Fi or cable; a click shows how fast it is"), toggle("taskbar", "network", |c| c.taskbar.network)),
                row(k!("Network speed always shown"), k!("Down and up beside the icon, every second"), toggle("taskbar", "net_speed", |c| c.taskbar.net_speed)),
                row(
                    k!("Processor and memory"),
                    k!("How busy each is; a click opens Watch"),
                    Control::Choice {
                        table: "taskbar",
                        key: "load",
                        options: &[("off", k!("Off")), ("processor", k!("Processor")), ("memory", k!("Memory")), ("both", k!("Both"))],
                        get: |c| match c.taskbar.load {
                            LoadShow::Off => "off",
                            LoadShow::Processor => "processor",
                            LoadShow::Memory => "memory",
                            LoadShow::Both => "both",
                        },
                    },
                ),
                row(k!("Connected devices"), k!("A ring for the battery of Bluetooth headphones, mice and keyboards that say how full they are"), toggle("taskbar", "devices", |c| c.taskbar.devices)),
                row(k!("Sound on the dock"), k!("Its level; a click opens the volume, the wheel over it turns it"), toggle("taskbar", "sound", |c| c.taskbar.sound)),
                row(k!("Keyboard language"), k!("Shown when you have more than one; a click switches"), toggle("taskbar", "language", |c| c.taskbar.language)),
                row(k!("IME mode"), k!("Whether a Chinese, Japanese or Korean keyboard types its own letters or English"), toggle("taskbar", "ime", |c| c.taskbar.ime)),
                row(
                    k!("Quick settings"),
                    k!("What a click on the network, sound or battery opens: Browline's own panel, the island, or Windows'"),
                    Control::Choice {
                        table: "taskbar",
                        key: "battery",
                        options: &[("panel", k!("Browline")), ("island", k!("Island")), ("windows", k!("Windows"))],
                        get: |c| match c.taskbar.battery {
                            BatteryOpens::Panel => "panel",
                            BatteryOpens::Island => "island",
                            BatteryOpens::Windows => "windows",
                        },
                    },
                ),
                row(
                    k!("Quick settings button"),
                    k!("Volume, Wi-Fi and more in one click"),
                    Control::Choice {
                        table: "taskbar",
                        key: "quick",
                        options: &[("auto", k!("Desktop PCs only")), ("always", k!("Always")), ("never", k!("Never"))],
                        get: |c| match c.taskbar.quick {
                            QuickButton::Auto => "auto",
                            QuickButton::Always => "always",
                            QuickButton::Never => "never",
                        },
                    },
                ),
                row(k!("Clock on the dock"), k!("The notch already shows the time when nothing is playing"), toggle("taskbar", "clock", |c| c.taskbar.clock)),
                row(k!("Volume with the wheel"), k!("Scroll over the dock to turn the volume"), toggle("taskbar", "wheel_volume", |c| c.taskbar.wheel_volume)),
                row(k!("Show desktop"), k!("A thin strip at the end of the dock"), toggle("taskbar", "desktop", |c| c.taskbar.desktop)),
                row(k!("Line on Show desktop"), k!("Without it, the strip lights up only under the pointer"), toggle("taskbar", "desktop_line", |c| c.taskbar.desktop && c.taskbar.desktop_line)),
                row(k!("Icon zoom"), k!("Icons grow under the pointer"), toggle("taskbar", "zoom", |c| c.taskbar.zoom)).apart(),
                row(
                    k!("Animation speed"),
                    k!("How fast the dock moves"),
                    Control::Choice {
                        table: "taskbar",
                        key: "speed",
                        options: &[("calm", k!("Calm")), ("normal", k!("Normal")), ("quick", k!("Quick"))],
                        get: |c| match c.taskbar.speed {
                            BarSpeed::Calm => "calm",
                            BarSpeed::Normal => "normal",
                            BarSpeed::Quick => "quick",
                        },
                    },
                ),
                row(k!("Size"), k!("How thick the dock is"), slider("taskbar", "height", 32.0, 72.0, 2.0, "", |c| c.taskbar.height_dip())),
                row(k!("Icon size"), k!("How large the app icons are"), slider("taskbar", "icons", 100.0, 150.0, 10.0, "%", |c| c.taskbar.icons.clamp(100.0, 150.0))),
                row(k!("Gap from edge"), k!("Space between an island dock and the screen edge"), slider("taskbar", "gap", 0.0, 24.0, 1.0, "", |c| c.taskbar.gap.clamp(0.0, 24.0))),
            ]),
        },
        Page {
            title: k!("Recent apps"),
            glyph: '\u{E7C4}',
            subtitle: k!("Alt+Tab with live pictures, in the middle of the screen"),
            colour: Rgba(0x3E, 0x9B, 0xD6, 0xFF),
            rows: vec![
                row(
                    k!("Browline's Alt+Tab"),
                    k!("Quick taps switch at once; hold Alt to see your windows. Off, Windows' own answers"),
                    toggle("recent", "enabled", |c| c.recent.enabled),
                ),
                row(k!("One app's windows"), k!("Alt and the key above Tab"), toggle("recent", "same_app", |c| c.recent.same_app)),
                row(
                    k!("Three-finger swipe"),
                    k!("Slide left or right to choose, lift to switch. Down shows the desktop and up Task View, as in Windows"),
                    toggle("recent", "swipe", |c| c.recent.swipe),
                ),
            ],
        },
        Page {
            title: k!("Tabs"),
            glyph: '\u{E8A9}',
            subtitle: k!("Which tabs the open island has, and their keys"),
            colour: Rgba(0x13, 0xAF, 0xA8, 0xFF),
            rows: PANELS
                .iter()
                .filter_map(|name| PanelId::from_config_name(name).map(|id| row(id.title(), id.about(), Control::Panel(name))))
                .chain([
                    row(
                        k!("Search key"),
                        k!("Opens Find from any app"),
                        Control::Choice {
                            table: "search",
                            key: "key",
                            options: SEARCH_KEYS,
                            get: |c| chosen_key(SEARCH_KEYS, c.search.key),
                        },
                    ).apart(),
                    row(k!("Win+A opens Adjust"), k!("Off: Win+A opens Windows' quick settings again"), toggle("island", "win_a", |c| c.island.win_a)),
                    row(
                        k!("Screenshot key"),
                        k!("Pick an area or a window, from any app"),
                        Control::Choice {
                            table: "screenshots",
                            key: "key",
                            options: SHOT_KEYS,
                            get: |c| chosen_key(SHOT_KEYS, c.screenshots.key),
                        },
                    ),
                    row(k!("Copy screenshots"), k!("Ready to paste; each one is saved in your Screenshots folder too"), toggle("screenshots", "copy", |c| c.screenshots.copy)),
                    row(k!("Preview files with Space"), k!("In Explorer and on the desktop; arrow keys go on, Space or Esc closes"), toggle("preview", "enabled", |c| c.preview.enabled)).apart(),
                    row(k!("New wallpaper every day"), k!("From the section you switch \"Daily\" on for under Decorate"), toggle("wallpapers", "daily", |c| c.wallpapers.daily)),
                    row(
                        k!("Temperature"),
                        k!("For the weather under Glance"),
                        Control::Choice {
                            table: "widgets",
                            key: "units",
                            options: &[("auto", k!("Auto")), ("celsius", "°C"), ("fahrenheit", "°F")],
                            get: |c| c.widgets.units.name(),
                        },
                    ),
                    row(k!("Task Manager rows"), k!("Apps listed under Watch"), slider("taskmgr", "rows", 4.0, 12.0, 1.0, "", |c| c.taskmgr.rows as f32)).apart(),
                    row(
                        k!("Task Manager order"),
                        "",
                        Control::Choice {
                            table: "taskmgr",
                            key: "sort",
                            options: &[("cpu", k!("Processor")), ("memory", k!("Memory"))],
                            get: |c| if c.taskmgr.sort == SortBy::Memory { "memory" } else { "cpu" },
                        },
                    ),
                ])
                .collect(),
        },
        Page {
            title: k!("Music"),
            glyph: '\u{E8D6}',
            subtitle: k!("Lyrics and colours while something plays"),
            colour: Rgba(0xF0, 0x48, 0x7F, 0xFF),
            rows: vec![
                row(
                    k!("Synced lyrics"),
                    k!("Fetched from LRCLIB using only the song title and artist"),
                    toggle("music", "lyrics", |c| c.music.lyrics),
                ),
                row(
                    k!("Lyrics on closed island"),
                    k!("Show the current line on the closed island while playing"),
                    toggle("music", "closed_lyrics", |c| c.music.closed_lyrics),
                ),
                row(k!("Island in the music's colour"), k!("While something plays"), toggle("music", "tint", |c| c.music.tint)),
                row(k!("Clock while music plays"), k!("On the closed island, between the cover and the bars"), toggle("music", "clock", |c| c.music.clock)),
                row(k!("Only icons on the buttons"), k!("Under the record: the apps' icons, without their names"), toggle("music", "icons_only", |c| c.music.icons_only)),
                row(k!("Player to follow"), k!("When several apps have music, the island shows this one"), Control::Player),
                row(k!("Apps hidden in Listen"), k!("Their sound never shows there; press one to bring it back"), Control::HiddenPlayers),
            ],
        },
        Page {
            title: k!("Calendar"),
            glyph: '\u{E787}',
            subtitle: k!("Events from the calendars you use"),
            colour: Rgba(0xE8, 0x45, 0x45, 0xFF),
            rows: vec![
                row(k!("Your calendars"), k!("Google Calendar, Outlook or Todoist, by their secret link"), Control::Calendars),
                row(k!("A note before events"), k!("On the island, 10 minutes before each one starts"), toggle("calendar", "notes", |c| c.calendar.notes)),
            ],
        },
        Page {
            title: k!("Clipboard"),
            glyph: '\u{E77F}',
            subtitle: k!("What you copy, kept for later"),
            colour: Rgba(0xE3, 0x9D, 0x12, 0xFF),
            rows: vec![
                row(k!("Clipboard history"), k!("Keep what you copy"), toggle("clipboard", "enabled", |c| c.clipboard.enabled)),
                row(k!("Paste on click"), k!("Clicking an item also pastes it where you were typing"), toggle("clipboard", "paste_on_click", |c| c.clipboard.paste_on_click)),
                row(k!("Keep password copies"), k!("Hidden on screen and encrypted for your Windows account"), toggle("clipboard", "capture_private", |c| c.clipboard.capture_private)),
                row(k!("Items to keep"), k!("Pinned items are always kept"), slider("clipboard", "max_items", 20.0, 500.0, 10.0, "", |c| c.clipboard.max_items as f32)),
                row(k!("Apps not kept"), k!("Their copies stay out of the history"), Control::Skipped),
            ],
        },
        Page {
            title: k!("Notifications"),
            glyph: '\u{EA8F}',
            subtitle: k!("Windows notifications in the island"),
            colour: Rgba(0x2E, 0xAD, 0x5B, 0xFF),
            rows: vec![
                row(k!("Show notifications"), k!("Mirror Windows notifications in the island"), toggle("notifications", "enabled", |c| c.notifications.enabled)),
                row(
                    k!("Pop up when Windows' banners are off"),
                    k!("Turn off an app's banners in Windows to see it only here"),
                    toggle("notifications", "without_banners", |c| c.notifications.without_banners),
                ),
                row(k!("Muted apps"), k!("These never pop up"), Control::Muted),
            ],
        },
        Page { title: k!("Data & about"), glyph: '\u{E946}', subtitle: k!("Where things are kept, and the version"), colour: Rgba(0xA0, 0x71, 0x4F, 0xFF), rows: vec![row(k!("Data folder"), k!("Settings and clipboard history live here"), Control::DataFolder), row(k!("Backup"), k!("Settings, notes, tasks and reminders in one file"), Control::Backup), row(k!("About Browline"), "", Control::Updates)] },
    ]
}

/// The settings as they are when nobody has changed any, with the theme
/// `now` has: some follow the theme.
pub fn usual_for(now: &Config) -> Config {
    crate::config::parse(&format!("theme = {}\n", toml_string(&now.theme))).unwrap_or_default()
}

/// What the column on the left shows: the pages in six groups, each a few
/// sections one under the other.
pub fn groups() -> Vec<Page> {
    let mut all = pages();
    let mut take = |title: &str| {
        let at = all.iter().position(|p| p.title == title).expect("a page of this name");
        all.remove(at)
    };
    let section = |title, about, mut rows: Vec<Row>| {
        if let Some(first) = rows.first_mut() {
            first.head = Some((title, about));
        }
        rows
    };
    let whole = |p: Page| section(p.title, p.subtitle, p.rows);

    // Starting, updates and the language are no matter of the notch.
    let mut general = take("General");
    let language = general.rows.pop().expect("its last row");
    let closed = general.rows.split_off(3);
    general.rows.push(language);

    let mut look = take("Appearance");
    let mut bar = take("Taskbar");
    let speed = bar.rows.iter().position(|r| r.control.key() == Some(("taskbar", "speed"))).expect("how fast it moves");
    let speed = bar.rows.remove(speed);
    let clock = look.rows.iter().position(|r| r.control.key() == Some(("island", "collapsed_w"))).unwrap_or(look.rows.len());
    look.rows.insert(clock, speed.apart());
    let mut looks = section(k!("Complete looks"), k!("One click changes the theme, the notch, the clock and the taskbar together"), vec![row("", "", Control::Looks)]);
    looks.extend(section(k!("Details"), look.subtitle, look.rows));

    let join = |parts: Vec<Vec<Row>>| parts.into_iter().flatten().collect::<Vec<Row>>();
    let opening = take("Behaviour");
    let opening = section(k!("Opening"), opening.subtitle, opening.rows);
    let notch = join(vec![section(k!("Closed"), k!("Where the notch is, and what it shows"), closed), opening, whole(take("Popups")), whole(take("Tabs"))]);
    let recent = whole(take("Recent apps"));
    let habits = section(
        k!("Habits"),
        k!("Small jobs that Browline does by itself, each time something happens"),
        vec![row(k!("Your habits"), k!("Type a new one in Find, in plain English"), Control::Habits)],
    );
    let more = join(vec![
        section(general.title, k!("Starting, updates and the language"), general.rows),
        whole(take("Music")),
        whole(take("Calendar")),
        whole(take("Clipboard")),
        whole(take("Notifications")),
        whole(take("Data & about")),
    ]);
    let group = |title, glyph, rows| Page { title, glyph, subtitle: "", colour: Rgba(0, 0, 0, 0), rows };
    vec![
        group(k!("Look"), '\u{E790}', looks),
        group(k!("Notch"), '\u{E7F4}', notch),
        group(bar.title, bar.glyph, whole(bar)),
        group(k!("Recent apps"), '\u{E7C4}', recent),
        group(k!("Habits"), '\u{E8EE}', habits),
        group(k!("More"), '\u{E712}', more),
    ]
}

/// The `panels` list after switching `name` on or off; switched-on tabs go
/// back to their usual place relative to the others.
pub fn toggle_panel(current: &[String], name: &str, on: bool) -> Vec<String> {
    if on { with_panel(current, name) } else { current.iter().filter(|p| p.as_str() != name).cloned().collect() }
}

/// The slider value under `frac` (0..=1 along the track), snapped to `step`.
pub fn slider_value(frac: f32, min: f32, max: f32, step: f32) -> f32 {
    let v = min + frac.clamp(0.0, 1.0) * (max - min);
    ((v - min) / step).round() * step + min
}

/// A slider value as TOML: whole numbers without a decimal point where the
/// config field is an integer.
pub fn slider_toml(v: f32, step: f32) -> String {
    if step >= 1.0 && v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v:.1}") }
}

/// The choices of `general.language`: its value and what the chip says,
/// following Windows first. Each language's name is in its own words.
pub fn languages() -> Vec<(&'static str, &'static str)> {
    std::iter::once((crate::i18n::SYSTEM, k!("Same as Windows"))).chain(Lang::ALL.into_iter().map(|l| (l.code(), l.native_name()))).collect()
}

/// Which of `languages` is chosen: an unknown value follows Windows.
pub fn chosen_language(value: &str) -> &'static str {
    Lang::from_code(value).map_or(crate::i18n::SYSTEM, Lang::code)
}

/// The closed island is there to be seen, now and then at least.
fn stays(c: &Config) -> bool {
    c.island.dodge != Dodge::Always
}

/// What a switch turned `on` needs on too: the line is on the Show desktop strip.
pub fn needs(table: &str, key: &str, on: bool) -> Option<&'static str> {
    (on && (table, key) == ("taskbar", "desktop_line")).then_some("desktop")
}

/// Is this theme a glass (see-through) one, for its preview card.
pub fn is_glass(b: Backdrop) -> bool {
    b == Backdrop::Glass
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::edit::set_value;

    #[test]
    fn every_row_writes_a_key_the_config_accepts() {
        let c = Config::default();
        for page in pages() {
            for r in page.rows {
                let (table, key, value) = match r.control {
                    Control::Toggle { table, key, get } => (table, key, get(&c).to_string()),
                    Control::Choice { table, key, get, .. } => (table, key, toml_string(get(&c))),
                    Control::Slider { table, key, step, get, .. } => (table, key, slider_toml(get(&c), step)),
                    _ => continue,
                };
                let text = set_value("", table, key, &value);
                let parsed = crate::config::parse(&text);
                assert!(parsed.is_ok(), "{table}.{key} = {value}: {:?}", parsed.err());
                // Until it is chosen, there is none in the file.
                if key == "transparency" {
                    assert_eq!(parsed.unwrap().active_theme(), c.active_theme());
                    continue;
                }
                // Off while Show desktop is, whatever it is set to.
                if key == "desktop_line" {
                    continue;
                }
                assert_eq!(parsed.unwrap(), c, "{table}.{key} default must round-trip");
            }
        }
    }

    #[test]
    fn the_line_brings_the_show_desktop_strip_with_it() {
        let line = pages().into_iter().flat_map(|p| p.rows).find_map(|r| match r.control {
            Control::Toggle { key: "desktop_line", get, .. } => Some(get),
            _ => None,
        });
        let line = line.expect("its row");
        let mut c = Config::default();
        assert!(!c.taskbar.desktop && !line(&c), "no strip, no line");
        c.taskbar.desktop = true;
        assert!(line(&c));
        assert_eq!(needs("taskbar", "desktop_line", true), Some("desktop"));
        assert_eq!((needs("taskbar", "desktop_line", false), needs("taskbar", "clock", true)), (None, None));
    }

    #[test]
    fn taskbar_page_edits_the_taskbar_section() {
        let page = pages().into_iter().find(|p| p.title == "Taskbar").expect("Taskbar page");
        let keys: Vec<&str> = page
            .rows
            .iter()
            .filter_map(|r| match r.control {
                Control::Toggle { table: "taskbar", key, .. }
                | Control::Choice { table: "taskbar", key, .. }
                | Control::Slider { table: "taskbar", key, .. } => Some(key),
                _ => None,
            })
            .collect();
        assert_eq!(
            keys,
            ["enabled", "shape", "width", "edge", "vertical_align", "autohide", "hide", "under", "monitors", "apps", "tray", "badges", "attention", "start_logo", "start", "search", "search_opens", "mic", "network", "net_speed", "load", "devices", "sound", "language", "ime", "battery", "quick", "clock", "wheel_volume", "desktop", "desktop_line", "zoom", "speed", "height", "icons", "gap"]
        );
    }

    #[test]
    fn choice_options_are_valid_values() {
        for page in pages() {
            for r in page.rows {
                if let Control::Choice { table, key, options, .. } = r.control {
                    for (v, _) in options {
                        assert!(crate::config::parse(&set_value("", table, key, &toml_string(v))).is_ok(), "{table}.{key} = {v}");
                    }
                }
            }
        }
    }

    #[test]
    fn panels_switch_back_on_in_their_usual_place() {
        let cur = ["music", "clipboard"].map(String::from);
        assert_eq!(toggle_panel(&cur, "taskmgr", true), ["music", "taskmgr", "clipboard"]);
        assert_eq!(toggle_panel(&cur, "music", false), ["clipboard"]);
        assert_eq!(toggle_panel(&cur, "music", true), ["music", "clipboard"]);
    }

    #[test]
    fn every_setting_is_in_one_group_and_every_section_has_a_name() {
        let groups = groups();
        let keys = |all: &[Page]| {
            let mut v: Vec<String> = all.iter().flat_map(|p| &p.rows).map(|r| format!("{} {:?}", r.label, r.control.key())).filter(|k| k != " None" && k != "Your habits None").collect();
            v.sort();
            v
        };
        assert_eq!(keys(&groups), keys(&pages()), "none lost, none twice");
        for g in &groups {
            assert!(g.rows[0].head.is_some(), "{}", g.title);
            assert!(g.rows.iter().filter_map(|r| r.head).all(|(name, about)| !name.is_empty() && !about.is_empty()), "{}", g.title);
        }
    }

    #[test]
    fn only_what_was_changed_goes_back_to_usual() {
        let usual = |text: &str| {
            let now = crate::config::parse(text).unwrap();
            let plain = usual_for(&now);
            groups().into_iter().flat_map(|p| p.rows).filter_map(|r| r.usual(&now, &plain).map(|v| (r.control.key().unwrap().1, v))).collect::<Vec<_>>()
        };
        assert_eq!(usual(""), []);
        assert_eq!(usual("[island]\nclock_style = \"neon\"\n[popups]\nmic = false\n"), [("clock_style", "\"simple\"".to_string()), ("mic", "true".into())]);
        assert!(usual("theme = \"ocean\"").is_empty(), "a theme's own corners are usual with it");
    }

    fn cards_of(title: &str) -> Vec<std::ops::Range<usize>> {
        cards(&pages().into_iter().find(|p| p.title == title).expect("page").rows)
    }

    #[test]
    fn rows_are_grouped_into_cards() {
        assert_eq!(cards_of("General"), [0..3, 3..9, 9..15, 15..16, 16..17]);
        // The Dynamic Island and the theme cards stand alone; sizes and corners each have their own card.
        assert_eq!(cards_of("Appearance"), [0..1, 1..2, 2..6, 6..8, 8..13, 13..16]);
        let behaviour = cards_of("Behaviour");
        assert_eq!((behaviour.len(), behaviour[0].clone()), (1, 0..5));
        assert_eq!(cards_of("Data & about"), [0..1, 1..2, 2..3]);
        let tabs = cards_of("Tabs");
        assert_eq!(tabs[0], 0..PANELS.len(), "tabs on and off share the first card");
    }

    #[test]
    fn every_row_is_in_exactly_one_card() {
        for page in pages() {
            let all: Vec<usize> = cards(&page.rows).into_iter().flatten().collect();
            assert_eq!(all, (0..page.rows.len()).collect::<Vec<_>>(), "{}", page.title);
        }
    }

    #[test]
    fn each_page_has_its_own_colour_and_a_subtitle() {
        let all = pages();
        for (i, a) in all.iter().enumerate() {
            assert!(!a.subtitle.is_empty(), "{}", a.title);
            assert_eq!(a.colour.3, 0xFF, "{}", a.title);
            for b in &all[i + 1..] {
                assert_ne!(a.colour, b.colour, "{} and {}", a.title, b.title);
            }
        }
    }

    #[test]
    fn every_language_is_offered_after_following_windows() {
        let all = languages();
        assert_eq!(all.len(), 14);
        assert!(all.iter().any(|&(v, name)| v == "he" && name == "עברית"));
        assert_eq!(all[0], ("system", "Same as Windows"));
        assert!(all.iter().any(|&(v, name)| v == "zh-CN" && name == "简体中文"));
        for (v, _) in &all {
            let text = set_value("", "general", "language", &toml_string(v));
            assert_eq!(crate::config::parse(&text).expect("language parses").general.language, *v);
            assert_eq!(chosen_language(v), *v);
        }
        assert_eq!(chosen_language("tlh"), "system");
        assert_eq!(chosen_language("PT-br"), "pt-BR");
    }

    #[test]
    fn slider_snaps_to_its_step() {
        assert_eq!(slider_value(0.0, 0.0, 1000.0, 50.0), 0.0);
        assert_eq!(slider_value(0.26, 0.0, 1000.0, 50.0), 250.0);
        assert_eq!(slider_value(2.0, 4.0, 12.0, 1.0), 12.0);
        assert_eq!(slider_toml(250.0, 50.0), "250");
    }
}
