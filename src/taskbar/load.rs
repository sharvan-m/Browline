//! How busy the processor and the memory are, always shown on the dock.
//!
//! Read every two seconds from Windows' own counters, and only while a dock
//! is out. One that comes out starts anew: it shows a dash until the first
//! reading is there, never an old number.

use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use super::hide::Place;
use super::{Host, TIMER_LOAD};
use crate::config::LoadShow;
use crate::i18n::{tr, trf};
use crate::taskmgr::{heat, sys};

const EVERY_MS: u32 = 2000;
/// The first reading of a dock that comes out.
const FIRST_MS: u32 = 300;
/// How long something stays very high before it is coloured, and how long it
/// must be over before the colour goes.
const HOLD_MS: u64 = 10_000;
const CPU_HIGH: f32 = 90.0;
const MEMORY_HIGH: f32 = 95.0;

/// One line of the button; no number until it is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub percent: Option<u8>,
    pub high: bool,
}

impl Line {
    pub fn number(self) -> String {
        self.percent.map_or("\u{2013}".into(), |p| format!("{p}%"))
    }
}

/// What the button shows: only what was chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    pub cpu: Option<Line>,
    pub memory: Option<Line>,
}

/// Very high for long enough, and back the same way.
#[derive(Default)]
struct Hold {
    on: bool,
    since: Option<u64>,
}

impl Hold {
    fn step(&mut self, high: bool, now: u64) {
        if high == self.on {
            self.since = None;
        } else if now.saturating_sub(*self.since.get_or_insert(now)) >= HOLD_MS {
            (self.on, self.since) = (high, None);
        }
    }
}

#[derive(Default)]
pub struct Meter {
    last: Option<(u64, u64)>,
    cpu: Option<f32>,
    memory: Option<(u64, u64)>,
    holds: [Hold; 2],
}

fn part((used, total): (u64, u64)) -> f32 {
    if total == 0 { 0.0 } else { used as f32 * 100.0 / total as f32 }
}

impl Meter {
    fn awake(&self) -> bool {
        self.last.is_some()
    }

    fn read(&mut self, times: Option<(u64, u64)>, memory: (u64, u64), now: u64) {
        if let Some(t) = times {
            if let Some(was) = self.last {
                let cpu = sys::system_cpu(was, t);
                self.holds[0].step(cpu >= CPU_HIGH, now);
                self.cpu = Some(cpu);
            }
            self.last = Some(t);
        }
        self.memory = (memory.1 > 0).then_some(memory);
        self.holds[1].step(part(memory) >= MEMORY_HIGH, now);
    }

    pub fn show(&self, what: LoadShow) -> Option<Load> {
        let whole = |v: f32| v.round().clamp(0.0, 100.0) as u8;
        let cpu = Line { percent: self.cpu.map(whole), high: self.holds[0].on };
        let memory = Line { percent: self.memory.map(|m| whole(part(m))), high: self.holds[1].on };
        match what {
            LoadShow::Off => None,
            LoadShow::Processor => Some(Load { cpu: Some(cpu), memory: None }),
            LoadShow::Memory => Some(Load { cpu: None, memory: Some(memory) }),
            LoadShow::Both => Some(Load { cpu: Some(cpu), memory: Some(memory) }),
        }
    }

    /// The tip: both, and the heat when it was just measured.
    pub fn words(&self) -> String {
        let gb = |b: u64| format!("{:.1}", b as f64 / (1u64 << 30) as f64);
        let mut lines = vec![format!("{} {}", tr("Processor"), self.show(LoadShow::Both).and_then(|l| l.cpu).unwrap_or_default().number())];
        if let Some((used, total)) = self.memory {
            lines.push(format!("{} {}", tr("Memory"), trf("{} of {} GB", &[&gb(used), &gb(total)])));
        }
        if let Some(c) = heat::last() {
            lines.push(format!("{} {c:.0} \u{B0}C", tr("Heat")));
        }
        lines.join("\n")
    }
}

impl Host {
    /// Starts or stops the readings: a dock came out, or the settings changed.
    pub(super) fn arm_load(&mut self) {
        let Some(b) = self.bars.first() else { return };
        let out = self.bars.iter().any(|b| b.hiding.place() == Place::Out);
        if self.cfg.load == LoadShow::Off || !out {
            self.meter = Meter::default();
            unsafe {
                let _ = KillTimer(Some(b.hwnd), TIMER_LOAD);
            }
            return;
        }
        if !self.meter.awake() {
            self.meter.read(sys::system_times(), sys::memory(), crate::ui::glide::now_ms());
        }
        unsafe {
            SetTimer(Some(b.hwnd), TIMER_LOAD, FIRST_MS, None);
        }
    }

    pub(super) fn on_load_timer(&mut self) {
        if self.cfg.load == LoadShow::Off || !self.bars.iter().any(|b| b.hiding.place() == Place::Out) {
            return self.arm_load();
        }
        let was = self.meter.show(self.cfg.load);
        self.meter.read(sys::system_times(), sys::memory(), crate::ui::glide::now_ms());
        unsafe {
            SetTimer(Some(self.bars[0].hwnd), TIMER_LOAD, EVERY_MS, None);
        }
        let now = self.meter.show(self.cfg.load);
        if let Some(l) = now.filter(|_| now != was) {
            for b in self.bars.iter_mut().filter(|b| b.hiding.place() == Place::Out) {
                b.set_load(&self.dev, &self.text, &self.theme, l);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shows_what_was_chosen_and_no_number_before_one_is_read() {
        let mut m = Meter::default();
        assert_eq!(m.show(LoadShow::Off), None);
        m.read(Some((0, 0)), (79, 100), 0);
        let l = m.show(LoadShow::Both).unwrap();
        assert_eq!((l.cpu.unwrap().percent, l.memory.unwrap().percent), (None, Some(79)), "never 0% for unknown");
        m.read(Some((77, 100)), (79, 100), 300);
        assert_eq!(m.show(LoadShow::Processor), Some(Load { cpu: Some(Line { percent: Some(23), high: false }), memory: None }));
        assert!(m.show(LoadShow::Memory).unwrap().cpu.is_none());
    }

    #[test]
    fn the_warning_waits_and_goes_the_same_way() {
        let mut h = Hold::default();
        for (high, now, on) in [(true, 0, false), (true, 9_000, false), (false, 9_500, false), (true, 10_000, false), (true, 20_000, true), (false, 21_000, true), (false, 30_000, true), (false, 31_000, false)] {
            h.step(high, now);
            assert_eq!(h.on, on, "at {now}");
        }
    }
}
