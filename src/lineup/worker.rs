//! The switcher's own thread: it knows the windows and the choice, and
//! brings the chosen one forward. The main thread only draws, so a switch
//! works as quickly while that one is busy.

use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{GetCurrentThreadId, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyboardLayout, HKL, ToUnicodeEx, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetWindowThreadProcessId, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, WINEVENT_OUTOFCONTEXT, WM_APP, WM_QUIT,
};

use super::keys::{LINE, Line, SAY, Say};
use super::order::{self, Recent};
use super::{Item, View, layout};
use crate::log;
use crate::taskbar::tasks::TaskWindow;
use crate::taskbar::{buttons, tasks, winwatch};

/// Held this long, it is shown; let go before, it only switches.
const SHOW_AFTER: Duration = Duration::from_millis(120);
/// A swipe shows it at once, and even a quick one so long that the choice is
/// seen moving on to the window it goes to.
const GLIMPSE: Duration = Duration::from_millis(320);
/// How often it looks whether Alt is still down and the windows still there.
const LOOK: Duration = Duration::from_millis(100);
/// Nothing drawn this long after it was asked for: Windows' own switcher is
/// better for a while.
const NOT_SHOWN: Duration = Duration::from_millis(2500);

/// From the window: a click on a window, a middle click, the wheel.
pub const PICK: u32 = WM_APP + 2;
pub const CLOSE: u32 = WM_APP + 3;
pub const WHEEL: u32 = WM_APP + 4;

const VK_BACK: u16 = 0x08;
const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_DELETE: u16 = 0x2E;

thread_local! {
    static RECENT: std::cell::RefCell<Recent> = std::cell::RefCell::default();
}

pub fn tell(msg: u32, a: usize, b: isize) -> bool {
    let id = LINE.worker.load(Ordering::Relaxed);
    id != 0 && unsafe { PostThreadMessageW(id, msg, WPARAM(a), LPARAM(b)) }.is_ok()
}

/// What it needs of the rest of the PC; the tests have a made-up one.
trait World {
    fn front(&self) -> isize;
    /// The open windows, as Windows has them.
    fn windows(&self) -> Vec<isize>;
    fn describe(&self, h: isize) -> Option<TaskWindow>;
    fn is_open(&self, h: isize) -> bool;
    fn activate(&self, h: isize);
    fn alt(&self) -> bool;
    /// A fullscreen game holds the screen.
    fn game(&self) -> bool;
    /// The window draws this; None: it goes away.
    fn publish(&self, v: Option<View>);
    fn is_shown(&self) -> bool;
    fn failed(&self);
}

struct Pc;

impl World for Pc {
    fn front(&self) -> isize {
        unsafe { GetForegroundWindow() }.0 as isize
    }
    fn windows(&self) -> Vec<isize> {
        winwatch::task_handles()
    }
    fn describe(&self, h: isize) -> Option<TaskWindow> {
        winwatch::describe(HWND(h as *mut _))
    }
    fn is_open(&self, h: isize) -> bool {
        winwatch::is_open(h)
    }
    fn activate(&self, h: isize) {
        winwatch::activate(h);
    }
    fn alt(&self) -> bool {
        unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) < 0 }
    }
    fn game(&self) -> bool {
        crate::monitors::game_holds_screen()
    }
    fn publish(&self, v: Option<View>) {
        super::publish(v);
    }
    fn is_shown(&self) -> bool {
        super::is_shown()
    }
    fn failed(&self) {
        super::failed();
    }
}

pub struct Worker {
    handle: Option<JoinHandle<()>>,
    id: u32,
    line: &'static Line,
}

/// It ends by itself once its window answers; the island doesn't wait longer.
const END: Duration = Duration::from_millis(500);

impl Worker {
    pub fn start() -> Result<Worker, String> {
        Worker::on(&LINE, || Pc)
    }

    fn on<W: World>(line: &'static Line, world: impl FnOnce() -> W + Send + 'static) -> Result<Worker, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("line-up".into())
            .spawn(move || {
                let mut msg = MSG::default();
                let id = unsafe {
                    // Its message queue, before anyone posts to it.
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    GetCurrentThreadId()
                };
                crate::window::keyhook::hurry(THREAD_PRIORITY_HIGHEST);
                line.worker.store(id, Ordering::Release);
                line.caught_up();
                let _ = tx.send(id);
                // By this the watchdog sees whether it is stuck.
                let _ear = super::pulse::Ear::new(super::pulse::WORKER);
                run(line, &world());
                line.gone(id);
            })
            .map_err(|e| format!("line-up: {e}"))?;
        let id = rx.recv().map_err(|_| "line-up ended early".to_string())?;
        Ok(Worker { handle: Some(handle), id, line })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        let since = Instant::now();
        let Some(h) = self.handle.take() else { return };
        while !h.is_finished() && since.elapsed() < END {
            std::thread::sleep(Duration::from_millis(2));
        }
        if h.is_finished() {
            let _ = h.join();
        } else {
            log::debug("line-up: its thread is held up by another app; left to end by itself");
            self.line.gone(self.id);
        }
    }
}

unsafe extern "system" fn on_front(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    if !hwnd.is_invalid() {
        RECENT.with_borrow_mut(|r| r.used(hwnd.0 as isize));
    }
}

fn run(line: &Line, world: &impl World) {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_front), 0, 0, WINEVENT_OUTOFCONTEXT) };
    RECENT.with_borrow_mut(|r| {
        // Windows has them by last use, but for the minimised ones.
        world.windows().into_iter().rev().for_each(|h| r.used(h));
        r.used(world.front());
    });
    let mut names = buttons::AppNames::default();
    let mut choice: Option<Choice> = None;
    let mut msg = MSG::default();
    let mut seen = 0;
    'all: loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                break 'all;
            }
            if !msg.hwnd.is_invalid() {
                unsafe { DispatchMessageW(&msg) };
                continue;
            }
            let late = unsafe { GetTickCount() }.wrapping_sub(msg.time);
            on_message(line, world, &mut choice, msg.message, msg.wParam.0, msg.lParam.0, late);
        }
        line.caught_up();
        // Another window in front: known before the next Alt+Tab.
        let front = world.front();
        if front != seen {
            seen = front;
            line.set_game(world.game());
        }
        // Names and icons one by one, so that a key is never kept waiting.
        if let Some(c) = &mut choice
            && c.learn(world, &mut names)
        {
            continue;
        }
        if choice.as_ref().is_some_and(Choice::is_due) && world.front() == choice.as_ref().map_or(0, |c| c.front) {
            switch(line, world, &mut choice);
        }
        let wait = choice.as_mut().map(|c| c.look(line, world));
        match wait {
            // Closed by a key that came just now: that one says how it ends.
            Some(None) if unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE) }.as_bool() => {}
            Some(None) => leave(line, world, &mut choice),
            Some(Some(d)) => unsafe {
                MsgWaitForMultipleObjectsEx(None, d.as_millis() as u32 + 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            },
            None => unsafe {
                MsgWaitForMultipleObjectsEx(None, u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            },
        }
    }
    leave(line, world, &mut choice);
    unsafe {
        if !hook.is_invalid() {
            let _ = UnhookWinEvent(hook);
        }
        if com {
            CoUninitialize();
        }
    }
}

/// Everything stays as it was.
fn leave(line: &Line, world: &impl World, choice: &mut Option<Choice>) {
    let Some(c) = choice.take() else { return };
    line.close(c.number);
    if c.asked.is_some() {
        world.publish(None);
    }
}

/// Alt let go this long ago (ms): the user has gone on to something else.
const TOO_LATE: u32 = 1500;

fn on_message(line: &Line, world: &impl World, choice: &mut Option<Choice>, msg: u32, a: usize, b: isize, late: u32) {
    match msg {
        SAY => match (Say::unpack(a & 0xFF, b), choice.as_mut()) {
            (Some(Say::Ready(n)), _) => {
                let game = world.game();
                line.set_game(game);
                if !game {
                    line.answer(n);
                }
            }
            (Some(Say::Start { back, same }), _) => {
                let number = (a >> 8) as u32;
                leave(line, world, choice);
                *choice = Choice::begin(world, number, back, same);
                if choice.is_none() {
                    line.close(number);
                }
            }
            (Some(Say::Swipe { back }), _) => {
                let number = (a >> 8) as u32;
                // Swiped again already: the one before goes first.
                if choice.as_ref().is_some_and(|c| c.due.is_some()) {
                    switch(line, world, choice);
                }
                leave(line, world, choice);
                *choice = Choice::begin(world, number, back, false).map(|c| Choice { swipe: true, ..c });
                if choice.is_none() {
                    line.close(number);
                }
            }
            // Of a choice that is over.
            (_, Some(c)) if c.number != (a >> 8) as u32 => {}
            (Some(Say::Commit), Some(_)) if late > TOO_LATE => leave(line, world, choice),
            (Some(Say::Commit), Some(c)) if c.swipe && c.began.elapsed() < GLIMPSE => {
                // From here on it is no longer anyone's: keys go to the app.
                line.close(c.number);
                c.due = Some(c.began + GLIMPSE);
            }
            (Some(Say::Commit), Some(_)) => switch(line, world, choice),
            (Some(Say::Step { back, held }), Some(c)) => {
                let (to, was) = (order::step(c.chosen, c.left.len(), back, held), c.chosen);
                c.steps += if back { -1 } else { 1 };
                c.go(world, to);
                if c.swipe && to == was {
                    c.tell(world);
                }
            }
            (Some(Say::Key { vk, scan, shift }), Some(c)) => match vk {
                VK_ESCAPE if !c.typed.is_empty() => c.type_in(world, |t| t.clear()),
                VK_ESCAPE => leave(line, world, choice),
                VK_RETURN => switch(line, world, choice),
                VK_LEFT => c.go(world, order::step(c.chosen, c.left.len(), true, false)),
                VK_RIGHT => c.go(world, order::step(c.chosen, c.left.len(), false, false)),
                VK_HOME => c.go(world, 0),
                VK_END => c.go(world, c.left.len().saturating_sub(1)),
                VK_UP | VK_DOWN => {
                    let to = super::PLACES.lock().ok().map(|p| layout::beside(&p.0, &p.1, c.chosen, vk == VK_DOWN));
                    c.go(world, to.unwrap_or(c.chosen));
                }
                VK_DELETE => c.close(c.chosen),
                VK_BACK => c.type_in(world, |t| { t.pop(); }),
                _ => {
                    if let Some(ch) = written(vk, scan, shift, c.keyboard)
                        && !(ch == ' ' && c.typed.is_empty())
                    {
                        c.type_in(world, |t| t.push(ch));
                    }
                }
            },
            _ => {}
        },
        PICK | CLOSE => {
            let Some(c) = choice.as_mut() else { return };
            let Some(i) = c.left.iter().position(|i| c.all[*i].hwnd == b) else { return };
            if msg == CLOSE {
                c.close(i);
            } else {
                c.chosen = i;
                switch(line, world, choice);
            }
        }
        WHEEL => {
            if let Some(c) = choice.as_mut() {
                c.go(world, order::step(c.chosen, c.left.len(), b > 0, false));
            }
        }
        _ => {}
    }
}

/// Goes to the chosen window.
fn switch(line: &Line, world: &impl World, choice: &mut Option<Choice>) {
    let Some(c) = choice.take() else { return };
    // Before anything that another app could hold up.
    line.close(c.number);
    if c.asked.is_some() {
        world.publish(None);
    }
    let to = c.left.get(c.chosen).map(|i| c.all[*i].hwnd);
    if let Some(h) = to.filter(|h| world.is_open(*h)) {
        RECENT.with_borrow_mut(|r| r.used(h));
        world.activate(h);
    }
}

/// What a key writes, without Alt.
fn written(vk: u16, scan: u16, shift: bool, keyboard: isize) -> Option<char> {
    let mut state = [0u8; 256];
    state[0x10] = if shift { 0x80 } else { 0 };
    let mut out = [0u16; 4];
    // Bit 2: Windows' own memory of accents stays as it is.
    let n = unsafe { ToUnicodeEx(u32::from(vk), u32::from(scan), &state, &mut out, 4, Some(HKL(keyboard as *mut _))) };
    let c = char::decode_utf16(out[..n.clamp(0, 4) as usize].iter().copied()).next()?.ok()?;
    (!c.is_control()).then_some(c)
}

struct Choice {
    /// The hook's number for it.
    number: u32,
    /// Fingers on the touchpad hold it open, not Alt.
    swipe: bool,
    /// See `View::steps`.
    steps: i32,
    /// The fingers were lifted; it switches then.
    due: Option<Instant>,
    /// Every window, by last use.
    all: Vec<Item>,
    /// How many of them have their name.
    learnt: usize,
    /// Those the typed letters leave.
    left: Vec<usize>,
    chosen: usize,
    typed: String,
    began: Instant,
    /// When the window was asked to show it.
    asked: Option<Instant>,
    /// What was in front as it began.
    front: isize,
    keyboard: isize,
}

impl Choice {
    fn begin(world: &impl World, number: u32, back: bool, same: bool) -> Option<Choice> {
        let front = world.front();
        let open = RECENT.with_borrow(|r| r.sort(world.windows(), |h| *h));
        let mut all: Vec<Item> = open.into_iter().map(|hwnd| Item { hwnd, ..Default::default() }).collect();
        if same {
            let key = |h: isize| world.describe(h).map(|w| tasks::window_key(&w));
            let own = key(front)?;
            all.retain(|w| key(w.hwnd).as_deref() == Some(&own));
        }
        if all.is_empty() {
            return None;
        }
        let one_in_front = all[0].hwnd == front;
        let thread = unsafe { GetWindowThreadProcessId(HWND(front as *mut _), None) };
        Some(Choice {
            number,
            swipe: false,
            steps: 0,
            due: None,
            left: (0..all.len()).collect(),
            chosen: order::first(all.len(), one_in_front, back),
            all,
            learnt: 0,
            typed: String::new(),
            began: Instant::now(),
            asked: None,
            front,
            keyboard: unsafe { GetKeyboardLayout(thread) }.0 as isize,
        })
    }

    fn is_due(&self) -> bool {
        self.due.is_some_and(|d| Instant::now() >= d)
    }

    /// Finds out about one more window; false when all are known.
    fn learn(&mut self, world: &impl World, names: &mut buttons::AppNames) -> bool {
        let Some(w) = self.all.get_mut(self.learnt) else { return false };
        if let Some(t) = world.describe(w.hwnd) {
            w.minimised = winwatch::is_minimised(w.hwnd);
            w.app = names.of(&t);
            w.title = t.title.clone();
            w.window = Some(t);
        }
        self.learnt += 1;
        true
    }

    /// What is due now; how long until it has to look again. None: it is over.
    fn look(&mut self, line: &Line, world: &impl World) -> Option<Duration> {
        if let Some(due) = self.due {
            // `run` switches as it is due.
            return (world.front() == self.front).then(|| due.saturating_duration_since(Instant::now()));
        }
        // Let go where the hook can't hear it (the lock screen), or another
        // window came forward meanwhile.
        if !(world.alt() || self.swipe) || !line.is_open(self.number) || world.front() != self.front {
            return None;
        }
        let Some(asked) = self.asked else {
            let since = self.began.elapsed();
            if since < SHOW_AFTER && !self.swipe {
                return Some(SHOW_AFTER - since);
            }
            self.asked = Some(Instant::now());
            self.tell(world);
            return Some(LOOK);
        };
        if !world.is_shown() && asked.elapsed() > NOT_SHOWN {
            log::keep("line-up: nothing was drawn");
            world.failed();
            return None;
        }
        if self.all.iter().any(|w| !world.is_open(w.hwnd)) {
            self.drop_closed(world);
        }
        Some(LOOK)
    }

    fn drop_closed(&mut self, world: &impl World) {
        let chosen = self.left.get(self.chosen).map(|i| self.all[*i].hwnd);
        self.all.retain(|w| world.is_open(w.hwnd));
        self.learnt = self.all.len();
        self.left = order::filtered(&self.all, &self.typed);
        let still = self.left.iter().position(|i| Some(self.all[*i].hwnd) == chosen);
        self.chosen = still.unwrap_or(self.chosen.min(self.left.len().saturating_sub(1)));
        self.tell(world);
    }

    fn go(&mut self, world: &impl World, to: usize) {
        if to != self.chosen {
            self.chosen = to;
            self.tell(world);
        }
    }

    fn type_in(&mut self, world: &impl World, change: impl FnOnce(&mut String)) {
        let was = self.typed.clone();
        change(&mut self.typed);
        if self.typed == was {
            return;
        }
        self.left = order::filtered(&self.all, &self.typed);
        // All of them again: the one before is the choice, as at first.
        self.chosen = if self.typed.is_empty() { order::first(self.left.len(), self.all[0].hwnd == self.front, false) } else { 0 };
        // Whoever types wants to see it.
        self.asked.get_or_insert_with(Instant::now);
        self.tell(world);
    }

    /// Asks window `i` to close, as its own cross does. It may ask whether
    /// to save and stay; then it stays here too.
    fn close(&mut self, i: usize) {
        if let Some(i) = self.left.get(i)
            && let Err(e) = winwatch::request_close(self.all[*i].hwnd)
        {
            log::debug(&format!("line-up: closing failed: {e}"));
        }
    }

    /// Where the choice sets out: with a swipe, the window in front.
    fn from(&self) -> Option<usize> {
        self.left.iter().position(|i| self.swipe && self.all[*i].hwnd == self.front)
    }

    /// The window draws what is chosen now.
    fn tell(&self, world: &impl World) {
        if self.swipe {
            super::ROOM[0].store(self.chosen > 0, Ordering::Release);
            super::ROOM[1].store(self.chosen + 1 < self.left.len(), Ordering::Release);
        }
        if self.asked.is_some() {
            let items = self.left.iter().map(|i| self.all[*i].clone()).collect();
            world.publish(Some(View { items, chosen: self.chosen, typed: self.typed.clone(), front: self.front, from: self.from(), steps: self.swipe.then_some(self.steps) }));
        }
    }
}


#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};

    use super::super::keys::{Keys, Mods, Press};
    use super::*;
    use crate::ui::glide::now_ms;

    const ALT: u32 = 0xA4;
    const TAB: u32 = 0x09;

    /// Made-up windows: nothing of this is on the screen, and no key is sent.
    #[derive(Default)]
    struct State {
        front: isize,
        open: Vec<isize>,
        alt: bool,
        game: bool,
        /// This one doesn't answer for so long when it is asked to come.
        hung: Option<(isize, Duration)>,
        views: Vec<Option<View>>,
        went_to: Vec<isize>,
        shown: bool,
        failed: usize,
    }

    #[derive(Clone)]
    struct Fake(Arc<Mutex<State>>);

    impl Fake {
        fn see<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
            f(&mut self.0.lock().unwrap())
        }
    }

    impl World for Fake {
        fn front(&self) -> isize {
            self.see(|s| s.front)
        }
        fn windows(&self) -> Vec<isize> {
            self.see(|s| s.open.clone())
        }
        fn describe(&self, _: isize) -> Option<TaskWindow> {
            None
        }
        fn is_open(&self, h: isize) -> bool {
            self.see(|s| s.open.contains(&h))
        }
        fn activate(&self, h: isize) {
            if let Some((_, long)) = self.see(|s| s.hung.filter(|(w, _)| *w == h)) {
                std::thread::sleep(long);
            }
            self.see(|s| {
                s.front = h;
                s.went_to.push(h);
            });
        }
        fn alt(&self) -> bool {
            self.see(|s| s.alt)
        }
        fn game(&self) -> bool {
            self.see(|s| s.game)
        }
        fn publish(&self, v: Option<View>) {
            self.see(|s| {
                s.shown = v.is_some();
                s.views.push(v);
            });
        }
        fn is_shown(&self) -> bool {
            self.see(|s| s.shown)
        }
        fn failed(&self) {
            self.see(|s| s.failed += 1);
        }
    }

    /// The real key logic and the real worker thread, on a made-up desktop.
    struct Desk {
        pc: Fake,
        line: &'static Line,
        keys: Keys,
        /// The keys the apps think are down, and every press they got.
        down: HashSet<u32>,
        got: Vec<u32>,
        nothing: usize,
        slowest: Duration,
        worker: Option<Worker>,
    }

    impl Desk {
        fn new(windows: usize) -> Desk {
            let open: Vec<isize> = (1..=windows as isize).collect();
            let pc = Fake(Arc::new(Mutex::new(State { front: 1, open, ..State::default() })));
            let line: &'static Line = Box::leak(Box::new(Line::new()));
            let mine = pc.clone();
            let worker = Worker::on(line, move || mine).unwrap();
            Desk { pc, line, keys: Keys::default(), down: HashSet::new(), got: Vec::new(), nothing: 0, slowest: Duration::ZERO, worker: Some(worker) }
        }

        /// One key, as the hook gets it; true: it was taken.
        fn key(&mut self, vk: u32, up: bool) -> bool {
            let alt = self.pc.see(|s| s.alt);
            let mut nothing = 0;
            let t = Instant::now();
            let taken = self.line.hear(&mut self.keys, Press { vk, scan: 0, up, alt }, now_ms(), Mods::default, |_| true, || nothing += 1);
            self.slowest = self.slowest.max(t.elapsed());
            self.nothing += nothing;
            // Windows changes its own idea of the key after the hook.
            if vk == ALT {
                self.pc.see(|s| s.alt = !up);
            }
            if !taken {
                if up {
                    self.down.remove(&vk);
                } else {
                    self.down.insert(vk);
                    self.got.push(vk);
                }
            }
            taken
        }

        fn until(&self, what: &str, f: impl Fn(&State) -> bool) {
            let t = Instant::now();
            while !self.pc.see(|s| f(s)) {
                assert!(t.elapsed() < Duration::from_secs(3), "{what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// Alt goes down, and the worker answers.
        fn alt(&mut self) {
            assert!(!self.key(ALT, false), "Alt is never taken");
            let t = Instant::now();
            while !self.line.ready() {
                assert!(t.elapsed() < Duration::from_secs(3), "no answer");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// Alt goes down, and nobody answers in the time a hand takes.
        fn alt_unheard(&mut self) {
            assert!(!self.key(ALT, false), "Alt is never taken");
            std::thread::sleep(Duration::from_millis(30));
        }

        fn free(&mut self) {
            assert!(self.down.is_empty(), "held: {:?}", self.down);
            for vk in [0x41, 0x0D, 0x1B] {
                assert!(!self.key(vk, false) && !self.key(vk, true), "{vk:x} reaches the app");
            }
            assert!(self.slowest < Duration::from_millis(50), "the hook took {:?}", self.slowest);
        }
    }

    /// Runs it, and fails instead of hanging.
    fn within(limit: Duration, f: impl FnOnce() + Send + 'static) {
        let (tx, rx) = std::sync::mpsc::channel();
        let h = std::thread::spawn(move || {
            f();
            let _ = tx.send(());
        });
        match rx.recv_timeout(limit) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("not done after {limit:?}"),
            _ => h.join().unwrap(),
        }
    }

    const LIMIT: Duration = Duration::from_secs(20);

    #[test]
    fn ten_fast_switches_each_go_there_and_leave_the_keyboard_free() {
        within(LIMIT, || {
            let mut d = Desk::new(4);
            for i in 0..10 {
                d.alt();
                assert!(d.key(TAB, false), "switch {i}: ours");
                assert!(d.key(TAB, true));
                d.key(ALT, true);
                d.until("it switches", |s| s.went_to.len() == i + 1);
                d.free();
            }
            // Two windows, there and back.
            assert_eq!(d.pc.see(|s| s.went_to.clone()), [2, 1, 2, 1, 2, 1, 2, 1, 2, 1]);
            assert_eq!(d.nothing, 10, "each time, or Alt alone opens the app's menu");
            assert!(d.pc.see(|s| s.views.is_empty()), "nothing is drawn for a quick tap");
        });
    }

    #[test]
    fn ten_switches_without_a_pause_are_none_lost() {
        within(LIMIT, || {
            let mut d = Desk::new(3);
            for i in 0..10 {
                d.key(ALT, false);
                // As fast as the worker says that it is there.
                let t = Instant::now();
                while d.line.worker.load(Ordering::Relaxed) != 0 && !d.key(TAB, false) {
                    d.key(TAB, true);
                    assert!(t.elapsed() < Duration::from_secs(3), "switch {i}");
                }
                // Alt comes up before Tab does.
                d.key(ALT, true);
                assert!(d.key(TAB, true));
            }
            d.until("all ten", |s| s.went_to.len() == 10);
            d.free();
        });
    }

    #[test]
    fn alt_let_go_while_it_opens_switches_and_it_goes_away() {
        within(LIMIT, || {
            // Around the moment it is shown (120 ms).
            for ms in [100, 115, 118, 120, 122, 125, 140, 200] {
                let mut d = Desk::new(3);
                d.alt();
                d.key(TAB, false);
                d.key(TAB, true);
                std::thread::sleep(Duration::from_millis(ms));
                d.key(ALT, true);
                d.until("it switches", |s| s.went_to == [2]);
                d.until("nothing is left on the screen", |s| s.views.last().is_none_or(Option::is_none));
                d.free();
            }
        });
    }

    #[test]
    fn a_window_that_closes_meanwhile_is_left_out() {
        within(LIMIT, || {
            // Before it is shown: gone as Alt comes up.
            let mut d = Desk::new(3);
            d.alt();
            d.key(TAB, false);
            d.key(TAB, true);
            // It has its list by now.
            std::thread::sleep(Duration::from_millis(40));
            d.pc.see(|s| s.open.retain(|h| *h != 2));
            d.key(ALT, true);
            std::thread::sleep(Duration::from_millis(50));
            assert!(d.pc.see(|s| s.went_to.is_empty() && s.front == 1));
            d.free();
            // While it is shown: the next one takes its place.
            let mut d = Desk::new(3);
            d.alt();
            d.key(TAB, false);
            d.key(TAB, true);
            d.until("it is shown", |s| s.shown);
            d.pc.see(|s| s.open.retain(|h| *h != 2));
            d.until("it is left out", |s| s.views.last().unwrap().as_ref().is_some_and(|v| v.items.len() == 2));
            d.key(ALT, true);
            d.until("it switches", |s| s.went_to == [3]);
            d.free();
        });
    }

    #[test]
    fn a_window_that_hangs_holds_up_the_worker_and_never_the_keyboard() {
        within(LIMIT, || {
            let mut d = Desk::new(3);
            d.pc.see(|s| s.hung = Some((2, Duration::from_millis(1200))));
            d.alt();
            d.key(TAB, false);
            d.key(TAB, true);
            d.key(ALT, true);
            d.free();
            // It hangs now: this Alt+Tab is Windows' own, press and release.
            std::thread::sleep(Duration::from_millis(300));
            d.alt_unheard();
            assert!(!d.key(TAB, false) && !d.key(TAB, true), "Windows gets it");
            assert_eq!(d.got.iter().filter(|k| **k == TAB).count(), 1);
            d.key(ALT, true);
            d.free();
            d.until("it wakes", |s| s.went_to == [2]);
            std::thread::sleep(Duration::from_millis(30));
            // Then ours answers again.
            d.alt();
            assert!(d.key(TAB, false) && d.key(TAB, true));
            d.key(ALT, true);
            d.until("it switches", |s| s.went_to == [2, 1]);
            d.free();
        });
    }

    #[test]
    fn stuck_while_it_is_open_it_gives_the_keyboard_back_and_does_nothing_late() {
        within(LIMIT, || {
            let mut d = Desk::new(3);
            d.alt();
            d.key(TAB, false);
            d.key(TAB, true);
            d.until("it is shown", |s| s.shown);
            // The worker waits for this as long as it is locked.
            let pc = d.pc.clone();
            let hold = pc.0.lock().unwrap();
            let press = |d: &mut Desk, vk, up| d.line.hear(&mut d.keys, Press { vk, scan: 0, up, alt: true }, now_ms(), Mods::default, |_| true, || {});
            assert!(press(&mut d, 0x25, false), "still ours");
            assert!(press(&mut d, 0x25, true));
            std::thread::sleep(Duration::from_millis(400));
            assert!(!press(&mut d, 0x41, false) && !press(&mut d, 0x41, true), "the app has it again");
            assert!(!press(&mut d, TAB, false) && !press(&mut d, TAB, true), "and Windows Alt+Tab");
            assert!(!press(&mut d, ALT, true));
            d.down.remove(&ALT);
            drop(hold);
            d.until("it goes away", |s| !s.shown);
            d.pc.see(|s| s.alt = false);
            std::thread::sleep(Duration::from_millis(50));
            assert!(d.pc.see(|s| s.went_to.is_empty()), "nothing comes to the front late");
            d.free();
        });
    }

    #[test]
    fn a_tab_that_comes_before_the_worker_answers_is_still_ours() {
        within(LIMIT, || {
            let mut d = Desk::new(3);
            d.until("it runs", |_| true);
            // It is busy for a moment, as on a loaded PC.
            let pc = d.pc.clone();
            let hold = pc.0.lock().unwrap();
            let press = |d: &mut Desk, vk, up| d.line.hear(&mut d.keys, Press { vk, scan: 0, up, alt: true }, now_ms(), Mods::default, |_| true, || {});
            assert!(!press(&mut d, ALT, false));
            assert!(press(&mut d, TAB, false), "Windows' switcher never sees it");
            assert!(press(&mut d, TAB, true));
            assert!(!press(&mut d, ALT, true));
            drop(hold);
            d.until("it switches", |s| s.went_to == [2]);
            d.free();
        });
    }

    #[test]
    fn a_swipe_chooses_and_switches_without_alt() {
        within(LIMIT, || {
            let mut d = Desk::new(4);
            let n = d.line.begin(Say::Swipe { back: false }, now_ms()).unwrap();
            assert!(d.line.begin(Say::Swipe { back: false }, now_ms()).is_none(), "one at a time");
            d.until("it is shown", |s| s.shown);
            d.line.tell(Say::Step { back: false, held: true }, n, now_ms());
            d.line.tell(Say::Commit, n, now_ms());
            d.line.close(n);
            d.until("it switches", |s| s.went_to == [3] && !s.shown);
            d.free();
            // To the left: from the front one round to the last.
            let n = d.line.begin(Say::Swipe { back: true }, now_ms()).unwrap();
            d.until("it is shown", |s| s.shown);
            let v = d.pc.see(|s| s.views.iter().flatten().last().cloned()).unwrap();
            assert_eq!((v.from, v.chosen), (Some(0), 3));
            d.line.close(n);
            d.until("it goes away", |s| !s.shown);
            d.free();
            // Never mind: nothing changes.
            let n = d.line.begin(Say::Swipe { back: false }, now_ms()).unwrap();
            d.until("it is shown", |s| s.shown);
            d.line.close(n);
            d.until("it goes away", |s| !s.shown);
            assert_eq!(d.pc.see(|s| s.went_to.len()), 1);
            d.free();
        });
    }

    #[test]
    fn a_quick_swipe_is_seen_moving_on_before_it_switches() {
        within(LIMIT, || {
            let d = Desk::new(4);
            let front = d.pc.see(|s| s.front);
            let lift = |n| {
                d.line.tell(Say::Commit, n, now_ms());
                d.line.close(n);
            };
            let at = Instant::now();
            let n = d.line.begin(Say::Swipe { back: false }, now_ms()).unwrap();
            d.until("it is shown at once", |s| s.shown);
            lift(n);
            d.until("it switches", |s| s.went_to.len() == 1 && !s.shown);
            assert!(at.elapsed() >= GLIMPSE, "{:?}", at.elapsed());
            let v = d.pc.see(|s| s.views.iter().flatten().next().cloned()).expect("it was shown");
            assert_eq!(v.from.map(|i| v.items[i].hwnd), Some(front), "from the one in front");
            assert_eq!(v.items[v.chosen].hwnd, d.pc.see(|s| s.went_to[0]));
            // Twice in a row: both count.
            for _ in 0..2 {
                lift(d.line.begin(Say::Swipe { back: false }, now_ms()).unwrap());
            }
            d.until("both switched", |s| s.went_to.len() == 3 && !s.shown);
            // Another window comes forward meanwhile: that one stays.
            let mut c = Choice::begin(&d.pc, 1, false, false).unwrap();
            c.due = Some(Instant::now() + Duration::from_secs(60));
            assert!(c.look(d.line, &d.pc).is_some() && !c.is_due());
            d.pc.see(|s| s.front = 999);
            assert!(c.look(d.line, &d.pc).is_none());
        });
    }

    #[test]
    fn a_game_and_no_worker_leave_it_to_windows() {
        within(LIMIT, || {
            let mut d = Desk::new(3);
            d.pc.see(|s| s.game = true);
            d.alt_unheard();
            assert!(!d.key(TAB, false) && !d.key(TAB, true));
            d.key(ALT, true);
            d.free();
            d.pc.see(|s| s.game = false);
            d.worker = None;
            d.alt_unheard();
            assert!(!d.key(TAB, false) && !d.key(TAB, true));
            d.key(ALT, true);
            d.free();
        });
    }

    #[test]
    fn switching_it_off_while_an_app_hangs_does_not_wait_for_that_app() {
        within(LIMIT, || {
            let mut d = Desk::new(3);
            d.pc.see(|s| s.hung = Some((2, Duration::from_secs(4))));
            d.alt();
            d.key(TAB, false);
            d.key(TAB, true);
            d.key(ALT, true);
            std::thread::sleep(Duration::from_millis(20));
            let t = Instant::now();
            d.worker = None;
            assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
            d.free();
        });
    }

    #[test]
    fn esc_enter_and_nothing_drawn_end_it_and_free_the_keys() {
        within(LIMIT, || {
            for (vk, to) in [(0x1B, None), (0x0D, Some(2))] {
                let mut d = Desk::new(3);
                d.alt();
                d.key(TAB, false);
                d.key(TAB, true);
                d.until("it is shown", |s| s.shown);
                assert!(d.key(vk, false) && d.key(vk, true));
                d.until("it goes away", |s| !s.shown);
                std::thread::sleep(Duration::from_millis(20));
                assert_eq!(d.pc.see(|s| s.went_to.last().copied()), to);
                d.key(ALT, true);
                d.free();
            }
        });
    }
}
