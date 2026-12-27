//! The time on the closed island, in the style chosen in Settings
//! (`island.clock_style`). The seven-segment and neon digits are drawn here,
//! line by line; the others are fonts every Windows has.

use windows::Foundation::Numerics::Vector2;

use crate::config::{ClockStyle, IslandCfg, Rgba, Theme};
use crate::layout::RectF;
use crate::ui::painter::{Painter, TextStyle};

/// The style, and whether it brings its own colour.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Face {
    pub style: ClockStyle,
    pub tint: bool,
}

impl Face {
    pub fn of(cfg: &IslandCfg) -> Face {
        Face { style: cfg.clock_style, tint: cfg.clock_tint }
    }

    /// The digits' colour: the style's own when asked for, else the theme's.
    pub fn colour(self, theme: &Theme) -> Rgba {
        let own = match self.style {
            ClockStyle::Digital => Rgba(0xB9, 0xF7, 0x4A, 0xFF),
            ClockStyle::Serif => Rgba(0xFF, 0xB4, 0x94, 0xFF),
            ClockStyle::Neon => Rgba(0xFF, 0x7A, 0xB6, 0xFF),
            ClockStyle::Simple | ClockStyle::Thin => return theme.text,
        };
        if self.tint { crate::config::accent::readable_on(own, theme.tint) } else { theme.text }
    }

    /// How wide `time` is at `size`.
    pub fn width(self, p: &Painter, time: &str, size: f32) -> f32 {
        let Some(k) = Kind::of(self.style) else { return p.text_width(time, &self.words(size, Rgba(0, 0, 0, 0xFF))).ceil() + 1.0 };
        let (before, digits, after) = parts(time);
        let small = small(size, Rgba(0, 0, 0, 0xFF));
        let word = |w: &str| if w.is_empty() { 0.0 } else { p.text_width(w, &small).ceil() + WORD_GAP };
        (word(before) + word(after) + k.wide(digits, size * HIGH)).ceil() + 1.0
    }

    /// Draws `time` from `r`'s left, in the middle of its height.
    pub fn draw(self, p: &mut Painter, time: &str, r: RectF, size: f32, theme: &Theme) {
        let c = self.colour(theme);
        let Some(k) = Kind::of(self.style) else { return p.text(time, r, &self.words(size, c)) };
        let (before, digits, after) = parts(time);
        let small = small(size, Rgba(c.0, c.1, c.2, 0xC0));
        let mut x = r.x;
        if !before.is_empty() {
            let w = p.text_width(before, &small).ceil();
            p.text(before, RectF { x, w: w + 1.0, ..r }, &small);
            x += w + WORD_GAP;
        }
        let h = size * HIGH;
        k.draw(p, digits, x, r.y + (r.h - h) / 2.0, h, c);
        x += k.wide(digits, h);
        if !after.is_empty() {
            let w = p.text_width(after, &small).ceil();
            p.text(after, RectF { x: x + WORD_GAP, w: w + 1.0, ..r }, &small);
        }
    }

    fn words(self, size: f32, color: Rgba) -> TextStyle {
        let (weight, size, serif) = match self.style {
            ClockStyle::Serif => (400, size * 1.22, true),
            ClockStyle::Thin => (300, size * 1.16, false),
            _ => (600, size, false),
        };
        TextStyle { size, weight, color, serif, ..TextStyle::default() }
    }
}

/// Of the text's size: how high a drawn digit is.
const HIGH: f32 = 0.92;
const WORD_GAP: f32 = 4.0;

fn small(size: f32, color: Rgba) -> TextStyle {
    TextStyle { size: size * 0.72, weight: 600, color, ..TextStyle::default() }
}

/// "9:41 PM" as what stands before the digits, the digits, and what follows.
fn parts(time: &str) -> (&str, &str, &str) {
    let is = |c: char| c.is_ascii_digit() || c == ':' || c == '.';
    let Some(from) = time.find(|c: char| c.is_ascii_digit()) else { return (time.trim(), "", "") };
    let to = time[from..].find(|c| !is(c)).map_or(time.len(), |i| from + i);
    (time[..from].trim(), time[from..to].trim_end_matches('.'), time[to..].trim())
}

/// The digits that are drawn, not written.
#[derive(Clone, Copy)]
enum Kind {
    Segments,
    Neon,
}

/// Which of a digit's seven segments are lit: top, upper right, lower right,
/// bottom, lower left, upper left, middle.
const LIT: [[bool; 7]; 10] = {
    const O: bool = false;
    const I: bool = true;
    [
        [I, I, I, I, I, I, O],
        [O, I, I, O, O, O, O],
        [I, I, O, I, I, O, I],
        [I, I, I, I, O, O, I],
        [O, I, I, O, O, I, I],
        [I, O, I, I, O, I, I],
        [I, O, I, I, I, I, I],
        [I, I, I, O, O, O, O],
        [I, I, I, I, I, I, I],
        [I, I, I, I, O, I, I],
    ]
};

/// A neon digit's tubes, in a box one wide and one high.
fn tubes(d: usize) -> &'static [&'static [(f32, f32)]] {
    const LOOP: &[(f32, f32)] = &[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)];
    const BAR: &[(f32, f32)] = &[(0.0, 0.5), (1.0, 0.5)];
    match d {
        0 => &[LOOP],
        1 => &[&[(0.3, 0.0), (0.7, 0.0), (0.7, 1.0)]],
        2 => &[&[(0.0, 0.0), (1.0, 0.0), (1.0, 0.5), (0.0, 0.5), (0.0, 1.0), (1.0, 1.0)]],
        3 => &[&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)], &[(0.25, 0.5), (1.0, 0.5)]],
        4 => &[&[(0.0, 0.0), (0.0, 0.5), (1.0, 0.5)], &[(1.0, 0.0), (1.0, 1.0)]],
        5 => &[&[(1.0, 0.0), (0.0, 0.0), (0.0, 0.5), (1.0, 0.5), (1.0, 1.0), (0.0, 1.0)]],
        6 => &[&[(1.0, 0.0), (0.0, 0.0), (0.0, 1.0), (1.0, 1.0), (1.0, 0.5), (0.0, 0.5)]],
        7 => &[&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]],
        8 => &[LOOP, BAR],
        _ => &[&[(1.0, 0.5), (0.0, 0.5), (0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]],
    }
}

impl Kind {
    fn of(style: ClockStyle) -> Option<Kind> {
        match style {
            ClockStyle::Digital => Some(Kind::Segments),
            ClockStyle::Neon => Some(Kind::Neon),
            _ => None,
        }
    }

    /// Of the height: a digit's width, the room after it, and a colon's width.
    fn sizes(self) -> (f32, f32, f32) {
        match self {
            Kind::Segments => (0.56, 0.2, 0.16),
            Kind::Neon => (0.74, 0.36, 0.14),
        }
    }

    /// Every digit takes the same room, so the time never shifts.
    fn wide(self, digits: &str, h: f32) -> f32 {
        let (w, gap, colon) = self.sizes();
        let all: f32 = digits.chars().map(|c| if c.is_ascii_digit() { w } else { colon } + gap).sum();
        // The slant leans out at the top.
        ((all - gap).max(0.0) + if matches!(self, Kind::Segments) { SLANT } else { 0.0 }) * h
    }

    fn draw(self, p: &mut Painter, digits: &str, x: f32, y: f32, h: f32, c: Rgba) {
        let (w, gap, colon) = self.sizes();
        let mut x = x;
        for ch in digits.chars() {
            match (ch.to_digit(10), self) {
                (Some(d), Kind::Segments) => segments(p, x, y, w * h, h, &LIT[d as usize], c),
                (Some(d), Kind::Neon) => neon(p, x, y, w * h, h, tubes(d as usize), c),
                (None, _) => {
                    let s = colon * h;
                    for at in [0.28, 0.72] {
                        let lean = if matches!(self, Kind::Segments) { SLANT * h * (1.0 - at) } else { 0.0 };
                        p.circle(x + s / 2.0 + lean, y + h * at, s / 2.0, c);
                    }
                }
            }
            x += if ch.is_ascii_digit() { w + gap } else { colon + gap } * h;
        }
    }
}

/// How far a seven-segment digit leans, of its height.
const SLANT: f32 = 0.12;
/// The segments that are off show a little, as on a real display.
const OFF: u8 = 0x1C;

fn segments(p: &mut Painter, x: f32, y: f32, w: f32, h: f32, lit: &[bool; 7], c: Rgba) {
    let t = h * 0.15; // a segment's thickness
    let g = h * 0.025; // half the gap between two
    let at = |dx: f32, dy: f32| Vector2 { x: x + dx + SLANT * (h - dy), y: y + dy };
    let (top, mid, low) = (t / 2.0, h / 2.0, h - t / 2.0);
    let (left, right) = (t / 2.0, w - t / 2.0);
    let across = |cy: f32| {
        let (a, b, k) = (left + g, right - g, t / 2.0);
        [at(a, cy), at(a + k, cy - k), at(b - k, cy - k), at(b, cy), at(b - k, cy + k), at(a + k, cy + k)]
    };
    let down = |cx: f32, from: f32, to: f32| {
        let (a, b, k) = (from + g, to - g, t / 2.0);
        [at(cx, a), at(cx + k, a + k), at(cx + k, b - k), at(cx, b), at(cx - k, b - k), at(cx - k, a + k)]
    };
    let all = [across(top), down(right, top, mid), down(right, mid, low), across(low), down(left, mid, low), down(left, top, mid), across(mid)];
    for (shape, on) in all.iter().zip(lit) {
        p.fill_polygon(shape, if *on { c } else { Rgba(c.0, c.1, c.2, OFF) });
    }
}

fn neon(p: &mut Painter, x: f32, y: f32, w: f32, h: f32, tubes: &[&[(f32, f32)]], c: Rgba) {
    let t = h * 0.14;
    // The glow first, wide and faint, then the tube.
    for (width, alpha) in [(t * 3.0, 0x26), (t, 0xFF)] {
        for tube in tubes {
            let pts: Vec<Vector2> = tube.iter().map(|(u, v)| Vector2 { x: x + t / 2.0 + u * (w - t), y: y + t / 2.0 + v * (h - t) }).collect();
            p.stroke(&pts, width, Rgba(c.0, c.1, c.2, alpha));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn a_time_is_taken_apart_wherever_its_words_stand() {
        assert_eq!(parts("15:25"), ("", "15:25", ""));
        assert_eq!(parts("9:41 PM"), ("", "9:41", "PM"));
        assert_eq!(parts("9:41\u{202F}p.m."), ("", "9:41", "p.m."));
        assert_eq!(parts("오후 3:25"), ("오후", "3:25", ""));
        assert_eq!(parts("15.25"), ("", "15.25", ""));
        assert_eq!(parts(""), ("", "", ""));
    }

    #[test]
    fn every_style_draws_within_the_width_it_says_and_reads_on_every_theme() {
        let dev = shot::device();
        let cfg = crate::config::Config::default();
        for style in ClockStyle::ALL {
            let face = Face { style, tint: true };
            for time in ["15:25", "08:46 PM", "11:11"] {
                let px = shot::drawn(&dev, (160, 40), 1.0, (0, 0), Rgba(0, 0, 0, 0), |p| {
                    let theme = p.theme.clone();
                    let w = face.width(p, time, 14.0);
                    assert!(w > 20.0 && w < 110.0, "{style:?} {time}: {w}");
                    face.draw(p, time, RectF { x: 10.0, y: 0.0, w, h: 40.0 }, 14.0, &theme);
                    // What is drawn past its width would be painted over by this.
                    p.block(RectF { x: 10.0 + w + 3.0, y: 0.0, w: 2.0, h: 40.0 }, Rgba(0, 0, 0xFF, 0xFF));
                });
                let end = (0..160).find(|x| px[(*x * 4) as usize] == 0xFF).unwrap();
                let past = (end + 2..160).any(|x| (0..40).any(|y| px[((y * 160 + x) * 4 + 3) as usize] > 40));
                assert!(!past, "{style:?} {time}");
                assert!(px.chunks_exact(4).filter(|p| p[3] > 128).count() > 40, "{style:?} {time}: nothing drawn");
            }
            for t in cfg.themes.values() {
                let (a, b) = (crate::config::accent::luminance(face.colour(t)) + 0.05, crate::config::accent::luminance(t.tint) + 0.05);
                assert!(a.max(b) / a.min(b) >= 3.9, "{style:?} on {:?}", t.tint);
            }
        }
    }
}
