//! What Find does itself when it is typed: "focus 25", "todo pay rent
//! friday", "note …", "ask …", "shot", "copy text", "lock" (pure).

use super::{Found, Target};
use crate::config::AiCfg;
use crate::focus;
use crate::i18n::{tr, trf};
use crate::net::url_encode;
use crate::tools::Take;

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// A focus session of so many minutes.
    Focus(u32),
    StopFocus,
    Task(String),
    Note(String),
    /// Opens this address: a question for an assistant's website.
    Ask(String),
    Shot(Take),
    Lock,
}

/// What there is to do it with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Can {
    /// The tab for tasks, and the one for notes, are switched on.
    pub task: bool,
    pub note: bool,
    /// The first assistant that takes a question: its name and address.
    pub ask: Option<(&'static str, &'static str)>,
    pub focused: bool,
}

/// Assistants whose page takes the question in its address, by id.
const ASKED: [(&str, &str, &str); 4] = [
    ("chatgpt", "ChatGPT", "https://chatgpt.com/?q="),
    ("claude", "Claude", "https://claude.ai/new?q="),
    ("perplexity", "Perplexity", "https://www.perplexity.ai/search?q="),
    ("grok", "Grok", "https://grok.com/?q="),
];

/// The first of them the user hasn't left out, in their order.
pub fn assistant(cfg: &AiCfg) -> Option<(&'static str, &'static str)> {
    let place = |id: &str| cfg.order.iter().position(|o| o.eq_ignore_ascii_case(id)).unwrap_or(usize::MAX);
    let left = ASKED.iter().filter(|(id, ..)| !cfg.hidden.iter().any(|h| h == id));
    left.min_by_key(|(id, ..)| place(id)).map(|(_, name, address)| (*name, *address))
}

fn row(name: String, what: Do) -> Found {
    Found { name, detail: "Browline".into(), target: Target::Do(what) }
}

/// The commands `text` means, the likeliest first.
pub fn read(text: &str, can: &Can) -> Vec<Found> {
    let text = text.trim();
    let (word, rest) = text.split_once(char::is_whitespace).map_or((text, ""), |(w, r)| (w, r.trim()));
    let word = word.to_lowercase();
    let mut out = Vec::new();
    match (word.as_str(), rest) {
        ("focus", "stop") | ("stop", "focus") if can.focused => out.push(row(tr("Stop the focus session").into(), Do::StopFocus)),
        ("focus" | "timer", "") => {
            if can.focused {
                out.push(row(tr("Stop the focus session").into(), Do::StopFocus));
            }
            out.push(row(trf("Focus for {} min", &[&focus::USUAL]), Do::Focus(focus::USUAL)));
        }
        ("focus" | "timer", much) => {
            if let Some(m) = minutes(much) {
                out.push(row(trf("Focus for {} min", &[&m]), Do::Focus(m)));
            }
        }
        ("todo", what) if can.task && !what.is_empty() => out.push(row(trf("Add the task “{}”", &[&what]), Do::Task(what.into()))),
        ("note", what) if can.note && !what.is_empty() => out.push(row(trf("Write the note “{}”", &[&what]), Do::Note(what.into()))),
        ("ask" | "?", what) if !what.is_empty() => {
            if let Some((name, address)) = can.ask {
                out.push(row(trf("Ask {}: {}", &[&name, &what]), Do::Ask(format!("{address}{}", url_encode(what)))));
            }
        }
        ("shot" | "screenshot", "") => {
            out.push(row(tr("Take a screenshot of an area").into(), Do::Shot(Take::Area)));
            out.push(row(tr("Take a screenshot of the whole screen").into(), Do::Shot(Take::Screen)));
        }
        ("copy", "text") => out.push(row(tr("Copy text from the screen").into(), Do::Shot(Take::Text))),
        ("lock", "") => out.push(row(tr("Lock the PC").into(), Do::Lock)),
        _ => {}
    }
    out
}

/// "25", "25 min", "1 h", "1h30" in minutes.
fn minutes(text: &str) -> Option<u32> {
    let t: String = text.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let number = |s: &str| s.parse::<u32>().ok();
    let least = |s: &str| ["minutes", "minute", "mins", "min", "m"].iter().find_map(|u| s.strip_suffix(u)).map_or_else(|| number(s), number);
    let all = match t.split_once('h') {
        Some((h, m)) => {
            let m = m.trim_start_matches("ours").trim_start_matches("our");
            number(h)?.checked_mul(60)?.checked_add(if m.is_empty() { 0 } else { least(m)? })?
        }
        None => least(&t)?,
    };
    (1..=focus::MOST).contains(&all).then_some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Can {
        Can { task: true, note: true, ask: assistant(&AiCfg::default()), focused: false }
    }

    fn does(text: &str) -> Vec<Do> {
        read(text, &all()).into_iter().map(|f| if let Target::Do(d) = f.target { d } else { panic!("{f:?}") }).collect()
    }

    #[test]
    fn minutes_are_read_as_people_write_them() {
        let read = |t: &str| minutes(t);
        assert_eq!([read("25"), read("5 min"), read("1h"), read("1 h 30"), read("2 hours")], [Some(25), Some(5), Some(60), Some(90), Some(120)]);
        assert_eq!([read("0"), read("900"), read("assist"), read("h"), read("99999999h")], [None; 5]);
    }

    #[test]
    fn typed_words_become_things_to_do() {
        assert_eq!(does("Focus 45"), [Do::Focus(45)]);
        assert_eq!(does("focus"), [Do::Focus(25)]);
        assert_eq!(does("todo Pay rent friday"), [Do::Task("Pay rent friday".into())]);
        assert_eq!(does("note  Wi-Fi is on the fridge"), [Do::Note("Wi-Fi is on the fridge".into())]);
        assert_eq!(does("copy text"), [Do::Shot(Take::Text)]);
        assert_eq!(does("lock"), [Do::Lock]);
        assert_eq!(does("ask what is a & b"), [Do::Ask(format!("https://chatgpt.com/?q={}", url_encode("what is a & b")))]);
    }

    #[test]
    fn names_that_only_start_alike_stay_searches() {
        for text in ["focus assist", "todo", "note", "notepad", "lock screen", "ask", "task manager", "copy", ""] {
            assert!(does(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn what_there_is_no_tab_for_is_not_offered() {
        let none = Can::default();
        assert!(read("todo x", &none).is_empty() && read("note x", &none).is_empty() && read("ask x", &none).is_empty());
        let running = Can { focused: true, ..none };
        assert_eq!(read("focus", &running)[0].target, Target::Do(Do::StopFocus));
    }

    #[test]
    fn the_first_assistant_kept_is_the_one_asked() {
        let cfg = AiCfg { order: vec!["gemini".into(), "claude".into()], ..AiCfg::default() };
        assert_eq!(assistant(&cfg).map(|a| a.0), Some("Claude"));
    }
}
