//! Whether the island should be hidden, slim or normal, and hover dwell.
//! Pure logic; the Win32 side lives in `app.rs`.

use crate::config::{Dodge, Idle, IslandCfg, OpenOn};
use crate::layout::{RectI, SizeClass};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Presence {
    /// Not shown at all (fullscreen app, with `hide_in_fullscreen`).
    Hidden,
    /// A fullscreen app is open, but `fullscreen_clock` keeps the clock pill visible.
    FullscreenClock,
    /// A thin line at the top edge: always, or while a window is open or a
    /// maximized one is under the island (`Dodge`).
    Slim,
    Normal,
}

impl Presence {
    /// Whether fullscreen suppression is active: no popups, hover-expand or
    /// volume-key capture (both `Hidden` and clock-only `FullscreenClock`).
    pub fn blocks_island(self) -> bool {
        matches!(self, Presence::Hidden | Presence::FullscreenClock)
    }
}

/// Decides how the island shows given what is on its monitor; `open`: any
/// window at all.
pub fn presence(fullscreen: bool, maximized: bool, open: bool, cfg: &IslandCfg) -> Presence {
    if fullscreen {
        if cfg.fullscreen_clock {
            return Presence::FullscreenClock;
        }
        if cfg.hide_in_fullscreen {
            return Presence::Hidden;
        }
    }
    match cfg.dodge {
        Dodge::Always => Presence::Slim,
        Dodge::Windows if fullscreen || maximized || open => Presence::Slim,
        Dodge::Slim if fullscreen || maximized => Presence::Slim,
        _ => Presence::Normal,
    }
}

/// The size the island takes while closed; `live` is whether something
/// (music) is going on, and `music_line` keeps the thin line through it.
pub fn rest_size(presence: Presence, live: bool, idle: Idle, music_line: bool, music_title: bool) -> SizeClass {
    if presence == Presence::FullscreenClock {
        return SizeClass::Idle;
    }
    match (presence, live, idle) {
        (Presence::Slim, _, _) | (_, false, Idle::Line | Idle::Hidden) => SizeClass::Slim,
        (_, true, _) if music_line => SizeClass::Slim,
        (_, true, _) if music_title => SizeClass::Music,
        (_, false, Idle::Logo | Idle::Clock | Idle::Both) => SizeClass::Idle,
        _ => SizeClass::Collapsed,
    }
}

/// Whether the island in `size` is not drawn at all: nothing is going on
/// (`live`) and that should show nothing. Its window stays where the thin
/// line is, so pointing there opens it.
pub fn unseen(size: SizeClass, live: bool, island: &IslandCfg) -> bool {
    // Asked to slide away to a line, it leaves that line.
    size == SizeClass::Slim && !live && island.idle == Idle::Hidden && !matches!(island.dodge, Dodge::Always | Dodge::Windows)
}

pub fn opens_on_hover(open_on: OpenOn) -> bool {
    open_on == OpenOn::Hover
}

/// An invisible island must never take a click meant for the window below.
pub fn closed_click_through(open_on: OpenOn, has_popup: bool, idle_hidden: bool) -> bool {
    idle_hidden || (!has_popup && opens_on_hover(open_on))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToggleDecision {
    Expand,
    Collapse,
    Ignore,
}

pub fn toggle_action(is_open: bool, paused: bool) -> ToggleDecision {
    if paused {
        ToggleDecision::Ignore
    } else if is_open {
        ToggleDecision::Collapse
    } else {
        ToggleDecision::Expand
    }
}

/// Tracks how long the pointer has rested on the closed island.
#[derive(Default)]
pub struct HoverDwell {
    since: Option<u64>,
    fired: bool,
    /// Set after the island closes: the pointer must leave before it can
    /// open again (otherwise a pointer resting on the closed island would
    /// reopen it straight away, over and over).
    blocked: bool,
}

impl HoverDwell {
    /// Feed the pointer state at `now_ms`; returns true once per stay, when
    /// the pointer has been inside for at least `delay_ms` and isn't
    /// `passing` through (see `Course`).
    pub fn update(&mut self, inside: bool, passing: bool, now_ms: u64, delay_ms: u32) -> bool {
        if !inside {
            *self = Self::default();
            return false;
        }
        if self.blocked {
            return false;
        }
        let since = *self.since.get_or_insert(now_ms);
        if !self.fired && !passing && now_ms - since >= delay_ms as u64 {
            self.fired = true;
            return true;
        }
        false
    }

    /// Whether the pointer rests on the island and it may still open.
    pub fn counting(&self) -> bool {
        self.since.is_some() && !self.fired && !self.blocked
    }

    pub fn block_until_leave(&mut self) {
        self.blocked = true;
    }
}

/// Faster along the top edge than this (DIP a ms), and the pointer is on its
/// way to a tab or a window's buttons, not to the island.
const PASSING: f32 = 0.45;
/// This near the closed island (DIP) a moving pointer may be coming to it.
const NEAR_DIP: f32 = 320.0;
/// So many looks without a move, and it rests: no need to look closely.
const RESTS: u32 = 12;
/// How often the pointer is looked at (ms): while it moves near the island
/// or is on it, and otherwise.
pub const LOOK_NEAR_MS: u32 = 15;
pub const LOOK_FAR_MS: u32 = 100;

/// Where the pointer is going, from looking at it now and then.
#[derive(Default)]
pub struct Course {
    /// Where it was, and when (microseconds).
    last: Option<((i32, i32), u64)>,
    /// DIP a ms, sideways and down.
    speed: (f32, f32),
    still: u32,
}

impl Course {
    pub fn look(&mut self, at: (i32, i32), now_us: u64, scale: f32) {
        if let Some((was, t)) = self.last {
            let ms = (now_us.saturating_sub(t) as f32 / 1000.0).max(1.0);
            let way = |a: i32, b: i32| (a - b) as f32 / scale / ms;
            self.speed = (way(at.0, was.0), way(at.1, was.1));
            self.still = if at == was { self.still.saturating_add(1) } else { 0 };
        }
        self.last = Some((at, now_us));
    }

    /// It runs along the top edge, and not up to it.
    pub fn passing(&self) -> bool {
        let (x, y) = self.speed;
        x.abs() > PASSING && x.abs() > 2.0 * -y
    }

    /// How soon to look again with the island closed at `island`. `on`: it is
    /// on it, and may still open it.
    pub fn next_look(&self, island: RectI, on: bool, scale: f32) -> u32 {
        let near = self.last.is_some_and(|(at, _)| distance(island, at) < (NEAR_DIP * scale) as i32) && self.still < RESTS;
        if on || near { LOOK_NEAR_MS } else { LOOK_FAR_MS }
    }
}

/// How far `p` is from `r` (0: on it).
fn distance(r: RectI, p: (i32, i32)) -> i32 {
    let out = |v: i32, from: i32, to: i32| (from - v).max(v - to).max(0);
    out(p.0, r.left, r.right).max(out(p.1, r.top, r.bottom))
}

/// How long it stays open after the pointer left the button that opened it.
const LEFT_BUTTON_MS: u64 = 1_000;
/// The pointer moves towards the island: it is waited for this much longer.
const COMING_MS: u64 = 500;
/// Opened by a key or a drop: it stays this long for the pointer to come.
const NO_BUTTON_MS: u64 = 5_000;

/// Keeps the island open while the pointer isn't on it yet: it was opened
/// from somewhere else.
#[derive(Clone, Copy, Debug)]
pub struct Hold {
    /// The button clicked (screen px); empty for a key.
    button: RectI,
    until: u64,
    /// How far the pointer was from the island.
    far: Option<i32>,
}

impl Hold {
    pub fn by_button(button: RectI, now: u64) -> Hold {
        Hold { button, until: now + LEFT_BUTTON_MS, far: None }
    }

    pub fn by_key(now: u64) -> Hold {
        Hold { button: RectI::default(), until: now + NO_BUTTON_MS, far: None }
    }

    /// While a menu of ours is open.
    pub fn while_asked() -> Hold {
        Hold { button: RectI::default(), until: u64::MAX, far: None }
    }

    /// Whether it holds with the pointer at `p` and the island at `island`.
    pub fn holds(&mut self, p: (i32, i32), island: RectI, now: u64) -> bool {
        let far = distance(island, p);
        if self.on_button(p) {
            self.until = self.until.max(now + LEFT_BUTTON_MS);
        } else if self.far.is_some_and(|was| far < was) {
            self.until = self.until.max(now + COMING_MS);
        }
        self.far = Some(far);
        now < self.until
    }

    pub fn on_button(&self, p: (i32, i32)) -> bool {
        self.button.contains(p.0, p.1)
    }
}

/// The area that counts as "on the island" while it is open: the island with
/// a little room round it, so that a slip doesn't close it, up to the
/// monitor's top edge (where the slim line and the screen edge are).
pub fn hover_zone(window: RectI, monitor_top: i32, room: i32) -> RectI {
    RectI { left: window.left - room, top: monitor_top.min(window.top), right: window.right + room, bottom: window.bottom + room }
}

/// The area that counts as "on" the closed island. At the screen's top edge
/// that is the island, and the gap above a floating one: the edge stops the
/// pointer there. Below a bar
/// (`area_top` lower than `monitor_top`) nothing stops it there, and the slim
/// line is a few px tall, so the strip runs from the bar's edge (`clear` px
/// up) to at least `catch` px below the island's top.
pub fn catch_zone(island: RectI, area_top: i32, monitor_top: i32, clear: i32, catch: i32) -> RectI {
    if area_top <= monitor_top {
        return RectI { top: monitor_top.min(island.top), ..island };
    }
    RectI { top: area_top - clear, bottom: island.bottom.max(area_top + catch), ..island }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_a_bar_the_closed_island_catches_the_pointer_in_a_taller_strip() {
        let line = RectI { left: 900, top: 53, right: 1020, bottom: 57 };
        let edge = RectI { top: 0, bottom: 4, ..line };
        // At the screen's top edge the edge stops the pointer: the island as it is.
        assert_eq!(catch_zone(edge, 0, 0, 5, 35), edge);
        // The gap above the Dynamic Island is part of it.
        let pill = RectI { left: 800, top: 10, right: 1100, bottom: 62 };
        assert_eq!(catch_zone(pill, 0, 0, 5, 35), RectI { top: 0, ..pill });
        // Below a bar: from the bar's edge down to `catch` below it.
        assert_eq!(catch_zone(line, 53, 0, 5, 35), RectI { top: 48, bottom: 88, ..line });
        // An island taller than that keeps its own height.
        let tall = RectI { bottom: 120, ..line };
        assert_eq!(catch_zone(tall, 53, 0, 5, 35), RectI { top: 48, ..tall });
    }

    fn cfg(hide: bool, dodge: Dodge) -> IslandCfg {
        IslandCfg { hide_in_fullscreen: hide, dodge, ..IslandCfg::default() }
    }

    #[test]
    fn fullscreen_hides_when_enabled() {
        assert_eq!(presence(true, false, false, &cfg(true, Dodge::Slim)), Presence::Hidden);
    }

    #[test]
    fn fullscreen_clock_keeps_the_clock_pill_even_when_hidden_in_fullscreen() {
        let c = IslandCfg { hide_in_fullscreen: true, fullscreen_clock: true, dodge: Dodge::Slim, ..IslandCfg::default() };
        assert_eq!(presence(true, false, false, &c), Presence::FullscreenClock);
        assert_eq!(rest_size(Presence::FullscreenClock, true, Idle::Hidden, true, true), SizeClass::Idle);
        assert!(Presence::FullscreenClock.blocks_island());
        assert!(Presence::Hidden.blocks_island());
        assert!(!Presence::Slim.blocks_island());
        assert!(!Presence::Normal.blocks_island());
    }

    #[test]
    fn fullscreen_without_hide_falls_back_to_dodge() {
        assert_eq!(presence(true, false, false, &cfg(false, Dodge::Slim)), Presence::Slim);
        assert_eq!(presence(true, false, false, &cfg(false, Dodge::Off)), Presence::Normal);
    }

    #[test]
    fn with_nothing_going_on_the_empty_pill_goes() {
        assert_eq!(rest_size(Presence::Normal, false, Idle::Clock, false, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Logo, false, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Line, false, false), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Pill, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, false, false), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Slim, true, Idle::Clock, false, false), SizeClass::Slim);
    }

    #[test]
    fn hidden_leaves_nothing_on_the_screen_while_nothing_plays() {
        let island = |idle, dodge| IslandCfg { idle, dodge, ..IslandCfg::default() };
        let hidden = island(Idle::Hidden, Dodge::Slim);
        let seen = |presence, live, music_line| !unseen(rest_size(presence, live, Idle::Hidden, music_line, false), live, &hidden);
        assert!(!seen(Presence::Normal, false, false));
        assert!(!seen(Presence::Slim, false, false), "over a maximised window too");
        // With music on it shows as its other settings say: the pill, or the line.
        assert!(seen(Presence::Normal, true, false));
        assert!(seen(Presence::Slim, true, false), "the thin line over a maximised window");
        assert!(seen(Presence::Normal, true, true), "the thin line while music plays");
        // Open and popups are always drawn, and the plain thin line too.
        assert!(!unseen(SizeClass::Expanded, false, &hidden) && !unseen(SizeClass::Popup, false, &hidden));
        assert!(!unseen(SizeClass::Slim, false, &island(Idle::Line, Dodge::Slim)));
        // Sliding away leaves its line, whatever it would show otherwise.
        assert!(!unseen(SizeClass::Slim, false, &island(Idle::Hidden, Dodge::Always)));
    }

    #[test]
    fn music_can_keep_the_thin_line() {
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, true, false), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, true, false), SizeClass::Slim);
        // Without music the idle choice still decides.
        assert_eq!(rest_size(Presence::Normal, false, Idle::Clock, true, false), SizeClass::Idle);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Line, false, false), SizeClass::Collapsed);
    }

    #[test]
    fn music_can_show_its_title_on_a_wider_closed_island() {
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, false, true), SizeClass::Music);
        assert_eq!(rest_size(Presence::Normal, true, Idle::Pill, false, true), SizeClass::Music);
        // The thin line, asked for, still wins; and without music nothing changes.
        assert_eq!(rest_size(Presence::Normal, true, Idle::Clock, true, true), SizeClass::Slim);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Pill, false, true), SizeClass::Collapsed);
        assert_eq!(rest_size(Presence::Slim, true, Idle::Clock, false, true), SizeClass::Slim);
    }

    #[test]
    fn maximized_goes_slim_unless_dodge_off() {
        assert_eq!(presence(false, true, false, &cfg(true, Dodge::Slim)), Presence::Slim);
        assert_eq!(presence(false, true, false, &cfg(true, Dodge::Off)), Presence::Normal);
        assert_eq!(presence(false, false, false, &cfg(true, Dodge::Slim)), Presence::Normal);
    }

    #[test]
    fn it_slides_away_everywhere_also_while_music_plays() {
        for (fullscreen, maximized) in [(false, false), (false, true), (true, false)] {
            let p = presence(fullscreen, maximized, false, &cfg(false, Dodge::Always));
            assert_eq!(p, Presence::Slim);
            for live in [false, true] {
                assert_eq!(rest_size(p, live, Idle::Logo, false, true), SizeClass::Slim);
            }
        }
        // Games and videos still get the whole screen.
        assert_eq!(presence(true, false, false, &cfg(true, Dodge::Always)), Presence::Hidden);
    }

    #[test]
    fn the_desktop_shows_all_of_it_and_any_window_only_the_line() {
        let c = cfg(true, Dodge::Windows);
        assert_eq!(presence(false, false, false, &c), Presence::Normal);
        assert_eq!(rest_size(Presence::Normal, false, Idle::Logo, false, false), SizeClass::Idle);
        assert_eq!(presence(false, false, true, &c), Presence::Slim);
        assert_eq!(presence(false, true, true, &c), Presence::Slim);
        assert_eq!(presence(true, true, true, &c), Presence::Hidden);
        // A window that isn't maximised is nothing to the other choices.
        assert_eq!(presence(false, false, true, &cfg(true, Dodge::Slim)), Presence::Normal);
        assert_eq!(presence(false, false, true, &cfg(true, Dodge::Off)), Presence::Normal);
    }

    const LINE: RectI = RectI { left: 900, top: 0, right: 1020, bottom: 6 };

    /// When it opens (ms) for a pointer that goes `path(ms)`, looked at as
    /// the app does; `None` if never within a second.
    fn opens_at(path: impl Fn(u64) -> (i32, i32), phase: u64) -> Option<u64> {
        let (mut d, mut c) = (HoverDwell::default(), Course::default());
        let mut t = phase;
        while t < 1_000 {
            let p = path(t);
            c.look(p, t * 1000, 1.0);
            if d.update(LINE.contains(p.0, p.1), c.passing(), t, 60) {
                return Some(t);
            }
            t += u64::from(c.next_look(LINE, d.counting(), 1.0));
        }
        None
    }

    #[test]
    fn it_begins_to_open_within_a_tenth_of_a_second_of_the_pointer_arriving() {
        // From the middle of the screen up to the line in 200 ms, whenever
        // the first look falls.
        let up = |t: u64| (960, 400 - (t.min(200) * 2) as i32);
        for phase in 0..100 {
            let at = opens_at(up, phase).expect("it opens");
            // On the line from 197 ms on.
            assert!((197..=297).contains(&at), "looks from {phase}: {at}");
        }
    }

    #[test]
    fn a_pointer_that_runs_along_the_top_edge_does_not_open_it() {
        // To the window's buttons and back, quick and not so quick.
        for speed in [1, 2, 4] {
            for phase in 0..100 {
                assert_eq!(opens_at(|t| (600 + (t * speed) as i32, 0), phase), None);
                assert_eq!(opens_at(|t| (1500 - (t * speed) as i32, 0), phase), None);
            }
        }
        // One that stops there wants it.
        assert!(opens_at(|t| ((600 + t as i32).min(960), 0), 0).is_some_and(|at| (360..470).contains(&at)));
    }

    #[test]
    fn a_pointer_that_is_far_away_or_rests_is_looked_at_seldom() {
        let mut c = Course::default();
        c.look((100, 900), 0, 1.0);
        c.look((140, 900), 100_000, 1.0);
        assert_eq!(c.next_look(LINE, false, 1.0), LOOK_FAR_MS, "far");
        c.look((960, 200), 200_000, 1.0);
        assert_eq!(c.next_look(LINE, false, 1.0), LOOK_NEAR_MS, "coming");
        for k in 0..RESTS as u64 {
            c.look((960, 200), 215_000 + k * 15_000, 1.0);
        }
        assert_eq!(c.next_look(LINE, false, 1.0), LOOK_FAR_MS, "near, but at rest");
        assert_eq!(c.next_look(LINE, true, 1.0), LOOK_NEAR_MS, "on it");
    }

    #[test]
    fn it_stays_for_a_pointer_on_its_button_or_on_the_way() {
        let open = RectI { left: 600, top: 0, right: 1300, bottom: 300 };
        let button = RectI { left: 1500, top: 1000, right: 1540, bottom: 1040 };
        let mut h = Hold::by_button(button, 0);
        assert!((0..60).all(|s| h.holds((1520, 1020), open, s * 1000)), "a minute on the button");
        // Left, and going nowhere: about a second.
        assert!(h.holds((1700, 1020), open, 59_500));
        assert!(!h.holds((1700, 1020), open, 60_100));
        // Slowly on the way there: never closed under way.
        let mut h = Hold::by_button(button, 0);
        assert!(h.holds((1520, 1020), open, 0));
        assert!((1..=70).all(|k| h.holds((1520 - 3 * k, 1020 - 10 * k), open, k as u64 * 60)), "4 s on the way");
        // By a key: as long as before.
        let mut h = Hold::by_key(0);
        assert!(h.holds((50, 900), open, 4_900) && !h.holds((50, 900), open, 5_000));
    }

    #[test]
    fn a_slip_off_the_open_island_does_not_close_it() {
        let z = hover_zone(RectI { left: 600, top: 0, right: 1300, bottom: 300 }, 0, 12);
        assert!(z.contains(590, 100) && z.contains(1000, 310) && !z.contains(1000, 320) && !z.contains(580, 100));
    }

    #[test]
    fn a_click_on_what_is_below_the_line_keeps_it_closed() {
        let mut d = HoverDwell::default();
        assert!(!d.update(true, false, 0, 350));
        assert!(d.counting());
        d.block_until_leave();
        assert!(!d.counting() && !d.update(true, false, 2000, 350));
        assert!(!d.update(false, false, 2100, 350) && !d.update(true, false, 2200, 350));
        assert!(d.update(true, false, 2550, 350), "pointed at again");
    }

    #[test]
    fn pointing_at_the_island_only_opens_it_in_hover_mode() {
        assert!(opens_on_hover(OpenOn::Hover));
        assert!(!opens_on_hover(OpenOn::Click));
    }

    #[test]
    fn only_a_visible_click_target_takes_clicks() {
        for (mode, popup, through) in [
            (OpenOn::Hover, false, true),
            (OpenOn::Hover, true, false),
            (OpenOn::Click, false, false),
            (OpenOn::Click, true, false),
        ] {
            assert_eq!(closed_click_through(mode, popup, false), through);
            assert!(closed_click_through(mode, popup, true), "hidden or paused");
        }
    }

    #[test]
    fn the_key_opens_or_closes_the_island_unless_paused() {
        assert_eq!(toggle_action(false, false), ToggleDecision::Expand);
        assert_eq!(toggle_action(true, false), ToggleDecision::Collapse);
        assert_eq!(toggle_action(false, true), ToggleDecision::Ignore);
        assert_eq!(toggle_action(true, true), ToggleDecision::Ignore);
    }

    #[test]
    fn dwell_fires_once_after_delay_and_resets_on_leave() {
        let mut d = HoverDwell::default();
        assert!(!d.update(true, false, 1000, 250));
        assert!(!d.update(true, false, 1200, 250));
        assert!(d.update(true, false, 1250, 250));
        assert!(!d.update(true, false, 1400, 250), "fires once per stay");
        assert!(!d.update(false, false, 1500, 250));
        assert!(!d.update(true, false, 1600, 250));
        assert!(d.update(true, false, 1850, 250));
    }

    #[test]
    fn blocked_dwell_needs_a_leave_before_firing_again() {
        let mut d = HoverDwell::default();
        d.block_until_leave();
        assert!(!d.update(true, false, 0, 0));
        assert!(!d.update(true, false, 1000, 250), "still blocked while the pointer never left");
        assert!(!d.update(false, false, 1100, 250));
        assert!(!d.update(true, false, 1200, 250));
        assert!(d.update(true, false, 1450, 250));
    }

    #[test]
    fn hover_zone_reaches_the_monitor_top() {
        let w = RectI { left: 600, top: 10, right: 1300, bottom: 335 };
        let z = hover_zone(w, 0, 0);
        assert_eq!(z, RectI { left: 600, top: 0, right: 1300, bottom: 335 });
        assert!(z.contains(900, 3), "pointer on the slim line counts as inside the open island");
    }

    #[test]
    fn zero_delay_fires_immediately() {
        let mut d = HoverDwell::default();
        assert!(d.update(true, false, 5, 0));
    }
}
