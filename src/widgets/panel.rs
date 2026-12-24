//! The Widgets tab: three tiles side by side.


use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION;

use super::drives::{self, Drive};
use super::sky::{self, Sky};
use super::timer::{self, State, Timer, left_text, now_ms};
use super::weather::{self, DAYS, Report, Trouble, degrees, degrees_unit};
use crate::config::{Rgba, TempUnit, Theme};
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::settings::edit::{save_key, toml_string};
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const GAP: f32 = 8.0;
/// The tab's width: half for the weather, about a third for
/// the drives, and the rest for the timer's compact list.
/// The weather's band across the top.
const WEATHER_H: f32 = 116.0;
const DRIVES_SHARE: f32 = 0.6;
const TIMER_HEAD: f32 = 24.0;
const MINUTE_GAP: f32 = 4.0;
const MINUTE_MAX_H: f32 = 52.0;
const TIMER_BUTTON: f32 = 32.0;
const BUTTON_ALPHA: u8 = 0x1C;
const PAD: f32 = 14.0;
const DRIVES_HEAD: f32 = 22.0;
const TICK_MS: u32 = 1000;
const FRESH_MS: u64 = 30 * 60_000;
/// After a failure, opening the tab again tries once more.
const RETRY_MS: u64 = 20_000;
/// The places to choose from: the words above them, and one's row.
const PLACES_HEAD: f32 = 24.0;
const PLACE_ROW: f32 = 26.0;
/// The countdown ring at most; a narrow tile gets a smaller one.
const MINUTES: [u32; 4] = [5, 15, 25, 60];

const GLYPH_EDIT: char = '\u{E70F}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_STOP: char = '\u{E711}';
const GLYPH_DONE: char = '\u{E73E}';

#[derive(Clone, Debug, PartialEq)]
pub enum WidgetAction {
    /// Type (another) place for the weather.
    EditPlace,
    /// The weather is for this one of the places found.
    ChoosePlace(usize),
    SwitchUnit,
    Start(u32),
    PauseOrGoOn,
    Stop,
    /// Show this drive in File Explorer.
    OpenDrive(char),
}

#[derive(Default)]
pub struct WidgetsPanel {
    /// The place from the settings, as typed.
    place: String,
    units: TempUnit,
    field: Field,
    editing: bool,
    /// The name being looked for, and the places that have it.
    finding: Option<String>,
    choices: Vec<String>,
    report: Option<Report>,
    trouble: Option<Trouble>,
    /// When the weather was last asked for, and whether an answer is due.
    asked: Option<u64>,
    waiting: bool,
    drives: Vec<Drive>,
    timer: Timer,
    popups: Vec<PopupKind>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

fn button(p: &mut Painter, r: RectF, a: WidgetAction, hits: &mut Vec<HitRegion>) {
    let c = faint(p.theme.text, BUTTON_ALPHA);
    p.round_rect(r, 8.0, c);
    hits.push(HitRegion { rect: r, action: Action::Widget(a), drag: false });
}

/// The weather across `area`, the drives and the timer side by side under it.
fn bands(area: RectF) -> (RectF, RectF, RectF) {
    let weather = RectF { h: WEATHER_H.min(area.h * 0.5), ..area };
    let y = weather.y + weather.h + GAP;
    let low = RectF { y, h: area.y + area.h - y, ..area };
    let w = (low.w - GAP) * DRIVES_SHARE;
    (weather, RectF { w, ..low }, RectF { x: low.x + w + GAP, w: low.w - w - GAP, ..low })
}

/// The timer's minutes side by side below its name.
fn minute_cells(inner: RectF) -> Vec<RectF> {
    let n = MINUTES.len() as f32;
    let w = (inner.w - (n - 1.0) * MINUTE_GAP) / n;
    let h = (inner.h - TIMER_HEAD).clamp(0.0, MINUTE_MAX_H);
    (0..MINUTES.len()).map(|i| RectF { x: inner.x + i as f32 * (w + MINUTE_GAP), y: inner.y + TIMER_HEAD, w, h }).collect()
}

/// The rows of the places to choose from: as many as fit in `inner`.
fn place_rows(n: usize, inner: RectF) -> Vec<RectF> {
    let fit = ((inner.h - PLACES_HEAD) / PLACE_ROW).floor().max(1.0) as usize;
    (0..n.min(fit)).map(|i| RectF { y: inner.y + PLACES_HEAD + i as f32 * PLACE_ROW, h: PLACE_ROW - MINUTE_GAP, ..inner }).collect()
}

/// Whether to ask for the weather again on opening the tab.
fn stale(asked: Option<u64>, failed: bool, now: u64) -> bool {
    let keep = if failed { RETRY_MS } else { FRESH_MS };
    asked.is_none_or(|t| now.saturating_sub(t) >= keep)
}

impl WidgetsPanel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Follows the settings; another place makes the old report worthless.
    fn follow(&mut self, ctx: &Ctx) {
        let w = &ctx.cfg.widgets;
        self.units = w.units;
        if self.place != w.place.trim() {
            self.place = w.place.trim().to_string();
            self.report = None;
            self.trouble = None;
            self.asked = None;
        }
    }

    fn ask(&mut self, ctx: &Ctx) {
        if self.place.is_empty() || !stale(self.asked, self.trouble.is_some(), now_ms()) {
            return;
        }
        self.asked = Some(now_ms());
        self.waiting = true;
        weather::fetch(self.place.clone(), ctx.tx.clone());
    }

    fn stop_editing(&mut self) {
        self.editing = false;
        self.finding = None;
        self.choices.clear();
        self.field.release();
    }

    fn draw_weather(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r);
        let inner = r.inset(PAD);
        if !self.choices.is_empty() {
            return self.draw_places(p, inner, &theme, hits);
        }
        match &self.report {
            Some(w) if !self.editing => self.draw_report(p, inner, w, &theme, hits),
            _ => self.draw_ask(p, inner, &theme, hits),
        }
    }

    fn draw_report(&self, p: &mut Painter, r: RectF, w: &Report, theme: &Theme, hits: &mut Vec<HitRegion>) {
        // Now, at the left: the sky, how warm, and in words.
        let left = RectF { w: (r.w * 0.56).floor(), ..r };
        let f = weather::fahrenheit(self.units, &w.country);
        sky::draw(p, RectF { w: 64.0, h: 64.0, y: r.y + (r.h - 64.0) / 2.0, ..left }, w.sky, w.is_day);
        let x = left.x + 78.0;
        let text = RectF { x, w: left.x + left.w - x, ..left };
        let big = style(38.0, 700, theme.text);
        let now = degrees_unit(w.now, f);
        let tw = p.text_width(&now, &big).ceil() + 2.0;
        let temp = RectF { y: r.y - 2.0, w: tw, h: 46.0, ..text };
        p.text(&now, temp, &big);
        hits.push(HitRegion { rect: temp, action: Action::Widget(WidgetAction::SwitchUnit), drag: false });
        let place = style(13.0, 700, theme.accent);
        let px = temp.x + tw + 10.0;
        let pw = (p.text_width(&w.place, &place).ceil() + 1.0).min(left.x + left.w - 26.0 - px);
        p.text(&w.place, RectF { x: px, y: r.y + 12.0, w: pw, h: 20.0 }, &place);
        let edit = RectF { x: px + pw + 2.0, y: r.y + 11.0, w: 22.0, h: 22.0 };
        p.icon(GLYPH_EDIT, edit, 11.0, theme.subtext);
        hits.push(HitRegion { rect: edit, action: Action::Widget(WidgetAction::EditPlace), drag: false });
        let words = trf("{}, feels like {}", &[&tr(w.words), &degrees(w.feels, f)]);
        p.text(&words, RectF { y: r.y + 48.0, h: 18.0, ..text }, &style(12.5, 400, theme.text));
        if let Some(today) = w.days.first() {
            p.text(&trf("Today {} to {}", &[&degrees(today.low, f), &degrees(today.high, f)]), RectF { y: r.y + 66.0, h: 18.0, ..text }, &style(12.0, 400, theme.subtext));
        }

        // The days after, behind a line.
        let x = left.x + left.w + 12.0;
        p.block(RectF { x: x - 7.0, w: 1.0, ..r }, faint(theme.text, 0x28));
        let cw = (r.x + r.w - x) / DAYS as f32;
        let small = TextStyle { align: Align::Center, ..style(12.0, 700, theme.subtext) };
        for (i, d) in w.days.iter().skip(1).take(DAYS).enumerate() {
            let c = RectF { x: x + i as f32 * cw, w: cw, ..r };
            p.text(&d.day.text("ddd"), RectF { h: 18.0, ..c }, &small);
            sky::draw(p, RectF { y: c.y + 23.0, h: 34.0, ..c }, d.sky, true);
            let span = format!("{} – {}", degrees(d.low, f), degrees(d.high, f));
            p.text(&span, RectF { y: c.y + c.h - 20.0, h: 18.0, ..c }, &TextStyle { color: theme.text, weight: 400, ..small });
        }
    }

    /// Several places have the name typed: which one.
    fn draw_places(&self, p: &mut Painter, r: RectF, theme: &Theme, hits: &mut Vec<HitRegion>) {
        p.text(tr("Which one?"), RectF { h: 18.0, ..r }, &style(12.5, 600, theme.text));
        for (i, (name, row)) in self.choices.iter().zip(place_rows(self.choices.len(), r)).enumerate() {
            button(p, row, WidgetAction::ChoosePlace(i), hits);
            p.text(name, RectF { x: row.x + 12.0, w: row.w - 24.0, ..row }, &style(11.5, 400, theme.text));
        }
    }

    /// No weather yet: ask for a place, or say what is going on.
    fn draw_ask(&self, p: &mut Painter, r: RectF, theme: &Theme, hits: &mut Vec<HitRegion>) {
        sky::draw(p, RectF { w: 64.0, h: 64.0, y: r.y + (r.h - 64.0) / 2.0, ..r }, Sky::Partly, true);
        let r = RectF { x: r.x + 84.0, w: r.w - 84.0, ..r };
        p.text(tr("Weather"), RectF { h: 22.0, ..r }, &style(16.0, 700, theme.text));
        let loading = (self.waiting || self.finding.is_some()) && !self.editing;
        let note = match self.trouble {
            _ if loading => tr("Looking outside…"),
            _ if self.editing => tr("Press Enter to save"),
            Some(Trouble::NoSuchPlace) => tr("No place by that name"),
            Some(Trouble::Offline) => tr("The weather service didn't answer"),
            None => tr("Type your town to see it here"),
        };
        p.text(note, RectF { y: r.y + 23.0, h: 18.0, ..r }, &style(12.0, 400, theme.subtext));
        if loading {
            return;
        }
        let f = RectF { y: r.y + r.h - 32.0, h: 32.0, ..r };
        p.field_line(f, self.field.active());
        let hint = if self.place.is_empty() { tr("Town or city") } else { self.place.as_str() };
        self.field.draw(p, RectF { x: f.x + 2.0, w: f.w - 4.0, ..f }, hint, 15.0);
        hits.push(HitRegion { rect: f, action: Action::Widget(WidgetAction::EditPlace), drag: false });
    }

    fn draw_drives(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r);
        let inner = r.inset(PAD);
        let head = RectF { h: 18.0, ..inner };
        let right = TextStyle { align: Align::Right, ..style(11.0, 400, theme.subtext) };
        p.text(tr("Drives"), head, &style(12.5, 600, theme.text));
        let inner = RectF { y: inner.y + DRIVES_HEAD, h: inner.h - DRIVES_HEAD, ..inner };
        let cells = drives::cells(self.drives.len(), inner);
        let left_out = self.drives.len() - cells.len();
        if left_out > 0 {
            p.text(&trf("+{} more", &[&left_out]), head, &right);
        }
        for (d, cell) in self.drives.iter().zip(&cells) {
            // One line: its letter, how full, what is free.
            let card = drives::card(*cell);
            p.light_as(card, 8.0);
            hits.push(HitRegion { rect: card, action: Action::Widget(WidgetAction::OpenDrive(d.letter)), drag: false });
            let wide = cell.w >= 180.0;
            p.text(&format!("{}:", d.letter), RectF { w: 22.0, ..card }, &style(13.0, 700, theme.accent));
            let free = if wide { trf("{} free", &[&d.free]) } else { d.free.clone() };
            let fw = p.text_width(&free, &right).ceil() + 1.0;
            p.text(&free, RectF { x: card.x + card.w - fw, w: fw, ..card }, &right);
            let bar = RectF { x: card.x + 24.0, y: card.y + card.h / 2.0 - 4.0, w: (card.w - fw - 34.0).max(0.0), h: 8.0 };
            p.block(bar, faint(theme.text, 0x18));
            p.block(RectF { w: bar.w * d.value.clamp(0.0, 1.0), ..bar }, theme.accent);
        }
    }

    fn draw_timer(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        if self.timer.state == State::Idle {
            return self.draw_minutes(p, r, hits);
        }
        let theme = p.theme.clone();
        p.card(r);
        let inner = r.inset(PAD);
        let now = now_ms();
        let done = self.timer.state == State::Done;
        // The buttons at the right, what is left beside them.
        let y = inner.y;
        let b = |n: f32| RectF { x: inner.x + inner.w - TIMER_BUTTON - n * (TIMER_BUTTON + 6.0), y, w: TIMER_BUTTON, h: TIMER_BUTTON };
        let text = RectF { w: b(if done { 0.0 } else { 1.0 }).x - 8.0 - inner.x, h: TIMER_BUTTON, ..inner };
        if done {
            p.text(tr("Time's up"), text, &style(18.0, 700, theme.accent));
            button(p, b(0.0), WidgetAction::Stop, hits);
            p.icon(GLYPH_DONE, b(0.0), 13.0, theme.text);
        } else {
            let left = self.timer.left(now).unwrap_or(0);
            let size = if left > 3_600_000 { 21.0 } else { 28.0 };
            p.text(&left_text(left), text, &style(size, 700, theme.text));
            let running = matches!(self.timer.state, State::Running { .. });
            button(p, b(1.0), WidgetAction::PauseOrGoOn, hits);
            p.icon(if running { GLYPH_PAUSE } else { GLYPH_PLAY }, b(1.0), 13.0, theme.text);
            button(p, b(0.0), WidgetAction::Stop, hits);
            p.icon(GLYPH_STOP, b(0.0), 12.0, theme.text);
        }
        let ruler = RectF { y: inner.y + TIMER_BUTTON + 12.0, h: 16.0, ..inner };
        p.slider(ruler, if done { 1.0 } else { self.timer.fraction(now) }, theme.accent);
    }

    /// No timer running: its name, and the minutes to start one, side by side.
    fn draw_minutes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r);
        let inner = r.inset(PAD);
        let mid = |size, weight, color| TextStyle { align: Align::Center, ..style(size, weight, color) };
        p.text(tr("Timer"), RectF { h: 18.0, ..inner }, &style(12.5, 600, theme.text));
        for (m, b) in MINUTES.into_iter().zip(minute_cells(inner)) {
            p.round_rect(b, 8.0, faint(theme.text, BUTTON_ALPHA));
            p.text(&m.to_string(), RectF { y: b.y + b.h / 2.0 - 18.0, h: 20.0, ..b }, &mid(17.0, 700, theme.text));
            p.text(tr("min"), RectF { y: b.y + b.h / 2.0 + 2.0, h: 14.0, ..b }, &mid(10.5, 400, theme.subtext));
            hits.push(HitRegion { rect: b, action: Action::Widget(WidgetAction::Start(m)), drag: false });
        }
    }

    fn save_place(&mut self, place: String, ctx: &Ctx) {
        match save_key("widgets", "place", &toml_string(&place)) {
            Ok(_) => {
                self.place = place;
                self.report = None;
                self.trouble = None;
                self.asked = None;
                self.ask(ctx);
            }
            Err(e) => log::debug(&e.to_string()),
        }
    }
}

impl Panel for WidgetsPanel {
    fn id(&self) -> PanelId {
        PanelId::Widgets
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.follow(ctx);
        self.ask(ctx);
        self.drives = drives::read();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.stop_editing();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        // Which of several places is asked over the whole tab.
        if !self.choices.is_empty() {
            return self.draw_weather(p, area, hits);
        }
        let (weather, drives, timer) = bands(area);
        self.draw_weather(p, weather, hits);
        self.draw_drives(p, drives, hits);
        self.draw_timer(p, timer, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Widget(a) = a else { return false };
        match a {
            WidgetAction::EditPlace => {
                if !self.editing {
                    self.finding = None;
                    self.choices.clear();
                    self.editing = true;
                    self.field.text.clear();
                }
                self.field.focus(ctx.hwnd);
            }
            WidgetAction::ChoosePlace(i) => {
                if let Some(name) = self.choices.get(*i).cloned() {
                    self.choices.clear();
                    self.save_place(name, ctx);
                }
            }
            WidgetAction::SwitchUnit => {
                let country = self.report.as_ref().map_or("", |r| r.country.as_str());
                let to = if weather::fahrenheit(self.units, country) { TempUnit::Celsius } else { TempUnit::Fahrenheit };
                match save_key("widgets", "units", &toml_string(to.name())) {
                    Ok(_) => self.units = to,
                    Err(e) => log::debug(&e.to_string()),
                }
            }
            WidgetAction::Start(m) => {
                self.timer = self.timer.start(*m, now_ms());
                timer::wait(self.timer, ctx.tx.clone(), AppEvent::TimerEnded);
            }
            WidgetAction::PauseOrGoOn => {
                self.timer = self.timer.pause_or_go_on(now_ms());
                timer::wait(self.timer, ctx.tx.clone(), AppEvent::TimerEnded);
            }
            WidgetAction::Stop => self.timer = self.timer.stop(),
            WidgetAction::OpenDrive(letter) => {
                crate::controls::system::open(&drives::root(*letter));
                ctx.tx.send(AppEvent::CloseIsland);
            }
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::Places { asked, names } if self.finding.as_ref() == Some(asked) => {
                self.finding = None;
                if names.len() > 1 {
                    self.choices = names.clone();
                } else {
                    // The only one, or none: the weather's answer says so.
                    self.save_place(asked.clone(), ctx);
                }
                true
            }
            AppEvent::Weather { place, answer } if *place == self.place => {
                self.waiting = false;
                match answer {
                    Ok(r) => {
                        self.report = Some(r.clone());
                        self.trouble = None;
                    }
                    Err(t) => self.trouble = Some(*t),
                }
                true
            }
            AppEvent::TimerEnded(run) => {
                let Some(t) = self.timer.ended(*run) else { return false };
                self.timer = t;
                self.popups.push(PopupKind::Timer { minutes: t.minutes });
                unsafe {
                    let _ = MessageBeep(MB_ICONINFORMATION);
                }
                true
            }
            _ => false,
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        Some(TICK_MS)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if !self.field.active() {
            return false;
        }
        match c {
            '\r' => {
                let text = self.field.text.trim().to_string();
                self.stop_editing();
                if text.contains(',') {
                    // Said which one already.
                    self.save_place(text, ctx);
                } else if !text.is_empty() {
                    self.finding = Some(text.clone());
                    weather::find(text, ctx.tx.clone());
                }
            }
            '\u{1b}' => self.stop_editing(),
            c => self.field.type_char(c),
        }
        true
    }

    fn take_popups(&mut self) -> Vec<PopupKind> {
        std::mem::take(&mut self.popups)
    }

    fn countdown(&self) -> Option<String> {
        matches!(self.timer.state, State::Running { .. }).then(|| left_text(self.timer.left(now_ms()).unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_drive_shown_has_a_card_that_opens_it() {
        for n in [1usize, 4, 8] {
            let mut w = WidgetsPanel::new();
            w.drives = (0..n).map(|i| Drive { letter: char::from(b'C' + i as u8), free: "812 GB".into(), value: 0.5 }).collect();
            let mut hits = Vec::new();
            crate::ui::painter::shot::take(&format!("drives-{n}"), 528, 268, |p| w.draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 268.0 }, &mut hits));
            let opens: Vec<char> = hits.iter().filter_map(|h| if let Action::Widget(WidgetAction::OpenDrive(c)) = h.action { Some(c) } else { None }).collect();
            assert_eq!(opens, w.drives.iter().map(|d| d.letter).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_widgets_fill_the_tab_and_stay_apart() {
        for h in [228.0, 268.0, 408.0] {
            let area = RectF { x: 10.0, y: 0.0, w: 518.0, h };
            let (w, d, t) = super::bands(area);
            assert_eq!((w.x, w.w), (area.x, area.w));
            assert!(d.y == t.y && d.y == w.y + w.h + super::GAP && t.x == d.x + d.w + super::GAP);
            assert!((t.x + t.w - area.x - area.w).abs() < 0.01 && (d.y + d.h - h).abs() < 0.01, "fills the tab");
            assert!(super::drives::cells(4, RectF { y: 0.0, h: d.h - 2.0 * PAD - DRIVES_HEAD, ..d }).len() == 4);
            // The timer's minutes can be hit, and its ruler has room.
            let inner = t.inset(PAD);
            assert!(super::minute_cells(inner).iter().all(|c| c.h >= 36.0 && c.w >= 36.0 && c.x + c.w <= inner.x + inner.w + 0.01));
            assert!(TIMER_BUTTON + 28.0 <= inner.h);
        }
    }

    #[test]
    fn places_of_one_name_are_offered_as_rows_to_click() {
        let mut w = WidgetsPanel::new();
        w.choices = ["London, England, United Kingdom", "London, Ontario, Canada", "London, Kentucky, United States", "London, Ohio, United States", "London, Arkansas, United States", "London, Texas, United States", "London, California, United States"].map(String::from).to_vec();
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("places", 528, 268, |p| w.draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 268.0 }, &mut hits));
        let rows: Vec<(usize, RectF)> = hits.iter().filter_map(|h| if let Action::Widget(WidgetAction::ChoosePlace(i)) = h.action { Some((i, h.rect)) } else { None }).collect();
        assert!(rows.len() >= 5, "{} rows", rows.len());
        assert!(rows.iter().enumerate().all(|(n, (i, r))| n == *i && r.y + r.h <= 268.0 - PAD + 0.01));
        // Even the shortest island offers more than one.
        assert!(place_rows(7, RectF { x: 0.0, y: 0.0, w: 220.0, h: 110.0 }).len() >= 3);
    }

    #[test]
    fn weather_is_asked_again_after_half_an_hour_or_sooner_after_a_failure() {
        assert!(stale(None, false, 0));
        assert!(!stale(Some(0), false, FRESH_MS - 1));
        assert!(stale(Some(0), false, FRESH_MS));
        assert!(!stale(Some(0), true, RETRY_MS - 1));
        assert!(stale(Some(0), true, RETRY_MS));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_widgets() {
        use super::super::sky::Sky;
        use super::super::weather::DayAhead;
        let day = |n: u8, sky, high, low| DayAhead { day: crate::calendar::dates::Day { year: 2026, month: 12, day: n }, sky, high, low };
        let days = vec![day(7, Sky::Partly, 9.0, 3.0), day(8, Sky::Clear, 11.0, 2.0), day(9, Sky::Rain, 8.0, 5.0), day(10, Sky::Cloudy, 7.0, 4.0), day(11, Sky::Snow, 1.0, -3.0)];
        let report = Report { place: "Lisbon".into(), country: "PT".into(), now: 8.0, feels: 6.0, sky: Sky::Partly, words: "Partly cloudy", is_day: true, days };
        let drive = |letter, free: &str, value| Drive { letter, free: free.into(), value };
        let mut w = WidgetsPanel { report: Some(report), place: "Lisbon".into(), ..WidgetsPanel::new() };
        w.drives = vec![drive('C', "182 GB", 0.62), drive('D', "640 GB", 0.34)];
        crate::ui::painter::shot::tab(PanelId::Widgets, |p, area, hits| w.draw(p, area, hits));
    }
}
