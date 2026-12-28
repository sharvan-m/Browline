//! The sampling thread. It runs as long as the Watch tab is on: slowly while
//! the tab is closed, so that the numbers and the graphs' last minutes are
//! there the moment it opens, and each second while it is open.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use super::calc::{AppRow, ProcId, find_rows, group, is_windows, known_as, tidy, top_n};
use super::heat::{self, Heat, HeatWatch, Picker};
use super::sys::{self, Names, Pdh, ProcReader, Zones};
use crate::config::SortBy;
use crate::events::{AppEvent, EventSender};

const SAMPLE_MS: u64 = 1000;
/// While the tab is closed: the machine's totals only, a few ms of work.
const CLOSED_MS: u64 = 5000;
/// While it is closed, every how many readings the processes are read too:
/// opened, the tab shows what each app used since then.
const PROCS_EVERY: u32 = 3;
/// And how warm it is, once a minute, if a message may follow.
const HEAT_EVERY: u32 = 12;
/// The app has started and settled before Windows' counters are opened (they
/// take over half a second, once).
const WARM_MS: u64 = 2500;
/// Nothing at all is read before this: the app is still starting.
const START_MS: u64 = 700;
/// From opening the counters to their first reading.
const COUNTERS_MS: u64 = 300;
/// A shorter time than this says little about how busy an app is.
const TOO_SOON: Duration = Duration::from_millis(200);
/// How many readings are kept for the graphs.
pub const HISTORY: usize = 60;

/// One reading of the machine's totals, for the graphs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    pub cpu: f32,
    /// Percent.
    pub mem: f32,
    pub gpu: Option<f32>,
    pub npu: Option<f32>,
    pub disk_bps: f32,
    pub net_bps: f32,
}

#[derive(Clone, Debug, Default)]
pub struct SystemSample {
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub gpu: Option<f32>,
    pub gpu_temp_c: Option<u32>,
    /// None where nothing measures it.
    pub heat: Option<Heat>,
    /// Busiest NPU engine; None without an NPU.
    pub npu: Option<f32>,
    pub disk_bps: u64,
    /// How busy the drives are (0 to 100), once that is known.
    pub disk_busy: Option<f32>,
    pub net_down: u64,
    pub net_up: u64,
    /// The user's own apps; what a search finds, from all of them.
    pub apps: Vec<AppRow>,
    /// Windows' own programs, the largest ones (none while searching), and
    /// what all of them use: processor and memory.
    pub system: Vec<AppRow>,
    pub system_use: (f32, u64),
    /// What the processor did besides all of these: apps further down than
    /// the list goes, and programs that ended before they could be read.
    /// None while searching.
    pub rest: Option<f32>,
    /// A new timed reading; false for rows sent again after a sort or a
    /// search, which must not move the graphs.
    pub reading: bool,
    /// The readings up to and with this one, when the tab has just opened.
    pub past: Vec<Reading>,
}

impl SystemSample {
    pub fn totals(&self) -> Reading {
        let mem = if self.mem_total > 0 { self.mem_used as f32 * 100.0 / self.mem_total as f32 } else { 0.0 };
        Reading { cpu: self.cpu, mem, gpu: self.gpu, npu: self.npu, disk_bps: self.disk_bps as f32, net_bps: (self.net_down + self.net_up) as f32 }
    }
}

enum Cmd {
    /// The tab opened, with so many rows.
    Open(usize, SortBy),
    /// It closed: on slowly.
    Close,
    /// It may open soon: the apps' names and icons can be looked up.
    Near,
    Sort(SortBy),
    /// Rows for what was typed, from every app; empty: the top ones again.
    Find(String),
}

pub struct Sampler {
    cmd: Sender<Cmd>,
}

impl Sampler {
    /// Runs until it is dropped.
    pub fn start(tx: EventSender) -> Sampler {
        let (cmd, rx) = channel();
        let spawned = std::thread::Builder::new().name("taskmgr-sampler".into()).spawn(move || {
            let hot = tx.clone();
            run(&rx, |s| tx.send(AppEvent::TaskSample(s)), |c| hot.send(AppEvent::VeryHot(c)), WARM_MS)
        });
        if let Err(e) = spawned {
            crate::log::debug(&format!("task manager sampler failed to start: {e}"));
        }
        Sampler { cmd }
    }

    pub fn open(&self, rows: usize, sort: SortBy) {
        let _ = self.cmd.send(Cmd::Open(rows, sort));
    }

    pub fn close(&self) {
        let _ = self.cmd.send(Cmd::Close);
    }

    pub fn near(&self) {
        let _ = self.cmd.send(Cmd::Near);
    }

    pub fn set_sort(&self, s: SortBy) {
        let _ = self.cmd.send(Cmd::Sort(s));
    }

    pub fn find(&self, typed: &str) {
        let _ = self.cmd.send(Cmd::Find(typed.to_string()));
    }
}

fn run(rx: &Receiver<Cmd>, send: impl Fn(SystemSample), hot: impl Fn(f32), warm_ms: u64) {
    let after = |ms: u64| Instant::now() + Duration::from_millis(ms);
    let mut early = match rx.recv_timeout(Duration::from_millis(START_MS.min(warm_ms))) {
        Err(RecvTimeoutError::Disconnected) => return,
        cmd => cmd.ok(),
    };
    let mut st = State::new();
    st.prime();
    let (mut open, mut near, mut warm, mut quiet) = (false, false, false, 0u32);
    let mut due = after(warm_ms);
    // The tab opened, and what it shows is still to come.
    let mut opening = false;
    loop {
        let next = early.take().map_or_else(|| rx.recv_timeout(due.saturating_duration_since(Instant::now())), Ok);
        match next {
            Ok(Cmd::Near) if near || open => {}
            Ok(Cmd::Near) => {
                near = true;
                due = Instant::now() + TOO_SOON.saturating_sub(st.procs_at.elapsed());
            }
            Ok(Cmd::Open(rows, sort)) => {
                (st.rows, st.sort, open, opening) = (rows, sort, true, true);
                st.query.clear();
                due = Instant::now() + TOO_SOON.saturating_sub(st.procs_at.elapsed());
            }
            Ok(Cmd::Close) => {
                (open, opening) = (false, false);
                due = after(CLOSED_MS);
            }
            Ok(Cmd::Sort(s)) => {
                st.sort = s;
                send(st.resend());
            }
            Ok(Cmd::Find(q)) => {
                st.query = q;
                send(st.resend());
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) if opening => {
                (opening, warm) = (false, true);
                st.read_heat(&hot);
                let now = st.sample();
                send(SystemSample { past: st.past.iter().copied().collect(), ..now });
                // Opened before the counters were: they are next.
                due = after(if st.counters { SAMPLE_MS } else { 0 });
            }
            Err(RecvTimeoutError::Timeout) if near && !warm => {
                // The first list: it finds the apps' names and icons.
                warm = true;
                send(st.sample());
                due = after(if st.counters { CLOSED_MS } else { 0 });
            }
            Err(RecvTimeoutError::Timeout) if !st.counters => {
                st.open_counters();
                due = after(COUNTERS_MS);
            }
            Err(RecvTimeoutError::Timeout) if open => {
                st.read_heat(&hot);
                send(st.sample());
                due = after(SAMPLE_MS);
            }
            Err(RecvTimeoutError::Timeout) => {
                st.read_totals();
                quiet += 1;
                if quiet.is_multiple_of(PROCS_EVERY) {
                    st.read_procs();
                }
                if quiet.is_multiple_of(HEAT_EVERY) && heat::says() {
                    st.read_heat(&hot);
                }
                due = after(CLOSED_MS);
            }
        }
    }
}

struct State {
    rows: usize,
    sort: SortBy,
    /// What was typed in the search box.
    query: String,
    procs: ProcReader,
    names: Names,
    /// Windows' own.
    folder: String,
    pdh: Option<Pdh>,
    zones: Option<Zones>,
    picker: Picker,
    heat: Option<Heat>,
    heat_watch: HeatWatch,
    npu_luids: Vec<u32>,
    nvidia: Option<windows::Win32::Foundation::LUID>,
    prev_cpu: HashMap<ProcId, u64>,
    prev_sys: Option<(u64, u64)>,
    prev_net: (u64, u64),
    prev_at: Instant,
    /// When the processes were last read.
    procs_at: Instant,
    /// The whole machine's times then, and its share between the last two.
    procs_sys: Option<(u64, u64)>,
    procs_cpu: Option<f32>,
    cpus: u32,
    last: SystemSample,
    all_rows: Vec<AppRow>,
    /// Whether Windows' counters were opened (or tried).
    counters: bool,
    past: VecDeque<Reading>,
}

impl State {
    fn new() -> State {
        State {
            rows: crate::config::TaskMgrCfg::default().rows,
            sort: SortBy::default(),
            query: String::new(),
            procs: ProcReader::default(),
            names: Names::default(),
            folder: sys::windows_folder(),
            pdh: None,
            zones: None,
            picker: Picker::default(),
            heat: None,
            heat_watch: HeatWatch::default(),
            npu_luids: Vec::new(),
            nvidia: None,
            prev_cpu: HashMap::new(),
            prev_sys: None,
            prev_net: (0, 0),
            prev_at: Instant::now(),
            procs_at: Instant::now(),
            procs_sys: None,
            procs_cpu: None,
            cpus: std::thread::available_parallelism().map_or(1, |n| n.get() as u32),
            last: SystemSample::default(),
            all_rows: Vec::new(),
            counters: false,
            past: VecDeque::new(),
        }
    }

    /// Graphics and disk. Opening them is slow, reading them isn't.
    fn open_counters(&mut self) {
        self.counters = true;
        self.pdh = Pdh::open();
        self.zones = Zones::open();
        self.npu_luids = sys::npu_luids();
        self.nvidia = sys::nvidia_luid();
        if let Some(p) = &self.pdh {
            p.collect();
        }
    }

    fn read_heat(&mut self, hot: &impl Fn(f32)) {
        let Some(zones) = &self.zones else { return };
        self.heat = self.picker.look(&zones.read());
        if let Some(Heat::Known { celsius, .. }) = self.heat {
            heat::note(celsius);
        }
        if let Some(Heat::Known { celsius, .. }) = self.heat
            && self.heat_watch.step(celsius, crate::ui::glide::now_ms())
            && heat::says()
        {
            hot(celsius);
        }
    }

    /// Baseline counters so the first real sample has deltas.
    fn prime(&mut self) {
        self.prev_cpu = self.procs.read().into_iter().map(|p| (p.id, p.cpu_100ns)).collect();
        self.prev_sys = sys::system_times();
        self.procs_sys = self.prev_sys;
        self.prev_net = sys::net_octets_each_way();
        self.prev_at = Instant::now();
        self.procs_at = self.prev_at;
    }

    fn sample(&mut self) -> SystemSample {
        self.read_procs();
        self.read_totals();
        SystemSample { reading: true, ..self.resend() }
    }

    /// What each app uses, since the last time.
    fn read_procs(&mut self) {
        let now = Instant::now();
        let elapsed_100ns = (now - self.procs_at).as_nanos() as u64 / 100;
        self.procs_at = now;
        let raw = self.procs.read();
        // Over the same time as the apps', which is longer than the totals'
        // when the tab opens.
        let sys_now = sys::system_times();
        self.procs_cpu = self.procs_sys.zip(sys_now).map(|(a, b)| sys::system_cpu(a, b));
        self.procs_sys = sys_now;
        self.all_rows = group(&self.prev_cpu, &raw, elapsed_100ns, self.cpus);
        self.prev_cpu = raw.iter().map(|p| (p.id, p.cpu_100ns)).collect();
        let alive: HashSet<ProcId> = self.prev_cpu.keys().copied().collect();
        self.names.retain(&alive);
    }

    /// What the machine uses, since the last time: also a step on the graphs.
    fn read_totals(&mut self) {
        let now = Instant::now();
        let secs = (now - self.prev_at).as_secs_f64().max(0.001);
        self.prev_at = now;
        let sys_now = sys::system_times();
        let cpu = match (self.prev_sys, sys_now) {
            (Some(a), Some(b)) => sys::system_cpu(a, b),
            _ => 0.0,
        };
        self.prev_sys = sys_now;

        let net = sys::net_octets_each_way();
        let rate = |now: u64, before: u64| (now.saturating_sub(before) as f64 / secs) as u64;
        let (net_down, net_up) = (rate(net.0, self.prev_net.0), rate(net.1, self.prev_net.1));
        self.prev_net = net;

        let (gpu, gpu_temp_c, npu, disk_bps, disk_busy) = self.gpu_and_disk();
        let (mem_used, mem_total) = sys::memory();
        self.last = SystemSample { cpu, mem_used, mem_total, gpu, gpu_temp_c, npu, disk_bps, disk_busy, net_down, net_up, ..SystemSample::default() };
        if self.past.len() == HISTORY {
            self.past.pop_front();
        }
        self.past.push_back(self.last.totals());
    }

    /// The last machine totals with the rows re-sorted (after a sort change).
    fn resend(&mut self) -> SystemSample {
        let searching = !self.query.trim().is_empty();
        // Every app, by the names people know them by: a search looks through
        // them all, and Windows' own go by where they are.
        let mut rows = self.all_rows.clone();
        for row in &mut rows {
            let (path, desc) = self.names.resolve(&row.key, &row.procs);
            row.display = known_as(&row.key, path.as_deref()).map_or_else(|| tidy(desc.as_deref().unwrap_or(&row.display)), Into::into);
            row.windows = is_windows(&row.key, path.as_deref(), &self.folder);
            row.exe_path = path;
        }
        let (mut apps, mut system, mut system_use) = (rows, Vec::new(), (0.0, 0));
        if searching {
            apps = find_rows(apps, &self.query, self.rows);
        } else {
            let (own, users): (Vec<_>, Vec<_>) = apps.into_iter().partition(|r| r.windows);
            system_use = own.iter().fold((0.0, 0), |(cpu, mem), r| (cpu + r.cpu, mem + r.mem));
            (apps, system) = (top_n(users, self.sort, self.rows), top_n(own, self.sort, self.rows));
        }
        for row in &mut apps {
            row.admin = !row.protected && row.procs.iter().any(|&id| self.names.admin(id));
        }
        let listed = apps.iter().map(|r| r.cpu).sum::<f32>() + system_use.0;
        let rest = self.procs_cpu.filter(|_| !searching).map(|all| (all - listed).max(0.0));
        SystemSample { apps, system, system_use, rest, heat: self.heat, ..self.last.clone() }
    }

    fn gpu_and_disk(&mut self) -> (Option<f32>, Option<u32>, Option<f32>, u64, Option<f32>) {
        let Some(pdh) = &self.pdh else { return (None, None, None, 0, None) };
        pdh.collect();
        let inst = pdh.gpu_instances();
        let disk = pdh.disk_bps();
        // NPU engines count as Compute engines of their own adapter: they
        // belong in their own figure, not in the GPU's.
        let npu = super::calc::engines_percent(&inst, |low| low.is_some_and(|l| self.npu_luids.contains(&l)));
        let gpu = super::calc::engines_percent(&inst, |low| low.is_none_or(|l| !self.npu_luids.contains(&l)));
        // Only ask for the temperature while the NVIDIA GPU is already awake: querying a
        // sleeping laptop dGPU would wake it and cost battery.
        let awake = self.nvidia.filter(|luid| super::calc::luid_busy(&inst, luid.LowPart));
        let temp = awake.and_then(sys::gpu_temperature);
        (gpu, temp, npu, disk, pdh.disk_busy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_graphs_have_their_past_when_the_tab_opens() {
        let mut st = State::new();
        st.prime();
        for _ in 0..HISTORY + 5 {
            st.read_totals();
        }
        assert_eq!(st.past.len(), HISTORY);
        assert!(st.last.mem_total > 0 && st.past.back().unwrap().mem > 0.0);
    }

    #[test]
    #[ignore = "numbers only: how much of the processor's work the list can name"]
    fn live_where_the_rest_goes() {
        let mut st = State::new();
        st.rows = 8;
        st.prime();
        st.open_counters();
        for _ in 0..20 {
            std::thread::sleep(Duration::from_secs(1));
            st.read_heat(&|_| {});
            let s = st.sample();
            let (all, apps) = (st.procs_cpu.unwrap_or(0.0), s.apps.iter().map(|r| r.cpu).sum::<f32>());
            let seen = st.all_rows.iter().map(|r| r.cpu).sum::<f32>();
            println!("all {all:.0}  listed {apps:.0}  windows {:.0}  further down {:.0}  not in any program {:.0}  rest {:.0}  heat {:?}", s.system_use.0, seen - apps - s.system_use.0, all - seen, s.rest.unwrap(), s.heat);
        }
    }

    #[test]
    fn the_shares_add_up_to_the_whole() {
        let mut st = State::new();
        st.prime();
        std::thread::sleep(Duration::from_millis(300));
        let s = st.sample();
        let sum = s.apps.iter().map(|r| r.cpu).sum::<f32>() + s.system_use.0 + s.rest.unwrap();
        // Threads run on between the two readings, so a little more is possible.
        assert!(sum >= st.procs_cpu.unwrap() - 0.1, "{sum}");
        st.query = "no app".into();
        assert_eq!(st.resend().rest, None);
    }

    #[test]
    fn opening_brings_the_apps_and_the_past_and_closed_it_says_nothing() {
        let (tx, rx) = channel();
        let (out, got) = channel();
        let t = std::thread::spawn(move || run(&rx, |s| drop(out.send(s)), |_| {}, 60_000));
        // Closed: silent, but for one list once the pointer is near.
        assert!(got.recv_timeout(Duration::from_millis(900)).is_err());
        tx.send(Cmd::Near).unwrap();
        assert!(!got.recv_timeout(Duration::from_secs(5)).unwrap().apps.is_empty());
        tx.send(Cmd::Near).unwrap();
        assert!(got.recv_timeout(Duration::from_millis(400)).is_err());
        tx.send(Cmd::Open(4, SortBy::Memory)).unwrap();
        let first = got.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(first.reading && !first.past.is_empty(), "with its past");
        assert!((1..=4).contains(&first.apps.len()));
        assert!(first.apps.is_sorted_by(|a, b| a.mem >= b.mem));
        tx.send(Cmd::Find("no app is called this".into())).unwrap();
        // The next readings may come first.
        assert!((0..5).any(|_| got.recv_timeout(Duration::from_secs(5)).is_ok_and(|s| s.apps.is_empty() && s.past.is_empty())));
        tx.send(Cmd::Close).unwrap();
        // Gone with the panel.
        drop(tx);
        t.join().unwrap();
    }
}
