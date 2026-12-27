//! Claude's 5-hour and weekly limits on the closed island, from
//! `data\\claude-usage.json`. Two write it, and the newer one counts:
//! Browline, which asks Claude Code's own program for them (`ask.rs`), and a
//! Claude Code status line command (scripts/claude-usage.js). Browline reads
//! no sign-in; only Claude's program uses its own.

pub mod ask;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::ui::painter::{Align, Painter, TextStyle};
use ask::Say;

/// Older numbers are drawn fainter.
const OLD_S: u64 = 15 * 60;
/// How long a limit without a reset time counts.
const NO_RESET_S: u64 = 5 * 60 * 60;
const MAX_BYTES: u64 = 4096;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
struct Window {
    used_percentage: f32,
    /// Seconds since 1970; 0 when it isn't known.
    resets_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
struct File {
    #[serde(skip_serializing_if = "Option::is_none")]
    five_hour: Option<Window>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seven_day: Option<Window>,
    /// When it was written, in seconds since 1970.
    #[serde(default)]
    at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limit {
    pub used: u8,
    resets_at: u64,
}

/// The 5-hour and the weekly limit; None: not known now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub five_hour: Option<Limit>,
    pub week: Option<Limit>,
    at: u64,
}

impl Usage {
    fn known(&self) -> bool {
        self.five_hour.is_some() || self.week.is_some()
    }

    fn old(&self, now: u64) -> bool {
        now.saturating_sub(self.at) > OLD_S
    }
}

fn read(text: &str, now: u64) -> Usage {
    let f: File = serde_json::from_str(text).unwrap_or_default();
    // Once a limit has started over, its number says nothing any more.
    let holds = |w: &Window| w.used_percentage.is_finite() && if w.resets_at == 0 { now < f.at + NO_RESET_S } else { now < w.resets_at };
    let limit = |w: Option<Window>| w.filter(holds).map(|w| Limit { used: w.used_percentage.clamp(0.0, 100.0).round() as u8, resets_at: w.resets_at });
    Usage { five_hour: limit(f.five_hour), week: limit(f.seven_day), at: f.at }
}

fn seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn from_folder(dir: &Path, now: u64) -> Usage {
    let file = dir.join("claude-usage.json");
    if !std::fs::metadata(&file).is_ok_and(|m| m.len() <= MAX_BYTES) {
        return Usage::default();
    }
    std::fs::read_to_string(file).map(|t| read(&t, now)).unwrap_or_default()
}

/// What is known now. A small local file, read when the clock is drawn.
pub fn now() -> Usage {
    from_folder(&crate::config::data_dir(), seconds())
}

/// When a limit starts over, in the user's own format: the time today, the
/// day too on another ("Mon 11:30"). Empty when it isn't known.
fn resets(at: u64, now: u64) -> String {
    use chrono::{Datelike, Local, TimeZone, Timelike};
    let local = |s: u64| Local.timestamp_opt(s as i64, 0).single();
    let (Some(t), Some(today)) = (local(at).filter(|_| at > 0), local(now)) else { return String::new() };
    let time = crate::taskbar::clock::time_of((t.hour() * 60 + t.minute()) as u16);
    if t.date_naive() == today.date_naive() {
        return time;
    }
    format!("{} {time}", crate::taskbar::clock::weekday_of(t.year() as u16, t.month() as u16, t.day() as u16))
}

/// Why there are no numbers, or no new ones; None when all is well.
fn trouble(say: Say) -> Option<&'static str> {
    match say {
        Say::Fine => None,
        Say::Asking => Some(tr("Checking\u{2026}")),
        Say::SignedOut => Some(tr("Sign in to Claude")),
        Say::Missing => Some(tr("Claude Code not found")),
        Say::NoLimits => Some(tr("Claude gave no limits")),
        Say::NoAnswer => Some(tr("Claude didn't answer")),
    }
}

/// What the closed island says in place of the meters, if it must.
fn instead(u: &Usage, say: Say, now: u64) -> Option<&'static str> {
    let yours_to_fix = matches!(say, Say::SignedOut | Say::Missing);
    if u.known() && !(yours_to_fix && u.old(now)) {
        return None;
    }
    trouble(say).or(Some(tr("Checking\u{2026}")))
}

/// The lines in Settings: each limit, then how things stand.
pub fn lines() -> Vec<String> {
    let now = seconds();
    words(&self::now(), ask::say(), now)
}

fn words(u: &Usage, say: Say, now: u64) -> Vec<String> {
    let mut all = Vec::new();
    if let Some(l) = u.five_hour {
        all.push(match resets(l.resets_at, now) {
            r if r.is_empty() => trf("5-hour limit: {}% used", &[&l.used]),
            r => trf("5-hour limit: {}% used, resets {}", &[&l.used, &r]),
        });
    }
    if let Some(l) = u.week {
        all.push(match resets(l.resets_at, now) {
            r if r.is_empty() => trf("Weekly limit: {}% used", &[&l.used]),
            r => trf("Weekly limit: {}% used, resets {}", &[&l.used, &r]),
        });
    }
    let age = u.known().then(|| match now.saturating_sub(u.at) / 60 {
        0 => tr("Updated just now").to_string(),
        m @ 1..60 => trf("Updated {} min ago", &[&m]),
        m => trf("Updated {} h ago", &[&(m / 60)]),
    });
    let last: Vec<String> = trouble(say).map(str::to_string).into_iter().chain(age).collect();
    if last.is_empty() {
        all.push(tr("Checking\u{2026}").to_string());
    } else {
        all.push(last.join("  \u{B7}  "));
    }
    all
}

/// Orange from 75%, red from 90%.
fn colour(percent: Option<u8>, theme: &Theme) -> Rgba {
    match percent {
        Some(90..) => Rgba(0xFF, 0x6B, 0x6B, 0xFF),
        Some(75..) => Rgba(0xFF, 0x8F, 0x3D, 0xFF),
        Some(_) => theme.text,
        None => theme.subtext,
    }
}

/// The limits in `area` of the closed island.
pub fn draw(p: &mut Painter, area: RectF, theme: &Theme, scale: f32) {
    draw_as(p, area, theme, &now(), ask::say(), seconds(), scale);
}

/// Two small meters under each other: the 5-hour limit over the weekly one,
/// each a bar, how much is used and when it starts over. Or what is wrong.
fn draw_as(p: &mut Painter, area: RectF, theme: &Theme, u: &Usage, say: Say, now: u64, scale: f32) {
    p.block(RectF { x: area.x, y: area.y + 6.0, w: 1.0, h: area.h - 12.0 }, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x30));
    let area = RectF { x: area.x + 8.0 * scale, w: area.w - 14.0 * scale, ..area };
    if let Some(words) = instead(u, say, now) {
        let st = TextStyle { size: 11.0 * scale, weight: 600, color: theme.text, align: Align::Center, ellipsis: true, ..TextStyle::default() };
        p.text(words, area, &st);
        return;
    }
    let faint = |c: Rgba| if u.old(now) { Rgba(c.0, c.1, c.2, (u32::from(c.3) * 5 / 8) as u8) } else { c };
    let line = 11.5 * scale;
    let gap = 5.0 * scale;
    let top = area.y + (area.h - 2.0 * line) / 2.0;
    let small = TextStyle { size: 9.0 * scale, weight: 600, color: faint(theme.subtext), ..TextStyle::default() };
    let rows = [("5H", u.five_hour), ("WK", u.week)].map(|(name, l)| {
        let used = l.map_or("\u{2013}".to_string(), |l| trf("{}% used", &[&l.used]));
        (name, l, used, l.map(|l| resets(l.resets_at, now)).unwrap_or_default())
    });
    let value = |l: Option<Limit>| TextStyle { size: 9.5 * scale, color: faint(colour(l.map(|l| l.used), theme)), ..small };
    let widest = |all: [f32; 2]| all[0].max(all[1]).ceil();
    let name_w = 17.0 * scale;
    let time_w = widest([0, 1].map(|i| p.text_width(&rows[i].3, &small)));
    let mut used_w = widest([0, 1].map(|i| p.text_width(&rows[i].2, &value(rows[i].1))));
    let left = |used_w: f32| area.w - name_w - used_w - time_w - if time_w > 0.0 { 2.0 } else { 1.0 } * gap;
    // A long word for "used" gives way to the bar, which says the same.
    let short = left(used_w) < 16.0 * scale;
    if short {
        used_w = p.text_width("100%", &value(None)).ceil();
    }
    let bar_w = left(used_w).max(0.0);
    for (i, (name, l, used, time)) in rows.into_iter().enumerate() {
        let r = RectF { y: top + i as f32 * line, h: line, ..area };
        p.text(name, RectF { w: name_w, ..r }, &small);
        let bar = RectF { x: r.x + name_w, y: r.y + line / 2.0 - 2.0, w: bar_w, h: 4.0 };
        p.block(bar, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x28));
        if let Some(l) = l {
            let c = if l.used < 75 { theme.accent } else { colour(Some(l.used), theme) };
            p.block(RectF { w: bar.w * f32::from(l.used) / 100.0, ..bar }, faint(c));
        }
        let used = l.filter(|_| short).map_or(used, |l| format!("{}%", l.used));
        p.text(&used, RectF { x: bar.x + bar.w + gap, w: used_w + 1.0, ..r }, &value(l));
        p.text(&time, RectF { x: r.x + r.w - time_w - 1.0, w: time_w + 1.0, ..r }, &TextStyle { align: Align::Right, ..small });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"{"five_hour":{"used_percentage":41.6,"resets_at":2000},"seven_day":{"used_percentage":18,"resets_at":90000},"at":1000}"#;

    #[test]
    fn both_limits_are_read_and_rounded() {
        assert_eq!(read(TEXT, 1500), Usage { five_hour: Some(Limit { used: 42, resets_at: 2000 }), week: Some(Limit { used: 18, resets_at: 90000 }), at: 1000 });
    }

    #[test]
    fn a_limit_that_has_started_over_is_not_shown() {
        let u = read(TEXT, 2500);
        assert!(u.five_hour.is_none() && u.week.is_some());
    }

    #[test]
    fn old_numbers_stay_until_their_limit_starts_over_and_say_their_age() {
        let u = read(TEXT, 1000 + 2 * 3600);
        assert_eq!(u.week.map(|l| l.used), Some(18));
        assert!(u.old(1000 + 2 * 3600));
        assert_eq!(words(&u, Say::Fine, 1000 + 2 * 3600).last().unwrap(), "Updated 2 h ago");
        assert_eq!(words(&u, Say::NoAnswer, 1000 + 12 * 60).last().unwrap(), "Claude didn't answer  \u{B7}  Updated 12 min ago");
    }

    #[test]
    fn missing_or_broken_numbers_show_nothing() {
        assert!(!read(r#"{"at":1000}"#, 1000).known());
        assert!(!read("{", 1000).known());
        let no_time = r#"{"five_hour":{"used_percentage":0,"resets_at":0},"at":1000}"#;
        assert!(read(no_time, 1500).known() && !read(no_time, 1000 + NO_RESET_S).known());
    }

    #[test]
    fn the_island_never_shows_empty_meters_without_a_word() {
        let (none, good) = (Usage::default(), read(TEXT, 1500));
        for say in [Say::Fine, Say::Asking, Say::SignedOut, Say::Missing, Say::NoLimits, Say::NoAnswer] {
            assert!(instead(&none, say, 1500).is_some(), "{say:?}");
            assert_eq!(instead(&good, say, 1500), None, "{say:?}: numbers just written count");
        }
        // Something to do for the user goes before old numbers; the rest doesn't.
        let later = 1000 + OLD_S + 1;
        let old = read(TEXT, later);
        assert_eq!(instead(&old, Say::SignedOut, later), Some("Sign in to Claude"));
        assert_eq!(instead(&old, Say::NoAnswer, later), None);
    }

    /// The closed island as `app.rs` draws it, with made-up numbers.
    #[test]
    fn picture_usage() {
        let theme = crate::config::Config::default().active_theme().clone();
        let now = seconds();
        let limit = |used, hours: u64| Some(Limit { used, resets_at: now + hours * 3600 });
        let some = Usage { five_hour: limit(42, 2), week: limit(78, 60), at: now };
        let w = crate::layout::usage_width(&crate::config::IslandCfg { claude_usage: true, ..Default::default() });
        for (name, u, say) in [
            ("usage", some, Say::Fine),
            ("usage-full", Usage { five_hour: limit(100, 2), week: limit(100, 60), at: now }, Say::Fine),
            ("usage-old", Usage { at: now - 3000, ..some }, Say::NoAnswer),
            ("usage-one", Usage { five_hour: None, ..some }, Say::Fine),
            ("usage-signin", Usage::default(), Say::SignedOut),
            ("usage-missing", Usage::default(), Say::Missing),
            ("usage-none", Usage::default(), Say::Asking),
        ] {
            crate::ui::painter::shot::clear(name, (112.0 + w) as u32, 30, |p| {
                crate::app::draw_logo(p, RectF { x: 0.0, y: 0.0, w: 112.0, h: 30.0 }, &theme, [(0.0, theme.accent); 2], None, None, None, 1.0);
                draw_as(p, RectF { x: 112.0, y: 0.0, w: w - 4.0, h: 30.0 }, &theme, &u, say, now, 1.0);
            });
        }
    }
}
