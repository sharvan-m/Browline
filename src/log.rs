//! Debug logging to the debugger output (view with DebugView). Never to disk.

use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::core::HSTRING;

pub fn debug(msg: &str) {
    unsafe { OutputDebugStringW(&HSTRING::from(format!("[browline] {msg}\n"))) }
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
