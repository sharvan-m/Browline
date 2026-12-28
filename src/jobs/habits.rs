//! Habits: jobs that happen by themselves, each time something does. The
//! user typed every one, sees them all in Settings, and can pause them.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetLocalTime;

use super::Job;
use crate::calendar::dates::Day;
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::{kept, log, net};

const DAY_MIN: i64 = 24 * 60;
/// Enough for anyone, and few enough to look through.
pub const MOST: usize = 40;
/// A PC that slept through the time still does it, but not hours later.
const LATE: i64 = 10;
/// The clock can be set, and a PC can sleep: it looks again this often.
const LOOK: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Days {
    Every,
    Weekdays,
    Weekend,
    /// One day of the week; 0 is Monday.
    On(u8),
    /// That one day only, by its number: no habit, just once.
    Once(i64),
}

impl Days {
    pub fn has(self, day: i64) -> bool {
        let weekday = Day::from_number(day).weekday();
        match self {
            Days::Every => true,
            Days::Weekdays => weekday < 5,
            Days::Weekend => weekday >= 5,
            Days::On(d) => d == weekday,
            Days::Once(d) => d == day,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum When {
    /// A minute of the day.
    At { minute: u16, days: Days },
    Headphones,
    /// The battery falls below so many percent.
    BatteryBelow(u8),
    /// The charger goes in, or out.
    Plugged(bool),
}

impl When {
    pub fn say(self) -> String {
        match self {
            When::At { minute, days } => {
                let time = format!("{:02}:{:02}", minute / 60, minute % 60);
                match days {
                    Days::Every => trf("Every day at {}", &[&time]),
                    Days::Weekdays => trf("Monday to Friday at {}", &[&time]),
                    Days::Weekend => trf("Saturday and Sunday at {}", &[&time]),
                    // 5 January 1970 was a Monday.
                    Days::Once(d) => match d - now().div_euclid(DAY_MIN) {
                        0 => trf("Today at {}", &[&time]),
                        1 => trf("Tomorrow at {}", &[&time]),
                        _ => trf("{} at {}", &[&Day::from_number(d).text("dddd"), &time]),
                    },
                    Days::On(d) => trf("{} at {}", &[&Day::from_number(4 + i64::from(d % 7)).text("dddd"), &time]),
                }
            }
            When::Headphones => tr("When headphones connect").into(),
            When::BatteryBelow(n) => trf("When the battery falls below {}%", &[&n]),
            When::Plugged(true) => tr("When the charger goes in").into(),
            When::Plugged(false) => tr("When the charger comes out").into(),
        }
    }

    pub fn glyph(self) -> char {
        match self {
            When::At { .. } => '\u{E916}',
            When::Headphones => '\u{E7F6}',
            When::BatteryBelow(_) => '\u{E851}',
            When::Plugged(_) => '\u{E945}',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Habit {
    pub when: When,
    pub jobs: Vec<Job>,
    #[serde(default)]
    pub paused: bool,
}

/// Something that happened.
#[derive(Clone, Copy, Debug)]
pub enum Now {
    /// The minutes since 1970 between which the clock went on.
    Time { after: i64, now: i64 },
    Headphones,
    Battery { before: u8, now: u8 },
    Plugged(bool),
}

/// The habits it sets off. What always asks first is left out, even where
/// the file says so.
fn due(list: &[Habit], n: Now) -> Vec<Habit> {
    let hit = |w: When| match (w, n) {
        (When::At { minute, days }, Now::Time { after, now }) => (after.max(now - LATE) + 1..=now).any(|t| {
            t.rem_euclid(DAY_MIN) == i64::from(minute) && days.has(t.div_euclid(DAY_MIN))
        }),
        (When::Headphones, Now::Headphones) => true,
        (When::BatteryBelow(p), Now::Battery { before, now }) => before >= p && now < p,
        (When::Plugged(a), Now::Plugged(b)) => a == b,
        _ => false,
    };
    let mut out: Vec<Habit> = list.iter().filter(|h| !h.paused && hit(h.when)).cloned().collect();
    out.iter_mut().for_each(|h| h.jobs.retain(|j| !j.asks()));
    out.retain(|h| !h.jobs.is_empty());
    out
}

/// Something for one day whose time is over.
fn over(h: &Habit, now: i64) -> bool {
    matches!(h.when, When::At { minute, days: Days::Once(d) } if d * DAY_MIN + i64::from(minute) <= now)
}

#[derive(Default)]
struct Store {
    list: Vec<Habit>,
    file: Option<PathBuf>,
    tx: Option<EventSender>,
    /// The time looked at last.
    looked: i64,
    battery: Option<u8>,
}

static STORE: Mutex<Store> = Mutex::new(Store { list: Vec::new(), file: None, tx: None, looked: 0, battery: None });
/// Counts changes: a wait begun before the last one is over.
static WAIT: AtomicU64 = AtomicU64::new(0);

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    f(&mut STORE.lock().unwrap_or_else(|e| e.into_inner()))
}

fn now() -> i64 {
    crate::calendar::remind::now()
}

pub fn load(file: PathBuf, tx: EventSender) {
    with(|s| {
        *s = Store { list: kept::load(&file), file: Some(file), tx: Some(tx), looked: now(), battery: None };
        s.list.retain(|h| !over(h, s.looked));
        s.wait();
    });
}

pub fn all() -> Vec<Habit> {
    with(|s| s.list.clone())
}

/// False when there are too many already.
pub fn add(when: When, jobs: Vec<Job>) -> bool {
    with(|s| {
        if s.list.len() >= MOST {
            return false;
        }
        s.list.push(Habit { when, jobs, paused: false });
        s.changed();
        true
    })
}

pub fn pause(i: usize, paused: bool) {
    with(|s| {
        if let Some(h) = s.list.get_mut(i) {
            h.paused = paused;
            s.changed();
        }
    });
}

pub fn remove(i: usize) {
    with(|s| {
        if i < s.list.len() {
            s.list.remove(i);
            s.changed();
        }
    });
}

/// The clock went on: those whose time has come.
pub fn on_time() -> Vec<Habit> {
    with(|s| {
        let now = now();
        let got = due(&s.list, Now::Time { after: s.looked, now });
        s.looked = now;
        let before = s.list.len();
        s.list.retain(|h| !over(h, now));
        if s.list.len() < before { s.changed() } else { s.wait() }
        got
    })
}

pub fn on_headphones() -> Vec<Habit> {
    with(|s| due(&s.list, Now::Headphones))
}

/// One waits for headphones: the island then listens for them.
pub fn wants_headphones() -> bool {
    with(|s| s.list.iter().any(|h| h.when == When::Headphones))
}

pub fn on_plug(plugged: bool) -> Vec<Habit> {
    with(|s| due(&s.list, Now::Plugged(plugged)))
}

/// The first number after a start only says where it stands.
pub fn on_battery(percent: u8) -> Vec<Habit> {
    with(|s| match s.battery.replace(percent) {
        Some(before) => due(&s.list, Now::Battery { before, now: percent }),
        None => Vec::new(),
    })
}

impl Store {
    fn changed(&mut self) {
        self.looked = now();
        self.wait();
        let Some(file) = &self.file else { return };
        if let Err(e) = kept::save(file, &self.list) {
            log::debug(&format!("keeping the habits failed: {e}"));
        }
    }

    /// Waits for the next time in the background; without one, no thread.
    fn wait(&self) {
        let run = WAIT.fetch_add(1, Ordering::Relaxed) + 1;
        let times: Vec<Habit> = self.list.iter().filter(|h| !h.paused && matches!(h.when, When::At { .. })).cloned().collect();
        let (Some(tx), false) = (self.tx.clone(), times.is_empty()) else { return };
        let mut after = self.looked;
        net::spawn("habits", move || {
            while WAIT.load(Ordering::Relaxed) == run {
                let now = now();
                if !due(&times, Now::Time { after, now }).is_empty() {
                    tx.send(AppEvent::HabitTime);
                    return;
                }
                after = now;
                let t = unsafe { GetLocalTime() };
                let to_minute = Duration::from_millis(crate::taskbar::clock::ms_to_next_minute(t.wSecond, t.wMilliseconds).into());
                std::thread::sleep(to_minute.min(LOOK));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn habit(when: When) -> Habit {
        Habit { when, jobs: vec![Job::NightLight(true)], paused: false }
    }

    #[test]
    fn a_time_comes_once_on_its_days_and_not_hours_late() {
        // A Monday.
        let day = 20_794 * DAY_MIN;
        let at = |h: i64, m: i64| day + h * 60 + m;
        let nine = [habit(When::At { minute: 9 * 60, days: Days::Weekdays })];
        let hits = |after, now| due(&nine, Now::Time { after, now }).len();
        assert_eq!((hits(at(8, 59), at(9, 0)), hits(at(9, 0), at(9, 1))), (1, 0));
        assert_eq!(hits(at(8, 0), at(9, 5)), 1, "it woke a little late");
        assert_eq!(hits(at(8, 0), at(11, 0)), 0, "too late");
        assert_eq!(hits(at(8, 59) + 5 * DAY_MIN, at(9, 0) + 5 * DAY_MIN), 0, "a Saturday");
        // Day 4 was a Monday.
        assert!(Days::Weekend.has(4 + 6) && !Days::On(4).has(4 + 3) && Days::On(4).has(4 + 4));
    }

    #[test]
    fn once_is_once() {
        let day = 20_794;
        let ten = habit(When::At { minute: 1320, days: Days::Once(day) });
        let hits = |d: i64| due(&[ten.clone()], Now::Time { after: d * DAY_MIN + 1319, now: d * DAY_MIN + 1320 }).len();
        assert_eq!((hits(day - 1), hits(day), hits(day + 1)), (0, 1, 0));
        let at = |m: i64| over(&ten, day * DAY_MIN + m);
        assert!(!at(1319) && at(1320) && at(5000));
        assert!(!over(&habit(When::At { minute: 0, days: Days::Every }), i64::MAX));
        let today = now().div_euclid(DAY_MIN);
        let say = |d| When::At { minute: 1320, days: Days::Once(d) }.say();
        assert_eq!((say(today).as_str(), say(today + 1).as_str()), ("Today at 22:00", "Tomorrow at 22:00"));
    }

    #[test]
    fn the_battery_counts_when_it_falls_past_the_mark() {
        let low = [habit(When::BatteryBelow(20))];
        let hits = |before, now| due(&low, Now::Battery { before, now }).len();
        assert_eq!((hits(20, 19), hits(25, 18), hits(19, 18), hits(18, 30), hits(21, 20)), (1, 1, 0, 0, 0));
    }

    #[test]
    fn paused_ones_rest_and_what_asks_first_never_runs() {
        let mut h = habit(When::Plugged(true));
        assert_eq!(due(&[h.clone()], Now::Plugged(true)).len(), 1);
        assert!(due(&[h.clone()], Now::Plugged(false)).is_empty() && due(&[h.clone()], Now::Headphones).is_empty());
        h.jobs = vec![Job::ShutDown, Job::Mute(true)];
        assert_eq!(due(&[h.clone()], Now::Plugged(true))[0].jobs, [Job::Mute(true)]);
        h.jobs = vec![Job::ShutDown];
        assert!(due(&[h.clone()], Now::Plugged(true)).is_empty());
        h = Habit { paused: true, ..habit(When::Plugged(true)) };
        assert!(due(&[h], Now::Plugged(true)).is_empty());
    }

    #[test]
    fn they_are_kept_as_they_were() {
        let file = kept::test_file("habits");
        let list = vec![
            habit(When::At { minute: 1320, days: Days::On(4) }),
            Habit { when: When::Headphones, jobs: vec![Job::Open { id: "a.b".into(), name: "Music".into() }, Job::Volume(30)], paused: true },
        ];
        kept::save(&file, &list).unwrap();
        assert_eq!(kept::load::<Vec<Habit>>(&file), list);
        std::fs::remove_file(file).unwrap();
        assert!(When::At { minute: 605, days: Days::Every }.say().contains("10:05"));
    }
}
