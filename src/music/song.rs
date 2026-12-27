//! Which song a video's title and channel mean, and whether an answer of the
//! lyrics search is that very song. When in doubt it is not: no lyrics are
//! better than another song's.

/// A name in small letters, with only letters and digits, words apart.
pub fn plain(s: &str) -> String {
    let small = s.to_lowercase();
    let kept: String = small.chars().filter(|c| !matches!(c, '\'' | '’' | '‘' | '`' | '´')).map(|c| if c.is_alphanumeric() { bare(c) } else { ' ' }).collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The letter without its accent, for the ones used in names.
fn bare(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' | 'ı' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ś' | 'š' | 'ş' => 's',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        'ğ' => 'g',
        c => c,
    }
}

fn words(s: &str) -> Vec<String> {
    plain(s).split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Whether `part`'s words stand next to each other in `whole`.
fn within(part: &str, whole: &str) -> bool {
    !part.is_empty() && format!(" {whole} ").contains(&format!(" {part} "))
}

/// Words that say what kind of upload it is, never a song's name by themselves.
const KIND: [&str; 18] = [
    "official", "video", "videos", "audio", "lyric", "lyrics", "lyrical", "visualizer", "visualiser", "hd", "hq", "4k", "8k", "mv", "1080p", "remastered", "fullscreen", "uhd",
];
/// Words that go with those, as in "Full Video Song", but are names' too.
const BESIDE: [&str; 6] = ["full", "song", "songs", "music", "with", "the"];

fn is_kind(w: &str) -> bool {
    KIND.contains(&w)
}

/// Without "Official Lyric Video" at its end or "Lyrical:" in front.
fn trim_kind(part: &str) -> String {
    let mut w: Vec<&str> = part.split_whitespace().collect();
    let kind = |x: &str| {
        let p = plain(x);
        (p.is_empty() || is_kind(&p), p.is_empty() || BESIDE.contains(&p.as_str()))
    };
    let tail = w.iter().rev().take_while(|x| { let (a, b) = kind(x); a || b }).count();
    if w[w.len() - tail..].iter().any(|x| is_kind(&plain(x))) {
        w.truncate(w.len() - tail);
    }
    w.join(" ")
}

/// The name without what stands in brackets about its film, its guests or the
/// kind of upload. Other brackets, like "(Live)", stay: that is another
/// recording.
fn core(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(i) = rest.find(['(', '[']) {
        let close = if rest.as_bytes()[i] == b'(' { ')' } else { ']' };
        let Some(j) = rest[i..].find(close) else { break };
        let inner = words(&rest[i + 1..i + j]);
        let side = inner.first().is_none_or(|w| matches!(w.as_str(), "from" | "feat" | "ft" | "featuring" | "with")) || inner.iter().any(|w| is_kind(w));
        out.push_str(&rest[..i]);
        if !side {
            out.push_str(&rest[i..=i + j]);
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    // Guests outside of brackets, too.
    let small = out.to_lowercase();
    let cut = [" feat. ", " feat ", " ft. ", " ft ", " - from ", " - remaster"].iter().filter_map(|m| small.find(m)).min();
    if let Some(n) = cut.filter(|n| *n > 0 && small.len() == out.len() && out.is_char_boundary(*n)) {
        out.truncate(n);
    }
    trim_kind(out.trim())
}

/// The parts a video's title is made of, in order: "Song - Lyric Video |
/// Film | Actor" gives the song, the film and the actor.
fn parts(title: &str) -> Vec<String> {
    let mut t = core(title);
    for sep in [" - ", " – ", " — ", " // ", " ~ ", ": "] {
        t = t.replace(sep, "|");
    }
    t.split(['|', '｜', '•', '·']).map(core).filter(|s| !plain(s).is_empty()).collect()
}

/// A name in quotation marks inside the title, as in: Band 'Song' MV.
fn quoted(title: &str) -> Option<String> {
    [('"', '"'), ('“', '”'), ('‘', '’'), ('\'', '\'')].iter().find_map(|(a, b)| {
        let i = title.match_indices(*a).map(|(i, _)| i).find(|i| *i == 0 || title[..*i].ends_with([' ', '(']))?;
        let rest = &title[i + a.len_utf8()..];
        let j = rest.match_indices(*b).map(|(j, _)| j).find(|j| rest[j + b.len_utf8()..].chars().next().is_none_or(|c| !c.is_alphanumeric()))?;
        // `(From "Film")` names the film, not the song.
        let film = title[..i].trim_end().to_lowercase().ends_with("from");
        (!film && j > 0).then(|| rest[..j].trim().to_string())
    })
}

/// Another recording than the song people know, with its own timing.
const VERSIONS: [&str; 15] = [
    "cover", "remix", "live", "slowed", "reverb", "lofi", "lofimix", "mashup", "reprise", "unplugged", "acoustic", "nightcore", "sped", "jukebox", "teaser",
];

const LANGUAGES: [(&str, std::ops::RangeInclusive<char>); 12] = [
    ("tamil", '\u{B80}'..='\u{BFF}'),
    ("telugu", '\u{C00}'..='\u{C7F}'),
    ("kannada", '\u{C80}'..='\u{CFF}'),
    ("malayalam", '\u{D00}'..='\u{D7F}'),
    ("hindi", '\u{900}'..='\u{97F}'),
    ("marathi", '\u{900}'..='\u{97F}'),
    ("bengali", '\u{980}'..='\u{9FF}'),
    ("punjabi", '\u{A00}'..='\u{A7F}'),
    ("gujarati", '\u{A80}'..='\u{AFF}'),
    ("korean", '\u{AC00}'..='\u{D7AF}'),
    ("japanese", '\u{3040}'..='\u{30FF}'),
    ("arabic", '\u{600}'..='\u{6FF}'),
];

/// Channels that put out other people's songs, by a word in their name.
const LABELS: [&str; 24] = [
    "music", "records", "recordings", "tv", "films", "movies", "movie", "entertainment", "audio", "series", "studios", "studio", "pictures", "productions", "cinema", "cinemas", "media", "label", "saregama", "tips", "yrf", "divo", "songs", "channel",
];

/// Words in many artists' names, which say nothing about who it is.
const COMMON: [&str; 14] = ["music", "band", "official", "kumar", "singh", "khan", "sharma", "john", "orchestra", "various", "artists", "from", "with", "lyrics"];

/// One answer of the search.
pub struct Hit<'a> {
    pub name: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub duration_ms: u64,
    pub synced: Option<&'a str>,
}

/// What the player says about the song, taken apart.
pub struct Asked {
    /// What the song may be called, the likeliest first.
    pub names: Vec<String>,
    /// The title's other parts and the artist, for a wider search.
    pub about: Vec<String>,
    /// Everything said, as `plain` words.
    said: String,
    label: bool,
    languages: Vec<usize>,
    duration_ms: u64,
}

/// How far a recording's length may be from the player's.
pub const SLACK_MS: u64 = 3_000;
/// The same when nothing but the name and the length speak for it.
const TIGHT_MS: u64 = 1_500;

fn languages(s: &str) -> Vec<usize> {
    // "Arabic Kuthu" is a song's name: only a language that is not in it counts.
    (0..LANGUAGES.len()).filter(|i| within(LANGUAGES[*i].0, s)).collect()
}

fn artists(s: &str) -> Vec<String> {
    let mut t = s.to_string();
    for sep in [" & ", " feat. ", " feat ", " ft. ", " ft ", " x ", " and ", ";", "/", "+"] {
        t = t.replace(sep, ",");
    }
    t.split(',').map(plain).filter(|a| !a.is_empty()).collect()
}

impl Asked {
    pub fn new(title: &str, artist: &str, album: &str, duration_ms: u64) -> Asked {
        let artist = artist.trim().trim_end_matches(" - Topic").trim();
        let vevo = artist.len() > 4 && artist.is_char_boundary(artist.len() - 4) && artist[artist.len() - 4..].eq_ignore_ascii_case("vevo");
        let artist = if vevo { artist[..artist.len() - 4].trim() } else { artist };
        let parts = parts(title);
        let mut names: Vec<String> = Vec::new();
        let first = parts.first().cloned();
        for n in quoted(title).into_iter().chain([core(title)]).chain(parts.iter().take(3).cloned()) {
            // The language alone is no name.
            if !plain(&n).is_empty() && !LANGUAGES.iter().any(|(l, _)| plain(&n) == *l) && plain(&n) != plain(artist) && !n.contains('|') && !names.iter().any(|o| plain(o) == plain(&n)) {
                names.push(n);
            }
        }
        names.truncate(4);
        if names.is_empty() {
            names.extend(first);
        }
        let about = parts.iter().skip(1).cloned().chain([artist.to_string()]).filter(|s| !s.is_empty()).collect();
        let said = plain(&format!("{title} | {artist} | {album}"));
        let label = words(artist).iter().any(|w| LABELS.contains(&w.as_str()));
        let mut languages = languages(&said);
        languages.retain(|i| !names.iter().any(|n| within(LANGUAGES[*i].0, &plain(n)) && plain(n).split(' ').count() < 4));
        Asked { names, about, said, label, languages, duration_ms }
    }

    /// The name this hit has among the possible ones.
    fn named(&self, h: &Hit) -> Option<String> {
        let (whole, core) = (plain(h.name), plain(&core(h.name)));
        self.names.iter().map(|n| plain(n)).find(|n| !n.is_empty() && (*n == whole || *n == core))
    }

    /// Whether what was said names one of the hit's artists or its film.
    fn known(&self, h: &Hit, name: &str) -> bool {
        // What is left when the song's name is taken out once.
        let said = format!(" {} ", self.said).replacen(&format!(" {name} "), " | ", 1);
        let artist = artists(h.artist).iter().any(|a| {
            within(a, &said) || {
                // Channels like "ArianaGrande", and "Anirudh" for the full name.
                let joined = a.replace(' ', "");
                (joined.len() > 6 && within(&joined, &said)) || a.split(' ').any(|w| w.chars().count() >= 5 && !COMMON.contains(&w) && !LABELS.contains(&w) && within(w, &said))
            }
        });
        if artist {
            return true;
        }
        let album = plain(&core(h.album).replace(['(', '['], "|").split('|').next().unwrap_or_default().to_string());
        let film = quoted_film(h.album).or_else(|| quoted_film(h.name)).unwrap_or(album);
        film.chars().count() >= 3 && film != name && !COMMON.contains(&film.as_str()) && !film.split(' ').all(is_kind) && within(&film, &said)
    }

    /// Whether it is sung in the language asked for, as far as is known.
    fn same_language(&self, h: &Hit, name: &str) -> bool {
        let own = plain(&format!("{} {}", h.name, h.album)).replacen(name, "", 1);
        let theirs = languages(&own);
        if self.languages.is_empty() {
            return theirs.is_empty();
        }
        if !theirs.is_empty() {
            return theirs.iter().any(|l| self.languages.contains(l));
        }
        let text = h.synced.unwrap_or_default();
        self.languages.iter().any(|l| text.chars().any(|c| LANGUAGES[*l].1.contains(&c)))
    }

    fn same_version(&self, h: &Hit) -> bool {
        let theirs = plain(&format!("{} {}", h.name, h.album));
        VERSIONS.iter().all(|v| within(v, &self.said) == within(v, &theirs))
    }

    /// The hit that clearly is the song, the closest in length first.
    pub fn choose<'a>(&self, hits: &[Hit<'a>]) -> Option<&'a str> {
        if self.duration_ms == 0 {
            return None;
        }
        let named: Vec<(&Hit, String)> = hits.iter().filter_map(|h| self.named(h).map(|n| (h, n))).collect();
        let off = |h: &Hit| h.duration_ms.abs_diff(self.duration_ms);
        let usable = |h: &Hit, name: &str| h.synced.is_some_and(|s| !s.trim().is_empty()) && off(h) <= SLACK_MS && self.same_language(h, name) && self.same_version(h);
        let best = |list: Vec<&Hit<'a>>| list.into_iter().min_by_key(|h| off(h)).and_then(|h| h.synced);
        if let Some(found) = best(named.iter().filter(|(h, n)| usable(h, n) && self.known(h, n)).map(|(h, _)| *h).collect()) {
            return Some(found);
        }
        // A label's channel and the bare name say nothing about who sings:
        // then most songs of that name must be by the same artist.
        if !self.label || self.about.len() > 1 || named.len() < 5 {
            return None;
        }
        let near: Vec<&Hit> = named.iter().filter(|(h, n)| usable(h, n) && off(h) <= TIGHT_MS).map(|(h, _)| *h).collect();
        let shared = |a: &String| named.iter().filter(|(h, _)| within(a, &plain(h.artist))).count() * 3 >= named.len() * 2;
        best(near.into_iter().filter(|h| artists(h.artist).iter().any(shared)).collect())
    }
}

/// The film in `(From "Film")`.
fn quoted_film(s: &str) -> Option<String> {
    let i = s.to_lowercase().find("from ").filter(|i| s.is_char_boundary(*i))?;
    let rest = s.get(i + 5..)?;
    let film = plain(rest.split([')', ']']).next().unwrap_or_default());
    (!film.is_empty()).then_some(film)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit<'a>(name: &'a str, artist: &'a str, album: &'a str, secs: u64) -> Hit<'a> {
        Hit { name, artist, album, duration_ms: secs * 1000, synced: Some("[00:01]la") }
    }

    fn found(title: &str, artist: &str, secs: u64, hits: &[Hit]) -> bool {
        Asked::new(title, artist, "", secs * 1000).choose(hits).is_some()
    }

    #[test]
    fn a_videos_title_is_taken_apart() {
        let names = |t: &str, a: &str| Asked::new(t, a, "", 1).names;
        assert_eq!(names("Blue Hills - Lyric Video | Harbour | Ada Quill | Tom Reed", "Sun Music")[0], "Blue Hills");
        assert!(names("HARBOUR - Blue Hills Official Lyric Video | Ada Quill", "Sun Music").contains(&"Blue Hills".to_string()));
        assert_eq!(names("Lyrical: Blue Hills | Harbour", "T-Series")[0], "Blue Hills");
        assert_eq!(names("Blue Hills Full Video Song", "Sun Music")[0], "Blue Hills");
        assert_eq!(names("The Tides 'Blue Hills' Official MV", "tides")[0], "Blue Hills");
        assert_eq!(names("Blue Hills (From \"Harbour\")", "Ada Quill")[0], "Blue Hills");
        assert_eq!(names("Love Song", "Ada Quill")[0], "Love Song", "a name of its own");
        assert_eq!(names("Ada Quill - Blue Hills (feat. Tom)", "Ada Quill - Topic"), ["Ada Quill - Blue Hills", "Blue Hills"]);
        for odd in ["", "|", "()", "'", "Official Video", "[", "ß - ẞ | “"] {
            Asked::new(odd, odd, odd, 1).choose(&[hit(odd, odd, odd, 1)]);
        }
    }

    #[test]
    fn the_artist_or_the_film_must_be_named() {
        let t = "Blue Hills - Lyric Video | Harbour | Ada Quill";
        assert!(found(t, "Sun Music", 200, &[hit("Blue Hills", "Ada Quill & Tom Reed", "Songs", 201)]));
        assert!(found(t, "Sun Music", 200, &[hit("Blue Hills", "Someone", "Harbour (Original Motion Picture Soundtrack)", 201)]));
        assert!(found(t, "Sun Music", 200, &[hit("Blue Hills (From \"Harbour\")", "Someone", "x", 199)]));
        assert!(!found(t, "Sun Music", 200, &[hit("Blue Hills", "Another One", "Elsewhere", 200)]), "only the name is the same");
        assert!(!found(t, "Sun Music", 200, &[hit("Blue Hills Again", "Ada Quill", "Harbour", 200)]), "another song of hers");
        assert!(!found("Blue Hills", "Ada Quill", 200, &[hit("Blue Hills", "Blue Hills", "Blue Hills", 200)]), "the name itself says nothing");
    }

    #[test]
    fn another_length_language_or_recording_is_refused() {
        let ok = hit("Blue Hills", "Ada Quill", "Harbour", 200);
        assert!(!found("Blue Hills | Ada Quill", "Sun Music", 204, &[hit("Blue Hills", "Ada Quill", "Harbour", 200)]));
        assert!(!found("Blue Hills | Ada Quill", "Sun Music", 0, &[hit("Blue Hills", "Ada Quill", "Harbour", 0)]), "no length, no timing");
        assert!(!found("Blue Hills | Ada Quill", "Sun Music", 200, &[hit("Blue Hills", "Ada Quill", "Harbour (Kannada)", 200)]));
        assert!(!found("Blue Hills | Telugu | Ada Quill", "Sun Music", 200, &[ok]));
        let telugu = Hit { synced: Some("[00:01]లా"), ..hit("Blue Hills", "Ada Quill", "Harbour", 200) };
        assert!(found("Blue Hills | Telugu | Ada Quill", "Sun Music", 200, &[telugu]));
        assert!(!found("Blue Hills | Cover | Ada Quill", "Tom", 200, &[hit("Blue Hills", "Ada Quill", "Harbour", 200)]));
        assert!(!found("Blue Hills (Live) | Ada Quill", "Tom", 200, &[hit("Blue Hills", "Ada Quill", "Harbour", 200)]));
        assert!(found("Arabic Hills | Ada Quill", "Sun Music", 200, &[hit("Arabic Hills", "Ada Quill", "Harbour", 200)]), "a language in the name");
    }

    #[test]
    fn a_label_with_a_bare_name_needs_everyone_to_agree() {
        let same = || (0..6).map(|_| hit("Blue Hills", "Ada Quill, Tom Reed", "Harbour", 200)).collect::<Vec<_>>();
        assert!(found("Blue Hills", "Sun Music", 200, &same()));
        assert!(!found("Blue Hills", "Lena Marsh", 200, &same()), "an artist who is not among them");
        let mut mixed = same();
        mixed.extend((0..4).map(|_| hit("Blue Hills", "Another One", "x", 180)));
        assert!(!found("Blue Hills", "Sun Music", 200, &mixed));
        assert!(!found("Blue Hills", "Sun Music", 200, &same()[..3]), "too few to tell");
    }

    #[test]
    fn the_closest_in_length_is_taken() {
        let a = Hit { synced: Some("a"), ..hit("Blue Hills", "Ada Quill", "x", 202) };
        let b = Hit { synced: Some("b"), ..hit("Blue Hills", "Ada Quill", "x", 200) };
        assert_eq!(Asked::new("Blue Hills", "Ada Quill", "", 200_000).choose(&[a, b]), Some("b"));
    }
}
