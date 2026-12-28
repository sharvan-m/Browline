//! Debug logging to the debugger output (view with DebugView). Never to disk.

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, MSG, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_RBUTTONUP, WM_TIMER};
use windows::core::HSTRING;

pub fn debug(msg: &str) {
    unsafe { OutputDebugStringW(&HSTRING::from(format!("[browline] {msg}\n"))) }
}

/// How much `keep` keeps (bytes).
const KEPT: usize = 8 * 1024;

/// A line to look up later, in a small file beside the settings: what the
/// taskbar did and why, never what a window is called or holds.
pub fn keep(msg: &str) {
    debug(msg);
    #[cfg(test)]
    println!("{msg}");
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let line = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} {msg}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    let file = crate::config::data_dir().join("taskbar-log.txt");
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let _ = std::fs::write(&file, with_line(&old, &line, KEPT));
}

/// `old` and then `line`, the oldest lines dropped beyond `most` bytes.
fn with_line(old: &str, line: &str, most: usize) -> String {
    let mut all = format!("{old}{line}\n");
    while all.len() > most {
        let Some(end) = all.find('\n') else { break };
        all.drain(..=end);
    }
    all
}

/// Longer than this (ms) and the user can tell: it is worth a kept line.
const FELT_MS: f64 = 100.0;

/// A click that had to wait for its turn: something held the app up.
pub fn waited(m: &MSG) {
    if !matches!(m.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
        return;
    }
    let ms = (unsafe { GetTickCount64() } as u32).wrapping_sub(m.time);
    if f64::from(ms) >= FELT_MS && ms < u32::MAX / 2 {
        keep(&format!("a click waited {ms} ms for its turn"));
    }
}

/// What held the app up for long, by its number and window: in that time no
/// click is heard. A right-click's menu is no such thing.
pub fn held_up(m: &MSG, began: std::time::Instant) {
    let ms = began.elapsed().as_secs_f64() * 1000.0;
    if ms < FELT_MS || matches!(m.message, WM_RBUTTONUP) {
        return;
    }
    let mut name = [0u16; 32];
    let n = unsafe { GetClassNameW(m.hwnd, &mut name) } as usize;
    // A timer's number says which it is.
    let which = if m.message == WM_TIMER { format!(" {}", m.wParam.0) } else { String::new() };
    keep(&format!("held up {ms:.0} ms by message {:#x}{which} of {}", m.message, String::from_utf16_lossy(&name[..n])));
}

/// How long each part of something took, told in one line at the end:
/// "opening: shape 1, tab 4, drawing 6 = 11 ms". Names of parts only.
pub struct Steps {
    what: String,
    began: std::time::Instant,
    last: std::time::Instant,
    parts: String,
}

impl Steps {
    pub fn begin(what: impl Into<String>) -> Steps {
        let now = std::time::Instant::now();
        Steps { what: what.into(), began: now, last: now, parts: String::new() }
    }

    /// `part` is over.
    pub fn done(&mut self, part: &str) {
        let now = std::time::Instant::now();
        let ms = (now - self.last).as_secs_f64() * 1000.0;
        self.last = now;
        self.parts += &format!("{}{part} {ms:.1}", if self.parts.is_empty() { "" } else { ", " });
    }
}

impl Drop for Steps {
    fn drop(&mut self) {
        let ms = self.began.elapsed().as_secs_f64() * 1000.0;
        let line = format!("{}: {} = {ms:.1} ms", self.what, self.parts);
        #[cfg(test)]
        println!("{line}");
        // A line on disk only for what was slow.
        if ms >= FELT_MS { keep(&line) } else { debug(&line) }
    }
}

/// Notes when something happened, for a build made to measure; nothing else.
#[cfg(not(feature = "measure"))]
pub fn mark(_what: &str) {}

#[cfg(feature = "measure")]
pub fn mark(what: &str) {
    use std::io::Write;
    let mut now = 0;
    unsafe {
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut now);
    }
    static FILE: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> = std::sync::OnceLock::new();
    let file = FILE.get_or_init(|| std::fs::File::create(crate::config::data_dir().join("marks.txt")).ok().map(std::sync::Mutex::new));
    if let Some(mut f) = file.as_ref().and_then(|f| f.lock().ok()) {
        let _ = writeln!(f, "{now} {what}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kept_lines_stay_few_and_the_newest_stay() {
        let mut all = String::new();
        for i in 0..500 {
            all = with_line(&all, &format!("line {i}"), 100);
            assert!(all.len() <= 100);
        }
        assert!(all.ends_with("line 498\nline 499\n") && all.starts_with("line "), "{all}");
    }
}
