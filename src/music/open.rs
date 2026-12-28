//! A click on the song goes to where it plays: the player's window and, in a
//! browser, the tab.

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, TreeScope_Children,
    UIA_CONTROLTYPE_ID, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_InvokePatternId, UIA_NamePropertyId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::search::running;
use crate::taskbar::tasks::{self, TaskWindow};
use crate::taskbar::{pins, winwatch};

/// Browsers by program name: what plays there is in one tab of many.
pub const BROWSERS: [&str; 11] = ["brave", "chrome", "msedge", "firefox", "opera", "vivaldi", "chromium", "arc", "zen", "librewolf", "waterfox"];
/// Websites that play, as their tabs name them.
const SITES: [&str; 7] = ["youtube music", "youtube", "spotify", "soundcloud", "apple music", "tidal", "deezer"];
/// Parts of a browser's window looked at for its tabs, and for how long.
const MOST_PARTS: usize = 600;
const MOST_MS: u128 = 1500;

/// A website that plays, with its own button in Listen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Site {
    YouTube,
    YouTubeMusic,
}

impl Site {
    pub const ALL: [Site; 2] = [Site::YouTube, Site::YouTubeMusic];

    pub fn name(self) -> &'static str {
        match self {
            Site::YouTube => "YouTube",
            Site::YouTubeMusic => "YouTube Music",
        }
    }

    pub fn url(self) -> &'static str {
        match self {
            Site::YouTube => "https://www.youtube.com/",
            Site::YouTubeMusic => "https://music.youtube.com/",
        }
    }

    /// The site installed as an app, by the name it plays under: Chromium's
    /// app ids are made from the address, the same on every PC, and Windows
    /// gets them shortened to their ends.
    pub fn of_app(id: &str) -> Option<Site> {
        let id = id.to_lowercase();
        let crx = id.split_once("_crx_").map(|(_, r)| r.trim_start_matches('_').split('.').next().unwrap_or(r));
        let is = |first: &str, last: &str| crx.is_some_and(|c| c.starts_with(first) && c.ends_with(last));
        if is("agimn", "aknmldooml") {
            return Some(Site::YouTube);
        }
        if is("cinhi", "knlkffjgod") {
            return Some(Site::YouTubeMusic);
        }
        let plain: String = id.chars().filter(char::is_ascii_alphanumeric).collect();
        if plain.contains("youtubemusic") || plain == "ytmusicexe" { Some(Site::YouTubeMusic) } else { plain.contains("youtube").then_some(Site::YouTube) }
    }

    /// Whether a window's or tab's name is one of this site's: "Song - YouTube",
    /// not a page about it.
    fn named(self, name: &str) -> bool {
        let site = self.name().to_lowercase();
        bare(name).split([' ', '\u{a0}']).collect::<Vec<_>>().join(" ").replace(['\u{2013}', '|', '\u{00B7}'], "-").split(" - ").any(|part| part.trim() == site)
    }
}

/// The song as the player names it.
#[derive(Clone, Debug, Default)]
pub struct Song {
    pub app_id: String,
    pub title: String,
}

fn program(exe: &str) -> String {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_lowercase();
    name.strip_suffix(".exe").map(String::from).unwrap_or(name)
}

fn is_browser(w: &TaskWindow) -> bool {
    BROWSERS.contains(&program(&w.exe).as_str())
}

/// The windows that may be playing: the player's own and, for a browser, its
/// installed web apps as well, whose music it reports as its own.
fn windows_of<'a>(all: &'a [TaskWindow], id: &str, exe: Option<&str>) -> Vec<&'a TaskWindow> {
    let web = |w: &TaskWindow| w.aumid.as_deref().is_some_and(tasks::is_web_app);
    let named: Vec<&TaskWindow> = all.iter().filter(|w| w.aumid.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(id))).collect();
    if tasks::is_web_app(id) && !named.is_empty() {
        return named;
    }
    // Firefox names itself with a number.
    let low = if id.eq_ignore_ascii_case("308046B0AF4A39CB") { "firefox".into() } else { id.to_lowercase() };
    let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
    let same = |w: &TaskWindow| {
        let p = program(&w.exe);
        !p.is_empty() && (exe.is_some_and(|e| program(e) == p) || words.contains(&p.as_str()))
    };
    let mut found = named;
    let more: Vec<&TaskWindow> = all.iter().filter(|w| same(w) && !found.iter().any(|f| f.hwnd == w.hwnd)).collect();
    // The player itself first: a web app only when its title has the song.
    found.extend(more.iter().filter(|w| !web(w)));
    found.extend(more.iter().filter(|w| web(w) && is_browser(w)));
    found
}

/// A title without what sites and browsers put before it: "(3) Song".
fn bare(title: &str) -> String {
    let low = title.trim().to_lowercase();
    match low.strip_prefix('(').and_then(|r| r.split_once(')')) {
        Some((n, rest)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '+') => rest.trim().to_string(),
        _ => low,
    }
}

/// How well a window's or tab's name fits the song; 0: not at all.
fn fit(name: &str, song: &str) -> u32 {
    let (name, song) = (bare(name), bare(song));
    if song.is_empty() {
        return 0;
    }
    let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // Only whole words: "Go" is not in "Google".
    let at = name.match_indices(&song).find(|(i, s)| !letter(name[..*i].chars().next_back()) && !letter(name[i + s.len()..].chars().next()));
    match at {
        None => 0,
        Some((i, _)) => 2 + u32::from(i == 0) + 2 * u32::from(SITES.iter().any(|s| name.contains(s))),
    }
}

/// The name that fits best, the first of equals. When none has the song, the
/// only one on a site that plays (YouTube Music's tab can keep its own name).
fn best<'a>(names: impl Iterator<Item = &'a str> + Clone, song: &str) -> Option<usize> {
    let mut top = (0, None);
    for (i, n) in names.clone().enumerate() {
        let f = fit(n, song);
        if f > top.0 {
            top = (f, Some(i));
        }
    }
    top.1.or_else(|| {
        let mut on_site = names.enumerate().filter(|(_, n)| SITES.iter().any(|s| bare(n).starts_with(s)));
        on_site.next().filter(|_| on_site.next().is_none()).map(|(i, _)| i)
    })
}

struct Tabs {
    uia: IUIAutomation,
    want: IUIAutomationCacheRequest,
}

impl Tabs {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let want = uia.CreateCacheRequest()?;
            want.AddProperty(UIA_NamePropertyId)?;
            want.AddProperty(UIA_ControlTypePropertyId)?;
            Ok(Tabs { uia, want })
        }
    }

    /// The tabs of a browser's window with their names. What is on the web
    /// pages is never looked at.
    fn of(&self, hwnd: isize) -> Vec<(String, IUIAutomationElement)> {
        let start = std::time::Instant::now();
        let mut out = Vec::new();
        let mut seen = 0;
        unsafe {
            let (Ok(top), Ok(any)) = (self.uia.ElementFromHandle(HWND(hwnd as *mut _)), self.uia.CreateTrueCondition()) else { return out };
            let mut next = std::collections::VecDeque::from([top]);
            while let Some(e) = next.pop_front() {
                let Ok(kids) = e.FindAllBuildCache(TreeScope_Children, &any, &self.want) else { continue };
                for i in 0..kids.Length().unwrap_or(0) {
                    seen += 1;
                    if seen > MOST_PARTS || start.elapsed().as_millis() > MOST_MS {
                        return out;
                    }
                    let Ok(kid) = kids.GetElement(i) else { continue };
                    match kid.CachedControlType().unwrap_or(UIA_CONTROLTYPE_ID(0)) {
                        t if t == UIA_DocumentControlTypeId => {}
                        t if t == UIA_TabItemControlTypeId => out.push((kid.CachedName().map(|n| String::from_utf16_lossy(&n)).unwrap_or_default(), kid)),
                        _ => next.push_back(kid),
                    }
                }
            }
        }
        out
    }
}

fn select(tab: &IUIAutomationElement) -> bool {
    unsafe {
        if let Ok(p) = tab.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            && p.Select().is_ok()
        {
            return true;
        }
        tab.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).is_ok()
    }
}

/// Brings a window to the front, and sees that it got there.
fn show(h: isize) -> bool {
    let there = || unsafe { GetForegroundWindow() }.0 as isize == h;
    for _ in 0..2 {
        winwatch::activate(h);
        for _ in 0..15 {
            if there() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    false
}

/// What going there came to, for the log and the live check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Went {
    /// The window that already had the song in its title.
    Window,
    Tab,
    /// Only the player: the song's tab wasn't found.
    Player,
    Started,
    Nowhere,
}

fn go(song: &Song, start: impl FnOnce() -> bool) -> Went {
    let all = winwatch::enum_everywhere();
    let exe = running::app_keys(&song.app_id).exe;
    let mine = windows_of(&all, &song.app_id, exe.as_deref());
    let Some(first) = mine.first() else {
        return if start() { Went::Started } else { Went::Nowhere };
    };
    // By the song only: a site's name in a title says too little here.
    let with_song = mine.iter().map(|w| fit(&w.title, &song.title)).enumerate().max_by_key(|(i, f)| (*f, std::cmp::Reverse(*i))).filter(|(_, f)| *f > 0);
    if let Some((i, _)) = with_song {
        show(mine[i].hwnd);
        return Went::Window;
    }
    if !is_browser(first) {
        show(first.hwnd);
        return Went::Player;
    }
    let tabs = match Tabs::new() {
        Ok(t) => t,
        Err(e) => {
            log::debug(&format!("music: no look at the tabs: {e}"));
            show(first.hwnd);
            return Went::Player;
        }
    };
    let pick = |list: &[(isize, String, IUIAutomationElement)]| best(list.iter().map(|t| t.1.as_str()), &song.title);
    let read = |windows: &[&TaskWindow]| -> Vec<(isize, String, IUIAutomationElement)> {
        windows.iter().flat_map(|w| tabs.of(w.hwnd).into_iter().map(|(n, e)| (w.hwnd, n, e))).collect()
    };
    let list = read(&mine);
    if let Some(i) = pick(&list) {
        let (h, _, tab) = &list[i];
        show(*h);
        return if select(tab) { Went::Tab } else { Went::Player };
    }
    show(first.hwnd);
    // A browser tells about its tabs only once asked, and a minimised one not
    // at all: again, now that it has been both asked and shown.
    std::thread::sleep(std::time::Duration::from_millis(250));
    let list = read(&mine);
    match pick(&list) {
        Some(i) => {
            let (h, _, tab) = &list[i];
            if *h != first.hwnd {
                show(*h);
            }
            if select(tab) { Went::Tab } else { Went::Player }
        }
        None => Went::Player,
    }
}

/// Goes to where the song plays. The user has just clicked our window, so
/// Windows lets us bring another to the front. A player that was closed is
/// started; when that can't be done either, `tx` is told.
pub fn go_to(song: Song, pinned: Vec<String>, tx: EventSender) {
    running::launch_in_background(move || {
        let went = go(&song, || pins::launch_app(&song.app_id) || super::empty::start(&song.app_id, &pinned));
        log::debug(&format!("music: to the player: {went:?}"));
        if went == Went::Nowhere {
            tx.send(AppEvent::NoPlayer(super::panel::app_name(&song.app_id)));
        }
    });
}

/// Goes to the site where it is open, as an app or in a browser's tab.
fn go_to_open_site(site: Site) -> bool {
    let all = winwatch::enum_everywhere();
    let app = |w: &&TaskWindow| w.aumid.as_deref().and_then(Site::of_app) == Some(site);
    let browsers: Vec<&TaskWindow> = all.iter().filter(|w| is_browser(w)).collect();
    // A web app's window has the site's name too: the app wins.
    if let Some(w) = all.iter().find(app).or_else(|| browsers.iter().copied().find(|w| site.named(&w.title))) {
        return show(w.hwnd);
    }
    let Ok(tabs) = Tabs::new() else { return false };
    // A browser tells about its tabs only once asked: so twice.
    for wait in [0, 250] {
        std::thread::sleep(std::time::Duration::from_millis(wait));
        for w in &browsers {
            if let Some((_, tab)) = tabs.of(w.hwnd).into_iter().find(|(n, _)| site.named(n)) {
                show(w.hwnd);
                return select(&tab);
            }
        }
    }
    false
}

/// Goes to the site, or opens it in the default browser.
pub fn go_to_site(site: Site) {
    running::launch_in_background(move || {
        if !go_to_open_site(site) {
            crate::controls::system::open(site.url());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: isize, title: &str, aumid: Option<&str>, exe: &str) -> TaskWindow {
        TaskWindow { hwnd, title: title.into(), aumid: aumid.map(String::from), exe: exe.into() }
    }

    const BRAVE: &str = r"C:\Program Files\BraveSoftware\brave.exe";

    fn found(all: &[TaskWindow], id: &str) -> Vec<isize> {
        windows_of(all, id, None).iter().map(|w| w.hwnd).collect()
    }

    #[test]
    fn a_browser_has_its_windows_and_its_web_apps() {
        let all = [
            win(1, "Notes", None, r"C:\Windows\notepad.exe"),
            win(2, "Song | YouTube Music", Some("Brave._crx_abc.UserData.Profile7"), BRAVE),
            win(3, "Mail - Brave", Some("Brave.UserData.Profile7"), BRAVE),
            win(4, "News - Brave", Some("Brave"), BRAVE),
        ];
        assert_eq!(found(&all, "Brave"), [4, 3, 2], "the profile that plays, others, web apps");
        assert_eq!(found(&all, "Brave._crx_abc.UserData.Profile7"), [2]);
        assert_eq!(found(&all, "Spotify.exe"), [0isize; 0]);
    }

    #[test]
    fn other_players_are_found_by_id_or_program() {
        let all = [
            win(1, "", Some("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), r"C:\Apps\Microsoft.Media.Player.exe"),
            win(2, "Song - VLC", None, r"C:\Program Files\VideoLAN\VLC\vlc.exe"),
            win(3, "Mozilla Firefox", Some("Other"), r"C:\Program Files\Mozilla Firefox\firefox.exe"),
        ];
        assert_eq!(found(&all, "Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), [1]);
        assert_eq!(found(&all, "vlc.exe"), [2]);
        assert_eq!(found(&all, "308046B0AF4A39CB"), [3]);
    }

    #[test]
    fn a_sites_tabs_and_its_app_are_known() {
        use Site::*;
        let sites = |n: &str| Site::ALL.into_iter().filter(|s| s.named(n)).collect::<Vec<_>>();
        for (name, want) in [
            ("YouTube", vec![YouTube]),
            ("(3) Evening over the hills - YouTube", vec![YouTube]),
            ("Evening over the hills - YouTube - Brave", vec![YouTube]),
            ("Evening over the hills - YouTube - Audio playing", vec![YouTube]),
            ("YouTube Music", vec![YouTubeMusic]),
            ("Evening over the hills | YouTube Music", vec![YouTubeMusic]),
            ("How YouTube works - A blog", vec![]),
            ("New tab", vec![]),
        ] {
            assert_eq!(sites(name), want, "{name}");
        }
        assert_eq!(Site::of_app("Brave._crx_agimnaknmldooml.UserData.Profile7"), Some(YouTube));
        assert_eq!(Site::of_app("Chrome._crx__cinhimbnkkaeohfgghhklpknlkffjgod"), Some(YouTubeMusic));
        assert_eq!(Site::of_app("YouTube Music.exe"), Some(YouTubeMusic));
        assert_eq!((Site::of_app("Chrome"), Site::of_app("Chrome._crx__abcdefgh")), (None, None));
    }

    #[test]
    fn a_name_fits_by_whole_words_and_better_on_a_music_site() {
        assert_eq!(fit("Google", "Go"), 0);
        assert_eq!(fit("anything", ""), 0);
        assert!(fit("(3) Go - YouTube", "Go") > fit("Go - Wiktionary", "Go"));
        assert!(fit("Blue Hills - Lyrics", "Blue Hills") > fit("About Blue Hills", "Blue Hills"));
        assert!(fit("\u{0395}\u{03BB}\u{03BB}\u{03AC}\u{03B4}\u{03B1} - YouTube", "\u{0395}\u{03BB}\u{03BB}\u{03AC}\u{03B4}\u{03B1}") > 0);
    }

    #[test]
    fn the_tab_with_the_song_wins_then_the_only_one_on_a_music_site() {
        let pick = |names: &[&str], song| best(names.iter().copied(), song);
        assert_eq!(pick(&["Mail", "Blue Hills lyrics", "Blue Hills - YouTube"], "Blue Hills"), Some(2));
        assert_eq!(pick(&["Mail", "YouTube Music"], "Blue Hills"), Some(1));
        assert_eq!(pick(&["YouTube", "YouTube Music"], "Blue Hills"), None, "either might be it");
        assert_eq!(pick(&["Mail", "News"], "Blue Hills"), None);
    }

    /// Lists how many tabs each browser window tells of, never their names.
    /// Changes nothing. cargo test live_tabs_are_told -- --ignored --nocapture
    #[test]
    #[ignore = "asks the browsers that are open"]
    fn live_tabs_are_told() {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap() };
        let t = Tabs::new().unwrap();
        for w in winwatch::enum_everywhere().iter().filter(|w| is_browser(w)) {
            for _ in 0..2 {
                let at = std::time::Instant::now();
                let tabs = t.of(w.hwnd);
                let selectable = tabs.iter().filter(|(_, e)| unsafe { e.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) }.is_ok()).count();
                let fits = tabs.iter().filter(|(n, _)| fit(&w.title, n.split(" - ").next().unwrap_or(n)) > 0).count();
                println!("{} minimised {}: {} tabs, {selectable} selectable, {fits} like the window's title, {} ms", program(&w.exe), winwatch::is_minimised(w.hwnd), tabs.len(), at.elapsed().as_millis());
            }
        }
    }
}
