//! The Wallpapers tab: the sections' chips, and two rows of pictures that
//! scroll sideways.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::sources::{Picture, SECTIONS, Section};
use crate::i18n::tr;
use super::{News, Pick, choose, daily, look, screen_size};
use crate::calendar::dates::Day;
use crate::config::{Rgba, Theme};
use crate::events::AppEvent;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::render::image::upload_pbgra;
use crate::settings::edit::save_key;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

/// The sections' column, at the left of the pictures.
const SIDE_W: f32 = 112.0;
const SECTION_H: f32 = 30.0;
const ACROSS: usize = 2;
const GAP: f32 = 8.0;
const ROWS: usize = 2;
const RADIUS: f32 = 8.0;
/// The ring around the one on the desktop.
const WHEEL_STEP: f32 = 90.0;
const SWITCH: (f32, f32) = (30.0, 17.0);
/// The chips: height, space beside their words, and between them.
/// The list is looked up again after this long, and sooner after a failure.
const FRESH_MS: u64 = 2 * 60 * 60_000;
const RETRY_MS: u64 = 20_000;

const GLYPH_CHECK: char = '\u{E73E}';
const GLYPH_EMPTY: char = '\u{E91B}';
const EMPTY: Rgba = Rgba(0x22, 0x22, 0x26, 0xFF);
const SHADE: Rgba = Rgba(0x00, 0x00, 0x00, 0x8C);
const TROUBLE: Rgba = Rgba(0x14, 0x14, 0x16, 0xEE);
const WHITE: Rgba = Rgba(0xFF, 0xFF, 0xFF, 0xFF);

#[derive(Clone, Debug, PartialEq)]
pub enum WallAction {
    Section(Section),
    Choose(Pick),
    ToggleDaily,
    Retry,
}

/// What the tab knows of one section.
#[derive(Default)]
struct Shelf {
    pictures: Vec<Picture>,
    looking: bool,
    /// When (and on which day) it was last looked up, and whether that worked.
    looked: Option<(u64, i64, bool)>,
    scroll: f32,
}

/// One change at a time; of the clicks made meanwhile the last one counts.
#[derive(Default)]
struct Changes {
    /// Being put up now.
    running: Option<Pick>,
    next: Option<Pick>,
}

impl Changes {
    /// The picture to start with now, if none is being put up.
    fn click(&mut self, pick: &Pick) -> Option<Pick> {
        if self.running.is_none() {
            self.running = Some(pick.clone());
            return self.running.clone();
        }
        self.next = (self.running.as_ref() != Some(pick)).then(|| pick.clone());
        None
    }

    /// The running one is done; the one to go on with.
    fn done(&mut self) -> Option<Pick> {
        self.running = self.next.take();
        self.running.clone()
    }

    /// The card to mark: the one that will be on the desktop in the end.
    fn marked(&self) -> Option<&Pick> {
        self.next.as_ref().or(self.running.as_ref())
    }
}

#[derive(Default)]
pub struct WallPanel {
    shelves: HashMap<Section, Shelf>,
    /// The section on view.
    section: Section,
    /// Chosen by a click, so opening the tab keeps to it.
    section_picked: bool,
    thumbs: HashMap<Pick, ID2D1Bitmap1>,
    current: Option<Pick>,
    changes: Changes,
    trouble: Option<String>,
    /// The picture of the day: when it was last seen to, and for what.
    daily_at: Option<(u64, i64, Section)>,
    daily_running: bool,
    /// The section a new picture comes from every day, if that is on.
    daily: Option<Section>,
    size: (u32, u32),
    /// One for each time it opens, so the reading for an earlier one stops.
    open: Arc<AtomicBool>,
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn stale(last: Option<(u64, i64, bool)>, now: u64, today: i64) -> bool {
    last.is_none_or(|(at, day, ok)| day != today || now.saturating_sub(at) >= if ok { FRESH_MS } else { RETRY_MS })
}

fn daily_due(last: Option<(u64, i64, Section)>, now: u64, today: i64, section: Section) -> bool {
    last.is_none_or(|(at, day, s)| day != today || s != section || now.saturating_sub(at) >= FRESH_MS)
}

/// The cards in order: today's picture, the user's own beside it, the rest.
fn cards(pictures: &[Picture]) -> Vec<Pick> {
    let mut out: Vec<Pick> = pictures.iter().map(|p| Pick::Picture(p.id.clone())).collect();
    out.insert(out.len().min(1), Pick::Yours);
    out
}

/// Where card `i` goes: across a line, then on to the next.
fn card_rect(i: usize, area: RectF, scroll: f32) -> RectF {
    let w = (area.w - GAP * (ACROSS - 1) as f32) / ACROSS as f32;
    let h = (w * 9.0 / 16.0).round();
    let (col, row) = ((i % ACROSS) as f32, (i / ACROSS) as f32);
    RectF { x: area.x + col * (w + GAP), y: area.y + row * (h + GAP) - scroll, w, h }
}

fn max_scroll(n: usize, area: RectF) -> f32 {
    if n == 0 {
        return 0.0;
    }
    let last = card_rect(n - 1, area, 0.0);
    (last.y + last.h - area.y - area.h).max(0.0)
}

/// The part of `r` inside `view`.
fn visible(r: RectF, view: RectF) -> Option<RectF> {
    let (y, low) = (r.y.max(view.y), (r.y + r.h).min(view.y + view.h));
    (low - y > 1.0).then_some(RectF { y, h: low - y, ..r })
}

impl WallPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn shelf(&mut self) -> &mut Shelf {
        self.shelves.entry(self.section).or_default()
    }

    /// The sections one under the other, the chosen one's switch at the foot.
    fn draw_side(&self, p: &mut Painter, r: RectF, theme: &Theme, hits: &mut Vec<HitRegion>) {
        let light = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
        let foot = RectF { y: r.y + r.h - SECTION_H, h: SECTION_H, ..r };
        let h = ((foot.y - 6.0 - r.y) / SECTIONS.len() as f32).min(SECTION_H);
        for (i, (section, _, name)) in SECTIONS.iter().enumerate() {
            let row = RectF { y: r.y + i as f32 * h, h, ..r };
            let here = *section == self.section;
            if here {
                p.round_rect(row, RADIUS, light(0x14));
                p.block(RectF { w: 3.0, ..row }, theme.accent);
            }
            p.light_as(row, RADIUS);
            let st = TextStyle { size: 12.5, weight: if here { 700 } else { 400 }, color: if here { theme.text } else { theme.subtext }, ..TextStyle::default() };
            p.text(tr(name), RectF { x: row.x + 12.0, w: row.w - 24.0, ..row }, &st);
            if self.daily == Some(*section) {
                p.block(RectF { x: row.x + row.w - 10.0, y: row.y + h / 2.0 - 2.0, w: 4.0, h: 4.0 }, theme.accent);
            }
            hits.push(HitRegion { rect: row, action: Action::Wall(WallAction::Section(*section)), drag: false });
        }
        let on = self.daily == Some(self.section);
        p.block(RectF { y: foot.y - 3.0, h: 1.0, ..foot }, light(0x28));
        let (sw, sh) = SWITCH;
        let track = RectF { x: foot.x + foot.w - sw - 4.0, y: foot.y + (foot.h - sh) / 2.0, w: sw, h: sh };
        p.round_rect(track, 6.0, if on { Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x50) } else { light(0x20) });
        let half = RectF { x: if on { track.x + sw / 2.0 } else { track.x }, w: sw / 2.0, ..track };
        p.round_rect(half, 6.0, if on { theme.accent } else { theme.subtext });
        let label = TextStyle { size: 12.5, weight: 600, color: if on { theme.text } else { theme.subtext }, ..TextStyle::default() };
        p.text(tr("Daily"), RectF { x: foot.x + 12.0, w: track.x - foot.x - 16.0, ..foot }, &label);
        hits.push(HitRegion { rect: foot, action: Action::Wall(WallAction::ToggleDaily), drag: false });
    }

    /// What went wrong, over the cards' lower edge.
    fn draw_trouble(&self, p: &mut Painter, r: RectF, words: &str) {
        // Made in English on a worker thread: shown in the current language.
        let words = tr(words);
        let st = TextStyle { size: 12.0, weight: 600, color: WHITE, align: Align::Center, ..TextStyle::default() };
        let w = (p.text_width(words, &st).ceil() + 28.0).min(r.w);
        let pill = RectF { x: r.x + (r.w - w) / 2.0, y: r.y + r.h - 34.0, w, h: 26.0 };
        p.round_rect(pill, 8.0, TROUBLE);
        p.text(words, pill, &st);
    }

    fn draw_card(&self, p: &mut Painter, r: RectF, pick: &Pick, todays: bool, theme: &Theme) {
        let on = self.current.as_ref() == Some(pick);
        match self.thumbs.get(pick) {
            Some(b) => p.image(b, r, RADIUS),
            None => {
                p.card(r);
                p.icon(GLYPH_EMPTY, r, 16.0, theme.subtext);
            }
        }
        let name = match pick {
            Pick::Yours => Some(tr("Yours")),
            Pick::Picture(_) if todays => Some(tr("Today's")),
            Pick::Picture(_) => None,
        };
        let small = TextStyle { size: 10.5, weight: 600, color: WHITE, align: Align::Center, ..TextStyle::default() };
        if let Some(name) = name {
            let w = p.text_width(name, &small).ceil() + 14.0;
            let tag = RectF { x: r.x, y: r.y + r.h - 20.0, w, h: 20.0 };
            p.block(tag, SHADE);
            p.text(name, tag, &small);
        }
        if on {
            // The one on the desktop wears the brow.
            p.block(RectF { h: 5.0, ..r }, theme.accent);
            let c = RectF { x: r.x + r.w - 26.0, w: 26.0, h: 22.0, ..r };
            p.block(c, theme.accent);
            p.icon(GLYPH_CHECK, c, 11.0, Rgba(0x1E, 0x13, 0x0C, 0xFF));
        }
        if self.changes.marked() == Some(pick) {
            p.round_rect(r, RADIUS, SHADE);
            p.text(tr("Changing…"), r, &TextStyle { size: 12.0, ..small });
        }
    }

    /// Nothing to show but the user's own wallpaper.
    fn draw_empty(&self, p: &mut Painter, r: RectF, theme: &Theme, hits: &mut Vec<HitRegion>) {
        let mid = r.y + r.h / 2.0;
        let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        if self.shelves.get(&self.section).is_none_or(|s| s.looking) {
            p.text(tr("Getting today's pictures…"), RectF { y: mid - 10.0, h: 20.0, ..r }, &st);
            return;
        }
        let label = tr("Try again");
        let bst = TextStyle { weight: 600, color: theme.text, ..st };
        let bw = (p.text_width(label, &bst).ceil() + 28.0).max(100.0);
        let b = RectF { x: r.x + r.w / 2.0 - bw / 2.0, y: mid - 15.0, w: bw, h: 30.0 };
        p.card(b);
        p.text(label, b, &bst);
        hits.push(HitRegion { rect: b, action: Action::Wall(WallAction::Retry), drag: false });
    }

    fn look(&mut self, ctx: &Ctx) {
        let today = Day::today().number();
        let shelf = self.shelf();
        let refresh = !shelf.looking && stale(shelf.looked, now_ms(), today);
        shelf.looking |= refresh;
        look(ctx.tx.clone(), self.section, refresh, self.open.clone());
    }

    fn see_to_daily(&mut self, ctx: &Ctx) {
        let Some(section) = ctx.cfg.wallpapers.section() else { return };
        self.start_daily(ctx, section);
    }

    fn start_daily(&mut self, ctx: &Ctx, section: Section) {
        let today = Day::today().number();
        if self.daily_running || !daily_due(self.daily_at, now_ms(), today, section) {
            return;
        }
        self.daily_running = true;
        self.daily_at = Some((now_ms(), today, section));
        daily(ctx.tx.clone(), section, screen_size());
    }

    /// The switch: this section gives a new picture every day, or none does.
    fn toggle_daily(&mut self, ctx: &Ctx) {
        let on = self.daily != Some(self.section);
        let saved = save_key("wallpapers", "from", &format!("\"{}\"", self.section.name()))
            .and_then(|_| save_key("wallpapers", "daily", if on { "true" } else { "false" }));
        match saved {
            Ok(c) => {
                self.daily = c.wallpapers.section();
                if let Some(s) = self.daily {
                    self.daily_at = None;
                    self.start_daily(ctx, s);
                }
            }
            Err(e) => self.trouble = Some(e.to_string()),
        }
    }

    fn news(&mut self, n: &News, ctx: &Ctx) {
        match n {
            News::Pictures(s, p) => self.shelves.entry(*s).or_default().pictures = p.clone(),
            News::Current(c) => self.current = Some(c.clone()),
            News::Thumb(..) if !self.open.load(Ordering::Relaxed) => {}
            News::Thumb(pick, b) => match upload_pbgra(ctx.dev, b.w, b.h, &b.px) {
                Ok(bmp) => {
                    self.thumbs.insert(pick.clone(), bmp);
                }
                Err(e) => log::debug(&format!("wallpaper card failed: {e}")),
            },
            News::Looked(s, r) => {
                let shelf = self.shelves.entry(*s).or_default();
                shelf.looking = false;
                shelf.looked = Some((now_ms(), Day::today().number(), r.is_ok()));
                if *s == self.section {
                    self.trouble = r.clone().err();
                }
            }
            News::Changed(r) => {
                self.trouble = r.clone().err();
                if let Some(next) = self.changes.done() {
                    choose(ctx.tx.clone(), next, self.size);
                }
            }
            News::Daily(r) => {
                self.daily_running = false;
                if let Err(e) = r {
                    // Looked for again with the next tick.
                    self.daily_at = None;
                    self.trouble = Some(e.clone());
                }
            }
        }
    }
}

impl Panel for WallPanel {
    fn id(&self) -> PanelId {
        PanelId::Wallpapers
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.open = Arc::new(AtomicBool::new(true));
        self.daily = ctx.cfg.wallpapers.section();
        if !self.section_picked {
            self.section = ctx.cfg.wallpapers.from;
        }
        self.size = screen_size();
        self.trouble = None;
        self.shelf().scroll = 0.0;
        self.look(ctx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        // The pictures are read again when next opened.
        self.open.store(false, Ordering::Relaxed);
        self.thumbs = HashMap::new();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        self.draw_side(p, RectF { w: SIDE_W, ..area }, &theme, hits);
        let strip = RectF { x: area.x + SIDE_W + 12.0, w: area.w - SIDE_W - 12.0, ..area };
        let shelf = self.shelf();
        if shelf.pictures.is_empty() {
            self.draw_empty(p, strip, &theme, hits);
            if let Some(t) = &self.trouble {
                self.draw_trouble(p, strip, t);
            }
            return;
        }
        let cards = cards(&shelf.pictures);
        shelf.scroll = shelf.scroll.clamp(0.0, max_scroll(cards.len(), strip));
        crate::ui::scroll::report(strip, shelf.scroll, strip.h + max_scroll(cards.len(), strip), false, WHEEL_STEP);
        let scroll = shelf.scroll;
        p.push_clip(strip);
        for (i, pick) in cards.iter().enumerate() {
            let r = card_rect(i, strip, scroll);
            if let Some(seen) = visible(r, strip) {
                self.draw_card(p, r, pick, i == 0, &theme);
                hits.push(HitRegion { rect: seen, action: Action::Wall(WallAction::Choose(pick.clone())), drag: false });
            }
        }
        p.pop_clip();
        if let Some(t) = &self.trouble {
            self.draw_trouble(p, strip, t);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Wall(a) = a else { return false };
        match a {
            WallAction::Section(s) => {
                if *s == self.section {
                    return false;
                }
                self.section = *s;
                self.section_picked = true;
                self.trouble = None;
                self.shelf().scroll = 0.0;
                self.look(ctx);
            }
            WallAction::Choose(pick) => {
                if self.changes.running.is_none() && self.current.as_ref() == Some(pick) {
                    return false;
                }
                self.trouble = None;
                if let Some(now) = self.changes.click(pick) {
                    choose(ctx.tx.clone(), now, self.size);
                }
            }
            WallAction::ToggleDaily => self.toggle_daily(ctx),
            WallAction::Retry => {
                self.shelf().looked = None;
                self.trouble = None;
                self.look(ctx);
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Wallpaper(n) => {
                self.news(n, ctx);
                true
            }
            AppEvent::DailyWallpaper => {
                self.see_to_daily(ctx);
                false
            }
            _ => false,
        }
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, v: f32) {
        self.shelf().scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.shelf().scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: RectF = RectF { x: 10.0, y: 40.0, w: 500.0, h: 168.0 };

    fn pics(n: usize) -> Vec<Picture> {
        (0..n).map(|i| Picture { id: format!("p{i}"), title: String::new() }).collect()
    }

    #[test]
    fn your_own_wallpaper_sits_beside_the_newest() {
        let c = cards(&pics(3));
        assert_eq!((&c[0], &c[1], c.len()), (&Pick::Picture("p0".into()), &Pick::Yours, 4));
        assert_eq!(cards(&[]), [Pick::Yours]);
        let (a, b) = (card_rect(0, AREA, 0.0), card_rect(1, AREA, 0.0));
        assert!(a.y == b.y && b.x == a.x + a.w + GAP && b.x + b.w <= AREA.x + AREA.w + 0.01);
    }

    #[test]
    fn scrolling_ends_with_the_last_card_in_full_view() {
        let end = max_scroll(16, AREA);
        let last = card_rect(15, AREA, end);
        assert!((last.y + last.h - AREA.y - AREA.h).abs() < 0.01);
        assert_eq!((max_scroll(2, AREA), max_scroll(0, AREA)), (0.0, 0.0));
    }

    #[test]
    fn of_quick_clicks_the_last_one_wins() {
        let (a, b, c) = (Pick::Picture("a".into()), Pick::Picture("b".into()), Pick::Yours);
        let mut ch = Changes::default();
        assert_eq!(ch.click(&a), Some(a.clone()));
        assert_eq!((ch.click(&b), ch.click(&c)), (None, None));
        assert_eq!(ch.marked(), Some(&c));
        assert_eq!((ch.done(), ch.done()), (Some(c), None));
        // Back to the one being put up: nothing more to do after it.
        ch.click(&a);
        ch.click(&b);
        ch.click(&a);
        assert_eq!((ch.marked().cloned(), ch.done()), (Some(a), None));
    }

    #[test]
    fn half_hidden_cards_take_clicks_only_where_they_show() {
        let r = RectF { x: 10.0, y: 0.0, w: 100.0, h: 80.0 };
        assert_eq!(visible(r, AREA), Some(RectF { y: 40.0, h: 40.0, ..r }));
        assert_eq!(visible(RectF { y: 600.0, ..r }, AREA), None);
    }

    #[test]
    fn a_list_is_looked_up_again_in_time_and_on_a_new_day() {
        assert!(stale(None, 0, 7));
        assert!(!stale(Some((0, 7, true)), FRESH_MS - 1, 7) && stale(Some((0, 7, true)), FRESH_MS, 7));
        assert!(!stale(Some((0, 7, false)), RETRY_MS - 1, 7) && stale(Some((0, 7, false)), RETRY_MS, 7));
        assert!(stale(Some((0, 7, true)), 1, 8));
    }

    #[test]
    fn the_daily_picture_is_due_once_a_day_and_when_its_section_changes() {
        let last = Some((0, 7, Section::Calm));
        assert!(daily_due(None, 0, 7, Section::Calm) && !daily_due(last, 1, 7, Section::Calm));
        assert!(daily_due(last, 1, 8, Section::Calm) && daily_due(last, 1, 7, Section::Space));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_wallpapers() {
        use crate::ui::painter::shot;
        let mut w = WallPanel::new();
        w.shelf().pictures = pics(9);
        w.daily = Some(w.section);
        w.current = Some(Pick::Picture("p0".into()));
        shot::tab(PanelId::Wallpapers, |p, area, hits| {
            for (i, pick) in cards(&pics(9)).into_iter().enumerate() {
                let look = shot::landscape(p, 320, 180, i);
                w.thumbs.insert(pick, look);
            }
            w.draw(p, area, hits);
        });
    }

    #[test]
    fn the_sections_stay_clear_of_the_switch_at_any_height() {
        // The lowest island in Settings, the usual one, a tall one.
        for h in [228.0, 268.0, 408.0] {
            let mut hits = Vec::new();
            crate::ui::painter::shot::take(&format!("wall-side-{h}"), 112, h as u32, |p| {
                let theme = p.theme.clone();
                WallPanel::new().draw_side(p, RectF { x: 0.0, y: 0.0, w: SIDE_W, h }, &theme, &mut hits);
            });
            let daily = hits.iter().find(|h| h.action == Action::Wall(WallAction::ToggleDaily)).unwrap().rect;
            let sections: Vec<RectF> = hits.iter().filter(|h| matches!(h.action, Action::Wall(WallAction::Section(_)))).map(|h| h.rect).collect();
            assert_eq!(sections.len(), SECTIONS.len());
            assert!(sections.iter().all(|r| r.h >= 20.0 && r.y + r.h <= daily.y) && daily.y + daily.h <= h, "{h}");
        }
    }
}
