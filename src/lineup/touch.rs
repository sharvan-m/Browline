//! Three fingers on the touchpad open the switcher: sliding on chooses, up
//! and down from row to row, and lifting them switches. Windows' own three-finger swipes rest meanwhile
//! to the left and right (see `swipes`); up and down stay its own. Where they
//! are on all the same, nothing is taken here, so there are never two
//! switchers.
//!
//! A thread of its own hears the touchpad (raw input), and only while a
//! swipe is ours: otherwise it sleeps until the settings change.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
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
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_UP};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
    RIDI_PREPARSEDDATA, RIM_TYPEHID, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_REMOVE,
    PeekMessageW, PostThreadMessageW, QS_ALLINPUT, WM_INPUT, WM_QUIT,
};
use windows::core::w;

use super::keys::{LINE, Say};
use super::swipes::{self, KEY};
use crate::log;
use crate::ui::glide::now_ms;

/// This far (of the pad's width) and it is a swipe.
const OPENS: f32 = 0.03;
/// So much further to the side than up or down: a slanted one is Windows'.
const SIDEWAYS: f32 = 1.3;
/// From one window to the next.
const STEP: f32 = 0.05;
/// From one row to the next: more, as a hand sinks a little while it slides
/// to the side.
const ROW: f32 = 0.07;
/// So much of a step, and the next one is chosen. Much more than half: to go
/// back takes half a step, so a hand that rests never changes the choice,
/// however it trembles. Nothing on the screen moves before that, either.
const TURN: f32 = 0.75;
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
    /// To the row above or below.
    Row { up: bool },
    /// The fingers were lifted.
    Commit,
    Cancel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Track {
    #[default]
    Idle,
    /// Three fingers lie there, since this place.
    Three(f32, f32),
    /// It is open; the last step was made here.
    Open(f32, f32),
    /// A finger is missing for so many moments: lifted, or only lost for one.
    Fewer(f32, f32, u8),
    /// Something else, until every finger is lifted.
    Over,
}

impl Track {
    /// It is open, but sliding on that way leads nowhere: turning round
    /// counts from here.
    fn hold(&mut self, n: usize, (x, y): (f32, f32), side: impl Fn(bool) -> bool, row: impl Fn(bool) -> bool) {
        let Track::Open(at, high) = self else { return };
        if n == 3 && side(x < *at) {
            *at = x;
        }
        if n == 3 && row(y < *high) {
            *high = y;
        }
    }

    /// `n` fingers are down, their middle at `x`, `y` (of the pad's width,
    /// from the top left).
    fn feed(&mut self, n: usize, x: f32, y: f32) -> Option<Out> {
        match (*self, n) {
            (Track::Open(..) | Track::Fewer(..), 0) => {
                *self = Track::Idle;
                return Some(Out::Commit);
            }
            (Track::Open(at, high), 1 | 2) => *self = Track::Fewer(at, high, 1),
            (Track::Fewer(at, high, n), 1 | 2) if n < LOST => *self = Track::Fewer(at, high, n + 1),
            (Track::Fewer(..), 1 | 2) => {
                *self = Track::Over;
                return Some(Out::Commit);
            }
            (Track::Fewer(at, high, _), 3) => *self = Track::Open(at, high),
            (_, 0) => *self = Track::Idle,
            (Track::Idle, 3) => *self = Track::Three(x, y),
            (Track::Idle, 1 | 2) | (Track::Over, _) => {}
            (Track::Three(sx, sy), 3) => {
                let (dx, dy) = (x - sx, (y - sy).abs());
                if dx.abs() >= OPENS && dx.abs() > dy * SIDEWAYS {
                    *self = Track::Open(x, y);
                    return Some(Out::Open { back: dx < 0.0 });
                }
                if dy >= OPENS {
                    *self = Track::Over;
                }
            }
            (Track::Open(at, high), 3) => {
                // Each step counts from there on: what a slanted slide has
                // gathered the other way is dropped.
                let (d, v) = (x - at, y - high);
                if d.abs() >= STEP * TURN {
                    *self = Track::Open(at + STEP.copysign(d), y);
                    return Some(Out::Step { back: d < 0.0 });
                }
                if v.abs() >= ROW * TURN {
                    *self = Track::Open(x, high + ROW.copysign(v));
                    return Some(Out::Row { up: v < 0.0 });
                }
            }
            (was, _) => {
                *self = Track::Over;
                return matches!(was, Track::Open(..) | Track::Fewer(..)).then_some(Out::Cancel);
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
    /// When it opened.
    opened: u64,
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
                if n >= 3 {
                    crate::window::calm::keep();
                }
                let early = now_ms().saturating_sub(self.opened) < FLICK_MS;
                let none = |way: &AtomicBool| early || !way.load(Ordering::Acquire);
                self.track.hold(n, (x, y), |back| none(&super::ROOM[usize::from(!back)]), |up| none(&super::ROWS[usize::from(!up)]));
                said.extend(self.track.feed(n, x, y));
            }
        }
        said.into_iter().for_each(|o| self.act(o));
    }

    fn act(&mut self, o: Out) {
        #[cfg(test)]
        {
            let what = match o {
                Out::Open { .. } => "open",
                Out::Step { .. } => "step",
                Out::Row { .. } => "row",
                Out::Commit => "commit",
                Out::Cancel => "cancel",
            };
            *self.heard.entry((what, 0, 0)).or_default() += 1;
        }
        if let Out::Open { back } = o {
            self.opened = now_ms();
            super::ROOM.iter().for_each(|r| r.store(true, Ordering::Release));
            // Until the window says which rows there are.
            super::ROWS.iter().for_each(|r| r.store(false, Ordering::Release));
            self.choice = if super::failed_lately() { None } else { LINE.begin(Say::Swipe { back }, now_ms()) };
            return;
        }
        let Some(n) = self.choice else { return };
        match o {
            Out::Open { .. } => {}
            Out::Step { back } => LINE.tell(Say::Step { back, held: true }, n, now_ms()),
            Out::Row { up } => LINE.tell(Say::Key { vk: if up { VK_UP.0 } else { VK_DOWN.0 }, scan: 0, shift: false }, n, now_ms()),
            Out::Commit => {
                self.choice = None;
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
                let want = tries.settled && swipes::free();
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

    /// The middle of three fingers goes along `path`; then they are lifted.
    fn swipe(path: &[(f32, f32)]) -> Vec<Out> {
        let mut t = Track::default();
        let mut said: Vec<Out> = [1, 2].iter().filter_map(|n| t.feed(*n, 0.5, 0.3)).collect();
        said.extend(path.iter().filter_map(|(x, y)| t.feed(3, *x, *y)));
        // One after the other; the middle jumps as they go.
        said.extend([2, 1, 0].iter().filter_map(|n| t.feed(*n, 0.9, 0.3)));
        assert_eq!(t, Track::Idle);
        said
    }

    #[test]
    fn three_fingers_open_slide_to_choose_and_switch_as_they_are_lifted() {
        assert_eq!(swipe(&[(0.3, 0.3), (0.335, 0.3), (0.36, 0.3)]), [Out::Open { back: false }, Out::Commit], "a short swipe is a quick Alt+Tab");
        let far = [(0.3, 0.3), (0.37, 0.3), (0.47, 0.3), (0.57, 0.3), (0.4, 0.3)];
        assert_eq!(swipe(&far), [Out::Open { back: false }, Out::Step { back: false }, Out::Step { back: false }, Out::Step { back: true }, Out::Commit]);
        let left = [(0.6, 0.3), (0.56, 0.3), (0.5, 0.3)];
        assert_eq!(swipe(&left), [Out::Open { back: true }, Out::Step { back: true }, Out::Commit], "to the left it goes the other way");
    }

    /// Wherever the hand rests, its trembling changes nothing.
    #[test]
    fn a_resting_hand_changes_nothing() {
        for rest in 0..60 {
            let mut t = Track::Open(0.3, 0.3);
            let at = 0.25 + 0.003 * rest as f32;
            while t.feed(3, at, 0.3).is_some() {}
            let steps = (0..500).filter(|i| t.feed(3, at + 0.012 * (*i as f32 * 1.7).sin(), 0.3).is_some()).count();
            assert!(steps <= 1, "{at}: {steps}");
        }
        // A slow slide there and back chooses each window once.
        let mut t = Track::Open(0.3, 0.3);
        let there = (0..200).map(|i| 0.3 + 0.0015 * i as f32);
        let steps: Vec<_> = there.clone().chain(there.rev()).filter_map(|x| t.feed(3, x, 0.3)).collect();
        let on = steps.iter().filter(|s| **s == Out::Step { back: false }).count();
        assert_eq!((on, steps.len()), (6, 12), "and back again");
        // At the last window it waits; turning round counts at once.
        let mut t = Track::Open(0.3, 0.3);
        for x in [0.35, 0.5, 0.8] {
            t.hold(3, (x, 0.3), |back| !back, |_| true);
            assert_eq!(t.feed(3, x, 0.3), None);
        }
        t.hold(3, (0.76, 0.3), |back| !back, |_| true);
        assert_eq!(t.feed(3, 0.76, 0.3), Some(Out::Step { back: true }));
    }

    #[test]
    fn sliding_up_and_down_goes_from_row_to_row() {
        let go = |path: &[(f32, f32)]| {
            let mut t = Track::Open(0.5, 0.3);
            path.iter().filter_map(|(x, y)| t.feed(3, *x, *y)).collect::<Vec<_>>()
        };
        let (down, up, on) = (Out::Row { up: false }, Out::Row { up: true }, Out::Step { back: false });
        assert_eq!(go(&[(0.5, 0.33), (0.51, 0.36), (0.51, 0.37), (0.51, 0.3)]), [down, up], "one row down, and back");
        assert_eq!(go(&[(0.52, 0.34), (0.53, 0.36)]), [down], "not quite straight");
        assert_eq!(go(&[(0.54, 0.32), (0.59, 0.35), (0.64, 0.38)]), [on, on, on], "a hand that sinks as it slides stays in its row");
        let mut trembling = (0..500).map(|i| (0.5 + 0.012 * (i as f32 * 1.7).sin(), 0.32 + 0.012 * (i as f32 * 2.3).cos()));
        let mut t = Track::Open(0.5, 0.3);
        assert!(trembling.all(|(x, y)| t.feed(3, x, y).is_none()));
        // With one row there is nowhere to go, and it isn't saved up.
        let mut t = Track::Open(0.5, 0.3);
        for y in [0.35, 0.45, 0.6] {
            t.hold(3, (0.5, y), |_| false, |_| true);
            assert_eq!(t.feed(3, 0.5, y), None);
        }
        t.hold(3, (0.5, 0.54), |_| false, |_| false);
        assert_eq!(t.feed(3, 0.5, 0.54), Some(up), "turning round counts at once");
    }

    #[test]
    fn what_windows_answers_and_every_other_touch_is_left_alone() {
        assert_eq!(swipe(&[(0.5, 0.4), (0.5, 0.2)]), [], "up");
        assert_eq!(swipe(&[(0.5, 0.2), (0.53, 0.23), (0.58, 0.29), (0.8, 0.3)]), [], "slanted down");
        assert_eq!(swipe(&[(0.5, 0.2), (0.51, 0.22), (0.56, 0.23)]), [Out::Open { back: false }, Out::Commit], "sinking a little");
        assert_eq!(swipe(&[(0.5, 0.2), (0.5, 0.4), (0.8, 0.4)]), [], "down, whatever comes after");
        assert_eq!(swipe(&[(0.5, 0.3), (0.52, 0.31)]), [], "a tap");
        let mut t = Track::default();
        assert!([(1, 0.1), (2, 0.2), (2, 0.8), (4, 0.2), (4, 0.7), (3, 0.1), (0, 0.0)].iter().all(|(n, x)| t.feed(*n, *x, 0.3).is_none()), "scrolling, four fingers");
        // A finger lost for a moment ends nothing; lifted, it does.
        let mut t = Track::Open(0.5, 0.3);
        assert!([2, 1, 3, 2, 3].iter().all(|n| t.feed(*n, 0.5, 0.3).is_none()));
        assert_eq!([2, 2, 2, 2, 0].map(|n| t.feed(n, 0.5, 0.3)), [None, None, Some(Out::Commit), None, None]);
        // A fourth finger while it is open: never mind.
        let mut t = Track::Open(0.5, 0.3);
        assert_eq!(t.feed(4, 0.5, 0.3), Some(Out::Cancel));
        assert_eq!(t.feed(0, 0.0, 0.0), None);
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

    /// Listens for `BROWLINE_LISTEN` seconds, without a window, and says how
    /// many fingers it heard and what became of them.
    #[test]
    #[ignore = "listens to this PC's touchpad"]
    fn live_fingers_are_counted() {
        let secs = std::env::var("BROWLINE_LISTEN").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
        let ear_window = super::super::pulse::Ear::new(w!("Browline test touchpad")).unwrap();
        listen(ear_window.0, true);
        let mut ear = Ear::default();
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
        println!("ours: {}", swipes::free());
        assert!(!pads.is_empty());
    }
}
