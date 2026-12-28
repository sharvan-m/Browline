//! What comes out of the dock's right lens: the quick settings (a click on
//! the sound, the network or the battery, or Win+A) and a small month (a
//! click on the time). A thin link joins it to the dock it came from. Only
//! one is ever open: both are the dock's flyout.

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, VK_LWIN};
use windows::Win32::UI::WindowsAndMessaging::{WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL};

use super::bar::BarHit;
use super::buttons::{OpenFlyout, now_ms};
use super::flyout::{self, Flyout, FlyoutKind};
use super::geometry::Side;
use super::{Host, point, track_leave};
use crate::calendar::dates::{Day, Month, week_start};
use crate::config::{BarShape, BatteryOpens, Rgba, Theme};
use crate::controls::panel::ControlsPanel;
use crate::controls::system::send_keys;
use crate::events::{AppEvent, WM_APP_FRAME};
use crate::i18n::tr;
use crate::layout::{RectF, RectI};
use crate::log;
use crate::music::MusicAction;
use crate::panels::Live;
use crate::ui::hit::{Action, HitRegion, drag_action, hit_test};
use crate::ui::lens;
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::tabs::towards_more;


#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NowKind {
    Quick,
    Month,
}

const PAD: f32 = 16.0;
const QUICK_W: f32 = 372.0;
const SONG_H: f32 = 48.0;
const MONTH_W: f32 = 296.0;
const HEAD_H: f32 = 32.0;
const NAMES_H: f32 = 24.0;
const WEEK_H: f32 = 32.0;
const FOOT_H: f32 = 32.0;
const GAP: f32 = 12.0;
/// Half of the link's narrowest part, and how far it widens at the panel.
const LINK: f32 = 18.0;
const LINK_SWING: f32 = 16.0;

const GLYPH_PREV: char = '\u{E892}';
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_BACK: char = '\u{E76B}';
const GLYPH_ON: char = '\u{E76C}';
const GLYPH_BELL: char = '\u{EA8F}';
const GLYPH_NOTE: char = '\u{E8D6}';

/// The song the panel shows.
#[derive(Clone)]
pub struct Song {
    pub art: Option<ID2D1Bitmap1>,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum MonthHit {
    Move(i32),
    Today,
    Notifications,
}

/// What the open panel holds.
pub struct Now {
    controls: ControlsPanel,
    with_song: bool,
    hits: Vec<HitRegion>,
    dragging: Option<(RectF, Action)>,
    month: Month,
    today: Day,
    month_hits: Vec<(RectF, MonthHit)>,
}

/// The panel of ours a click on `h` opens, if clicks open ours.
pub(super) fn kind_of(h: BarHit, opens: BatteryOpens) -> Option<NowKind> {
    match h {
        _ if opens != BatteryOpens::Panel => None,
        h if opens_quick(h) => Some(NowKind::Quick),
        BarHit::Clock => Some(NowKind::Month),
        _ => None,
    }
}

/// The parts of the dock whose click is for quick settings, whoever's.
pub(super) fn opens_quick(h: BarHit) -> bool {
    matches!(h, BarHit::Battery | BarHit::Devices | BarHit::Quick | BarHit::Sound | BarHit::Net)
}

pub fn size(kind: NowKind, song: bool) -> (f32, f32) {
    match kind {
        NowKind::Quick => (QUICK_W, 2.0 * PAD + ControlsPanel::TALL + if song { SONG_H + GAP } else { 0.0 }),
        NowKind::Month => (MONTH_W, 2.0 * PAD + HEAD_H + NAMES_H + 6.0 * WEEK_H + GAP + FOOT_H),
    }
}

/// The panel's line, with the link to the dock at `x`: `r` is the panel,
/// the link goes from its edge towards the dock, `reach` long. In px.
pub fn outline(r: RectF, radius: f32, link: Option<(f32, f32)>, side: Side, s: f32) -> Vec<Vector2> {
    let mut v = lens::outline(r, radius);
    let Some((x, reach)) = link.filter(|_| !side.is_vertical()) else { return v };
    let n = v.len() / 4;
    let (half, swing) = (LINK * s, LINK_SWING * s);
    let corner = radius * lens::DROP + half + swing;
    let x = x.clamp(r.x + corner, (r.x + r.w - corner).max(r.x + corner));
    let (from, to) = if side == Side::Top { (r.y, r.y - reach) } else { (r.y + r.h, r.y + r.h + reach) };
    // Half of the link, from the panel's edge out to the dock.
    let arm = |dir: f32| {
        (0..=12).map(move |i| {
            let t = i as f32 / 12.0;
            let u = 1.0 - t;
            let across = u * u * u + 3.0 * u * u * t * 0.45;
            let down = 3.0 * u * t * t + t * t * t;
            Vector2 { x: x + dir * (half + swing * across), y: from + (to - from) * down }
        })
    };
    // Clockwise: along the top to the right, along the bottom to the left.
    let first = if side == Side::Top { -1.0 } else { 1.0 };
    let both: Vec<Vector2> = arm(first).chain(arm(-first).rev()).collect();
    let at = if side == Side::Top { n } else { 3 * n };
    v.splice(at..at, both);
    v
}

fn soft(t: &Theme, a: u8) -> Rgba {
    Rgba(t.text.0, t.text.1, t.text.2, a)
}

fn paint_song(p: &mut Painter, r: RectF, song: &Song, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let art = RectF { w: r.h, ..r };
    match &song.art {
        Some(b) => p.image(b, art, 12.0),
        None => {
            p.round_rect(art, 12.0, soft(&theme, 0x18));
            p.icon(GLYPH_NOTE, art, 18.0, theme.subtext);
        }
    }
    let mut x = r.x + r.w - 3.0 * 36.0;
    let words = RectF { x: art.x + art.w + 12.0, w: x - art.x - art.w - 20.0, ..r };
    p.text(&song.title, RectF { y: r.y + 4.0, h: 20.0, ..words }, &TextStyle { size: 13.0, weight: 600, color: theme.text, ellipsis: true, ..TextStyle::default() });
    p.text(&song.artist, RectF { y: r.y + 24.0, h: 18.0, ..words }, &TextStyle { size: 11.0, color: theme.subtext, ellipsis: true, ..TextStyle::default() });
    let play = if song.playing { GLYPH_PAUSE } else { GLYPH_PLAY };
    for (glyph, a) in [(GLYPH_PREV, MusicAction::Prev), (play, MusicAction::PlayPause), (GLYPH_NEXT, MusicAction::Next)] {
        let b = RectF { x, w: 36.0, ..r };
        p.icon(glyph, b, 16.0, theme.text);
        hits.push(HitRegion { rect: b, action: Action::Music(a), drag: false });
        x += 36.0;
    }
}

fn paint_month(p: &mut Painter, area: RectF, month: Month, today: Day, starts: u8, hits: &mut Vec<(RectF, MonthHit)>) {
    let theme = p.theme.clone();
    let head = RectF { h: HEAD_H, ..area };
    let title = TextStyle { size: 15.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let name = month.first().text("MMMM yyyy");
    let cw = area.w / 7.0;
    let inset = (cw - p.text_width("28", &title)) / 2.0;
    p.text(&name, RectF { x: head.x + inset, w: head.w - 3.0 * cw, ..head }, &title);
    if month != Month::of(today) {
        let w = (p.text_width(&name, &title) + inset).min(head.w - 2.0 * cw);
        hits.push((RectF { w, ..head }, MonthHit::Today));
    }
    for (k, glyph, by) in [(2.0, GLYPH_BACK, -1), (1.0, GLYPH_ON, 1)] {
        let b = RectF { x: head.x + head.w - k * cw, w: cw, ..head };
        p.icon(glyph, b, 12.0, theme.text);
        hits.push((b, MonthHit::Move(by)));
    }
    let days = month.grid(starts);
    let small = TextStyle { size: 11.0, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
    for (i, d) in days.iter().enumerate() {
        let x = area.x + (i % 7) as f32 * cw;
        if i < 7 {
            p.text(&d.text("ddd"), RectF { x, y: head.y + HEAD_H, w: cw, h: NAMES_H }, &small);
        }
        let cell = RectF { x, y: head.y + HEAD_H + NAMES_H + (i / 7) as f32 * WEEK_H, w: cw, h: WEEK_H };
        let now = *d == today;
        let color = if now || Month::of(*d) == month { theme.text } else { soft(&theme, 0x60) };
        p.text(&d.day.to_string(), cell, &TextStyle { size: 13.0, weight: if now { 600 } else { 400 }, color, align: Align::Center, ..TextStyle::default() });
        if now {
            // Today, as everything that is "this one", wears the brow.
            p.bar(RectF { x: cell.x + (cw - 18.0) / 2.0, y: cell.y + 2.0, w: 18.0, h: 3.0 }, theme.accent);
        }
    }
    let foot = RectF { y: area.y + area.h - FOOT_H, h: FOOT_H, ..area };
    let t = TextStyle { size: 13.0, color: theme.text, ..TextStyle::default() };
    p.icon(GLYPH_BELL, RectF { x: foot.x + inset, w: 16.0, ..foot }, 14.0, theme.subtext);
    p.text(tr("Notifications"), RectF { x: foot.x + inset + 26.0, w: foot.w - inset - 26.0, ..foot }, &t);
    hits.push((foot, MonthHit::Notifications));
}

impl Host {
    /// Whether the right lens opens Browline's own panels.
    pub(super) fn own_now(&self) -> bool {
        self.cfg.battery == BatteryOpens::Panel
    }

    /// Whether a click on this part of the dock is for them.
    pub(super) fn now_of(&self, h: BarHit) -> Option<NowKind> {
        kind_of(h, self.cfg.battery)
    }

    /// Win+A. Windows' own opens if ours can't.
    pub(super) fn on_win_a(&mut self) {
        let opened = self.main_bar().is_some_and(|i| self.toggle_now(i, NowKind::Quick, None));
        if !opened {
            super::numkeys::windows_win_a();
        }
    }

    /// Opens a panel out of dock `i`, or closes it; false when it failed.
    pub(super) fn toggle_now(&mut self, i: usize, kind: NowKind, part: Option<BarHit>) -> bool {
        let of = FlyoutKind::Now(kind);
        if self.flyout.as_ref().is_some_and(|f| f.flyout.kind == of && f.bar == i) {
            self.close_flyout();
            return true;
        }
        let last = self.last_close.as_ref().filter(|(_, b, _)| *b == i).map(|(k, _, t)| (k, *t));
        // The click that closed it, by taking its focus.
        if part.is_some() && !flyout::should_reopen(last, &of, now_ms()) {
            return true;
        }
        self.tip.hide();
        self.close_peek();
        // A tucked dock comes out with it.
        self.call_out(i);
        let bar = &self.bars[i];
        let seen = bar.seen();
        let part = part.and_then(|p| bar.part_on_screen(p));
        let end = RectI { left: seen.right - 1, ..seen };
        // Aligned with the lens, the link under what was clicked.
        let anchor = bar.right_lens().or(part).unwrap_or(end);
        let link = (self.cfg.shape == BarShape::Frame).then(|| part.unwrap_or(anchor)).map(|r| (r.left + r.right) / 2);
        let song = self.song.is_some();
        let made = Flyout::open_linked(&self.dev, &self.theme, of, anchor, &bar.monitor, self.side, size(kind, song), link);
        let f = match made {
            Ok(f) => f,
            Err(e) => {
                log::debug(&format!("taskbar panel failed: {e}"));
                return false;
            }
        };
        let today = Day::today();
        let mut controls = ControlsPanel::new();
        if kind == NowKind::Quick {
            controls.start(&self.tx);
        }
        self.now = Some(Now { controls, with_song: song, hits: Vec::new(), dragging: None, month: Month::of(today), today, month_hits: Vec::new() });
        let open = OpenFlyout::tray(f, i, anchor, Vec::new());
        self.replace_flyout(open);
        self.draw_now();
        if let Some(f) = &self.flyout {
            f.flyout.show();
        }
        true
    }

    fn now_kind(&self) -> Option<NowKind> {
        match self.flyout.as_ref()?.flyout.kind {
            FlyoutKind::Now(k) => Some(k),
            _ => None,
        }
    }

    pub(super) fn draw_now(&mut self) {
        let (Some(kind), Some(f), Some(now)) = (self.now_kind(), &mut self.flyout, &mut self.now) else { return };
        let (w, whole) = f.flyout.size;
        let h = if kind == NowKind::Quick { whole - ControlsPanel::TALL + now.controls.tall() } else { whole };
        f.flyout.fit(h);
        let area = RectF { x: PAD, y: PAD, w: w - 2.0 * PAD, h: h - 2.0 * PAD };
        now.hits.clear();
        now.month_hits.clear();
        let song = self.song.as_ref().filter(|_| now.with_song);
        let r = f.flyout.draw(&self.dev, &self.text, &self.theme, |p| match kind {
            NowKind::Quick => paint_quick(p, area, song, &mut now.controls, now.with_song, &mut now.hits),
            NowKind::Month => paint_month(p, area, now.month, now.today, week_start(), &mut now.month_hits),
        });
        if let Err(e) = r {
            log::debug(&format!("taskbar panel draw failed: {e}"));
        }
    }

    /// What plays now; a paused song stays until another takes its place.
    pub(super) fn on_song(&mut self, live: Option<Song>) {
        match (live, &mut self.song) {
            (Some(s), song) => *song = Some(s),
            (None, Some(s)) => s.playing = false,
            (None, None) => return,
        }
        self.draw_now();
    }

    /// News for the open quick settings.
    pub(super) fn on_controls(&mut self, e: &AppEvent) {
        if self.now_kind() == Some(NowKind::Quick)
            && let Some(n) = &mut self.now
            && n.controls.take(e)
        {
            self.draw_now();
        }
    }

    fn now_act(&mut self, a: &Action) {
        match a {
            Action::Music(m) => self.tx.send(AppEvent::MusicButton(m.clone())),
            Action::Ctl(c) => {
                if let Some(n) = &mut self.now
                    && n.controls.act_on(c)
                {
                    self.draw_now();
                }
            }
            _ => {}
        }
    }

    fn month_act(&mut self, h: MonthHit) {
        let Some(n) = &mut self.now else { return };
        match h {
            MonthHit::Move(by) => n.month = n.month.moved(by),
            MonthHit::Today => n.month = Month::of(n.today),
            MonthHit::Notifications => {
                self.close_flyout();
                return send_keys(&[VK_LWIN.0, u16::from(b'N')]);
            }
        }
        self.draw_now();
    }

    /// Messages of its window; None: the flyout's usual way.
    pub(super) fn on_now(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let kind = self.now_kind()?;
        let f = &mut self.flyout.as_mut()?.flyout;
        let n = self.now.as_mut()?;
        let (px, py) = point(lp);
        let (x, y) = f.to_dip(px, py);
        match msg {
            WM_APP_FRAME => f.on_frame(),
            // Beside the panel, where its window has nothing to show.
            WM_LBUTTONDOWN if !f.is_on(y) => self.close_flyout(),
            WM_LBUTTONDOWN => {
                if let Some(h) = hit_test(&n.hits, x, y).filter(|h| h.drag) {
                    n.dragging = Some((h.rect, h.action.clone()));
                    unsafe { SetCapture(hwnd) };
                    self.now_slide(x, false);
                }
            }
            WM_MOUSEMOVE if n.dragging.is_some() => self.now_slide(x, false),
            WM_MOUSEMOVE => {
                track_leave(hwnd, TME_LEAVE);
                let over = match kind {
                    NowKind::Quick => hit_test(&n.hits, x, y).filter(|h| !h.drag).map(|h| h.rect),
                    NowKind::Month => n.month_hits.iter().find(|(r, _)| r.contains(x, y)).map(|(r, _)| *r),
                };
                f.show_hover(over, &self.theme);
            }
            WM_MOUSELEAVE => f.show_hover(None, &self.theme),
            WM_LBUTTONUP if n.dragging.is_some() => {
                self.now_slide(x, true);
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            WM_CAPTURECHANGED => n.dragging = None,
            WM_LBUTTONUP => match kind {
                NowKind::Quick => {
                    if let Some(a) = hit_test(&n.hits, x, y).map(|h| h.action.clone()) {
                        self.now_act(&a);
                    }
                }
                NowKind::Month => {
                    if let Some(h) = n.month_hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| *h) {
                        self.month_act(h);
                    }
                }
            },
            WM_MOUSEWHEEL => {
                let by = i32::from((wp.0 >> 16) as u16 as i16);
                match kind {
                    NowKind::Quick => {
                        // The wheel tells where on the screen.
                        let mut at = POINT { x: px, y: py };
                        let _ = unsafe { ScreenToClient(hwnd, &mut at) };
                        let (x, y) = f.to_dip(at.x, at.y);
                        if n.controls.turn(x, y, towards_more(by)).unwrap_or_else(|| n.controls.wheel(by)) {
                            self.draw_now();
                        }
                    }
                    NowKind::Month => self.month_act(MonthHit::Move(-by.signum())),
                }
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn now_slide(&mut self, x: f32, done: bool) {
        let Some(n) = &mut self.now else { return };
        let Some((r, base)) = &n.dragging else { return };
        let a = drag_action(base, ((x - r.x) / r.w).clamp(0.0, 1.0), done);
        if done {
            n.dragging = None;
        }
        self.now_act(&a);
    }
}

fn paint_quick(p: &mut Painter, area: RectF, song: Option<&Song>, controls: &mut ControlsPanel, room: bool, hits: &mut Vec<HitRegion>) {
    let mut rest = area;
    if room {
        if let Some(s) = song {
            paint_song(p, RectF { h: SONG_H, ..area }, s, hits);
        }
        rest.y += SONG_H + GAP;
        rest.h -= SONG_H + GAP;
    }
    controls.draw_tall(p, rest, hits);
}

/// The song as the island tells it.
pub fn song_of(l: Live) -> Song {
    Song { art: l.art, title: l.title, artist: l.artist, playing: l.playing }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn the_link_is_as_long_as_it_should_and_inside_the_panel() {
        let r = RectF { x: 0.0, y: 0.0, w: 372.0, h: 400.0 };
        for x in [-50.0, 180.0, 372.0] {
            let v = outline(r, 20.0, Some((x, 8.0)), Side::Bottom, 1.0);
            let low = v.iter().fold(0.0f32, |m, p| m.max(p.y));
            assert!((low - 408.0).abs() < 0.01, "{low}");
            assert!(v.iter().all(|p| p.x >= -0.01 && p.x <= 372.01 && p.y >= -0.01));
        }
        let up = outline(RectF { y: 8.0, ..r }, 20.0, Some((180.0, 8.0)), Side::Top, 1.0);
        assert!(up.iter().fold(9.0f32, |m, p| m.min(p.y)).abs() < 0.01);
        // Beside a dock there is none.
        assert_eq!(outline(r, 20.0, Some((180.0, 8.0)), Side::Left, 1.0).len(), lens::outline(r, 20.0).len());
    }

    fn picture(name: &str, kind: NowKind, song: bool, light: bool, open: Option<crate::controls::panel::CtlAction>) {
        let theme = shot::theme();
        let (w, mut h) = size(kind, song);
        if let Some(a) = &open {
            let mut c = ControlsPanel::made_up();
            c.act_on(a);
            h += c.tall() - ControlsPanel::TALL;
        }
        let (m, gap) = (24.0, 8.0);
        shot::clear(name, (w + 2.0 * m) as u32, (h + 2.0 * m + 48.0) as u32, |p| {
            let back = if light { Rgba(0xC9, 0xD6, 0xE8, 0xFF) } else { Rgba(0x3C, 0x5A, 0x86, 0xFF) };
            p.block(RectF { x: 0.0, y: 0.0, w: w + 2.0 * m, h: h + 2.0 * m + 48.0 }, back);
            p.moved(RectF { x: 0.0, y: 0.0, w: w + m, h: h + m + 48.0 }, (m, m), 1.0, |p| {
                let r = RectF { x: 0.0, y: 0.0, w, h };
                let line = outline(r, 20.0, Some((w - 110.0, gap)), Side::Bottom, 1.0);
                p.shape(&line, None, theme.tint);
                p.shape(&line, Some(1.0), Rgba(255, 255, 255, 0x2A));
                p.lens(RectF { x: w - 260.0, y: h + gap, w: 260.0, h: 48.0 }, 14.0, theme.tint);
                let area = RectF { x: PAD, y: PAD, w: w - 2.0 * PAD, h: h - 2.0 * PAD };
                match kind {
                    NowKind::Month => paint_month(p, area, Month { year: 2026, month: 12 }, Day { year: 2026, month: 12, day: 28 }, week_start(), &mut Vec::new()),
                    NowKind::Quick => {
                        let mut c = ControlsPanel::made_up();
                        if let Some(a) = &open {
                            c.act_on(a);
                        }
                        let s = Song { art: None, title: "A quiet morning".into(), artist: "The Made-ups".into(), playing: true };
                        paint_quick(p, area, song.then_some(&s), &mut c, song, &mut Vec::new());
                    }
                }
            });
        });
    }

    #[test]
    fn an_open_list_makes_the_panel_lower_and_closing_it_high_again() {
        use crate::controls::panel::CtlAction;
        let mut c = ControlsPanel::made_up();
        assert_eq!(c.tall(), ControlsPanel::TALL);
        for a in [CtlAction::ShowApps, CtlAction::ShowOutputs] {
            c.act_on(&a);
            assert!(c.tall() > 90.0 && c.tall() < ControlsPanel::TALL * 0.7, "{}", c.tall());
            c.act_on(&a);
            assert_eq!(c.tall(), ControlsPanel::TALL);
        }
    }

    #[test]
    #[ignore = "a picture"]
    fn picture_now() {
        use crate::controls::panel::CtlAction;
        picture("now-a-quick", NowKind::Quick, true, false, None);
        picture("now-b-light", NowKind::Quick, false, true, None);
        picture("now-c-apps", NowKind::Quick, true, false, Some(CtlAction::ShowApps));
        picture("now-d-outputs", NowKind::Quick, true, false, Some(CtlAction::ShowOutputs));
        picture("now-e-month", NowKind::Month, false, false, None);
    }
}
