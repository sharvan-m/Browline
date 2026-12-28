//! The controls themselves: what can be asked of them, what is known of
//! them, and the devices behind them, one for each lane (`lanes`).

use std::mem::discriminant;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use super::audio::{AppVolume, Audio, Output, set_default_output};
use super::display::{Display, Screen};
use super::lanes::{Device, LANES, Lane, Waiting};
use super::radios::{Kind, Radios};
use super::access::{self, AccessItem, AccessState};
use super::bluetooth::{self, BtDevice};
use super::project::{self, ProjectMode};
use super::wifi::{LOCATION_OFF, NEEDS_PASSWORD, Wifi, WifiNet};
use super::{network, nightlight, radios, system};
use crate::i18n::{tr, trf};
use crate::log;
use crate::support::Support;
use crate::taskmgr::sys::ProcReader;

#[derive(Clone, Debug, PartialEq)]
pub enum ControlAction {
    Volume(f32),
    /// One app's level: its program, 0..=1.
    AppVolume(String, f32),
    /// Mute or unmute one app's audio session by its program key.
    AppMute(String, bool),
    SpeakerMute(bool),
    OutputDevice(String),
    MicMute(bool),
    Brightness(f32),
    /// The brightness slider goes on to the next screen.
    SwitchScreen,
    Wifi(bool),
    Bluetooth(bool),
    Airplane(bool),
    NightLight(bool),
    Hotspot(bool),
    Nearby(bool),
    EnergySaver(bool),
    LiveCaptions(bool),
    /// Open a Windows page or flyout.
    Open(&'static str),
    /// Press a shortcut (Win+K cast, Win+P project).
    Keys(&'static [u16]),
    /// The Wi-Fi or Bluetooth list opened (it's kept fresh) or closed.
    Detail(Option<DetailKind>),
    Rescan,
    WifiConnect(WifiNet),
    WifiDisconnect,
    /// Connect (true) or disconnect a paired headphone/speaker by address.
    BtConnect(String, bool),
    Access(AccessItem, bool),
    Project(ProjectMode),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DetailKind {
    Wifi,
    Bluetooth,
    Accessibility,
    Project,
    Cast,
}

/// Everything the tab shows. `None` means the PC doesn't have that control,
/// unless its lane is still waited for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlsState {
    /// What isn't known yet.
    pub waiting: Waiting,
    pub volume: Option<(f32, bool)>,
    pub outputs: Vec<Output>,
    /// The apps playing sound, each with its own level.
    pub apps: Vec<AppVolume>,
    pub mic_muted: Option<bool>,
    /// The chosen screen's brightness.
    pub brightness: Option<f32>,
    /// The screen the brightness slider changes, and how many can change.
    pub screen: Option<Screen>,
    pub screens: usize,
    pub wifi: Option<bool>,
    pub wifi_name: Option<String>,
    pub bluetooth: Option<bool>,
    /// The connected device's name and battery, while Bluetooth is on.
    pub bt_connected: Option<(String, Option<u8>)>,
    pub airplane: Option<bool>,
    pub energy_saver: Option<bool>,
    pub live_captions: bool,
    pub night_light: Option<bool>,
    pub hotspot: Option<bool>,
    pub nearby: Option<bool>,
    /// (percent, charging); None on a PC without a battery.
    pub battery: Option<(u8, bool)>,
    /// The open list's rows (empty while no list is open).
    pub networks: Vec<WifiNet>,
    pub bt_devices: Vec<BtDevice>,
    pub access: AccessState,
    pub project: Option<ProjectMode>,
    pub cast_targets: Vec<String>,
    /// The open list has been read at least once.
    pub list_ready: bool,
    /// Windows has been asked for the page's list for long and not answered
    /// yet (its own Bluetooth page may be stuck too).
    pub list_slow: bool,
    /// The number of the last action in each lane that this already shows.
    pub answered: [u64; LANES],
    /// Set when the last action could not be done.
    pub error: Option<String>,
}

/// Drops all but the newest value of each slider and switch, so a fast drag
/// applies only the latest position, and fast clicks only the last one.
pub fn coalesce(actions: Vec<ControlAction>) -> Vec<ControlAction> {
    use ControlAction as A;
    let mut out: Vec<A> = Vec::new();
    for a in actions {
        let same = |b: &A| discriminant(&a) == discriminant(b);
        let switch = matches!(
            a,
            A::SpeakerMute(_) | A::MicMute(_) | A::Wifi(_) | A::Bluetooth(_) | A::Airplane(_) | A::NightLight(_)
                | A::Hotspot(_) | A::Nearby(_) | A::EnergySaver(_) | A::LiveCaptions(_)
        );
        if let A::AppVolume(key, _) = &a {
            out.retain(|b| !matches!(b, A::AppVolume(k, _) if k == key));
        } else if let A::AppMute(key, _) = &a {
            out.retain(|b| !matches!(b, A::AppMute(k, _) if k == key));
        } else if matches!(a, A::Volume(_) | A::Brightness(_)) {
            out.retain(|b| !same(b));
        } else if switch && out.last().is_some_and(same) {
            // Only neighbours: Wi-Fi before airplane mode isn't Wi-Fi after it.
            out.pop();
        }
        out.push(a);
    }
    out
}

/// How often, and how far apart, a Wi-Fi list that fails is asked again.
const WIFI_TRIES: u32 = 6;
const WIFI_RETRY_MS: u64 = 1000;
/// Windows usually has a list at once.
const LIST_MS: u64 = 100;
/// After this long without a list, the page says so (ms).
const SLOW_MS: u64 = 6000;
/// How long Windows may take to switch something, and how often to look.
const SWITCH_MS: u64 = 3000;
const LOOK_MS: u64 = 100;
/// An open Wi-Fi list rescans this often (a scan takes a few seconds).
const RESCAN_SECS: u64 = 10;

/// The device of a lane, on the lane's own thread.
pub fn device(l: Lane) -> Box<dyn Device> {
    match l {
        Lane::Switches => Box::new(Switches::default()),
        Lane::Sound => Box::new(Sound { audio: Audio::new().ok() }),
        Lane::Screen => {
            let display = Display::new();
            let brightness = display.brightness();
            Box::new(Brightness { display, brightness })
        }
        Lane::Radios => Box::new(RadioSwitches { radios: Radios::new() }),
        Lane::Names => Box::new(Names::default()),
        Lane::Hotspot => Box::new(Hotspot),
        Lane::Pages => Box::new(Pages::default()),
    }
}

/// An action that came to the wrong lane (`Lane::of` sends none there).
fn not_here(a: &ControlAction) -> Result<(), String> {
    debug_assert!(false, "{a:?} in the wrong lane");
    Ok(())
}

fn win(r: windows::core::Result<()>) -> Result<(), String> {
    r.map_err(|e| e.message().to_string())
}

#[derive(Default)]
struct Switches {
    procs: ProcReader,
}

impl Device for Switches {
    fn read(&mut self, st: &mut ControlsState) {
        st.energy_saver = system::energy_saver();
        st.live_captions = system::live_captions(&mut self.procs);
        st.night_light = nightlight::read();
        st.nearby = system::nearby();
        st.battery = system::battery();
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        match a {
            ControlAction::NightLight(on) => nightlight::set(*on),
            ControlAction::Nearby(on) => system::set_nearby(*on),
            ControlAction::EnergySaver(on) => set_energy_saver(*on),
            ControlAction::LiveCaptions(on) => {
                system::set_live_captions(*on, &mut self.procs);
                Ok(())
            }
            _ => not_here(a),
        }
    }
}

struct Sound {
    audio: Option<Audio>,
}

impl Device for Sound {
    fn read(&mut self, st: &mut ControlsState) {
        let Some(a) = &self.audio else { return };
        st.volume = a.volume();
        st.outputs = a.list_outputs();
        st.apps = a.apps();
        st.mic_muted = a.mic_muted();
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        let audio = || self.audio.as_ref().ok_or_else(|| k!("No sound device").to_string());
        match a {
            ControlAction::Volume(v) => win(audio()?.set_volume(*v)),
            ControlAction::AppVolume(key, v) => win(audio()?.set_app_volume(key, *v)),
            ControlAction::AppMute(key, on) => win(audio()?.set_app_mute(key, *on)),
            ControlAction::SpeakerMute(m) => win(audio()?.set_speaker_mute(*m)),
            ControlAction::MicMute(m) => win(audio()?.set_mic_mute(*m)),
            ControlAction::OutputDevice(id) => match set_default_output(id) {
                Support::Available(()) => Ok(()),
                Support::Unsupported(m) => Err(m),
            },
            _ => not_here(a),
        }
    }
}

struct Brightness {
    display: Display,
    brightness: Option<f32>,
}

impl Device for Brightness {
    fn read(&mut self, st: &mut ControlsState) {
        st.brightness = self.brightness;
        st.screen = self.display.chosen();
        st.screens = self.display.screens().len();
    }

    fn follow(&mut self) {
        self.display.follow_monitors();
        self.brightness = self.display.brightness().or_else(|| self.display.look_again()).or(self.brightness);
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        match a {
            ControlAction::SwitchScreen => {
                self.display.switch_screen();
                self.brightness = self.display.brightness();
                Ok(())
            }
            ControlAction::Brightness(v) => {
                // Handles go stale over sleep: look again once before giving up.
                if self.display.set_brightness(*v) || (self.display.look_again().is_some() && self.display.set_brightness(*v)) {
                    self.brightness = Some(*v);
                    Ok(())
                } else {
                    Err(k!("Brightness can't be changed on this screen").into())
                }
            }
            _ => not_here(a),
        }
    }
}

struct RadioSwitches {
    radios: Radios,
}

impl Device for RadioSwitches {
    fn read(&mut self, st: &mut ControlsState) {
        (st.wifi, st.bluetooth) = self.radios.states();
        st.airplane = radios::airplane();
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        match a {
            ControlAction::Wifi(on) => set_radio(&self.radios, Kind::Wifi, *on),
            ControlAction::Bluetooth(on) => set_radio(&self.radios, Kind::Bluetooth, *on),
            ControlAction::Airplane(on) => {
                win(radios::set_airplane(*on))?;
                until(k!("Airplane mode"), *on, radios::airplane)
            }
            _ => not_here(a),
        }
    }
}

struct Hotspot;

impl Device for Hotspot {
    fn read(&mut self, st: &mut ControlsState) {
        st.hotspot = network::hotspot();
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        match a {
            ControlAction::Hotspot(on) => network::set_hotspot(*on),
            _ => not_here(a),
        }
    }
}

#[derive(Default)]
struct Names {
    /// The connected device's battery as last found (its address, the
    /// battery), filled in by a thread of its own, and when it was asked.
    bt_battery: Arc<std::sync::Mutex<Option<(String, Option<u8>)>>>,
    bt_asked: Option<(String, Instant)>,
    /// A battery search is on its way: no second one on top of it.
    bt_busy: Arc<std::sync::atomic::AtomicBool>,
}

impl Device for Names {
    fn read(&mut self, st: &mut ControlsState) {
        st.wifi_name = network::wifi_name();
        st.bt_connected = self.connected_device();
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        not_here(a)
    }
}

/// The lists behind the tiles, read while one is open.
#[derive(Default)]
struct Pages {
    procs: ProcReader,
    detail: Option<DetailKind>,
    wifi: Option<Arc<Wifi>>,
    /// The list Windows was asked for.
    asked: Option<(DetailKind, Receiver<List>)>,
    /// When it was asked.
    asked_at: Option<Instant>,
    last_scan: Option<Instant>,
    networks: Vec<WifiNet>,
    bt: Vec<BtDevice>,
    access: AccessState,
    project: Option<ProjectMode>,
    cast: Vec<String>,
    list_ready: bool,
    list_slow: bool,
    /// Why the open page's list couldn't be read (e.g. location is off).
    list_error: Option<String>,
    /// Pages whose list Windows has given once: opened again, it shows at
    /// once while Windows is asked again (after Bluetooth is turned on that
    /// takes up to half a minute).
    known: Vec<DetailKind>,
}

/// A battery search's answer: a search that found nothing keeps the last
/// good reading of the same device, rather than making it blink away.
fn battery_after(last: Option<(String, Option<u8>)>, address: String, found: Option<u8>) -> Option<(String, Option<u8>)> {
    let kept = last.filter(|(a, _)| *a == address).and_then(|(_, p)| p);
    Some((address, found.or(kept)))
}

/// How often a connected device's battery is asked again.
const BT_BATTERY_SECS: u64 = 60;

impl Names {
    /// The connected Bluetooth device and its battery when known. The
    /// battery is asked on another thread when the device changes, and
    /// again each minute.
    fn connected_device(&mut self) -> Option<(String, Option<u8>)> {
        // The dock's thread for batteries has looked already, LE ones too.
        let known = super::batteries::known();
        let first = bluetooth::connected().or_else(|| known.first().map(|d| (d.address.clone(), d.name.clone())))?;
        let (address, name) = first;
        if let Some(d) = known.iter().find(|d| d.address == address && d.percent.is_some()) {
            return Some((name, d.percent));
        }
        let stale = self.bt_asked.as_ref().is_none_or(|(a, at)| *a != address || at.elapsed().as_secs() >= BT_BATTERY_SECS);
        if stale && !self.bt_busy.swap(true, std::sync::atomic::Ordering::AcqRel) {
            self.bt_asked = Some((address.clone(), Instant::now()));
            let (slot, busy, asked) = (self.bt_battery.clone(), self.bt_busy.clone(), address.clone());
            crate::net::spawn("controls-battery", move || {
                let pct = bluetooth::battery_of(&asked);
                if let Ok(mut s) = slot.lock() {
                    *s = battery_after(s.take(), asked, pct);
                }
                busy.store(false, std::sync::atomic::Ordering::Release);
            });
        }
        let battery = self.bt_battery.lock().ok().and_then(|s| s.as_ref().filter(|(a, _)| *a == address).and_then(|(_, p)| *p));
        Some((name, battery))
    }
}

impl Pages {
    fn wifi(&mut self) -> Option<&Arc<Wifi>> {
        if self.wifi.is_none() {
            self.wifi = Wifi::open().map(Arc::new);
        }
        self.wifi.as_ref()
    }

    /// Re-reads the open page; `force` rescans Wi-Fi now.
    fn refresh_list(&mut self, force: bool) {
        match self.detail {
            Some(DetailKind::Accessibility) => self.access = access::read(&mut self.procs),
            Some(DetailKind::Project) => self.project = project::current(),
            Some(kind) => {
                if let Some(list) = self.ask(kind, force) {
                    self.take(list);
                    self.list_ready = true;
                }
                return;
            }
            None => return,
        }
        self.list_ready = true;
    }

    /// Asks Windows for a page's list on a thread of its own: that can take
    /// long, and for Wi-Fi Windows may first ask the user for permission. The
    /// switches don't wait for it. None: not there yet.
    fn ask(&mut self, kind: DetailKind, force: bool) -> Option<List> {
        if self.asked.as_ref().is_none_or(|(k, _)| *k != kind) {
            let job = self.reader(kind, force)?;
            let (tx, rx) = channel();
            log::debug(&format!("{kind:?} list asked"));
            crate::net::spawn("controls-list", move || {
                let at = Instant::now();
                let list = job();
                // A count only: the names are the user's.
                log::debug(&format!("{kind:?} list took {} ms, {} found", at.elapsed().as_millis(), list.len()));
                let _ = tx.send(list);
            });
            self.asked = Some((kind, rx));
            self.asked_at = Some(Instant::now());
        }
        let got = self.asked.as_ref()?.1.recv_timeout(Duration::from_millis(LIST_MS));
        if matches!(got, Err(RecvTimeoutError::Timeout)) {
            // Still waiting: an answer that comes late is still taken.
            self.list_slow = self.asked_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(SLOW_MS));
            return None;
        }
        self.asked = None;
        self.list_slow = false;
        got.ok()
    }

    fn reader(&mut self, kind: DetailKind, force: bool) -> Option<Box<dyn FnOnce() -> List + Send>> {
        match kind {
            DetailKind::Wifi => {
                let Some(w) = self.wifi().cloned() else { return Some(Box::new(|| List::Wifi(Ok(Vec::new())))) };
                let scan = force || self.last_scan.is_none_or(|t| t.elapsed().as_secs() >= RESCAN_SECS);
                if scan {
                    self.last_scan = Some(Instant::now());
                }
                Some(Box::new(move || {
                    if scan {
                        w.scan();
                    }
                    List::Wifi(read_again(|| w.networks(), WIFI_TRIES, Duration::from_millis(WIFI_RETRY_MS)))
                }))
            }
            DetailKind::Bluetooth => Some(Box::new(|| {
                #[cfg(test)]
                std::thread::sleep(Duration::from_millis(tests::SLOW_LIST_MS.load(std::sync::atomic::Ordering::Relaxed)));
                List::Bluetooth(bluetooth::devices())
            })),
            DetailKind::Cast => Some(Box::new(|| List::Cast(network::cast_targets()))),
            DetailKind::Accessibility | DetailKind::Project => None,
        }
    }

    fn take(&mut self, list: List) {
        let kind = list.kind();
        if !self.known.contains(&kind) {
            self.known.push(kind);
        }
        match list {
            List::Wifi(got) => {
                self.list_error = got.as_ref().err().cloned();
                self.networks = got.unwrap_or_default();
            }
            List::Bluetooth(l) => self.bt = l,
            List::Cast(l) => self.cast = l,
        }
    }
}

/// What a page shows, as Windows gave it.
enum List {
    Wifi(Result<Vec<WifiNet>, String>),
    Bluetooth(Vec<BtDevice>),
    Cast(Vec<String>),
}

impl List {
    fn kind(&self) -> DetailKind {
        match self {
            List::Wifi(_) => DetailKind::Wifi,
            List::Bluetooth(_) => DetailKind::Bluetooth,
            List::Cast(_) => DetailKind::Cast,
        }
    }

    fn len(&self) -> usize {
        match self {
            List::Wifi(l) => l.as_ref().map_or(0, Vec::len),
            List::Bluetooth(l) => l.len(),
            List::Cast(l) => l.len(),
        }
    }
}

impl Device for Pages {
    fn read(&mut self, st: &mut ControlsState) {
        st.networks = self.networks.clone();
        st.bt_devices = self.bt.clone();
        st.access = self.access.clone();
        st.project = self.project;
        st.cast_targets = self.cast.clone();
        st.list_ready = self.list_ready;
        st.list_slow = self.list_slow;
        st.error = self.list_error.clone();
    }

    fn follow(&mut self) {
        self.refresh_list(false);
    }

    fn busy(&self) -> bool {
        self.asked.is_some()
    }

    fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
        match a {
            ControlAction::Open(target) => {
                system::open(target);
                Ok(())
            }
            ControlAction::Keys(keys) => {
                system::send_keys(keys);
                Ok(())
            }
            ControlAction::Detail(kind) => {
                self.detail = *kind;
                // A list still on its way is waited for, not asked for again.
                self.list_error = None;
                self.list_ready = kind.is_some_and(|k| self.known.contains(&k));
                self.list_slow = false;
                self.last_scan = None;
                self.refresh_list(true);
                Ok(())
            }
            ControlAction::Rescan => {
                // One already on its way is the rescan.
                self.refresh_list(true);
                Ok(())
            }
            ControlAction::WifiConnect(net) => {
                let r = self.wifi().ok_or_else(|| k!("No Wi-Fi adapter").to_string())?.connect(net);
                if matches!(&r, Err(e) if e == NEEDS_PASSWORD) {
                    system::open("ms-availablenetworks:");
                }
                self.refresh_list(false);
                r
            }
            ControlAction::WifiDisconnect => {
                if let Some(w) = self.wifi() {
                    w.disconnect();
                }
                self.refresh_list(false);
                Ok(())
            }
            ControlAction::BtConnect(address, on) => {
                let r = bluetooth::set_connected(address, *on);
                self.refresh_list(false);
                r
            }
            ControlAction::Access(item, on) => {
                let r = access::set(*item, *on, &mut self.procs);
                // Apps take a moment to start or close.
                std::thread::sleep(Duration::from_millis(400));
                self.refresh_list(false);
                r
            }
            ControlAction::Project(m) => {
                let r = project::set(*m);
                self.refresh_list(false);
                r
            }
            _ => not_here(a),
        }
    }
}

fn set_energy_saver(on: bool) -> Result<(), String> {
    system::set_energy_saver(on)?;
    until(k!("Energy saver"), on, system::energy_saver)
}

fn set_radio(r: &Radios, k: Kind, on: bool) -> Result<(), String> {
    let at = Instant::now();
    r.set(k, on).map_err(|e| e.message().to_string())?;
    log::debug(&format!("{k:?} {on}: Windows took it after {} ms", at.elapsed().as_millis()));
    let (name, state): (_, fn((Option<bool>, Option<bool>)) -> Option<bool>) = match k {
        Kind::Wifi => (k!("Wi-Fi"), |s| s.0),
        Kind::Bluetooth => (k!("Bluetooth"), |s| s.1),
    };
    let done = until(name, on, || state(r.states()));
    log::debug(&format!("{k:?} {on}: {done:?} after {} ms", at.elapsed().as_millis()));
    done
}

/// Windows says yes first and switches a moment later. Asked too early, it
/// still names the old state, and the switch would jump back.
fn until(name: &str, on: bool, state: impl Fn() -> Option<bool>) -> Result<(), String> {
    let end = Instant::now() + Duration::from_millis(SWITCH_MS);
    while state() != Some(on) {
        if Instant::now() >= end {
            return Err(if on { trf("Windows didn't turn {} on", &[&tr(name)]) } else { trf("Windows kept {} on", &[&tr(name)]) });
        }
        std::thread::sleep(Duration::from_millis(LOOK_MS));
    }
    Ok(())
}

/// Reads with `read` until it works, at most `tries` times `wait` apart:
/// just after Wi-Fi is turned on Windows can't list networks for a moment.
/// Location being off is no such moment.
fn read_again<T>(mut read: impl FnMut() -> Result<T, String>, tries: u32, wait: Duration) -> Result<T, String> {
    let mut got = read();
    for _ in 1..tries {
        match &got {
            Err(e) if e != LOCATION_OFF => std::thread::sleep(wait),
            _ => break,
        }
        got = read();
    }
    got
}

/// The Wi-Fi list's error, unless Wi-Fi is off: then Windows can't list
/// networks, and the page already says the radio is off.
pub fn list_error_shown(err: Option<String>, wifi: Option<bool>) -> Option<String> {
    err.filter(|_| wifi != Some(false))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    use super::super::lanes::{Service, Shared};
    use super::*;
    use crate::events::{AppEvent, EventSender};

    fn live(tx: EventSender) -> Service {
        Service::start(&Shared::with(Box::new(device)), &tx)
    }

    /// How long each first read takes here. Times only.
    #[test]
    #[ignore = "reads this PC's devices"]
    fn live_how_long_each_first_read_takes() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        fn t<T>(name: &str, f: impl FnOnce() -> T) -> T {
            let at = Instant::now();
            let v = f();
            println!("{name}: {:.1} ms", at.elapsed().as_secs_f64() * 1000.0);
            v
        }
        let all = Instant::now();
        let a = t("audio", || Audio::new().ok());
        let d = t("screens", Display::new);
        t("brightness", || d.brightness());
        let r = t("radios", Radios::new);
        t("radio states", || r.states());
        t("volume", || a.as_ref().and_then(|a| a.volume()));
        t("outputs", || a.as_ref().map(|a| a.list_outputs()));
        t("app levels", || a.as_ref().map(|a| a.apps()));
        t("microphone", || a.as_ref().and_then(|a| a.mic_muted()));
        t("network name", network::wifi_name);
        t("connected device", bluetooth::connected);
        t("airplane", radios::airplane);
        t("energy saver", system::energy_saver);
        t("live captions", || system::live_captions(&mut ProcReader::default()));
        t("night light", nightlight::read);
        t("hotspot", network::hotspot);
        t("nearby", system::nearby);
        t("battery", system::battery);
        println!("all: {} ms", all.elapsed().as_millis());
    }

    #[test]
    fn a_battery_search_that_finds_nothing_keeps_the_last_reading() {
        let buds = Some(("aa".to_string(), Some(80)));
        assert_eq!(battery_after(buds.clone(), "aa".into(), None), Some(("aa".into(), Some(80))));
        assert_eq!(battery_after(buds.clone(), "aa".into(), Some(75)), Some(("aa".into(), Some(75))));
        // Another device starts afresh.
        assert_eq!(battery_after(buds, "bb".into(), None), Some(("bb".into(), None)));
    }

    #[test]
    fn a_wifi_list_that_fails_at_first_is_asked_again() {
        let mut calls = 0;
        let got = read_again(|| { calls += 1; if calls < 3 { Err("not yet".to_string()) } else { Ok(7) } }, 5, Duration::ZERO);
        assert_eq!((got, calls), (Ok(7), 3));
    }

    #[test]
    fn a_wifi_list_gives_up_after_its_tries_or_at_once_when_location_is_off() {
        let mut calls = 0;
        let got: Result<u8, String> = read_again(|| { calls += 1; Err("no".to_string()) }, 4, Duration::ZERO);
        assert_eq!((got, calls), (Err("no".to_string()), 4));
        let mut calls = 0;
        let got: Result<u8, String> = read_again(|| { calls += 1; Err(LOCATION_OFF.to_string()) }, 4, Duration::ZERO);
        assert_eq!((got, calls), (Err(LOCATION_OFF.to_string()), 1));
    }

    #[test]
    fn no_list_error_shows_while_wifi_is_off() {
        let e = Some("Windows couldn't list Wi-Fi networks".to_string());
        assert_eq!(list_error_shown(e.clone(), Some(false)), None);
        assert_eq!(list_error_shown(e.clone(), Some(true)), e);
        assert_eq!(list_error_shown(e.clone(), None), e);
    }

    /// The Bluetooth page as the island opens it, all of the service
    /// running. Counts only.
    #[test]
    #[ignore = "reads this PC's devices and switches"]
    fn live_the_bluetooth_page_fills() {
        let (tx, rx) = EventSender::new(windows::Win32::Foundation::HWND::default());
        let s = live(tx);
        let t = Instant::now();
        s.act(ControlAction::Detail(Some(DetailKind::Bluetooth)));
        while t.elapsed() < Duration::from_secs(12) {
            if let Ok(AppEvent::Controls(c)) = rx.recv_timeout(Duration::from_millis(500)) {
                println!("{} ms: ready {}, slow {}, devices {}", t.elapsed().as_millis(), c.list_ready, c.list_slow, c.bt_devices.len());
                if c.list_ready {
                    break;
                }
            }
        }
    }

    /// How long Windows pretends to take for the Bluetooth list.
    pub static SLOW_LIST_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// Back and into the page again: the list it had shows at once, while
    /// Windows is asked again (that can take 30 s after Bluetooth is turned
    /// on). Counts only.
    #[test]
    #[ignore = "reads this PC's devices and switches"]
    fn live_the_bluetooth_page_opened_again_shows_its_list_at_once() {
        SLOW_LIST_MS.store(1500, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = EventSender::new(windows::Win32::Foundation::HWND::default());
        let s = live(tx);
        let next = || loop {
            if let Ok(AppEvent::Controls(c)) = rx.recv_timeout(Duration::from_secs(5)) {
                return c;
            }
        };
        let _ = next();
        s.act(ControlAction::Detail(Some(DetailKind::Bluetooth)));
        let first = loop {
            let c = next();
            if c.list_ready {
                break c.bt_devices.len();
            }
        };
        s.act(ControlAction::Detail(None));
        let _ = next();
        s.act(ControlAction::Detail(Some(DetailKind::Bluetooth)));
        let again = next();
        println!("first: {first}, opened again: ready {}, devices {}", again.list_ready, again.bt_devices.len());
        assert!(again.list_ready && again.bt_devices.len() == first);
    }

    #[test]
    fn a_fast_drag_applies_only_the_last_value() {
        let got = coalesce(vec![
            ControlAction::Volume(0.1),
            ControlAction::MicMute(true),
            ControlAction::Volume(0.4),
            ControlAction::Brightness(0.2),
            ControlAction::Brightness(0.9),
        ]);
        assert_eq!(got, [ControlAction::MicMute(true), ControlAction::Volume(0.4), ControlAction::Brightness(0.9)]);
    }

    #[test]
    fn fast_clicks_apply_only_the_last_one_but_every_shortcut_is_pressed() {
        use ControlAction as A;
        let got = coalesce(vec![A::Wifi(true), A::Airplane(true), A::Wifi(true), A::Wifi(false), A::Wifi(true)]);
        assert_eq!(got, [A::Wifi(true), A::Airplane(true), A::Wifi(true)]);
        // Narrator's shortcut turns it over, whatever it was.
        let twice = vec![A::Access(AccessItem::Narrator, true), A::Access(AccessItem::Narrator, false)];
        assert_eq!(coalesce(twice.clone()), twice);
    }

    #[test]
    fn a_switch_is_waited_for() {
        let asked = Cell::new(0);
        let slow = || {
            asked.set(asked.get() + 1);
            Some(asked.get() < 3)
        };
        assert_eq!(until("Bluetooth", false, slow), Ok(()));
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn only_the_newest_level_of_each_app_goes_out() {
        let a = |k: &str, v: f32| ControlAction::AppVolume(k.into(), v);
        assert_eq!(coalesce(vec![a("x", 0.1), a("y", 0.2), a("x", 0.3)]), vec![a("y", 0.2), a("x", 0.3)]);
    }

    #[test]
    fn app_mute_coalesces_per_app_without_dropping_other_apps() {
        let m = |k: &str, on: bool| ControlAction::AppMute(k.into(), on);
        assert_eq!(
            coalesce(vec![m("app_a", true), m("app_b", true), m("app_a", false)]),
            vec![m("app_b", true), m("app_a", false)]
        );
    }
}
