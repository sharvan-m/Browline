//! Three fingers on the touchpad open the switcher: sliding on chooses,
//! lifting them switches. Windows' own three-finger swipes rest meanwhile
//! (see `swipes`). Where they are on all the same, nothing is taken here, so
//! there are never two switchers. Windows has one setting for all four ways,
//! so what its swipes down and up did is done here (see `home`).
//!
//! A thread of its own hears the touchpad (raw input), and only while a
//! swipe is ours: otherwise it sleeps until the settings change.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, HidP_GetCaps, HidP_GetUsageValue, HidP_GetUsages, HidP_GetValueCaps, HidP_Input, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_NOTIFY, KEY_QUERY_VALUE, REG_NOTIFY_CHANGE_LAST_SET, RegCloseKey, RegNotifyChangeKeyValue,
    RegOpenKeyExW,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, INFINITE};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
    RIDI_PREPARSEDDATA, RIM_TYPEHID, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE,
    PeekMessageW, PostThreadMessageW, QS_ALLINPUT, WM_INPUT, WM_QUIT,
};
use windows::core::{PCWSTR, w};

use super::keys::{LINE, Say};
use super::swipes::{self, KEY, setting};
use crate::log;
use crate::ui::glide::now_ms;

/// Which three-finger swipes are ours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Ways {
    /// Set to nothing in Windows: they open the switcher.
    sideways: bool,
    /// Windows showed the desktop and Task View for them until we switched
    /// its swipes off.
    up: bool,
    down: bool,
}

/// Windows' choices for all four ways: its usual ones, and with virtual
/// desktops to the sides. Both have Task View up and the desktop down.
const APPS: u32 = 1;
const DESKTOPS: u32 = 2;
/// Each way has its own.
const EACH: u32 = 0xFFFF;
const TASK_VIEW: u32 = 2;
const DESKTOP: u32 = 3;

/// `get` reads one of the touchpad's settings; 0 is "Nothing". `was`: what
/// the one for all was before we switched it off, if we did.
fn ways(get: impl Fn(PCWSTR) -> Option<u32>, was: Option<Option<u32>>) -> Ways {
    let nothing = |v| get(v) == Some(0);
    let none = nothing(w!("ThreeFingerSlideEnabled"));
    let (up, down) = match was.filter(|_| none) {
        Some(None | Some(APPS | DESKTOPS)) => (true, true),
        Some(Some(EACH)) => (get(w!("ThreeFingerUp")) == Some(TASK_VIEW), get(w!("ThreeFingerDown")) == Some(DESKTOP)),
        _ => (false, false),
    };
    Ways { sideways: none || nothing(w!("ThreeFingerLeft")) && nothing(w!("ThreeFingerRight")), up, down }
}

/// This far (of the pad's width) and it is a swipe.
const OPENS: f32 = 0.03;
/// Down or up it takes more: three fingers often sink a little.
const TURNS_UP: f32 = 0.05;
/// From one window to the next.
const STEP: f32 = 0.055;
/// So much of a step, and the next one is chosen. More than half: resting
/// between two, the choice doesn't flicker.
const TURN: f32 = 0.6;
/// So long after it opened (ms) sliding on doesn't count: a quick swipe goes
/// one window on, however far it is.
const FLICK_MS: u64 = 150;
/// A pad can lose a finger for a moment or two.
const LOST: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Out {
    /// `back`: to the left.
    Open { back: bool },
    Step { back: bool },
    /// The fingers were lifted.
    Commit,
    Cancel,
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Track {
    #[default]
    Idle,
    /// Three fingers lie there, since this place.
    Three(f32, f32),
    /// It is open; the last step was made here.
    Open(f32),
    /// A finger is missing for so many moments: lifted, or only lost for one.
    Fewer(f32, u8),
    /// Something else, until every finger is lifted.
    Over,
}

impl Track {
    /// It is open, but sliding on that way leads nowhere: turning round
    /// counts from here.
    fn hold(&mut self, n: usize, x: f32, held: impl Fn(bool) -> bool) {
        if let Track::Open(at) = self
            && n == 3
            && held(x < *at)
        {
            *at = x;
        }
    }

    /// How far on the way to the next window the fingers are (back: less
    /// than 0).
    fn lean(&self, x: f32) -> f32 {
        if let Track::Open(at) = self { (x - at) / STEP } else { 0.0 }
    }

    /// `n` fingers are down, their middle at `x`, `y` (of the pad's width,
    /// from the top left).
    fn feed(&mut self, n: usize, x: f32, y: f32, ways: Ways) -> Option<Out> {
        match (*self, n) {
            (Track::Open(_) | Track::Fewer(..), 0) => {
                *self = Track::Idle;
                return Some(Out::Commit);
            }
            (Track::Open(at), 1 | 2) => *self = Track::Fewer(at, 1),
            (Track::Fewer(at, n), 1 | 2) if n < LOST => *self = Track::Fewer(at, n + 1),
            (Track::Fewer(..), 1 | 2) => {
                *self = Track::Over;
                return Some(Out::Commit);
            }
            (Track::Fewer(at, _), 3) => *self = Track::Open(at),
            (_, 0) => *self = Track::Idle,
            (Track::Idle, 3) => *self = Track::Three(x, y),
            (Track::Idle, 1 | 2) | (Track::Over, _) => {}
            (Track::Three(sx, sy), 3) => {
                let (dx, dy) = (x - sx, y - sy);
                let sideways = dx.abs() > dy.abs();
                if dx.abs().max(dy.abs()) < if sideways { OPENS } else { TURNS_UP } {
                    return None;
                }
                if sideways && ways.sideways {
                    *self = Track::Open(x);
                    return Some(Out::Open { back: dx < 0.0 });
                }
                *self = Track::Over;
                return match (sideways, dy < 0.0) {
                    (false, true) if ways.up => Some(Out::Up),
                    (false, false) if ways.down => Some(Out::Down),
                    _ => None,
                };
            }
            (Track::Open(at), 3) => {
                let d = x - at;
                if d.abs() >= STEP * TURN {
                    *self = Track::Open(at + STEP.copysign(d));
                    return Some(Out::Step { back: d < 0.0 });
                }
            }
            (was, _) => {
                *self = Track::Over;
                return matches!(was, Track::Open(_) | Track::Fewer(..)).then_some(Out::Cancel);
            }
        }
        None
    }
}

/// Every finger of one moment: some pads send them in several reports, of
/// which only the first says how many there are.
#[derive(Default)]
struct Frame {
    want: usize,
    /// Touching, and where.
    got: Vec<(bool, f32, f32)>,
}

impl Frame {
    /// One report: how many fingers it says there are, and those it has.
    /// The number of touching ones and their middle, once all are there.
    fn add(&mut self, count: usize, fingers: impl Iterator<Item = (bool, f32, f32)>) -> Option<(usize, f32, f32)> {
        if count > 0 {
            self.want = count;
            self.got.clear();
        }
        if self.want == 0 {
            return None;
        }
        self.got.extend(fingers.take(self.want - self.got.len()));
        if self.got.len() < self.want {
            return None;
        }
        self.want = 0;
        let on: Vec<_> = self.got.iter().filter(|f| f.0).collect();
        let n = on.len().max(1) as f32;
        Some((on.len(), on.iter().map(|f| f.1).sum::<f32>() / n, on.iter().map(|f| f.2).sum::<f32>() / n))
    }
}

const GENERIC: u16 = 0x01;
const X: u16 = 0x30;
const Y: u16 = 0x31;
const DIGITIZER: u16 = 0x0D;
const TOUCHPAD: u16 = 0x05;
const TIP: u16 = 0x42;
const CONTACTS: u16 = 0x54;

/// How one touchpad writes its reports.
struct Pad {
    /// Windows' description of them (u64: aligned).
    about: Vec<u64>,
    /// Where each finger is in a report.
    fingers: Vec<u16>,
    /// The largest x: both ways are measured by it.
    wide: f32,
    /// How y is scaled to x.
    tall: f32,
}

impl Pad {
    fn of(device: HANDLE) -> Option<Pad> {
        let mut size = 0u32;
        unsafe { GetRawInputDeviceInfoW(Some(device), RIDI_PREPARSEDDATA, None, &mut size) };
        if size == 0 {
            return None;
        }
        let mut about = vec![0u64; (size as usize).div_ceil(8)];
        if unsafe { GetRawInputDeviceInfoW(Some(device), RIDI_PREPARSEDDATA, Some(about.as_mut_ptr().cast()), &mut size) } == u32::MAX {
            return None;
        }
        let data = PHIDP_PREPARSED_DATA(about.as_ptr() as isize);
        let mut caps = HIDP_CAPS::default();
        if unsafe { HidP_GetCaps(data, &mut caps) } != HIDP_STATUS_SUCCESS {
            return None;
        }
        // A touch screen or a pen is no touchpad.
        if (caps.UsagePage, caps.Usage) != (DIGITIZER, TOUCHPAD) {
            return None;
        }
        let mut n = caps.NumberInputValueCaps;
        let mut values = vec![HIDP_VALUE_CAPS::default(); usize::from(n)];
        if n == 0 || unsafe { HidP_GetValueCaps(HidP_Input, values.as_mut_ptr(), &mut n, data) } != HIDP_STATUS_SUCCESS {
            return None;
        }
        values.truncate(usize::from(n));
        // SAFETY: a range's first usage lies where the only one does.
        let is = |v: &HIDP_VALUE_CAPS, usage| v.UsagePage == GENERIC && unsafe { v.Anonymous.NotRange.Usage } == usage;
        let x = values.iter().find(|v| is(v, X))?;
        let y = values.iter().find(|v| is(v, Y))?;
        let mut fingers: Vec<u16> = values.iter().filter(|v| is(v, X)).map(|v| v.LinkCollection).collect();
        fingers.sort_unstable();
        let (wide, high) = (x.LogicalMax as f32, y.LogicalMax as f32);
        if wide <= 0.0 || high <= 0.0 {
            return None;
        }
        // As long as it is wide, if the pad says how large it is.
        let real = |v: &HIDP_VALUE_CAPS| v.PhysicalMax as f32;
        let tall = if real(x) > 0.0 && real(y) > 0.0 { real(y) / real(x) / high } else { 1.0 / wide };
        Some(Pad { about, fingers, wide, tall })
    }

    fn data(&self) -> PHIDP_PREPARSED_DATA {
        PHIDP_PREPARSED_DATA(self.about.as_ptr() as isize)
    }

    fn value(&self, page: u16, link: u16, usage: u16, report: &[u8]) -> Option<u32> {
        let mut v = 0;
        (unsafe { HidP_GetUsageValue(HidP_Input, page, Some(link), usage, &mut v, self.data(), report) } == HIDP_STATUS_SUCCESS).then_some(v)
    }

    fn finger(&self, link: u16, report: &mut [u8]) -> Option<(bool, f32, f32)> {
        let x = self.value(GENERIC, link, X, report)? as f32 / self.wide;
        let y = self.value(GENERIC, link, Y, report)? as f32 * self.tall;
        let mut on = [0u16; 8];
        let mut n = on.len() as u32;
        let ok = unsafe { HidP_GetUsages(HidP_Input, DIGITIZER, Some(link), on.as_mut_ptr(), &mut n, self.data(), report) } == HIDP_STATUS_SUCCESS;
        Some((ok && on[..n as usize].contains(&TIP), x, y))
    }
}

/// What has been heard so far, and the choice it opened.
#[derive(Default)]
struct Ear {
    pads: HashMap<isize, Option<Pad>>,
    frame: Frame,
    track: Track,
    choice: Option<u32>,
    /// When it opened, and the steps since.
    opened: u64,
    steps: i32,
    ways: Ways,
    /// The last swipe down showed the desktop.
    home: bool,
    /// (count said, touching in this report) -> how often; and frames.
    #[cfg(test)]
    heard: std::collections::BTreeMap<(&'static str, usize, usize), usize>,
}

impl Ear {
    fn hear(&mut self, input: HRAWINPUT) {
        let head = size_of::<RAWINPUTHEADER>() as u32;
        let mut size = 0u32;
        unsafe { GetRawInputData(input, RID_INPUT, None, &mut size, head) };
        if size as usize <= size_of::<RAWINPUTHEADER>() + 8 {
            return;
        }
        let mut raw = vec![0u64; (size as usize).max(size_of::<RAWINPUT>()).div_ceil(8)];
        if unsafe { GetRawInputData(input, RID_INPUT, Some(raw.as_mut_ptr().cast()), &mut size, head) } == u32::MAX {
            return;
        }
        // SAFETY: Windows wrote a RAWINPUT there, and the buffer is as large.
        let r = unsafe { &*raw.as_ptr().cast::<RAWINPUT>() };
        if r.header.dwType != RIM_TYPEHID.0 {
            return;
        }
        let device = r.header.hDevice;
        let Some(pad) = self.pads.entry(device.0 as isize).or_insert_with(|| Pad::of(device)) else { return };
        // SAFETY: it is a HID's report; `count` of `one` bytes follow, as
        // far as the buffer goes.
        let (one, count) = unsafe { (r.data.hid.dwSizeHid as usize, r.data.hid.dwCount as usize) };
        let from = size_of::<RAWINPUTHEADER>() + 8;
        if one == 0 || from + one * count > size as usize {
            return;
        }
        let bytes = unsafe { std::slice::from_raw_parts_mut(raw.as_mut_ptr().cast::<u8>().add(from), one * count) };
        let mut said = Vec::new();
        let mut lean = 0.0;
        for report in bytes.chunks_exact_mut(one) {
            let n = pad.value(DIGITIZER, 0, CONTACTS, report).unwrap_or(0) as usize;
            let all: Vec<_> = pad.fingers.iter().filter_map(|l| pad.finger(*l, report)).collect();
            #[cfg(test)]
            {
                *self.heard.entry(("report", n, all.iter().filter(|f| f.0).count())).or_default() += 1;
            }
            if let Some((n, x, y)) = self.frame.add(n, all.into_iter()) {
                #[cfg(test)]
                {
                    *self.heard.entry(("frame", n, 0)).or_default() += 1;
                }
                let early = now_ms().saturating_sub(self.opened) < FLICK_MS;
                self.track.hold(n, x, |back| early || !super::ROOM[usize::from(!back)].load(Ordering::Acquire));
                let o = self.track.feed(n, x, y, self.ways);
                said.extend(o);
                if let Some(Out::Step { back }) = o {
                    self.steps += if back { -1 } else { 1 };
                }
                lean = self.track.lean(x);
            }
        }
        said.into_iter().for_each(|o| self.act(o));
        if self.choice.is_some() {
            super::travel(self.steps as f32 + lean);
        }
    }

    fn act(&mut self, o: Out) {
        #[cfg(test)]
        {
            let what = match o {
                Out::Open { .. } => "open",
                Out::Step { .. } => "step",
                Out::Commit => "commit",
                Out::Cancel => "cancel",
                Out::Down => "down",
                Out::Up => "up",
            };
            *self.heard.entry((what, 0, 0)).or_default() += 1;
        }
        if let Out::Open { back } = o {
            self.opened = now_ms();
            self.steps = 0;
            super::TRAVEL.store(0, Ordering::Release);
            super::ROOM.iter().for_each(|r| r.store(true, Ordering::Release));
            self.choice = if super::failed_lately() { None } else { LINE.begin(Say::Swipe { back }, now_ms()) };
            return;
        }
        if matches!(o, Out::Down | Out::Up) {
            // The live test only counts them.
            if !cfg!(test) {
                super::home::swiped(o == Out::Down, &mut self.home);
            }
            return;
        }
        let Some(n) = self.choice else { return };
        match o {
            Out::Open { .. } | Out::Down | Out::Up => {}
            Out::Step { back } => LINE.tell(Say::Step { back, held: true }, n, now_ms()),
            Out::Commit => {
                self.choice = None;
                // It settles on the chosen one.
                super::travel(self.steps as f32);
                LINE.tell(Say::Commit, n, now_ms());
                LINE.close(n);
            }
            Out::Cancel => self.cancel(),
        }
    }

    fn cancel(&mut self) {
        (self.track, self.frame) = Default::default();
        if let Some(n) = self.choice.take() {
            LINE.close(n);
        }
    }
}

/// The thread; dropping it ends it.
pub struct Touch {
    id: u32,
    handle: Option<JoinHandle<()>>,
}

impl Touch {
    pub fn start() -> Option<Touch> {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::Builder::new().name("line-up-touch".into()).spawn(move || run(&tx)).ok()?;
        Some(Touch { id: rx.recv().ok()?, handle: Some(handle) })
    }
}

const END: Duration = Duration::from_millis(1500);

impl Drop for Touch {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        let Some(h) = self.handle.take() else { return };
        // It gives Windows' swipes back, then tells the shell, which may
        // hang: nobody waits long for that.
        let since = Instant::now();
        while !h.is_finished() && since.elapsed() < END {
            std::thread::sleep(Duration::from_millis(2));
        }
        if h.is_finished() {
            let _ = h.join();
        }
    }
}

fn listen(on: HWND, yes: bool) {
    let (how, to) = if yes { (RIDEV_INPUTSINK, on) } else { (RIDEV_REMOVE, HWND::default()) };
    let dev = RAWINPUTDEVICE { usUsagePage: DIGITIZER, usUsage: TOUCHPAD, dwFlags: how, hwndTarget: to };
    if let Err(e) = unsafe { RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32) } {
        log::debug(&format!("line-up touch: {e}"));
    }
}

/// The touchpads we can read.
fn pads() -> Vec<Pad> {
    let one = size_of::<RAWINPUTDEVICELIST>() as u32;
    let mut n = 0;
    unsafe { GetRawInputDeviceList(None, &mut n, one) };
    let mut all = vec![RAWINPUTDEVICELIST::default(); n as usize];
    if n == 0 || unsafe { GetRawInputDeviceList(Some(all.as_mut_ptr()), &mut n, one) } == u32::MAX {
        return Vec::new();
    }
    all.iter().filter(|d| d.dwType == RIM_TYPEHID).filter_map(|d| Pad::of(d.hDevice)).collect()
}

/// No word from the pad for this long (ms) while it is open: the fingers
/// were lifted unheard.
const SILENT_MS: u32 = 3000;

/// As Windows starts, neither its shell nor the touchpad need be there yet:
/// it is tried again for a while.
#[derive(Default)]
struct Tries {
    settled: bool,
    made: u32,
    next: Option<Instant>,
}

impl Tries {
    const MOST: u32 = 60;
    const APART: Duration = Duration::from_secs(2);

    fn over(&self) -> bool {
        self.settled || self.made >= Tries::MOST
    }

    fn due(&self, now: Instant) -> bool {
        !self.over() && self.next.is_none_or(|n| now >= n)
    }

    /// True when it is given up.
    fn tried(&mut self, settled: bool, now: Instant) -> bool {
        self.settled = settled;
        self.made += 1;
        self.next = Some(now + Tries::APART);
        !settled && self.over()
    }

    /// How long until the next one (ms).
    fn wait(&self, now: Instant) -> u32 {
        match self.next {
            Some(n) if !self.over() => n.saturating_duration_since(now).as_millis() as u32 + 1,
            _ => INFINITE,
        }
    }
}

fn run(ready: &Sender<u32>) {
    let mut msg = MSG::default();
    let _ = ready.send(unsafe {
        // Its message queue, before anyone posts to it.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        GetCurrentThreadId()
    });
    let mut key = HKEY::default();
    // Without a precision touchpad there is no such key, and nothing to do.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, KEY_NOTIFY | KEY_QUERY_VALUE, &mut key) }.is_err() {
        return;
    }
    let made = super::pulse::Ear::new(super::pulse::TOUCH);
    if let (Ok(ear), Ok(changed)) = (made, unsafe { CreateEventW(None, false, false, None) }) {
        let hwnd = ear.0;
        let mut tries = Tries::default();
        let mut ear = Ear::default();
        let mut hears = false;
        let mut look = true;
        'all: loop {
            if tries.due(Instant::now()) {
                // Windows' swipes rest only where ours can be heard.
                let settled = !pads().is_empty() && swipes::take();
                if tries.tried(settled, Instant::now()) {
                    log::keep("three-finger swipes: left to Windows");
                    swipes::give_back();
                }
                look = true;
            }
            if look {
                look = false;
                let _ = unsafe { RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, Some(changed), true) };
                swipes::look();
                // Not before Windows is sure to leave them alone.
                ear.ways = if tries.settled { ways(setting, swipes::was()) } else { Ways::default() };
                let want = ear.ways != Ways::default();
                if want != hears {
                    hears = want;
                    ear.cancel();
                    listen(hwnd, want);
                }
            }
            let wait = if ear.choice.is_some() { SILENT_MS } else { tries.wait(Instant::now()) };
            let woke = unsafe { MsgWaitForMultipleObjectsEx(Some(&[changed]), wait, QS_ALLINPUT, MWMO_INPUTAVAILABLE) }.0;
            match woke {
                0 => look = true,
                0x102 => ear.cancel(),
                u32::MAX => break,
                _ => {}
            }
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                match msg.message {
                    WM_QUIT => break 'all,
                    WM_INPUT => ear.hear(HRAWINPUT(msg.lParam.0 as *mut _)),
                    _ => {}
                }
                // Windows frees the input there.
                unsafe { DispatchMessageW(&msg) };
            }
        }
        ear.cancel();
        if hears {
            listen(hwnd, false);
        }
        swipes::give_back();
        unsafe {
            let _ = CloseHandle(changed);
        }
    }
    unsafe {
        let _ = RegCloseKey(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Ways = Ways { sideways: true, up: true, down: true };
    const SIDES: Ways = Ways { sideways: true, up: false, down: false };

    /// The middle of three fingers goes along `path`; then they are lifted.
    fn swipe(path: &[(f32, f32)], ways: Ways) -> Vec<Out> {
        let mut t = Track::default();
        let mut said: Vec<Out> = [1, 2].iter().filter_map(|n| t.feed(*n, 0.5, 0.3, ways)).collect();
        said.extend(path.iter().filter_map(|(x, y)| t.feed(3, *x, *y, ways)));
        // One after the other; the middle jumps as they go.
        said.extend([2, 1, 0].iter().filter_map(|n| t.feed(*n, 0.9, 0.3, ways)));
        assert_eq!(t, Track::Idle);
        said
    }

    #[test]
    fn three_fingers_open_slide_to_choose_and_switch_as_they_are_lifted() {
        assert_eq!(swipe(&[(0.3, 0.3), (0.335, 0.3), (0.36, 0.3)], ALL), [Out::Open { back: false }, Out::Commit], "a short swipe is a quick Alt+Tab");
        let far = [(0.3, 0.3), (0.37, 0.3), (0.47, 0.3), (0.57, 0.3), (0.4, 0.3)];
        assert_eq!(swipe(&far, ALL), [Out::Open { back: false }, Out::Step { back: false }, Out::Step { back: false }, Out::Step { back: true }, Out::Commit]);
        let left = [(0.6, 0.3), (0.56, 0.3), (0.5, 0.3)];
        assert_eq!(swipe(&left, ALL), [Out::Open { back: true }, Out::Step { back: true }, Out::Commit], "to the left it goes the other way");
    }

    #[test]
    fn down_and_up_are_said_once_and_never_open_the_switcher() {
        assert_eq!(swipe(&[(0.5, 0.2), (0.5, 0.23), (0.5, 0.26), (0.5, 0.5), (0.8, 0.5)], ALL), [Out::Down], "whatever comes after");
        assert_eq!(swipe(&[(0.5, 0.4), (0.51, 0.3), (0.5, 0.1), (0.5, 0.4)], ALL), [Out::Up]);
        // A little down first is still a swipe to the side.
        assert_eq!(swipe(&[(0.5, 0.2), (0.5, 0.24), (0.55, 0.24)], ALL), [Out::Open { back: false }, Out::Commit]);
        assert_eq!(swipe(&[(0.5, 0.2), (0.5, 0.5)], SIDES), []);
        assert_eq!(swipe(&[(0.5, 0.5), (0.5, 0.2)], SIDES), []);
    }

    /// Where the fingers are never jumps, step or no step.
    #[test]
    fn the_choice_follows_the_fingers_without_a_jump() {
        let (mut t, mut steps, mut was) = (Track::Open(0.3), 0, 0.0f32);
        let there = (0..200).map(|i| 0.3 + 0.0015 * i as f32);
        for x in there.clone().chain(there.rev()) {
            if let Some(Out::Step { back }) = t.feed(3, x, 0.3, ALL) {
                steps += if back { -1 } else { 1 };
            }
            let now = steps as f32 + t.lean(x);
            assert!((now - was).abs() < 0.04 && (now - (x - 0.3) / STEP).abs() < 1e-2, "{was} {now}");
            assert!(t.lean(x).abs() <= TURN + 1e-3);
            was = now;
        }
        assert_eq!(steps, 0, "and back again");
        // At the last window it waits; turning round counts at once.
        let mut t = Track::Open(0.3);
        for x in [0.35, 0.5, 0.8] {
            t.hold(3, x, |back| !back);
            assert_eq!((t.feed(3, x, 0.3, ALL), t.lean(x)), (None, 0.0));
        }
        t.hold(3, 0.76, |back| !back);
        assert_eq!(t.feed(3, 0.76, 0.3, ALL), Some(Out::Step { back: true }));
    }

    #[test]
    fn what_windows_answers_and_every_other_touch_is_left_alone() {
        assert_eq!(swipe(&[(0.3, 0.3), (0.5, 0.3)], Ways { sideways: false, ..ALL }), []);
        assert_eq!(swipe(&[(0.5, 0.3), (0.52, 0.31)], ALL), [], "a tap");
        let mut t = Track::default();
        assert!([(1, 0.1), (2, 0.2), (2, 0.8), (4, 0.2), (4, 0.7), (3, 0.1), (0, 0.0)].iter().all(|(n, x)| t.feed(*n, *x, 0.3, ALL).is_none()), "scrolling, four fingers");
        // A finger lost for a moment ends nothing; lifted, it does.
        let mut t = Track::Open(0.5);
        assert!([2, 1, 3, 2, 3].iter().all(|n| t.feed(*n, 0.5, 0.3, ALL).is_none()));
        assert_eq!([2, 2, 2, 2, 0].map(|n| t.feed(n, 0.5, 0.3, ALL)), [None, None, Some(Out::Commit), None, None]);
        // A fourth finger while it is open: never mind.
        let mut t = Track::Open(0.5);
        assert_eq!(t.feed(4, 0.5, 0.3, ALL), Some(Out::Cancel));
        assert_eq!(t.feed(0, 0.0, 0.0, ALL), None);
    }

    #[test]
    fn fingers_that_come_one_by_one_are_one_moment() {
        let mut f = Frame::default();
        assert_eq!(f.add(3, [(true, 0.1, 0.5)].into_iter()), None);
        assert_eq!(f.add(0, [(true, 0.2, 0.5)].into_iter()), None);
        let (n, x, _) = f.add(0, [(true, 0.3, 0.5)].into_iter()).unwrap();
        assert!(n == 3 && (x - 0.2).abs() < 1e-5);
        // All in one, with room for more, and one just lifted.
        let (n, x, _) = f.add(2, [(true, 0.4, 0.5), (false, 0.9, 0.5), (true, 0.0, 0.0)].into_iter()).unwrap();
        assert!(n == 1 && (x - 0.4).abs() < 1e-5);
        assert_eq!(f.add(0, [(true, 0.3, 0.5)].into_iter()), None, "of no moment");
    }

    #[test]
    fn at_windows_start_it_is_tried_until_the_shell_is_there() {
        let t0 = Instant::now();
        let mut t = Tries::default();
        assert!(t.due(t0));
        assert!(!t.tried(false, t0) && !t.due(t0) && t.wait(t0) <= 2001);
        let later = t0 + Tries::APART;
        assert!(t.due(later) && !t.tried(true, later) && t.settled);
        assert!(!t.due(later + Tries::APART) && t.wait(later) == INFINITE, "then it sleeps");
        // Nothing there for two minutes: once is said so, and no more tries.
        let mut t = Tries::default();
        let given_up = (0..Tries::MOST).filter(|i| t.tried(false, t0 + Tries::APART * *i)).count();
        assert!(given_up == 1 && !t.settled && !t.due(t0 + Tries::APART * 100) && t.wait(t0) == INFINITE);
    }

    #[test]
    fn only_a_swipe_set_to_nothing_is_ours() {
        let with = |set: &'static [(&'static str, u32)], was| ways(move |n| set.iter().find(|s| s.0 == unsafe { n.to_string() }.unwrap()).map(|s| s.1), was);
        assert_eq!(with(&[], None), Ways::default(), "Windows' usual ones");
        assert_eq!(with(&[("ThreeFingerSlideEnabled", 1), ("ThreeFingerLeft", 1), ("ThreeFingerRight", 1), ("ThreeFingerUp", 2)], None), Ways::default());
        assert_eq!(with(&[("ThreeFingerLeft", 0), ("ThreeFingerRight", 0), ("ThreeFingerUp", 2)], None), SIDES, "up is Windows' own");
        assert_eq!(with(&[("ThreeFingerLeft", 0), ("ThreeFingerRight", 1), ("ThreeFingerUp", 0)], None), Ways::default());
    }

    #[test]
    fn down_and_up_do_what_windows_did_for_them() {
        let with = |up, down, was| ways(move |n| match unsafe { n.to_string() }.unwrap().as_str() { "ThreeFingerSlideEnabled" => Some(0), "ThreeFingerUp" => Some(up), "ThreeFingerDown" => Some(down), _ => None }, was);
        for usual in [None, Some(1), Some(2)] {
            assert_eq!(with(9, 9, Some(usual)), ALL);
        }
        assert_eq!(with(2, 3, Some(Some(0xFFFF))), ALL);
        assert_eq!(with(0, 3, Some(Some(0xFFFF))), Ways { up: false, ..ALL }, "one the user had off stays off");
        assert_eq!(with(2, 3, Some(Some(3))), SIDES, "the volume, or one we don't know");
        assert_eq!(with(2, 3, None), SIDES, "off by the user's own choice");
    }

    /// Listens for `BROWLINE_LISTEN` seconds, without a window, and says how
    /// many fingers it heard and what became of them.
    #[test]
    #[ignore = "listens to this PC's touchpad"]
    fn live_fingers_are_counted() {
        let secs = std::env::var("BROWLINE_LISTEN").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
        let ear_window = super::super::pulse::Ear::new(w!("Browline test touchpad")).unwrap();
        listen(ear_window.0, true);
        let mut ear = Ear { ways: ALL, ..Ear::default() };
        let until = Instant::now() + Duration::from_secs(secs);
        let (mut inputs, mut msg) = (0, MSG::default());
        while Instant::now() < until {
            unsafe { MsgWaitForMultipleObjectsEx(None, 200, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_INPUT {
                    inputs += 1;
                    ear.hear(HRAWINPUT(msg.lParam.0 as *mut _));
                }
                unsafe { DispatchMessageW(&msg) };
            }
        }
        listen(ear_window.0, false);
        println!("{inputs} inputs; {:?}", ear.heard);
    }

    /// Only looks: whether this PC's touchpad can be read.
    #[test]
    #[ignore = "reads this PC's touchpad"]
    fn live_touchpad_is_understood() {
        let pads = pads();
        for p in &pads {
            let mut caps = HIDP_CAPS::default();
            let _ = unsafe { HidP_GetCaps(p.data(), &mut caps) };
            println!("usage {:x}/{:x} {} fingers a report, {} wide, {:.3} high", caps.UsagePage, caps.Usage, p.fingers.len(), p.wide, p.tall * p.wide);
        }
        println!("{:?}", ways(setting, swipes::was()));
        assert!(!pads.is_empty());
    }
}
