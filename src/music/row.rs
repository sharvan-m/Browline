//! The small round buttons at the left of Listen's bottom row: the players
//! that are open, then the sites to start something on.

use crate::config::Rgba;
use crate::i18n::tr;
use crate::layout::RectF;
use crate::music::open::Site;
use crate::music::panel::{app_name, sound_bars};
use crate::music::{MusicAction, Player};
use crate::ui::brand::{Brand, Brands};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Painter, TextStyle};

pub const ROUND: f32 = 32.0;
const GAP: f32 = 5.0;
const LOGO: f32 = 18.0;
/// The bubble with a button's name and its x.
const TIP_H: f32 = 32.0;
const TIP_MOST: f32 = 250.0;
const GLYPH_X: char = '\u{E711}';
const GLYPH_UNDO: char = '\u{E7A7}';
const GLYPH_MORE: char = '\u{E712}';
/// How long a closed player can be brought back.
pub const UNDO_MS: u64 = 6_000;

/// What one button stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Who {
    Player(u32),
    Site(Site),
}

/// A part of Listen that changes when it is pointed at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone {
    Song,
    /// The x on the song.
    Close,
    Button(Who),
    ButtonClose(u32),
    More,
    /// A row of the list of players.
    Listed(u32),
    ListedClose(u32),
}

/// The player closed last, for as long as it can be brought back.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Undo {
    pub key: u32,
    pub play: bool,
    pub until: u64,
}

/// Who is wanted in the row: the open players, then the sites that aren't
/// among them as an app.
pub fn wanted(players: &[Player], undo: Option<u32>) -> Vec<Who> {
    let there = players.iter().filter(|p| !p.closed || undo == Some(p.key));
    let sites = Site::ALL.into_iter().filter(|s| !there.clone().any(|p| Site::of_app(&p.app_id) == Some(*s)));
    there.clone().map(|p| Who::Player(p.key)).chain(sites.map(Who::Site)).collect()
}

/// The row while it is looked at: who is there keeps its place, one that goes
/// leaves it empty, and a new one takes an empty place or the end.
pub fn settle(row: &mut Vec<Option<Who>>, wanted: &[Who]) {
    for slot in row.iter_mut() {
        if slot.is_some_and(|w| !wanted.contains(&w)) {
            *slot = None;
        }
    }
    for w in wanted {
        if row.contains(&Some(*w)) {
            continue;
        }
        match row.iter_mut().find(|s| s.is_none()) {
            Some(free) => *free = Some(*w),
            None => row.push(Some(*w)),
        }
    }
    while row.last() == Some(&None) {
        row.pop();
    }
}

/// How many buttons stand in a width, and whether the last one is "more".
pub fn fitting(n: usize, w: f32) -> (usize, bool) {
    let room = (((w + GAP) / (ROUND + GAP)).max(1.0)) as usize;
    if n <= room { (n, false) } else { (room - 1, true) }
}

fn place(r: RectF, i: usize) -> RectF {
    RectF { x: r.x + i as f32 * (ROUND + GAP), y: r.y + (r.h - ROUND) / 2.0, w: ROUND, h: ROUND }
}

fn alpha(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

/// The logo of a site or an app, or its letter.
pub fn logo(p: &mut Painter, brands: &mut Brands, r: RectF, who: Result<Site, &str>) {
    let site = who.map_or_else(Site::of_app, Some);
    match (site, who) {
        (Some(s), _) => brands.draw(p, if s == Site::YouTube { Brand::YouTube } else { Brand::YouTubeMusic }, r),
        (None, Err(id)) => match crate::ui::app_icons::get(id) {
            Some(b) => p.scaled_image(&b, r),
            None => p.app_letter(r, &app_name(id)),
        },
        (None, Ok(_)) => {}
    }
}

/// A round x; brighter when it is pointed at.
pub fn draw_x(p: &mut Painter, r: RectF, on: bool) {
    let c = p.theme.text;
    let d = 24.0;
    let round = RectF { x: r.x + (r.w - d) / 2.0, y: r.y + (r.h - d) / 2.0, w: d, h: d };
    p.round_rect(round, d / 2.0, alpha(c, if on { 0x34 } else { 0x12 }));
    p.icon(GLYPH_X, round, 9.0, if on { c } else { p.theme.subtext });
}

pub struct Row<'a> {
    pub slots: &'a [Option<Who>],
    pub players: &'a [Player],
    pub shown: Option<u32>,
    pub over: Option<Zone>,
    pub undo: Option<Undo>,
    pub listed: bool,
    pub accent: Rgba,
}

impl Row<'_> {
    fn player(&self, key: u32) -> Option<&Player> {
        self.players.iter().find(|p| p.key == key)
    }

    /// The buttons in `r`, and over everything else the bubble of the one
    /// pointed at. `zones` gets what to follow the pointer in.
    pub fn draw(&self, p: &mut Painter, r: RectF, brands: &mut Brands, hits: &mut Vec<HitRegion>, zones: &mut Vec<(RectF, Zone)>) {
        let theme = p.theme.clone();
        let (n, more) = fitting(self.slots.len(), r.w);
        let mut tip = None;
        for (i, who) in self.slots.iter().take(n).enumerate() {
            let Some(who) = *who else { continue };
            let at = place(r, i);
            let pointed = matches!(self.over, Some(Zone::Button(w)) if w == who) || matches!((self.over, who), (Some(Zone::ButtonClose(k)), Who::Player(q)) if k == q);
            p.round_rect(at, ROUND / 2.0, alpha(theme.text, if pointed { 0x26 } else { 0x12 }));
            let mid = RectF { x: at.x + (ROUND - LOGO) / 2.0, y: at.y + (ROUND - LOGO) / 2.0, w: LOGO, h: LOGO };
            let action = match who {
                Who::Site(s) => {
                    logo(p, brands, mid, Ok(s));
                    Action::Music(MusicAction::Site(s))
                }
                Who::Player(key) => {
                    let Some(pl) = self.player(key) else { continue };
                    if let Some(u) = self.undo.filter(|u| u.key == key && pl.closed) {
                        p.icon(GLYPH_UNDO, at, 14.0, self.accent);
                        tip = Some((at, who));
                        Action::Music(MusicAction::Undo { key, play: u.play })
                    } else {
                        logo(p, brands, mid, Err(&pl.app_id));
                        if self.shown == Some(key) {
                            // The brow over the one that is shown.
                            p.round_rect(RectF { x: at.x + 6.0, y: at.y - 1.0, w: ROUND - 12.0, h: 4.0 }, 2.0, self.accent);
                        }
                        if pl.playing {
                            let d = 15.0;
                            let (cx, cy) = (at.x + ROUND - 5.0, at.y + ROUND - 6.0);
                            p.circle(cx, cy, d / 2.0, self.accent);
                            sound_bars(p, cx, cy, 0.62, super::panel::ink_on(self.accent));
                        }
                        Action::Music(MusicAction::Pick(key))
                    }
                }
            };
            // Up to the row's top, where the bubble begins.
            let hit = RectF { y: r.y, h: at.y + at.h - r.y, ..at };
            hits.push(HitRegion { rect: hit, action, drag: false });
            zones.push((hit, Zone::Button(who)));
            if pointed {
                tip = Some((at, who));
            }
        }
        if more {
            let at = place(r, n);
            let on = self.listed || self.over == Some(Zone::More);
            p.round_rect(at, ROUND / 2.0, alpha(if self.listed { self.accent } else { theme.text }, if on { 0x30 } else { 0x12 }));
            p.icon(GLYPH_MORE, at, 14.0, theme.text);
            hits.push(HitRegion { rect: at, action: Action::Music(MusicAction::Players), drag: false });
            zones.push((at, Zone::More));
        }
        if let Some((at, who)) = tip {
            self.draw_tip(p, r, at, who, hits, zones);
        }
    }

    /// The name over a button, and for a player its x.
    fn draw_tip(&self, p: &mut Painter, r: RectF, at: RectF, who: Who, hits: &mut Vec<HitRegion>, zones: &mut Vec<(RectF, Zone)>) {
        let theme = p.theme.clone();
        let mut action = None;
        let (words, close) = match who {
            Who::Site(s) => (s.name().to_string(), None),
            Who::Player(key) => {
                let Some(pl) = self.player(key) else { return };
                let app = app_name(&pl.app_id);
                if let Some(u) = self.undo.filter(|u| u.key == key && pl.closed) {
                    action = Some(Action::Music(MusicAction::Undo { key, play: u.play }));
                    (tr("Undo").to_string(), None)
                } else {
                    (if pl.title.is_empty() { app } else { format!("{app} \u{00B7} {}", pl.title) }, Some(key))
                }
            }
        };
        let st = TextStyle { size: 12.0, weight: 600, color: theme.text, ..TextStyle::default() };
        let x = if close.is_some() { TIP_H } else { 10.0 };
        // As wide for what the x does as for the name: it must not slip away
        // from under the pointer.
        let does = close.map(|_| tr("Stop and hide"));
        let widest = p.text_width(&words, &st).max(does.map_or(0.0, |d| p.text_width(d, &st)));
        let w = (widest.ceil() + 12.0 + x).min(TIP_MOST);
        let words = does.filter(|_| close.is_some_and(|k| self.over == Some(Zone::ButtonClose(k)))).map_or(words, String::from);
        // Right on the button, so that the way to the x stays on it.
        let b = RectF { x: at.x.min(r.x + TIP_MOST - w).max(r.x), y: r.y - TIP_H, w, h: TIP_H };
        p.round_rect(b, 10.0, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xFF));
        p.round_rect(b, 10.0, alpha(theme.text, 0x1C));
        p.text(&words, RectF { x: b.x + 12.0, w: w - 12.0 - x, ..b }, &st);
        zones.push((b, Zone::Button(who)));
        hits.push(HitRegion {
            rect: b,
            action: action.unwrap_or(match who {
                Who::Player(k) => Action::Music(MusicAction::Pick(k)),
                Who::Site(s) => Action::Music(MusicAction::Site(s)),
            }),
            drag: false,
        });
        if let Some(key) = close {
            let c = RectF { x: b.x + w - TIP_H, w: TIP_H, ..b };
            draw_x(p, c, self.over == Some(Zone::ButtonClose(key)));
            zones.push((c, Zone::ButtonClose(key)));
            hits.push(HitRegion { rect: c, action: Action::Music(MusicAction::Close(key)), drag: false });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(key: u32, app: &str) -> Player {
        Player { key, app_id: app.into(), ..Player::default() }
    }

    const SITES: [Who; 2] = [Who::Site(Site::YouTube), Who::Site(Site::YouTubeMusic)];

    #[test]
    fn players_come_first_then_the_sites_not_open_as_an_app() {
        assert_eq!(wanted(&[], None), SITES);
        assert_eq!(wanted(&[player(1, "Spotify.exe")], None), [Who::Player(1), SITES[0], SITES[1]]);
        assert_eq!(wanted(&[player(1, "Brave._crx_agimnaknmldooml")], None), [Who::Player(1), SITES[1]]);
        // Two tabs of one browser are two buttons.
        assert_eq!(wanted(&[player(1, "Chrome"), player(4, "Chrome")], None)[..2], [Who::Player(1), Who::Player(4)]);
        let closed = Player { closed: true, ..player(1, "Chrome") };
        assert_eq!(wanted(std::slice::from_ref(&closed), None), SITES, "closed: gone");
        assert_eq!(wanted(&[closed], Some(1))[0], Who::Player(1), "but not while it can be brought back");
    }

    #[test]
    fn nobody_jumps_when_a_player_comes_or_goes() {
        let mut row = Vec::new();
        settle(&mut row, &[Who::Player(1), Who::Player(2), SITES[0], SITES[1]]);
        let before = row.clone();
        // One goes: a gap. A new one: into it.
        settle(&mut row, &[Who::Player(2), SITES[0], SITES[1]]);
        assert_eq!(row, [None, before[1], before[2], before[3]]);
        settle(&mut row, &[Who::Player(2), Who::Player(3), SITES[0], SITES[1]]);
        assert_eq!(row, [Some(Who::Player(3)), before[1], before[2], before[3]]);
        // No gap: at the end.
        settle(&mut row, &[Who::Player(2), Who::Player(3), Who::Player(4), SITES[0], SITES[1]]);
        assert_eq!(row[4], Some(Who::Player(4)));
        assert_eq!(row[..4], [Some(Who::Player(3)), before[1], before[2], before[3]]);
        settle(&mut row, &[]);
        assert_eq!(row, []);
    }

    #[test]
    fn too_many_end_in_more() {
        assert_eq!(fitting(4, 145.0), (4, false));
        assert_eq!(fitting(5, 145.0), (3, true));
        assert_eq!(fitting(2, 145.0), (2, false));
        assert_eq!(fitting(3, 10.0), (0, true));
    }
}
