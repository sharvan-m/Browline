//! Reads the controls and does what is asked of them, every kind of device
//! in a lane (a thread) of its own: a monitor or a radio that is slow, or
//! never answers, holds up its own controls and no others. What the lanes
//! find is kept, so a tab that opens has it at once.
//!
//! The lanes run while a tab with the controls is open, and once a few
//! seconds after the start (`first_look`).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};

use super::service::{self, ControlAction, ControlsState, coalesce, list_error_shown};
use crate::events::{AppEvent, EventSender};
use crate::log;

/// While a tab is open, state is re-read this often so changes made
/// elsewhere (the keyboard, Windows quick settings) show up.
const REFRESH_MS: u64 = 2000;
/// While Windows is still busy with a list.
const WAITING_MS: u64 = 250;
/// Threads one lane may have: a tab that closes and opens again starts new
/// ones, and those of a device that never answers must not pile up.
const MOST: u8 = 4;
/// The first look comes this long after the start.
pub const FIRST_LOOK: Duration = Duration::from_secs(4);

pub const LANES: usize = 7;

/// What is read and changed together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// Switches Windows keeps itself, and the battery: at once.
    Switches,
    Sound,
    /// Brightness; an external monitor may take its time.
    Screen,
    /// Wi-Fi, Bluetooth, airplane mode.
    Radios,
    /// What they are connected to.
    Names,
    Hotspot,
    /// The lists behind the tiles, and what only opens something.
    Pages,
}

impl Lane {
    pub const ALL: [Lane; LANES] =
        [Lane::Switches, Lane::Sound, Lane::Screen, Lane::Radios, Lane::Names, Lane::Hotspot, Lane::Pages];

    fn of(a: &ControlAction) -> Lane {
        use ControlAction as A;
        match a {
            A::Volume(_) | A::AppVolume(..) | A::AppMute(..) | A::SpeakerMute(_) | A::OutputDevice(_) | A::MicMute(_) => Lane::Sound,
            A::Brightness(_) | A::SwitchScreen => Lane::Screen,
            A::Wifi(_) | A::Bluetooth(_) | A::Airplane(_) => Lane::Radios,
            A::Hotspot(_) => Lane::Hotspot,
            A::NightLight(_) | A::Nearby(_) | A::EnergySaver(_) | A::LiveCaptions(_) => Lane::Switches,
            A::Open(_) | A::Keys(_) | A::Detail(_) | A::Rescan | A::WifiConnect(_) | A::WifiDisconnect | A::BtConnect(..)
            | A::Access(..) | A::Project(_) => Lane::Pages,
        }
    }
}

/// The lanes nothing is known of yet; none by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waiting(u8);

impl Waiting {
    pub const ALL: Waiting = Waiting((1 << LANES) - 1);

    pub fn has(self, l: Lane) -> bool {
        self.0 & (1 << l as u8) != 0
    }

    pub fn any(self) -> bool {
        self.0 != 0
    }

    fn set(&mut self, l: Lane, on: bool) {
        self.0 = self.0 & !(1 << l as u8) | u8::from(on) << l as u8;
    }
}

impl ControlsState {
    /// Before anything was read.
    pub fn unknown() -> ControlsState {
        ControlsState { waiting: Waiting::ALL, ..ControlsState::default() }
    }

    /// Takes over what `from` says of one lane.
    pub fn take_lane(&mut self, l: Lane, from: ControlsState) {
        match l {
            Lane::Switches => {
                self.energy_saver = from.energy_saver;
                self.live_captions = from.live_captions;
                self.night_light = from.night_light;
                self.nearby = from.nearby;
                self.battery = from.battery;
            }
            Lane::Sound => {
                self.volume = from.volume;
                self.outputs = from.outputs;
                self.apps = from.apps;
                self.mic_muted = from.mic_muted;
            }
            Lane::Screen => {
                self.brightness = from.brightness;
                self.screen = from.screen;
                self.screens = from.screens;
            }
            Lane::Radios => {
                self.wifi = from.wifi;
                self.bluetooth = from.bluetooth;
                self.airplane = from.airplane;
            }
            Lane::Names => {
                self.wifi_name = from.wifi_name;
                self.bt_connected = from.bt_connected;
            }
            Lane::Hotspot => self.hotspot = from.hotspot,
            Lane::Pages => {
                self.networks = from.networks;
                self.bt_devices = from.bt_devices;
                self.access = from.access;
                self.project = from.project;
                self.cast_targets = from.cast_targets;
                self.list_ready = from.list_ready;
                self.list_slow = from.list_slow;
            }
        }
        self.waiting.set(l, from.waiting.has(l));
        self.answered[l as usize] = from.answered[l as usize];
    }
}

/// A lane's device: made, read and changed on the lane's own thread.
pub trait Device {
    /// Fills in the lane's part of the state, and what went wrong.
    fn read(&mut self, st: &mut ControlsState);
    fn apply(&mut self, a: &ControlAction) -> Result<(), String>;
    /// Before each read that only looks for changes.
    fn follow(&mut self) {}
    /// Something is still on its way: look again soon.
    fn busy(&self) -> bool {
        false
    }
}

type Make = dyn Fn(Lane) -> Box<dyn Device> + Send + Sync;

#[derive(Default)]
struct Known {
    state: ControlsState,
    errors: [Option<String>; LANES],
}

/// What is known of the controls, for all tabs that show them.
pub struct Shared {
    known: Mutex<Known>,
    /// How many actions each lane was given, by any tab.
    sent: [AtomicU64; LANES],
    threads: [AtomicU8; LANES],
    /// The first look was taken, or is on its way.
    looked: AtomicBool,
    make: Box<Make>,
}

static SHARED: LazyLock<Arc<Shared>> = LazyLock::new(|| Shared::with(Box::new(service::device)));

impl Shared {
    pub fn with(make: Box<Make>) -> Arc<Shared> {
        Arc::new(Shared {
            known: Mutex::new(Known { state: ControlsState::unknown(), ..Known::default() }),
            sent: Default::default(),
            threads: Default::default(),
            looked: AtomicBool::new(false),
            make,
        })
    }

    /// This PC's.
    pub fn global() -> Arc<Shared> {
        SHARED.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What was found last, for a tab that opens: no page is open yet.
    pub fn state(&self) -> ControlsState {
        let mut st = self.lock().state.clone();
        st.take_lane(Lane::Pages, ControlsState { waiting: st.waiting, answered: st.answered, ..ControlsState::default() });
        st.error = None;
        st
    }

    /// News that came another way (the volume keys, say).
    pub fn note(&self, f: impl FnOnce(&mut ControlsState)) {
        f(&mut self.lock().state);
    }

    fn publish(&self, l: Lane, mut got: ControlsState, first: bool, tx: &EventSender) {
        let mut k = self.lock();
        got.waiting.set(l, false);
        let before = k.state.clone();
        // A tab opened later counts from here on.
        let done = &mut got.answered[l as usize];
        *done = (*done).max(before.answered[l as usize]);
        k.errors[l as usize] = got.error.take();
        k.state.take_lane(l, got);
        let wifi = k.state.wifi;
        k.state.error = Lane::ALL.into_iter().find_map(|l| {
            let e = k.errors[l as usize].clone();
            if l == Lane::Pages { list_error_shown(e, wifi) } else { e }
        });
        // Sent under the lock: an older state never arrives after a newer.
        if first || k.state != before {
            tx.send(AppEvent::Controls(k.state.clone()));
        }
    }

    /// Reads everything once with low priority, if nobody did yet.
    pub fn first_look(self: &Arc<Self>, tx: &EventSender) {
        if !self.looked.swap(true, SeqCst) {
            // Let go at once: each lane ends after its first read.
            drop(Service::begin(self, tx, true));
        }
    }

    /// The same, a while from now.
    pub fn first_look_later(self: &Arc<Self>, tx: &EventSender) {
        let (shared, tx) = (self.clone(), tx.clone());
        crate::net::spawn("controls-first", move || {
            std::thread::sleep(FIRST_LOOK);
            shared.first_look(&tx);
        });
    }
}

/// The lanes at work for one open tab; dropping it ends them.
pub struct Service {
    shared: Arc<Shared>,
    lanes: [Option<Sender<(u64, ControlAction)>>; LANES],
    /// The number of this tab's last action in each lane.
    last: [Cell<u64>; LANES],
}

impl Service {
    pub fn start(shared: &Arc<Shared>, tx: &EventSender) -> Service {
        shared.looked.store(true, SeqCst);
        shared.lock().errors = Default::default();
        Service::begin(shared, tx, false)
    }

    fn begin(shared: &Arc<Shared>, tx: &EventSender, low: bool) -> Service {
        let lanes = Lane::ALL.map(|l| {
            let mine = shared.clone();
            if mine.threads[l as usize].fetch_add(1, SeqCst) >= MOST {
                mine.threads[l as usize].fetch_sub(1, SeqCst);
                log::debug(&format!("controls: {l:?} still doesn't answer"));
                return None;
            }
            let (cmd, rx) = channel();
            let (tx, asked) = (tx.clone(), Instant::now());
            let spawned = std::thread::Builder::new().name(format!("controls-{l:?}")).spawn(move || {
                unsafe {
                    if low {
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                    }
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                run(l, &mine, &tx, &rx, asked);
                mine.threads[l as usize].fetch_sub(1, SeqCst);
            });
            if let Err(e) = spawned {
                shared.threads[l as usize].fetch_sub(1, SeqCst);
                log::debug(&format!("controls thread failed to start: {e}"));
                return None;
            }
            Some(cmd)
        });
        Service { shared: shared.clone(), lanes, last: Default::default() }
    }

    pub fn act(&self, a: ControlAction) {
        let l = Lane::of(&a) as usize;
        let Some(lane) = &self.lanes[l] else { return };
        let n = self.shared.sent[l].fetch_add(1, SeqCst) + 1;
        if lane.send((n, a)).is_ok() {
            self.last[l].set(n);
        }
    }

    /// What `s` says of this lane is from before the last click there: a
    /// newer one is on its way.
    pub fn is_old(&self, s: &ControlsState, l: Lane) -> bool {
        s.answered[l as usize] < self.last[l as usize].get()
    }
}

/// Runs until the tab drops its `Service` (the channel disconnects).
fn run(l: Lane, shared: &Shared, tx: &EventSender, rx: &Receiver<(u64, ControlAction)>, asked: Instant) {
    let at = Instant::now();
    let mut answered = 0;
    let mut device = (shared.make)(l);
    let look = |device: &mut dyn Device, answered: u64, error: Option<String>, first: bool| {
        let mut st = ControlsState::default();
        device.read(&mut st);
        st.answered[l as usize] = answered;
        st.error = error.or(st.error);
        shared.publish(l, st, first, tx);
    };
    look(&mut *device, answered, None, true);
    log::debug(&format!("controls: {l:?} first read took {} ms, there after {} ms", at.elapsed().as_millis(), asked.elapsed().as_millis()));
    loop {
        let wait = if device.busy() { WAITING_MS } else { REFRESH_MS };
        let first = match rx.recv_timeout(Duration::from_millis(wait)) {
            Ok(a) => a,
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                device.follow();
                look(&mut *device, answered, None, false);
                continue;
            }
        };
        let mut batch = vec![first];
        batch.extend(rx.try_iter());
        answered = batch.last().map_or(answered, |(n, _)| *n);
        let mut error = None;
        for a in coalesce(batch.into_iter().map(|(_, a)| a).collect()) {
            if let Err(e) = device.apply(&a) {
                log::debug(&format!("control {a:?} failed: {e}"));
                error = Some(e);
            }
        }
        look(&mut *device, answered, error, true);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use super::super::panel::{ControlsPanel, CtlAction, TileId, TileState, tiles};
    use super::*;
    use crate::layout::RectF;
    use crate::ui::hit::{Action, HitRegion};

    /// A made-up PC. `held` lanes answer only once their sender lets them.
    struct Made {
        lane: Lane,
        on: bool,
        gate: Option<Arc<Mutex<Receiver<()>>>>,
        done: Arc<Mutex<Vec<String>>>,
    }

    impl Device for Made {
        fn read(&mut self, st: &mut ControlsState) {
            if let Some(g) = self.gate.take() {
                let _ = g.lock().unwrap().recv();
            }
            let on = Some(self.on);
            match self.lane {
                Lane::Switches => (st.energy_saver, st.night_light, st.nearby) = (on, on, on),
                Lane::Sound => (st.volume, st.mic_muted) = (Some((0.5, false)), on),
                Lane::Screen => st.brightness = Some(0.5),
                Lane::Radios => (st.wifi, st.bluetooth, st.airplane) = (on, on, on),
                // This PC can't share a hotspot.
                Lane::Hotspot | Lane::Names | Lane::Pages => {}
            }
        }

        fn apply(&mut self, a: &ControlAction) -> Result<(), String> {
            self.done.lock().unwrap().push(format!("{a:?}"));
            if let ControlAction::NightLight(on) = a {
                self.on = *on;
            }
            Ok(())
        }
    }

    struct Pc {
        shared: Arc<Shared>,
        tx: EventSender,
        rx: Receiver<AppEvent>,
        /// Dropped, it lets the held lane answer.
        gate: Option<Sender<()>>,
        done: Arc<Mutex<Vec<String>>>,
    }

    fn pc(held: Option<Lane>) -> Pc {
        let (gate, wait) = channel();
        let wait = Arc::new(Mutex::new(wait));
        let done = Arc::new(Mutex::new(Vec::new()));
        let log = done.clone();
        let make = move |lane| {
            let gate = (held == Some(lane)).then(|| wait.clone());
            Box::new(Made { lane, on: false, gate, done: log.clone() }) as Box<dyn Device>
        };
        let (tx, rx) = EventSender::new(windows::Win32::Foundation::HWND::default());
        Pc { shared: Shared::with(Box::new(make)), tx, rx, gate: Some(gate), done }
    }

    impl Pc {
        /// Gives the news to the tab until `there`.
        fn until(&self, c: &mut ControlsPanel, there: impl Fn(&ControlsState) -> bool) {
            let end = Instant::now() + Duration::from_secs(10);
            while !there(c.now()) {
                let left = end.saturating_duration_since(Instant::now());
                c.take(&self.rx.recv_timeout(left).expect("the news never came"));
            }
        }
    }

    fn draw(c: &mut ControlsPanel, name: &str) -> Vec<HitRegion> {
        let mut hits = Vec::new();
        let area = RectF { x: 0.0, y: 0.0, w: 528.0, h: 268.0 };
        crate::ui::painter::shot::take(name, 528, 268, |p| crate::panels::Panel::draw(c, p, area, &mut hits));
        hits
    }

    fn place(hits: &[HitRegion], a: &CtlAction) -> Option<(f32, f32)> {
        hits.iter().find(|h| matches!(&h.action, Action::Ctl(b) if b == a)).map(|h| (h.rect.x, h.rect.y))
    }

    fn only(l: Lane) -> Waiting {
        let mut w = Waiting::default();
        w.set(l, true);
        w
    }

    #[test]
    fn a_device_that_never_answers_holds_up_only_its_own_control() {
        let pc = pc(Some(Lane::Hotspot));
        let mut c = ControlsPanel::with(pc.shared.clone());
        c.start(&pc.tx);
        pc.until(&mut c, |st| st.waiting == only(Lane::Hotspot));
        let waiting: Vec<TileId> = tiles(c.now()).iter().filter(|t| t.state == TileState::Waiting).map(|t| t.id).collect();
        assert_eq!(waiting, [TileId::Hotspot]);
        // The others do what they are told meanwhile, and the news of it is taken.
        assert!(c.act_on(&CtlAction::Toggle(TileId::NightLight)));
        pc.until(&mut c, |st| st.answered[Lane::Switches as usize] == 1);
        assert_eq!(c.now().night_light, Some(true));
        assert_eq!(*pc.done.lock().unwrap(), ["NightLight(true)"]);
    }

    #[test]
    fn a_device_that_never_answers_does_not_pile_up_threads() {
        let pc = pc(Some(Lane::Screen));
        for _ in 0..3 * MOST {
            drop(Service::start(&pc.shared, &pc.tx));
        }
        assert!(pc.shared.threads[Lane::Screen as usize].load(SeqCst) <= MOST);
        // A new tab still gets the rest (once the ended ones are gone).
        let end = Instant::now() + Duration::from_secs(10);
        while pc.shared.threads[Lane::Sound as usize].load(SeqCst) > 0 {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        let s = Service::start(&pc.shared, &pc.tx);
        assert!(s.lanes[Lane::Screen as usize].is_none() && s.lanes[Lane::Sound as usize].is_some());
    }

    #[test]
    fn a_slow_device_fills_in_where_it_stands() {
        // Hotspot turns out to be missing: only the next opening sorts it last.
        let mut pc = pc(Some(Lane::Hotspot));
        let mut c = ControlsPanel::with(pc.shared.clone());
        c.start(&pc.tx);
        pc.until(&mut c, |st| st.waiting == only(Lane::Hotspot));
        let nearby = CtlAction::Toggle(TileId::Nearby);
        let before = place(&draw(&mut c, "controls-slow"), &nearby);
        assert!(before.is_some());
        drop(pc.gate.take());
        pc.until(&mut c, |st| !st.waiting.any());
        assert_eq!(tiles(c.now())[7].state, TileState::Missing);
        assert_eq!(place(&draw(&mut c, "controls-slow-there"), &nearby), before);
        let mut again = ControlsPanel::with(pc.shared.clone());
        again.start(&pc.tx);
        assert_ne!(place(&draw(&mut again, "controls-again"), &nearby), before);
    }

    #[test]
    fn opened_before_the_first_look_it_stands_in_place_at_once() {
        let mut pc = pc(Some(Lane::Radios));
        let mut c = ControlsPanel::with(pc.shared.clone());
        // Nothing at all is known.
        let hits = draw(&mut c, "controls-waiting");
        let page = |id| CtlAction::More(id);
        let cast = place(&hits, &page(TileId::Cast));
        assert!(cast.is_some() && place(&hits, &CtlAction::Settings).is_some());
        c.start(&pc.tx);
        drop(pc.gate.take());
        pc.until(&mut c, |st| !st.waiting.any());
        assert_eq!(place(&draw(&mut c, "controls-filled"), &page(TileId::Cast)), cast);
        // The next one, in the dock say, is filled in from the start.
        let mut other = ControlsPanel::with(pc.shared.clone());
        other.start(&pc.tx);
        assert!(!other.now().waiting.any());
        assert_eq!(other.now().volume, Some((0.5, false)));
    }

    #[test]
    fn a_click_before_the_state_is_known_does_nothing() {
        let pc = pc(Some(Lane::Radios));
        let mut c = ControlsPanel::with(pc.shared.clone());
        c.start(&pc.tx);
        pc.until(&mut c, |st| st.waiting == only(Lane::Radios));
        let hits = draw(&mut c, "controls-unknown");
        for id in [TileId::Wifi, TileId::Bluetooth, TileId::Airplane] {
            assert_eq!(place(&hits, &CtlAction::Toggle(id)), None);
            assert!(!c.act_on(&CtlAction::Toggle(id)), "{id:?}");
        }
        let mut new = ControlsPanel::with(pc.shared.clone());
        for a in [CtlAction::Toggle(TileId::LiveCaptions), CtlAction::Toggle(TileId::Mic)] {
            assert!(!new.act_on(&a), "{a:?}");
        }
        assert!(pc.done.lock().unwrap().is_empty());
    }

    #[test]
    fn the_first_look_is_taken_once_and_lets_its_threads_go() {
        let pc = pc(None);
        pc.shared.first_look(&pc.tx);
        pc.shared.first_look(&pc.tx);
        let mut c = ControlsPanel::with(pc.shared.clone());
        pc.until(&mut c, |st| !st.waiting.any());
        let end = Instant::now() + Duration::from_secs(10);
        while pc.shared.threads.iter().any(|n| n.load(SeqCst) > 0) {
            assert!(Instant::now() < end, "a lane stayed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(pc.rx.try_iter().count(), 0, "read twice");
    }

    #[test]
    fn a_state_from_before_the_last_click_is_old_in_its_lane_only() {
        let pc = pc(Some(Lane::Switches));
        let s = Service::start(&pc.shared, &pc.tx);
        let mut st = ControlsState::default();
        assert!(!s.is_old(&st, Lane::Switches));
        s.act(ControlAction::NightLight(true));
        s.act(ControlAction::NightLight(false));
        st.answered[Lane::Switches as usize] = 1;
        assert!(s.is_old(&st, Lane::Switches) && !s.is_old(&st, Lane::Sound));
        st.answered[Lane::Switches as usize] = 2;
        assert!(!s.is_old(&st, Lane::Switches));
    }

    #[test]
    fn the_lanes_together_carry_the_whole_state() {
        let full = ControlsPanel::made_up().now().clone();
        let mut got = ControlsState::unknown();
        for l in Lane::ALL {
            got.take_lane(l, full.clone());
        }
        assert_eq!(got, full);
    }

    /// How long until each part of the controls is there on this PC, as a
    /// tab that opens asks for it. Names of controls and times only.
    #[test]
    #[ignore = "reads this PC's devices"]
    fn live_when_each_part_is_there() {
        let shared = Shared::with(Box::new(service::device));
        let (tx, rx) = EventSender::new(windows::Win32::Foundation::HWND::default());
        let at = Instant::now();
        let _s = Service::start(&shared, &tx);
        let (mut left, mut out) = (Waiting::ALL, Vec::new());
        while left.any() {
            let Ok(AppEvent::Controls(st)) = rx.recv_timeout(Duration::from_secs(20)) else { panic!("no answer") };
            for l in Lane::ALL {
                if left.has(l) && !st.waiting.has(l) {
                    out.push(format!("{l:?} {}", at.elapsed().as_millis()));
                }
            }
            left = st.waiting;
        }
        println!("ms: {}", out.join(", "));
    }
}
