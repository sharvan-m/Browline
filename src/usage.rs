//! Claude's 5-hour and weekly limits on the closed island. Read from
//! `data\\claude-usage.json`, which a Claude Code status line command writes
//! (scripts/claude-usage.js): Claude Code itself hands that command the
//! numbers. No sign-in is read and nothing is asked online.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::config::{Rgba, Theme};
use crate::layout::RectF;
use crate::ui::painter::{Align, Painter, TextStyle};

/// Older numbers say nothing about now.
const FRESH_S: u64 = 60 * 60;
const MAX_BYTES: u64 = 4096;

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
struct Window {
    used_percentage: f32,
    resets_at: u64,
}

#[derive(Deserialize, Debug, Default)]
struct File {
    five_hour: Option<Window>,
    seven_day: Option<Window>,
    /// When it was written, in seconds since 1970.
    #[serde(default)]
    at: u64,
}

/// Percent used of the 5-hour and the weekly limit; None: not known now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub five_hour: Option<u8>,
    pub week: Option<u8>,
}

fn read(text: &str, now: u64) -> Usage {
    let f: File = serde_json::from_str(text).unwrap_or_default();
    if now.saturating_sub(f.at) > FRESH_S {
        return Usage::default();
    }
    let percent = |w: Option<Window>| w.filter(|w| w.resets_at > now && w.used_percentage.is_finite()).map(|w| w.used_percentage.clamp(0.0, 100.0).round() as u8);
    Usage { five_hour: percent(f.five_hour), week: percent(f.seven_day) }
}

/// What is known now. A small local file, read when the clock is drawn.
pub fn now() -> Usage {
    let file = crate::config::data_dir().join("claude-usage.json");
    if !std::fs::metadata(&file).is_ok_and(|m| m.len() <= MAX_BYTES) {
        return Usage::default();
    }
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    std::fs::read_to_string(file).map(|t| read(&t, secs)).unwrap_or_default()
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

/// Two small meters under each other in `area`: the 5-hour limit over the
/// weekly one, each a bar and its number.
pub fn draw(p: &mut Painter, area: RectF, theme: &Theme, u: Usage, scale: f32) {
    p.block(RectF { x: area.x, y: area.y + 6.0, w: 1.0, h: area.h - 12.0 }, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x30));
    let area = RectF { x: area.x + 8.0 * scale, w: area.w - 14.0 * scale, ..area };
    let line = 11.5 * scale;
    let top = area.y + (area.h - 2.0 * line) / 2.0;
    for (i, (name, percent)) in [("5H", u.five_hour), ("WK", u.week)].into_iter().enumerate() {
        let r = RectF { y: top + i as f32 * line, h: line, ..area };
        let (name_w, value_w) = (17.0 * scale, 30.0 * scale);
        p.text(name, RectF { w: name_w, ..r }, &TextStyle { size: 9.0 * scale, weight: 600, color: theme.subtext, ..TextStyle::default() });
        let bar = RectF { x: r.x + name_w, y: r.y + line / 2.0 - 2.0, w: r.w - name_w - value_w, h: 4.0 };
        p.block(bar, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x28));
        if let Some(n) = percent {
            let c = if n < 75 { theme.accent } else { colour(percent, theme) };
            p.block(RectF { w: bar.w * f32::from(n) / 100.0, ..bar }, c);
        }
        let words = percent.map_or("\u{2013}".to_string(), |n| format!("{n}%"));
        let st = TextStyle { size: 9.5 * scale, weight: 600, color: colour(percent, theme), align: Align::Right, ..TextStyle::default() };
        p.text(&words, RectF { x: r.x + r.w - value_w, w: value_w, ..r }, &st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = r#"{"five_hour":{"used_percentage":41.6,"resets_at":2000},"seven_day":{"used_percentage":18,"resets_at":9000},"at":1000}"#;

    #[test]
    fn both_limits_are_read_and_rounded() {
        assert_eq!(read(TEXT, 1500), Usage { five_hour: Some(42), week: Some(18) });
    }

    #[test]
    fn a_limit_that_has_started_over_is_not_shown() {
        assert_eq!(read(TEXT, 2500), Usage { five_hour: None, week: Some(18) });
    }

    #[test]
    fn old_missing_or_broken_numbers_show_nothing() {
        assert_eq!(read(TEXT, 1000 + FRESH_S + 1), Usage::default());
        assert_eq!(read(r#"{"at":1000}"#, 1000), Usage::default());
        assert_eq!(read("{", 1000), Usage::default());
    }

    /// The closed island as `app.rs` draws it, with made-up numbers.
    #[test]
    fn picture_usage() {
        let theme = crate::config::Config::default().active_theme().clone();
        for (name, u) in [("usage", Usage { five_hour: Some(42), week: Some(78) }), ("usage-full", Usage { five_hour: Some(100), week: Some(100) }), ("usage-none", Usage::default())] {
            crate::ui::painter::shot::clear(name, 282, 32, |p| {
                crate::app::under_brow(p, RectF { x: 0.0, y: 0.0, w: 282.0, h: 32.0 }, theme.accent);
                crate::app::draw_idle(p, RectF { x: 0.0, y: 3.0, w: 164.0, h: 29.0 }, &theme, crate::config::ClockDate::Day, None, None, 1.0);
                draw(p, RectF { x: 164.0, y: 3.0, w: 114.0, h: 29.0 }, &theme, u, 1.0);
            });
        }
    }
}
