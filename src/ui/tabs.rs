//! The tabs of the open island: a dock along the bottom, a strip along the
//! top or a column at either side, as the theme has them.

use crate::config::{Nav, Rgba};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The heavy bar along the island's top, for the themes that have one.
pub const BROW: f32 = 4.0;
/// Between the island's outline and everything in it, on every side.
pub const EDGE: f32 = 14.0;
/// Between a tab's content and the tabs.
const APART: f32 = 12.0;
/// Up to this many tabs have their name under them in a column; more are
/// icons in two columns.
const NAMED: usize = 8;
/// The tabs' own column, columns or strip, without the room round it.
const COLUMN_W: f32 = 52.0;
const COLUMNS_W: f32 = 72.0;
const DOCK_H: f32 = 44.0;
const STRIP_H: f32 = 40.0;
/// Between the dock and what stands in it.
const PAD: f32 = 4.0;
const STEP: f32 = 38.0;
/// The widest an icon's place in the strip gets.
const STRIP_STEP: f32 = 42.0;
/// The least it gets while there are many.
const CROWDED_STEP: f32 = 24.0;
/// What the chosen tab's name adds to its icon in the strip.
const NAME_ROOM: f32 = 48.0;
const NAME_MAX: f32 = 124.0;
/// The room for the glasses, or what is new, after the tabs.
const FOOT_H: f32 = 24.0;
const FOOT_W: f32 = 54.0;
const TAB_R: f32 = 10.0;

pub fn many(tabs: usize) -> bool {
    tabs > NAMED
}

/// What the tabs add to the open island: width and height. Columns get some
/// height too, or their names stand too close.
pub fn room(nav: Nav, many: bool) -> (f32, f32) {
    match (nav, many) {
        (Nav::Left | Nav::Right, false) => (COLUMN_W + APART, 28.0),
        (Nav::Left | Nav::Right, true) => (COLUMNS_W + APART, 28.0),
        (Nav::Top, _) => (0.0, STRIP_H + EDGE),
        (Nav::Bottom, _) => (0.0, DOCK_H + EDGE),
    }
}

/// Where the tabs are: `EDGE` from the outline.
fn strip(full: RectF, nav: Nav, tabs: usize) -> RectF {
    let r = full.inset(EDGE);
    let wide = if many(tabs) { COLUMNS_W } else { COLUMN_W };
    match nav {
        Nav::Left => RectF { w: wide, ..r },
        Nav::Right => RectF { x: r.x + r.w - wide, w: wide, ..r },
        Nav::Top => RectF { h: STRIP_H, ..r },
        Nav::Bottom => RectF { y: r.y + r.h - DOCK_H, h: DOCK_H, ..r },
    }
}

/// Whether (`x`, `y`) is on the tabs.
pub fn on_tabs(full: RectF, nav: Nav, tabs: usize, x: f32, y: f32) -> bool {
    let s = strip(full, nav, tabs);
    // The room round them counts too.
    s.inset(-(APART / 2.0)).contains(x, y)
}

/// Where each of `tabs` tabs goes. In a strip the `chosen` one is `name`
/// wide, for its name beside its icon.
fn places(full: RectF, nav: Nav, tabs: usize, chosen: Option<usize>, name: f32) -> Vec<RectF> {
    let s = strip(full, nav, tabs);
    if nav.is_side() {
        let columns = if many(tabs) { 2 } else { 1 };
        let rows = tabs.div_ceil(columns).max(1) as f32;
        let step = ((s.h - PAD - FOOT_H) / rows).min(STEP);
        let (top, w) = (s.y, s.w / columns as f32);
        return (0..tabs).map(|i| RectF { x: s.x + (i % columns) as f32 * w, y: top + (i / columns) as f32 * step + 1.0, w, h: step - 2.0 }).collect();
    }
    let wide = s.w - 3.0 * PAD - FOOT_W;
    let others = tabs.saturating_sub(chosen.is_some() as usize).max(1) as f32;
    let name = if chosen.is_some() { name } else { 0.0 };
    // Many tabs: the name gives way before the icons get too small to hit.
    let name = name.min((wide - others * CROWDED_STEP).max(CROWDED_STEP));
    let step = ((wide - name) / others).min(STRIP_STEP);
    let mut x = s.x + PAD;
    (0..tabs)
        .map(|i| {
            let w = if chosen == Some(i) { name } else { step };
            let r = RectF { x: x + 1.0, y: s.y + PAD, w: w - 2.0, h: s.h - 2.0 * PAD };
            x += w;
            r
        })
        .collect()
}

/// The place after the tabs.
fn foot(full: RectF, nav: Nav, tabs: usize) -> RectF {
    let s = strip(full, nav, tabs);
    if nav.is_side() {
        RectF { y: s.y + s.h - FOOT_H, h: FOOT_H, ..s }
    } else {
        RectF { x: s.x + s.w - FOOT_W - PAD, y: s.y + PAD, w: FOOT_W, h: s.h - 2.0 * PAD }
    }
}

/// A new version can be put in place: a button after the tabs.
pub fn draw_update(p: &mut Painter, full: RectF, tabs: usize, hits: &mut Vec<HitRegion>) {
    let r = foot(full, p.look().nav, tabs);
    let accent = p.theme.accent;
    p.round_rect(r, TAB_R, accent);
    let st = TextStyle { size: 11.5, weight: 700, color: p.ink_on(accent), align: Align::Center, ..TextStyle::default() };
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

/// Between two of the tabs' places.
fn between(places: &[RectF], slot: f32) -> RectF {
    let last = places.len() - 1;
    let (a, b) = (places[(slot.floor() as usize).min(last)], places[(slot.ceil() as usize).min(last)]);
    let t = slot.fract();
    let mid = |a: f32, b: f32| a + (b - a) * t;
    RectF { x: mid(a.x, b.x), y: mid(a.y, b.y), w: mid(a.w, b.w), h: mid(a.h, b.h) }
}

/// The ground the tabs stand on.
fn draw_ground(p: &mut Painter, s: RectF, nav: Nav) {
    let t = p.theme.text;
    let (soft, line) = (Rgba(t.0, t.1, t.2, 0x10), Rgba(t.0, t.1, t.2, 0x26));
    match nav {
        // A dock, standing free, as round as the island's corner outside it.
        Nav::Bottom => p.round_rect(s, s.h / 2.0, soft),
        Nav::Top => p.block(RectF { y: s.y + s.h - 1.0, h: 1.0, ..s }, line),
        Nav::Left => p.block(RectF { x: s.x + s.w + APART / 2.0, w: 1.0, ..s }, line),
        Nav::Right => p.block(RectF { x: s.x - APART / 2.0 - 1.0, w: 1.0, ..s }, line),
    }
}

/// Draws the tabs, the chosen one marked, and returns the area left for its
/// content. `update`: something else stands after the tabs.
pub fn draw_tabs(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, marker: Option<Marker>, update: bool, hits: &mut Vec<HitRegion>) -> RectF {
    let theme = p.theme.clone();
    let look = p.look();
    let (nav, n) = (look.nav, order.len());
    let s = strip(full, nav, n);
    draw_ground(p, s, nav);
    if look.brow {
        p.brow(full, BROW, theme.accent);
    }
    let chosen = order.iter().position(|&id| id == active);
    let title = tr(active.title());
    let bold = TextStyle { size: 12.5, weight: 700, ..TextStyle::default() };
    let name = (p.text_width(title, &bold).ceil() + NAME_ROOM).min(NAME_MAX);
    let at = places(full, nav, n, chosen, name);
    let mut ink = theme.text;
    if let Some(i) = chosen {
        let m = marker.unwrap_or_else(|| Marker::resting(i));
        let r = between(&at, m.slot);
        // On its way it gets a little thinner.
        let thin = 5.0 * m.stretch;
        let r = RectF { y: r.y + thin / 2.0, h: r.h - thin, ..r };
        // A line goes on the side of the content.
        let line = match nav {
            Nav::Left => RectF { x: s.x + s.w + APART / 2.0 - 2.0, w: 3.0, ..r },
            Nav::Right => RectF { x: s.x - APART / 2.0 - 1.0, w: 3.0, ..r },
            Nav::Top => RectF { y: s.y + s.h - 3.0, h: 3.0, ..r },
            Nav::Bottom => RectF { x: r.x + 8.0, w: r.w - 16.0, y: r.y + r.h - 3.0, h: 2.0 },
        };
        // In the free-standing dock it is as round as the dock.
        let radius = if nav == Nav::Bottom { r.h / 2.0 } else { TAB_R };
        ink = p.mark(r, radius, line);
    }
    for (i, (&id, &r)) in order.iter().zip(&at).enumerate() {
        let on = chosen == Some(i) && marker.is_none_or(|m| (m.slot - i as f32).abs() < 0.12);
        let color = if on { ink } else { theme.subtext };
        let weight = if on { 700 } else { 400 };
        if nav.is_side() && !many(n) {
            let top = r.y + (r.h - 27.0) / 2.0;
            p.icon(id.glyph(), RectF { y: top, h: 15.0, ..r }, 13.5, color);
            let st = TextStyle { size: 9.5, weight, color, align: Align::Center, ..TextStyle::default() };
            p.text(tr(id.title()), RectF { y: top + 15.0, h: 13.0, ..r }, &st);
        } else if !nav.is_side() && chosen == Some(i) {
            p.icon(id.glyph(), RectF { x: r.x + 11.0, w: 18.0, ..r }, 15.0, color);
            p.text(title, RectF { x: r.x + 35.0, w: (r.w - 39.0).max(0.0), ..r }, &TextStyle { color, ..bold });
        } else {
            p.icon(id.glyph(), r, 15.5, color);
        }
        p.light_as(r, if nav == Nav::Bottom { r.h / 2.0 } else { TAB_R });
        hits.push(HitRegion { rect: r, action: Action::SelectTab(id), drag: false });
    }
    if !update {
        draw_foot(p, foot(full, nav, n));
    }
    // Measured from the outline, and from the tabs on their side.
    let r = full.inset(EDGE);
    let (across, down) = (s.w + APART, s.h + APART);
    match nav {
        Nav::Left => RectF { x: r.x + across, w: r.w - across, ..r },
        Nav::Right => RectF { w: r.w - across, ..r },
        Nav::Top => RectF { y: r.y + down, h: r.h - down, ..r },
        Nav::Bottom => RectF { h: r.h - down, ..r },
    }
}

/// The glasses after the tabs, filling while a focus session runs.
fn draw_foot(p: &mut Painter, f: RectF) {
    let theme = p.theme.clone();
    let [left, right] = crate::focus::lenses().unwrap_or_default();
    let fill = Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0xB0);
    let min = crate::focus::minutes_left();
    let w = 24.0;
    let x = if min.is_some() { f.x } else { f.x + (f.w - w) / 2.0 };
    p.glasses_filled(RectF { x, y: f.y + (f.h - w * 0.4) / 2.0, w, h: w * 0.4 }, theme.accent, theme.subtext, [(left, fill), (right, fill)]);
    if let Some(m) = min {
        let st = TextStyle { size: 11.0, weight: 600, color: theme.accent, ..TextStyle::default() };
        p.text(&format!("{m} {}", tr("min")), RectF { x: x + w + 4.0, w: (f.w - w - 4.0).max(0.0), ..f }, &st);
    }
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

    const NAVS: [Nav; 4] = [Nav::Left, Nav::Right, Nav::Top, Nav::Bottom];

    #[test]
    fn every_number_of_tabs_fits_before_the_foot() {
        for nav in NAVS {
            for n in 1..=15 {
                let (extra, more_h) = room(nav, many(n));
                let (w, h) = (crate::layout::OPEN_WIDTH_MIN + extra, 234.0 + more_h);
                let full = RectF { x: 12.0, y: 0.0, w, h };
                let (s, f) = (strip(full, nav, n), foot(full, nav, n));
                let all = places(full, nav, n, Some(n / 2), NAME_MAX);
                assert_eq!(all.len(), n);
                for (i, r) in all.iter().enumerate() {
                    assert!(r.x >= s.x && r.x + r.w <= s.x + s.w && r.y >= s.y && r.y + r.h <= s.y + s.h, "{nav:?} {n} {i}");
                    assert!(if nav.is_side() { r.y + r.h <= f.y } else { r.x + r.w <= f.x }, "{nav:?} {n} {i}: before the foot");
                    assert!(r.h >= 20.0 && r.w >= 20.0, "{nav:?} {n}: easy to hit");
                    assert!(on_tabs(full, nav, n, r.x + r.w / 2.0, r.y + r.h / 2.0));
                    assert!(all[i + 1..].iter().all(|o| o.x >= r.x + r.w || o.y >= r.y + r.h || o.x + o.w <= r.x), "{nav:?} {n} {i}: apart");
                }
                let middle = if nav.is_side() { extra + (w - extra) / 2.0 } else { w / 2.0 };
                let middle = if nav == Nav::Right { w - middle } else { middle };
                assert!(!on_tabs(full, nav, n, full.x + middle, h / 2.0));
            }
        }
    }

    #[test]
    fn the_same_room_is_left_at_every_side() {
        let theme = |nav| ["browline", "mono", "black", "light"].into_iter().map(|t| crate::config::parse(&format!("theme = \"{t}\"")).unwrap()).find(|c| c.island.nav == nav).unwrap();
        for nav in NAVS {
            let (cfg, order) = (theme(nav), [PanelId::Music, PanelId::Search, PanelId::Tools]);
            let full = RectF { x: 12.0, y: 0.0, w: 510.0, h: 300.0 };
            let mut area = RectF::default();
            crate::ui::painter::shot::take("tabs-room", 540, 300, |p| p.in_theme(cfg.active_theme(), |p| area = draw_tabs(p, full, &order, order[0], None, false, &mut Vec::new())));
            // The content and the tabs together.
            let s = strip(full, nav, 3);
            let (l, t) = (area.x.min(s.x), area.y.min(s.y));
            let (r, b) = ((area.x + area.w).max(s.x + s.w), (area.y + area.h).max(s.y + s.h));
            assert_eq!([l - full.x, t - full.y, full.x + full.w - r, full.y + full.h - b], [EDGE; 4], "{nav:?}");
        }
    }

    #[test]
    fn few_tabs_dont_spread_and_the_marker_stops_between_them() {
        let full = RectF { x: 0.0, y: 0.0, w: 558.0, h: 300.0 };
        let all = places(full, Nav::Left, 3, Some(0), NAME_MAX);
        assert_eq!(all[1].y - all[0].y, STEP);
        assert_eq!(between(&all, 0.5).y, (all[0].y + all[1].y) / 2.0);
        assert_eq!(between(&all, 2.0), all[2]);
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
