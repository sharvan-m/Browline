//! Does the jobs, on a thread of its own, and remembers how it was before.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{CloseHandle, HANDLE, LPARAM, LUID, WPARAM};
use windows::Win32::Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{EWX_REBOOT, EWX_SHUTDOWN, EXIT_WINDOWS_FLAGS, ExitWindowsEx, LockWorkStation, SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_CLOSE, WM_SETTINGCHANGE};
use windows::core::w;

use super::Job;
use crate::controls::audio::Audio;
use crate::controls::display::Display;
use crate::controls::radios::{Kind, Radios};
use crate::controls::{nightlight, registry, system};
use crate::events::{AppEvent, EventSender};
use crate::search::running;
use crate::taskbar::winwatch;
use crate::{log, net};

/// What came of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Did {
    pub done: Vec<Job>,
    /// These put it back.
    pub undo: Vec<Job>,
    pub failed: Vec<Job>,
    /// The habit's own words, when it was one.
    pub habit: Option<String>,
    /// It was itself an undo.
    pub back: bool,
}

/// Between two apps opened at once, so that they come up in order.
const NEXT_APP: Duration = Duration::from_millis(400);

/// The clicks and keys: `AppEvent::Did` comes when it is done.
pub fn go(jobs: Vec<Job>, habit: Option<String>, back: bool, tx: EventSender) {
    net::spawn("jobs", move || {
        let mut did = Did { habit, back, ..Did::default() };
        let mut hands = Hands { tx: tx.clone(), audio: None, display: None, radios: None };
        for (i, j) in jobs.iter().enumerate() {
            if i > 0 && matches!(j, Job::Open { .. }) {
                std::thread::sleep(NEXT_APP);
            }
            match hands.run(j) {
                Ok(before) => {
                    did.undo.extend(before);
                    did.done.push(j.clone());
                }
                Err(e) => {
                    // The job's kind only: an app's name is the user's.
                    log::debug(&format!("a typed job failed: {e}"));
                    did.failed.push(j.clone());
                }
            }
        }
        // The last one first, to end where it began.
        did.undo.reverse();
        tx.send(AppEvent::Did(did));
    });
}

struct Hands {
    tx: EventSender,
    audio: Option<Audio>,
    display: Option<Display>,
    radios: Option<Radios>,
}

type Done = Result<Option<Job>, String>;

fn percent(f: f32) -> u8 {
    (f.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// `by` more or less than `now`, in percent.
fn moved(now: u8, by: i8) -> u8 {
    (i16::from(now) + i16::from(by)).clamp(0, 100) as u8
}

impl Hands {
    fn audio(&mut self) -> Result<&Audio, String> {
        if self.audio.is_none() {
            self.audio = Audio::new().ok();
        }
        self.audio.as_ref().ok_or_else(|| "no sound device".into())
    }

    fn volume(&mut self, to: impl Fn(u8) -> u8) -> Done {
        let a = self.audio()?;
        let (now, muted) = a.volume().ok_or("no sound device")?;
        let now = percent(now);
        a.set_volume(f32::from(to(now)) / 100.0).map_err(|e| e.message().to_string())?;
        Ok(Some(if muted { Job::Mute(true) } else { Job::Volume(now) }))
    }

    fn brightness(&mut self, to: impl Fn(u8) -> u8) -> Done {
        let d = self.display.get_or_insert_with(Display::new);
        let now = percent(d.brightness().ok_or("no screen whose brightness can change")?);
        if d.set_brightness(f32::from(to(now)) / 100.0) { Ok(Some(Job::Brightness(now))) } else { Err("the screen refused".into()) }
    }

    fn radio(&mut self, k: Kind, on: bool) -> Done {
        let r = self.radios.get_or_insert_with(Radios::new);
        let (wifi, bt) = r.states();
        let now = if k == Kind::Wifi { wifi } else { bt }.ok_or("not in this PC")?;
        r.set(k, on).map_err(|e| e.message().to_string())?;
        // Going back to Wi-Fi off asks first: it is no undo.
        let make = if k == Kind::Wifi { Job::Wifi } else { Job::Bluetooth };
        Ok((now != on).then(|| make(now)).filter(|j| !j.asks()))
    }

    fn run(&mut self, j: &Job) -> Done {
        let win = |r: windows::core::Result<()>| r.map_err(|e| e.message().to_string());
        match j {
            Job::Volume(v) => self.volume(|_| *v),
            Job::VolumeBy(by) => self.volume(|now| moved(now, *by)),
            Job::Mute(on) => {
                let a = self.audio()?;
                let was = a.volume().map(|(_, m)| m);
                win(a.set_speaker_mute(*on))?;
                Ok(was.filter(|w| w != on).map(Job::Mute))
            }
            Job::Mic(on) => {
                let a = self.audio()?;
                let was = a.mic_muted();
                win(a.set_mic_mute(*on))?;
                Ok(was.filter(|w| w != on).map(Job::Mic))
            }
            Job::Brightness(v) => self.brightness(|_| *v),
            Job::BrightnessBy(by) => self.brightness(|now| moved(now, *by)),
            Job::Wifi(on) => self.radio(Kind::Wifi, *on),
            Job::Bluetooth(on) => self.radio(Kind::Bluetooth, *on),
            Job::NightLight(on) => {
                let was = nightlight::read();
                if was != Some(*on) {
                    nightlight::set(*on)?;
                }
                Ok(was.filter(|w| w != on).map(Job::NightLight))
            }
            Job::Saver(on) => {
                let was = system::energy_saver();
                system::set_energy_saver(*on)?;
                Ok(was.filter(|w| w != on).map(Job::Saver))
            }
            Job::Dark(on) => dark(*on),
            Job::Open { id, name } => {
                running::go_to(id, name);
                Ok(None)
            }
            Job::Close { id, name } => close(id, name),
            Job::Timer(_) | Job::Remind { .. } | Job::PlayPause | Job::Next | Job::Previous | Job::Shot => {
                // The island's own tabs do these.
                self.tx.send(AppEvent::Job(j.clone()));
                Ok(match j {
                    Job::PlayPause => Some(Job::PlayPause),
                    _ => None,
                })
            }
            Job::Lock => win(unsafe { LockWorkStation() }).map(|()| None),
            Job::Sleep => {
                if unsafe { SetSuspendState(0, 0, 0) } != 0 {
                    Ok(None)
                } else {
                    Err("Windows didn't sleep".into())
                }
            }
            Job::Restart => leave(EWX_REBOOT),
            Job::ShutDown => leave(EWX_SHUTDOWN),
            Job::Later(job, m) => {
                later((**job).clone(), *m, self.tx.clone());
                Ok(Some(Job::Cancel))
            }
            Job::Cancel => {
                LATER.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            }
        }
    }
}

/// Counts those begun and cancelled: only the last one still counts.
static LATER: AtomicU64 = AtomicU64::new(0);

fn later(job: Job, minutes: u32, tx: EventSender) {
    let run = LATER.fetch_add(1, Ordering::Relaxed) + 1;
    net::spawn("jobs-later", move || {
        // By the clock: a PC that slept must not shut down hours later.
        let mut last = Instant::now();
        let at = SystemTime::now() + Duration::from_secs(60) * minutes;
        let mut told = false;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if LATER.load(Ordering::Relaxed) != run {
                return;
            }
            match step(at.duration_since(SystemTime::now()).map(|d| d.as_secs() as i64).unwrap_or_else(|e| -(e.duration().as_secs() as i64)), told) {
                Step::Wait => {}
                Step::Tell => {
                    told = true;
                    // After a sleep there is still a whole minute to stop it.
                    last = Instant::now() + Duration::from_secs(if minutes > 1 { 60 } else { 0 });
                    tx.send(AppEvent::Soon(job.clone()));
                }
                Step::Go if Instant::now() < last => {}
                Step::Go => break,
                Step::Late => return log::debug("a job for later came too late: left out"),
            }
        }
        go(vec![job], None, false, tx);
    });
}

#[derive(Debug, PartialEq)]
enum Step {
    Wait,
    /// The message with a way out.
    Tell,
    Go,
    Late,
}

/// `left`: seconds until its time.
fn step(left: i64, told: bool) -> Step {
    match (left, told) {
        (..=-600, _) => Step::Late,
        (..=60, false) => Step::Tell,
        (..=0, true) => Step::Go,
        _ => Step::Wait,
    }
}

/// Windows' own dark or light colours, as its Settings change them.
fn dark(on: bool) -> Done {
    const KEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let was = registry::read_number(KEY, w!("AppsUseLightTheme")).map(|v| v == 0);
    for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
        registry::write_number(KEY, name, u32::from(!on))?;
    }
    let what = w!("ImmersiveColorSet");
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG, 200, None);
    }
    Ok(was.filter(|w| *w != on).map(Job::Dark))
}

/// Asks its windows to close, as their × does: it can still ask to save.
fn close(id: &str, name: &str) -> Done {
    let all = winwatch::enum_tasks();
    let mine = running::windows_of(&all, &running::app_keys(id), name);
    if mine.is_empty() {
        return Err("no window open".into());
    }
    for w in mine {
        unsafe {
            let _ = PostMessageW(Some(windows::Win32::Foundation::HWND(w.hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    Ok(None)
}

/// Restarts or shuts down, never by force: an app with something unsaved
/// can still say so.
fn leave(how: EXIT_WINDOWS_FLAGS) -> Done {
    may_shut_down().map_err(|e| e.message().to_string())?;
    unsafe { ExitWindowsEx(how, SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_FLAG_PLANNED) }.map_err(|e| e.message().to_string())?;
    Ok(None)
}

/// Windows wants every program to say that it means it.
fn may_shut_down() -> windows::core::Result<()> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)?;
        let mut id = LUID::default();
        let done = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut id).and_then(|()| {
            let one = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, false, Some(&one), 0, None, None)
        });
        let _ = CloseHandle(token);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_for_later_tells_first_and_never_comes_hours_late() {
        assert_eq!((step(61, false), step(60, false), step(30, true), step(0, true)), (Step::Wait, Step::Tell, Step::Wait, Step::Go));
        // The PC slept through it.
        assert_eq!((step(-5, false), step(-3600, false), step(-3600, true)), (Step::Tell, Step::Late, Step::Late));
    }

    #[test]
    fn steps_stay_between_nothing_and_full() {
        assert_eq!((moved(50, 10), moved(95, 10), moved(5, -10)), (60, 100, 0));
        assert_eq!((percent(0.304), percent(2.0)), (30, 100));
    }
}
