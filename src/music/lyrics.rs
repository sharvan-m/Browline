//! Synced lyrics from LRCLIB (opt-in: `[music] lyrics = true`).

#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    pub at_ms: u32,
    pub text: String,
}

use super::song::{Asked, Hit};
use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::net::{Net, url_encode};

/// How long to wait before asking again when the network fails.
const AGAIN_MS: [u64; 2] = [2_000, 15_000];
/// At most this many searches for one song.
const SEARCHES: usize = 6;

/// Parses "[mm:ss]" / "[mm:ss.xx]" / "[mm:ss.xxx]" stamps (several per line
/// allowed). Lines without a valid stamp, like "[ar:...]", are ignored.
pub fn parse_lrc(s: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    let mut offset = 0i32;
    for raw in s.strip_prefix('\u{feff}').unwrap_or(s).lines() {
        if let Some(value) = raw.trim().strip_prefix("[offset:").and_then(|s| s.strip_suffix(']')) {
            if let Ok(ms) = value.trim().parse() {
                offset = ms;
            }
            continue;
        }
        let mut rest = raw;
        let mut stamps = Vec::new();
        while let Some(after) = rest.trim_start().strip_prefix('[') {
            let Some(end) = after.find(']') else { break };
            match parse_stamp(&after[..end]) {
                Some(ms) => stamps.push(ms),
                None => break,
            }
            rest = &after[end + 1..];
        }
        let text = rest.trim();
        out.extend(stamps.into_iter().map(|at_ms| LyricLine { at_ms, text: text.to_string() }));
    }
    out.sort_by_key(|l| l.at_ms);
    // Positive LRC offsets bring the text forward. Sort before clamping at zero.
    if offset != 0 {
        for line in &mut out {
            line.at_ms = (i64::from(line.at_ms) - i64::from(offset)).clamp(0, i64::from(u32::MAX)) as u32;
        }
    }
    out
}

fn parse_stamp(t: &str) -> Option<u32> {
    let (mm, rest) = t.split_once(':')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(mm.trim()) || rest.ends_with('.') {
        return None;
    }
    let mm: u32 = mm.trim().parse().ok()?;
    let (ss, frac) = rest.split_once('.').unwrap_or((rest, ""));
    if !digits(ss) {
        return None;
    }
    let ss: u32 = ss.parse().ok()?;
    if ss >= 60 || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let frac_ms = match frac.len() {
        0 => 0,
        1 => frac.parse::<u32>().ok()? * 100,
        2 => frac.parse::<u32>().ok()? * 10,
        _ => frac[..3].parse::<u32>().ok()?,
    };
    let ms = u64::from(mm) * 60_000 + u64::from(ss) * 1000 + u64::from(frac_ms);
    u32::try_from(ms).ok()
}

/// The line being sung at `pos_ms`: the last one that has started.
pub fn current_line(lines: &[LyricLine], pos_ms: u64) -> Option<usize> {
    let n = lines.partition_point(|l| l.at_ms as u64 <= pos_ms);
    n.checked_sub(1)
}

/// What we know about a track when asking for its lyrics.
pub struct TrackQuery {
    pub key: (String, String),
    pub album: String,
    pub duration_ms: u64,
}

/// Fetches synced lyrics once in the background and sends
/// `AppEvent::Lyrics` (empty lines when there are none). Nothing is sent when
/// nobody could be asked: that says nothing about the song.
pub fn fetch(tx: EventSender, q: TrackQuery) {
    crate::net::spawn("lyrics", move || match patiently(&q) {
        Ok(lines) => tx.send(AppEvent::Lyrics { key: q.key, duration_ms: q.duration_ms, lines }),
        Err(e) => log::debug(&format!("lyrics lookup failed: {e}")),
    });
}

/// Looks again a little later when the server is busy or the network away.
fn patiently(q: &TrackQuery) -> windows::core::Result<Vec<LyricLine>> {
    for ms in AGAIN_MS {
        match lookup(q) {
            Ok(lines) => return Ok(lines),
            Err(e) => log::debug(&format!("lyrics lookup, again soon: {e}")),
        }
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    lookup(q)
}

fn hit(v: &serde_json::Value) -> Hit<'_> {
    let s = |k: &str| v.get(k).and_then(|x| x.as_str());
    Hit {
        name: s("trackName").unwrap_or_default(),
        artist: s("artistName").unwrap_or_default(),
        album: s("albumName").unwrap_or_default(),
        duration_ms: (v.get("duration").and_then(|d| d.as_f64()).unwrap_or(0.0) * 1000.0) as u64,
        synced: s("syncedLyrics"),
    }
}

/// What to search for, one after the other: the name with its artist first,
/// then the name alone, then with what else the title says.
fn searches(asked: &Asked, artist: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    let by = |n: &str, a: &str| format!("artist_name={}&track_name={}", url_encode(a), url_encode(n));
    for n in asked.names.iter().take(2).filter(|_| !artist.is_empty()) {
        add(by(n, artist));
    }
    for n in asked.names.iter().take(3) {
        add(format!("track_name={}", url_encode(n)));
    }
    if let (Some(n), Some(a)) = (asked.names.first(), asked.about.first()) {
        add(format!("q={}", url_encode(&format!("{n} {a}"))));
    }
    // "Artist - Song": the song is the second name, the artist the first.
    if let [_, a, n, ..] = &asked.names[..] {
        add(by(n, a));
    }
    out.truncate(SEARCHES);
    out
}

fn lookup(q: &TrackQuery) -> windows::core::Result<Vec<LyricLine>> {
    let net = Net::new()?;
    let (title, artist) = (&q.key.0, &q.key.1);
    let base = "https://lrclib.net/api";
    let exact = format!(
        "{base}/get?artist_name={}&track_name={}&album_name={}&duration={}",
        url_encode(artist),
        url_encode(title),
        url_encode(&q.album),
        (q.duration_ms + 500) / 1000
    );
    if let Some(lines) = net.json_or_busy(&exact)?.as_ref().and_then(|v| v.get("syncedLyrics")?.as_str().map(parse_lrc)).filter(|l| !l.is_empty()) {
        return Ok(lines);
    }
    let asked = Asked::new(title, artist, &q.album, q.duration_ms);
    let artist = artist.trim().trim_end_matches(" - Topic");
    for s in searches(&asked, artist) {
        let Some(serde_json::Value::Array(found)) = net.json_or_busy(&format!("{base}/search?{s}"))? else { continue };
        let hits: Vec<Hit> = found.iter().map(hit).collect();
        if let Some(lines) = asked.choose(&hits).map(parse_lrc).filter(|l| !l.is_empty()) {
            return Ok(lines);
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(at_ms: u32, text: &str) -> LyricLine {
        LyricLine { at_ms, text: text.into() }
    }

    #[test]
    fn parses_multiple_stamps_per_line() {
        let v = parse_lrc("[00:12.50][01:02]Chorus\n[00:05.1] Verse one ");
        assert_eq!(v, [l(5_100, "Verse one"), l(12_500, "Chorus"), l(62_000, "Chorus")]);
    }

    #[test]
    fn ignores_metadata_tags() {
        let v = parse_lrc("[ar:Someone]\n[ti:Song]\n[length: 03:20]\n[00:01.00]Hi\nno stamp here");
        assert_eq!(v, [l(1_000, "Hi")]);
    }

    #[test]
    fn stamps_outside_the_timeline_do_not_wrap_to_the_start() {
        let v = parse_lrc("[71582:47.295]last\n[71582:47.296]overflow\n[00:01]first");
        assert_eq!(v, [l(1_000, "first"), l(u32::MAX, "last")]);
        assert_eq!(parse_stamp("4294967295:59"), None);
    }

    #[test]
    fn three_digit_fractions_are_milliseconds() {
        assert_eq!(parse_lrc("[00:01.250]x"), [l(1_250, "x")]);
    }

    #[test]
    fn current_line_before_first_is_none() {
        let v = [l(5_000, "a"), l(9_000, "b")];
        assert_eq!(current_line(&v, 4_999), None);
        assert_eq!(current_line(&[], 10), None);
    }

    #[test]
    fn current_line_picks_last_started() {
        let v = [l(5_000, "a"), l(9_000, "b"), l(12_000, "c")];
        assert_eq!(current_line(&v, 5_000), Some(0));
        assert_eq!(current_line(&v, 11_999), Some(1));
        assert_eq!(current_line(&v, 99_000), Some(2));
    }

    #[test]
    fn a_bom_does_not_hide_the_first_line() {
        let lines = parse_lrc("\u{feff}[00:01]one\r\n[00:02]two");
        assert_eq!(lines, [l(1000, "one"), l(2000, "two")]);
    }

    #[test]
    fn repeated_stamps_with_spaces_share_the_same_text() {
        let lines = parse_lrc("[00:07] \t[00:03] Chorus\n[00:09] [Outro]");
        assert_eq!(lines, [l(3000, "Chorus"), l(7000, "Chorus"), l(9000, "[Outro]")]);
    }

    #[test]
    fn only_digits_make_up_a_timestamp() {
        for bad in ["+1:02", "01:+2", "1:02.", "1:2.3x", "01:60", "01:12.３"] {
            assert_eq!(parse_stamp(bad), None, "{bad}");
        }
        assert_eq!(parse_stamp("1:02.3456"), Some(62_345));
    }

    #[test]
    fn an_offset_applies_to_the_whole_track_even_after_the_first_verse() {
        assert_eq!(parse_lrc("[00:01]one\n[offset:+250]\n[00:02]two"), [l(750, "one"), l(1750, "two")]);
        assert_eq!(parse_lrc("[offset:-500]\n[00:01]one"), [l(1500, "one")]);
        assert_eq!(parse_lrc("[offset:bad]\n[00:01]one"), [l(1000, "one")]);
        assert_eq!(parse_lrc("[offset:1500]\n[00:01]one"), [l(0, "one")]);
    }

    #[test]
    fn the_last_line_at_zero_wins_after_an_offset() {
        let lines = parse_lrc("[offset:2000]\n[00:02]b\n[00:01]a\n[00:03]c");
        assert_eq!(current_line(&lines, 0), Some(1));
        assert_eq!(lines[1].text, "b");
        assert_eq!(current_line(&lines, 1000), Some(2));
        assert_eq!(current_line(&lines, 999), Some(1));
        assert_eq!(parse_lrc("[offset:-1]\n[71582:47.295]x"), [l(u32::MAX, "x")]);
    }

}

#[cfg(test)]
mod live {
    use super::*;

    /// Network check, run by hand: `cargo test live_lookup -- --ignored`.
    #[test]
    #[ignore]
    fn live_lookup_finds_a_well_known_song() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let q = TrackQuery {
            key: ("Bohemian Rhapsody".into(), "Queen".into()),
            album: "A Night at the Opera".into(),
            duration_ms: 354_000,
        };
        let lines = lookup(&q).expect("request works");
        assert!(lines.len() > 20, "got {} lines", lines.len());
    }

    /// Titles as video sites give them; says only how many lines were found.
    /// The server allows only so many questions a minute: not to be run often.
    #[test]
    #[ignore]
    fn live_lookup_with_titles_of_videos() {
        let cases = [
            ("Arabic Kuthu - Lyric Video | Beast | Thalapathy Vijay | Nelson | Anirudh", "Sun TV", 280, true),
            ("BEAST - Arabic Kuthu Official Lyric Video | Thalapathy Vijay | Anirudh Ravichander", "Sun TV", 280, true),
            ("Arabic Kuthu (From \"Beast\")", "Anirudh Ravichander - Topic", 280, true),
            ("Arabic Kuthu (From \"Beast\")", "Anirudh Ravichander & Jonita Gandhi", 280, true),
            ("Kesariya", "Sony Music India", 268, true),
            ("Kesariya - Brahmāstra | Ranbir Kapoor | Alia Bhatt | Pritam | Arijit Singh | Amitabh Bhattacharya", "Sony Music India", 268, true),
            ("JAILER - Hukum Lyric Video | Superstar Rajinikanth | Sun Pictures | Anirudh | Nelson", "Sun TV", 208, true),
            ("Master - Vaathi Coming Lyric Video | Thalapathy Vijay | Anirudh Ravichander", "Sony Music South", 228, true),
            ("Tum Hi Ho Aashiqui 2 Full Song With Lyrics | Aditya Roy Kapur, Shraddha Kapoor", "T-Series", 262, false),
            ("LYRICAL: Tum Hi Ho | Aashiqui 2 | Arijit Singh", "T-Series", 262, true),
            ("The Weeknd - Blinding Lights (Official Audio)", "TheWeekndVEVO", 200, true),
            ("Ed Sheeran - Perfect (Official Music Video)", "Ed Sheeran", 280, true),
            ("Blinding Lights", "The Weeknd", 200, true),
            // Nothing may be found for these.
            ("Perfect", "Sun TV", 280, false),
            ("Arabic Kuthu | Cover | Anirudh", "Some Channel", 280, false),
            ("Arabic Kuthu - Lyric Video | Beast | Anirudh", "Sun TV", 300, false),
            ("Blinding Lights", "Lena Marsh Nobody", 200, false),
            ("How to fix a bicycle | Part 2", "Some Channel", 280, false),
        ];
        let next = std::sync::Mutex::new(cases.iter());
        let wrong = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    unsafe {
                        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                    }
                    loop {
                        let Some(&(title, artist, secs, want)) = next.lock().unwrap().next() else { break };
                        let q = TrackQuery { key: (title.into(), artist.into()), album: String::new(), duration_ms: secs * 1000 };
                        let at = std::time::Instant::now();
                        let n = patiently(&q).map(|l| l.len());
                        println!("{} {n:?} {:.1}s {title} | {artist}", if n.as_ref().is_ok_and(|n| (*n > 0) == want) { "ok   " } else { "WRONG" }, at.elapsed().as_secs_f32());
                        if !n.is_ok_and(|n| (n > 0) == want) {
                            wrong.lock().unwrap().push(title);
                        }
                    }
                });
            }
        });
        assert!(wrong.lock().unwrap().is_empty(), "{:?}", wrong.lock().unwrap());
    }
}
