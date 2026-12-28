//! Short popups (volume, mic, caps lock, brightness, Bluetooth, errors,
//! notifications), one at a time: levels and single words in a small pill,
//! the rest at `SizeClass::Popup`.

pub mod osd;
pub mod sources;
pub mod volume_keys;

use std::collections::VecDeque;
use std::mem::discriminant;

use crate::clipboard::watch::Kind;
use crate::config::Rgba;
use crate::controls::panel::battery_color;
use crate::controls::power::Power;
use crate::i18n::{tr, trf};
use crate::layout::{RectF, SizeClass};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Debug, PartialEq)]
pub enum PopupKind {
    Volume { level: f32, muted: bool },
    Mic(bool),
    Caps(bool),
    Brightness(u8),
    /// `audio`: headphones or a speaker.
    Bluetooth { name: String, battery: Option<u8>, audio: bool },
    /// A Bluetooth device went away.
    BluetoothGone { name: String },
    /// A Wi-Fi network joined, or left.
    Wifi { name: String, connected: bool },
    Error(String),
    /// The Widgets tab's timer ran out.
    Timer { minutes: u32 },
    /// A focus session is over.
    Focus { minutes: u32 },
    /// A reminder from the Calendar tab.
    Reminder { what: String, when: String },
    /// `aumid`: the app it came from, opened by a click (empty: unknown).
    Notification { app: String, title: String, body: String, aumid: String },
    /// The charger went in or out.
    Power(Power),
    Copied(Kind),
    /// A screenshot of ours was saved.
    Shot { copied: bool },
    /// Something the Tools tab has done (or couldn't do).
    Note { glyph: char, title: String, detail: String },
    /// A job is done, or comes soon; a click does these to take it back.
    Did { glyph: char, title: String, detail: String, undo: Vec<crate::jobs::Job> },
}

const ERROR_MS: u64 = 5000;
const TIMER_MS: u64 = 8000;
const REMINDER_MS: u64 = 12_000;
const LONG_MS: u64 = 3000;
/// Time to read it and to click it.
const UNDO_MS: u64 = 6000;
/// Long enough for a battery's numbers, which come a little later.
const BATTERY_MS: u64 = 4500;

impl PopupKind {
    /// How long this kind shows; `configured` is `popups.duration_ms`.
    fn duration(&self, configured: u64) -> u64 {
        match self {
            PopupKind::Error(_) => ERROR_MS,
            PopupKind::Timer { .. } | PopupKind::Focus { .. } => TIMER_MS,
            PopupKind::Did { undo, .. } => if undo.is_empty() { LONG_MS } else { UNDO_MS },
            PopupKind::Reminder { .. } => REMINDER_MS,
            PopupKind::Bluetooth { .. } | PopupKind::Power(_) => BATTERY_MS,
            PopupKind::BluetoothGone { .. } | PopupKind::Wifi { .. } | PopupKind::Notification { .. } | PopupKind::Note { .. } => LONG_MS,
            _ => configured,
        }
    }

    /// The island's size for it.
    pub fn size(&self) -> SizeClass {
        match self {
            PopupKind::Volume { .. } | PopupKind::Brightness(_) | PopupKind::Mic(_) | PopupKind::Caps(_) | PopupKind::Copied(_) | PopupKind::Shot { .. } => SizeClass::Level,
            PopupKind::Bluetooth { .. } | PopupKind::Power(_) | PopupKind::BluetoothGone { .. } | PopupKind::Wifi { .. } | PopupKind::Error(_) | PopupKind::Timer { .. } | PopupKind::Focus { .. } | PopupKind::Reminder { .. } | PopupKind::Notification { .. } | PopupKind::Note { .. } | PopupKind::Did { .. } => {
                SizeClass::Popup
            },
        }
    }

    /// Windows has a popup of its own for it.
    pub fn doubles_windows(&self) -> bool {
        matches!(self, PopupKind::Volume { .. } | PopupKind::Brightness(_))
    }

    /// Waits until it can be seen, when the island is hidden or open.
    pub fn can_wait(&self) -> bool {
        matches!(self, PopupKind::Reminder { .. } | PopupKind::Focus { .. })
    }

    /// `other` takes its place; two reminders both show.
    fn same_variant(&self, other: &PopupKind) -> bool {
        discriminant(self) == discriminant(other) && (!self.can_wait() || self == other)
    }
}

/// One popup at a time. A popup of the same kind replaces the showing one
/// (or a waiting one) and restarts its timer; other kinds wait in order. A
/// waiting popup's time starts when the one before it ends.
#[derive(Default)]
pub struct PopupQueue {
    showing: Option<(PopupKind, u64)>,
    waiting: VecDeque<(PopupKind, u64)>,
}

impl PopupQueue {
    pub fn push(&mut self, mut k: PopupKind, now_ms: u64, duration_ms: u64) {
        // Many headphones connect twice, as two kinds of device.
        if let (PopupKind::Bluetooth { name, battery, audio }, Some((PopupKind::Bluetooth { name: n, battery: b, audio: a }, _))) = (&mut k, &self.showing) {
            if name == n {
                *battery = battery.or(*b);
                *audio |= *a;
            }
        }
        let dur = k.duration(duration_ms);
        if let Some((cur, deadline)) = &mut self.showing {
            if cur.same_variant(&k) {
                *cur = k;
                *deadline = now_ms + dur;
                return;
            }
        } else {
            self.showing = Some((k, now_ms + dur));
            return;
        }
        if let Some(slot) = self.waiting.iter_mut().find(|(w, _)| w.same_variant(&k)) {
            *slot = (k, dur);
        } else {
            self.waiting.push_back((k, dur));
        }
    }

    /// Newer numbers for the popup that shows, which stays no longer for
    /// them; false when another one shows, or nothing new.
    pub fn renew(&mut self, k: PopupKind) -> bool {
        let Some((cur, _)) = &mut self.showing else { return false };
        let same = match (&*cur, &k) {
            (PopupKind::Bluetooth { name: a, .. }, PopupKind::Bluetooth { name: b, .. }) => a == b,
            (PopupKind::Power(a), PopupKind::Power(b)) => a.plugged == b.plugged,
            _ => false,
        };
        let new = same && *cur != k;
        if new {
            *cur = k;
        }
        new
    }

    /// The one that shows stays long enough to read what just came.
    pub fn linger(&mut self, now_ms: u64) {
        const READ_MS: u64 = 2000;
        if let Some((_, until)) = &mut self.showing {
            *until = (*until).max(now_ms + READ_MS);
        }
    }

    /// The popup to show at `now_ms`, advancing past expired ones.
    pub fn current(&mut self, now_ms: u64) -> Option<&PopupKind> {
        while let Some((_, deadline)) = self.showing {
            if now_ms < deadline {
                break;
            }
            self.showing = self.waiting.pop_front().map(|(k, d)| (k, deadline + d));
        }
        self.showing.as_ref().map(|(k, _)| k)
    }

    /// When the showing popup ends (for arming a one-shot timer).
    pub fn deadline(&self) -> Option<u64> {
        self.showing.as_ref().map(|(_, d)| *d)
    }

    /// Empties it; those that hadn't shown yet and must be seen come back.
    pub fn clear(&mut self) -> Vec<PopupKind> {
        self.showing = None;
        self.waiting.drain(..).map(|(k, _)| k).filter(PopupKind::can_wait).collect()
    }
}

/// What a popup shows: an icon, a title, a detail line and optionally a level bar.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupContent {
    pub glyph: char,
    pub title: String,
    pub detail: String,
    /// 0..=1 for level popups (volume, brightness).
    pub level: Option<f32>,
    /// Muted: its level bar is dimmed.
    pub muted: bool,
}

fn on_off(b: bool) -> String {
    if b { tr("On").into() } else { tr("Off").into() }
}

/// A notification's two lines: who it is from, and what it says.
fn notification_lines(app: &str, title: &str, body: &str) -> (String, String) {
    let said = body.lines().map(str::trim).find(|l| !l.is_empty());
    match said {
        None => (app.into(), title.into()),
        Some(said) if title.is_empty() || title == app => (app.into(), said.into()),
        Some(said) => (format!("{app} · {title}"), said.into()),
    }
}

pub fn popup_content(k: &PopupKind) -> PopupContent {
    let (glyph, title, detail, level) = match k {
        PopupKind::Volume { level, muted } => {
            let glyph = match (*muted, *level) {
                (true, _) => '\u{E74F}',
                (_, l) if l < 0.01 => '\u{E992}',
                (_, l) if l < 0.34 => '\u{E993}',
                (_, l) if l < 0.67 => '\u{E994}',
                _ => '\u{E995}',
            };
            let detail = if *muted { tr("Muted").into() } else { format!("{}%", (level * 100.0).round() as u32) };
            (glyph, tr("Volume").into(), detail, Some(*level))
        }
        PopupKind::Mic(muted) => {
            let glyph = if *muted { '\u{EC54}' } else { '\u{E720}' };
            (glyph, tr("Microphone").into(), if *muted { tr("Muted").into() } else { tr("On").into() }, None)
        }
        PopupKind::Caps(on) => ('\u{E765}', tr("Caps Lock").into(), on_off(*on), None),
        PopupKind::Brightness(b) => ('\u{E706}', tr("Brightness").into(), format!("{b}%"), Some(*b as f32 / 100.0)),
        PopupKind::Bluetooth { name, battery, audio } => {
            let detail = match battery {
                Some(b) => format!("{} · {b}%", tr("Connected")),
                None => tr("Connected").into(),
            };
            (if *audio { '\u{E7F6}' } else { '\u{E702}' }, name.clone(), detail, None)
        }
        PopupKind::Power(p) => {
            let title = if p.charging { tr("Charging") } else if p.plugged { tr("Plugged in") } else { tr("On battery") };
            (if p.plugged { '\u{E945}' } else { '\u{E7F8}' }, title.into(), format!("{}%", p.percent), None)
        }
        PopupKind::Copied(kind) => {
            let (glyph, word) = match kind {
                Kind::Text => ('\u{E8D2}', tr("Text")),
                Kind::Image => ('\u{E91B}', tr("Image")),
                Kind::File => ('\u{E7C3}', tr("File")),
                Kind::Files => ('\u{E7C3}', tr("Files")),
                Kind::Screenshot => ('\u{E722}', tr("Screenshot")),
            };
            (glyph, tr("Copied").into(), word.into(), None)
        }
        PopupKind::Shot { copied } => ('\u{E722}', tr("Screenshot").into(), if *copied { tr("Saved and copied") } else { tr("Saved") }.into(), None),
        PopupKind::BluetoothGone { name } => ('\u{E702}', name.clone(), tr("Disconnected").into(), None),
        PopupKind::Wifi { name, connected } => {
            let word = if *connected { tr("Connected") } else { tr("Disconnected") };
            ('\u{E701}', name.clone(), word.into(), None)
        }
        PopupKind::Error(msg) => ('\u{E783}', tr("Settings error").into(), msg.clone(), None),
        PopupKind::Focus { minutes } => ('\u{E7B3}', tr("Look up: your focus session is over").into(), trf("{} min. Rest your eyes for a moment.", &[minutes]), None),
        PopupKind::Timer { minutes } => ('\u{E916}', tr("Time's up").into(), trf("Your {} minute timer", &[minutes]), None),
        PopupKind::Reminder { what, when } => ('\u{E787}', what.clone(), when.clone(), None),
        PopupKind::Notification { app, title, body, .. } => {
            let (head, line) = notification_lines(app, title, body);
            ('\u{EA8F}', head, line, None)
        }
        PopupKind::Note { glyph, title, detail } => (*glyph, title.clone(), detail.clone(), None),
        PopupKind::Did { glyph, title, detail, .. } => (*glyph, title.clone(), detail.clone(), None),
    };
    let muted = matches!(k, PopupKind::Volume { muted: true, .. });
    PopupContent { glyph, title, detail, level, muted }
}

/// The small one: its name and number on one line, a ruler for a level under
/// them; or an icon, a name and a word.
fn draw_small(p: &mut Painter, r: RectF, c: &PopupContent) {
    let theme = p.theme.clone();
    let inner = RectF { x: r.x + 14.0, w: r.w - 28.0, ..r };
    let word = TextStyle { size: 12.5, weight: 600, color: theme.accent, align: Align::Right, ..TextStyle::default() };
    let name = TextStyle { weight: 600, color: theme.text, align: Align::Left, ..word };
    let line = match c.level {
        Some(level) => {
            let color = if c.muted { theme.subtext } else { theme.accent };
            p.slider(RectF { y: r.y + r.h - 20.0, h: 11.0, ..inner }, level, color);
            RectF { y: r.y + 6.0, h: 20.0, ..inner }
        }
        None => inner,
    };
    p.icon(c.glyph, RectF { w: 18.0, ..line }, 14.0, theme.text);
    let (left, right) = (line.x + 26.0, line.x + line.w);
    // Room for the word, however long it is in this language.
    let word_w = (p.text_width(&c.detail, &word).ceil() + 2.0).clamp(46.0, (right - left) / 2.0);
    p.text(&c.detail, RectF { x: right - word_w, w: word_w, ..line }, &word);
    p.text(&c.title, RectF { x: left, w: right - word_w - 8.0 - left, ..line }, &name);
}

/// A battery's ring: green on the charger, red when nearly empty.
pub fn level_color(percent: u8, plugged: bool, usual: Rgba, theme: &crate::config::Theme) -> Rgba {
    match percent {
        _ if plugged => battery_color(true, theme),
        0..=20 => Rgba(0xFF, 0x5A, 0x50, 0xFF),
        _ => usual,
    }
}

/// "31 min" and what then, as far as it is known.
fn time_left(w: &Power) -> Option<(String, String)> {
    let time = crate::screentime::time_text(u64::from(w.minutes?) * 60_000);
    let then = if !w.plugged {
        tr("left").into()
    } else if w.stop >= 100 {
        tr("until full").into()
    } else {
        trf("until {}%", &[&w.stop])
    };
    Some((time, then))
}

/// A battery: a ring as full as it is, whose it is, and how long still.
fn draw_battery(p: &mut Painter, r: RectF, c: &PopupContent, percent: Option<u8>, color: Rgba, side: Option<(String, String)>) {
    let theme = p.theme.clone();
    let d = (r.h - 28.0).min(48.0);
    let ring = RectF { x: r.x + 18.0, y: r.y + (r.h - d) / 2.0, w: d, h: d };
    // No empty ring for one that doesn't say.
    if let Some(b) = percent {
        p.ring(ring, f32::from(b) / 100.0, 4.0, color);
    }
    p.icon(c.glyph, ring, 18.0, if percent.is_some() { color } else { theme.text });
    let mut end = r.x + r.w - 18.0;
    let mid = r.y + r.h / 2.0;
    if let Some((time, then)) = side {
        let st = TextStyle { size: 15.0, weight: 600, color: theme.text, align: Align::Right, ..TextStyle::default() };
        let low = TextStyle { size: 12.5, weight: 400, color: theme.subtext, ..st };
        let w = p.text_width(&time, &st).max(p.text_width(&then, &low)).ceil() + 2.0;
        p.text(&time, RectF { x: end - w, y: mid - 20.0, w, h: 20.0 }, &st);
        p.text(&then, RectF { x: end - w, y: mid, w, h: 18.0 }, &low);
        end -= w + 12.0;
    }
    let x = ring.x + d + 14.0;
    let w = (end - x).max(0.0);
    match percent {
        Some(b) => {
            p.text(&c.title, RectF { x, y: mid - 24.0, w, h: 18.0 }, &TextStyle { size: 12.5, weight: 600, color: theme.subtext, ..TextStyle::default() });
            p.text(&format!("{b}%"), RectF { x, y: mid - 5.0, w, h: 27.0 }, &TextStyle { size: 20.0, weight: 600, color: theme.text, ..TextStyle::default() });
        }
        None => {
            p.text(&c.title, RectF { x, y: mid - 21.0, w, h: 21.0 }, &TextStyle { size: 15.0, weight: 600, color: theme.text, ..TextStyle::default() });
            p.text(&c.detail, RectF { x, y: mid + 1.0, w, h: 18.0 }, &TextStyle { size: 12.5, weight: 400, color: theme.subtext, ..TextStyle::default() });
        }
    }
}

/// Draws a popup filling `r` (the island at the popup's size, under its brow).
pub fn draw(p: &mut Painter, r: RectF, k: &PopupKind) {
    let c = popup_content(k);
    if k.size() == SizeClass::Level {
        return draw_small(p, r, &c);
    }
    let theme = p.theme.clone();
    match k {
        PopupKind::Bluetooth { battery, .. } => {
            let color = battery.map_or(theme.accent, |b| level_color(b, false, theme.accent, &theme));
            return draw_battery(p, r, &c, *battery, color, None);
        }
        PopupKind::Power(w) => {
            let color = level_color(w.percent, w.plugged, theme.accent, &theme);
            return draw_battery(p, r, &c, Some(w.percent), color, time_left(w));
        }
        _ => {}
    }
    let accent = if matches!(k, PopupKind::Error(_)) { Rgba(0xFF, 0x6B, 0x6B, 0xFF) } else { theme.accent };
    // A block down the left side, with the app's own picture once it is
    // ready.
    let side = RectF { w: 56.0, ..r };
    let app = match k {
        PopupKind::Notification { aumid, .. } => crate::ui::app_icons::get(aumid),
        _ => None,
    };
    p.block(side, Rgba(accent.0, accent.1, accent.2, if app.is_some() { 0x24 } else { 0xFF }));
    match app {
        Some(bmp) => p.scaled_image(&bmp, RectF { x: side.x + 12.0, y: side.y + (side.h - 32.0) / 2.0, w: 32.0, h: 32.0 }),
        None => p.icon(c.glyph, side, 22.0, p.ink_on(accent)),
    }
    let text = RectF { x: side.x + side.w + 14.0, w: r.w - side.w - 28.0, ..r };
    let title = TextStyle { size: 15.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = TextStyle { size: 12.5, weight: 400, color: theme.subtext, ..TextStyle::default() };
    let mid = r.y + r.h / 2.0;
    p.text(&c.title, RectF { y: mid - 22.0, h: 21.0, ..text }, &title);
    p.text(&c.detail, RectF { y: mid + 1.0, h: 18.0, ..text }, &sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_popups() {
        let kinds = [
            PopupKind::Volume { level: 0.62, muted: false },
            PopupKind::Error("The file could not be read".into()),
            PopupKind::Did { glyph: '\u{E916}', title: "Every day at 22:00".into(), detail: "Night light on. Click to undo".into(), undo: vec![crate::jobs::Job::NightLight(false)] },
            PopupKind::Note { glyph: '\u{ECAD}', title: "Your laptop is very hot".into(), detail: "93°C inside. Watch shows why.".into() },
            PopupKind::Note { glyph: '\u{E930}', title: "Saved".into(), detail: "holiday.png is in Pictures".into() },
            PopupKind::Bluetooth { name: "Headphones".into(), battery: Some(72), audio: true },
            PopupKind::Bluetooth { name: "Headphones".into(), battery: None, audio: true },
            PopupKind::Power(Power { percent: 62, plugged: true, charging: true, minutes: Some(31), stop: 100 }),
            PopupKind::Power(Power { percent: 18, plugged: false, charging: false, minutes: Some(43), stop: 100 }),
            PopupKind::Copied(Kind::Image),
            PopupKind::Shot { copied: true },
        ];
        for (i, k) in kinds.iter().enumerate() {
            let (w, h) = if k.size() == SizeClass::Level { (260, 52) } else { (360, 76) };
            crate::ui::painter::shot::clear(&format!("popup-{i}"), w, h, |p| {
                let r = RectF { x: 0.0, y: 0.0, w: w as f32, h: h as f32 };
                draw(p, r, k);
            });
        }
    }

    #[test]
    fn a_notification_says_who_it_is_from_and_what() {
        let lines = |title, body| {
            let (a, b) = notification_lines("QQ", title, body);
            format!("{a}|{b}")
        };
        assert_eq!(lines("My phone", "123"), "QQ · My phone|123");
        assert_eq!(lines("My phone", "\n first \nsecond"), "QQ · My phone|first");
        assert_eq!(lines("My phone", ""), "QQ|My phone");
        assert_eq!(lines("QQ", "123"), "QQ|123");
        assert_eq!(lines("", "123"), "QQ|123");
    }

    #[test]
    fn volume_content_shows_percent_and_mute_glyph() {
        let c = popup_content(&PopupKind::Volume { level: 0.42, muted: false });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Volume", "42%", Some(0.42)));
        let m = popup_content(&PopupKind::Volume { level: 0.42, muted: true });
        assert_eq!((m.glyph, m.detail.as_str()), ('\u{E74F}', "Muted"));
    }

    #[test]
    fn a_device_or_network_that_goes_away_says_disconnected() {
        // with names made up here.
        let b = popup_content(&PopupKind::BluetoothGone { name: "Buds".into() });
        assert_eq!((b.glyph, b.title.as_str(), b.detail.as_str()), ('\u{E702}', "Buds", "Disconnected"));
        let on = popup_content(&PopupKind::Wifi { name: "Home".into(), connected: true });
        assert_eq!((on.title.as_str(), on.detail.as_str()), ("Home", "Connected"));
        let off = popup_content(&PopupKind::Wifi { name: "Home".into(), connected: false });
        assert_eq!(off.detail, "Disconnected");
        for k in [PopupKind::BluetoothGone { name: "x".into() }, PopupKind::Wifi { name: "x".into(), connected: true }] {
            assert_eq!(k.size(), SizeClass::Popup);
        }
    }

    #[test]
    fn bluetooth_content_shows_battery_when_known() {
        let c = popup_content(&PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80), audio: true });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Buds", "Connected · 80%", None));
        let n = popup_content(&PopupKind::Bluetooth { name: "Mouse".into(), battery: None, audio: false });
        assert_eq!(n.detail, "Connected");
    }

    #[test]
    fn a_battery_found_later_joins_the_popup_without_keeping_it_longer() {
        let buds = |battery, audio| PopupKind::Bluetooth { name: "Buds".into(), battery, audio };
        let mut q = PopupQueue::default();
        assert!(!q.renew(buds(Some(80), true)), "gone already");
        q.push(buds(None, true), 0, 1500);
        assert!(q.renew(buds(Some(80), true)) && !q.renew(buds(Some(80), true)));
        assert!(!q.renew(PopupKind::Bluetooth { name: "Mouse".into(), battery: Some(5), audio: false }));
        assert_eq!(q.deadline(), Some(BATTERY_MS));
        // Its other half connects: what is known stays.
        q.push(buds(None, false), 100, 1500);
        assert_eq!(q.current(101), Some(&buds(Some(80), true)));
    }

    #[test]
    fn time_is_said_only_when_known_and_until_where_it_stops() {
        let w = Power { percent: 62, plugged: true, charging: true, minutes: Some(31), stop: 100 };
        assert_eq!(time_left(&w).unwrap().1, "until full");
        assert_eq!(time_left(&Power { stop: 80, ..w }).unwrap().1, "until 80%");
        assert_eq!(time_left(&Power { minutes: None, ..w }), None);
        assert_eq!(popup_content(&PopupKind::Power(Power { charging: false, ..w })).title, "Plugged in");
    }

    #[test]
    fn caps_and_mic_content() {
        assert_eq!(popup_content(&PopupKind::Caps(true)).detail, "On");
        assert_eq!(popup_content(&PopupKind::Mic(true)).glyph, '\u{EC54}');
        assert_eq!(popup_content(&PopupKind::Brightness(70)).level, Some(0.7));
    }

    #[test]
    fn same_kind_replaces_and_extends() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.2, muted: false }, 0, 1500);
        q.push(PopupKind::Volume { level: 0.4, muted: false }, 1000, 1500);
        assert_eq!(q.current(2400), Some(&PopupKind::Volume { level: 0.4, muted: false }));
        assert_eq!(q.current(2600), None);
    }

    #[test]
    fn different_kind_queues_fifo() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1500);
        q.push(PopupKind::Mic(true), 100, 1500);
        assert_eq!(q.current(200), Some(&PopupKind::Caps(true)));
        assert_eq!(q.current(1600), Some(&PopupKind::Mic(true)));
        assert_eq!(q.current(3200), None);
    }

    #[test]
    fn two_reminders_for_the_same_time_both_show() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("a"), 0, 1000);
        q.push(r("b"), 0, 1000);
        q.push(r("c"), 0, 1000);
        assert_eq!(q.current(REMINDER_MS - 1), Some(&r("a")));
        assert_eq!(q.current(REMINDER_MS + 1), Some(&r("b")));
        assert_eq!(q.current(2 * REMINDER_MS + 1), Some(&r("c")));
    }

    #[test]
    fn opening_the_island_keeps_the_reminders_not_shown_yet() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("seen"), 0, 1000);
        let focus = PopupKind::Focus { minutes: 25 };
        assert!(focus.can_wait() && focus.duration(1000) == TIMER_MS);
        q.push(PopupKind::Timer { minutes: 5 }, 0, 1000);
        q.push(r("next"), 0, 1000);
        assert_eq!(q.clear(), [r("next")]);
        assert_eq!(q.current(0), None);
    }

    #[test]
    fn expired_popup_advances() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Brightness(50), 0, 1000);
        q.push(PopupKind::Caps(false), 0, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Caps(false)));
        assert!(q.deadline().is_some());
    }

    #[test]
    fn error_uses_5000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Error("bad".into()), 0, 1500);
        assert!(q.current(4999).is_some());
        assert!(q.current(5001).is_none());
    }

    #[test]
    fn a_battery_shows_longer_than_a_note() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80), audio: true }, 0, 1500);
        assert!(q.current(BATTERY_MS - 1).is_some());
        assert!(q.current(BATTERY_MS + 1).is_none());
        q.push(PopupKind::Note { glyph: ' ', title: String::new(), detail: String::new() }, 9000, 1500);
        assert!(q.current(11_999).is_some() && q.current(12_001).is_none());
    }

    #[test]
    fn same_kind_waiting_in_queue_is_updated_in_place() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000);
        q.push(PopupKind::Volume { level: 0.1, muted: false }, 0, 1000);
        q.push(PopupKind::Volume { level: 0.9, muted: false }, 10, 1000);
        assert_eq!(q.current(1001), Some(&PopupKind::Volume { level: 0.9, muted: false }));
    }
}
