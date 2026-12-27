//! "Make it mine": looks at what is on this PC now and suggests settings
//! for it, each with its reason. Nothing is kept, nothing leaves the PC,
//! and nothing changes until it is ticked and applied.

use super::edit::Change;
use crate::config::{BarApps, Config, Transparency};
use crate::i18n::{tr, trf};

/// What there is on this PC.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    pub battery: bool,
    pub screens: usize,
    /// The main screen's height, in DIPs.
    pub height: f32,
    /// Something with Windows' media controls is there.
    pub music: bool,
    /// Apps pinned to the taskbar.
    pub pins: usize,
    /// Windows' own taskbar hides itself.
    pub hides: bool,
    /// Windows' apps are in light colours.
    pub light: bool,
}

pub struct Idea {
    pub name: String,
    pub why: String,
    pub changes: Vec<Change>,
    pub ticked: bool,
}

/// Reads them, quickly: no window's title, no file's name.
pub fn look() -> Facts {
    let screens = crate::monitors::enumerate();
    let main = screens.iter().find(|m| m.primary).or(screens.first());
    Facts {
        battery: crate::controls::system::battery().is_some(),
        screens: screens.len(),
        height: main.map_or(0.0, |m| (m.rect.bottom - m.rect.top) as f32 / m.scale.max(0.5)),
        music: !crate::music::session::players_seen().is_empty(),
        pins: crate::taskbar::pins::import_windows_pins().len(),
        hides: crate::taskbar::explorer::windows_hides(),
        light: crate::controls::registry::read_number(windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"), windows::core::w!("AppsUseLightTheme")) == Some(1),
    }
}

/// What would suit this PC and isn't so yet.
pub fn ideas(f: Facts, c: &Config) -> Vec<Idea> {
    let mut out: Vec<Idea> = Vec::new();
    let mut add = |name: &str, why: String, keys: &[(&str, &str, &str)]| {
        let changes = keys.iter().map(|(t, k, v)| (t.to_string(), k.to_string(), v.to_string())).collect();
        out.push(Idea { name: name.into(), why, changes, ticked: true });
    };
    if !c.taskbar.enabled {
        let hide = if f.hides { "true" } else { "false" };
        let why = match (f.pins, f.hides) {
            (0, false) => tr("The glasses open Start, and what you see matches the notch").to_string(),
            (0, true) => tr("It hides itself, as your taskbar does now").to_string(),
            (n, false) => trf("Your {} pinned apps come with you", &[&n]),
            (n, true) => trf("Your {} pinned apps come with you, and it hides itself as yours does now", &[&n]),
        };
        add(tr("Browline's taskbar"), why, &[("taskbar", "autohide", hide), ("taskbar", "enabled", "true")]);
    }
    if !c.recent.enabled {
        add(tr("Browline's Alt+Tab"), tr("Live pictures of your windows, and quick taps switch at once").into(), &[("recent", "enabled", "true")]);
    }
    if f.battery && !c.island.gauges {
        add(tr("Battery in the glasses"), tr("This is a laptop: the right lens fills with its battery, the left with memory in use").into(), &[("island", "gauges", "true")]);
    }
    if f.battery && c.island.transparency == Some(Transparency::More) {
        add(tr("A little less glass"), tr("Clear glass takes more of the battery").into(), &[("island", "transparency", "\"some\"")]);
    }
    if f.music && !c.music.lyrics {
        add(tr("Synced lyrics"), tr("You have music open. The song's title and artist are sent to LRCLIB to find them").into(), &[("music", "lyrics", "true")]);
    }
    if f.music && !c.music.tint {
        add(tr("The music's colour"), tr("The notch takes the cover's colour while it plays").into(), &[("music", "tint", "true")]);
    }
    if f.screens > 1 && c.taskbar.apps != BarApps::Screen {
        let why = trf("You have {} screens: each taskbar then shows the windows on its own", &[&f.screens]);
        add(tr("Apps on their own screen"), why, &[("taskbar", "apps", "\"screen\"")]);
    }
    if f.height > 0.0 && f.height < 800.0 && c.island.reserve {
        add(tr("The whole screen for windows"), tr("Your screen is low: windows may go under the notch").into(), &[("island", "reserve", "false")]);
    }
    if f.light && c.theme == Config::default().theme {
        add(tr("The light theme"), tr("Your apps are in light colours").into(), &[("", "theme", "\"light\"")]);
    }
    // Large changes wait for a tick of their own.
    for i in &mut out {
        i.ticked = !i.changes.iter().any(|(t, k, _)| (t == "music" && k == "lyrics") || (t.is_empty() && k == "theme"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::edit::set_value;

    fn after(f: Facts, c: &Config) -> Config {
        let text = ideas(f, c).iter().flat_map(|i| &i.changes).fold(String::new(), |t, (table, k, v)| set_value(&t, table, k, v));
        crate::config::parse(&text).unwrap()
    }

    #[test]
    fn a_laptop_and_a_desktop_get_their_own_ideas() {
        let laptop = Facts { battery: true, screens: 1, height: 864.0, music: true, pins: 9, hides: true, light: false };
        let c = Config::default();
        let of = |f: Facts| ideas(f, &c).into_iter().map(|i| i.changes.last().unwrap().1.clone()).collect::<Vec<_>>();
        let a = of(laptop);
        assert!(a.iter().any(|k| k == "enabled") && a.iter().any(|k| k == "lyrics") && !a.iter().any(|k| k == "apps"), "{a:?}");
        let b = of(Facts { screens: 2, height: 1440.0, light: true, ..Facts::default() });
        assert!(b.iter().any(|k| k == "apps") && b.iter().any(|k| k == "theme") && !b.iter().any(|k| k == "gauges"), "{b:?}");
        let bar = &ideas(laptop, &c)[0];
        assert!(bar.why.contains('9') && bar.changes.contains(&("taskbar".into(), "autohide".into(), "true".into())), "as Windows' does now: {}", bar.why);
    }

    #[test]
    fn what_is_done_is_not_suggested_again_and_the_net_waits_for_a_tick() {
        let f = Facts { battery: true, screens: 2, height: 700.0, music: true, pins: 3, hides: false, light: true };
        let c = after(f, &Config::default());
        assert!(c.taskbar.enabled && c.recent.enabled && c.music.lyrics && c.theme == "light");
        assert!(ideas(f, &c).is_empty(), "{:?}", ideas(f, &c).iter().map(|i| &i.name).collect::<Vec<_>>());
        for i in ideas(f, &Config::default()) {
            let asks = i.changes.iter().any(|(_, k, _)| k == "lyrics" || k == "theme");
            assert_eq!(i.ticked, !asks, "{}", i.name);
        }
    }
}
