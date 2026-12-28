//! From typed words to jobs (pure). Everyday English, with slips: "put
//! volume to 30", "switch off wifi", "brigtness 60". Where it isn't sure it
//! says what it might be, and does nothing.

use super::Job;
use super::habits::{Days, When};
use crate::search::AppItem;
use crate::settings::search::near;

/// What some words mean.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// Clear: these, in this order.
    Sure(Vec<Job>),
    /// It might be one of these.
    Maybe(Vec<Job>),
    /// From now on, each time.
    Habit(When, Vec<Job>),
    /// At one time, once; and what it would be as a habit.
    Once(When, When, Vec<Job>),
    /// A habit with something that always asks first: it can't be one.
    AsksFirst(Job),
}

/// Minutes in a day.
const DAY: i64 = 24 * 60;

/// The words the grammar knows; a slip in one of them is put right.
const KNOWN: &[&str] = &[
    "volume", "sound", "audio", "brightness", "wifi", "bluetooth", "nightlight", "darkmode", "lightmode", "saver", "microphone", "mute", "unmute", "timer", "remind", "screenshot", "restart", "reboot",
    "shutdown", "sleep", "hibernate", "lock", "previous", "pause", "resume", "louder", "quieter", "brighter", "dimmer", "increase", "decrease", "reduce", "raise", "cancel", "headphones", "headset", "earphones", "earbuds",
    "battery", "weekday", "weekdays", "weekend", "weekends", "everyday", "minutes", "connect", "connects", "charger", "launch", "close", "open",
];

/// Two words that are one thing.
const PAIRS: &[(&str, &str, &str)] = &[
    ("wi", "fi", "wifi"),
    ("night", "light", "nightlight"),
    ("night", "mode", "nightlight"),
    ("dark", "mode", "darkmode"),
    ("dark", "theme", "darkmode"),
    ("light", "mode", "lightmode"),
    ("light", "theme", "lightmode"),
    ("battery", "saver", "saver"),
    ("energy", "saver", "saver"),
    ("power", "saver", "saver"),
    ("power", "saving", "saver"),
    ("shut", "down", "shutdown"),
    ("power", "off", "shutdown"),
    ("screen", "shot", "screenshot"),
    ("every", "day", "everyday"),
    ("blue", "tooth", "bluetooth"),
    ("head", "phones", "headphones"),
    ("ear", "phones", "earphones"),
];

/// Words that say nothing by themselves.
const EMPTY: &[&str] = &["please", "the", "my", "kindly", "just", "a", "an", "of", "now", "can", "could", "you", "u", "for", "me", "it", "make", "set", "put", "turn", "switch", "change", "level", "to", "at", "percent", "%", "do", "take", "go", "is", "bit", "little", "laptop", "pc", "computer", "system", "want", "i"];

const OPEN: &[&str] = &["open", "launch", "start", "run"];
const CLOSE: &[&str] = &["close", "quit", "exit"];

#[derive(Clone, Debug)]
struct Word {
    /// As it was typed.
    raw: String,
    /// Small letters, and slips put right.
    is: String,
}

fn words(text: &str) -> Vec<Word> {
    let spaced = text.replace(',', " , ").replace(['&', '+'], " and ").replace('%', " % ").replace("wi-fi", "wifi").replace("Wi-Fi", "wifi").replace("WiFi", "wifi");
    let mut out: Vec<Word> = Vec::new();
    for raw in spaced.split_whitespace() {
        let is = raw.trim_matches(|c: char| matches!(c, '.' | '!' | '?' | '"' | '“' | '”')).to_lowercase();
        if is.is_empty() {
            continue;
        }
        let joined = out.last().and_then(|w| PAIRS.iter().find(|(a, b, _)| w.is == *a && is == *b).map(|p| p.2));
        match (joined, out.last_mut()) {
            (Some(one), Some(last)) => {
                last.raw = format!("{} {raw}", last.raw);
                last.is = one.into();
            }
            _ => out.push(Word { raw: raw.into(), is }),
        }
    }
    out
}

/// The word meant, where only a slip keeps it from being one that is known.
fn right(w: &str) -> &str {
    if KNOWN.contains(&w) || EMPTY.contains(&w) || w.len() < 4 || w.chars().any(|c| c.is_ascii_digit()) {
        return w;
    }
    KNOWN.iter().find(|k| near(k, w)).copied().unwrap_or(w)
}

fn number(w: &str) -> Option<u32> {
    if let Ok(n) = w.parse() {
        return Some(n);
    }
    Some(match w {
        "zero" => 0,
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "five" => 5,
        "ten" => 10,
        "fifteen" => 15,
        "twenty" => 20,
        "thirty" => 30,
        "forty" | "fourty" => 40,
        "half" | "fifty" => 50,
        "sixty" => 60,
        "seventy" => 70,
        "eighty" => 80,
        "ninety" => 90,
        "hundred" | "full" | "max" | "maximum" => 100,
        "min" | "minimum" | "lowest" => 10,
        _ => return None,
    })
}

/// "20 min", "2 hours", "half an hour", "1h", "90m", in minutes; and how many
/// words that took.
fn span(w: &[&str]) -> Option<(u32, usize)> {
    let unit = |u: &str| match u {
        "m" | "min" | "mins" | "minute" | "minutes" => Some(1),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(60),
        _ => None,
    };
    let first = *w.first()?;
    if first == "half" && w.get(1) == Some(&"an") && w.get(2) == Some(&"hour") {
        return Some((30, 3));
    }
    if matches!(first, "a" | "an") {
        return w.get(1).and_then(|u| unit(u)).map(|k| (k, 2));
    }
    let digits = first.find(|c: char| !c.is_ascii_digit()).unwrap_or(first.len());
    let (n, rest) = if digits > 0 { (first[..digits].parse().ok()?, &first[digits..]) } else { (number(first)?, "") };
    let (k, used) = match (rest, w.get(1).and_then(|u| unit(u))) {
        ("", Some(k)) => (k, 2),
        ("", None) => (1, 1),
        (u, _) => (unit(u)?, 1),
    };
    Some((n.checked_mul(k)?, used)).filter(|(m, _)| (1..=24 * 60).contains(m))
}

/// "10 pm", "10pm", "22:30", "9.15 am", "noon", "9" as minutes of the day;
/// how many words it took, and whether it said which half of the day.
fn clock(w: &[&str]) -> Option<(u16, usize, bool)> {
    let first = *w.first()?;
    match first {
        "noon" => return Some((12 * 60, 1, true)),
        "midnight" => return Some((0, 1, true)),
        _ => {}
    }
    let half = |s: &str| match s {
        "am" | "a.m" => Some(false),
        "pm" | "p.m" => Some(true),
        _ => None,
    };
    let end = first.find(|c: char| !c.is_ascii_digit() && c != ':' && c != '.').unwrap_or(first.len());
    let (time, rest) = first.split_at(end);
    let (h, m) = time.split_once([':', '.']).unwrap_or((time, "0"));
    let (mut h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    let (pm, used) = match (rest, w.get(1).and_then(|s| half(s))) {
        ("", Some(p)) => (Some(p), 2),
        ("", None) => (None, 1),
        (r, _) => (Some(half(r)?), 1),
    };
    if let Some(pm) = pm {
        if !(1..=12).contains(&h) {
            return None;
        }
        h = h % 12 + if pm { 12 } else { 0 };
    }
    (h < 24 && m < 60).then_some((h * 60 + m, used, pm.is_some() || h > 12 || time.contains(':')))
}

/// When a habit happens, from the start of `w`; and how many words that took.
/// Last: for a time without "every", the first day it can be, from today.
fn when(w: &[&str]) -> Option<(When, usize, Option<i64>)> {
    let mut i = 0;
    // Whether the words said that it is each time, that it is tomorrow, or in
    // the evening.
    let (each, late, evening) = (std::cell::Cell::new(false), std::cell::Cell::new(0), std::cell::Cell::new(false));
    // Days, with or without a time.
    let days = |i: &mut usize| -> Option<Days> {
        let every = matches!(w.get(*i), Some(&"every" | &"on" | &"each"));
        let at = *i + usize::from(every);
        let first = *w.get(at)?;
        if let "today" | "tonight" | "tomorrow" = first {
            late.set(i64::from(first == "tomorrow"));
            evening.set(first == "tonight");
            *i = at + 1;
            return Some(Days::Every);
        }
        let named = match first {
            "everyday" | "daily" => Days::Every,
            "day" if every => Days::Every,
            "weekday" | "weekdays" => Days::Weekdays,
            "weekend" | "weekends" => Days::Weekend,
            "morning" | "evening" | "night" if every => return None,
            d => {
                let d = d.trim_end_matches('s');
                Days::On(["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"].iter().position(|n| *n == d)? as u8)
            }
        };
        // "on friday" is one day; "every friday" and "fridays" are all.
        let one = matches!(named, Days::On(_)) && !first.ends_with('s') && !matches!(w.get(*i), Some(&"every" | &"each"));
        each.set(!one);
        *i = at + 1;
        Some(named)
    };
    let of_day = days(&mut i);
    if w.get(i) == Some(&"at") {
        let (mut minute, used, _) = clock(&w[i + 1..])?;
        i += 1 + used;
        let of_day = of_day.or_else(|| days(&mut i)).unwrap_or(Days::Every);
        if evening.get() && (5 * 60..12 * 60).contains(&minute) {
            minute += 12 * 60;
        }
        return Some((When::At { minute, days: of_day }, i, (!each.get()).then(|| late.get())));
    }
    if of_day.is_some() || !matches!(w.first(), Some(&"when" | &"whenever" | &"if" | &"once" | &"after")) {
        return None;
    }
    i = 1;
    while matches!(w.get(i), Some(&"i" | &"my" | &"the" | &"a" | &"is" | &"gets" | &"laptop" | &"pc")) {
        i += 1;
    }
    // Up to where the jobs begin: a comma, or as far as it still makes sense.
    let rest = &w[i..];
    let has = |all: &[&str], upto: usize| rest[..upto.min(rest.len())].iter().any(|x| all.contains(x));
    let phones = ["headphones", "headphone", "headset", "earphones", "earbuds", "buds", "airpods"];
    let ends = |least: usize, more: &[&str]| {
        let mut n = least;
        while rest.get(n).is_some_and(|x| more.contains(x)) {
            n += 1;
        }
        i + n
    };
    if has(&phones, 3) && (has(&["connect", "connects", "connected"], 6)) {
        let gone = has(&["disconnect", "disconnects", "disconnected"], 6);
        let at = rest.iter().position(|x| phones.contains(x) || x.starts_with("connect")).unwrap_or(0);
        let last = rest.iter().take(6).rposition(|x| phones.contains(x) || x.starts_with("connect")).unwrap_or(at);
        return (!gone).then(|| (When::Headphones, ends(last + 1, &[]), None));
    }
    if rest.first() == Some(&"battery") {
        let n = rest.iter().take(7).position(|x| number(x).is_some())?;
        let below = has(&["below", "under", "less", "low", "drops", "falls", "reaches", "goes", "at"], n);
        let pct = number(rest[n]).filter(|p| (1..=99).contains(p))?;
        return below.then(|| (When::BatteryBelow(pct as u8), ends(n + 1, &["%", "percent"]), None));
    }
    let plug = ["plug", "plugged", "charger", "charging", "unplug", "unplugged"];
    if let Some(n) = rest.iter().take(4).position(|x| plug.contains(x)) {
        let out = has(&["unplug", "unplugged", "out", "off", "remove", "disconnect", "disconnects", "disconnected"], n + 4) && !has(&["in"], n + 3);
        return Some((When::Plugged(!out), ends(n + 1, &["in", "out", "it", "the", "charger", "connects", "connected", "disconnects", "is", "my", "laptop", "disconnected", "plug", "plugged", "unplug", "unplugged"]), None));
    }
    None
}

/// The app some words name: the best, and the one after it. `None` when no
/// app is like that.
fn app<'a>(apps: &'a [AppItem], name: &str) -> Vec<(&'a AppItem, u32)> {
    let name = name.trim().to_lowercase();
    if name.is_empty() {
        return Vec::new();
    }
    let asked: Vec<&str> = name.split_whitespace().collect();
    let like = |a: &AppItem| {
        let own = a.name.to_lowercase();
        let own: Vec<&str> = own.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        asked.iter().all(|w| own.iter().any(|o| near(w, o))).then_some(60)
    };
    let mut found: Vec<(&AppItem, u32)> = apps.iter().filter_map(|a| crate::search::score(&a.name, &name).filter(|s| *s < 50).or_else(|| like(a)).map(|s| (a, s))).collect();
    // Of two that fit as well, the shorter name is the app itself.
    found.sort_by_key(|(a, s)| (*s, a.name.chars().count()));
    found.truncate(2);
    found
}

/// What one part of the sentence means: likeliest first, and whether that
/// one is clear.
struct Part {
    jobs: Vec<Job>,
    clear: bool,
}

fn sure(j: Job) -> Option<Part> {
    Some(Part { jobs: vec![j], clear: true })
}

fn maybe(jobs: Vec<Job>) -> Option<Part> {
    (!jobs.is_empty()).then_some(Part { jobs, clear: false })
}

fn for_app(apps: &[AppItem], name: &[Word], make: impl Fn(String, String) -> Job) -> Option<Part> {
    let skip = name.iter().take_while(|w| matches!(w.is.as_str(), "the" | "my" | "app" | "up")).count();
    let mut name: Vec<&str> = name[skip..].iter().map(|w| w.raw.as_str()).collect();
    while matches!(name.last(), Some(&"app" | &"please" | &"now")) {
        name.pop();
    }
    let found = app(apps, &name.join(" "));
    let jobs: Vec<Job> = found.iter().map(|(a, _)| make(a.id.clone(), a.name.clone())).collect();
    match found[..] {
        [] => None,
        // A slip, or a piece of a word: it asks which one was meant.
        [(_, s), ..] if s >= 50 => maybe(jobs),
        _ => sure(jobs.into_iter().next()?),
    }
}

/// One part, without "and".
fn part(w: &[Word], apps: &[AppItem], now: i64) -> Option<Part> {
    let fixed: Vec<&str> = w.iter().map(|w| right(&w.is)).collect();
    let said: Vec<&str> = fixed.iter().copied().filter(|x| !EMPTY.contains(x)).collect();
    let has = |all: &[&str]| said.iter().any(|x| all.contains(x));
    let off = has(&["off", "disable", "stop"]);
    let on = has(&["on", "enable", "start"]);
    let state = if off { Some(false) } else if on { Some(true) } else { None };
    let up = has(&["up", "increase", "raise", "louder", "brighter", "higher", "more"]);
    let down = has(&["down", "decrease", "reduce", "lower", "quieter", "dimmer", "less", "darker"]);
    let much = said.iter().find_map(|x| number(x));
    // Every word has to belong: "volume mixer" is a search, not a job.
    let only = |more: &[&str]| {
        said.iter().all(|x| {
            more.contains(x) || number(x).is_some() || matches!(*x, "on" | "off" | "enable" | "disable" | "start" | "stop" | "up" | "down" | "increase" | "decrease" | "reduce" | "raise" | "lower" | "higher" | "more" | "less" | "by")
        })
    };
    let step = |by: Option<u32>| by.filter(|n| *n <= 100).unwrap_or(10) as i8;

    // Later: "in 20 min".
    let later = fixed.iter().position(|x| matches!(*x, "in" | "after")).and_then(|i| span(&fixed[i + 1..]).map(|(m, _)| (i, m)));
    let power = |j: Job| {
        let words = later.map_or(&said[..], |(i, _)| &said[..said.len().min(i)]);
        let known = ["sleep", "hibernate", "restart", "reboot", "shutdown", "down"];
        if !words.iter().all(|x| known.contains(x)) {
            return None;
        }
        sure(match later {
            Some((_, m)) => Job::Later(Box::new(j), m),
            None => j,
        })
    };

    if has(&["cancel"]) {
        return only(&["cancel", "shutdown", "sleep", "restart", "that"]).then(|| sure(Job::Cancel)).flatten();
    }
    if has(&["volume", "sound", "audio", "louder", "quieter"]) && only(&["volume", "sound", "audio", "louder", "quieter", "mute", "unmute"]) {
        if has(&["mute"]) {
            return sure(Job::Mute(true));
        }
        if has(&["unmute"]) {
            return sure(Job::Mute(false));
        }
        let by = has(&["by"]) || has(&["louder", "quieter"]);
        return match (much, up, down, state) {
            (n, true, _, _) if n.is_none() || by => sure(Job::VolumeBy(step(n))),
            (n, _, true, _) if n.is_none() || by => sure(Job::VolumeBy(-step(n))),
            (Some(n), ..) if n <= 100 => sure(Job::Volume(n as u8)),
            (Some(_), ..) => maybe(vec![Job::Volume(100)]),
            (None, _, _, Some(s)) => sure(Job::Mute(!s)),
            _ => maybe(vec![Job::Volume(50), Job::Mute(true)]),
        };
    }
    if has(&["brightness", "brighter", "dimmer", "darker"]) && only(&["brightness", "brighter", "dimmer", "darker", "screen"]) {
        let by = has(&["by"]) || has(&["brighter", "dimmer", "darker"]);
        return match (much, up, down) {
            (n, true, _) if n.is_none() || by => sure(Job::BrightnessBy(step(n))),
            (n, _, true) if n.is_none() || by => sure(Job::BrightnessBy(-step(n))),
            (Some(n), ..) if n <= 100 => sure(Job::Brightness(n as u8)),
            (Some(_), ..) => maybe(vec![Job::Brightness(100)]),
            _ => maybe(vec![Job::Brightness(50), Job::Brightness(100)]),
        };
    }
    if has(&["microphone", "mic"]) && only(&["microphone", "mic", "mute", "unmute"]) {
        return match (has(&["mute"]), has(&["unmute"]), state) {
            (true, ..) => sure(Job::Mic(true)),
            (_, true, _) => sure(Job::Mic(false)),
            (_, _, Some(s)) => sure(Job::Mic(!s)),
            _ => maybe(vec![Job::Mic(true), Job::Mic(false)]),
        };
    }
    if has(&["mute", "unmute", "silence"]) && only(&["mute", "unmute", "silence", "everything"]) {
        return sure(Job::Mute(!has(&["unmute"])));
    }
    for (names, make) in [
        (&["wifi", "wireless"][..], Job::Wifi as fn(bool) -> Job),
        (&["bluetooth"][..], Job::Bluetooth),
        (&["nightlight"][..], Job::NightLight),
        (&["saver"][..], Job::Saver),
    ] {
        if has(names) && only(names) {
            return match state {
                Some(s) => sure(make(s)),
                None => maybe(vec![make(true), make(false)]),
            };
        }
    }
    if has(&["darkmode", "lightmode"]) && only(&["darkmode", "lightmode"]) {
        return sure(Job::Dark(has(&["darkmode"]) != (state == Some(false))));
    }
    if has(&["remind", "reminder"]) {
        return remind(w, &fixed, now);
    }
    if has(&["timer"]) {
        let i = fixed.iter().position(|x| x.chars().next().is_some_and(|c| c.is_ascii_digit()) || matches!(*x, "half" | "an") || number(x).is_some());
        return match i.and_then(|i| span(&fixed[i..])) {
            Some((m, _)) => sure(Job::Timer(m)),
            None if said.len() == 1 => maybe(vec![Job::Timer(5), Job::Timer(25)]),
            None => None,
        };
    }
    let song = ["music", "song", "track", "playing", "video"];
    if has(&["play", "pause", "resume"]) && only(&[&song[..], &["play", "pause", "resume"]].concat()) || (off && has(&song) && only(&song)) {
        return sure(Job::PlayPause);
    }
    if has(&["next", "skip"]) && only(&[&song[..], &["next", "skip", "this"]].concat()) {
        return sure(Job::Next);
    }
    if has(&["previous", "prev"]) && only(&[&song[..], &["previous", "prev"]].concat()) || said == ["last", "song"] {
        return sure(Job::Previous);
    }
    if has(&["screenshot"]) && only(&["screenshot", "screen", "whole", "full"]) {
        return sure(Job::Shot);
    }
    if said == ["lock"] || said == ["lock", "screen"] && w.iter().any(|x| x.is == "the" || x.is == "my") {
        return sure(Job::Lock);
    }
    if has(&["sleep", "hibernate"]) {
        return power(Job::Sleep);
    }
    if has(&["restart", "reboot"]) {
        return power(Job::Restart);
    }
    if has(&["shutdown"]) {
        return power(Job::ShutDown);
    }
    // "turn off the computer".
    if said == ["off"] && fixed.iter().any(|x| matches!(*x, "pc" | "computer" | "laptop" | "system")) {
        return sure(Job::ShutDown);
    }
    let verb = fixed.iter().position(|x| !matches!(*x, "please" | "can" | "could" | "you" | "just" | "kindly" | "i" | "want" | "to"))?;
    if OPEN.contains(&fixed[verb]) {
        return for_app(apps, &w[verb + 1..], |id, name| Job::Open { id, name });
    }
    if CLOSE.contains(&fixed[verb]) {
        return for_app(apps, &w[verb + 1..], |id, name| Job::Close { id, name });
    }
    None
}

/// "remind me in 20 min to call home", "remind me to call home at 6 pm".
fn remind(w: &[Word], fixed: &[&str], now: i64) -> Option<Part> {
    let from = fixed.iter().position(|x| matches!(*x, "remind" | "reminder"))? + 1;
    let mut found: Option<(i64, std::ops::Range<usize>)> = None;
    for i in from..fixed.len() {
        let rest = &fixed[i + 1..];
        let got = match fixed[i] {
            "in" | "after" => span(rest).map(|(m, n)| (now + i64::from(m), i..i + 1 + n)),
            "at" => clock(rest).map(|(m, n, clear)| {
                let today = now.div_euclid(DAY) * DAY;
                let mut at = today + i64::from(m);
                // "at 6" in the afternoon is this evening.
                if at <= now && !clear && m < 12 * 60 && at + 12 * 60 > now {
                    at += 12 * 60;
                }
                let mut end = i + 1 + n;
                if fixed.get(end) == Some(&"tomorrow") {
                    (at, end) = (today + DAY + i64::from(m), end + 1);
                } else if at <= now {
                    at += DAY;
                }
                (at, i..end)
            }),
            _ => None,
        };
        // The last one said is the time; "at the bank" is none.
        found = got.or(found);
    }
    let (at, taken) = found?;
    let rest: Vec<&str> = w.iter().enumerate().skip(from).filter(|(i, _)| !taken.contains(i)).map(|(_, w)| w.raw.as_str()).collect();
    let rest: Vec<&str> = rest.into_iter().skip_while(|x| matches!(x.to_lowercase().as_str(), "me" | "to" | "that" | "about" | "," | "for")).collect();
    let what = rest.join(" ").replace(" ,", ",");
    (!what.is_empty()).then(|| sure(Job::Remind { at, what })).flatten()
}

/// The jobs in a sentence, its parts joined with "and", "then" or a comma.
fn jobs(w: &[Word], apps: &[AppItem], now: i64) -> Option<(Vec<Job>, bool)> {
    // A reminder's words are its own, "and" and all.
    if let Some(p) = w.iter().position(|x| matches!(right(&x.is), "remind" | "reminder")).filter(|p| *p < 3) {
        let _ = p;
        let got = part(w, apps, now)?;
        return Some((got.jobs, got.clear));
    }
    let parts: Vec<&[Word]> = w.split(|x| matches!(x.is.as_str(), "and" | "then" | "," | "also")).filter(|p| !p.is_empty()).collect();
    let mut out: Vec<Job> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let got = part(p, apps, now).or_else(|| match out.last() {
            // "open brave and youtube music".
            Some(Job::Open { .. }) => for_app(apps, p, |id, name| Job::Open { id, name }),
            Some(Job::Close { .. }) => for_app(apps, p, |id, name| Job::Close { id, name }),
            _ => None,
        })?;
        if !got.clear {
            // With one part it can ask which; among several it is no sentence.
            return (parts.len() == 1 && i == 0).then_some((got.jobs, false));
        }
        out.extend(got.jobs);
    }
    (!out.is_empty()).then_some((out, true))
}

/// What `text` means as jobs; `None` when it is no job at all.
pub fn read(text: &str, apps: &[AppItem], now: i64) -> Option<Reading> {
    let all = words(text);
    if all.is_empty() || all.len() > 60 {
        return None;
    }
    let fixed: Vec<&str> = all.iter().map(|w| right(&w.is)).collect();
    let habit = |when: When, once: Option<i64>, w: &[Word]| {
        let (jobs, clear) = jobs(w, apps, now)?;
        if let (When::At { minute, days }, Some(from)) = (when, once) {
            let at = |d: i64| d * DAY + i64::from(minute);
            let today = now.div_euclid(DAY);
            let day = (today + from..).find(|d| days.has(*d) && at(*d) > now)?;
            match &jobs[..] {
                [j] if clear && j.asks() && !matches!(j, Job::Later(..)) => return Some(Reading::Sure(vec![Job::Later(Box::new(j.clone()), (at(day) - now) as u32)])),
                all if clear && !all.iter().any(|j| j.asks() || matches!(j, Job::Cancel | Job::Remind { .. })) => {
                    return Some(Reading::Once(When::At { minute, days: Days::Once(day) }, when, jobs));
                }
                _ => {}
            }
        }
        if let Some(j) = jobs.iter().find(|j| j.asks() || matches!(j, Job::Cancel | Job::Remind { .. })) {
            return Some(Reading::AsksFirst(j.clone()));
        }
        clear.then_some(Reading::Habit(when, jobs))
    };
    if let Some((when, n, once)) = when(&fixed).filter(|(.., once)| once.is_none() || !fixed.iter().any(|x| matches!(*x, "remind" | "reminder"))) {
        let skip = all[n..].iter().take_while(|w| matches!(w.is.as_str(), "," | "then")).count();
        return habit(when, once, &all[n + skip..]);
    }
    if !fixed.iter().take(3).any(|x| matches!(*x, "remind" | "reminder")) {
        for i in 1..fixed.len() {
            if let Some((when, _, once)) = when(&fixed[i..]).filter(|(_, n, _)| i + n == fixed.len()) {
                return habit(when, once, &all[..i]);
            }
        }
    }
    let (jobs, clear) = jobs(&all, apps, now)?;
    Some(if clear { Reading::Sure(jobs) } else { Reading::Maybe(jobs) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Friday, 14:05.
    const NOW: i64 = 20_000 * DAY + 14 * 60 + 5;

    fn apps() -> Vec<AppItem> {
        ["Brave", "YouTube Music", "Notepad", "Notepad++", "Spotify", "Google Chrome", "Volume Mixer Pro", "Task Manager", "Visual Studio Code"].map(|n| AppItem { name: n.into(), id: n.to_lowercase() }).to_vec()
    }

    fn open(name: &str) -> Job {
        Job::Open { id: name.to_lowercase(), name: name.into() }
    }

    fn does(text: &str) -> Vec<Job> {
        match read(text, &apps(), NOW) {
            Some(Reading::Sure(j)) => j,
            other => panic!("{text}: {other:?}"),
        }
    }

    #[test]
    fn everyday_sentences_do_what_they_say() {
        let one: &[(&str, Job)] = &[
            ("volume 30", Job::Volume(30)),
            ("put volume to 30", Job::Volume(30)),
            ("Set the volume to 45%", Job::Volume(45)),
            ("sound at fifty percent", Job::Volume(50)),
            ("volume full", Job::Volume(100)),
            ("volume up", Job::VolumeBy(10)),
            ("increase the volume", Job::VolumeBy(10)),
            ("increase volume by 20", Job::VolumeBy(20)),
            ("reduce volume to 20", Job::Volume(20)),
            ("make it louder", Job::VolumeBy(10)),
            ("mute", Job::Mute(true)),
            ("unmute the sound", Job::Mute(false)),
            ("turn off the sound", Job::Mute(true)),
            ("mute my mic", Job::Mic(true)),
            ("mic on", Job::Mic(false)),
            ("brightness 60", Job::Brightness(60)),
            ("reduce brightness", Job::BrightnessBy(-10)),
            ("make the screen brighter", Job::BrightnessBy(10)),
            ("wifi off", Job::Wifi(false)),
            ("switch off wifi", Job::Wifi(false)),
            ("turn on Wi-Fi please", Job::Wifi(true)),
            ("turn off wi fi", Job::Wifi(false)),
            ("bluetooth on", Job::Bluetooth(true)),
            ("night light on", Job::NightLight(true)),
            ("turn on night mode", Job::NightLight(true)),
            ("dark mode", Job::Dark(true)),
            ("switch to light mode", Job::Dark(false)),
            ("turn off dark mode", Job::Dark(false)),
            ("battery saver on", Job::Saver(true)),
            ("open brave", open("Brave")),
            ("please open the youtube music app", open("YouTube Music")),
            ("start spotify", open("Spotify")),
            ("launch chrome", open("Google Chrome")),
            ("open vsc", open("Visual Studio Code")),
            ("close notepad", Job::Close { id: "notepad".into(), name: "Notepad".into() }),
            ("timer 10", Job::Timer(10)),
            ("set a timer for 20 minutes", Job::Timer(20)),
            ("timer half an hour", Job::Timer(30)),
            ("start a 5 min timer", Job::Timer(5)),
            ("play", Job::PlayPause),
            ("pause the music", Job::PlayPause),
            ("stop music", Job::PlayPause),
            ("next", Job::Next),
            ("skip this song", Job::Next),
            ("previous song", Job::Previous),
            ("take a screenshot", Job::Shot),
            ("lock", Job::Lock),
            ("lock my laptop", Job::Lock),
            ("sleep", Job::Sleep),
            ("sleep in 30 min", Job::Later(Box::new(Job::Sleep), 30)),
            ("shut down in 1 hour", Job::Later(Box::new(Job::ShutDown), 60)),
            ("turn off the computer", Job::ShutDown),
            ("restart the pc", Job::Restart),
            ("cancel shutdown", Job::Cancel),
        ];
        for (text, job) in one {
            assert_eq!(does(text), [job.clone()], "{text}");
        }
    }

    #[test]
    fn several_are_joined_and_an_app_after_and_is_opened_too() {
        assert_eq!(does("open brave and youtube music"), [open("Brave"), open("YouTube Music")]);
        assert_eq!(does("open brave, spotify and volume 30"), [open("Brave"), open("Spotify"), Job::Volume(30)]);
        assert_eq!(does("wifi on and brightness 80 then play music"), [Job::Wifi(true), Job::Brightness(80), Job::PlayPause]);
        assert_eq!(does("mute & lock"), [Job::Mute(true), Job::Lock]);
    }

    #[test]
    fn slips_are_forgiven() {
        assert_eq!(does("brigtness 60"), [Job::Brightness(60)]);
        assert_eq!(does("volme 20"), [Job::Volume(20)]);
        assert_eq!(does("turn on bluetoth"), [Job::Bluetooth(true)]);
        assert_eq!(does("take a screenshoot"), [Job::Shot]);
    }

    #[test]
    fn reminders_keep_their_words() {
        let today = NOW - 14 * 60 - 5;
        let of = |at: i64, what: &str| Job::Remind { at, what: what.into() };
        assert_eq!(does("remind me in 20 min to call home"), [of(NOW + 20, "call home")]);
        assert_eq!(does("Remind me to buy milk and eggs at 6 pm"), [of(today + 18 * 60, "buy milk and eggs")]);
        assert_eq!(does("remind me at 6 to meet Ravi at the bank"), [of(today + 18 * 60, "meet Ravi at the bank")]);
        assert_eq!(does("remind me to pay rent at 9 am"), [of(today + DAY + 9 * 60, "pay rent")]);
        assert_eq!(does("remind me to pay rent at 9 am tomorrow"), [of(today + DAY + 9 * 60, "pay rent")]);
        assert_eq!(read("remind me to call home", &apps(), NOW), None, "no time: nothing is guessed");
    }

    #[test]
    fn what_is_not_clear_is_asked_and_not_done() {
        let asked = |text: &str| match read(text, &apps(), NOW) {
            Some(Reading::Maybe(j)) => j,
            other => panic!("{text}: {other:?}"),
        };
        assert_eq!(asked("volume"), [Job::Volume(50), Job::Mute(true)]);
        assert_eq!(asked("brightness 300"), [Job::Brightness(100)]);
        assert_eq!(asked("wifi"), [Job::Wifi(true), Job::Wifi(false)]);
        assert_eq!(asked("open spotfy"), [open("Spotify")]);
        assert!(asked("open spotfy").len() <= 2);
    }

    #[test]
    fn other_searches_stay_searches() {
        for text in ["volume mixer", "sleep music", "notepad", "brave", "next js docs", "play store", "sound settings", "lock screen", "open", "open the door", "how to restart a router", "dark souls", "timer app", "restart explorer", "12 + 30", "wifi password", "shutdown timer app", "", "and", "delete file", "send mail to ravi", "pay 100 to ravi", "cmd /c del x"] {
            assert_eq!(read(text, &apps(), NOW), None, "{text}");
        }
    }

    #[test]
    fn habits_are_read_from_either_end() {
        let night = vec![Job::NightLight(true)];
        let at = |h: u16, m: u16, days: Days| When::At { minute: h * 60 + m, days };
        let all: Vec<(&str, When, Vec<Job>)> = vec![
            ("when headphones connect, open youtube music", When::Headphones, vec![open("YouTube Music")]),
            ("when I connect my headphones open spotify", When::Headphones, vec![open("Spotify")]),
            ("open youtube music when my headphones connect", When::Headphones, vec![open("YouTube Music")]),
            ("daily at 10 pm turn on night light", at(22, 0, Days::Every), night.clone()),
            ("everyday at 10 pm turn on night light", at(22, 0, Days::Every), night.clone()),
            ("turn on night light at 10pm daily", at(22, 0, Days::Every), night.clone()),
            ("fridays at 9 pm turn on night light", at(21, 0, Days::On(4)), night.clone()),
            ("weekdays at 9 pm turn on night light", at(21, 0, Days::Weekdays), night.clone()),
            ("turn on night light every day at 22:30", at(22, 30, Days::Every), night.clone()),
            ("at 10 pm every day turn on night light", at(22, 0, Days::Every), night),
            ("when battery is below 20, brightness 30", When::BatteryBelow(20), vec![Job::Brightness(30)]),
            ("if the battery goes under 15% battery saver on and brightness 20", When::BatteryBelow(15), vec![Job::Saver(true), Job::Brightness(20)]),
            ("when I plug in, brightness 80", When::Plugged(true), vec![Job::Brightness(80)]),
            ("when the charger is unplugged brightness 40", When::Plugged(false), vec![Job::Brightness(40)]),
            ("every weekday at 9 open brave", at(9, 0, Days::Weekdays), vec![open("Brave")]),
            ("every friday at 5 pm play music", at(17, 0, Days::On(4)), vec![Job::PlayPause]),
            ("on weekends at 11 volume 40", at(11, 0, Days::Weekend), vec![Job::Volume(40)]),
        ];
        for (text, when, jobs) in all {
            assert_eq!(read(text, &apps(), NOW), Some(Reading::Habit(when, jobs)), "{text}");
        }
    }

    #[test]
    fn a_time_without_every_is_once_and_the_habit_comes_second() {
        // It is a Friday, 14:05.
        let today = NOW.div_euclid(DAY);
        let night = vec![Job::NightLight(true)];
        for (text, h, m, day, each) in [
            ("at 10 pm turn on night light", 22, 0, 0, Days::Every),
            ("turn on night light at 10pm", 22, 0, 0, Days::Every),
            ("turn on night light at 14:06", 14, 6, 0, Days::Every),
            ("turn on night light at 14:05", 14, 5, 1, Days::Every),
            ("at 9 turn on night light", 9, 0, 1, Days::Every),
            ("today at 10 pm turn on night light", 22, 0, 0, Days::Every),
            ("tonight at 10 turn on night light", 22, 0, 0, Days::Every),
            ("turn on night light at 10 tonight", 22, 0, 0, Days::Every),
            ("tomorrow at 10 pm turn on night light", 22, 0, 1, Days::Every),
            ("turn on night light at 10 pm tomorrow", 22, 0, 1, Days::Every),
            ("on friday at 5 pm turn on night light", 17, 0, 0, Days::On(4)),
            ("on friday at 2 pm turn on night light", 14, 0, 7, Days::On(4)),
            ("monday at 9 turn on night light", 9, 0, 3, Days::On(0)),
            ("turn on night light at noon", 12, 0, 1, Days::Every),
        ] {
            let at = |days| When::At { minute: h * 60 + m, days };
            assert_eq!(read(text, &apps(), NOW), Some(Reading::Once(at(Days::Once(today + day)), at(each), night.clone())), "{text}");
        }
        // What asks first can wait for a time, and still asks.
        assert_eq!(does("at 11 pm shut down"), vec![Job::Later(Box::new(Job::ShutDown), 535)]);
        assert_eq!(does("wifi off at 14:15"), vec![Job::Later(Box::new(Job::Wifi(false)), 10)]);
        assert!(matches!(read("at 10 pm shut down and mute", &apps(), NOW), Some(Reading::AsksFirst(Job::ShutDown))));
    }

    #[test]
    fn what_always_asks_can_be_no_habit() {
        for (text, job) in [("every day at 11 pm shut down", Job::ShutDown), ("every day at 11 pm sleep", Job::Sleep), ("when battery is below 10 wifi off", Job::Wifi(false)), ("when I plug in, close notepad", Job::Close { id: "notepad".into(), name: "Notepad".into() })] {
            assert_eq!(read(text, &apps(), NOW), Some(Reading::AsksFirst(job)), "{text}");
        }
        for j in [Job::Sleep, Job::Restart, Job::ShutDown, Job::Wifi(false), Job::Later(Box::new(Job::ShutDown), 5)] {
            assert!(j.asks(), "{j:?}");
        }
        assert!(!Job::Wifi(true).asks() && !Job::Lock.asks());
    }
}
