//! The task manager panel: machine totals with sparklines, the top apps,
//! and End task (polite close first, force only when offered).

use std::collections::{HashMap, VecDeque};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::calc::{AppRow, ProcId};
use super::heat::{Heat, Warmth};
use super::endtask::{self, EndEvent, EndState, FORCE_AFTER_MS, end_step};
use super::sampler::{HISTORY, Reading, Sampler, SystemSample};
use crate::config::{Rgba, SortBy, TempUnit};
use crate::events::{AppEvent, EventSender};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::app_icons;
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::i18n::{tr, trf};
use crate::widgets::weather;

#[derive(Clone, Debug, PartialEq)]
pub enum TaskAction {
    SortBy(SortBy),
    End(String),
    ConfirmEnd,
    ForceEnd,
    Cancel,
    OpenTaskManager,
    /// The search box was clicked.
    Find,
    /// A meter was clicked: its last minutes, or the apps again.
    Look(Meter),
    /// Windows' own programs, one by one, or together again.
    Windows,
    /// A row was tapped: its close button shows (a finger can't hover).
    Pick(String),
}

/// What is measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Meter {
    Processor,
    Memory,
    Graphics,
    Ai,
    Disk,
    Internet,
    Heat,
}

impl Meter {
    fn name(self) -> &'static str {
        match self {
            Meter::Processor => tr("Processor"),
            Meter::Memory => tr("Memory"),
            Meter::Graphics => tr("Graphics"),
            Meter::Ai => tr("AI chip"),
            Meter::Disk => tr("Disk"),
            Meter::Internet => tr("Internet"),
            Meter::Heat => tr("Heat"),
        }
    }

    fn glyph(self) -> char {
        match self {
            Meter::Processor => '\u{E950}',
            Meter::Memory => '\u{E964}',
            Meter::Graphics => '\u{E7F4}',
            Meter::Ai => '\u{E99A}',
            Meter::Disk => '\u{EDA2}',
            Meter::Internet => '\u{E774}',
            Meter::Heat => '\u{ECAD}',
        }
    }

    /// What it is, for someone who never had to know.
    fn about(self) -> &'static str {
        match self {
            Meter::Processor => tr("Does the thinking. Very busy for long makes the laptop warm and slow."),
            Meter::Memory => tr("Holds the apps that are open. When it is nearly full, closing one helps."),
            Meter::Graphics => tr("Draws what you see: windows, videos and games."),
            Meter::Ai => tr("Runs AI features without tiring the processor."),
            Meter::Disk => tr("Opens and saves your files. Busy for a while is normal."),
            Meter::Internet => tr("What comes in and what goes out, right now."),
            Meter::Heat => tr("Inside, at the processor; the outside is cooler. Click for what makes it."),
        }
    }

    /// From how many percent it is busy, and very busy.
    fn limits(self) -> (f32, f32) {
        match self {
            // Windows fills memory on purpose: half full is nothing.
            Meter::Memory => (80.0, 92.0),
            _ => (60.0, 85.0),
        }
    }
}

/// How something is doing, in a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mood {
    Fine,
    Busy,
    VeryBusy,
}

fn mood(m: Meter, percent: f32) -> Mood {
    let (busy, very) = m.limits();
    if percent >= very { Mood::VeryBusy } else if percent >= busy { Mood::Busy } else { Mood::Fine }
}

pub const MIB: u64 = 1024 * 1024;
/// The meters, side by side over the list.
const METER_H: f32 = 86.0;
const GAP: f32 = 6.0;
const CARD_R: f32 = 12.0;
const LIST_HEAD_H: f32 = 24.0;
const ROW_H: f32 = 28.0;
const ICON: f32 = 18.0;
/// Rates below this scale as if they were this (keeps idle sparklines flat).
const RATE_FLOOR: f32 = 256.0 * 1024.0;

const C_HOT: Rgba = Rgba(0xFF, 0xB8, 0x4D, 0xFF);
const C_DANGER: Rgba = Rgba(0xFF, 0x45, 0x3A, 0xFF);
const TILE_VALUE: f32 = 21.0;
/// The numbers' columns and the place of the close button, from the right.
const END_W: f32 = 36.0;
const MEM_W: f32 = 66.0;
const CPU_W: f32 = 52.0;
/// A row's place in the list, by name, for Windows' own together.
const WINDOWS: &str = "\u{0}windows";
/// And for what no line of the list can name.
const REST: &str = "\u{0}rest";
const GLYPH_CLOSE: char = '\u{E711}';
const GLYPH_OPEN: char = '\u{E8A7}';
const GLYPH_FIND: char = '\u{E721}';
const GLYPH_LOCK: char = '\u{E72E}';
const GLYPH_MORE: char = '\u{E70D}';
const GLYPH_LESS: char = '\u{E70E}';

pub fn fmt_mem(bytes: u64) -> String {
    if bytes < 1024 * MIB {
        format!("{} MB", bytes / MIB)
    } else {
        format!("{:.1} GB", bytes as f64 / (1024 * MIB) as f64)
    }
}

pub fn fmt_rate(bps: u64) -> String {
    if bps < MIB {
        format!("{} KB/s", bps / 1024)
    } else if bps < 1024 * MIB {
        format!("{:.1} MB/s", bps as f64 / MIB as f64)
    } else {
        format!("{:.1} GB/s", bps as f64 / (1024 * MIB) as f64)
    }
}

/// The last 60 readings of one metric, for a sparkline.
#[derive(Default)]
pub struct History(VecDeque<f32>);

impl History {
    /// Adds a reading. The first one fills the whole history, so the graph
    /// spans its tile even right after the app has started.
    pub fn push(&mut self, v: f32) {
        if self.0.is_empty() {
            self.0.extend(std::iter::repeat_n(v, HISTORY - 1));
        }
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }

    /// Points in 0..=1, scaled to the larger of the peak and `floor`.
    pub fn points(&self, floor: f32) -> Vec<f32> {
        let peak = self.0.iter().copied().fold(floor, f32::max);
        self.0.iter().map(|v| v / peak).collect()
    }
}

/// A notch of the wheel: two rows.
const WHEEL_STEP: f32 = ROW_H * 2.0;

/// The first row to draw and how far into it the list is scrolled, for a
/// scroll of `scroll` DIP (kept between 0 and the end, which is returned too).
pub fn rows_from(scroll: f32, total: usize, visible: usize) -> (usize, f32, f32) {
    let end = (total.saturating_sub(visible)) as f32 * ROW_H;
    let scroll = scroll.clamp(0.0, end);
    let first = (scroll / ROW_H) as usize;
    (first, scroll - first as f32 * ROW_H, scroll)
}

pub fn rows_that_fit(height: f32, cap: usize) -> usize {
    ((height / ROW_H).floor().max(0.0) as usize).min(cap)
}

fn now_ms() -> u64 {
    unsafe { GetTickCount64() }
}

#[derive(Default)]
struct Histories {
    cpu: History,
    mem: History,
    gpu: History,
    npu: History,
    disk: History,
    net: History,
}

impl Histories {
    /// One step on every graph, for a timed reading only; all of them anew
    /// when the tab has just opened.
    fn record(&mut self, s: &SystemSample) {
        if !s.reading {
            return;
        }
        if s.past.is_empty() {
            return self.step(&s.totals());
        }
        *self = Histories::default();
        for r in &s.past {
            self.step(r);
        }
    }

    fn step(&mut self, r: &Reading) {
        self.cpu.push(r.cpu);
        self.mem.push(r.mem);
        // Not known yet: no step, rather than a false zero.
        if let Some(g) = r.gpu {
            self.gpu.push(g);
        }
        if let Some(n) = r.npu {
            self.npu.push(n);
        }
        self.disk.push(r.disk_bps);
        self.net.push(r.net_bps);
    }
}

pub struct TaskPanel {
    sampler: Option<Sampler>,
    open: bool,
    sample: Option<SystemSample>,
    hist: Histories,
    sort: Option<SortBy>,
    #[cfg(test)]
    icons: HashMap<String, Option<ID2D1Bitmap1>>,
    end: EndState,
    end_procs: Vec<ProcId>,
    /// How far the list is scrolled (DIP): the wheel scrolls it when it is
    /// longer than the island.
    scroll: f32,
    /// Typed to find an app among all of them, not only the top ones.
    find: Field,
    /// The meter that was clicked.
    look: Option<Meter>,
    /// Windows' own programs are shown one by one.
    unfolded: bool,
    /// Where the pointer is, and the row (by key) it was over when drawn.
    pointer: Option<(f32, f32)>,
    over: Option<String>,
    picked: Option<String>,
    /// Where the Heat tile was drawn.
    heat_at: Option<RectF>,
    units: TempUnit,
    /// The rows as last drawn.
    places: Vec<(RectF, String)>,
}

/// One line of the list.
enum Line {
    App(AppRow),
    /// All of Windows' own.
    Windows,
    /// One of them.
    Part(AppRow),
    /// The processor's work that is in none of the others.
    Rest(f32),
}

impl Line {
    fn key(&self) -> &str {
        match self {
            Line::App(r) | Line::Part(r) => &r.key,
            Line::Windows => WINDOWS,
            Line::Rest(_) => REST,
        }
    }
}

impl TaskPanel {
    pub fn new() -> TaskPanel {
        TaskPanel {
            sampler: None,
            open: false,
            sample: None,
            hist: Histories::default(),
            sort: None,
            #[cfg(test)]
            icons: HashMap::new(),
            end: EndState::Idle,
            end_procs: Vec::new(),
            scroll: 0.0,
            find: Field::default(),
            look: None,
            unfolded: false,
            pointer: None,
            over: None,
            picked: None,
            heat_at: None,
            units: TempUnit::Auto,
            places: Vec::new(),
        }
    }

    /// With its readings running already, so that they are there when it opens.
    pub fn started(tx: &EventSender) -> TaskPanel {
        TaskPanel { sampler: Some(Sampler::start(tx.clone())), ..Self::new() }
    }

    fn take_sample(&mut self, s: &SystemSample, ctx: &Ctx) {
        self.hist.record(s);
        // Read on a thread of their own, each once: dozens of apps' icons
        // take seconds after a start, and nothing may wait for them.
        app_icons::start(ctx.tx.clone());
        for path in s.apps.iter().chain(&s.system).filter_map(|r| r.exe_path.as_ref()) {
            let _ = app_icons::get(path);
        }
        self.sample = Some(s.clone());
        self.advance_end();
    }

    fn icon(&self, path: &str) -> Option<ID2D1Bitmap1> {
        #[cfg(test)]
        if let Some(i) = self.icons.get(path) {
            return i.clone();
        }
        app_icons::get(path)
    }

    /// Moves End task along once per sample: finished, or time to offer force.
    fn advance_end(&mut self) {
        let ev = match &self.end {
            EndState::Closing { .. } | EndState::OfferForce { .. } if !endtask::any_alive(&self.end_procs) => {
                EndEvent::AllExited
            }
            _ => EndEvent::Tick,
        };
        self.end = end_step(&self.end, ev, now_ms());
    }

    fn row(&self, key: &str) -> Option<&AppRow> {
        self.sample.as_ref()?.apps.iter().find(|r| r.key == key)
    }

    fn act(&mut self, a: &TaskAction) {
        let now = now_ms();
        match a {
            TaskAction::SortBy(s) => {
                self.sort = Some(*s);
                if let Some(smp) = &self.sampler {
                    smp.set_sort(*s);
                }
            }
            TaskAction::End(key) => {
                self.end_procs = self.row(key).map(|r| r.procs.clone()).unwrap_or_default();
                self.end = end_step(&self.end, EndEvent::Request(key.clone()), now);
            }
            TaskAction::ConfirmEnd => {
                self.end = end_step(&self.end, EndEvent::Confirm, now);
                if endtask::polite_close(&self.end_procs) == 0 {
                    // No window to ask: offer Force end straight away.
                    self.end = end_step(&self.end, EndEvent::Tick, now + FORCE_AFTER_MS);
                }
            }
            TaskAction::ForceEnd => {
                endtask::force_end(&self.end_procs);
                self.end = end_step(&self.end, EndEvent::Force, now);
            }
            TaskAction::Cancel => self.end = end_step(&self.end, EndEvent::Cancel, now),
            TaskAction::OpenTaskManager => endtask::open_task_manager(),
            TaskAction::Find => {}
            // What makes the heat is what keeps the processor busy.
            TaskAction::Look(Meter::Heat) => {
                self.look = None;
                self.scroll = 0.0;
                self.act(&TaskAction::SortBy(SortBy::Cpu));
            }
            TaskAction::Look(m) => self.look = (self.look != Some(*m)).then_some(*m),
            TaskAction::Windows => self.unfolded = !self.unfolded,
            TaskAction::Pick(key) => self.picked = (self.picked.as_ref() != Some(key)).then(|| key.clone()),
        }
    }

    /// The search changed: the sampler looks again.
    fn search(&mut self) {
        self.scroll = 0.0;
        if let Some(s) = &self.sampler {
            s.find(&self.find.text);
        }
    }
}

/// A meter's tile: its number, what that means, and how full it is.
struct Tile {
    meter: Meter,
    value: String,
    /// The same in other words, or the other half of it.
    more: String,
    percent: Option<f32>,
    /// Only on Heat, once it is known.
    warmth: Option<Warmth>,
}

impl Tile {
    fn mood(&self) -> Mood {
        match self.warmth {
            Some(Warmth::Hot) => Mood::Busy,
            Some(Warmth::VeryHot) => Mood::VeryBusy,
            Some(_) => Mood::Fine,
            None => self.percent.map_or(Mood::Fine, |v| mood(self.meter, v)),
        }
    }

    /// How it is doing, in a word.
    fn word(&self) -> &'static str {
        self.warmth.map_or_else(|| mood_word(self.mood()), Warmth::word)
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// The text size for a value `w` wide at `TILE_VALUE`, to fit into `room`.
fn value_size(w: f32, room: f32) -> f32 {
    if w <= room { TILE_VALUE } else { TILE_VALUE * room / w * 0.97 }
}

/// The colour of what needs a look; the rest stays calm.
fn mood_color(m: Mood) -> Option<Rgba> {
    match m {
        Mood::Fine => None,
        Mood::Busy => Some(C_HOT),
        Mood::VeryBusy => Some(C_DANGER),
    }
}

fn mood_word(m: Mood) -> &'static str {
    match m {
        Mood::Fine => tr("Fine"),
        Mood::Busy => tr("Busy"),
        Mood::VeryBusy => tr("Very busy"),
    }
}

/// Text in one line that gets smaller rather than cut.
fn fitting(p: &mut Painter, words: &str, r: RectF, st: TextStyle) {
    let w = p.text_width(words, &st);
    let size = if w > r.w { (st.size * r.w / w * 0.96).max(st.size * 0.7) } else { st.size };
    p.text(words, r, &TextStyle { size, ..st });
}

fn draw_tile(p: &mut Painter, r: RectF, t: &Tile, on: bool) {
    let theme = p.theme.clone();
    let mood = t.mood();
    let hue = mood_color(mood);
    p.round_rect(r, CARD_R, match hue {
        Some(c) => faint(c, 0x24),
        None => faint(theme.text, if on { 0x20 } else { 0x0E }),
    });
    if on {
        p.round_rect_stroke(r, CARD_R, 1.2, faint(theme.text, 0x80));
    }
    let line = RectF { x: r.x + 9.0, w: r.w - 18.0, ..r };
    let name = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
    // A name that is cut says less than no picture beside it.
    let beside = if p.text_width(t.meter.name(), &name) * 0.75 > line.w - 17.0 { 0.0 } else { 17.0 };
    if beside > 0.0 {
        p.icon(t.meter.glyph(), RectF { y: r.y + 8.0, w: 12.0, h: 14.0, ..line }, 11.0, hue.unwrap_or(theme.subtext));
    }
    fitting(p, t.meter.name(), RectF { x: line.x + beside, w: line.w - beside, y: r.y + 8.0, h: 14.0 }, name);
    if t.meter == Meter::Internet {
        // Both ways, as large as they fit: a rate is too long for one large
        // number.
        let st = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
        let widest = p.text_width(&t.value, &st).max(p.text_width(&t.more, &st));
        let st = TextStyle { size: st.size * (line.w / widest * 0.97).min(1.0), ..st };
        for (words, y) in [(&t.value, 27.0), (&t.more, 50.0)] {
            p.text(words, RectF { y: r.y + y, h: 20.0, ..line }, &st);
        }
        return;
    }
    let value = TextStyle { size: TILE_VALUE, weight: 600, color: theme.text, ..TextStyle::default() };
    let size = value_size(p.text_width(&t.value, &value), line.w);
    p.text(&t.value, RectF { y: r.y + 23.0, h: 27.0, ..line }, &TextStyle { size, ..value });
    // Memory says how much under it, so its word stands beside the number.
    if let Some(c) = hue.filter(|_| t.meter == Meter::Memory) {
        let used = p.text_width(&t.value, &value) + 6.0;
        let st = TextStyle { size: 11.0, weight: 600, color: c, align: Align::Right, ..TextStyle::default() };
        if p.text_width(mood_word(mood), &st) * 0.7 <= line.w - used {
            fitting(p, mood_word(mood), RectF { x: line.x + used, w: line.w - used, y: r.y + 27.0, h: 22.0 }, st);
        }
    }
    let small = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
    let low = RectF { y: r.y + 65.0, h: 14.0, ..line };
    let Some(v) = t.percent else {
        return;
    };
    let bar = RectF { y: r.y + 54.0, h: 4.0, ..line };
    p.round_rect(bar, 2.0, faint(theme.text, 0x22));
    p.round_rect(RectF { w: (bar.w * v / 100.0).clamp(4.0, bar.w), ..bar }, 2.0, hue.unwrap_or(theme.text));
    // The word first; what it means beside it, where there is more to say.
    if t.more.is_empty() || mood != Mood::Fine && !matches!(t.meter, Meter::Memory | Meter::Heat) {
        return fitting(p, t.word(), low, TextStyle { weight: 600, color: hue.unwrap_or(theme.subtext), ..small });
    }
    fitting(p, &t.more, low, TextStyle { color: if hue.is_some() { theme.text } else { theme.subtext }, ..small });
}

/// The part of `r` that shows in `list`.
fn shown(r: RectF, list: RectF) -> RectF {
    let (top, bottom) = (r.y.max(list.y), (r.y + r.h).min(list.y + list.h));
    RectF { y: top, h: (bottom - top).max(0.0), ..r }
}

/// `used` of `total`, both in GB.
fn of_total(used: u64, total: u64) -> String {
    let gb = |b: u64| format!("{:.0}", b as f64 / (1024 * MIB) as f64);
    trf("{} of {} GB", &[&gb(used), &gb(total)])
}

impl TaskPanel {
    fn tiles(&self, s: &SystemSample) -> Vec<Tile> {
        let percent = |v: f32| format!("{v:.0}%");
        let known = |v: Option<f32>| v.map_or("—".into(), percent);
        let mem = if s.mem_total > 0 { s.mem_used as f32 * 100.0 / s.mem_total as f32 } else { 0.0 };
        let in_f = weather::fahrenheit_here(self.units);
        let temp = |c: f32| weather::degrees(c, in_f);
        let mut tiles = vec![
            Tile { meter: Meter::Processor, value: percent(s.cpu), more: String::new(), percent: Some(s.cpu), warmth: None },
            Tile { meter: Meter::Memory, value: percent(mem), more: of_total(s.mem_used, s.mem_total), percent: Some(mem), warmth: None },
            Tile { meter: Meter::Graphics, value: known(s.gpu), more: s.gpu_temp_c.map(|t| format!("{} · {}", tr("Fine"), temp(t as f32))).unwrap_or_default(), percent: Some(s.gpu.unwrap_or(0.0)), warmth: None },
        ];
        if let Some(n) = s.npu {
            tiles.push(Tile { meter: Meter::Ai, value: percent(n), more: String::new(), percent: Some(n), warmth: None });
        }
        tiles.push(Tile { meter: Meter::Disk, value: known(s.disk_busy), more: String::new(), percent: Some(s.disk_busy.unwrap_or(0.0)), warmth: None });
        tiles.push(Tile { meter: Meter::Internet, value: format!("↓ {}", fmt_rate(s.net_down)), more: format!("↑ {}", fmt_rate(s.net_up)), percent: None, warmth: None });
        tiles.extend(s.heat.map(|h| match h {
            Heat::Waiting => Tile { meter: Meter::Heat, value: "—".into(), more: tr("Measuring").into(), percent: Some(0.0), warmth: None },
            Heat::Known { celsius, slowed } => {
                let warmth = Warmth::of(celsius);
                Tile { meter: Meter::Heat, value: temp(celsius), more: if slowed { tr("Slowed down").into() } else { String::new() }, percent: Some(celsius.min(100.0)), warmth: Some(warmth) }
            }
        }));
        tiles
    }

    /// Before the first measuring: everything in its place, without numbers.
    fn draw_waiting(&self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let quiet = faint(p.theme.text, 0x0E);
        let meters = [Meter::Processor, Meter::Memory, Meter::Graphics, Meter::Disk, Meter::Internet, Meter::Heat];
        let n = meters.len() as f32;
        let w = (area.w - GAP * (n - 1.0)) / n;
        for (i, meter) in meters.into_iter().enumerate() {
            let r = RectF { x: area.x + i as f32 * (w + GAP), w, h: METER_H, ..area };
            draw_tile(p, r, &Tile { meter, value: String::new(), more: String::new(), percent: None, warmth: None }, false);
        }
        let head = RectF { y: area.y + METER_H + 12.0, h: LIST_HEAD_H, ..area };
        self.draw_list_head(p, head, hits);
        let mut y = head.y + LIST_HEAD_H + 6.0;
        while y + ROW_H <= area.y + area.h {
            p.round_rect(RectF { y: y + 2.0, h: ROW_H - 4.0, ..area }, 8.0, quiet);
            y += ROW_H;
        }
    }

    /// One meter's last minutes, in place of the apps.
    fn draw_look(&self, p: &mut Painter, r: RectF, t: &Tile, s: &SystemSample) {
        let theme = p.theme.clone();
        let h = &self.hist;
        let points = match t.meter {
            Meter::Processor => h.cpu.points(100.0),
            Meter::Memory => h.mem.points(100.0),
            Meter::Graphics => h.gpu.points(100.0),
            Meter::Ai => h.npu.points(100.0),
            Meter::Disk => h.disk.points(RATE_FLOOR),
            Meter::Internet => h.net.points(RATE_FLOOR),
            // Its click shows the apps instead.
            Meter::Heat => Vec::new(),
        };
        let mood = t.mood();
        let head = RectF { h: 18.0, ..r };
        let right = match t.meter {
            Meter::Disk => fmt_rate(s.disk_bps),
            Meter::Internet => format!("{}   {}", t.value, t.more),
            Meter::Memory => t.more.clone(),
            _ => t.value.clone(),
        };
        let bold = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let name_w = p.text_width(t.meter.name(), &bold) + 8.0;
        p.text(t.meter.name(), head, &bold);
        if t.percent.is_some() {
            let st = TextStyle { size: 12.5, weight: 600, color: mood_color(mood).unwrap_or(theme.subtext), ..TextStyle::default() };
            p.text(mood_word(mood), RectF { x: r.x + name_w, w: r.w - name_w, ..head }, &st);
        }
        p.text(&right, head, &TextStyle { size: 12.5, align: Align::Right, ..bold });
        fitting(p, t.meter.about(), RectF { y: r.y + 19.0, h: 16.0, ..r }, TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() });
        let graph = RectF { y: r.y + 42.0, h: (r.h - 46.0).max(10.0), ..r };
        p.block(RectF { y: graph.y + graph.h, h: 1.0, ..graph }, faint(theme.text, 0x24));
        p.bars(&points, HISTORY, graph, mood_color(mood).unwrap_or(theme.accent));
    }

    fn draw_list_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let open = RectF { x: r.x + r.w - 26.0, w: 26.0, ..r };
        p.icon(GLYPH_OPEN, open, 12.0, theme.subtext);
        hits.push(HitRegion { rect: open, action: Action::Task(TaskAction::OpenTaskManager), drag: false });
        let sort = self.sort.unwrap_or_default();
        let mut x = open.x - 6.0;
        for (label, by) in [(tr("Most memory"), SortBy::Memory), (tr("Most processor"), SortBy::Cpu)] {
            let pill_st = TextStyle { size: 11.0, weight: 600, ..TextStyle::default() };
            let w = (p.text_width(label, &pill_st).ceil() + 20.0).min(132.0);
            x -= w;
            let pill = RectF { x, w, ..r };
            p.choice(pill, label, 11.5, sort == by);
            hits.push(HitRegion { rect: pill, action: Action::Task(TaskAction::SortBy(by)), drag: false });
            x -= 4.0;
        }
        let find = RectF { w: x - 4.0 - r.x, ..r };
        p.card(find);
        p.icon(GLYPH_FIND, RectF { x: find.x + 6.0, w: 14.0, ..find }, 10.0, theme.accent);
        self.find.draw(p, RectF { x: find.x + 25.0, w: find.w - 30.0, ..find }, tr("Find an app"), 11.5);
        hits.push(HitRegion { rect: find, action: Action::Task(TaskAction::Find), drag: false });
    }

    /// What is in the list, from the top.
    fn lines(&self, s: &SystemSample) -> Vec<Line> {
        let mut lines: Vec<Line> = s.apps.iter().cloned().map(Line::App).collect();
        // Among the apps where they belong, when those go by processor: most
        // of the work may be in one of these two.
        let place = |lines: &[Line], cpu: f32| {
            let by_cpu = self.sort.unwrap_or_default() == SortBy::Cpu;
            lines.iter().position(|l| by_cpu && matches!(l, Line::App(a) if a.cpu < cpu)).unwrap_or(lines.len())
        };
        if !s.system.is_empty() {
            let parts = self.unfolded.then(|| s.system.iter().cloned().map(Line::Part)).into_iter().flatten();
            let at = place(&lines, s.system_use.0);
            lines.splice(at..at, std::iter::once(Line::Windows).chain(parts));
        }
        if let Some(rest) = s.rest {
            let at = place(&lines, rest);
            // Never between Windows' line and its parts, nor before a bigger one.
            let at = if at > 0 && s.system_use.0 < rest && !s.system.is_empty() { lines[..at].iter().position(|l| matches!(l, Line::Windows)).unwrap_or(at) } else { at };
            lines.insert(at, Line::Rest(rest));
        }
        lines
    }

    /// The two numbers of a row; the one the list goes by stands out.
    fn draw_numbers(&self, p: &mut Painter, r: RectF, (cpu, mem): (f32, Option<u64>)) {
        let theme = p.theme.clone();
        let sort = self.sort.unwrap_or_default();
        let st = |on: bool| TextStyle { size: 12.5, weight: if on { 600 } else { 400 }, color: if on { theme.text } else { theme.subtext }, align: Align::Right, ..TextStyle::default() };
        let right = r.x + r.w - END_W - 4.0;
        let share = if cpu < 0.05 { "0%".into() } else if cpu < 9.95 { format!("{cpu:.1}%") } else { format!("{cpu:.0}%") };
        p.text(&share, RectF { x: right - MEM_W - CPU_W, w: CPU_W, ..r }, &st(sort == SortBy::Cpu));
        p.text(&mem.map_or("—".into(), fmt_mem), RectF { x: right - MEM_W, w: MEM_W, ..r }, &st(sort == SortBy::Memory));
    }

    /// One line; the words for its lock, when the pointer is on that.
    fn draw_line(&self, p: &mut Painter, r: RectF, line: &Line, used: (f32, u64), hits: &mut Vec<HitRegion>) -> Option<&'static str> {
        let theme = p.theme.clone();
        let over = self.over.as_deref() == Some(line.key());
        let icon = RectF { x: r.x + 6.0, y: r.y + (r.h - ICON) / 2.0, w: ICON, h: ICON };
        let end = RectF { x: r.x + r.w - END_W, y: r.y + 1.0, w: END_W - 4.0, h: r.h - 2.0 };
        let name = |x: f32| RectF { x: r.x + x, w: r.w - x - END_W - MEM_W - CPU_W - 8.0, ..r };
        let st = TextStyle { size: 12.5, color: theme.text, ..TextStyle::default() };
        if over {
            p.round_rect(r, 8.0, faint(theme.text, 0x0C));
        }
        let row = match line {
            Line::Windows => {
                for (x, y) in [(3.0, 3.0), (9.5, 3.0), (3.0, 9.5), (9.5, 9.5)] {
                    p.round_rect(RectF { x: icon.x + x, y: icon.y + y, w: 5.5, h: 5.5 }, 1.0, theme.subtext);
                }
                p.text(tr("Windows itself"), name(32.0), &st);
                self.draw_numbers(p, r, (used.0, Some(used.1)));
                p.icon(if self.unfolded { GLYPH_LESS } else { GLYPH_MORE }, end, 9.0, theme.subtext);
                hits.push(HitRegion { rect: r, action: Action::Task(TaskAction::Windows), drag: false });
                return None;
            }
            Line::Rest(cpu) => {
                for x in [4.0, 9.0, 14.0] {
                    p.circle(icon.x + x, icon.y + ICON / 2.0, 1.6, theme.subtext);
                }
                p.text(tr("Other apps and short tasks"), name(32.0), &st);
                self.draw_numbers(p, r, (*cpu, None));
                return None;
            }
            Line::Part(row) => {
                p.text(&row.display, name(46.0), &TextStyle { size: 12.5, color: theme.subtext, ..st });
                self.draw_numbers(p, r, (row.cpu, Some(row.mem)));
                return None;
            }
            Line::App(row) => row,
        };
        let ending = endtask::target(&self.end) == Some(row.key.as_str());
        if ending {
            p.round_rect(r, 8.0, faint(C_DANGER, 0x26));
        }
        match row.exe_path.as_ref().and_then(|p| self.icon(p)) {
            Some(bmp) => p.image(&bmp, icon, 3.0),
            None => p.app_letter(icon, &row.display),
        }
        p.text(&row.display, name(32.0), &st);
        if ending {
            self.draw_end_controls(p, RectF { x: r.x + r.w - 156.0, w: 152.0, ..r }, hits);
            return None;
        }
        self.draw_numbers(p, r, (row.cpu, Some(row.mem)));
        if row.admin || row.protected {
            p.icon(GLYPH_LOCK, end, 11.0, faint(theme.subtext, 0xA0));
            let on = self.pointer.is_some_and(|(x, y)| end.contains(x, y));
            return on.then(|| if row.key == "browline.exe" { tr("This is Browline itself") } else if row.protected { tr("Windows protects this app") } else { tr("Only an administrator can close this app") });
        }
        // The whole row answers a finger, which can't hover.
        hits.push(HitRegion { rect: RectF { w: r.w - END_W, ..r }, action: Action::Task(TaskAction::Pick(row.key.clone())), drag: false });
        if over || self.picked.as_deref() == Some(row.key.as_str()) {
            p.round_rect(end, 8.0, faint(theme.text, 0x1C));
            p.icon(GLYPH_CLOSE, end, 10.0, theme.text);
            hits.push(HitRegion { rect: end, action: Action::Task(TaskAction::End(row.key.clone())), drag: false });
        }
        None
    }

    /// Confirm / Closing… / Force end, and Cancel, right-aligned in `r`.
    fn draw_end_controls(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        // Each pill fits its words, and is never narrower than in English.
        let pill_st = TextStyle { size: 11.0, weight: 600, ..TextStyle::default() };
        let fit = |p: &Painter, label: &str, least: f32| (p.text_width(label, &pill_st).ceil() + 20.0).max(least);
        let cancel_w = fit(p, tr("Cancel"), 54.0);
        let cancel = RectF { x: r.x + r.w - cancel_w, y: r.y + 1.0, w: cancel_w, h: r.h - 2.0 };
        let pill = |p: &mut Painter, rect: RectF, label: &str, bg: Rgba, fg: Rgba| {
            p.round_rect(rect, rect.h / 2.0, bg);
            let st = TextStyle { size: 11.0, weight: 600, color: fg, align: Align::Center, ..TextStyle::default() };
            p.text(label, rect, &st);
        };
        pill(p, cancel, tr("Cancel"), faint(theme.text, 0x1A), theme.text);
        hits.push(HitRegion { rect: cancel, action: Action::Task(TaskAction::Cancel), drag: false });
        let main = |w: f32| RectF { x: cancel.x - 6.0 - w, w, ..cancel };
        match &self.end {
            EndState::Confirm { .. } => {
                let b = main(fit(p, tr("End"), 48.0));
                pill(p, b, tr("End"), C_DANGER, Rgba(0xFF, 0xFF, 0xFF, 0xFF));
                hits.push(HitRegion { rect: b, action: Action::Task(TaskAction::ConfirmEnd), drag: false });
            }
            EndState::OfferForce { .. } => {
                let b = main(fit(p, tr("Force end"), 78.0));
                pill(p, b, tr("Force end"), C_DANGER, Rgba(0xFF, 0xFF, 0xFF, 0xFF));
                hits.push(HitRegion { rect: b, action: Action::Task(TaskAction::ForceEnd), drag: false });
            }
            _ => {
                let st = TextStyle { size: 11.0, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
                p.text(tr("Closing…"), main(78.0), &st);
            }
        }
    }
}

impl Panel for TaskPanel {
    fn id(&self) -> PanelId {
        PanelId::TaskMgr
    }

    #[cfg(test)]
    fn waits(&self) -> bool {
        self.sample.is_none()
    }

    fn on_near(&mut self, _ctx: &mut Ctx) {
        if let Some(s) = &self.sampler {
            s.near();
        }
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        let cfg = &ctx.cfg.taskmgr;
        self.units = ctx.cfg.widgets.units;
        let sort = *self.sort.get_or_insert(cfg.sort);
        self.open = true;
        self.sampler.get_or_insert_with(|| Sampler::start(ctx.tx.clone())).open(cfg.rows.max(1), sort);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.find.release();
        self.find.text.clear();
        self.open = false;
        (self.look, self.pointer, self.over, self.picked, self.unfolded) = (None, None, None, None, false);
        if let Some(s) = &self.sampler {
            s.close();
        }
        if !matches!(self.end, EndState::Closing { .. }) {
            self.end = EndState::Idle;
        }
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(s) = self.sample.clone() else { return self.draw_waiting(p, area, hits) };
        let tiles = self.tiles(&s);
        let n = tiles.len() as f32;
        let w = (area.w - GAP * (n - 1.0)) / n;
        self.heat_at = None;
        for (i, t) in tiles.iter().enumerate() {
            let r = RectF { x: area.x + i as f32 * (w + GAP), w, h: METER_H, ..area };
            if t.meter == Meter::Heat {
                self.heat_at = Some(r);
            }
            draw_tile(p, r, t, self.look == Some(t.meter));
            hits.push(HitRegion { rect: r, action: Action::Task(TaskAction::Look(t.meter)), drag: false });
        }
        let area = RectF { y: area.y + METER_H + 12.0, h: (area.h - METER_H - 12.0).max(0.0), ..area };
        self.places.clear();
        if let Some(t) = tiles.iter().find(|t| self.look == Some(t.meter)) {
            return self.draw_look(p, area, t, &s);
        }
        let head = RectF { h: LIST_HEAD_H, ..area };
        self.draw_list_head(p, head, hits);
        let top = head.y + LIST_HEAD_H + 6.0;
        if s.apps.is_empty() && !self.find.text.trim().is_empty() {
            let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr("No app matches"), RectF { y: top, h: ROW_H * 2.0, ..area }, &st);
        }
        let lines = self.lines(&s);
        let n = rows_that_fit(area.y + area.h - top, lines.len());
        let list = RectF { x: area.x, y: top, w: area.w, h: n as f32 * ROW_H };
        let (first, into, scroll) = rows_from(self.scroll, lines.len(), n);
        self.scroll = scroll;
        crate::ui::scroll::report(list, scroll, lines.len() as f32 * ROW_H, false, WHEEL_STEP);
        for (i, line) in lines.iter().skip(first).take(n + 1).enumerate() {
            let r = shown(RectF { y: top + i as f32 * ROW_H - into, h: ROW_H, ..list }, list);
            self.places.push((r, line.key().to_string()));
        }
        // The rows may have moved under a pointer that stands still.
        self.over = self.pointer.and_then(|(x, y)| self.places.iter().find(|(r, _)| r.contains(x, y))).map(|(_, k)| k.clone());
        // A row that is half scrolled out is drawn and clicked only where it shows.
        p.push_clip(list);
        let mut tip = None;
        for (i, line) in lines.iter().skip(first).take(n + 1).enumerate() {
            let r = RectF { y: top + i as f32 * ROW_H - into, h: ROW_H, ..list };
            let before = hits.len();
            if let Some(words) = self.draw_line(p, r, line, s.system_use, hits) {
                tip = Some((r, words));
            }
            for h in &mut hits[before..] {
                h.rect = shown(h.rect, list);
            }
        }
        p.pop_clip();
        if let Some((r, words)) = tip {
            let st = TextStyle { size: 11.0, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Center, ..TextStyle::default() };
            let w = (p.text_width(words, &st).ceil() + 20.0).min(r.w - END_W);
            let b = RectF { x: r.x + r.w - END_W - w - 2.0, y: r.y + 3.0, w, h: r.h - 6.0 };
            p.round_rect(b, b.h / 2.0, Rgba(0x3A, 0x3A, 0x3E, 0xFF));
            fitting(p, words, b.inset(4.0), st);
        }
        if let Some(r) = self.heat_at.filter(|r| self.pointer.is_some_and(|(x, y)| r.contains(x, y))) {
            let slowed = matches!(s.heat, Some(Heat::Known { slowed: true, .. }));
            let words = if slowed { tr("Windows is slowing the processor down to cool it. Click for what makes the heat.") } else { Meter::Heat.about() };
            let st = TextStyle { size: 11.0, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Center, ..TextStyle::default() };
            let w = (p.text_width(words, &st).ceil() + 24.0).min(area.w);
            let b = RectF { x: area.x + area.w - w, y: r.y + r.h + 4.0, w, h: 26.0 };
            p.round_rect(b, b.h / 2.0, Rgba(0x3A, 0x3A, 0x3E, 0xFF));
            fitting(p, words, b.inset(4.0), st);
        }
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        match a {
            Action::Task(TaskAction::Find) => {
                self.find.focus(ctx.hwnd);
                true
            }
            Action::Task(t) => {
                self.act(t);
                true
            }
            _ => false,
        }
    }

    fn on_char(&mut self, c: char, _ctx: &mut Ctx) -> bool {
        if !self.find.active() {
            return false;
        }
        match c {
            // Esc empties the box, then lets go of it.
            '\u{1b}' if self.find.text.is_empty() => self.find.release(),
            '\u{1b}' => self.find.text.clear(),
            '\r' => {}
            c => self.find.type_char(c),
        }
        self.search();
        true
    }

    fn holds_open(&self) -> bool {
        self.find.has_keyboard()
    }

    fn on_point(&mut self, at: Option<(f32, f32)>) -> bool {
        let on_heat = |at: Option<(f32, f32)>| at.zip(self.heat_at).is_some_and(|((x, y), r)| r.contains(x, y));
        let heat = on_heat(at) != on_heat(self.pointer);
        self.pointer = at;
        let over = at.and_then(|(x, y)| self.places.iter().find(|(r, _)| r.contains(x, y))).map(|(_, k)| k.clone());
        heat || over != self.over
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, offset: f32) {
        self.scroll = offset;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        // `draw` keeps it inside the list.
        self.scroll = (self.scroll - delta as f32 / 120.0 * WHEEL_STEP).max(0.0);
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        match e {
            AppEvent::TaskSample(s) => {
                self.take_sample(s, ctx);
                self.open
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_reads_like_task_manager() {
        assert_eq!(fmt_mem(0), "0 MB");
        assert_eq!(fmt_mem(350 * MIB), "350 MB");
        assert_eq!(fmt_mem(1536 * MIB), "1.5 GB");
    }

    #[test]
    fn rates_pick_a_unit() {
        assert_eq!(fmt_rate(0), "0 KB/s");
        assert_eq!(fmt_rate(500 * 1024), "500 KB/s");
        assert_eq!(fmt_rate(12 * MIB + MIB / 2), "12.5 MB/s");
    }

    #[test]
    fn a_word_says_when_something_needs_a_look() {
        assert_eq!(mood(Meter::Memory, 60.0), Mood::Fine);
        assert_eq!(mood(Meter::Memory, 86.0), Mood::Busy);
        assert_eq!(mood(Meter::Memory, 95.0), Mood::VeryBusy);
        assert_eq!((mood(Meter::Processor, 59.0), mood(Meter::Processor, 90.0)), (Mood::Fine, Mood::VeryBusy));
    }

    #[test]
    fn a_long_value_gets_smaller_instead_of_running_into_its_label() {
        assert_eq!(value_size(40.0, 50.0), TILE_VALUE);
        assert_eq!(value_size(60.0, 50.0), TILE_VALUE * 50.0 / 60.0 * 0.97);
        assert_eq!(value_size(0.0, 50.0), TILE_VALUE);
    }

    #[test]
    fn the_heat_card_shows_only_what_was_measured() {
        let mut t = TaskPanel::new();
        let card = |t: &TaskPanel, heat| t.tiles(&SystemSample { heat, ..SystemSample::default() }).into_iter().find(|t| t.meter == Meter::Heat);
        assert!(card(&t, None).is_none(), "no card without a zone");
        assert_eq!(card(&t, Some(Heat::Waiting)).unwrap().value, "—");
        let known = |celsius, slowed| Some(Heat::Known { celsius, slowed });
        t.units = TempUnit::Celsius;
        let c = card(&t, known(78.05, false)).unwrap();
        assert_eq!((c.value.as_str(), c.word(), c.mood()), ("78°", "Warm", Mood::Fine));
        t.units = TempUnit::Fahrenheit;
        let c = card(&t, known(95.0, true)).unwrap();
        assert_eq!((c.value.as_str(), c.word(), c.more.as_str(), c.mood()), ("203°", "Very hot", "Slowed down", Mood::VeryBusy));
    }

    #[test]
    fn a_click_on_heat_puts_the_busiest_apps_first() {
        let mut t = TaskPanel::new();
        (t.sort, t.look) = (Some(SortBy::Memory), Some(Meter::Disk));
        t.act(&TaskAction::Look(Meter::Heat));
        assert_eq!((t.sort, t.look), (Some(SortBy::Cpu), None));
    }

    #[test]
    fn what_no_app_did_stands_where_its_share_puts_it() {
        let app = |key: &str, cpu| AppRow { key: key.into(), display: key.into(), exe_path: None, procs: Vec::new(), cpu, mem: 1, protected: false, admin: false, windows: false };
        let s = SystemSample { apps: vec![app("a", 18.0), app("b", 5.6)], rest: Some(9.0), ..SystemSample::default() };
        let mut t = TaskPanel::new();
        let keys = |t: &TaskPanel, s: &SystemSample| t.lines(s).iter().map(|l| l.key().to_string()).collect::<Vec<_>>();
        t.sort = Some(SortBy::Cpu);
        assert_eq!(keys(&t, &s), ["a", REST, "b"]);
        t.sort = Some(SortBy::Memory);
        assert_eq!(keys(&t, &s), ["a", "b", REST]);
        assert_eq!(keys(&t, &SystemSample { rest: None, ..s.clone() }), ["a", "b"], "none in a search");
        // Windows' own too, with its parts right under it.
        let s = |windows, rest| SystemSample { system: vec![app("p", windows)], system_use: (windows, 1), rest: Some(rest), ..s.clone() };
        assert_eq!(keys(&t, &s(30.0, 9.0)), ["a", "b", WINDOWS, REST]);
        t.sort = Some(SortBy::Cpu);
        assert_eq!(keys(&t, &s(30.0, 9.0)), [WINDOWS, "a", REST, "b"]);
        t.unfolded = true;
        for (windows, rest, want) in [(7.0, 9.0, ["a", REST, WINDOWS, "p", "b"]), (9.0, 7.0, ["a", WINDOWS, "p", REST, "b"]), (1.0, 2.0, ["a", "b", REST, WINDOWS, "p"])] {
            assert_eq!(keys(&t, &s(windows, rest)), want);
        }
    }

    #[test]
    fn history_keeps_sixty_points() {
        let mut h = History::default();
        for i in 0..70 {
            h.push(i as f32);
        }
        let pts = h.points(100.0);
        assert_eq!(pts.len(), 60);
        assert_eq!(pts[0], 0.10);
        assert_eq!(pts[59], 0.69);
    }

    #[test]
    fn rows_sent_again_for_a_search_never_move_the_graphs() {
        let mut h = Histories::default();
        let reading = |cpu: f32| SystemSample { cpu, reading: true, ..SystemSample::default() };
        h.record(&reading(10.0));
        h.record(&reading(20.0));
        // Typing in the search box: the same totals with other rows.
        for _ in 0..5 {
            h.record(&SystemSample { cpu: 20.0, reading: false, ..SystemSample::default() });
        }
        let pts = h.cpu.points(100.0);
        assert_eq!(pts[58], 0.10, "the graph didn't step on");
        assert_eq!(pts[59], 0.20);
    }

    #[test]
    fn first_reading_fills_the_whole_graph() {
        let mut h = History::default();
        h.push(42.0);
        let pts = h.points(100.0);
        assert_eq!(pts.len(), 60);
        assert!(pts.iter().all(|&p| p == 0.42));
    }

    #[test]
    fn rate_history_scales_to_its_peak_with_a_floor() {
        let mut h = History::default();
        h.push(0.0);
        h.push(10.0);
        assert_eq!(h.points(100.0)[58..], [0.0, 0.1], "peak below the floor uses the floor");
        h.push(400.0);
        assert_eq!(h.points(100.0)[57..], [0.0, 0.025, 1.0]);
    }

    #[test]
    fn the_list_scrolls_by_the_pixel_and_stops_at_the_ends() {
        // 12 rows, room for 5: at most 7 rows of scrolling.
        assert_eq!(rows_from(0.0, 12, 5), (0, 0.0, 0.0));
        assert_eq!(rows_from(ROW_H * 2.5, 12, 5), (2, ROW_H * 0.5, ROW_H * 2.5));
        assert_eq!(rows_from(-30.0, 12, 5), (0, 0.0, 0.0));
        assert_eq!(rows_from(ROW_H * 99.0, 12, 5), (7, 0.0, ROW_H * 7.0));
        // A list that fits doesn't move.
        assert_eq!(rows_from(ROW_H * 3.0, 4, 5), (0, 0.0, 0.0));
    }

    #[test]
    fn rows_fit_the_space_and_respect_the_cap() {
        assert_eq!(rows_that_fit(ROW_H * 6.0 + 1.0, 8), 6);
        assert_eq!(rows_that_fit(ROW_H * 6.0, 3), 3);
        assert_eq!(rows_that_fit(10.0, 8), 0);
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_tasks() {
        use crate::ui::painter::shot;
        if let Ok(code) = std::env::var("NP_LANG") {
            crate::i18n::apply(&code);
        }
        let row = |i: u32, name: &str, cpu, mem: u64| AppRow {
            key: name.to_lowercase(),
            display: name.into(),
            exe_path: Some(name.into()),
            procs: vec![ProcId { pid: i, create_time: 0 }],
            cpu,
            mem: mem * MIB,
            protected: false,
            admin: false,
            windows: false,
        };
        let apps = vec![row(1, "Browser", 6.2, 1240), row(2, "Photo editor", 3.8, 910), row(3, "Music", 0.9, 310), row(4, "Mail", 0.4, 220), row(5, "Notes", 0.1, 84)];
        let mut t = TaskPanel::new();
        for i in 0..60 {
            let w = |k: f32, base: f32, swing: f32| base + swing * ((i as f32 * k).sin() + (i as f32 * k * 2.3).sin());
            t.hist.cpu.push(w(0.31, 22.0, 8.0));
            t.hist.mem.push(w(0.05, 46.0, 1.5));
            t.hist.gpu.push(w(0.22, 18.0, 7.0));
            t.hist.disk.push(w(0.9, 3.0e6, 1.4e6));
            t.hist.net.push(w(0.6, 2.0e6, 0.9e6));
        }
        t.sample = Some(SystemSample { cpu: 23.0, mem_used: 7500 * MIB, mem_total: 16384 * MIB, gpu: Some(17.0), gpu_temp_c: Some(51), heat: Some(Heat::Known { celsius: 71.0, slowed: false }), npu: None, disk_bps: 3 * MIB, disk_busy: Some(4.0), net_down: 2 * MIB, net_up: 40 * 1024, apps, system: vec![row(9, "Windows services", 0.6, 640), row(10, "Windows Defender", 0.2, 210)], system_use: (1.4, 2300 * MIB), rest: Some(10.2), reading: true, past: Vec::new() });
        t.pointer = Some((60.0, 158.0));
        shot::tab(PanelId::TaskMgr, |p, area, hits| {
            for (name, glyph, c) in [
                ("Browser", '\u{E774}', Rgba(0x3B, 0x82, 0xF6, 0xFF)),
                ("Photo editor", '\u{E91B}', Rgba(0xA8, 0x55, 0xF7, 0xFF)),
                ("Music", '\u{E8D6}', Rgba(0xF9, 0x73, 0x55, 0xFF)),
                ("Mail", '\u{E715}', Rgba(0x0E, 0xA5, 0xA5, 0xFF)),
                ("Notes", '\u{E70B}', Rgba(0xEA, 0xB3, 0x08, 0xFF)),
            ] {
                t.icons.insert(name.into(), Some(shot::app_icon(p, 40, glyph, c)));
            }
            t.draw(p, area, hits);
        });
        // Hot, very hot and slowed, in °F, and a laptop with an AI chip too.
        let apps = t.sample.clone();
        let heat = |t: &mut TaskPanel, celsius, slowed| t.sample.as_mut().unwrap().heat = Some(Heat::Known { celsius, slowed });
        heat(&mut t, 84.0, false);
        t.sample.as_mut().unwrap().cpu = 93.0;
        t.sample.as_mut().unwrap().rest = Some(68.0);
        t.icons.clear();
        t.pointer = Some((470.0, 80.0));
        shot::tab_as("tab-taskmgr5-hot", PanelId::TaskMgr, |p, area, hits| {
            t.draw(p, area, hits);
            let r = t.heat_at.unwrap();
            t.pointer = Some((r.x + 5.0, r.y + 5.0));
            t.draw(p, area, &mut Vec::new());
        });
        heat(&mut t, 96.0, true);
        t.sample.as_mut().unwrap().net_down = 999 * 1024;
        t.units = TempUnit::Fahrenheit;
        shot::tab_as("tab-taskmgr6-slowed", PanelId::TaskMgr, |p, area, hits| t.draw(p, area, hits));
        t.sample.as_mut().unwrap().npu = Some(12.0);
        t.pointer = None;
        shot::tab_as("tab-taskmgr7-seven", PanelId::TaskMgr, |p, area, hits| t.draw(p, area, hits));
        (t.sample, t.units) = (apps, TempUnit::Auto);
        t.sample.as_mut().unwrap().heat = None;
        shot::tab_as("tab-taskmgr8-none", PanelId::TaskMgr, |p, area, hits| t.draw(p, area, hits));
        t.sample.as_mut().unwrap().heat = Some(Heat::Waiting);
        // For a look: a full memory, one meter's minutes, the end of the list.
        let full = |t: &mut TaskPanel| t.sample.as_mut().unwrap().mem_used = 14090 * MIB;
        full(&mut t);
        t.icons.clear();
        t.pointer = None;
        t.look = Some(Meter::Memory);
        shot::tab_as("tab-taskmgr2-meter", PanelId::TaskMgr, |p, area, hits| t.draw(p, area, hits));
        (t.look, t.scroll, t.unfolded) = (None, 999.0, true);
        t.sample.as_mut().unwrap().apps[4].admin = true;
        t.pointer = Some((470.0, 158.0));
        shot::tab_as("tab-taskmgr3-end", PanelId::TaskMgr, |p, area, hits| t.draw(p, area, hits));
        (t.scroll, t.pointer) = (ROW_H * 2.0, Some((476.0, 216.0)));
        shot::tab_as("tab-taskmgr4-lock", PanelId::TaskMgr, |p, area, hits| t.draw(p, area, hits));
    }
}
