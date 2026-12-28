//! The Find tab: a field; below it things to do and what was opened before,
//! or what is found, with the chosen one large beside the list.

use std::collections::{HashMap, HashSet};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DOWN, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

use super::index::Files;
use super::recent::Recent;
use super::shell::{Shell, show_in_folder};
use super::running::{Open, Opening, app_keys, launch_in_background, opening, windows_of};
use super::command::{self, Can, Do};
use super::{AppItem, Found, News, Target, pages, rank, with_windows};
use crate::clipboard::watch::{Payload, read_text, write};
use crate::config::{Rgba, data_dir};
use crate::controls::system;
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::jobs::habits::{Days, When};
use crate::focus;
use crate::tools::Take;
use crate::layout::RectF;
use crate::log;
use crate::net::url_encode;
use crate::panels::{Ctx, Panel, PanelId};
use crate::render::image::upload_pbgra;
use crate::taskbar::{pins, winwatch};
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const FIELD_H: f32 = 36.0;
const FIELD_GAP: f32 = 10.0;
const ROW_H: f32 = 30.0;
/// Things to do, while nothing is typed.
const START_COLUMNS: usize = 3;
const START_H: f32 = 42.0;
const START_GAP: f32 = 6.0;
/// What was opened before, as tiles under its name.
const RECENT_HEAD: f32 = 24.0;
const RECENT_COLUMNS: usize = 5;
/// The least a recent tile is high; they grow to fill the tab.
const RECENT_TILE: f32 = 46.0;
const FORGET: f32 = 20.0;
const ICON: f32 = 18.0;
/// The chosen result beside the list, and how much of the width it takes.
const CARD_PART: f32 = 0.42;
const CARD_ICON: f32 = 38.0;
const CARD_PAD: f32 = 16.0;
const BUTTON_H: f32 = 32.0;
/// Icons are kept at this size (px) and drawn smaller.
const ICON_PX: i32 = 48;
const MOST_ICONS: usize = 300;
const SHOW_W: f32 = 26.0;
/// Room in the field for a long path.
const MOST_TYPED: usize = 1024;
/// What Windows types for Ctrl+V.
const CTRL_V: char = '\u{16}';
const WEB: &str = "https://www.google.com/search?q=";

const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_APP: char = '\u{ECAA}';
const GLYPH_SETTINGS: char = '\u{E713}';
const GLYPH_FILE: char = '\u{E8A5}';
const GLYPH_WEB: char = '\u{E774}';
const GLYPH_FORGET: char = '\u{E711}';
const GLYPH_FOLDER: char = '\u{E838}';
const GLYPH_SUM: char = '\u{E8EF}';
const GLYPH_WINDOW: char = '\u{E737}';
const GLYPH_NEW: char = '\u{E710}';
const GLYPH_FOCUS: char = '\u{E7B3}';
const GLYPH_STOP: char = '\u{E71A}';
const GLYPH_SHOT: char = '\u{EF20}';
const GLYPH_TEXT: char = '\u{E8D2}';
const GLYPH_TASK: char = '\u{E73A}';
const GLYPH_NOTE: char = '\u{E70B}';
const GLYPH_ASK: char = '\u{E99A}';
const GLYPH_LOCK: char = '\u{E72E}';
/// An app's windows stand in from it.
const WINDOW_IN: f32 = 28.0;

#[derive(Clone, Debug, PartialEq)]
pub enum SearchAction {
    /// Type here.
    Focus,
    Open(usize),
    /// Open the folder a file is in, or a new window of an app.
    Show(usize),
    /// Take one, or all, off what was opened before.
    Forget(usize),
    ForgetAll,
    /// One of the things to do.
    Start(usize),
}

/// A thing to do while nothing is typed.
struct Start {
    glyph: char,
    label: String,
    /// What to type for it.
    typed: &'static str,
    /// None: its first words go into the field, and the rest is typed.
    does: Option<Do>,
}

#[derive(Default)]
pub struct SearchPanel {
    field: Field,
    apps: Vec<AppItem>,
    /// The files for what is typed (or was, until new ones come).
    files: Vec<String>,
    /// Windows' search can't be asked.
    no_files: bool,
    asked: u64,
    found: Vec<Found>,
    /// What was opened before; it stands in `found` while nothing is typed.
    recent: Recent,
    selected: usize,
    /// The arrows were used among what was opened before: until then none of
    /// it looks chosen.
    gone_to: bool,
    /// The web row was gone to on purpose: Enter may send the words there.
    /// The one that asks first and was asked: Enter again does it.
    sure: Option<Do>,
    web_meant: bool,
    /// The selected result couldn't be opened.
    failed: bool,
    /// How far the list is scrolled (DIP), the room it has, and the row that
    /// was selected when it was last drawn.
    scroll: f32,
    room: f32,
    seen: usize,
    rows: usize,
    icons: HashMap<String, ID2D1Bitmap1>,
    icons_asked: HashSet<String>,
    /// The open windows of the apps found, by app id, while Search is open.
    windows: HashMap<String, Open>,
    windows_asked: HashSet<String>,
    /// Programs the settings file adds to those with many windows.
    many: Vec<String>,
    /// What the commands have to do it with.
    can: Can,
    shell: Option<Shell>,
    index: Option<Files>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// How many rows of recent tiles fit in `room`, and how tall each is so that
/// they fill it; no taller than looks right.
fn recent_fit(room: f32) -> (usize, f32) {
    let rows = ((room / RECENT_TILE).floor() as usize).min(2);
    (rows, if rows == 0 { 0.0 } else { (room / rows as f32).min(64.0) })
}

/// How many rows of things to do there are in a list `h` high: one leaves
/// room for what was opened before.
fn start_rows(h: f32) -> usize {
    if h < 2.0 * (START_H + START_GAP) + RECENT_HEAD + RECENT_TILE { 1 } else { 2 }
}

/// A notch of the wheel: two rows.
const WHEEL_STEP: f32 = ROW_H * 2.0;

/// The scroll (DIP) that shows row `selected` whole among `room`, moving the
/// list no further than it must.
fn scroll_to_show(scroll: f32, selected: usize, room: f32) -> f32 {
    let (top, bottom) = (selected as f32 * ROW_H, (selected + 1) as f32 * ROW_H);
    if top < scroll {
        top
    } else if bottom > scroll + room {
        bottom - room
    } else {
        scroll
    }
}

/// The rows that show whole at `scroll`, as first and last.
fn whole_rows(scroll: f32, room: f32) -> (usize, usize) {
    let first = (scroll / ROW_H - 0.001).ceil().max(0.0) as usize;
    let end = ((scroll + room) / ROW_H + 0.001).floor() as usize;
    (first, end.saturating_sub(1).max(first))
}

/// Where an arrow or page key moves the selection.
fn moved(selected: usize, key: VIRTUAL_KEY, rows: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match key {
        VK_DOWN => (selected + 1).min(last),
        VK_UP => selected.saturating_sub(1),
        VK_NEXT => (selected + rows.max(1)).min(last),
        VK_PRIOR => selected.saturating_sub(rows.max(1)),
        _ => return None,
    })
}

/// The same among tiles, `columns` to a line.
fn moved_across(selected: usize, key: VIRTUAL_KEY, columns: usize, count: usize) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match key {
        VK_RIGHT => (selected + 1).min(last),
        VK_LEFT => selected.saturating_sub(1),
        VK_DOWN => if selected + columns <= last { selected + columns } else { selected },
        VK_UP => if selected >= columns { selected - columns } else { selected },
        _ => return None,
    })
}

/// Whose icon a result shows; settings and the web have a glyph.
fn icon_of(t: &Target) -> Option<String> {
    match t {
        Target::App(id) => Some(format!("shell:AppsFolder\\{id}")),
        Target::File(path) => Some(path.clone()),
        Target::Page(_) | Target::Web(_) | Target::Answer(_) | Target::Window(_) | Target::Do(_) => None,
    }
}

fn glyph_of(t: &Target) -> char {
    match t {
        Target::App(_) => GLYPH_APP,
        Target::Page(_) => GLYPH_SETTINGS,
        Target::File(_) => GLYPH_FILE,
        Target::Web(_) => GLYPH_WEB,
        Target::Answer(_) => GLYPH_SUM,
        Target::Window(_) => GLYPH_WINDOW,
        Target::Do(what) => match what {
            Do::Focus(_) => GLYPH_FOCUS,
            Do::StopFocus => GLYPH_STOP,
            Do::Task(_) => GLYPH_TASK,
            Do::Note(_) => GLYPH_NOTE,
            Do::Ask(_) => GLYPH_ASK,
            Do::Shot(Take::Text) => GLYPH_TEXT,
            Do::Shot(_) => GLYPH_SHOT,
            Do::Lock => GLYPH_LOCK,
            Do::Jobs(all) => all.first().map_or(GLYPH_FOCUS, crate::jobs::Job::glyph),
            Do::Maybe(j) => j.glyph(),
            Do::Habit(when, _) => when.glyph(),
            Do::Told => '\u{E946}',
        },
    }
}

/// Brings an already-running window of `id` to the front, or launches it
/// when it isn't running, is an app of many windows, or a `new` one is asked
/// for; all on a worker thread so pressing Enter never blocks the UI thread.
fn open_app(id: &str, name: &str, new: bool, many: &[String]) -> bool {
    if !pins::valid_app_id(id) {
        return false;
    }
    let (id, name, many) = (id.to_string(), name.to_string(), many.to_vec());
    launch_in_background(move || {
        let running = if new { Vec::new() } else { winwatch::enum_tasks() };
        match opening(&windows_of(&running, &app_keys(&id), &name), new, &many) {
            Opening::Activate(hwnd) => winwatch::activate(hwnd),
            Opening::Launch if !pins::launch_app(&id) => log::debug(&format!("search app launch failed: {id}")),
            Opening::Launch => {}
        }
    })
}

/// False when it couldn't be opened.
fn open(t: &Target, name: &str, new: bool, many: &[String]) -> bool {
    unsafe {
        // What opens may come to the front.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    match t {
        Target::App(id) => return open_app(id, name, new, many),
        Target::Window(h) => {
            // It may have closed since it was listed.
            if !winwatch::is_open(*h) {
                return false;
            }
            winwatch::activate(*h);
        }
        Target::File(path) => return pins::launch(path),
        Target::Page(address) => system::open(&pages::tool_path(address).unwrap_or_else(|| address.to_string())),
        Target::Web(words) => system::open(&format!("{WEB}{}", url_encode(words))),
        // Copied, or done, by `run`: it has the window the clipboard needs,
        // and tells the app.
        Target::Answer(_) | Target::Do(_) => return false,
    }
    true
}

/// False when the clipboard couldn't be had.
fn copy_answer(answer: &str, hwnd: windows::Win32::Foundation::HWND) -> bool {
    match write(hwnd, Payload::Text(answer), false) {
        Ok(()) => true,
        Err(e) => {
            log::debug(&format!("copying the answer failed: {e}"));
            false
        }
    }
}

impl SearchPanel {
    pub fn new() -> Self {
        Self { field: Field::with_room(MOST_TYPED), ..Self::default() }
    }

    fn look(&mut self) {
        self.asked += 1;
        if let Some(i) = &self.index {
            i.ask(self.asked, &self.field.text);
        }
        // Until the new files are there, the old ones that still fit stay.
        let text = self.field.text.clone();
        self.files.retain(|p| super::score(super::split_path(p).0, &text).is_some());
        self.selected = 0;
        (self.web_meant, self.gone_to, self.sure) = (false, false, None);
        self.refresh();
    }

    fn refresh(&mut self) {
        self.failed = false;
        // The same result stays selected when better ones come in above it.
        let was = self.found.get(self.selected).filter(|_| self.selected > 0).cloned();
        self.can.focused = focus::minutes_left().is_some();
        self.found = if self.shows_recent() {
            self.recent.list().to_vec()
        } else {
            let mut found = command::read(&self.field.text, &self.can);
            // "timer 10" is a timer now; focus is offered after it.
            if found.is_empty() || self.field.text.trim_start().to_lowercase().starts_with("timer") {
                found.splice(0..0, command::jobs(&self.field.text, &self.apps, &self.can, crate::calendar::remind::now()));
            }
            found.extend(with_windows(rank(&self.apps, &self.files, &self.field.text), &self.windows));
            found
        };
        self.selected = was.and_then(|w| self.found.iter().position(|f| *f == w)).unwrap_or(0);
        // Draw brings the selected one into view.
        self.seen = usize::MAX;
        self.want_windows();
        self.want_icons();
    }

    /// Asks which windows the apps found have open, once for each app while
    /// Search is open.
    fn want_windows(&mut self) {
        let Some(shell) = self.shell.as_ref().filter(|_| !self.shows_recent()) else { return };
        let mut ask = Vec::new();
        for f in &self.found {
            if let Target::App(id) = &f.target
                && self.windows_asked.insert(id.clone())
            {
                ask.push(AppItem { name: f.name.clone(), id: id.clone() });
            }
        }
        if !ask.is_empty() {
            shell.windows(ask, &self.many);
        }
    }

    fn forget_windows(&mut self) {
        self.windows.clear();
        self.windows_asked.clear();
    }

    fn is_running(&self, t: &Target) -> bool {
        matches!(t, Target::App(id) if self.windows.get(id).is_some_and(|o| o.running))
    }

    /// Nothing is typed.
    fn shows_recent(&self) -> bool {
        self.field.text.trim().is_empty()
    }

    fn want_icons(&mut self) {
        let Some(shell) = &self.shell else { return };
        if self.icons.len() > MOST_ICONS {
            self.icons.clear();
            self.icons_asked.clear();
        }
        for of in self.found.iter().filter_map(|f| icon_of(&f.target)) {
            if self.icons_asked.insert(of.clone()) {
                shell.icon(&of, ICON_PX);
            }
        }
    }

    fn run(&mut self, i: usize, show: bool, ctx: &Ctx) {
        let Some(f) = self.found.get(i).cloned() else { return };
        let opened = match &f.target {
            Target::File(path) if show => {
                show_in_folder(path);
                true
            }
            Target::Answer(answer) => copy_answer(answer, ctx.hwnd),
            Target::Do(Do::Told) => return,
            // The first Enter only turns it into a question.
            Target::Do(what) if what.asks() && self.sure.as_ref() != Some(what) => {
                (self.sure, self.selected) = (Some(what.clone()), i);
                return;
            }
            Target::Do(what) => {
                self.field.let_go();
                // Closed first: what follows may show on the closed island.
                ctx.tx.send(AppEvent::CloseIsland);
                ctx.tx.send(AppEvent::Do(what.clone()));
                return;
            }
            t => open(t, &f.name, show, &self.many),
        };
        self.selected = i;
        self.failed = !opened;
        if opened {
            // A window is gone by the next time: its app is kept.
            if let Some(kept) = self.found[..=i].iter().rev().find(|f| !matches!(f.target, Target::Window(_))) {
                self.recent.add(kept);
            }
            // The keyboard goes to what opens, not back to the window before.
            self.field.let_go();
            ctx.tx.send(AppEvent::CloseIsland);
        }
    }

    /// Enter: the selected result. The web row only when it was gone to: it
    /// may be there alone because the files haven't come yet, and a file's
    /// name is nobody else's business.
    fn enter(&mut self, show: bool, ctx: &Ctx) {
        if self.shows_recent() && !self.gone_to {
            // Nothing is typed and nothing is chosen.
        } else if self.waits_for_word() {
            self.web_meant = true;
        } else {
            self.run(self.selected, show, ctx);
        }
    }

    /// Enter was pressed once on something that asks first.
    fn is_sure(&self, f: &Found) -> bool {
        matches!(&f.target, Target::Do(d) if self.sure.as_ref() == Some(d))
    }

    /// The web row is selected only for want of others.
    fn waits_for_word(&self) -> bool {
        !self.web_meant && self.found.get(self.selected).is_some_and(|f| matches!(f.target, Target::Web(_)))
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let f = &self.found[i];
        let here = i == self.selected && !self.waits_for_word();
        if here {
            p.round_rect(r, 9.0, faint(theme.accent, 0x2A));
            p.side_mark(r, theme.accent);
        }
        let inner = if matches!(f.target, Target::Window(_)) { RectF { x: r.x + WINDOW_IN, w: r.w - WINDOW_IN, ..r } } else { r };
        let x = self.draw_icon(p, inner, f);
        hits.push(HitRegion { rect: r, action: Action::Search(SearchAction::Open(i)), drag: false });
        let mut right = r.x + r.w - 10.0;
        let button = match f.target {
            Target::File(_) if here => Some((GLYPH_FOLDER, 13.0)),
            _ => self.is_running(&f.target).then_some((GLYPH_NEW, 11.0)),
        };
        if let Some((glyph, size)) = button {
            let b = RectF { x: right - SHOW_W + 4.0, y: r.y, w: SHOW_W, h: r.h };
            p.icon(glyph, b, size, theme.text);
            hits.push(HitRegion { rect: b, action: Action::Search(SearchAction::Show(i)), drag: false });
            right = b.x - 4.0;
        }
        let st = TextStyle { size: 12.5, weight: if here { 600 } else { 400 }, color: theme.text, ..TextStyle::default() };
        p.text(f.shown_name(), RectF { x, y: r.y, w: (right - x).max(0.0), h: r.h }, &st);
    }

    /// The things to do while nothing is typed, the likeliest first.
    fn starts(&self) -> Vec<Start> {
        let start = |glyph, label: String, typed, does| Start { glyph, label, typed, does };
        let mut out = Vec::new();
        out.push(match focus::minutes_left() {
            Some(m) => start(GLYPH_STOP, trf("Stop focus, {} min left", &[&m]), "focus stop", Some(Do::StopFocus)),
            None => start(GLYPH_FOCUS, tr("Focus").into(), "focus 25", Some(Do::Focus(focus::USUAL))),
        });
        out.push(start(GLYPH_SHOT, tr("Screenshot").into(), "shot", Some(Do::Shot(Take::Area))));
        out.push(start(GLYPH_TEXT, tr("Copy text").into(), "copy text", Some(Do::Shot(Take::Text))));
        if self.can.task {
            out.push(start(GLYPH_TASK, tr("New task").into(), "todo ", None));
        }
        if self.can.note {
            out.push(start(GLYPH_NOTE, tr("New note").into(), "note ", None));
        }
        if let Some((name, _)) = self.can.ask {
            out.push(start(GLYPH_ASK, trf("Ask {}", &[&name]), "ask ", None));
        }
        out.push(start(GLYPH_SUM, tr("Work it out").into(), "10 km in miles", None));
        out.push(start(GLYPH_LOCK, tr("Lock the PC").into(), "lock", Some(Do::Lock)));
        out
    }

    fn draw_starts(&self, p: &mut Painter, list: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let w = (list.w - START_GAP * (START_COLUMNS - 1) as f32) / START_COLUMNS as f32;
        for (i, s) in self.starts().iter().take(START_COLUMNS * start_rows(list.h)).enumerate() {
            let (column, row) = ((i % START_COLUMNS) as f32, (i / START_COLUMNS) as f32);
            let r = RectF { x: list.x + column * (w + START_GAP), y: list.y + row * (START_H + START_GAP), w, h: START_H };
            p.card(r);
            p.light_as(r, 9.0);
            p.icon(s.glyph, RectF { x: r.x + 8.0, w: 26.0, ..r }, 16.0, theme.accent);
            let words = RectF { x: r.x + 42.0, w: r.w - 48.0, ..r };
            let st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
            p.text(&s.label, RectF { y: r.y + 5.0, h: 17.0, ..words }, &st);
            let typed = if s.typed.ends_with(' ') { format!("{}…", s.typed) } else { s.typed.to_string() };
            p.text(&typed, RectF { y: r.y + 22.0, h: 14.0, ..words }, &TextStyle { size: 11.0, weight: 400, color: theme.subtext, ..st });
            hits.push(HitRegion { rect: r, action: Action::Search(SearchAction::Start(i)), drag: false });
        }
    }

    /// The chosen result, large, with what can be done with it.
    fn draw_card(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let Some(f) = self.found.get(self.selected) else { return };
        p.card(r);
        let inner = RectF { x: r.x + CARD_PAD, y: r.y + CARD_PAD, w: r.w - 2.0 * CARD_PAD, h: r.h - 2.0 * CARD_PAD };
        // What a sentence was understood as is read in full before Enter.
        let sentence = matches!(&f.target, Target::Do(Do::Jobs(_) | Do::Habit(..)));
        let side = if sentence { 24.0 } else { CARD_ICON };
        let icon = RectF { w: side, h: side, ..inner };
        match icon_of(&f.target).and_then(|of| self.icons.get(&of)) {
            Some(bmp) => p.scaled_image(bmp, icon),
            None if matches!(f.target, Target::App(_)) => p.app_letter(icon, f.shown_name()),
            None => {
                p.round_rect(icon, side / 4.0, faint(theme.accent, 0x2A));
                p.icon(glyph_of(&f.target), icon, side / 2.0, theme.accent);
            }
        }
        let foot = RectF { y: inner.y + inner.h - BUTTON_H, h: BUTTON_H, ..inner };
        // The name on as many lines as there is room for, up to three.
        let big = TextStyle { size: if sentence { 13.0 } else { 15.0 }, weight: 600, color: theme.text, ..TextStyle::default() };
        let top = icon.y + side + if sentence { 6.0 } else { 10.0 };
        let detail = if self.failed {
            tr("Couldn't be opened")
        } else if self.is_sure(f) {
            tr("Press Enter again to do it")
        } else if self.waits_for_word() {
            tr("Press Enter twice to look it up on Google")
        } else if matches!(&f.target, Target::Do(d @ (Do::Jobs(_) | Do::Habit(..))) if !d.asks()) {
            ""
        } else {
            f.shown_detail()
        };
        let said = if detail.is_empty() { 0.0 } else { 18.0 };
        let room = (foot.y - 10.0 - said - top).max(0.0);
        let line = if sentence { 17.0 } else { 20.0 };
        let lines = ((room / line).floor()).min(if sentence { 5.0 } else { 3.0 });
        let mut y = top;
        if lines >= 1.0 {
            if let Some(l) = p.lines(f.shown_name(), inner.w, &big) {
                p.push_clip(RectF { y: top, h: lines * line, ..inner });
                p.draw_lines(&l, inner.x, top, theme.text);
                p.pop_clip();
                let used = (p.text_width(f.shown_name(), &big) / inner.w).ceil().clamp(1.0, lines);
                y = top + used * line + 2.0;
            }
        }
        if !detail.is_empty() && y + said <= foot.y {
            let st = TextStyle { size: 11.0, color: if self.failed { theme.accent } else { theme.subtext }, ..TextStyle::default() };
            // A longer hint than a line takes two.
            match p.lines(detail, inner.w, &st) {
                Some(l) => {
                    p.push_clip(RectF { y, h: (foot.y - 4.0 - y).min(32.0), ..inner });
                    p.draw_lines(&l, inner.x, y, st.color);
                    p.pop_clip();
                }
                None => p.text(detail, RectF { y, h: 16.0, ..inner }, &st),
            }
        }
        let first = match &f.target {
            Target::Answer(_) => tr("Copy"),
            Target::Do(Do::Told) => tr("OK"),
            Target::Do(_) if self.is_sure(f) => tr("Yes, do it"),
            Target::Do(Do::Habit(When::At { days: Days::Once(_), .. }, _)) => tr("Do it"),
            Target::Do(Do::Habit(..)) => tr("Keep it"),
            Target::Do(_) => tr("Do it"),
            _ => tr("Open"),
        };
        let second = match &f.target {
            Target::File(_) => Some(tr("Folder")),
            t if self.is_running(t) => Some(tr("New window")),
            _ => None,
        };
        let st = TextStyle { size: 12.5, weight: 600, color: p.ink_on(p.theme.accent), align: Align::Center, ..TextStyle::default() };
        let w = if second.is_some() { (foot.w - 6.0) / 2.0 } else { foot.w };
        let b = RectF { w, ..foot };
        p.round_rect(b, 9.0, theme.accent);
        p.light_as(b, 9.0);
        p.text(first, b, &st);
        hits.push(HitRegion { rect: b, action: Action::Search(SearchAction::Open(self.selected)), drag: false });
        if let Some(label) = second {
            let b = RectF { x: foot.x + w + 6.0, w, ..foot };
            p.round_rect(b, 9.0, faint(theme.text, 0x1C));
            p.light_as(b, 9.0);
            p.text(label, b, &TextStyle { weight: 600, color: theme.text, ..st });
            hits.push(HitRegion { rect: b, action: Action::Search(SearchAction::Show(self.selected)), drag: false });
        }
    }

    fn draw_recent(&self, p: &mut Painter, list: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let head = RectF { x: list.x + 9.0, w: list.w - 18.0, h: RECENT_HEAD, ..list };
        let st = TextStyle { size: 11.0, weight: 600, color: theme.subtext, ..TextStyle::default() };
        p.text(tr("Recent"), head, &st);
        p.text(tr("Clear"), head, &TextStyle { align: Align::Right, ..st });
        let clear_w = p.text_width(tr("Clear"), &st).ceil() + 18.0;
        let clear = RectF { x: head.x + head.w - clear_w + 9.0, w: clear_w, ..head };
        hits.push(HitRegion { rect: clear, action: Action::Search(SearchAction::ForgetAll), drag: false });
        let w = (list.w - START_GAP * (RECENT_COLUMNS - 1) as f32) / RECENT_COLUMNS as f32;
        let (rows, row_h) = recent_fit(list.h - RECENT_HEAD);
        for i in 0..self.found.len().min(rows * RECENT_COLUMNS) {
            let (column, row) = ((i % RECENT_COLUMNS) as f32, (i / RECENT_COLUMNS) as f32);
            let r = RectF { x: list.x + column * (w + START_GAP), y: list.y + RECENT_HEAD + row * row_h, w, h: row_h - 4.0 };
            self.draw_recent_tile(p, r, i, hits);
        }
    }

    fn draw_recent_tile(&self, p: &mut Painter, r: RectF, i: usize, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let f = &self.found[i];
        let here = i == self.selected && self.gone_to;
        if here {
            p.round_rect(r, 9.0, faint(theme.text, 0x24));
        }
        p.light_as(r, 9.0);
        let k = 22.0;
        let top = r.y + (r.h - k - 17.0) / 2.0;
        let icon = RectF { x: r.x + (r.w - k) / 2.0, y: top, w: k, h: k };
        match icon_of(&f.target).and_then(|of| self.icons.get(&of)) {
            Some(bmp) => p.scaled_image(bmp, icon),
            None if matches!(f.target, Target::App(_)) => p.app_letter(icon, f.shown_name()),
            None => p.icon(glyph_of(&f.target), icon, 18.0, theme.subtext),
        }
        let st = TextStyle { size: 11.0, color: theme.text, align: Align::Center, ..TextStyle::default() };
        let name = if i == self.selected && self.failed { tr("Couldn't be opened") } else { f.shown_name() };
        p.text(name, RectF { x: r.x + 5.0, y: top + k + 3.0, w: r.w - 10.0, h: 15.0 }, &st);
        hits.push(HitRegion { rect: r, action: Action::Search(SearchAction::Open(i)), drag: false });
        let forget = RectF { x: r.x + r.w - FORGET, y: r.y + 1.0, w: FORGET, h: FORGET };
        p.icon(GLYPH_FORGET, forget, 7.5, faint(theme.subtext, 0x90));
        hits.push(HitRegion { rect: forget, action: Action::Search(SearchAction::Forget(i)), drag: false });
    }

    /// Draws a row's icon; where its name starts.
    fn draw_icon(&self, p: &mut Painter, r: RectF, f: &Found) -> f32 {
        let icon = RectF { x: r.x + 9.0, y: r.y + (r.h - ICON) / 2.0, w: ICON, h: ICON };
        let color = p.theme.subtext;
        match icon_of(&f.target).and_then(|of| self.icons.get(&of)) {
            Some(bmp) => p.scaled_image(bmp, icon),
            None if matches!(f.target, Target::App(_)) => p.app_letter(icon, f.shown_name()),
            None => p.icon(glyph_of(&f.target), icon, 14.0, color),
        }
        icon.x + ICON + 10.0
    }
}

impl Panel for SearchPanel {
    fn id(&self) -> PanelId {
        PanelId::Search
    }

    fn on_near(&mut self, ctx: &mut Ctx) {
        if self.shell.is_none() {
            self.shell.insert(Shell::start(ctx.tx.clone())).apps();
        }
    }

    fn prepare(&mut self, _ctx: &mut Ctx) {
        if !self.recent.is_loaded() {
            self.recent = Recent::load(data_dir().join("search.json"));
        }
    }
    fn on_open(&mut self, ctx: &mut Ctx) {
        let shell = self.shell.get_or_insert_with(|| Shell::start(ctx.tx.clone()));
        // Apps may have been installed since; the old list serves meanwhile.
        shell.apps();
        self.many = ctx.cfg.search.new_window.clone();
        let has = |id: PanelId| ctx.cfg.panels.iter().any(|p| p == id.config_name());
        self.can = Can { task: has(PanelId::Todo), note: has(PanelId::Notes), ask: command::assistant(&ctx.cfg.ai), focused: false, timer: has(PanelId::Widgets), remind: has(PanelId::Calendar) };
        self.sure = None;
        self.forget_windows();
        self.index.get_or_insert_with(|| Files::start(ctx.tx.clone()));
        self.prepare(ctx);
        self.refresh();
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.field.release();
        self.field.text.clear();
        self.files.clear();
        self.found.clear();
        self.forget_windows();
        self.selected = 0;
        self.gone_to = false;
        self.scroll = 0.0;
        self.seen = 0;
        // Answers still on their way are for a search that is over.
        self.asked += 1;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let bar = RectF { h: FIELD_H, ..area };
        p.card(bar);
        p.light_as(bar, 9.0);
        let mark = RectF { w: FIELD_H, ..bar };
        p.round_rect(mark, 10.0, if self.field.active() { theme.accent } else { faint(theme.accent, 0x2A) });
        p.icon(GLYPH_SEARCH, mark, 16.0, if self.field.active() { p.ink_on(theme.accent) } else { theme.accent });
        self.field.draw(p, RectF { x: bar.x + FIELD_H + 12.0, w: bar.w - FIELD_H - 22.0, ..bar }, tr("Find it, work it out or get it done"), 15.0);
        hits.push(HitRegion { rect: bar, action: Action::Search(SearchAction::Focus), drag: false });
        let list = RectF { y: area.y + FIELD_H + FIELD_GAP, h: area.h - FIELD_H - FIELD_GAP, ..area };
        if self.shows_recent() {
            self.draw_starts(p, list, hits);
            let taken = start_rows(list.h) as f32 * (START_H + START_GAP) + 4.0;
            let rest = RectF { y: list.y + taken, h: (list.h - taken).max(0.0), ..list };
            if self.no_files {
                let st = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
                p.text(tr("Windows' search isn't running, so files are left out"), RectF { h: RECENT_HEAD, ..rest }, &st);
            } else if !self.found.is_empty() && recent_fit(rest.h - RECENT_HEAD).0 > 0 {
                self.draw_recent(p, rest, hits);
            }
            return;
        }
        self.rows = ((list.h / ROW_H).floor() as usize).max(1);
        if self.found.is_empty() {
            let about = if self.no_files { tr("Windows' search isn't running, so files are left out") } else { tr("Nothing is at that place") };
            p.empty(list, tr("Nothing found"), about);
            return;
        }
        let card = (list.w * CARD_PART).floor();
        self.draw_card(p, RectF { x: list.x + list.w - card, w: card, ..list }, hits);
        let list = RectF { w: list.w - card - 10.0, ..list };
        let content = self.found.len() as f32 * ROW_H;
        self.room = list.h;
        if self.seen != self.selected {
            self.scroll = scroll_to_show(self.scroll, self.selected, list.h);
            self.seen = self.selected;
        }
        self.scroll = self.scroll.clamp(0.0, (content - list.h).max(0.0));
        crate::ui::scroll::report(list, self.scroll, content, false, WHEEL_STEP);
        let first = (self.scroll / ROW_H) as usize;
        let into = self.scroll - first as f32 * ROW_H;
        // A row half scrolled out is drawn and clicked only where it shows.
        p.push_clip(list);
        for (k, i) in (first..self.found.len()).take(self.rows + 2).enumerate() {
            let at = RectF { y: list.y + k as f32 * ROW_H - into, h: ROW_H, ..list };
            let before = hits.len();
            self.draw_row(p, at, i, hits);
            for h in &mut hits[before..] {
                let (top, bottom) = (h.rect.y.max(list.y), (h.rect.y + h.rect.h).min(list.y + list.h));
                h.rect = RectF { y: top, h: (bottom - top).max(0.0), ..h.rect };
            }
        }
        p.pop_clip();
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Search(a) = a else { return false };
        match a {
            SearchAction::Focus => self.field.focus(ctx.hwnd),
            SearchAction::Open(i) => self.run(*i, false, ctx),
            SearchAction::Show(i) => self.run(*i, true, ctx),
            SearchAction::Forget(i) => {
                if let Some(f) = self.found.get(*i) {
                    self.recent.forget(&f.target);
                    self.refresh();
                }
            }
            SearchAction::Start(i) => {
                let Some(s) = self.starts().into_iter().nth(*i) else { return false };
                match s.does {
                    Some(what) => {
                        self.field.let_go();
                        ctx.tx.send(AppEvent::CloseIsland);
                        ctx.tx.send(AppEvent::Do(what));
                    }
                    None => {
                        self.field.focus(ctx.hwnd);
                        self.field.text = s.typed.into();
                        self.look();
                    }
                }
            }
            SearchAction::ForgetAll => {
                self.recent.clear();
                self.refresh();
            }
        }
        true
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        match c {
            '\r' => self.enter(false, ctx),
            // Ctrl+Enter.
            '\n' => self.enter(true, ctx),
            CTRL_V => {
                if !read_text(ctx.hwnd).is_some_and(|t| self.field.paste(&t)) {
                    return false;
                }
                self.look();
            }
            '\u{1b}' if self.field.text.is_empty() => ctx.tx.send(AppEvent::CloseIsland),
            _ => {
                let (before, chosen) = (self.field.text.clone(), self.field.all_selected());
                self.field.type_char(c);
                if self.field.text == before {
                    // Ctrl+A only marks the text: a redraw, no new search.
                    return self.field.all_selected() != chosen;
                }
                self.look();
            }
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        let to = if self.shows_recent() { moved_across(self.selected, key, RECENT_COLUMNS, self.found.len()) } else { moved(self.selected, key, self.rows, self.found.len()) };
        let Some(to) = to else { return false };
        // The first press shows where the arrows start.
        let to = if self.shows_recent() && !std::mem::replace(&mut self.gone_to, true) { 0 } else { to };
        self.selected = to;
        (self.web_meant, self.failed) = (true, false);
        true
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    /// The list glides, and the selection stays among the rows on view.
    fn set_scroll(&mut self, offset: f32) {
        self.scroll = offset;
        if self.found.is_empty() {
            return;
        }
        let (first, last) = whole_rows(offset, self.room);
        let to = self.selected.clamp(first, last.min(self.found.len() - 1));
        if to != self.selected {
            self.selected = to;
            (self.web_meant, self.failed) = (true, false);
        }
        self.seen = self.selected;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.shows_recent() {
            return false;
        }
        // Without animations the wheel moves the selection, a row a notch.
        let key = if delta > 0 { VK_UP } else { VK_DOWN };
        let to = moved(self.selected, key, self.rows, self.found.len());
        let changed = to.is_some_and(|t| t != self.selected);
        self.selected = to.unwrap_or(self.selected);
        if changed {
            (self.web_meant, self.failed) = (true, false);
        }
        changed
    }

    fn holds_open(&self) -> bool {
        self.field.has_keyboard()
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        let AppEvent::Search(news) = e else { return false };
        match news {
            News::Apps(list) => {
                self.apps = list.clone();
                self.refresh();
            }
            News::Files { asked, paths } => {
                if *asked != self.asked {
                    return false;
                }
                self.no_files = paths.is_none();
                self.files = paths.clone().unwrap_or_default();
                self.refresh();
            }
            News::Windows(list) => {
                // Ones asked for before Search closed are out of date.
                self.windows.extend(list.iter().filter(|(id, _)| self.windows_asked.contains(id)).cloned());
                self.refresh();
            }
            News::Icon { of, size, pixels } => match upload_pbgra(ctx.dev, size.0, size.1, pixels) {
                Ok(bmp) => {
                    self.icons.insert(of.clone(), bmp);
                }
                Err(e) => log::debug(&format!("search icon failed: {e}")),
            },
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_fits_in_the_field_whole() {
        let path = format!("C:/{}report.pdf", "a long folder name/".repeat(12));
        let mut s = SearchPanel::new();
        assert!(s.field.paste(&path));
        assert_eq!(s.field.text, path);
    }

    #[test]
    fn a_small_island_keeps_one_row_of_things_to_do_and_no_half_tiles() {
        assert_eq!((start_rows(218.0), start_rows(150.0)), (2, 1));
        assert_eq!(recent_fit(94.0).0, 2);
        assert_eq!((recent_fit(60.0).0, recent_fit(20.0).0), (1, 0));
    }

    #[test]
    fn the_selected_row_is_always_on_view() {
        // Rows are 30 high and the list shows 90 (three rows).
        assert_eq!(scroll_to_show(0.0, 0, 90.0), 0.0);
        assert_eq!(scroll_to_show(0.0, 2, 90.0), 0.0);
        assert_eq!(scroll_to_show(0.0, 5, 90.0), 90.0);
        assert_eq!(scroll_to_show(120.0, 1, 90.0), 30.0);
        assert_eq!(scroll_to_show(30.0, 2, 90.0), 30.0);
        assert_eq!(whole_rows(0.0, 90.0), (0, 2));
        assert_eq!(whole_rows(45.0, 90.0), (2, 3));
    }

    #[test]
    fn keys_move_the_selection_and_stop_at_the_ends() {
        assert_eq!(moved(0, VK_DOWN, 5, 3), Some(1));
        assert_eq!(moved(2, VK_DOWN, 5, 3), Some(2));
        assert_eq!(moved(0, VK_UP, 5, 3), Some(0));
        assert_eq!(moved(1, VK_NEXT, 5, 12), Some(6));
        assert_eq!(moved(0, VK_DOWN, 5, 0), None);
        assert_eq!(moved(0, VIRTUAL_KEY(0x41), 5, 3), None);
    }

    #[test]
    fn arrows_move_among_the_tiles_and_stop_at_the_edges() {
        assert_eq!(moved_across(1, VK_RIGHT, 5, 10), Some(2));
        assert_eq!(moved_across(0, VK_LEFT, 5, 10), Some(0));
        assert_eq!(moved_across(1, VK_DOWN, 5, 10), Some(6));
        assert_eq!(moved_across(3, VK_DOWN, 5, 7), Some(3));
        assert_eq!(moved_across(6, VK_UP, 5, 7), Some(1));
        assert_eq!(moved_across(9, VK_RIGHT, 5, 10), Some(9));
        assert_eq!(moved_across(0, VK_DOWN, 5, 0), None);
    }

    #[test]
    fn a_typed_command_comes_first_and_the_measure_is_worked_out() {
        let mut s = SearchPanel::new();
        s.field.text = "focus 45".into();
        s.look();
        assert_eq!(s.found[0].target, Target::Do(Do::Focus(45)));
        s.field.text = "5 ft to cm".into();
        s.look();
        assert!(s.found[0].name == "= 152.4 cm" && s.found[0].target == Target::Answer("152.4".into()));
    }

    #[test]
    fn what_asks_first_waits_for_a_second_yes() {
        let mut s = SearchPanel::new();
        s.field.text = "restart".into();
        s.look();
        let Target::Do(what) = s.found[0].target.clone() else { panic!("{:?}", s.found[0]) };
        assert!(what.asks() && !s.is_sure(&s.found[0]));
        s.sure = Some(what);
        assert!(s.is_sure(&s.found[0]));
        s.look();
        assert!(!s.is_sure(&s.found[0]), "typing takes it back");
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_jobs() {
        let mut s = SearchPanel::new();
        s.apps = ["Brave", "YouTube Music", "Notepad"].map(|n| AppItem { name: n.into(), id: n.into() }).to_vec();
        s.can = Can { timer: true, remind: true, ..Can::default() };
        for (name, text, yes) in [
            ("jobs-a", "open brave and youtube music, volume 30", false),
            ("jobs-b", "wifi off", true),
            ("jobs-c", "brigtness", false),
            ("jobs-d", "at 10 pm turn on night light", false),
            ("jobs-e", "every day at 11 pm shut down", false),
        ] {
            s.field.text = text.into();
            s.look();
            if let (true, Some(Found { target: Target::Do(d), .. })) = (yes, s.found.first()) {
                s.sure = Some(d.clone());
            }
            crate::ui::painter::shot::tab_as(name, PanelId::Search, |p, area, hits| s.draw(p, area, hits));
        }
    }

    #[test]
    fn only_what_there_is_a_tab_for_is_offered() {
        let mut s = SearchPanel::new();
        assert!(s.starts().iter().all(|t| !t.typed.starts_with("todo") && !t.typed.starts_with("ask")));
        s.can = Can { task: true, note: true, ask: Some(("Claude", "https://claude.ai/new?q=")), ..Can::default() };
        assert_eq!(s.starts().iter().filter(|t| t.does.is_none()).count(), 4);
    }

    fn opened(names: &[&str]) -> SearchPanel {
        let mut s = SearchPanel::new();
        for n in names.iter().rev() {
            s.recent.add(&Found { name: n.to_string(), detail: String::new(), target: Target::File(format!("D:\\{n}")) });
        }
        s.refresh();
        s
    }

    #[test]
    fn what_was_opened_shows_until_something_is_typed() {
        let mut s = opened(&["b.txt", "a.txt"]);
        assert_eq!(s.found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["b.txt", "a.txt"]);
        s.field.text = "bluetooth".into();
        s.look();
        assert!(s.found.iter().all(|f| f.name != "b.txt"));
        s.field.text.clear();
        s.look();
        assert_eq!(s.found.len(), 2);
    }

    #[test]
    fn nothing_opened_before_looks_chosen_until_the_arrows_are_used() {
        let mut s = opened(&["b.txt", "a.txt"]);
        assert!(!s.gone_to);
        s.gone_to = true;
        s.look();
        assert!(!s.gone_to, "typing takes it back");
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_search_recent() {
        let mut s = opened(&["Holiday plan.docx", "Photos", "Song.mp3"]);
        s.recent.add(&Found { name: "Spotify".into(), detail: String::new(), target: Target::App("Spotify".into()) });
        s.refresh();
        crate::ui::painter::shot::tab_as("tab-recent", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
        (s.gone_to, s.selected) = (true, 1);
        crate::ui::painter::shot::tab_as("tab-recent-chosen", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }

    /// Run with NP_SHOTS set to look at it.
    #[test]
    fn ten_fit_and_each_can_be_opened_or_taken_off() {
        let names = ["Holiday plan.docx", "A file with quite a long name that has to be cut somewhere.pdf", "Budget.xlsx", "Photos", "Song.mp3", "Notes.txt", "Invoice.pdf", "Report.docx", "Slides.pptx", "Plan.png"];
        let mut s = opened(&names);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("search-recent", 520, 264, |p| s.draw(p, RectF { x: 0.0, y: 0.0, w: 520.0, h: 264.0 }, &mut hits));
        let has = |a: SearchAction| hits.iter().any(|h| matches!(&h.action, Action::Search(b) if *b == a));
        assert!(has(SearchAction::Open(9)) && has(SearchAction::Forget(9)) && has(SearchAction::ForgetAll));
        assert!(hits.iter().all(|h| h.rect.y + h.rect.h <= 264.0));
    }

    #[test]
    fn the_web_row_is_only_meant_when_gone_to() {
        let mut s = SearchPanel::new();
        s.field.text = "my salary".into();
        s.look();
        assert!(s.found.len() == 1 && s.waits_for_word());
        s.web_meant = true;
        assert!(!s.waits_for_word());
        // Typing on takes it back; a file needs no second word.
        s.look();
        assert!(s.waits_for_word());
        s.files = vec!["D:\\my salary.xlsx".into()];
        s.refresh();
        assert!(!s.waits_for_word());
    }

    #[test]
    fn typing_finds_at_once_and_late_answers_are_dropped() {
        let mut s = SearchPanel::new();
        s.apps = vec![AppItem { name: "Notepad".into(), id: "n".into() }];
        s.field.text = "note".into();
        s.look();
        assert_eq!(s.found[0].name, "Notepad");
        s.files = vec!["D:\\notes.txt".into(), "D:\\other.txt".into()];
        s.look();
        assert_eq!(s.files, ["D:\\notes.txt"]);
        assert_eq!(s.asked, 2);
    }

    /// Run with NP_SHOTS set to look at it.
    #[test]
    fn a_running_app_lists_its_windows_and_offers_a_new_one() {
        let mut s = SearchPanel::new();
        s.apps = vec![AppItem { name: "Visual Studio Code".into(), id: "code".into() }, AppItem { name: "Visual Studio".into(), id: "vs".into() }];
        s.windows.insert("code".into(), Open { running: true, listed: vec![(7, "main.rs - Browline".into()), (8, String::new())] });
        s.field.text = "visual".into();
        s.look();
        let at = s.found.iter().position(|f| f.target == Target::App("code".into())).unwrap();
        assert_eq!(s.found[at + 1].target, Target::Window(7));
        assert_eq!((s.selected, s.found.len()), (0, 5), "two apps, two windows and the web");
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("search-windows", 528, 198, |p| s.draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 198.0 }, &mut hits));
        let plus = |i| hits.iter().any(|h| matches!(h.action, Action::Search(SearchAction::Show(n)) if n == i));
        assert!(plus(at) && !plus(at + 1) && !plus(if at == 0 { 3 } else { 0 }), "only the app that runs");
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_search() {
        let mut s = opened(&["Holiday plan.docx", "Budget.xlsx", "Photos", "Evening.mp3", "Notes.txt", "Invoice.pdf", "Report.docx", "Slides.pptx"]);
        s.can = Can { ask: command::assistant(&crate::config::AiCfg::default()), ..Can::default() };
        crate::ui::painter::shot::tab(PanelId::Search, |p, area, hits| s.draw(p, area, hits));
        s.files = vec!["D:\\Trip\\Holiday plan.docx".into(), "D:\\Trip\\Old\\Holiday photos.zip".into(), "D:\\Family\\Holiday budget.xlsx".into()];
        s.field.text = "holiday".into();
        s.refresh();
        crate::ui::painter::shot::tab_as("tab-search-found", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
        s.field.text = "focus 45".into();
        s.look();
        crate::ui::painter::shot::tab_as("tab-search-focus", PanelId::Search, |p, area, hits| s.draw(p, area, hits));
    }
}
