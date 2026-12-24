//! The rail of tabs down the left side of the open island.

use crate::config::Rgba;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The heavy bar along the island's top.
pub const BROW: f32 = 4.0;
/// The same on the closed island and on popups.
pub const BROW_SMALL: f32 = 3.0;
/// The room between a tab's content and the rail, the sides and the bottom.
const PANEL_INSET: f32 = 14.0;
/// Up to this many tabs are named; more are icons in two columns.
const NAMED: usize = 8;
const NAMED_W: f32 = 132.0;
const ICONS_W: f32 = 84.0;
const RAIL_PAD: f32 = 8.0;
const STEP: f32 = 34.0;
/// The room at the rail's foot: the glasses, or what is new there.
const FOOT: f32 = 34.0;
const TAB_R: f32 = 8.0;
/// Dark words on the accent.
const INK: Rgba = Rgba(0x1E, 0x13, 0x0C, 0xFF);

/// How wide the rail is with `tabs` tabs.
pub fn rail_width(tabs: usize) -> f32 {
    if tabs <= NAMED { NAMED_W } else { ICONS_W }
}

/// Where tab number `slot` of `tabs` goes in the rail at the left of `full`.
fn cell(full: RectF, tabs: usize, slot: usize) -> RectF {
    let columns = if tabs <= NAMED { 1 } else { 2 };
    let rows = tabs.div_ceil(columns).max(1) as f32;
    let top = full.y + BROW + RAIL_PAD;
    let step = ((full.h - BROW - RAIL_PAD - FOOT) / rows).min(STEP);
    let w = (rail_width(tabs) - 2.0 * RAIL_PAD) / columns as f32;
    RectF { x: full.x + RAIL_PAD + (slot % columns) as f32 * w, y: top + (slot / columns) as f32 * step + 1.0, w, h: step - 2.0 }
}

/// The rail's foot.
fn foot(full: RectF, tabs: usize) -> RectF {
    RectF { x: full.x + RAIL_PAD, y: full.y + full.h - FOOT + 2.0, w: rail_width(tabs) - 2.0 * RAIL_PAD, h: FOOT - 10.0 }
}

/// A new version can be put in place: a button at the rail's foot.
pub fn draw_update(p: &mut Painter, full: RectF, tabs: usize, hits: &mut Vec<HitRegion>) {
    let r = foot(full, tabs);
    let accent = p.theme.accent;
    // Over the glasses that stand here otherwise.
    p.round_rect(r, TAB_R, accent);
    let st = TextStyle { size: 12.0, weight: 700, color: INK, align: Align::Center, ..TextStyle::default() };
    p.text(tr("Update"), r, &st);
    hits.push(HitRegion { rect: r, action: Action::Update, drag: false });
}

const SLIDE_MS: u64 = 180;

/// Position in tab slots, so the marker follows the row at any width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    slot: f32,
    stretch: f32,
}

impl Marker {
    fn resting(index: usize) -> Self {
        Self { slot: index as f32, stretch: 0.0 }
    }
}

#[derive(Default)]
pub struct TabSlide {
    slide: Option<(Marker, usize, u64)>,
}

impl TabSlide {
    pub fn start(&mut self, old: usize, new: usize, now: u64) {
        // A second wheel step can arrive before the first one finishes.
        let from = self.frame(now).unwrap_or_else(|| Marker::resting(old));
        self.slide = Some((from, new, now));
    }

    pub fn frame(&mut self, now: u64) -> Option<Marker> {
        let (from, to, start) = self.slide?;
        let elapsed = now.saturating_sub(start);
        if elapsed >= SLIDE_MS {
            self.slide = None;
            return None;
        }
        let t = elapsed as f32 / SLIDE_MS as f32;
        let ease = t * t * (3.0 - 2.0 * t);
        let slot = from.slot + (to as f32 - from.slot) * ease;
        let stretch = (4.0 * t * (1.0 - t)).max(from.stretch * (1.0 - ease));
        Some(Marker { slot, stretch })
    }

    pub fn running(&self) -> bool {
        self.slide.is_some()
    }
}

/// Between two places in the rail.
fn between(full: RectF, tabs: usize, slot: f32) -> RectF {
    let (a, b) = (cell(full, tabs, slot.floor() as usize), cell(full, tabs, slot.ceil() as usize));
    let t = slot.fract();
    RectF { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t, ..a }
}

/// Draws the brow and the rail (the chosen tab on a block of the accent) and
/// returns the remaining area. `update`: something else is at the rail's foot.
pub fn draw_tabs(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, marker: Option<Marker>, update: bool, hits: &mut Vec<HitRegion>) -> RectF {
    let theme = p.theme.clone();
    let n = order.len();
    let rail = rail_width(n);
    let named = n <= NAMED;
    let line = Rgba(theme.text.0, theme.text.1, theme.text.2, 0x1C);
    p.block(RectF { w: rail, ..full }, Rgba(theme.text.0, theme.text.1, theme.text.2, 0x08));
    p.block(RectF { x: full.x + rail, w: 1.0, ..full }, line);
    p.brow(full, BROW, theme.accent);
    let chosen = order.iter().position(|&id| id == active);
    if let Some(i) = chosen {
        let at = marker.unwrap_or_else(|| Marker::resting(i));
        let r = between(full, n, at.slot);
        // On its way it gets a little thinner.
        let thin = 5.0 * at.stretch;
        p.round_rect(RectF { y: r.y + thin / 2.0, h: r.h - thin, ..r }, TAB_R, theme.accent);
    }
    for (i, &id) in order.iter().enumerate() {
        let r = cell(full, n, i);
        let on = chosen == Some(i) && marker.is_none_or(|m| (m.slot - i as f32).abs() < 0.5);
        let (icon, word) = if on { (INK, INK) } else { (theme.subtext, theme.text) };
        if named {
            p.icon(id.glyph(), RectF { x: r.x + 6.0, w: 20.0, ..r }, 14.0, icon);
            let st = TextStyle { size: 12.5, weight: if on { 700 } else { 400 }, color: word, ..TextStyle::default() };
            p.text(tr(id.title()), RectF { x: r.x + 33.0, w: r.w - 36.0, ..r }, &st);
        } else {
            p.icon(id.glyph(), r, 15.0, if on { INK } else { theme.text });
        }
        p.light_as(r, TAB_R);
        hits.push(HitRegion { rect: r, action: Action::SelectTab(id), drag: false });
    }
    if !update {
        let f = foot(full, n);
        if named {
            let [left, right] = crate::focus::lenses().unwrap_or_default();
            let fill = Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0xB0);
            p.glasses_filled(RectF { x: f.x + 7.0, y: f.y + 6.0, w: 30.0, h: 12.0 }, theme.accent, theme.subtext, [(left, fill), (right, fill)]);
            if let Some(m) = crate::focus::minutes_left() {
                let st = TextStyle { size: 11.5, weight: 600, color: theme.accent, ..TextStyle::default() };
                p.text(&format!("{m} {}", tr("min")), RectF { x: f.x + 45.0, w: f.w - 45.0, ..f }, &st);
            }
        } else {
            let st = TextStyle { size: 11.0, weight: 600, color: theme.accent, align: Align::Center, ..TextStyle::default() };
            p.text(tr(active.title()), f, &st);
        }
    }
    let x = full.x + rail + 1.0 + PANEL_INSET;
    RectF { x, y: full.y + BROW + PANEL_INSET, w: full.x + full.w - PANEL_INSET - x, h: full.h - BROW - 2.0 * PANEL_INSET }
}

/// One wheel notch (Windows' WHEEL_DELTA).
const NOTCH: i32 = 120;

/// Turns wheel and touchpad steps into tab moves: one tab per notch, so a
/// swipe goes as far as the fingers do.
#[derive(Default)]
pub struct TabWheel {
    acc: i32,
}

impl TabWheel {
    /// Adds `delta` (positive: towards the next tab); returns how many tabs
    /// to move.
    pub fn turn(&mut self, delta: i32) -> i32 {
        // Turning back drops what was left of the other way.
        if delta.signum() == -self.acc.signum() {
            self.acc = 0;
        }
        self.acc += delta;
        let steps = self.acc / NOTCH;
        self.acc -= steps * NOTCH;
        steps
    }
}

/// The tab `step` away from `active` among `count`, stopping at the ends.
pub fn step_tab(active: usize, count: usize, step: i32) -> usize {
    (active as i64 + step as i64).clamp(0, count.saturating_sub(1) as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_stretches_then_returns_to_rest() {
        let mut slide = TabSlide::default();
        slide.start(1, 5, 100);
        assert_eq!(slide.frame(100), Some(Marker::resting(1)));
        assert_eq!(slide.frame(100 + SLIDE_MS / 2), Some(Marker { slot: 3.0, stretch: 1.0 }));
        assert_eq!(slide.frame(100 + SLIDE_MS), None);
        assert!(!slide.running());
    }

    #[test]
    fn a_quick_reversal_starts_where_the_marker_is() {
        let mut slide = TabSlide::default();
        slide.start(0, 4, 0);
        let now = SLIDE_MS / 2;
        let before = slide.frame(now);
        slide.start(4, 0, now);
        assert_eq!(slide.frame(now), before);
        assert_eq!(slide.frame(now + SLIDE_MS / 2).unwrap().slot, 1.0);
    }

    #[test]
    fn every_number_of_tabs_fits_over_the_rails_foot() {
        for h in [260.0, 300.0, 440.0] {
            let full = RectF { x: 12.0, y: 0.0, w: 680.0, h };
            for n in 1..=15 {
                let f = foot(full, n);
                for i in 0..n {
                    let r = cell(full, n, i);
                    assert!(r.x >= full.x && r.x + r.w <= full.x + rail_width(n), "{h} {n} {i}");
                    assert!(r.y >= full.y + BROW && r.y + r.h <= f.y, "{h} {n} {i}");
                    assert!(r.h >= 22.0, "{h} {n}: easy to hit");
                }
            }
        }
    }

    #[test]
    fn few_tabs_dont_spread_and_the_marker_stops_between_them() {
        let full = RectF { x: 0.0, y: 0.0, w: 680.0, h: 300.0 };
        assert_eq!(cell(full, 3, 1).y - cell(full, 3, 0).y, STEP);
        let half = between(full, 3, 0.5);
        assert_eq!(half.y, (cell(full, 3, 0).y + cell(full, 3, 1).y) / 2.0);
        assert_eq!(between(full, 3, 2.0), cell(full, 3, 2));
    }

    #[test]
    fn one_wheel_notch_moves_one_tab_and_stops_at_the_ends() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(120), 1);
        assert_eq!(step_tab(0, 5, 1), 1);
        assert_eq!(step_tab(4, 5, 1), 4);
        assert_eq!(step_tab(0, 5, -1), 0);
        assert_eq!(step_tab(3, 5, -1), 2);
    }

    #[test]
    fn a_touchpad_swipe_moves_as_far_as_the_fingers_go() {
        let mut w = TabWheel::default();
        // 750 in small steps: six tabs, as six wheel notches would.
        let moved: i32 = (0..30).map(|_| w.turn(-25)).sum();
        assert_eq!(moved, -6);
        // Turning back starts afresh, without the rest of the last swipe.
        let back: i32 = (0..10).map(|_| w.turn(25)).sum();
        assert_eq!(back, 2);
    }

    #[test]
    fn a_fast_wheel_spin_moves_one_tab_per_notch() {
        let mut w = TabWheel::default();
        let moved: i32 = (0..5).map(|_| w.turn(120)).sum();
        assert_eq!(moved, 5);
        // Windows may join a fast spin's notches into one message.
        assert_eq!(w.turn(360), 3);
        assert_eq!(w.turn(-120), -1);
        // A wheel notch right after a touchpad swipe still counts.
        let mut w = TabWheel::default();
        let _: i32 = (0..8).map(|_| w.turn(25)).sum();
        assert_eq!(w.turn(120), 1);
    }

    #[test]
    fn a_small_nudge_moves_no_tab() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(40) + w.turn(40), 0);
    }
}
