//! The battery when the charger goes in or out: how full, and how long still,
//! as far as Windows says.

use windows::Win32::System::Power::{CallNtPowerInformation, GetSystemPowerStatus, SYSTEM_BATTERY_STATE, SYSTEM_POWER_STATUS, SystemBatteryState};

use super::system::battery_from;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Power {
    pub percent: u8,
    pub plugged: bool,
    /// The battery fills. Plugged in, some PCs stop before it is full.
    pub charging: bool,
    /// Minutes until it stops charging, or until it is empty.
    pub minutes: Option<u32>,
    /// Where charging stops, in percent.
    pub stop: u8,
}

/// A longer time than this is no real answer.
const MOST_MINUTES: u32 = 24 * 60;

/// From the charge now to `stop` percent of `max`, at `rate` an hour.
fn minutes_to(stop: u8, max: u32, now: u32, rate: i32) -> Option<u32> {
    let rate = u64::try_from(rate).ok().filter(|r| *r > 0)?;
    let goal = u64::from(max) * u64::from(stop) / 100;
    let left = goal.checked_sub(u64::from(now)).filter(|l| *l > 0)?;
    let min = u32::try_from((left * 60).div_ceil(rate)).ok()?;
    (min <= MOST_MINUTES).then_some(min)
}

/// Where this battery stops charging: many laptops can be told to stop at 80%
/// or so, and Windows doesn't say. Seen from it having stopped.
#[derive(Default)]
pub struct Stop {
    at: Option<u8>,
    charging: Option<bool>,
}

impl Stop {
    fn see(&mut self, percent: u8, plugged: bool, charging: bool) {
        if !plugged {
            self.charging = None;
            return;
        }
        if charging {
            // Past it: it goes on after all.
            self.at = self.at.filter(|a| percent <= *a);
        } else if percent < 98 && (self.charging == Some(true) || self.at.is_none_or(|a| percent > a)) {
            self.at = Some(percent);
        }
        self.charging = Some(charging);
    }

    /// The battery now; none on a PC without one.
    pub fn read(&mut self) -> Option<Power> {
        let mut s = SYSTEM_POWER_STATUS::default();
        unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
        let (percent, plugged) = battery_from(s.BatteryFlag, s.BatteryLifePercent, s.ACLineStatus)?;
        let mut b = SYSTEM_BATTERY_STATE::default();
        let size = size_of::<SYSTEM_BATTERY_STATE>() as u32;
        let known = unsafe { CallNtPowerInformation(SystemBatteryState, None, 0, Some((&raw mut b).cast()), size) }.is_ok();
        let charging = plugged && known && b.Charging != 0;
        if known {
            self.see(percent, plugged, charging);
        }
        let stop = self.at.unwrap_or(100);
        let minutes = if charging {
            minutes_to(stop, b.MaxCapacity, b.RemainingCapacity, b.Rate as i32)
        } else if plugged {
            None
        } else {
            // Windows' own estimate; all ones while it has none.
            Some(s.BatteryLifeTime).filter(|t| *t != u32::MAX).map(|t| t / 60).filter(|m| (1..=2 * MOST_MINUTES).contains(m))
        };
        Some(Power { percent, plugged, charging, minutes, stop })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_given_only_for_a_real_rate() {
        assert_eq!(minutes_to(100, 40_000, 20_000, 40_000), Some(30));
        assert_eq!(minutes_to(80, 40_000, 20_000, 40_000), Some(18));
        assert_eq!(minutes_to(100, 40_000, 20_000, 0), None);
        assert_eq!(minutes_to(100, 40_000, 20_000, i32::MIN), None);
        assert_eq!(minutes_to(100, 40_000, 40_000, 40_000), None);
        assert_eq!(minutes_to(100, 40_000, 1_000, 10), None, "days are no answer");
    }

    #[test]
    fn a_battery_kept_at_a_limit_is_noticed_and_forgotten_when_it_goes_on() {
        let mut s = Stop::default();
        s.see(79, true, false);
        assert_eq!(s.at, Some(79));
        // Unplugged and in again a little lower: it stops where it did.
        s.see(76, false, false);
        s.see(76, true, false);
        assert_eq!(s.at, Some(79));
        s.see(80, true, true);
        assert_eq!(s.at, None);
        s.see(80, true, false);
        assert_eq!(s.at, Some(80));
        // Told to stop earlier.
        s.see(50, true, true);
        s.see(60, true, false);
        assert_eq!(s.at, Some(60));
        let mut full = Stop::default();
        full.see(100, true, false);
        assert_eq!(full.at, None);
    }

    #[test]
    #[ignore = "reads this PC's battery"]
    fn live_battery() {
        println!("{:?}", Stop::default().read());
    }
}
