//! The Widgets tab: three tiles side by side.


use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_ICONINFORMATION;

use super::drives::{self, Drive};
use super::sky::{self, Sky};
use super::timer::{self, State, Timer, left_text, now_ms};
use super::weather::{self, Outlook, Report, Trouble, degrees, degrees_unit};
use crate::config::{Rgba, TempUnit, Theme};
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::lookup::Lookup;
use crate::panels::{Ctx, Panel, PanelId};
use crate::popups::PopupKind;
use crate::taskbar::clock::{hour_of, time_of};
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
/// The weather's page: what is now at its left, and one hour's or day's
/// column at the least.
const NOW_W: f32 = 156.0;
const COL_W: f32 = 31.0;
const DAY_W: f32 = 38.0;
/// The hours beside the weather in the tiles.
const NEXT_HOURS: usize = 5;
const MINUTES: [u32; 4] = [5, 15, 25, 60];

const GLYPH_EDIT: char = '\u{E70F}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_STOP: char = '\u{E711}';
const GLYPH_CLOSE: char = '\u{E711}';
const GLYPH_MORE: char = '\u{E76C}';
const GLYPH_DONE: char = '\u{E73E}';

#[derive(Clone, Debug, PartialEq)]
pub enum WidgetAction {
    /// Type (another) place for the weather.
    EditPlace,
    /// The weather is for this one of the places found.
    ChoosePlace(usize),
    SwitchUnit,
    /// The weather over the whole tab, or back to the tiles.
    Whole(bool),
    /// The page's days instead of its hours.
    Days(bool),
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
    /// The weather has the whole tab, on its days, from this hour on.
    whole: bool,
    by_day: bool,
    from: usize,
    drives: Vec<Drive>,
    /// A disk that sleeps takes seconds to say how full it is.
    ask_drives: Option<Lookup<Vec<Drive>>>,
    timer: Timer,
    popups: Vec<PopupKind>,
}

fn outlook_text(o: Outlook) -> String {
    match o {
        Outlook::Dry => tr("No rain in the next hours").into(),
        Outlook::Rain(h) => trf("Rain likely around {}", &[&time_of(u16::from(h) * 60)]),
        Outlook::Snow(h) => trf("Snow likely around {}", &[&time_of(u16::from(h) * 60)]),
        Outlook::Until(h) => trf("Dry again around {}", &[&time_of(u16::from(h) * 60)]),
        Outlook::Wet => tr("Wet for the next hours").into(),
    }
}

/// The days: each one's sky, from its coldest to its warmest, and rain.
fn draw_days(p: &mut Painter, r: RectF, w: &Report, f: bool) {
    let theme = p.theme.clone();
    let n = ((r.w / DAY_W).floor() as usize).clamp(1, w.days.len().max(1));
    let shown = &w.days[..n.min(w.days.len())];
    let cw = r.w / n as f32;
    let mid = |size, weight, color| TextStyle { align: Align::Center, ..style(size, weight, color) };
    let (low, high) = shown.iter().fold((f32::MAX, f32::MIN), |(a, b), d| (a.min(d.low), b.max(d.high)));
    let span = (high - low).max(4.0);
    let track = RectF { y: r.y + 64.0, h: (r.h - 64.0 - 34.0).max(10.0), ..r };
    let y_of = |t: f32| track.y + track.h * (1.0 - (t - low) / span);
    for (i, d) in shown.iter().enumerate() {
        let c = RectF { x: r.x + i as f32 * cw, w: cw, ..r };
        let name = if i == 0 { tr("Today").to_string() } else { d.day.text("ddd") };
        p.text(&name, RectF { h: 16.0, ..c }, &mid(11.0, 700, if i == 0 { theme.text } else { theme.subtext }));
        sky::draw(p, RectF { y: c.y + 18.0, h: 26.0, ..c }, d.sky, true);
        let (top, end) = (y_of(d.high), y_of(d.low).max(y_of(d.high) + 6.0));
        p.round_rect(RectF { x: c.x + cw / 2.0 - 3.0, y: top, w: 6.0, h: end - top }, 3.0, theme.accent);
        p.text(&degrees(d.high, f), RectF { y: top - 17.0, h: 15.0, ..c }, &mid(11.5, 700, theme.text));
        p.text(&degrees(d.low, f), RectF { y: end + 2.0, h: 15.0, ..c }, &mid(11.5, 400, theme.subtext));
        if let Some(rain) = d.rain {
            p.text(&format!("{rain}%"), RectF { y: r.y + r.h - 15.0, h: 15.0, ..c }, &mid(10.5, 600, Rgba(0x3B, 0x8E, 0xF5, 0xFF)));
        }
    }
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

        // The next hours, behind a line; a click shows all of it.
        let x = left.x + left.w + 12.0;
        p.block(RectF { x: x - 7.0, w: 1.0, ..r }, faint(theme.text, 0x28));
        let right = RectF { x, w: r.x + r.w - x, ..r };
        p.light_as(RectF { y: r.y - 6.0, h: r.h + 12.0, ..right }, 10.0);
        hits.push(HitRegion { rect: right, action: Action::Widget(WidgetAction::Whole(true)), drag: false });
        let more = 14.0;
        p.icon(GLYPH_MORE, RectF { x: right.x + right.w - more, w: more, ..right }, 9.0, theme.subtext);
        let cw = (right.w - more) / NEXT_HOURS as f32;
        let small = TextStyle { align: Align::Center, ..style(11.0, 600, theme.subtext) };
        for (i, h) in w.hours.iter().take(NEXT_HOURS).enumerate() {
            let c = RectF { x: x + i as f32 * cw, w: cw, ..r };
            p.text(&if i == 0 { tr("Now").to_string() } else { hour_of(h.hour) }, RectF { y: c.y + 4.0, h: 18.0, ..c }, &small);
            sky::draw(p, RectF { y: c.y + 28.0, h: 26.0, ..c }, h.sky, h.is_day);
            p.text(&degrees(h.temp, f), RectF { y: c.y + c.h - 24.0, h: 18.0, ..c }, &TextStyle { color: theme.text, size: 12.5, ..small });
        }
    }

    /// The weather over the whole tab: now at the left, hours or days beside it.
    fn draw_page(&mut self, p: &mut Painter, area: RectF, w: &Report, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(area);
        let r = area.inset(PAD);
        let f = weather::fahrenheit(self.units, &w.country);
        self.draw_now(p, RectF { w: NOW_W, ..r }, w, f, hits);
        let x = r.x + NOW_W + 13.0;
        p.block(RectF { x: x - 7.0, w: 1.0, ..r }, faint(theme.text, 0x28));
        let right = RectF { x, w: r.x + r.w - x, ..r };
        // Hours or days, and back to the tiles.
        let head = RectF { h: 22.0, ..right };
        let close = RectF { x: head.x + head.w - 22.0, w: 22.0, ..head };
        p.icon(GLYPH_CLOSE, close, 10.0, theme.subtext);
        p.light_as(close, 11.0);
        hits.push(HitRegion { rect: close, action: Action::Widget(WidgetAction::Whole(false)), drag: false });
        let mut at = head.x;
        for (word, days) in [(tr("Hours"), false), (tr("Days"), true)] {
            let cw = p.text_width(word, &style(12.0, 700, theme.text)).ceil() + 22.0;
            let b = RectF { x: at, w: cw, ..head };
            p.choice(b, word, 12.0, self.by_day == days);
            hits.push(HitRegion { rect: b, action: Action::Widget(WidgetAction::Days(days)), drag: false });
            at += cw + 4.0;
        }
        if let Some((up, down)) = w.days.first().and_then(|d| d.sun) {
            let sun = trf("Sun {} to {}", &[&time_of(up), &time_of(down)]);
            let st = TextStyle { align: Align::Right, ..style(11.0, 400, theme.subtext) };
            p.text(&sun, RectF { x: at + 4.0, w: (close.x - 6.0 - at - 4.0).max(0.0), ..head }, &st);
        }
        let body = RectF { y: right.y + 30.0, h: right.h - 30.0, ..right };
        if self.by_day {
            draw_days(p, body, w, f);
        } else {
            self.draw_hours(p, body, w, f);
        }
    }

    fn draw_now(&self, p: &mut Painter, r: RectF, w: &Report, f: bool, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let place = style(13.0, 700, theme.accent);
        let pw = (p.text_width(&w.place, &place).ceil() + 1.0).min(r.w - 24.0);
        p.text(&w.place, RectF { w: pw, h: 20.0, ..r }, &place);
        let edit = RectF { x: r.x + pw + 2.0, w: 22.0, h: 20.0, ..r };
        p.icon(GLYPH_EDIT, edit, 11.0, theme.subtext);
        hits.push(HitRegion { rect: edit, action: Action::Widget(WidgetAction::EditPlace), drag: false });
        sky::draw(p, RectF { y: r.y + 24.0, w: 42.0, h: 42.0, ..r }, w.sky, w.is_day);
        let temp = RectF { x: r.x + 50.0, y: r.y + 22.0, w: r.w - 50.0, h: 44.0 };
        p.text(&degrees_unit(w.now, f), temp, &style(34.0, 700, theme.text));
        hits.push(HitRegion { rect: temp, action: Action::Widget(WidgetAction::SwitchUnit), drag: false });
        // What there is room for: the details at the bottom come first.
        let d = &w.details;
        let mut facts = vec![(tr("Feels like"), degrees(w.feels, f))];
        facts.extend(d.humidity.map(|h| (tr("Humidity"), format!("{h}%"))));
        facts.extend(d.wind.map(|(v, _)| (tr("Wind"), weather::wind_text(v, f))));
        facts.extend(d.uv.map(|u| (tr("UV index"), format!("{}", u.round() as i32))));
        let half = r.w / 2.0;
        let top = r.y + r.h - facts.len().div_ceil(2) as f32 * 31.0;
        for (i, (name, value)) in facts.iter().enumerate() {
            let c = RectF { x: r.x + (i % 2) as f32 * half, y: top + (i / 2) as f32 * 31.0 + 1.0, w: half - 4.0, h: 14.0 };
            p.text(name, c, &style(10.5, 400, theme.subtext));
            p.text(value, RectF { y: c.y + 13.0, h: 16.0, ..c }, &style(12.5, 700, theme.text));
        }
        let mut y = r.y + 68.0;
        let words = weather::outlook(&w.hours).map(outlook_text);
        for (line, color) in [Some((tr(w.words).to_string(), theme.text)), words.map(|o| (o, theme.subtext))].into_iter().flatten() {
            let Some(l) = p.lines(&line, r.w, &style(12.0, if color == theme.text { 600 } else { 400 }, color)) else { continue };
            let h = p.lines_height(&l);
            if y + h > top - 2.0 {
                break;
            }
            p.draw_lines(&l, r.x, y, color);
            y += h + 1.0;
        }
    }

    /// The hours: the sky, how warm as a line, and how likely rain is.
    fn draw_hours(&mut self, p: &mut Painter, r: RectF, w: &Report, f: bool) {
        let theme = p.theme.clone();
        let n = ((r.w / COL_W).floor() as usize).clamp(2, w.hours.len().max(2));
        self.from = self.from.min(w.hours.len().saturating_sub(n));
        let shown: Vec<_> = w.hours.iter().skip(self.from).take(n).collect();
        if shown.len() < 2 {
            return;
        }
        let cw = r.w / shown.len() as f32;
        let mid = |size, weight, color| TextStyle { align: Align::Center, ..style(size, weight, color) };
        let (low, high) = shown.iter().fold((f32::MAX, f32::MIN), |(a, b), h| (a.min(h.temp), b.max(h.temp)));
        // From the top: skies, the line with its numbers, rain, and the hours.
        let label = RectF { y: r.y + r.h - 16.0, h: 16.0, ..r };
        let rain = RectF { y: label.y - 40.0, h: 38.0, ..r };
        let line = RectF { y: r.y + 44.0, h: (rain.y - r.y - 50.0).max(8.0), ..r };
        // A calm day is a calm line.
        let span = (high - low).max(4.0);
        let y_of = |t: f32| line.y + line.h * (1.0 - (t - low) / span);
        let x_of = |i: usize| r.x + (i as f32 + 0.5) * cw;
        let blue = Rgba(0x3B, 0x8E, 0xF5, 0xFF);
        for (i, h) in shown.iter().enumerate() {
            let c = RectF { x: r.x + i as f32 * cw, w: cw, ..r };
            sky::draw(p, RectF { h: 22.0, ..c }, h.sky, h.is_day);
            if let Some(v) = h.rain.filter(|v| *v > 0) {
                let bh = (rain.h - 13.0) * f32::from(v) / 100.0;
                p.round_rect(RectF { x: c.x + 4.0, w: cw - 8.0, y: rain.y + rain.h - bh, h: bh }, 3.0f32.min(bh / 2.0), faint(blue, 0xC8));
                if v >= 10 {
                    p.text(&format!("{v}%"), RectF { y: rain.y + rain.h - bh - 13.0, h: 12.0, ..c }, &mid(9.0, 600, theme.subtext));
                }
            }
            let now = self.from + i == 0;
            let word = if now { tr("Now").to_string() } else { hour_of(h.hour) };
            p.text(&word, RectF { x: c.x, w: c.w, ..label }, &mid(10.5, if now { 700 } else { 400 }, if now { theme.text } else { theme.subtext }));
        }
        let pts: Vec<_> = shown.iter().enumerate().map(|(i, h)| windows::Foundation::Numerics::Vector2 { x: x_of(i), y: y_of(h.temp) }).collect();
        p.stroke(&pts, 2.0, theme.accent);
        for (h, at) in shown.iter().zip(&pts) {
            p.circle(at.x, at.y, 2.6, theme.accent);
            p.text(&degrees(h.temp, f), RectF { x: at.x - cw / 2.0, y: at.y - 18.0, w: cw, h: 15.0 }, &mid(11.0, 700, theme.text));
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
        let pad = p.field_pad();
        self.field.draw(p, RectF { x: f.x + pad, w: f.w - 2.0 * pad, ..f }, hint, 15.0);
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
            p.progress(bar, d.value, theme.accent);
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
        self.prepare(ctx);
    }

    fn prepare(&mut self, ctx: &mut Ctx) {
        let tx = ctx.tx.clone();
        self.ask_drives.get_or_insert_with(|| Lookup::start("drives", drives::read, move || tx.send(AppEvent::Drives))).ask();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.stop_editing();
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        // Which of several places is asked over the whole tab.
        if !self.choices.is_empty() {
            return self.draw_weather(p, area, hits);
        }
        if self.whole && !self.editing {
            if let Some(w) = self.report.clone() {
                return self.draw_page(p, area, &w, hits);
            }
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
            WidgetAction::Whole(on) => (self.whole, self.from) = (*on, 0),
            WidgetAction::Days(on) => (self.by_day, self.from) = (*on, 0),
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
            AppEvent::Drives => {
                let now = self.ask_drives.as_ref().and_then(Lookup::known).unwrap_or_default();
                let changed = now != self.drives;
                self.drives = now;
                changed
            }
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
                        weather::set_country(&r.country);
                        self.report = Some(r.clone());
                        self.trouble = None;
                    }
                    Err(t) => self.trouble = Some(*t),
                }
                true
            }
            AppEvent::Job(crate::jobs::Job::Timer(m)) => {
                self.timer = self.timer.start(*m, now_ms());
                timer::wait(self.timer, ctx.tx.clone(), AppEvent::TimerEnded);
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

    fn on_wheel(&mut self, delta: i32) -> bool {
        // The hours after those shown.
        if !self.whole || self.by_day || self.report.is_none() || self.editing {
            return false;
        }
        self.from = if delta < 0 { self.from + 1 } else { self.from.saturating_sub(1) };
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
        use super::super::weather::{DayAhead, Details, Hour};
        let day = |n: u8, sky, high, low| DayAhead { day: crate::calendar::dates::Day { year: 2026, month: 12, day: n }, sky, high, low, rain: Some(if sky == Sky::Rain { 80 } else { 10 }), sun: Some((467, 1034)) };
        let days = vec![day(7, Sky::Partly, 9.0, 3.0), day(8, Sky::Clear, 11.0, 2.0), day(9, Sky::Rain, 8.0, 5.0), day(10, Sky::Cloudy, 7.0, 4.0), day(11, Sky::Snow, 1.0, -3.0), day(12, Sky::Fog, 4.0, -1.0), day(13, Sky::Clear, 10.0, 1.0)];
        let skies = [Sky::Partly, Sky::Partly, Sky::Cloudy, Sky::Rain, Sky::Rain, Sky::Rain, Sky::Cloudy, Sky::Partly, Sky::Clear, Sky::Clear, Sky::Clear, Sky::Fog];
        let hours = (0..24u8).map(|i| Hour { hour: (14 + i) % 24, temp: 8.0 - f32::from(i) * 0.6 + f32::from(i % 3) * 0.4, sky: skies[usize::from(i) % 12], is_day: !(3..16).contains(&i), rain: Some([5, 20, 45, 80, 90, 60, 30, 10, 0, 0, 0, 5][usize::from(i) % 12]) }).collect();
        let details = Details { humidity: Some(81), wind: Some((14.0, 220.0)), uv: Some(2.0) };
        let report = Report { place: "Lisbon".into(), country: "PT".into(), now: 8.0, feels: 6.0, sky: Sky::Partly, words: "Partly cloudy", is_day: true, days, hours, details };
        let drive = |letter, free: &str, value| Drive { letter, free: free.into(), value };
        let mut w = WidgetsPanel { report: Some(report), place: "Lisbon".into(), ..WidgetsPanel::new() };
        w.drives = vec![drive('C', "182 GB", 0.62), drive('D', "640 GB", 0.34)];
        crate::ui::painter::shot::tab(PanelId::Widgets, |p, area, hits| w.draw(p, area, hits));
        w.whole = true;
        crate::ui::painter::shot::tab_as("tab-weather", PanelId::Widgets, |p, area, hits| w.draw(p, area, hits));
        w.by_day = true;
        w.units = TempUnit::Fahrenheit;
        crate::ui::painter::shot::tab_as("tab-weather-days", PanelId::Widgets, |p, area, hits| w.draw(p, area, hits));
    }
}
