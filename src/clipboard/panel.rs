//! The clipboard panel: a scrolling strip of cards (text, links, pictures,
//! files) with tabs, search, pin, delete, copy back and drag out.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Ole::DROPEFFECT_COPY;
use windows::Win32::System::SystemInformation::GetTickCount64;

use super::dragout::{self, DragPayload};
use super::imaging;
use crate::i18n::{tr, trf};
use super::store::{ClipItem, ClipKind, ClipStore, MAX_IMAGE_BYTES, MAX_IMAGE_DIR_BYTES, accept_text, classify_text, prune_images};
use super::thumbs::{Source, Thumbs};
use super::watch::{self, Captured, Payload};
use crate::config::Rgba;
use crate::events::AppEvent;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::field::Field;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const HEAD_H: f32 = 30.0;
const TABS_H: f32 = 26.0;
/// A copy's line in the list.
const CARD_H: f32 = 46.0;
const CARD_GAP: f32 = 5.0;
/// Between pictures in the grid.
const TILE_GAP: f32 = 8.0;
const TILE_R: f32 = 10.0;
/// From this width on there are four pictures in a row, not three.
const FOUR_FROM: f32 = 460.0;
/// A picture loses at most this part of a side to fill its tile; else it
/// shows whole on the tile.
const MOST_CUT: f32 = 0.2;
const SAVE_EVERY_MS: u64 = 1000;
/// How long the bin waits for the confirming second click.
const CLEAR_CONFIRM_MS: u64 = 3000;
const DANGER: Rgba = Rgba(0xFF, 0x45, 0x3A, 0xFF);
const WHEEL_STEP: f32 = 60.0;

const GLYPH_TEXT: char = '\u{E8A5}';
const GLYPH_LINK: char = '\u{E71B}';
const GLYPH_IMAGE: char = '\u{EB9F}';
const GLYPH_FILES: char = '\u{E8B7}';
const GLYPH_PIN: char = '\u{E718}';
/// "Blocked": keep no more copies from this app.
const GLYPH_SKIP_APP: char = '\u{E733}';
const GLYPH_PINNED: char = '\u{E840}';
const GLYPH_DELETE: char = '\u{E74D}';
const GLYPH_SEARCH: char = '\u{E721}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_RECORD: char = '\u{E768}';
const GLYPH_EMPTY: char = '\u{E77F}';
const GLYPH_LOCK: char = '\u{E72E}';

const TABS: [(&str, Option<ClipKind>); 5] = [
    (k!("All"), None),
    (k!("Text"), Some(ClipKind::Text)),
    (k!("Links"), Some(ClipKind::Link)),
    (k!("Images"), Some(ClipKind::Image)),
    (k!("Files"), Some(ClipKind::Files)),
];

#[derive(Clone, Debug, PartialEq)]
pub enum ClipAction {
    Tab(Option<ClipKind>),
    FocusSearch,
    Copy(u64),
    Pin(u64, bool),
    Delete(u64),
    ClearUnpinned,
    TogglePause,
    /// Keep no more copies from the app item `0` came from.
    SkipApp(u64),
    DragStart(u64),
}

/// Short "how long ago" for a card footer.
pub fn relative_time(now_ms: i64, at_ms: i64) -> String {
    let s = (now_ms - at_ms).max(0) / 1000;
    match s {
        0..60 => tr("now").into(),
        60..3600 => trf("{}m", &[&(s / 60)]),
        3600..86_400 => trf("{}h", &[&(s / 3600)]),
        _ => trf("{}d", &[&(s / 86_400)]),
    }
}

/// How many pictures stand side by side in a list `w` wide.
fn columns(w: f32) -> usize {
    if w >= FOUR_FROM { 4 } else { 3 }
}

/// A picture's tile: as wide as the row allows, in a screen's shape.
fn tile_size(w: f32, columns: usize) -> (f32, f32) {
    let one = (w - TILE_GAP * (columns - 1) as f32) / columns as f32;
    (one, (one * 0.625).round())
}

fn tile_at(list: RectF, scroll: f32, i: usize, columns: usize, (w, h): (f32, f32)) -> RectF {
    RectF { x: list.x + (i % columns) as f32 * (w + TILE_GAP), y: list.y - scroll + (i / columns) as f32 * (h + TILE_GAP), w, h }
}

/// Where a picture goes on its tile: all over it when little is cut off by
/// that, else whole in the middle.
fn fitted((w, h): (f32, f32), r: RectF) -> RectF {
    if w <= 0.0 || h <= 0.0 {
        return r;
    }
    let (fill, whole) = ((r.w / w).max(r.h / h), (r.w / w).min(r.h / h));
    if whole >= fill * (1.0 - MOST_CUT) {
        return r;
    }
    let (w, h) = ((w * whole).max(2.0), (h * whole).max(2.0));
    RectF { x: r.x + (r.w - w) / 2.0, y: r.y + (r.h - h) / 2.0, w, h }
}

fn under(tiles: &[(u64, RectF)], at: Option<(f32, f32)>) -> Option<u64> {
    let (x, y) = at?;
    tiles.iter().find(|(_, r)| r.contains(x, y)).map(|(id, _)| *id)
}

/// Where a copy's small picture comes from, if it has one.
fn source(it: &ClipItem) -> Option<Source> {
    if it.private {
        return None;
    }
    match it.kind {
        ClipKind::Image => it.image_file.as_ref().map(|f| Source::Picture(dir().join("images").join(f))),
        ClipKind::Files => it.files.first().cloned().map(Source::File),
        ClipKind::Text | ClipKind::Link => None,
    }
}

/// The bin clears only on a second click made soon after the first.
pub fn clear_confirmed(armed_at: Option<u64>, now: u64) -> bool {
    armed_at.is_some_and(|t| now.saturating_sub(t) <= CLEAR_CONFIRM_MS)
}

/// The host of a link, for the card's headline.
pub fn link_host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.strip_prefix("www.").unwrap_or(host)
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn tick_ms() -> u64 {
    unsafe { GetTickCount64() }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn dir() -> PathBuf {
    let d = crate::config::data_dir().join("clipboard");
    let _ = std::fs::create_dir_all(d.join("images"));
    d
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

pub struct ClipPanel {
    store: ClipStore,
    next_id: u64,
    tab: Option<ClipKind>,
    search: Field,
    paused: bool,
    scroll: f32,
    thumbs: Thumbs,
    /// The pointer, for the buttons on a picture.
    pointer: Option<(f32, f32)>,
    /// The pictures on view, and the one under the pointer.
    tiles: Vec<(u64, RectF)>,
    over: Option<u64>,
    dirty: bool,
    last_save: u64,
    max_items: usize,
    /// When the bin was clicked once; a second click soon after clears.
    clear_armed: Option<u64>,
}

impl ClipPanel {
    pub fn new() -> Self {
        let max = crate::config::ClipboardCfg::default().max_items;
        let store = ClipStore::load(&dir().join("history.json"), max);
        let next_id = store.items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        ClipPanel {
            store,
            next_id,
            tab: None,
            search: Field::default(),
            paused: false,
            scroll: 0.0,
            thumbs: Thumbs::default(),
            pointer: None,
            tiles: Vec::new(),
            over: None,
            dirty: false,
            last_save: 0,
            max_items: max,
            clear_armed: None,
        }
    }

    fn save(&mut self, force: bool) {
        if !self.dirty || (!force && tick_ms().saturating_sub(self.last_save) < SAVE_EVERY_MS) {
            return;
        }
        if let Err(e) = self.store.save(&dir().join("history.json")) {
            log::debug(&format!("clipboard save failed: {e}"));
            return;
        }
        self.dirty = false;
        self.last_save = tick_ms();
    }

    fn delete_files(&mut self, files: Vec<String>) {
        let images = dir().join("images");
        for f in files {
            let _ = std::fs::remove_file(images.join(&f));
        }
    }

    /// Keeps the picture folder under its size cap.
    fn prune_image_dir(&mut self) {
        let images = dir().join("images");
        let sizes: Vec<(String, u64, bool, i64)> = self
            .store
            .items
            .iter()
            .filter_map(|i| {
                let f = i.image_file.clone()?;
                let len = std::fs::metadata(images.join(&f)).map(|m| m.len()).unwrap_or(0);
                Some((f, len, i.pinned, i.at_ms))
            })
            .collect();
        for f in prune_images(&sizes, MAX_IMAGE_DIR_BYTES) {
            if let Some(i) = self.store.items.iter().find(|i| i.image_file.as_deref() == Some(f.as_str())) {
                let id = i.id;
                self.store.remove(id);
            }
            let _ = std::fs::remove_file(images.join(&f));
        }
    }

    fn item(&self, id: u64, kind: ClipKind) -> ClipItem {
        ClipItem { id, kind, text: None, files: vec![], image_file: None, pinned: false, at_ms: now_unix_ms(), private: false, app: None }
    }

    fn capture(&mut self, c: Captured, private: bool, app: Option<String>) {
        let id = self.next_id;
        let item = match c {
            Captured::Files(files) => ClipItem { files, ..self.item(id, ClipKind::Files) },
            Captured::Text(t) if accept_text(&t) => ClipItem { kind: classify_text(&t), text: Some(t), ..self.item(id, ClipKind::Text) },
            Captured::Text(_) => return,
            Captured::Image(bytes) => {
                let png = match imaging::to_png(&bytes) {
                    Ok(p) if p.len() <= MAX_IMAGE_BYTES => p,
                    Ok(_) => return,
                    Err(e) => {
                        log::debug(&format!("clipboard image skipped: {e}"));
                        return;
                    }
                };
                let name = format!("{id}.png");
                if let Err(e) = std::fs::write(dir().join("images").join(&name), &png) {
                    log::debug(&format!("clipboard image save failed: {e}"));
                    return;
                }
                ClipItem { image_file: Some(name), ..self.item(id, ClipKind::Image) }
            }
        };
        self.next_id += 1;
        let dropped = self.store.add(ClipItem { private, app, ..item });
        self.delete_files(dropped);
        self.prune_image_dir();
        self.scroll = 0.0;
        self.dirty = true;
        self.save(false);
    }

    /// Puts an item back on the clipboard; true when it worked.
    fn copy_back(&mut self, id: u64, hwnd: HWND) -> bool {
        let Some(item) = self.store.items.iter().find(|i| i.id == id).cloned() else { return false };
        let res = match item.kind {
            ClipKind::Text | ClipKind::Link => watch::write(hwnd, Payload::Text(item.text.as_deref().unwrap_or("")), item.private),
            ClipKind::Files => watch::write(hwnd, Payload::Files(&item.files), item.private),
            ClipKind::Image => {
                let Some(f) = &item.image_file else { return false };
                match std::fs::read(dir().join("images").join(f)) {
                    Ok(png) => match imaging::png_to_dib(&png) {
                        Ok(dib) => watch::write(hwnd, Payload::Image { png: &png, dib: &dib }, item.private),
                        Err(e) => Err(e),
                    },
                    Err(e) => {
                        log::debug(&format!("clipboard image missing: {e}"));
                        return false;
                    }
                }
            }
        };
        if let Err(e) = res {
            log::debug(&format!("copy back failed: {e}"));
            return false;
        }
        // Bump to the top.
        if let Some(pos) = self.store.items.iter().position(|i| i.id == id) {
            let mut it = self.store.items.remove(pos);
            it.at_ms = now_unix_ms();
            self.store.items.insert(0, it);
            self.dirty = true;
            self.save(false);
        }
        true
    }

    fn drag_out(&mut self, id: u64) {
        let Some(item) = self.store.items.iter().find(|i| i.id == id).cloned() else { return };
        let image_path: Vec<String> =
            item.image_file.iter().map(|f| dir().join("images").join(f).to_string_lossy().into_owned()).collect();
        let res = match item.kind {
            ClipKind::Text | ClipKind::Link => dragout::drag(DragPayload::Text(item.text.as_deref().unwrap_or("")), DROPEFFECT_COPY),
            ClipKind::Files => dragout::drag(DragPayload::Files(&item.files), DROPEFFECT_COPY),
            ClipKind::Image => dragout::drag(DragPayload::Files(&image_path), DROPEFFECT_COPY),
        };
        if let Err(e) = res {
            log::debug(&format!("drag out failed: {e}"));
        }
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let mut x = r.x;
        for (label, kind) in TABS {
            let label = tr(label);
            let st = TextStyle { size: 12.5, weight: 600, ..TextStyle::default() };
            let w = 18.0 + p.text_width(label, &st).ceil();
            let tab = RectF { x, y: r.y + HEAD_H + 4.0, w, h: TABS_H - 2.0 };
            p.choice(tab, label, 12.0, self.tab == kind);
            hits.push(HitRegion { rect: tab, action: Action::Clip(ClipAction::Tab(kind)), drag: false });
            x += w + 4.0;
        }
        // Right side: pause, clear, search.
        let right = r.x + r.w;
        let armed = clear_confirmed(self.clear_armed, tick_ms());
        let clear = if armed {
            let st = TextStyle { size: 11.0, weight: 600, color: DANGER, align: Align::Center, ..TextStyle::default() };
            let words = tr("Clear unpinned?");
            let w = (p.text_width(words, &st).ceil() + 20.0).max(104.0);
            let c = RectF { x: right - w, y: r.y, w, h: r.h };
            p.round_rect(c, r.h / 2.0, faint(DANGER, 0x33));
            p.text(words, c, &st);
            c
        } else {
            let c = RectF { x: right - 24.0, y: r.y, w: 24.0, h: r.h };
            p.icon(GLYPH_DELETE, c, 12.0, theme.subtext);
            c
        };
        hits.push(HitRegion { rect: clear, action: Action::Clip(ClipAction::ClearUnpinned), drag: false });
        let pause = RectF { x: clear.x - 26.0, w: 24.0, ..clear };
        let (g, c) = if self.paused { (GLYPH_RECORD, theme.accent) } else { (GLYPH_PAUSE, theme.subtext) };
        p.icon(g, pause, 12.0, c);
        hits.push(HitRegion { rect: pause, action: Action::Clip(ClipAction::TogglePause), drag: false });
        // The search takes the rest of the line.
        let search = RectF { w: pause.x - 10.0 - r.x, ..r };
        p.card(search);
        p.icon(GLYPH_SEARCH, RectF { x: search.x + 8.0, w: 18.0, ..search }, 12.0, theme.accent);
        let field = RectF { x: search.x + 34.0, w: search.w - 42.0, ..search };
        self.search.draw(p, field, tr("Search"), 13.0);
        hits.push(HitRegion { rect: search, action: Action::Clip(ClipAction::FocusSearch), drag: false });
        if self.paused {
            let note = RectF { x: x + 6.0, y: r.y + HEAD_H + 4.0, w: r.x + r.w - x - 6.0, h: TABS_H - 2.0 };
            p.text(tr("Paused"), note, &TextStyle { size: 12.5, weight: 600, color: theme.accent, align: Align::Right, ..TextStyle::default() });
        }
    }

    /// A copied picture: whole or nearly, and under the pointer its age and
    /// buttons.
    fn draw_tile(&self, p: &mut Painter, r: RectF, it: &ClipItem, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r);
        hits.push(HitRegion { rect: r, action: Action::Clip(ClipAction::Copy(it.id)), drag: false });
        match self.thumbs.get(it.id) {
            _ if it.private => p.icon(GLYPH_LOCK, r, 18.0, theme.accent),
            Some(b) => {
                let size = unsafe { b.GetSize() };
                p.image(b, fitted((size.width, size.height), r), TILE_R);
            }
            None => p.icon(GLYPH_IMAGE, r, 18.0, faint(theme.subtext, 0x70)),
        }
        let button = |i: usize| RectF { x: r.x + r.w - 5.0 - (i + 1) as f32 * 26.0, y: r.y + r.h - 29.0, w: 26.0, h: 26.0 };
        if self.over == Some(it.id) {
            // Dark under white, so that they show on any picture.
            let strip = RectF { x: r.x + 3.0, y: r.y + r.h - 31.0, w: r.w - 6.0, h: 28.0 };
            p.round_rect(strip, 8.0, Rgba(0, 0, 0, 0xB8));
            let white = Rgba(0xFF, 0xFF, 0xFF, 0xF0);
            let pin = (if it.pinned { GLYPH_PINNED } else { GLYPH_PIN }, ClipAction::Pin(it.id, !it.pinned));
            let mut all = vec![(GLYPH_DELETE, ClipAction::Delete(it.id)), pin];
            if it.app.is_some() {
                all.push((GLYPH_SKIP_APP, ClipAction::SkipApp(it.id)));
            }
            let end = button(all.len() - 1).x;
            for (i, (glyph, does)) in all.into_iter().enumerate() {
                p.icon(glyph, button(i), 12.0, white);
                hits.push(HitRegion { rect: button(i), action: Action::Clip(does), drag: false });
            }
            let st = TextStyle { size: 11.0, weight: 600, color: white, ..TextStyle::default() };
            p.text(&relative_time(now, it.at_ms), RectF { x: strip.x + 8.0, w: (end - strip.x - 10.0).max(0.0), ..strip }, &st);
        } else if it.pinned {
            let mark = RectF { x: r.x + r.w - 25.0, y: r.y + 5.0, w: 20.0, h: 20.0 };
            p.round_rect(mark, 10.0, Rgba(0, 0, 0, 0xB8));
            p.icon(GLYPH_PINNED, mark, 10.0, Rgba(0xFF, 0xFF, 0xFF, 0xF0));
        }
    }

    /// One copy: what it is at the left, its words and age, and its buttons.
    fn draw_card(&self, p: &mut Painter, r: RectF, it: &ClipItem, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.card(r);
        hits.push(HitRegion { rect: r, action: Action::Clip(ClipAction::Copy(it.id)), drag: false });
        if it.pinned {
            p.side_mark(r, theme.accent);
        }
        let glyph = match it.kind {
            _ if it.private => GLYPH_LOCK,
            ClipKind::Text => GLYPH_TEXT,
            ClipKind::Link => GLYPH_LINK,
            ClipKind::Image => GLYPH_IMAGE,
            ClipKind::Files => GLYPH_FILES,
        };
        let face = RectF { x: r.x + 8.0, y: r.y + 5.0, w: 48.0, h: r.h - 10.0 };
        match (it.kind, self.thumbs.get(it.id)) {
            (ClipKind::Image, Some(b)) => p.image(b, face, 6.0),
            (ClipKind::Files, Some(b)) => p.image(b, RectF { x: face.x + 11.0, y: face.y + (face.h - 26.0) / 2.0, w: 26.0, h: 26.0 }, 0.0),
            _ => p.icon(glyph, face, 16.0, theme.accent),
        }
        // The buttons, from the right: delete, pin, skip the app.
        let del = RectF { x: r.x + r.w - 32.0, y: r.y + (r.h - 26.0) / 2.0, w: 26.0, h: 26.0 };
        p.icon(GLYPH_DELETE, del, 12.0, theme.subtext);
        hits.push(HitRegion { rect: del, action: Action::Clip(ClipAction::Delete(it.id)), drag: false });
        let pin = RectF { x: del.x - 28.0, ..del };
        let (g, c) = if it.pinned { (GLYPH_PINNED, theme.accent) } else { (GLYPH_PIN, theme.subtext) };
        p.icon(g, pin, 12.0, c);
        hits.push(HitRegion { rect: pin, action: Action::Clip(ClipAction::Pin(it.id, !it.pinned)), drag: false });
        let mut end = pin.x;
        if it.app.is_some() {
            let skip = RectF { x: pin.x - 28.0, ..pin };
            p.icon(GLYPH_SKIP_APP, skip, 12.0, theme.subtext);
            hits.push(HitRegion { rect: skip, action: Action::Clip(ClipAction::SkipApp(it.id)), drag: false });
            end = skip.x;
        }
        // A line of what was copied over one about it.
        let one_line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect::<String>();
        let text = it.text.as_deref().unwrap_or("");
        let (first, second) = match it.kind {
            ClipKind::Text | ClipKind::Link if it.private => ("\u{2022}".repeat(8), tr("Hidden (password). Click to copy it again.").to_string()),
            ClipKind::Text => (one_line(text), String::new()),
            ClipKind::Link => (link_host(text.trim()).to_string(), one_line(text)),
            ClipKind::Image => (tr("Picture").to_string(), String::new()),
            ClipKind::Files => (
                it.files.first().map_or(String::new(), |f| file_name(f).to_string()),
                if it.files.len() > 1 { trf("+{} more", &[&(it.files.len() - 1)]) } else { String::new() },
            ),
        };
        let words = RectF { x: face.x + face.w + 10.0, w: end - 8.0 - face.x - face.w - 10.0, ..r };
        let top = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        p.text(&first, RectF { y: r.y + 5.0, h: 19.0, ..words }, &top);
        let low = TextStyle { size: 11.0, color: theme.subtext, ..TextStyle::default() };
        let age = relative_time(now, it.at_ms);
        let about = if second.is_empty() { age } else { format!("{age}  ·  {second}") };
        p.text(&about, RectF { y: r.y + 24.0, h: 16.0, ..words }, &low);
    }

    fn draw_empty(&self, p: &mut Painter, r: RectF) {
        let theme = p.theme.clone();
        let mid = r.y + r.h / 2.0;
        p.icon(GLYPH_EMPTY, RectF { y: mid - 46.0, h: 30.0, ..r }, 22.0, theme.subtext);
        let (title, sub) = if self.search.text.is_empty() {
            (tr("Nothing copied yet"), tr("Copy text, links, pictures or files and they show up here"))
        } else {
            (tr("No matches"), tr("Try another word, or another tab"))
        };
        let t = TextStyle { size: 15.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.text(title, RectF { y: mid - 10.0, h: 20.0, ..r }, &t);
        let s = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.text(sub, RectF { y: mid + 12.0, h: 18.0, ..r }, &s);
    }
}

impl Panel for ClipPanel {
    fn id(&self) -> PanelId {
        PanelId::Clipboard
    }

    fn on_near(&mut self, ctx: &mut Ctx) {
        self.thumbs.start(ctx.tx);
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.thumbs.start(ctx.tx);
        self.pointer = None;
        self.over = None;
    }

    fn on_point(&mut self, at: Option<(f32, f32)>) -> bool {
        self.pointer = at;
        let over = under(&self.tiles, at);
        std::mem::replace(&mut self.over, over) != over
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.search.release();
        self.clear_armed = None;
    }
    fn put_away(&mut self) {
        self.save(true);
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let head = RectF { h: HEAD_H, ..area };
        self.draw_head(p, head, hits);
        let top = HEAD_H + TABS_H + 12.0;
        let list = RectF { y: area.y + top, h: area.h - top, ..area };
        let shown: Vec<ClipItem> = self.store.search(&self.search.text, self.tab).into_iter().cloned().collect();
        if shown.is_empty() {
            self.draw_empty(p, list);
            return;
        }
        // Pictures side by side, the rest under them. Among everything there
        // is one row of pictures; the last one tells of the others.
        let (pictures, others): (Vec<_>, Vec<_>) = shown.into_iter().partition(|i| i.kind == ClipKind::Image);
        let columns = columns(list.w);
        let more = if self.tab.is_none() { pictures.len().saturating_sub(columns) } else { 0 };
        let pictures = &pictures[..pictures.len() - more];
        let size = tile_size(list.w, columns);
        let grid = pictures.len().div_ceil(columns) as f32 * (size.1 + TILE_GAP);
        let content = grid + others.len() as f32 * (CARD_H + CARD_GAP) - if others.is_empty() { TILE_GAP } else { CARD_GAP };
        self.scroll = self.scroll.clamp(0.0, (content - list.h).max(0.0));
        crate::ui::scroll::report(list, self.scroll, content, false, WHEEL_STEP);
        let now = now_unix_ms();
        let on_view = |y: f32, h: f32| y + h >= list.y && y <= list.y + list.h;
        let places = pictures.iter().enumerate().map(|(i, it)| (it, tile_at(list, self.scroll, i, columns, size))).filter(|(_, r)| on_view(r.y, r.h));
        let places: Vec<(&ClipItem, RectF)> = places.collect();
        let top = list.y + grid - self.scroll;
        let rows = others.iter().enumerate().map(|(i, it)| (it, RectF { y: top + i as f32 * (CARD_H + CARD_GAP), h: CARD_H, ..list }));
        let rows: Vec<(&ClipItem, RectF)> = rows.filter(|(_, r)| on_view(r.y, r.h)).collect();
        self.thumbs.want(places.iter().chain(&rows).filter_map(|(it, _)| Some((it.id, source(it)?))).collect());
        self.tiles = places.iter().filter_map(|(it, r)| Some((it.id, shown_part(*r, list)?))).collect();
        self.over = under(&self.tiles, self.pointer);
        let first = hits.len();
        p.push_clip(list);
        for (i, (it, r)) in places.iter().enumerate() {
            if more > 0 && i + 1 == places.len() {
                // The way to all of them.
                self.draw_tile(p, *r, it, now, &mut Vec::new());
                p.round_rect(*r, TILE_R, Rgba(0, 0, 0, 0xA0));
                let st = TextStyle { size: 15.0, weight: 600, color: Rgba(0xFF, 0xFF, 0xFF, 0xFF), align: Align::Center, ..TextStyle::default() };
                p.text(&format!("+{}", more + 1), *r, &st);
                hits.push(HitRegion { rect: *r, action: Action::Clip(ClipAction::Tab(Some(ClipKind::Image))), drag: false });
            } else {
                self.draw_tile(p, *r, it, now, hits);
            }
        }
        for (it, r) in &rows {
            self.draw_card(p, *r, it, now, hits);
        }
        p.pop_clip();
        // Lines cut off at the ends take clicks only where they show.
        let tail = hits.split_off(first);
        hits.extend(tail.into_iter().filter_map(|h| shown_part(h.rect, list).map(|rect| HitRegion { rect, ..h })));
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Clip(a) = a else { return false };
        match a {
            ClipAction::Tab(k) => {
                self.tab = *k;
                self.scroll = 0.0;
            }
            ClipAction::FocusSearch => self.search.focus(ctx.hwnd),
            ClipAction::Copy(id) => {
                self.search.release();
                if self.copy_back(*id, ctx.hwnd) {
                    let (fg, class) = watch::foreground();
                    if watch::should_paste(ctx.cfg.clipboard.paste_on_click, class.as_deref(), fg == ctx.hwnd) {
                        watch::send_paste();
                    }
                }
            }
            ClipAction::SkipApp(id) => {
                let Some(app) = self.store.items.iter().find(|i| i.id == *id).and_then(|i| i.app.clone()) else { return true };
                let mut skip = ctx.cfg.clipboard.skip_apps.clone();
                if !skip.contains(&app) {
                    skip.push(app.clone());
                }
                if let Err(e) = crate::settings::edit::save_key("clipboard", "skip_apps", &crate::settings::edit::toml_array(&skip)) {
                    log::debug(&format!("clipboard: {e}"));
                }
                // Its copies that aren't pinned go too.
                let gone: Vec<u64> = self.store.items.iter().filter(|i| !i.pinned && i.app.as_deref() == Some(&app)).map(|i| i.id).collect();
                for id in gone {
                    let f = self.store.remove(id);
                    self.delete_files(f.into_iter().collect());
                    self.thumbs.forget(id);
                }
                self.dirty = true;
                self.save(false);
            }
            ClipAction::Pin(id, on) => {
                self.store.pin(*id, *on);
                self.dirty = true;
                self.save(false);
            }
            ClipAction::Delete(id) => {
                let f = self.store.remove(*id);
                self.delete_files(f.into_iter().collect());
                self.thumbs.forget(*id);
                self.dirty = true;
                self.save(false);
            }
            ClipAction::ClearUnpinned => {
                if !clear_confirmed(self.clear_armed, tick_ms()) {
                    self.clear_armed = Some(tick_ms());
                    return true;
                }
                self.clear_armed = None;
                let files = self.store.clear_unpinned();
                self.delete_files(files);
                self.thumbs.clear();
                self.dirty = true;
                self.save(true);
            }
            ClipAction::TogglePause => self.paused = !self.paused,
            ClipAction::DragStart(id) => self.drag_out(*id),
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if let AppEvent::ClipThumb { id, picture } = e {
            self.thumbs.add(ctx.dev, *id, picture.as_ref());
            return true;
        }
        if !matches!(e, AppEvent::ClipboardChanged) || !ctx.cfg.clipboard.enabled {
            return false;
        }
        if self.max_items != ctx.cfg.clipboard.max_items {
            self.max_items = ctx.cfg.clipboard.max_items;
            self.store.set_max(self.max_items);
        }
        match watch::read(ctx.hwnd, self.paused, ctx.cfg.clipboard.capture_private, &ctx.cfg.clipboard.skip_apps) {
            Some((c, private, app)) => {
                self.capture(c, private, app);
                true
            }
            None => {
                self.save(false);
                false
            }
        }
    }

    fn on_char(&mut self, c: char, _ctx: &mut Ctx) -> bool {
        if !self.search.active() {
            return false;
        }
        if c == '\u{1b}' && self.search.text.is_empty() {
            self.search.release();
            return true;
        }
        self.search.type_char(c);
        self.scroll = 0.0;
        true
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }
}

impl Drop for ClipPanel {
    fn drop(&mut self) {
        self.save(true);
    }
}

/// The part of `r` that shows in `list`, if enough of it does.
fn shown_part(r: RectF, list: RectF) -> Option<RectF> {
    let (top, bottom) = (r.y.max(list.y), (r.y + r.h).min(list.y + list.h));
    (bottom - top >= 4.0).then_some(RectF { y: top, h: bottom - top, ..r })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times_read_naturally() {
        let now = 10_000_000;
        assert_eq!(relative_time(now, now - 5_000), "now");
        assert_eq!(relative_time(now, now - 3 * 60_000), "3m");
        assert_eq!(relative_time(now, now - 5 * 3_600_000), "5h");
        assert_eq!(relative_time(now + 3 * 86_400_000, now), "3d");
        assert_eq!(relative_time(now, now + 1_000), "now", "clock skew");
    }

    #[test]
    fn pictures_stand_three_or_four_in_a_row_with_even_gaps() {
        for (w, n) in [(420.0, 3), (500.0, 4), (740.0, 4)] {
            assert_eq!(columns(w), n);
            let list = RectF { x: 14.0, y: 80.0, w, h: 150.0 };
            let at = |i| tile_at(list, 0.0, i, n, tile_size(w, n));
            let (last, below) = (at(n - 1), at(n));
            assert!((last.x + last.w - list.x - w).abs() < 0.01, "the row is filled");
            assert!((at(1).x - at(0).x - at(0).w - TILE_GAP).abs() < 0.01 && (below.y - at(0).y - at(0).h - TILE_GAP).abs() < 0.01);
        }
    }

    #[test]
    fn a_picture_fills_its_tile_or_shows_whole() {
        let r = RectF { x: 0.0, y: 0.0, w: 120.0, h: 75.0 };
        assert_eq!(fitted((1920.0, 1080.0), r), r, "a screenshot");
        let tall = fitted((400.0, 1600.0), r);
        assert!((tall.h - 75.0).abs() < 0.01 && tall.w < 20.0 && (tall.x + tall.w / 2.0 - 60.0).abs() < 0.01);
        assert_eq!(fitted((0.0, 0.0), r), r);
    }

    fn many(pictures: u64, texts: u64) -> ClipPanel {
        let mut c = ClipPanel::new();
        c.store = ClipStore::new(500);
        let now = now_unix_ms();
        let of = |id: u64, kind| ClipItem { id, kind, text: None, files: Vec::new(), image_file: None, pinned: id == 2, at_ms: now - id as i64 * 60_000, private: false, app: None };
        c.store.items = (1..=pictures).map(|i| ClipItem { image_file: Some(format!("no-such-{i}.png")), ..of(i, ClipKind::Image) }).collect();
        c.store.items.extend((1..=texts).map(|i| ClipItem { text: Some(format!("Line {i}")), ..of(1000 + i, ClipKind::Text) }));
        c
    }

    #[test]
    fn among_everything_there_is_one_row_of_pictures_and_the_way_to_the_rest() {
        let mut c = many(200, 5);
        let mut hits = Vec::new();
        let area = RectF { x: 0.0, y: 0.0, w: 500.0, h: 218.0 };
        let mut draw = |c: &mut ClipPanel| {
            hits.clear();
            crate::ui::painter::shot::take("clip-many", 500, 218, |p| c.draw(p, area, &mut hits));
            hits.iter().filter_map(|h| if let Action::Clip(a) = &h.action { Some(a.clone()) } else { None }).collect::<Vec<_>>()
        };
        let got = draw(&mut c);
        assert!(got.contains(&ClipAction::Copy(3)) && !got.contains(&ClipAction::Copy(4)) && got.contains(&ClipAction::Copy(1001)));
        assert_eq!(got.iter().filter(|a| **a == ClipAction::Tab(Some(ClipKind::Image))).count(), 2, "the tab, and the last picture");
        // Buttons only on the picture under the pointer.
        assert!(!got.contains(&ClipAction::Delete(1)));
        assert!(c.on_point(Some((30.0, 90.0))) && !c.on_point(Some((31.0, 90.0))));
        let got = draw(&mut c);
        assert!(got.contains(&ClipAction::Delete(1)) && got.contains(&ClipAction::Pin(1, true)) && !got.contains(&ClipAction::Delete(3)));
        // On their own tab all of them are there, but only those on view are drawn.
        c.tab = Some(ClipKind::Image);
        let got = draw(&mut c);
        let drawn = got.iter().filter(|a| matches!(a, ClipAction::Copy(_))).count();
        assert!((8..=12).contains(&drawn), "{drawn}");
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_clipboard_pictures() {
        use crate::ui::painter::shot;
        let mut c = many(7, 0);
        c.tab = Some(ClipKind::Image);
        shot::tab_as("tab-clipboard-pictures", PanelId::Clipboard, |p, area, hits| {
            for (id, (w, h)) in [(320, 180), (320, 200), (90, 320), (320, 180), (320, 60), (300, 300), (320, 180)].into_iter().enumerate() {
                c.thumbs.put(id as u64 + 1, shot::landscape(p, w, h, id % 6));
            }
            c.pointer = Some((area.x + 40.0, area.y + 100.0));
            c.draw(p, area, hits);
        });
    }

    #[test]
    fn clear_needs_a_second_click_soon_after_the_first() {
        assert!(!clear_confirmed(None, 5_000));
        assert!(clear_confirmed(Some(5_000), 6_000));
        assert!(!clear_confirmed(Some(5_000), 5_000 + CLEAR_CONFIRM_MS + 1));
    }

    #[test]
    fn link_host_strips_scheme_path_and_www() {
        assert_eq!(link_host("https://www.example.com/a/b?c"), "example.com");
        assert_eq!(link_host("http://x.y:8080"), "x.y:8080");
        assert_eq!(link_host("https://sub.site.io"), "sub.site.io");
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_clipboard() {
        use crate::ui::painter::shot;
        let now = now_unix_ms();
        let item = |id: u64, kind, text: &str, ago: i64, pinned| ClipItem { id, kind, text: Some(text.into()), files: Vec::new(), image_file: None, pinned, at_ms: now - ago * 60_000, private: false , app: None};
        let mut c = ClipPanel::new();
        c.store = ClipStore::new(50);
        c.store.items = vec![
            item(1, ClipKind::Text, "Bread, olive oil, tomatoes and two lemons for Friday", 1, false),
            ClipItem { text: None, image_file: Some("x".into()), ..item(2, ClipKind::Image, "", 6, false) },
            ClipItem { text: None, image_file: Some("x".into()), ..item(6, ClipKind::Image, "", 8, false) },
            ClipItem { text: None, image_file: Some("x".into()), ..item(7, ClipKind::Image, "", 9, true) },
            item(3, ClipKind::Link, "https://github.com/sharvan-m/Browline", 14, true),
            ClipItem { text: None, files: vec!["D:\\Trip\\Plan.pdf".into()], ..item(4, ClipKind::Files, "", 50, false) },
            item(5, ClipKind::Text, "The train leaves at 9:42 from platform 3", 200, false),
        ];
        shot::tab(PanelId::Clipboard, |p, area, hits| {
            for (id, kind) in [(2, 1), (6, 3), (7, 4)] {
                c.thumbs.put(id, shot::landscape(p, 320, 190, kind));
            }
            c.draw(p, area, hits);
        });
    }
}
