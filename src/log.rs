//! Debug logging to the debugger output (view with DebugView). Never to disk.

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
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
