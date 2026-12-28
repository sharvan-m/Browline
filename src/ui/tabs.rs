//! The tabs of the open island: a dock along the bottom, a strip along the
//! top or a column at either side, as the theme has them.

use crate::config::{Nav, Rgba};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;

/// The heavy bar along the island's top, for the themes that have one.
pub const BROW: f32 = 4.0;
/// Between the island's outline and everything in it, on every side.
pub const EDGE: f32 = 14.0;
/// Between a tab's content and the tabs.
const APART: f32 = 12.0;
/// Up to this many tabs have their name under them in a column; more are
/// icons in two columns.
const NAMED: usize = 7;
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
    let st = TextStyle { size: 11.0, weight: 600, color: p.ink_on(accent), align: Align::Center, ..TextStyle::default() };
    p.text(tr("Update"), r, &st);
    hits.push(HitRegion { rect: r, action: Action::Update, drag: false });
}

/// How long going to another tab takes: the mark, the names and the pages.
const SLIDE_MS: u64 = super::motion::GLIDE_MS;
/// How far a page comes from, and the last one goes (DIP).
pub const PAGE_WAY: f32 = 26.0;

/// The tabs' places and the mark's, as drawn.
type Drawn = (Vec<RectF>, RectF);

/// The way from one tab to another.
#[derive(Default)]
pub struct TabSlide {
    /// Where things were when it began, on which tab, and when (ms).
    from: Option<(Drawn, usize, u64)>,
    /// How far it is, 0 to 1; quick at first, then it settles.
    way: Option<f32>,
    last: Option<Drawn>,
    /// The page that goes, and whether towards the start.
    page: Option<(ID2D1Bitmap1, bool)>,
}

impl TabSlide {
    /// Off from tab `old`. In the middle of another way it goes on from where
    /// everything is.
    pub fn start(&mut self, old: usize, new: usize, page: Option<ID2D1Bitmap1>, now: u64) {
        let Some(last) = self.last.clone() else { return };
        self.from = Some((last, old, now));
        self.way = Some(0.0);
        self.page = page.map(|p| (p, new < old));
    }

    /// The time is `now`: how far it is; None: nothing moves.
    pub fn at(&mut self, now: u64) -> Option<f32> {
        let start = self.from.as_ref()?.2;
        let t = now.saturating_sub(start) as f32 / SLIDE_MS as f32;
        if t >= 1.0 {
            (self.from, self.way, self.page) = (None, None, None);
        } else {
            self.way = Some(super::motion::ease(t));
        }
        self.way
    }

    pub fn running(&self) -> bool {
        self.from.is_some()
    }

    /// The page on its way out and how far (DIP) and solid it is, then the
    /// same for the one that comes.
    pub fn pages(&self) -> Option<(&ID2D1Bitmap1, Moved, Moved)> {
        let (way, (page, back)) = (self.way?, self.page.as_ref()?);
        let side = if *back { -1.0 } else { 1.0 };
        // The old one is gone at half the way, so the two never read as one.
        Some((page, (-side * PAGE_WAY * way, (1.0 - way * 2.0).max(0.0)), (side * PAGE_WAY * (1.0 - way), (way * 1.4 - 0.2).clamp(0.0, 1.0))))
    }
}

/// How far something has moved along the tabs, and its opacity.
pub type Moved = (f32, f32);

/// Between two places.
fn between(a: RectF, b: RectF, t: f32) -> RectF {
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
pub fn draw_tabs(p: &mut Painter, full: RectF, order: &[PanelId], active: PanelId, slide: &mut TabSlide, update: bool, hits: &mut Vec<HitRegion>) -> RectF {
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
    let bold = TextStyle { size: 12.5, weight: 600, ..TextStyle::default() };
    let name = (p.text_width(title, &bold).ceil() + NAME_ROOM).min(NAME_MAX);
    let mut at = places(full, nav, n, chosen, name);
    let mut mark = chosen.map(|i| at[i]);
    // The last tab's name goes while the new one's comes.
    let mut leaving = None;
    let way = slide.way.unwrap_or(1.0);
    if let Some(((places, m), old, _)) = slide.from.as_ref().filter(|((places, _), ..)| places.len() == n) {
        for (to, &from) in at.iter_mut().zip(places) {
            *to = between(from, *to, way);
        }
        mark = mark.map(|to| between(*m, to, way));
        leaving = Some(*old);
    }
    slide.last = mark.map(|m| (at.clone(), m));
    let mut ink = theme.text;
    if let Some(r) = mark {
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
        // Dark on the mark, wherever that is just now.
        let on = mark.is_some_and(|m| m.contains(r.x + (r.w / 2.0).min(20.0), r.y + r.h / 2.0));
        let color = if on { ink } else { theme.subtext };
        let weight = if on { 700 } else { 400 };
        if nav.is_side() && !many(n) {
            let top = r.y + (r.h - 27.0) / 2.0;
            p.icon(id.glyph(), RectF { y: top, h: 15.0, ..r }, 13.5, color);
            let st = TextStyle { size: 9.5, weight, color, align: Align::Center, ..TextStyle::default() };
            p.text(tr(id.title()), RectF { y: top + 15.0, h: 13.0, ..r }, &st);
        } else if !nav.is_side() {
            // In the middle, or at the start of a place wide enough for a name.
            let middle = r.x + (r.w / 2.0).min(20.0);
            p.icon(id.glyph(), RectF { x: middle - 12.0, w: 24.0, ..r }, 15.5, color);
            let solid = if chosen == Some(i) { way } else if leaving == Some(i) { 1.0 - way * 2.0 } else { 0.0 };
            if solid > 0.0 {
                let color = Rgba(color.0, color.1, color.2, (color.3 as f32 * solid) as u8);
                // Cut at the end of its place while that grows, not shortened.
                let moves = slide.from.is_some();
                let room = if moves { NAME_MAX } else { r.w - 39.0 };
                if moves {
                    p.push_clip(RectF { w: (r.w - 4.0).max(0.0), ..r });
                }
                p.text(tr(id.title()), RectF { x: r.x + 35.0, w: room.max(0.0), ..r }, &TextStyle { color, ..bold });
                if moves {
                    p.pop_clip();
                }
            }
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

/// Which way a sideways swipe goes. Windows turns a touchpad's steps round
/// when the content is to follow the fingers; the tabs always go the way the
/// fingers do. A tilting mouse wheel keeps its own way.
#[derive(Default)]
pub struct Swipe {
    /// When a touchpad last sent a step.
    touched: Option<u64>,
    turned: bool,
}

/// Steps closer together than this are one swipe.
const SWIPE_MS: u64 = 500;

impl Swipe {
    /// `delta` counted towards the next tab. `follows`: whether Windows has
    /// the content follow the fingers, read anew for each swipe.
    pub fn turn(&mut self, delta: i32, now: u64, follows: impl FnOnce() -> bool) -> i32 {
        let going = self.touched.is_some_and(|t| now.saturating_sub(t) < SWIPE_MS);
        // Only touchpads send less than a whole notch.
        if !going && delta % NOTCH == 0 {
            return delta;
        }
        if !going {
            self.turned = follows();
        }
        self.touched = Some(now);
        if self.turned { -delta } else { delta }
    }
}

/// A turn of the wheel message being handled, counted towards more. As with
/// the tabs, two fingers on a touchpad go the way they move: up is more,
/// also where Windows turns their steps round. A mouse wheel keeps its way.
pub fn towards_more(delta: i32) -> i32 {
    use windows::Win32::UI::Input::{GetCurrentInputMessageSource, IMDT_TOUCHPAD, INPUT_MESSAGE_SOURCE};
    let mut from = INPUT_MESSAGE_SOURCE::default();
    let touchpad = unsafe { GetCurrentInputMessageSource(&mut from) }.is_ok() && from.deviceType == IMDT_TOUCHPAD;
    if touchpad && content_follows_fingers() { -delta } else { delta }
}

/// Windows' touchpad setting: 0, or not set, has the content follow the
/// fingers.
pub fn content_follows_fingers() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut v = 0u32;
    let mut len = size_of::<u32>() as u32;
    let key = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\PrecisionTouchPad");
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, windows::core::w!("ScrollDirection"), RRF_RT_REG_DWORD, None, Some((&mut v as *mut u32).cast()), Some(&mut len)) };
    r.is_err() || v == 0
}

/// The tab `step` away from `active` among `count`, stopping at the ends.
pub fn step_tab(active: usize, count: usize, step: i32) -> usize {
    (active as i64 + step as i64).clamp(0, count.saturating_sub(1) as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: RectF = RectF { x: 0.0, y: 0.0, w: 40.0, h: 36.0 };

    fn drawn(x: f32) -> TabSlide {
        TabSlide { last: Some((vec![R], RectF { x, ..R })), ..TabSlide::default() }
    }

    #[test]
    fn the_tabs_go_the_way_the_fingers_do_in_both_windows_settings() {
        // Fingers to the right: less than nothing when the content follows.
        for (follows, right) in [(true, -30), (false, 30)] {
            let mut s = Swipe::default();
            // A whole notch in the middle of a swipe is still the touchpad's.
            let sent = [right, right * 4, right];
            let all: i32 = sent.iter().enumerate().map(|(i, d)| s.turn(*d, 1000 + 10 * i as u64, || follows)).sum();
            assert_eq!(all, 180, "content follows: {follows}");
            // Changed in Windows since: the next swipe knows.
            assert_eq!(s.turn(-right, 9000, || !follows), 30);
        }
        // A mouse's wheel tilted right is always the next one.
        assert_eq!(Swipe::default().turn(120, 0, || panic!("not a touchpad")), 120);
    }

    #[test]
    fn the_way_starts_quickly_and_settles() {
        let mut s = drawn(0.0);
        s.start(1, 5, None, 100);
        assert_eq!(s.at(100), Some(0.0));
        assert!(s.at(100 + SLIDE_MS / 2).unwrap() > 0.8);
        assert!(s.running());
        assert_eq!(s.at(100 + SLIDE_MS), None);
        assert!(!s.running());
    }

    #[test]
    fn a_quick_second_click_goes_on_from_where_the_mark_is() {
        let mut s = drawn(0.0);
        s.start(0, 4, None, 0);
        s.at(SLIDE_MS / 2);
        // What was drawn just then.
        s.last = Some((vec![R], RectF { x: 77.0, ..R }));
        s.start(4, 0, None, SLIDE_MS / 2);
        assert_eq!(s.from.as_ref().unwrap().0.1.x, 77.0);
        assert_eq!(s.at(SLIDE_MS / 2), Some(0.0));
    }

    #[test]
    fn nothing_moves_before_anything_was_drawn() {
        let mut s = TabSlide::default();
        s.start(0, 1, None, 0);
        assert!(!s.running() && s.pages().is_none());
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
            crate::ui::painter::shot::take("tabs-room", 540, 300, |p| p.in_theme(cfg.active_theme(), |p| area = draw_tabs(p, full, &order, order[0], &mut TabSlide::default(), false, &mut Vec::new())));
            // The content and the tabs together.
            let s = strip(full, nav, 3);
            let (l, t) = (area.x.min(s.x), area.y.min(s.y));
            let (r, b) = ((area.x + area.w).max(s.x + s.w), (area.y + area.h).max(s.y + s.h));
            assert_eq!([l - full.x, t - full.y, full.x + full.w - r, full.y + full.h - b], [EDGE; 4], "{nav:?}");
        }
    }

    #[test]
    fn few_tabs_dont_spread() {
        let full = RectF { x: 0.0, y: 0.0, w: 558.0, h: 300.0 };
        let all = places(full, Nav::Left, 3, Some(0), NAME_MAX);
        assert_eq!(all[1].y - all[0].y, STEP);
        assert_eq!(between(all[0], all[1], 0.5).y, (all[0].y + all[1].y) / 2.0);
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
