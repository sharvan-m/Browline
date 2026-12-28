//! Settings' app picker: the music player the island follows.

use super::widgets::{self, INSET, Pointer, faint};
use crate::config::Config;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::ui::painter::{Painter, TextStyle};

/// A press here.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerHit {
    /// The player to follow; "" = the one playing.
    Follow(String),
    /// A hidden app shows in Listen again.
    Show(String),
}

/// From the row's top to the first chip; chips' least width, height and gap.
const TOP: f32 = 60.0;
const CHIP_W: f32 = 150.0;
const CHIP_H: f32 = 42.0;
const GAP: f32 = 10.0;
const LINE_H: f32 = 20.0;
/// Under the last thing in a row.
const BOTTOM: f32 = 20.0;

fn in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + GAP) / (CHIP_W + GAP)).max(1.0) as usize
}

/// Chip number `i`, the chips sharing the card's width.
fn chip_at(r: RectF, top: f32, i: usize) -> RectF {
    let n = in_row(r.w);
    let w = (r.w - 2.0 * INSET - (n - 1) as f32 * GAP) / n as f32;
    RectF { x: r.x + INSET + (i % n) as f32 * (w + GAP), y: top + (i / n) as f32 * (CHIP_H + GAP), w, h: CHIP_H }
}

fn grid_h(count: usize, w: f32) -> f32 {
    if count == 0 { 0.0 } else { count.div_ceil(in_row(w)) as f32 * (CHIP_H + GAP) - GAP }
}

fn note(p: &mut Painter, r: RectF, y: f32, words: &str) {
    let st = TextStyle { size: 12.5, color: faint(0x80), ..TextStyle::default() };
    p.text(words, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
}

// --- The music player to follow -----------------------------------------

/// The players to pick from: those seen with music, and the chosen one.
fn players(cfg: &Config) -> Vec<String> {
    let mut list = crate::music::session::players_seen();
    let chosen = &cfg.music.player;
    if !chosen.is_empty() && !list.iter().any(|p| p.eq_ignore_ascii_case(chosen)) {
        list.push(chosen.clone());
    }
    list
}

pub fn player_height(cfg: &Config, w: f32) -> f32 {
    let n = players(cfg).len();
    TOP + grid_h(n + 1, w) + if n == 0 { GAP + LINE_H } else { 0.0 } + BOTTOM
}

pub fn draw_player(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, PlayerHit)>) {
    let top = r.y + TOP;
    let chosen = &cfg.music.player;
    let auto = chip_at(r, top, 0);
    widgets::chip(p, ptr, auto, tr("Automatic"), Some(tr("The one playing")), chosen.is_empty());
    hits.push((auto, PlayerHit::Follow(String::new())));
    let list = players(cfg);
    for (i, id) in list.iter().enumerate() {
        let chip = chip_at(r, top, i + 1);
        let name = crate::music::panel::app_name(id);
        widgets::chip(p, ptr, chip, &name, None, id.eq_ignore_ascii_case(chosen));
        hits.push((chip, PlayerHit::Follow(id.clone())));
    }
    if list.is_empty() {
        note(p, r, top + CHIP_H + GAP, tr("Apps show up here once they play something."));
    }
}

// --- Apps that never show in Listen --------------------------------------

pub fn hidden_height(cfg: &Config, w: f32) -> f32 {
    let n = cfg.music.hidden.len();
    TOP + if n == 0 { LINE_H } else { grid_h(n, w) } + BOTTOM
}

pub fn draw_hidden(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, PlayerHit)>) {
    let top = r.y + TOP;
    for (i, id) in cfg.music.hidden.iter().enumerate() {
        let chip = chip_at(r, top, i);
        widgets::chip(p, ptr, chip, &crate::music::panel::app_name(id), Some(tr("Show again")), false);
        hits.push((chip, PlayerHit::Show(id.clone())));
    }
    if cfg.music.hidden.is_empty() {
        note(p, r, top, tr("None. To hide one, right-click it in Listen."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_stay_inside_the_card_and_heights_grow_with_them() {
        let r = RectF { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        for i in 0..20 {
            let c = chip_at(r, TOP, i);
            assert!(c.x >= INSET - 0.01 && c.x + c.w <= r.w - INSET + 0.01);
        }
        assert!(grid_h(9, r.w) > grid_h(3, r.w));
    }
}
