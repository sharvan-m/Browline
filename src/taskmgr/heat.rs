//! How warm the processor area is, from the thermal zones Windows reports.
//! Which zone that is differs from laptop to laptop, and many report ones
//! that never change, so the zone is chosen by how it behaves.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::i18n::tr;

/// The hottest Intel lets a laptop processor get (°C): "Max Operating
/// Temperature" of the Core 5 120U, and of nearly all it makes for laptops.
/// Near it the processor slows itself down.
const LIMIT: f32 = 100.0;
/// From here on it is warm, hot and very hot. A busy laptop is often hot
/// and well; very hot is the last ten degrees before the limit.
const WARM: f32 = LIMIT - 40.0;
const HOT: f32 = LIMIT - 20.0;
const VERY_HOT: f32 = LIMIT - 10.0;
/// What no zone in a running laptop measures.
const POSSIBLE: std::ops::RangeInclusive<f32> = 5.0..=LIMIT + 15.0;
/// A zone that never moved this far (°C) is not a measuring one.
const MOVES: f32 = 0.5;
/// After so many looks without any move there is nothing to wait for.
const PATIENCE: u32 = 30;

/// It has stayed very hot for this long (ms) before anything is said, may
/// dip this low (°C) meanwhile, and nothing is said again for an hour.
const STAYS_MS: u64 = 3 * 60_000;
const DIP: f32 = VERY_HOT - 4.0;
const QUIET_MS: u64 = 60 * 60_000;

/// Whether the message is on: only then is it read with Watch closed.
static SAYS: AtomicBool = AtomicBool::new(false);

pub fn set_says(on: bool) {
    SAYS.store(on, Ordering::Relaxed);
}

pub fn says() -> bool {
    SAYS.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Warmth {
    Cool,
    Warm,
    Hot,
    VeryHot,
}

impl Warmth {
    pub fn of(celsius: f32) -> Warmth {
        if celsius >= VERY_HOT {
            Warmth::VeryHot
        } else if celsius >= HOT {
            Warmth::Hot
        } else if celsius >= WARM {
            Warmth::Warm
        } else {
            Warmth::Cool
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Warmth::Cool => tr("Cool"),
            Warmth::Warm => tr("Warm"),
            Warmth::Hot => tr("Hot"),
            Warmth::VeryHot => tr("Very hot"),
        }
    }
}

/// One zone, as Windows' counters give it.
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    /// In tenths of a kelvin.
    pub tenths: f64,
    /// Not 0: the zone holds the processor back.
    pub reasons: f64,
    /// Below 100: it may only do so much (percent).
    pub allowed: f64,
}

impl Zone {
    fn celsius(&self) -> Option<f32> {
        let c = (self.tenths / 10.0 - 273.15) as f32;
        POSSIBLE.contains(&c).then_some(c)
    }
}

/// What is known of it now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heat {
    /// There are zones, but none has shown yet that it measures.
    Waiting,
    Known {
        celsius: f32,
        /// Windows slows the processor down because of it.
        slowed: bool,
    },
}

/// Finds the zone that measures.
#[derive(Default)]
pub struct Picker {
    /// The lowest and highest of each zone so far.
    seen: HashMap<String, (f32, f32)>,
    looks: u32,
}

impl Picker {
    /// The warmest of the zones that move: the processor is what gets warm
    /// first in a laptop. None: this one can't tell.
    pub fn look(&mut self, zones: &[Zone]) -> Option<Heat> {
        let mut best: Option<(f32, bool)> = None;
        let mut possible = false;
        for z in zones {
            let Some(c) = z.celsius() else { continue };
            possible = true;
            let (low, high) = self.seen.entry(z.name.clone()).or_insert((c, c));
            (*low, *high) = (low.min(c), high.max(c));
            if *high - *low >= MOVES && best.is_none_or(|(b, _)| c > b) {
                best = Some((c, z.reasons > 0.0 || z.allowed < 100.0));
            }
        }
        self.looks = self.looks.saturating_add(1);
        match best {
            Some((celsius, slowed)) => Some(Heat::Known { celsius, slowed }),
            None if possible && self.looks < PATIENCE => Some(Heat::Waiting),
            None => None,
        }
    }
}

/// Whether to say that it stays very hot.
#[derive(Default)]
pub struct HeatWatch {
    since: Option<u64>,
    said_at: Option<u64>,
}

impl HeatWatch {
    /// One look at it: whether to say so now.
    pub fn step(&mut self, celsius: f32, now: u64) -> bool {
        if celsius < DIP || self.since.is_none() && celsius < VERY_HOT {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now.saturating_sub(since) < STAYS_MS || self.said_at.is_some_and(|t| now.saturating_sub(t) < QUIET_MS) {
            return false;
        }
        self.said_at = Some(now);
        true
    }
}

/// The last reading and when: Watch's, for the dock's tip too.
static LAST: std::sync::Mutex<Option<(f32, u64)>> = std::sync::Mutex::new(None);

pub fn note(celsius: f32) {
    if let Ok(mut l) = LAST.lock() {
        *l = Some((celsius, crate::ui::glide::now_ms()));
    }
}

/// The heat, if it was read just now.
pub fn last() -> Option<f32> {
    let (c, at) = (*LAST.lock().ok()?)?;
    (crate::ui::glide::now_ms().saturating_sub(at) < 15_000).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str, celsius: f64) -> Zone {
        Zone { name: name.into(), tenths: (celsius + 273.15) * 10.0, reasons: 0.0, allowed: 100.0 }
    }

    fn degrees(h: Option<Heat>) -> Option<i32> {
        match h {
            Some(Heat::Known { celsius, .. }) => Some(celsius.round() as i32),
            _ => None,
        }
    }

    #[test]
    fn the_zone_that_moves_is_the_one() {
        // As on the laptop this was made on.
        let mut p = Picker::default();
        let at = |c| [zone("THM2", 35.05), zone("THRM", c), zone("TZ00", 27.85)];
        assert_eq!(p.look(&at(77.05)), Some(Heat::Waiting), "nothing has moved yet: no number");
        assert_eq!(degrees(p.look(&at(79.05))), Some(79));
        assert_eq!(degrees(p.look(&at(79.05))), Some(79), "still, once it has moved");
    }

    #[test]
    fn a_hotter_zone_that_never_moves_is_no_measure() {
        let mut p = Picker::default();
        p.look(&[zone("stuck", 99.0), zone("cpu", 50.0)]);
        assert_eq!(degrees(p.look(&[zone("stuck", 99.0), zone("cpu", 53.0)])), Some(53));
    }

    #[test]
    fn without_a_usable_zone_there_is_nothing() {
        assert_eq!(Picker::default().look(&[]), None);
        // 0 K, and far more than anything takes.
        let mut p = Picker::default();
        for i in 0..3 {
            assert_eq!(p.look(&[zone("a", -273.15 + i as f64), zone("b", 200.0 + i as f64)]), None);
        }
    }

    #[test]
    fn zones_that_never_move_are_given_up() {
        let mut p = Picker::default();
        let looks: Vec<_> = (0..PATIENCE).map(|_| p.look(&[zone("a", 27.85)])).collect();
        assert!(looks[..PATIENCE as usize - 1].iter().all(|h| *h == Some(Heat::Waiting)));
        assert_eq!(looks[PATIENCE as usize - 1], None);
        assert_eq!(degrees(p.look(&[zone("a", 31.0)])), Some(31), "it does measure, after all");
    }

    #[test]
    fn it_tells_when_windows_slows_the_processor() {
        let slowed = |reasons, allowed| {
            let mut p = Picker::default();
            p.look(&[zone("cpu", 90.0)]);
            matches!(p.look(&[Zone { reasons, allowed, ..zone("cpu", 95.0) }]), Some(Heat::Known { slowed: true, .. }))
        };
        assert!(!slowed(0.0, 100.0));
        assert!(slowed(1.0, 100.0) && slowed(0.0, 70.0));
    }

    #[test]
    fn words_for_it() {
        let words = [40.0, 60.0, 79.9, 80.0, 89.0, 90.0, 104.0].map(Warmth::of);
        use Warmth::*;
        assert_eq!(words, [Cool, Warm, Warm, Hot, Hot, VeryHot, VeryHot]);
    }

    #[test]
    fn it_says_so_after_minutes_and_at_most_once_an_hour() {
        const MIN: u64 = 60_000;
        let mut w = HeatWatch::default();
        let said: Vec<u64> = (0..130).filter(|&m| w.step(94.0, m * MIN)).collect();
        assert_eq!(said, [3, 63, 123]);
        // A short peak says nothing, a small dip doesn't start over.
        let mut w = HeatWatch::default();
        assert!([94.0, 92.0, 70.0, 95.0, 95.0].into_iter().zip(0..).all(|(c, m)| !w.step(c, m * MIN)));
        let mut w = HeatWatch::default();
        let said: Vec<bool> = [91.0, 88.0, 92.0, 89.0].into_iter().zip(0..).map(|(c, m)| w.step(c, m * MIN)).collect();
        assert_eq!(said, [false, false, false, true]);
        // Hot is not very hot.
        let mut w = HeatWatch::default();
        assert!((0..60).all(|m| !w.step(89.0, m * MIN)));
    }
}
