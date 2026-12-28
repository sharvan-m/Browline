//! The dock's network button: what the connection is, and how fast data
//! moves through it (shown while the pointer rests on it).

use std::sync::Once;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use std::time::Instant;

use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use super::bar::{BarHit, Net};
use super::hide::Place;
use super::{Host, NET_MS, TIMER_NET, TIMER_NET_LIVE};
use crate::lookup::Lookup;
use crate::events::WM_APP_NET;
use crate::i18n::tr;
use crate::log;
use crate::taskmgr::sys::net_octets_each_way;

/// The speed in the tip of a dock's network button.
pub struct Speed {
    bar: usize,
    moved: Moved,
}

/// Bytes each way at the last reading and when, and the speed then.
#[derive(Default)]
struct Moved {
    last: Option<Count>,
    /// A reading was asked for and its answer is still to come.
    due: bool,
    rates: Option<(f64, f64)>,
}

/// The counters of bytes each way, and when they were read.
type Count = ((u64, u64), Instant);

impl Moved {
    /// A new reading: whether it was asked for, and gives a speed.
    fn read(&mut self, now: Count) -> bool {
        if !std::mem::take(&mut self.due) {
            return false;
        }
        let Some((was, at)) = self.last.replace(now) else { return false };
        let secs = now.1.saturating_duration_since(at).as_secs_f64();
        self.rates = Some((per_second(was.0, now.0.0, secs), per_second(was.1, now.0.1, secs)));
        true
    }
}

/// What `WM_APP_NET` tells the dock (its `wParam`).
const CHANGED: usize = 0;
const LINK: usize = 1;
const COUNTED: usize = 2;
const HEARD: usize = 3;

/// The speaker's level and mute, and whether the microphone is muted.
type Heard = (Option<(f32, bool)>, Option<bool>);

/// Everything the dock asks of Windows' network and sound services. They can
/// take seconds to answer while the PC is busy, and the dock's thread is the
/// one that hears clicks: it never waits for them.
pub struct Asks {
    link: Lookup<(Net, Option<String>)>,
    count: Lookup<Count>,
    heard: Lookup<Heard>,
}

impl Asks {
    pub fn start() -> Asks {
        Asks {
            link: Lookup::start("network", || (link(), crate::controls::network::wifi_name()), || tell(LINK)),
            count: Lookup::start("network-speed", || (net_octets_each_way(), Instant::now()), || tell(COUNTED)),
            heard: Lookup::start("sound", heard, || tell(HEARD)),
        }
    }

    pub fn ask_link(&self) {
        self.link.ask();
    }

    pub fn ask_sound(&self) {
        self.heard.ask();
    }
}

fn heard() -> Heard {
    crate::controls::audio::Audio::new().map_or((None, None), |a| (a.volume(), a.mic_muted()))
}

/// The connection Windows uses for the internet, as the button shows it.
pub fn link() -> Net {
    let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return Net::Offline };
    if p.GetNetworkConnectivityLevel().is_ok_and(|l| l == NetworkConnectivityLevel::None) {
        return Net::Offline;
    }
    if p.IsWlanConnectionProfile().unwrap_or(false) {
        Net::Wifi(p.GetSignalBars().ok().and_then(|b| b.Value().ok()))
    } else {
        Net::Wired
    }
}

/// The dock window told when the connection changes; 0 for none.
static TARGET: AtomicIsize = AtomicIsize::new(0);
static WATCH: Once = Once::new();

fn tell(what: usize) {
    let target = TARGET.load(Ordering::Relaxed);
    if target != 0 {
        let _ = unsafe { PostMessageW(Some(HWND(target as *mut _)), WM_APP_NET, WPARAM(what), LPARAM(0)) };
    }
}

/// Sends `WM_APP_NET` to `hwnd` (0: to nobody) when the connection changes.
pub fn watch(hwnd: isize) {
    TARGET.store(hwnd, Ordering::Relaxed);
    if hwnd == 0 {
        return;
    }
    WATCH.call_once(|| {
        let handler = NetworkStatusChangedEventHandler::new(|_| {
            tell(CHANGED);
            Ok(())
        });
        // Kept for the app's life, like the dock.
        if let Err(e) = NetworkInformation::NetworkStatusChanged(&handler) {
            log::debug(&format!("taskbar: can't watch the network: {e}"));
        }
    });
}

/// Bytes per second from two readings of a counter `secs` apart.
pub fn per_second(before: u64, now: u64, secs: f64) -> f64 {
    if secs <= 0.0 || now < before { 0.0 } else { (now - before) as f64 / secs }
}

/// A speed in bits, cut short for the dock: "850K", "12.4M", "200M".
pub fn short_rate(bytes_per_sec: f64) -> String {
    let kbps = bytes_per_sec * 8.0 / 1000.0;
    let (n, unit) = match kbps {
        k if k < 1000.0 => return format!("{k:.0}K"),
        k if k < 1_000_000.0 => (k / 1000.0, 'M'),
        k => (k / 1_000_000.0, 'G'),
    };
    if n < 100.0 { format!("{n:.1}{unit}") } else { format!("{n:.0}{unit}") }
}

/// The dock's two lines: down, then up.
pub fn speed_lines((down, up): (f64, f64)) -> (String, String) {
    (format!("\u{2193} {}", short_rate(down)), format!("\u{2191} {}", short_rate(up)))
}

/// The speed that always shows on the dock.
#[derive(Default)]
pub struct Live(Moved);

impl Live {
    pub fn rates(&self) -> (f64, f64) {
        self.0.rates.unwrap_or_default()
    }
}

/// A speed in bits, as Windows shows network speeds: "12.4 Mbps".
pub fn rate(bytes_per_sec: f64) -> String {
    let kbps = bytes_per_sec * 8.0 / 1000.0;
    if kbps < 1000.0 {
        format!("{kbps:.0} Kbps")
    } else if kbps < 1_000_000.0 {
        format!("{:.1} Mbps", kbps / 1000.0)
    } else {
        format!("{:.1} Gbps", kbps / 1_000_000.0)
    }
}

impl Host {
    /// News of the network or the sound: ask what it is now, or show the
    /// answer.
    pub(super) fn on_net_news(&mut self, what: usize) {
        match what {
            LINK => {
                let Some((net, name)) = self.asks.link.known() else { return };
                let renamed = std::mem::replace(&mut self.net_name, name) != self.net_name;
                let changed = std::mem::replace(&mut self.net, net) != net;
                if changed {
                    self.redraw_all();
                }
                if changed || renamed {
                    self.show_speed(false);
                }
            }
            COUNTED => self.on_counted(),
            HEARD => {
                let Some((volume, mic)) = self.asks.heard.known() else { return };
                self.show_sound(volume);
                self.show_mic(mic);
            }
            _ => self.asks.link.ask(),
        }
    }

    /// Starts or stops the speed that always shows, as the settings say.
    pub(super) fn arm_live_speed(&mut self) {
        self.arm_load();
        let want = self.cfg.net_speed;
        let Some(b) = self.bars.first() else { return };
        unsafe {
            if want {
                // Again each time: a new first dock needs the timer too.
                SetTimer(Some(b.hwnd), TIMER_NET_LIVE, NET_MS, None);
            } else {
                let _ = KillTimer(Some(b.hwnd), TIMER_NET_LIVE);
            }
        }
        match (want, self.live.is_some()) {
            (true, false) => {
                self.live = Some(Live::default());
                self.on_live_timer();
            }
            (false, true) => self.live = None,
            _ => {}
        }
    }

    /// Each second while the speed always shows.
    pub(super) fn on_live_timer(&mut self) {
        let Some(l) = &mut self.live else { return };
        l.0.due = true;
        self.asks.count.ask();
    }

    /// The counters were read: what shows a speed shows the new one.
    fn on_counted(&mut self) {
        let Some(now) = self.asks.count.known() else { return };
        if let Some(l) = &mut self.live {
            let was = speed_lines(l.rates());
            if l.0.read(now) && speed_lines(l.rates()) != was {
                let rates = l.rates();
                // Only the speed's text: no layout, no hover change.
                for i in 0..self.bars.len() {
                    if self.bars[i].hiding.place() == Place::Out {
                        self.bars[i].set_net_rates(&self.dev, &self.text, &self.theme, rates);
                    }
                }
            }
        }
        if self.speed.as_mut().is_some_and(|sp| sp.moved.read(now)) {
            self.show_speed(false);
        }
    }

    /// The network button's tip: its name and speed, new each second for as
    /// long as the pointer rests there. What was last known shows at once.
    pub(super) fn start_speed(&mut self, i: usize) {
        self.end_speed();
        self.asks.link.ask();
        self.asks.count.ask();
        let rates = self.live.as_ref().and_then(|l| l.0.rates);
        self.speed = Some(Speed { bar: i, moved: Moved { last: None, due: true, rates } });
        unsafe {
            SetTimer(Some(self.bars[i].hwnd), TIMER_NET, NET_MS, None);
        }
        self.show_speed(true);
    }

    /// Each second: the speed since the last reading. It ends once the
    /// pointer leaves the button, or a click took the tip away.
    pub(super) fn on_speed_timer(&mut self) {
        let Some(sp) = &mut self.speed else { return };
        let key = self.bars.get(sp.bar).map(|b| b.hwnd.0 as isize);
        if !self.tip.is_shown() || self.hover.is_none_or(|(h, part)| Some(h) != key || part != BarHit::Net) {
            // A tip that is up now is another part's.
            return self.end_speed();
        }
        sp.moved.due = true;
        self.asks.count.ask();
    }

    /// Stops measuring for the tip, and takes the tip away.
    pub(super) fn stop_speed(&mut self) {
        self.end_speed();
        self.tip.hide();
    }

    fn end_speed(&mut self) {
        if let Some(sp) = self.speed.take()
            && let Some(b) = self.bars.get(sp.bar)
        {
            unsafe {
                let _ = KillTimer(Some(b.hwnd), TIMER_NET);
            }
        }
    }

    fn show_speed(&mut self, first: bool) {
        let Some(sp) = &self.speed else { return };
        let i = sp.bar;
        if !first && !self.tip.is_shown() {
            // The answer came after a click had taken the tip away.
            return;
        }
        let text = speed_words(self.net, self.net_name.as_deref(), sp.moved.rates);
        let Some(anchor) = self.bars[i].part_on_screen(BarHit::Net) else { return };
        let mon = self.bars[i].monitor.clone();
        self.tip.update(&self.dev, &self.text, &self.theme, &text, anchor, &mon, self.side);
    }
}

/// The network's name, and under it its speed each way (dashes until the
/// first is measured).
fn speed_words(net: Net, wifi: Option<&str>, rates: Option<(f64, f64)>) -> String {
    let name = match net {
        Net::Wifi(_) => wifi.unwrap_or(tr("Wi-Fi")),
        Net::Wired => tr("Wired"),
        Net::Unknown => "\u{2013}",
        Net::Offline => return tr("Not connected").into(),
    };
    let (down, up) = rates.map_or(("\u{2013}".into(), "\u{2013}".into()), |(d, u)| (rate(d), rate(u)));
    format!("{name}\n\u{2193} {down}   \u{2191} {up}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_read_in_bits_like_windows_shows_them() {
        assert_eq!(rate(0.0), "0 Kbps");
        assert_eq!(rate(1_250.0), "10 Kbps");
        assert_eq!(rate(1_550_000.0), "12.4 Mbps");
        assert_eq!(rate(250_000_000.0), "2.0 Gbps");
    }

    #[test]
    fn the_tip_has_the_networks_name_and_speed() {
        let home = Some("Home");
        assert_eq!(speed_words(Net::Wifi(Some(3)), home, Some((1_550_000.0, 1_250.0))), "Home\n\u{2193} 12.4 Mbps   \u{2191} 10 Kbps");
        assert_eq!(speed_words(Net::Wifi(None), home, None), "Home\n\u{2193} \u{2013}   \u{2191} \u{2013}", "not measured yet: no made-up zero");
        assert_eq!(speed_words(Net::Offline, home, Some((1.0, 1.0))).lines().count(), 1, "nothing moves");
        assert_eq!(speed_words(Net::Unknown, None, None), "\u{2013}\n\u{2193} \u{2013}   \u{2191} \u{2013}", "nothing is guessed");
    }

    /// How long Windows takes to answer what the button and its tip ask, on
    /// a thread like the dock's. Prints times only, never the name.
    #[test]
    #[ignore = "asks the real network"]
    fn live_how_long_windows_takes_to_say() {
        let _queue = crate::ui_thread().unwrap();
        let mut worst = [0.0f64; 3];
        for round in 0..150 {
            let mut ms = [0.0; 3];
            for (k, f) in [(|| { let _ = link(); }) as fn(), || drop(crate::controls::network::wifi_name()), || { let _ = net_octets_each_way(); }].iter().enumerate() {
                let t = Instant::now();
                f();
                ms[k] = t.elapsed().as_secs_f64() * 1000.0;
                worst[k] = worst[k].max(ms[k]);
            }
            if round == 0 || ms.iter().any(|m| *m > 30.0) {
                println!("{round}: link {:.1}, name {:.1}, counters {:.1} ms", ms[0], ms[1], ms[2]);
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        println!("longest: link {:.1}, name {:.1}, counters {:.1} ms", worst[0], worst[1], worst[2]);
    }

    #[test]
    fn the_speed_on_the_dock_is_short() {
        assert_eq!(short_rate(0.0), "0K");
        assert_eq!(short_rate(1_250.0), "10K");
        assert_eq!(short_rate(1_550_000.0), "12.4M");
        assert_eq!(short_rate(25_000_000.0), "200M");
        assert_eq!(short_rate(250_000_000.0), "2.0G");
        assert_eq!(speed_lines((1_550_000.0, 1_250.0)), ("\u{2193} 12.4M".to_string(), "\u{2191} 10K".to_string()));
    }

    #[test]
    fn a_reading_counts_only_for_who_asked_and_a_late_one_is_no_faster() {
        let t = Instant::now();
        let at = |s: u64| t + std::time::Duration::from_secs(s);
        let mut m = Moved { due: true, ..Moved::default() };
        assert!(!m.read(((1_000, 0), t)), "the first gives no speed");
        assert_eq!(m.rates, None);
        assert!(!m.read(((9_000, 0), at(1))), "another's");
        // Windows took four seconds to answer.
        m.due = true;
        assert!(m.read(((5_000, 400), at(4))));
        assert_eq!(m.rates, Some((1_000.0, 100.0)));
    }

    #[test]
    fn a_speed_is_what_moved_over_the_time_it_took() {
        assert_eq!(per_second(1_000, 3_000, 2.0), 1_000.0);
        // A counter that went back (an adapter reset) reads as nothing.
        assert_eq!(per_second(5_000, 1_000, 1.0), 0.0);
        assert_eq!(per_second(0, 100, 0.0), 0.0);
    }
}
