//! The Music tab while nothing plays: glasses at rest, what played last,
//! and where to start something.

use std::path::PathBuf;

use crate::i18n::{tr, trf};
use windows::Foundation::Numerics::Vector2;

use crate::config::Rgba;
use crate::layout::RectF;
use crate::music::panel::app_name;
use crate::music::open::Site;
use crate::taskbar::icons::starts;
use crate::taskbar::pins;
use crate::music::row;
use crate::ui::brand::Brands;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Painter, TextStyle};

const GLASSES_W: f32 = 150.0;
const TEXT_GAP: f32 = 34.0;

const PILL_H: f32 = 38.0;
const PILL_PAD: f32 = 12.0;
const PILL_ICON: f32 = 18.0;
const PILL_GAP: f32 = 6.0;
const PILLS: usize = 3;
const GLYPH_GO: char = '\u{E76C}';

/// Music apps, by the names Windows gives them.
const APPS: [(&str, &str); 4] = [
    ("Spotify", r"shell:AppsFolder\SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
    ("Spotify", r"shell:AppsFolder\Spotify"),
    ("Apple Music", r"shell:AppsFolder\AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
    ("Media Player", r"shell:AppsFolder\Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"),
];
const APPS_FOLDER: &str = "shell:AppsFolder\\";

/// Somewhere to start something.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// None: only its icon shows.
    pub name: Option<String>,
    letter: String,
    pub target: String,
}

impl Place {
    /// The website this is, to be gone to where it is open already.
    pub fn site(&self) -> Option<Site> {
        Site::ALL.into_iter().find(|s| s.url() == self.target)
    }
}

/// What the followed player's button opens: its Applications folder entry,
/// or a pinned shortcut for the same program. A player named only by its exe
/// (ytm-rs.exe) has no entry there; its pin does.
fn player_target(player: &str, pinned: &[String], there: impl Fn(&str) -> bool) -> Option<String> {
    if player.is_empty() {
        return None;
    }
    let app = format!("{APPS_FOLDER}{player}");
    if there(&app) {
        return Some(app);
    }
    if there(player) {
        return Some(player.to_string());
    }
    pinned.iter().find(|e| same_program(e, player) && there(e)).cloned()
}

/// Whether a pin opens the program `player` names, by app id or exe name.
fn same_program(entry: &str, player: &str) -> bool {
    let k = pins::keys_for(entry);
    let name = |p: &str| std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().to_lowercase());
    k.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(player))
        || match (k.exe.as_deref().and_then(name), name(player)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
}

/// What to offer: the player the island follows (or one music app that is on
/// this PC), then websites, which work on every PC.
fn choose(there: impl Fn(&str) -> bool, player: &str, pinned: &[String]) -> Vec<(String, String)> {
    let followed = player_target(player, pinned, &there).map(|t| (app_name(player), t));
    let app = followed.or_else(|| APPS.into_iter().find(|(_, t)| there(t)).map(|(n, t)| (n.to_string(), t.to_string())));
    app.into_iter().chain([Site::YouTubeMusic, Site::YouTube].map(|s| (s.name().to_string(), s.url().to_string()))).take(PILLS).collect()
}

/// Spotify from its website, as it names itself to Windows.
const SPOTIFY: &str = "Spotify.exe";
/// Start menu entries looked through before giving up.
const SHORTCUTS: usize = 2000;

/// The Start menu shortcut named like a player that is known only by its
/// program ("Spotify.exe": "Spotify.lnk"). What it opens is checked later.
fn shortcut_in(folders: Vec<PathBuf>, player: &str) -> Option<String> {
    let stem = player.rsplit(['\\', '/']).next()?;
    let wanted = stem.get(..stem.len().checked_sub(4)?).filter(|_| stem.to_ascii_lowercase().ends_with(".exe"))?;
    let mut left = SHORTCUTS;
    let mut folders = folders;
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            left = left.checked_sub(1)?;
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push(path);
            } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) && path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case(wanted)) {
                return Some(path.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn start_menu(player: &str) -> Option<String> {
    let folder = |var: &str| Some(PathBuf::from(std::env::var_os(var)?).join(r"Microsoft\Windows\Start Menu\Programs"));
    shortcut_in(["ProgramData", "APPDATA"].into_iter().filter_map(folder).collect(), player)
}

/// Starts a player that isn't running; false: it isn't known here.
pub fn start(player: &str, pinned: &[String]) -> bool {
    let known: Vec<String> = pinned.iter().cloned().chain(start_menu(player)).collect();
    player_target(player, &known, starts).is_some_and(|t| crate::taskbar::pins::launch(&t))
}

/// Asks Windows about each app, which can take a while: not for the thread
/// that draws.
pub fn places(player: &str, pinned: &[String], icons_only: bool) -> Vec<Place> {
    let mut known = pinned.to_vec();
    let mut player = player;
    // Neither the Applications folder nor the pins know every player: Spotify
    // from its website is only in the Start menu.
    if player.is_empty() && !APPS.iter().any(|(n, t)| *n == "Spotify" && starts(t)) {
        if let Some(link) = start_menu(SPOTIFY) {
            known.push(link);
            player = SPOTIFY;
        }
    } else if !player.is_empty() && player_target(player, &known, starts).is_none() {
        known.extend(start_menu(player));
    }
    choose(starts, player, &known)
        .into_iter()
        .map(|(name, target)| Place {
            letter: name.clone(),
            name: (!icons_only).then_some(name),
            target,
        })
        .collect()
}

/// What played last, until the app is closed.
#[derive(Clone)]
pub struct Last {
    pub title: String,
    pub artist: String,
}

fn second_line(last: Option<&Last>) -> String {
    match last {
        Some(l) if !l.title.is_empty() && !l.artist.is_empty() => trf("Last: {} · {}", &[&l.title, &l.artist]),
        Some(l) if !l.title.is_empty() => trf("Last: {}", &[&l.title]),
        _ => tr("Whatever you start shows up here").into(),
    }
}

/// A pair of browlines at rest, and light on its way across them.
fn draw_glasses(p: &mut Painter, x: f32, y: f32, glint: Option<f32>) {
    let theme = p.theme.clone();
    let light = |a: u8| Rgba(theme.text.0, theme.text.1, theme.text.2, a);
    let u = GLASSES_W / 40.0;
    let lens = |i: usize| RectF { x: x + (1.0 + 22.0 * i as f32) * u, y: y + 2.0 * u, w: 16.0 * u, h: 14.0 * u };
    for i in 0..2 {
        p.round_rect(lens(i), 10.0, light(0x10));
        // Light falling across the glass.
        let l = lens(i);
        let at = |dx: f32, dy: f32| Vector2 { x: l.x + dx * l.w, y: l.y + dy * l.h };
        p.fill_polygon(&[at(0.58, 0.2), at(0.76, 0.2), at(0.42, 0.95), at(0.24, 0.95)], light(0x12));
    }
    p.glasses(x, y, GLASSES_W, theme.accent, light(0x90));
    if let Some(t) = glint {
        p.glasses_glint(RectF { x, y, w: GLASSES_W, h: GLASSES_W * 0.4 }, t);
    }
}

/// The places to start something, one under the other.
fn draw_pills(p: &mut Painter, r: RectF, places: &[Place], brands: &mut Brands, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    let st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
    // Without names they stand side by side.
    let named = places.iter().any(|p| p.name.is_some());
    for (i, place) in places.iter().enumerate() {
        let at = i as f32 * (PILL_H + PILL_GAP);
        let pill = if named { RectF { y: r.y + at, h: PILL_H, ..r } } else { RectF { x: r.x + at, w: PILL_H, h: PILL_H, ..r } };
        p.card(pill);
        let pad = if named { PILL_PAD } else { (PILL_H - PILL_ICON) / 2.0 };
        let icon = RectF { x: pill.x + pad, y: pill.y + (PILL_H - PILL_ICON) / 2.0, w: PILL_ICON, h: PILL_ICON };
        match (place.site(), crate::ui::app_icons::get(&place.target)) {
            (Some(s), _) => row::logo(p, brands, icon, Ok(s)),
            (None, Some(bmp)) => p.scaled_image(&bmp, icon),
            (None, None) => p.app_letter(icon, &place.letter),
        }
        if let Some(name) = place.name.as_deref() {
            let x = icon.x + PILL_ICON + 12.0;
            p.text(name, RectF { x, w: pill.x + pill.w - 34.0 - x, ..pill }, &st);
            p.icon(GLYPH_GO, RectF { x: pill.x + pill.w - 30.0, w: 20.0, ..pill }, 10.0, theme.accent);
        }
        hits.push(HitRegion { rect: pill, action: Action::Listen(i), drag: false });
    }
}

/// The start page; back comes its right part, which stays empty without
/// `places`.
pub fn draw(p: &mut Painter, area: RectF, last: Option<&Last>, glint: Option<f32>, places: &[Place], brands: &mut Brands, hits: &mut Vec<HitRegion>) -> RectF {
    let theme = p.theme.clone();
    let list_h = if places.iter().any(|p| p.name.is_some()) { places.len() as f32 * (PILL_H + PILL_GAP) - PILL_GAP } else { PILL_H };
    let block = 62.0 + list_h;
    let top = (area.y + (area.h - block) / 2.0).max(area.y).round();
    draw_glasses(p, area.x + 14.0, (area.y + area.h / 2.0 - 32.0).round(), glint);
    let x = area.x + 14.0 + GLASSES_W + TEXT_GAP;
    let text = RectF { x, w: area.x + area.w - x, ..area };
    if places.is_empty() {
        return text;
    }
    let title = TextStyle { size: 20.0, weight: 600, color: theme.text, ..TextStyle::default() };
    p.text(tr("Nothing playing"), RectF { y: top, h: 28.0, ..text }, &title);
    let sub = TextStyle { size: 12.5, color: theme.subtext, ..TextStyle::default() };
    p.text(&second_line(last), RectF { y: top + 28.0, h: 18.0, ..text }, &sub);
    draw_pills(p, RectF { y: top + 62.0, h: PILL_H, ..text }, places, brands, hits);
    text
}

#[cfg(test)]
pub fn sample() -> Vec<Place> {
    choose(|_| true, "", &[]).into_iter().map(|(name, target)| Place { letter: name.clone(), name: Some(name), target }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_installed_app_then_websites() {
        let names = |there: fn(&str) -> bool, player: &str| choose(there, player, &[]).into_iter().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(names(|_| true, ""), ["Spotify", "YouTube Music", "YouTube"]);
        assert_eq!(names(|t| t.contains("Zune"), ""), ["Media Player", "YouTube Music", "YouTube"]);
        assert_eq!(names(|_| false, ""), ["YouTube Music", "YouTube"]);
    }

    #[test]
    fn the_followed_player_takes_the_app_slot() {
        let names = |there: fn(&str) -> bool, player: &str| choose(there, player, &[]).into_iter().map(|p| p.0).collect::<Vec<_>>();
        let zune = "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic";
        assert_eq!(names(|_| true, zune), ["Media Player", "YouTube Music", "YouTube"]);
        // One that Windows doesn't know is left out; the usual app takes its place.
        assert_eq!(names(|t| t.contains("Zune"), "Gone.App!X"), ["Media Player", "YouTube Music", "YouTube"]);
    }

    #[test]
    fn a_player_named_by_its_exe_is_found_through_its_pin() {
        let exe = r"C:\Apps\ytm-rs\ytm-rs.exe".to_string();
        let pin = [exe.clone()];
        // No Applications folder entry for it, but the pin opens it.
        let names: Vec<String> = choose(|t| t == exe, "ytm-rs.exe", &pin).into_iter().map(|p| p.0).collect();
        assert_eq!(names, ["Ytm-rs", "YouTube Music", "YouTube"]);
        // Without that pin, the usual app is offered instead.
        let first = choose(|t| t == exe, "ytm-rs.exe", &[]).into_iter().next().map(|p| p.0);
        assert_eq!(first.as_deref(), Some("YouTube Music"));
    }

    #[test]
    fn a_player_only_in_the_start_menu_is_found_by_its_name() {
        let d = std::env::temp_dir().join(format!("np-start-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Music")).unwrap();
        std::fs::write(d.join("Uninstall Spotify.lnk"), "").unwrap();
        std::fs::write(d.join("Music").join("spotify.lnk"), "").unwrap();
        let find = |player: &str| shortcut_in(vec![d.clone()], player);
        let link = d.join("Music").join("spotify.lnk").to_string_lossy().into_owned();
        assert_eq!(find("Spotify.exe"), Some(link.clone()));
        assert_eq!(find(r"C:\Apps\Spotify.exe"), Some(link));
        // App ids and other programs have nothing there.
        assert_eq!(find("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), None);
        assert_eq!((find("vlc.exe"), find("exe"), find("")), (None, None, None));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn says_what_played_last() {
        let last = |title: &str, artist: &str| Last { title: title.into(), artist: artist.into() };
        assert_eq!(second_line(Some(&last("Song", "Band"))), "Last: Song · Band");
        assert_eq!(second_line(Some(&last("Video", ""))), "Last: Video");
        assert_eq!(second_line(None), "Whatever you start shows up here");
    }

    #[test]
    fn named_places_stand_below_each_other_and_icons_side_by_side() {
        let place = |name: Option<&str>, target: &str| Place { letter: name.unwrap_or("Media Player").into(), name: name.map(String::from), target: target.into() };
        let drawn = |places: &[Place]| {
            let mut hits = Vec::new();
            crate::ui::painter::shot::take("music-places", 300, 100, |p| {
                draw_pills(p, RectF { x: 0.0, y: 0.0, w: 300.0, h: PILL_H }, places, &mut Brands::default(), &mut hits)
            });
            hits.into_iter().map(|h| h.rect).collect::<Vec<_>>()
        };
        let named = drawn(&[place(Some("YouTube Music"), Site::YouTubeMusic.url()), place(Some("YouTube"), Site::YouTube.url())]);
        assert!(named[1].y >= named[0].y + PILL_H && named[0].w == 300.0);
        let icons = drawn(&[place(None, Site::YouTubeMusic.url()), place(None, Site::YouTube.url())]);
        assert!(icons[1].x >= icons[0].x + PILL_H && icons[0].w == PILL_H && icons[0].y == icons[1].y);
    }

    #[test]
    #[ignore = "a picture to look at"]
    fn picture_music_resting() {
        let places: Vec<Place> = choose(|_| true, "", &[]).into_iter().map(|(name, target)| Place { letter: name.clone(), name: Some(name), target }).collect();
        let last = Last { title: "Slow Rivers".into(), artist: "Mira Vale".into() };
        for (name, glint) in [("tab-music-resting", None), ("tab-music-resting-glint", Some(0.4))] {
            crate::ui::painter::shot::tab_as(name, crate::panels::PanelId::Music, |p, area, hits| {
                draw(p, area, Some(&last), glint, &places, &mut Brands::default(), hits);
            });
        }
    }

    #[test]
    fn every_place_can_be_clicked() {
        let places: Vec<Place> = choose(|_| true, "", &[]).into_iter().map(|(name, target)| Place { letter: name.clone(), name: Some(name), target }).collect();
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("music-empty", 528, 202, |p| {
            draw(p, RectF { x: 0.0, y: 0.0, w: 528.0, h: 202.0 }, None, None, &places, &mut Brands::default(), &mut hits);
        });
        assert_eq!(hits.iter().map(|h| h.action.clone()).collect::<Vec<_>>(), [Action::Listen(0), Action::Listen(1), Action::Listen(2)]);
    }
}
