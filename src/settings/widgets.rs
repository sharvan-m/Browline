//! The Settings window's controls, in the island's own style: frames, square
//! switches, choices with a block of the accent, rulers for sliders. Each one
//! lights up under the pointer and dims a little while pressed.

use crate::config::accent::luminance;
use crate::config::{Rgba, Theme};
use crate::layout::RectF;
use crate::ui::painter::{Align, Painter, TextStyle};

thread_local! {
    /// The windows' ground and what is written on it: the chosen theme's
    /// (the setup's until there is one).
    static COLOURS: std::cell::Cell<(Rgba, Rgba)> = const { std::cell::Cell::new((Rgba(0x12, 0x12, 0x14, 0xFF), Rgba(0xFF, 0xFF, 0xFF, 0xFF))) };
}

/// The window takes `theme`'s colours and look; what to draw it with.
pub fn wear(theme: &Theme) -> Theme {
    let t = theme.tint;
    // A little deeper than the island, so its picture stands out on it.
    let k = |v: u8| (f32::from(v) * if luminance(t) < 0.012 { 1.0 } else if luminance(t) < 0.4 { 0.62 } else { 0.96 }) as u8;
    let solid = |c: Rgba| Rgba(c.0, c.1, c.2, 0xFF);
    COLOURS.set((Rgba(k(t.0), k(t.1), k(t.2), 0xFF), solid(theme.text)));
    Theme { text: white(), subtext: faint(0x9E), accent: solid(theme.accent), look: theme.look, ..Theme::default() }
}

/// The windows' ground.
pub fn ground() -> Rgba {
    COLOURS.get().0
}

/// What is written on it: light, but in a light theme.
pub fn white() -> Rgba {
    COLOURS.get().1
}

/// The colour of the words at `a`: the higher the stronger.
pub fn faint(a: u8) -> Rgba {
    let c = white();
    Rgba(c.0, c.1, c.2, a)
}

/// How a control looks: as it is, under the pointer, or pressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Look {
    #[default]
    Idle,
    Hover,
    Pressed,
}

/// Where the mouse is, and whether its button is down.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Pointer {
    pub at: Option<(f32, f32)>,
    pub down: bool,
}

impl Pointer {
    /// How something at `r` looks with the pointer where it is.
    pub fn look(&self, r: RectF) -> Look {
        match self.at {
            Some((x, y)) if x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h => {
                if self.down { Look::Pressed } else { Look::Hover }
            }
            _ => Look::Idle,
        }
    }
}

/// Corners: cards, the controls in them, and the parts of those controls.
pub const R_CARD: f32 = 5.0;
pub const R_CONTROL: f32 = 4.0;
const R_CHIP: f32 = 10.0;
pub const R_INNER: f32 = 3.0;
/// From a card's edge to what is in it.
pub const INSET: f32 = 18.0;

/// White at `a`, brighter under the pointer and a little less so while pressed.
pub fn lit(a: u8, look: Look) -> Rgba {
    faint(match look {
        Look::Idle => a,
        Look::Hover => a.saturating_add(0x0A),
        Look::Pressed => a.saturating_add(0x04),
    })
}

/// A settings card: a fine frame.
pub fn card(p: &mut Painter, r: RectF) {
    p.card(r);
}

/// A card under the pointer, over its usual layer. Pressed looks the same:
/// a whole card changing shade under a click reads as a blink; the switch
/// on it shows the press instead.
pub fn card_lit(p: &mut Painter, r: RectF, look: Look) {
    if look != Look::Idle {
        p.round_rect(r, R_CARD, faint(0x06));
    }
}

/// A thin line between the rows of a card.
pub fn hairline(p: &mut Painter, x: f32, y: f32, w: f32) {
    p.round_rect(RectF { x, y, w, h: 1.0 }, 0.0, faint(0x10));
}

pub const SWITCH_W: f32 = 40.0;
const SWITCH_H: f32 = 20.0;

/// An on/off switch with its right edge at `right`; returns its rect.
pub fn switch(p: &mut Painter, right: f32, cy: f32, on: bool) -> RectF {
    switch_as(p, right, cy, on, Look::Idle)
}

/// How long a flipped switch takes to slide across.
pub const SWITCH_MS: u64 = crate::ui::motion::GLIDE_MS;

/// How far a switch flipped `ms` ago has slid toward its new side, from 0
/// to 1: fast at first, easing into place.
pub fn slide(ms: u64) -> f32 {
    crate::ui::motion::way(ms, SWITCH_MS)
}

/// `a` to `b`, `t` of the way.
fn mid(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `a` to `b`, `t` of the way, channel by channel.
fn blend(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let c = |x: u8, y: u8| mid(x as f32, y as f32, t).round() as u8;
    Rgba(c(a.0, b.0), c(a.1, b.1), c(a.2, b.2), c(a.3, b.3))
}

/// The same, looking as `look` says.
pub fn switch_as(p: &mut Painter, right: f32, cy: f32, on: bool, look: Look) -> RectF {
    switch_at(p, right, cy, if on { 1.0 } else { 0.0 }, look)
}

/// A switch `on` of the way from off (0) to on (1), for the slide between: a
/// block in a frame, dark at the left, in the accent at the right.
pub fn switch_at(p: &mut Painter, right: f32, cy: f32, on: f32, look: Look) -> RectF {
    let on = on.clamp(0.0, 1.0);
    let t = RectF { x: right - SWITCH_W, y: cy - SWITCH_H / 2.0, w: SWITCH_W, h: SWITCH_H };
    let accent = p.theme.accent;
    let track = blend(faint(if look == Look::Idle { 0x18 } else { 0x28 }), Rgba(accent.0, accent.1, accent.2, 0x50), on);
    p.round_rect(t, SWITCH_H / 2.0, track);
    let block = match look {
        Look::Idle => accent,
        Look::Hover => blend(accent, white(), 0.15),
        Look::Pressed => blend(accent, Rgba(0, 0, 0, 0xFF), 0.2),
    };
    p.round_rect(knob(t, on, look), SWITCH_H / 2.0, blend(faint(0x90), block, on));
    t
}

/// A switch's block on `track`, `on` of the way across: half as wide as the
/// track, a little wider while pressed.
fn knob(track: RectF, on: f32, look: Look) -> RectF {
    let w = track.w / 2.0 + if look == Look::Pressed { 4.0 } else { 0.0 };
    RectF { x: mid(track.x, track.x + track.w - w, on), w, ..track }
}

const SEG_H: f32 = 34.0;
/// Between the control's edge and its segments.
const SEG_PAD: f32 = 3.0;
/// Room on each side of a segment's words.
const SEG_ROOM: f32 = 14.0;

fn seg_style(on: bool, ink: Rgba) -> TextStyle {
    TextStyle { size: 13.0, weight: if on { 600 } else { 400 }, color: if on { ink } else { faint(0xC8) }, align: Align::Center, ..TextStyle::default() }
}

fn segment_widths(p: &Painter, labels: &[&str]) -> Vec<f32> {
    // Measured in bold, so a segment doesn't change size when chosen.
    labels.iter().map(|l| p.text_width(l, &seg_style(true, white())).ceil() + 2.0 * SEG_ROOM).collect()
}

/// About as wide as `segments` will draw these, without measuring: rather
/// too much than too little.
pub fn segments_guess(labels: &[&str]) -> f32 {
    let letter = |c: char| if (c as u32) >= 0x2E80 { 13.5 } else { 7.6 };
    labels.iter().map(|l| l.chars().map(letter).sum::<f32>() + 2.0 * SEG_ROOM).sum::<f32>() + 2.0 * SEG_PAD
}

/// How wide `segments` draws these.
pub fn segments_width(p: &Painter, labels: &[&str]) -> f32 {
    segment_widths(p, labels).iter().sum::<f32>() + 2.0 * SEG_PAD
}

/// Choices side by side from `x`, centred on `cy`, `chosen` on a block of the accent;
/// returns where each segment is.
pub fn segments(p: &mut Painter, ptr: &Pointer, x: f32, cy: f32, labels: &[&str], chosen: Option<usize>) -> Vec<RectF> {
    let widths = segment_widths(p, labels);
    let bg = RectF { x, y: cy - SEG_H / 2.0, w: widths.iter().sum::<f32>() + 2.0 * SEG_PAD, h: SEG_H };
    p.card(bg);
    let mut sx = bg.x + SEG_PAD;
    let mut out = Vec::with_capacity(labels.len());
    for (i, (label, w)) in labels.iter().zip(widths).enumerate() {
        let s = RectF { x: sx, y: bg.y + SEG_PAD, w, h: SEG_H - 2.0 * SEG_PAD };
        let on = chosen == Some(i);
        let look = ptr.look(s);
        if on {
            let accent = p.theme.accent;
            p.round_rect(s, s.h / 2.0, if look == Look::Pressed { blend(accent, Rgba(0, 0, 0, 0xFF), 0.2) } else { accent });
        } else if look != Look::Idle {
            p.round_rect(s, s.h / 2.0, lit(0x00, look));
        }
        let ink = p.ink_on(p.theme.accent);
        p.text(label, s, &seg_style(on, ink));
        out.push(s);
        sx += w;
    }
    out
}

/// A slider along `track` at `frac` (0..=1): a ruler.
pub fn slider(p: &mut Painter, track: RectF, frac: f32, look: Look) {
    let accent = p.theme.accent;
    p.slider(track, frac, if look == Look::Idle { accent } else { blend(accent, white(), 0.2) });
}

const BUTTON_H: f32 = 30.0;
/// Room on each side of a button's words.
const BUTTON_ROOM: f32 = 16.0;

/// A button at (`x`, `y`); returns where it is.
/// The one that does what the page is for: filled with the accent.
pub fn main_button(p: &mut Painter, ptr: &Pointer, x: f32, y: f32, label: &str) -> RectF {
    let accent = p.theme.accent;
    let st = TextStyle { size: 13.0, weight: 600, color: p.ink_on(accent), align: Align::Center, ..TextStyle::default() };
    let b = RectF { x, y, w: p.text_width(label, &st).ceil() + 2.0 * BUTTON_ROOM, h: BUTTON_H };
    let alpha = match ptr.look(b) {
        Look::Idle => 0xFF,
        Look::Hover => 0xE6,
        Look::Pressed => 0xC8,
    };
    p.round_rect(b, BUTTON_H / 2.0, Rgba(accent.0, accent.1, accent.2, alpha));
    p.text(label, b, &st);
    b
}

pub fn button(p: &mut Painter, ptr: &Pointer, x: f32, y: f32, label: &str) -> RectF {
    let st = TextStyle { size: 13.0, color: white(), align: Align::Center, ..TextStyle::default() };
    let b = RectF { x, y, w: p.text_width(label, &st).ceil() + 2.0 * BUTTON_ROOM, h: BUTTON_H };
    let look = ptr.look(b);
    let fill = match look {
        Look::Idle => 0x0F,
        Look::Hover => 0x15,
        Look::Pressed => 0x08,
    };
    p.round_rect(b, BUTTON_H / 2.0, faint(fill));
    p.round_rect_stroke(b, BUTTON_H / 2.0, 1.0, faint(0x40));
    let words = if look == Look::Pressed { TextStyle { color: faint(0xC8), ..st } } else { st };
    p.text(label, b, &words);
    b
}

/// The colour of the user's own entries, so they stand apart from the
/// built-in ones in the accent colour.
pub const OWN: Rgba = Rgba(0xD9, 0x6C, 0x4A, 0xFF);

/// A choice among many, as a chip of a grid: `name`, and under it `sub`
/// if any; the chosen one is in the accent colour with a check mark.
pub fn chip(p: &mut Painter, ptr: &Pointer, r: RectF, name: &str, sub: Option<&str>, on: bool) {
    chip_as(p, ptr, r, name, sub, on.then_some(p.theme.accent), on)
}

fn chip_as(p: &mut Painter, ptr: &Pointer, r: RectF, name: &str, sub: Option<&str>, tone: Option<Rgba>, tick: bool) {
    let look = ptr.look(r);
    let marked = tone.is_some();
    match tone {
        Some(t) => {
            p.round_rect(r, R_CHIP, Rgba(t.0, t.1, t.2, if look == Look::Pressed { 0x20 } else { 0x2C }));
            p.top_mark(r, R_CHIP, 3.0, t);
        }
        None => {
            p.round_rect(r, R_CHIP, lit(0x0B, look));
            p.round_rect_stroke(r, R_CHIP, 1.0, faint(if look == Look::Idle { 0x10 } else { 0x20 }));
        }
    }
    // The check mark sits at the end of the last line, which leaves it room.
    let check = if tick { 22.0 } else { 0.0 };
    let words = RectF { x: r.x + 12.0, w: r.w - 24.0, ..r };
    let short = RectF { w: words.w - check, ..words };
    let st = TextStyle { size: 13.0, weight: if marked { 600 } else { 400 }, color: if marked { white() } else { faint(0xDC) }, ..TextStyle::default() };
    match sub {
        Some(sub) => {
            p.text(name, RectF { y: r.y + r.h / 2.0 - 16.0, h: 17.0, ..short }, &st);
            let small = TextStyle { size: 11.0, color: faint(0x96), ..TextStyle::default() };
            let line = RectF { y: r.y + r.h / 2.0 + 1.0, h: 15.0, ..short };
            p.text(sub, line, &small);
        }
        None => p.text(name, short, &st),
    }
    if tick
        && let Some(t) = tone
    {
        p.icon('\u{E73E}', tick_cell(r), 12.0, t);
    }
}

/// Where a chosen card's check mark goes: at its end, halfway down.
fn tick_cell(r: RectF) -> RectF {
    RectF { x: r.x + r.w - 30.0, w: 22.0, ..r }
}

/// A small × in `r` that lights up under the pointer.
pub fn cross(p: &mut Painter, ptr: &Pointer, r: RectF, size: f32) {
    let look = ptr.look(r);
    if look != Look::Idle {
        p.round_rect(r.inset(3.0), R_INNER, lit(0x10, look));
    }
    p.icon('\u{E711}', r, size, faint(if look == Look::Idle { 0xA8 } else { 0xFF }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: RectF = RectF { x: 10.0, y: 10.0, w: 40.0, h: 20.0 };

    #[test]
    fn a_switch_slides_quickly_then_eases_into_place() {
        assert_eq!(slide(0), 0.0);
        assert_eq!(slide(SWITCH_MS), 1.0);
        assert_eq!(slide(SWITCH_MS * 4), 1.0);
        assert!(slide(SWITCH_MS / 2) > 0.7, "most of the way by halfway");
        let steps: Vec<f32> = (0..=SWITCH_MS).map(slide).collect();
        assert!(steps.windows(2).all(|w| w[1] >= w[0]), "never slides back");
    }

    #[test]
    fn a_switchs_block_travels_from_one_end_to_the_other() {
        let track = RectF { x: 0.0, y: 0.0, w: SWITCH_W, h: SWITCH_H };
        let [off, half, on] = [0.0, 0.5, 1.0].map(|on| knob(track, on, Look::Idle));
        assert_eq!((off.x, on.x + on.w), (0.0, SWITCH_W));
        assert!(off.x < half.x && half.x < on.x && off.w == on.w);
        assert!(knob(track, 0.0, Look::Pressed).w > off.w);
    }

    #[test]
    fn a_chosen_cards_tick_sits_halfway_down_at_its_end() {
        let card = RectF { x: 0.0, y: 100.0, w: 240.0, h: 48.0 };
        let t = tick_cell(card);
        assert_eq!(t.y + t.h / 2.0, card.y + card.h / 2.0);
        assert!(t.x + t.w <= card.x + card.w);
    }

    #[test]
    fn a_control_lights_under_the_pointer_and_dims_while_pressed() {
        assert_eq!(Pointer::default().look(R), Look::Idle);
        assert_eq!(Pointer { at: Some((5.0, 15.0)), down: false }.look(R), Look::Idle);
        assert_eq!(Pointer { at: Some((5.0, 15.0)), down: true }.look(R), Look::Idle);
        assert_eq!(Pointer { at: Some((30.0, 15.0)), down: false }.look(R), Look::Hover);
        assert_eq!(Pointer { at: Some((30.0, 15.0)), down: true }.look(R), Look::Pressed);
        // The edges count, as they do for a press.
        assert_eq!(Pointer { at: Some((50.0, 30.0)), down: false }.look(R), Look::Hover);
    }
}
