//! The switcher's own thread: it knows the windows and the choice, and
//! brings the chosen one forward. The main thread only draws, so a switch
//! works as quickly while that one is busy.

use std::sync::atomic::Ordering;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyboardLayout, HKL, ToUnicodeEx, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetWindowThreadProcessId, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT, WINEVENT_OUTOFCONTEXT, WM_APP, WM_QUIT,
};

use super::keys::{OPEN, SAY, Say, WORKER};
use super::order::{self, Recent};
use super::{Item, View, layout};
use crate::log;
use crate::taskbar::{buttons, tasks, winwatch};

/// Held this long, it is shown; let go before, it only switches.
const SHOW_AFTER: Duration = Duration::from_millis(120);
/// How often it looks whether Alt is still down and the windows still there.
const LOOK: Duration = Duration::from_millis(100);
/// Nothing drawn this long after it was asked for: Windows' own switcher is
/// better for a while.
const NOT_SHOWN: Duration = Duration::from_millis(900);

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
    let id = WORKER.load(Ordering::Relaxed);
    id != 0 && unsafe { PostThreadMessageW(id, msg, WPARAM(a), LPARAM(b)) }.is_ok()
}

pub struct Worker {
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start() -> Result<Worker, String> {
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
                WORKER.store(id, Ordering::Release);
                let _ = tx.send(());
                run();
                WORKER.store(0, Ordering::Release);
                OPEN.store(false, Ordering::Release);
            })
            .map_err(|e| format!("line-up: {e}"))?;
        rx.recv().map_err(|_| "line-up ended early".to_string())?;
        Ok(Worker { handle: Some(handle) })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        tell(WM_QUIT, 0, 0);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

unsafe extern "system" fn on_front(_: HWINEVENTHOOK, _: u32, hwnd: HWND, _: i32, _: i32, _: u32, _: u32) {
    if !hwnd.is_invalid() {
        RECENT.with_borrow_mut(|r| r.used(hwnd.0 as isize));
    }
}

fn front() -> isize {
    unsafe { GetForegroundWindow() }.0 as isize
}

fn run() {
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let hook = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_front), 0, 0, WINEVENT_OUTOFCONTEXT) };
    RECENT.with_borrow_mut(|r| {
        // Windows has them by last use, but for the minimised ones.
        winwatch::task_handles().into_iter().rev().for_each(|h| r.used(h));
        r.used(front());
    });
    let mut names = buttons::AppNames::default();
    let mut choice: Option<Choice> = None;
    let mut msg = MSG::default();
    'all: loop {
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                break 'all;
            }
            if !msg.hwnd.is_invalid() {
                unsafe { DispatchMessageW(&msg) };
                continue;
            }
            on_message(&mut choice, msg.message, msg.wParam.0, msg.lParam.0);
        }
        // Names and icons one by one, so that a key is never kept waiting.
        if let Some(c) = &mut choice
            && c.learn(&mut names)
        {
            continue;
        }
        let wait = choice.as_mut().map(|c| c.look());
        match wait {
            Some(None) => leave(&mut choice),
            Some(Some(d)) => unsafe {
                MsgWaitForMultipleObjectsEx(None, d.as_millis() as u32 + 1, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            },
            None => unsafe {
                MsgWaitForMultipleObjectsEx(None, u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            },
        }
    }
    leave(&mut choice);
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
fn leave(choice: &mut Option<Choice>) {
    OPEN.store(false, Ordering::Release);
    if choice.take().is_some_and(|c| c.asked.is_some()) {
        super::publish(None);
    }
}

fn on_message(choice: &mut Option<Choice>, msg: u32, a: usize, b: isize) {
    match msg {
        SAY => match (Say::unpack(a, b), choice.as_mut()) {
            (Some(Say::Start { back, same }), _) => {
                leave(choice);
                *choice = Choice::begin(back, same);
                OPEN.store(choice.is_some(), Ordering::Release);
            }
            (Some(Say::Commit), Some(_)) => switch(choice),
            (Some(Say::Step { back, held }), Some(c)) => c.go(order::step(c.chosen, c.left.len(), back, held)),
            (Some(Say::Key { vk, scan, shift }), Some(c)) => match vk {
                VK_ESCAPE if !c.typed.is_empty() => c.type_in(|t| t.clear()),
                VK_ESCAPE => leave(choice),
                VK_RETURN => {
                    OPEN.store(false, Ordering::Release);
                    switch(choice);
                }
                VK_LEFT => c.go(order::step(c.chosen, c.left.len(), true, false)),
                VK_RIGHT => c.go(order::step(c.chosen, c.left.len(), false, false)),
                VK_HOME => c.go(0),
                VK_END => c.go(c.left.len().saturating_sub(1)),
                VK_UP | VK_DOWN => {
                    let to = super::PLACES.lock().ok().map(|p| layout::beside(&p.0, &p.1, c.chosen, vk == VK_DOWN));
                    c.go(to.unwrap_or(c.chosen));
                }
                VK_DELETE => c.close(c.chosen),
                VK_BACK => c.type_in(|t| { t.pop(); }),
                _ => {
                    if let Some(ch) = written(vk, scan, shift, c.keyboard)
                        && !(ch == ' ' && c.typed.is_empty())
                    {
                        c.type_in(|t| t.push(ch));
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
                OPEN.store(false, Ordering::Release);
                switch(choice);
            }
        }
        WHEEL => {
            if let Some(c) = choice.as_mut() {
                c.go(order::step(c.chosen, c.left.len(), b > 0, false));
            }
        }
        _ => {}
    }
}

/// Goes to the chosen window.
fn switch(choice: &mut Option<Choice>) {
    let Some(c) = choice.take() else { return };
    let to = c.left.get(c.chosen).map(|i| c.all[*i].hwnd);
    if let Some(h) = to.filter(|h| winwatch::is_open(*h)) {
        RECENT.with_borrow_mut(|r| r.used(h));
        winwatch::activate(h);
    }
    if c.asked.is_some() {
        super::publish(None);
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
    fn begin(back: bool, same: bool) -> Option<Choice> {
        let front = front();
        let open = RECENT.with_borrow(|r| r.sort(winwatch::task_handles(), |h| *h));
        let mut all: Vec<Item> = open.into_iter().map(|hwnd| Item { hwnd, ..Default::default() }).collect();
        if same {
            let key = |h: isize| winwatch::describe(HWND(h as *mut _)).map(|w| tasks::window_key(&w));
            let own = key(front)?;
            all.retain(|w| key(w.hwnd).as_deref() == Some(&own));
        }
        if all.is_empty() {
            return None;
        }
        let one_in_front = all[0].hwnd == front;
        let thread = unsafe { GetWindowThreadProcessId(HWND(front as *mut _), None) };
        Some(Choice {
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

    /// Finds out about one more window; false when all are known.
    fn learn(&mut self, names: &mut buttons::AppNames) -> bool {
        let Some(w) = self.all.get_mut(self.learnt) else { return false };
        if let Some(t) = winwatch::describe(HWND(w.hwnd as *mut _)) {
            w.minimised = winwatch::is_minimised(w.hwnd);
            w.app = names.of(&t);
            w.title = t.title.clone();
            w.window = Some(t);
        }
        self.learnt += 1;
        true
    }

    /// What is due now; how long until it has to look again. None: it is over.
    fn look(&mut self) -> Option<Duration> {
        let alt = unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) } < 0;
        // Let go where the hook can't hear it (the lock screen), or another
        // window came forward meanwhile.
        if !alt || !OPEN.load(Ordering::Acquire) || front() != self.front {
            return None;
        }
        let Some(asked) = self.asked else {
            let since = self.began.elapsed();
            if since < SHOW_AFTER {
                return Some(SHOW_AFTER - since);
            }
            self.asked = Some(Instant::now());
            self.tell();
            return Some(LOOK);
        };
        if !super::is_shown() && asked.elapsed() > NOT_SHOWN {
            log::debug("line-up: nothing was drawn");
            super::failed();
            return None;
        }
        if self.all.iter().any(|w| !winwatch::is_open(w.hwnd)) {
            self.drop_closed();
        }
        Some(LOOK)
    }

    fn drop_closed(&mut self) {
        let chosen = self.left.get(self.chosen).map(|i| self.all[*i].hwnd);
        self.all.retain(|w| winwatch::is_open(w.hwnd));
        self.learnt = self.all.len();
        self.left = order::filtered(&self.all, &self.typed);
        let still = self.left.iter().position(|i| Some(self.all[*i].hwnd) == chosen);
        self.chosen = still.unwrap_or(self.chosen.min(self.left.len().saturating_sub(1)));
        self.tell();
    }

    fn go(&mut self, to: usize) {
        if to != self.chosen {
            self.chosen = to;
            self.tell();
        }
    }

    fn type_in(&mut self, change: impl FnOnce(&mut String)) {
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
        self.tell();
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

    /// The window draws what is chosen now.
    fn tell(&self) {
        if self.asked.is_some() {
            let items = self.left.iter().map(|i| self.all[*i].clone()).collect();
            super::publish(Some(View { items, chosen: self.chosen, typed: self.typed.clone(), front: self.front }));
        }
    }
}

