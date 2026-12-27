//! Finding a setting by what one calls it.

use super::model::{Control, Page};
use crate::i18n::tr;

/// Other words people use, and the settings they mean (table.key).
const ALSO: &[(&str, &str)] = &[
    ("alt tab switcher windows", "recent.enabled"),
    ("autostart startup boot login", "general.start_with_windows"),
    ("dark light colour color skin", ".theme"),
    ("glass blur opacity see through", "island.transparency"),
    ("font time watch", "island.clock_style"),
    ("dock bar", "taskbar.enabled"),
    ("hide taskbar", "taskbar.autohide"),
    ("battery ring memory ram", "island.gauges"),
    ("lyrics words song karaoke", "music.lyrics"),
    ("print screen snip capture", "screenshots.key"),
    ("weather celsius fahrenheit", "widgets.units"),
    ("shortcut hotkey keyboard", "island.key"),
    ("screen monitor display", "island.follow"),
    ("pill dynamic", "island.dynamic_island"),
];

/// Whether `b` is `a` with one slip: a letter wrong, missing, too many, or
/// two swapped. Two slips in long words. Short words must be right.
pub fn near(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let slips = match a.len().min(b.len()) {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    if a.len().abs_diff(b.len()) > slips {
        return false;
    }
    let w = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * w];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            d[i * w + j] = if i == 0 || j == 0 {
                i + j
            } else {
                let same = usize::from(a[i - 1] != b[j - 1]);
                let mut best = (d[(i - 1) * w + j] + 1).min(d[i * w + j - 1] + 1).min(d[(i - 1) * w + j - 1] + same);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    best = best.min(d[(i - 2) * w + j - 2] + 1);
                }
                best
            };
        }
    }
    d[a.len() * w + b.len()] <= slips
}

/// How well one typed word fits some text: 0 is best, none not at all.
fn fits(word: &str, text: &str) -> Option<u32> {
    let text = text.to_lowercase();
    let mut words = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    if words.clone().any(|w| w.starts_with(word)) {
        return Some(0);
    }
    if text.contains(word) {
        return Some(1);
    }
    words.any(|w| near(word, w)).then_some(6)
}

/// The settings that fit `typed`, best first: their group and row.
pub fn find(groups: &[Page], typed: &str) -> Vec<(usize, usize)> {
    let typed = typed.to_lowercase();
    let words: Vec<&str> = typed.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(u32, usize, usize)> = Vec::new();
    for (g, page) in groups.iter().enumerate() {
        let mut section = "";
        for (i, row) in page.rows.iter().enumerate() {
            section = row.head.map_or(section, |(name, _)| name);
            let label = if row.label.is_empty() { section } else { row.label };
            let key = row.control.key().map(|(t, k)| format!("{t}.{k}"));
            let also = ALSO.iter().filter(|(_, k)| key.as_deref() == Some(*k)).map(|(w, _)| *w);
            // Each text with what it costs to be found only there; people
            // may type English names in any language.
            let mut texts: Vec<(&str, u32)> = vec![(tr(label), 0), (label, 1), (tr(section), 4), (section, 4), (tr(row.desc), 3), (row.desc, 3), (tr(page.title), 5)];
            texts.extend(also.map(|w| (w, 2)));
            if let Control::Choice { options, .. } = &row.control {
                texts.extend(options.iter().map(|(_, o)| (tr(o), 3)));
            }
            let each = words.iter().map(|w| texts.iter().filter_map(|(t, cost)| fits(w, t).map(|f| f + cost)).min());
            if let Some(sum) = each.sum::<Option<u32>>() {
                out.push((sum, g, i));
            }
        }
    }
    // Of two that fit as well, the shorter name is nearer to what was typed.
    out.sort_by_key(|&(s, g, i)| (s, groups[g].rows[i].label.len()));
    out.into_iter().map(|(_, g, i)| (g, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::model::groups;

    fn first(typed: &str) -> &'static str {
        let g = groups();
        find(&g, typed).first().map_or("", |&(p, i)| g[p].rows[i].label)
    }

    #[test]
    fn settings_are_found_by_their_names_and_by_what_people_call_them() {
        assert_eq!(first("theme"), "Theme");
        assert_eq!(first("clock st"), "Clock style");
        assert_eq!(first("alt tab"), "Browline's Alt+Tab");
        assert_eq!(first("autostart"), "Start with Windows");
        assert_eq!(first("lyrics"), "Synced lyrics");
        assert_eq!(first("celsius"), "Temperature");
        assert_eq!(first("badges"), "Unread badges");
        assert_eq!(first("caps"), "Caps Lock");
    }

    #[test]
    fn a_slip_is_forgiven_and_nonsense_finds_nothing() {
        assert_eq!(first("transparncy"), "Transparency");
        assert_eq!(first("langauge"), "Language");
        assert_eq!(first("qqqq"), "");
        assert!(find(&groups(), " , ").is_empty());
    }

    #[test]
    fn every_setting_is_found_by_its_whole_name() {
        let g = groups();
        for (p, page) in g.iter().enumerate() {
            for (i, r) in page.rows.iter().enumerate().filter(|(_, r)| !r.label.is_empty()) {
                assert!(find(&g, r.label).iter().take(4).any(|&f| f == (p, i)), "{}", r.label);
            }
        }
    }

    #[test]
    fn near_is_one_slip_and_two_in_long_words() {
        assert!(near("volume", "volme") && near("volume", "vloume") && near("brightness", "brihgtnes"));
        assert!(!near("wifi", "bluetooth") && !near("on", "no") && !near("volume", "column"));
    }
}
