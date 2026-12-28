//! The dock as a pair of glasses: a lens with the apps, a bridge with the
//! Start button, and a lens with what is on now. A brow runs along both;
//! it is bright over the app in front.
//!
//! Everything has a place along the dock, counted from the middle of the
//! screen's edge, and moves there with a spring of its own (`Flow`). The
//! window stays as long as the edge meanwhile, so nothing ever jumps; it
//! takes the pointer only where a lens is.

use std::collections::HashMap;

use windows::Foundation::Numerics::Vector2;

use super::bar::BarScene;
use super::geometry::Side;
use super::layout::{Contents, DockParts, load_len};
use crate::config::StatusItem;
use crate::layout::RectF;
use crate::ui::lens;
use crate::ui::motion::Spring;

/// Space inside a lens before its first cell and after its last (DIP).
pub const PAD: f32 = 8.0;
pub const BUTTON: f32 = 42.0;
/// As small as the apps' cells get before some go under "more".
const LEAST_BUTTON: f32 = 32.0;
/// The bridge: how long it is, and how thick next to the lenses.
pub const BRIDGE: f32 = 56.0;
const BRIDGE_THICK: f32 = 0.62;
/// Without its button it is only a link.
const LINK: f32 = 16.0;
/// How far along the bridge the lenses' sides swing into it, in one soft S.
const SWING: f32 = 12.0;
/// The lenses' corners at the brow; the others are rounder (see `ui::lens`).
pub const RADIUS: f32 = 12.0;
const TRAY: f32 = 30.0;
const CHEVRON: f32 = 28.0;
/// The network and the sound stand close: they are one group.
const GROUPED: f32 = 28.0;
const BATTERY: f32 = 34.0;
const BATTERY_LOW: f32 = 64.0;
const LANG: f32 = 44.0;
const SPEED: f32 = 50.0;
const DESKTOP: f32 = 18.0;

/// The battery's number shows only when it matters.
pub const LOW: u8 = 20;

/// Where the glass is (DIP): the apps' lens, the other one, the bridge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glass {
    pub apps: RectF,
    /// None with nothing to show in it.
    pub now: Option<RectF>,
    pub bridge: RectF,
}

/// What the lengths depend on besides what there is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Words {
    pub low: bool,
    /// Letters of the time.
    pub clock: usize,
}

impl Words {
    pub fn of(s: &BarScene) -> Self {
        Self { low: s.battery.is_some_and(|(pct, _)| pct <= LOW), clock: s.clock.as_ref().map_or(0, |(t, _)| t.chars().count()) }
    }
}

/// Lays the dock out: `thick` across, at most `max` long, the apps' cells
/// `button` long, or a little shorter before some have to go under "more".
pub fn layout(thick: f32, max: f32, vertical: bool, c: Contents, words: Words, button: f32) -> (DockParts, Glass) {
    let cell = |at: f32, len: f32| if vertical { RectF { x: 0.0, y: at, w: thick, h: len } } else { RectF { x: at, y: 0.0, w: len, h: thick } };
    let clock = if vertical { 40.0 } else { (words.clock as f32 * 7.6 + 18.0).max(48.0) };
    let battery = match (words.low, vertical) {
        (true, false) => BATTERY_LOW,
        _ => BATTERY,
    };
    let net = match (c.net, c.net_speed) {
        (true, true) => GROUPED + SPEED,
        (false, true) => SPEED,
        (true, false) => GROUPED,
        (false, false) => 0.0,
    };
    let when = |on: bool, len: f32| if on { len } else { 0.0 };
    let len_of = |i: StatusItem| match i {
        StatusItem::Tray => when(c.chevron, CHEVRON) + TRAY * c.tray as f32,
        StatusItem::Mic => when(c.mic, GROUPED),
        StatusItem::Language => when(c.lang, LANG),
        StatusItem::Network => net,
        StatusItem::Load => when(c.load, load_len(c.load_short, vertical)),
        StatusItem::Devices => when(c.devices, GROUPED),
        StatusItem::Sound => when(c.sound, GROUPED),
        StatusItem::Quick => when(c.quick, GROUPED),
        StatusItem::Battery => when(c.battery, battery),
        StatusItem::Clock => when(c.clock, clock),
    };
    let inside: f32 = c.status_order.iter().map(|&i| len_of(i)).sum::<f32>() + when(c.desktop, DESKTOP);
    let now_len = if inside > 0.0 { inside + 2.0 * PAD } else { 0.0 };
    let bridge_len = match (c.no_start, now_len > 0.0) {
        (false, _) => BRIDGE,
        (true, true) => LINK,
        (true, false) => 0.0,
    };
    // The apps get what is left; first they stand closer, then some go.
    let room = max - now_len - bridge_len - 2.0 * PAD;
    let count = c.tasks + usize::from(c.search);
    let least = LEAST_BUTTON.min(button);
    let button = if count == 0 { button } else { (room / count as f32).clamp(least, button) };
    let fits = (room / button + 0.001).floor().max(0.0) as usize;
    let (tasks, more) = if count <= fits { (c.tasks, false) } else { (fits.saturating_sub(1 + usize::from(c.search)), true) };

    let mut at = PAD;
    let mut take = |len: f32| {
        let r = cell(at, len);
        at += len;
        r
    };
    let mut parts = DockParts { search: c.search.then(|| take(button)), speed: c.net_speed, load_icon: c.load && !c.load_short, ..Default::default() };
    parts.tasks = (0..tasks).map(|_| take(button)).collect();
    parts.more = more.then(|| take(button));
    let empty = !c.search && tasks == 0 && !more;
    // With no app at all it still is a lens.
    let apps_len = if empty { thick } else { at + PAD };
    let apps = cell(0.0, apps_len);
    let bridge = cell(apps_len, bridge_len);
    parts.start = if c.no_start { cell(apps_len, 0.0) } else { bridge };
    let from = apps_len + bridge_len;
    let mut at = from + PAD;
    let mut take = |len: f32| {
        let r = cell(at, len);
        at += len;
        r
    };
    for i in c.status_order {
        match i {
            StatusItem::Tray => {
                parts.chevron = c.chevron.then(|| take(CHEVRON));
                parts.tray = (0..c.tray).map(|_| take(TRAY)).collect();
            }
            StatusItem::Mic => parts.mic = c.mic.then(|| take(GROUPED)),
            StatusItem::Language => parts.lang = c.lang.then(|| take(LANG)),
            StatusItem::Network => parts.net = (net > 0.0).then(|| take(net)),
            StatusItem::Load => parts.load = c.load.then(|| take(load_len(c.load_short, vertical))),
            StatusItem::Devices => parts.devices = c.devices.then(|| take(GROUPED)),
            StatusItem::Sound => parts.sound = c.sound.then(|| take(GROUPED)),
            StatusItem::Quick => parts.quick = c.quick.then(|| take(GROUPED)),
            StatusItem::Battery => parts.battery = c.battery.then(|| take(battery)),
            StatusItem::Clock => parts.clock = c.clock.then(|| take(clock)),
        }
    }
    parts.desktop = c.desktop.then(|| take(DESKTOP));
    let now = (now_len > 0.0).then(|| cell(from, now_len));
    parts.len = from + now_len;
    (parts, Glass { apps, now, bridge })
}

/// The bridge as it is seen: thinner than its cell, in the middle of it.
pub fn bridge_seen(cell: RectF, side: Side) -> RectF {
    if side.is_vertical() {
        let w = (cell.w * BRIDGE_THICK).round();
        RectF { x: cell.x + (cell.w - w) / 2.0, w, ..cell }
    } else {
        let h = (cell.h * BRIDGE_THICK).round();
        RectF { y: cell.y + (cell.h - h) / 2.0, h, ..cell }
    }
}

/// Upper left, upper right, lower right, lower left: small at the brow.
fn radii(side: Side, thick: f32) -> [f32; 4] {
    let t = RADIUS.min(thick * 0.3);
    let b = (t * lens::DROP).min(thick * 0.5);
    match side {
        Side::Bottom | Side::Top => [t, t, b, b],
        Side::Left => [b, t, t, b],
        Side::Right => [t, b, b, t],
    }
}

/// One line round both lenses and the bridge between them.
pub fn outline(g: &Glass, side: Side) -> Vec<Vector2> {
    const STEPS: usize = 14;
    let vertical = side.is_vertical();
    let thick = if vertical { g.apps.w } else { g.apps.h };
    let k = radii(side, thick);
    let first = lens::outline_of(g.apps, k);
    let Some(now) = g.now else { return first };
    let second = lens::outline_of(now, k);
    let n = first.len() / 4;
    let b = bridge_seen(g.bridge, side);
    // Counted along the dock, and across it.
    let at = |along: f32, across: f32| if vertical { Vector2 { x: across, y: along } } else { Vector2 { x: along, y: across } };
    let swing = |from: (f32, f32), to: (f32, f32)| {
        let mid = (from.0 + to.0) / 2.0;
        let pull = (to.0 - from.0) * 0.06;
        (0..=STEPS).map(move |i| {
            let t = i as f32 / STEPS as f32;
            let u = 1.0 - t;
            let mix = |a: f32, b: f32, c: f32, d: f32| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
            at(mix(from.0, mid + pull, mid - pull, to.0), mix(from.1, from.1, to.1, to.1))
        })
    };
    let (end, start, near, far, (from, across)) = if vertical {
        (g.apps.y + g.apps.h, now.y, b.x, b.x + b.w, (g.bridge.h, g.apps.x))
    } else {
        (g.apps.x + g.apps.w, now.x, b.y, b.y + b.h, (g.bridge.w, g.apps.y))
    };
    let run = SWING.min((from / 2.0).max(0.0));
    let mut out = Vec::with_capacity(first.len() + 4 * (STEPS + 1));
    // The corner radii of the lenses next to the bridge: near side, far side.
    let (a, z) = if vertical { (k[0], k[1]) } else { (k[0], k[2]) };
    if vertical {
        // Down the right side, round the other one's end, and back up.
        out.extend_from_slice(&first[..2 * n]);
        out.extend(swing((end - z, across + thick), (end + run, far)));
        out.extend(swing((start - run, far), (start + z, across + thick)));
        out.extend_from_slice(&second[2 * n..]);
        out.extend(swing((start + a, across), (start - run, near)));
        out.extend(swing((end + run, near), (end - a, across)));
    } else {
        out.extend_from_slice(&first[..n]);
        out.extend(swing((end - a, across), (end + run, near)));
        out.extend(swing((start - run, near), (start + a, across)));
        out.extend_from_slice(&second[n..3 * n]);
        out.extend(swing((start + z, across + thick), (start - run, far)));
        out.extend(swing((end + run, far), (end - z, across + thick)));
        out.extend_from_slice(&first[3 * n..]);
    }
    out
}

/// The side of `cell` where the brow runs, `h` thick and `len` long there.
pub fn on_brow(cell: RectF, side: Side, len: f32, h: f32) -> RectF {
    match side {
        Side::Bottom | Side::Top => RectF { x: cell.x + (cell.w - len) / 2.0, y: cell.y, w: len, h },
        Side::Left => RectF { x: cell.x + cell.w - h, y: cell.y + (cell.h - len) / 2.0, w: h, h: len },
        Side::Right => RectF { x: cell.x, y: cell.y + (cell.h - len) / 2.0, w: h, h: len },
    }
}

/// How long and thick the mark over the app in front is, and one window's.
pub const CURRENT: (f32, f32) = (24.0, 3.0);
pub const RUNNING: f32 = 2.0;
/// From the glass's edge to the marks: they lie whole on the glass.
const INSIDE: f32 = 3.0;

/// The same mark a little further in from the edge the brow is on.
pub fn inside(r: RectF, side: Side) -> RectF {
    match side {
        Side::Bottom | Side::Top => RectF { y: r.y + INSIDE, ..r },
        Side::Left => RectF { x: r.x - INSIDE, ..r },
        Side::Right => RectF { x: r.x + INSIDE, ..r },
    }
}

/// The short marks over a running app with so many windows: up to three.
pub fn window_marks(cell: RectF, side: Side, windows: usize) -> Vec<RectF> {
    const GAP: f32 = 3.0;
    let n = windows.clamp(1, 3);
    let len = [8.0, 6.0, 4.0][n - 1];
    let whole = n as f32 * len + (n - 1) as f32 * GAP;
    let all = inside(on_brow(cell, side, whole, RUNNING), side);
    (0..n)
        .map(|i| {
            let by = i as f32 * (len + GAP);
            if side.is_vertical() { RectF { y: all.y + by, h: len, ..all } } else { RectF { x: all.x + by, w: len, ..all } }
        })
        .collect()
}

/// Where a part of the dock is on its way to: from the middle of the edge.
#[derive(Clone, Copy, Debug)]
struct Moving {
    at: Spring,
    len: Spring,
    /// How much it is there: comes from 0 as it appears.
    here: Spring,
    seen: bool,
}

/// `here` counts to this, so its spring rests in time.
const WHOLE: f32 = 100.0;

/// Everything on the dock on its way to its place.
#[derive(Default)]
pub struct Flow {
    parts: HashMap<String, Moving>,
}

impl Flow {
    /// Forgets everything: what is drawn next is where it belongs at once.
    pub fn clear(&mut self) {
        self.parts.clear();
    }

    /// `key` belongs at `at`, `len` long. New things come in at their place;
    /// with `still` everything is there at once.
    fn send(&mut self, key: &str, at: f32, len: f32, still: bool) {
        let fresh = Moving { at: Spring::still(at), len: Spring::still(len), here: Spring::still(if still { WHOLE } else { 0.0 }), seen: true };
        let m = self.parts.entry(key.to_string()).or_insert(fresh);
        m.seen = true;
        if still {
            m.at.jump(at);
            m.len.jump(len);
            m.here.jump(WHOLE);
        } else {
            m.at.send(at);
            m.len.send(len);
            m.here.send(WHOLE);
        }
    }

    /// Where it is now, and how much of it is there (0 to 1).
    fn now(&self, key: &str) -> Option<(f32, f32, f32)> {
        self.parts.get(key).map(|m| (m.at.at, m.len.at, (m.here.at / WHOLE).clamp(0.0, 1.0)))
    }

    /// The next frame; whether anything still moves.
    pub fn step(&mut self, dt: f32, pace: f32) -> bool {
        let mut moves = false;
        for m in self.parts.values_mut() {
            moves |= m.at.step(dt, pace) | m.len.step(dt, pace) | m.here.step(dt, pace);
        }
        moves
    }

    pub fn moving(&self) -> bool {
        self.parts.values().any(|m| m.at.moving() || m.len.moving() || m.here.moving())
    }

    /// Sends everything to where `parts` and `g` have it. `mid` is the dock's
    /// middle in the same coordinates; `apps` names the apps' cells.
    pub fn aim(&mut self, parts: &mut DockParts, g: &mut Glass, apps: &[String], front: Option<RectF>, mid: f32, vertical: bool, still: bool) {
        self.parts.values_mut().for_each(|m| m.seen = false);
        // The first time there is nowhere to come from.
        let still = still || self.parts.is_empty();
        for_each(parts, g, apps, |key, r| {
            let (at, len) = along(r, vertical);
            self.send(key, at - mid, len, still);
        });
        if let Some(r) = front {
            let (at, len) = along(&r, vertical);
            self.send(BROW, at - mid, len, still);
        } else if let Some(m) = self.parts.get_mut(BROW) {
            // It goes where it is, and is ready to come back from there.
            m.seen = true;
            if still { m.here.jump(0.0) } else { m.here.send(0.0) }
        }
        self.parts.retain(|_, m| m.seen);
    }

    /// Puts everything where it is just now.
    pub fn place(&self, parts: &mut DockParts, g: &mut Glass, apps: &[String], mid: f32, vertical: bool) {
        for_each(parts, g, apps, |key, r| {
            if let Some((at, len, _)) = self.now(key) {
                if vertical { (r.y, r.h) = (at + mid, len) } else { (r.x, r.w) = (at + mid, len) }
            }
        });
        // The bridge always reaches from one lens to the other.
        if let Some(now) = g.now {
            if vertical { (g.bridge.y, g.bridge.h) = (g.apps.y + g.apps.h, now.y - g.apps.y - g.apps.h) } else { (g.bridge.x, g.bridge.w) = (g.apps.x + g.apps.w, now.x - g.apps.x - g.apps.w) }
        }
    }

    /// How much of app `key` is there.
    pub fn here(&self, key: &str) -> f32 {
        self.now(key).map_or(1.0, |n| n.2)
    }

    /// The bright brow: its cell, and how much of it is there.
    pub fn brow(&self, like: RectF, mid: f32, vertical: bool) -> Option<(RectF, f32)> {
        let (at, len, here) = self.now(BROW)?;
        let r = if vertical { RectF { y: at + mid, h: len, ..like } } else { RectF { x: at + mid, w: len, ..like } };
        (here > 0.01).then_some((r, here))
    }
}

const BROW: &str = "brow";

fn along(r: &RectF, vertical: bool) -> (f32, f32) {
    if vertical { (r.y, r.h) } else { (r.x, r.w) }
}

/// Every part with its name.
fn for_each(p: &mut DockParts, g: &mut Glass, apps: &[String], mut f: impl FnMut(&str, &mut RectF)) {
    f("lens", &mut g.apps);
    f("bridge", &mut g.bridge);
    if let Some(r) = &mut g.now {
        f("now", r);
    }
    f("start", &mut p.start);
    for (r, key) in p.tasks.iter_mut().zip(apps) {
        f(key, r);
    }
    for (i, r) in p.tray.iter_mut().enumerate() {
        f(&format!("tray {i}"), r);
    }
    let one = [
        ("search", &mut p.search), ("more", &mut p.more), ("chevron", &mut p.chevron), ("mic", &mut p.mic), ("lang", &mut p.lang),
        ("net", &mut p.net), ("load", &mut p.load), ("devices", &mut p.devices), ("sound", &mut p.sound), ("quick", &mut p.quick), ("battery", &mut p.battery), ("clock", &mut p.clock), ("desktop", &mut p.desktop),
    ];
    for (key, r) in one {
        if let Some(r) = r {
            f(key, r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(tasks: usize) -> Contents {
        Contents { tasks, tray: 2, chevron: true, net: true, sound: true, battery: true, clock: true, ..Default::default() }
    }

    const W: Words = Words { low: false, clock: 5 };

    fn lay(c: Contents, max: f32) -> (DockParts, Glass) {
        layout(48.0, max, false, c, W, BUTTON)
    }

    #[test]
    fn the_apps_are_left_of_the_bridge_and_the_rest_right_of_it() {
        let (p, g) = lay(all(5), 1500.0);
        let now = g.now.unwrap();
        assert_eq!((g.apps.x, g.bridge.x, now.x), (0.0, g.apps.w, g.apps.w + g.bridge.w));
        assert_eq!(p.start, g.bridge);
        assert!(p.tasks.iter().all(|r| r.x >= PAD && r.x + r.w <= g.apps.w - PAD));
        for r in [p.chevron, p.net, p.sound, p.battery, p.clock].into_iter().flatten().chain(p.tray.iter().copied()) {
            assert!(r.x >= now.x + PAD - 0.01 && r.x + r.w <= now.x + now.w - PAD + 0.01);
        }
        assert_eq!(p.len, now.x + now.w);
    }

    #[test]
    fn nothing_is_ever_cut_off() {
        for tasks in 0..70 {
            for max in [700.0, 1200.0, 1920.0] {
                let (p, _) = lay(all(tasks), max);
                assert!(p.len <= max + 0.01, "{tasks} apps in {max}: {}", p.len);
                assert_eq!(p.more.is_some(), p.tasks.len() < tasks, "{tasks} in {max}");
            }
        }
    }

    #[test]
    fn full_it_first_stands_closer_and_only_then_hides_some() {
        let widths = |tasks| {
            let p = lay(all(tasks), 900.0).0;
            (p.tasks[0].w, p.more.is_some())
        };
        assert_eq!(widths(5), (BUTTON, false));
        let (first, _) = (1..60).map(|t| (t, widths(t))).find(|(_, (w, _))| *w < BUTTON).unwrap();
        let (hides, _) = (1..60).map(|t| (t, widths(t))).find(|(_, (_, more))| *more).unwrap();
        assert!(first < hides, "{first} {hides}");
    }

    #[test]
    fn with_nothing_to_show_there_is_one_lens() {
        let (p, g) = lay(Contents { tasks: 3, no_start: true, ..Default::default() }, 1000.0);
        assert_eq!((g.now, g.bridge.w), (None, 0.0));
        assert_eq!(p.len, g.apps.w);
        let (_, g) = lay(Contents::default(), 1000.0);
        assert!(g.apps.w >= 48.0, "still a lens with no app");
    }

    #[test]
    fn the_outline_stays_inside_the_dock_on_every_edge_and_keeps_its_count() {
        let mut count = None;
        for side in [Side::Bottom, Side::Top, Side::Left, Side::Right] {
            let v = side.is_vertical();
            let (p, g) = layout(48.0, 1500.0, v, all(4), W, BUTTON);
            let pts = outline(&g, side);
            let (w, h) = if v { (48.0, p.len) } else { (p.len, 48.0) };
            assert!(pts.iter().all(|q| q.x >= -0.01 && q.x <= w + 0.01 && q.y >= -0.01 && q.y <= h + 0.01), "{side:?}");
            // No step between two points is longer than a straight side.
            assert_eq!(*count.get_or_insert(pts.len()), pts.len());
            // It goes round once: the area is that of the lenses and the bridge.
            let area: f32 = (0..pts.len()).map(|i| (pts[i], pts[(i + 1) % pts.len()])).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f32>() / 2.0;
            let (b, now) = (bridge_seen(g.bridge, side), g.now.unwrap());
            let full = 48.0 * if v { g.apps.h + now.h } else { g.apps.w + now.w } + b.w * b.h;
            assert!(area > full * 0.9 && area < full * 1.02, "{side:?}: {area} of {full}");
        }
    }

    #[test]
    fn an_app_with_windows_has_that_many_marks_up_to_three() {
        let cell = RectF { x: 100.0, y: 0.0, w: 42.0, h: 48.0 };
        for (windows, marks) in [(1, 1), (2, 2), (3, 3), (9, 3)] {
            let m = window_marks(cell, Side::Bottom, windows);
            assert_eq!(m.len(), marks);
            let (first, last) = (m[0], m[marks - 1]);
            assert!((first.x - 100.0 - (142.0 - last.x - last.w)).abs() < 0.01, "in the middle");
            assert!(first.y >= 2.0 && first.y + first.h < 10.0, "whole on the glass, clear of the icon");
        }
    }

    #[test]
    fn a_new_app_makes_the_others_glide_and_nothing_jumps() {
        let mut flow = Flow::default();
        let names = |n: usize| (0..n).map(|i| format!("app {i}")).collect::<Vec<_>>();
        let mut go = |n: usize| {
            let (mut p, mut g) = lay(all(n), 1500.0);
            let mid = p.len / 2.0;
            let front = Some(p.tasks[n - 1]);
            flow.aim(&mut p, &mut g, &names(n), front, mid, false, false);
            flow.place(&mut p, &mut g, &names(n), mid, false);
            (p.tasks[0].x - mid, g.apps.w, flow.moving(), flow.here(&format!("app {}", n - 1)))
        };
        let before = go(3);
        assert_eq!((before.2, before.3), (false, 1.0), "at first it is simply there");
        let after = go(4);
        assert!((after.0 - before.0).abs() < 0.01 && (after.1 - before.1).abs() < 0.01, "from where it was: {before:?} {after:?}");
        assert!(after.2 && after.3 == 0.0, "the new one comes in");
        let mut frames = 0;
        while flow.step(1.0 / 60.0, 1.0) {
            frames += 1;
        }
        assert!((10..=30).contains(&frames), "{frames}");
        assert_eq!(flow.here("app 3"), 1.0);
    }
}
