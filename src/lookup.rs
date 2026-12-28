//! Something only Windows knows and may take seconds to say: asked on a
//! thread of its own, so nothing the user sees or clicks ever waits for it.
//! Until the next answer the last one stands.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

pub struct Lookup<T> {
    ask: Sender<()>,
    asked: Arc<AtomicBool>,
    known: Arc<Mutex<Option<T>>>,
}

impl<T: Clone + Send + 'static> Lookup<T> {
    /// `read` asks Windows; `done` is called (on the same thread) after each
    /// answer. The thread sleeps between questions and ends with this value,
    /// or once a question that hangs is answered after all.
    pub fn start(name: &str, read: impl Fn() -> T + Send + 'static, done: impl Fn() + Send + 'static) -> Lookup<T> {
        let (ask, asks) = channel();
        let asked = Arc::new(AtomicBool::new(false));
        let known = Arc::new(Mutex::new(None));
        let (a, k) = (asked.clone(), known.clone());
        let made = std::thread::Builder::new().name(name.into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            while asks.recv().is_ok() {
                // Before reading: a change while it reads asks once more.
                a.store(false, Ordering::SeqCst);
                let v = read();
                *k.lock().unwrap_or_else(PoisonError::into_inner) = Some(v);
                done();
            }
        });
        if let Err(e) = made {
            crate::log::debug(&format!("no thread to ask Windows: {e}"));
        }
        Lookup { ask, asked, known }
    }

    /// Asks again, at once and without waiting. Asked many times while one
    /// answer is still to come, it asks once more.
    pub fn ask(&self) {
        if !self.asked.swap(true, Ordering::SeqCst) {
            let _ = self.ask.send(());
        }
    }

    /// The last answer; `None` before the first.
    pub fn known(&self) -> Option<T> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[test]
    fn one_that_never_answers_holds_nobody_up_and_keeps_what_was_known() {
        let (free, held) = channel::<()>();
        let calls = Arc::new(AtomicUsize::new(0));
        let (n, (said, heard)) = (calls.clone(), channel());
        let l = Lookup::start("test", move || {
            let k = n.fetch_add(1, Ordering::SeqCst);
            if k > 0 {
                let _ = held.recv();
            }
            k
        }, move || {
            let _ = said.send(());
        });
        assert_eq!(l.known(), None);
        l.ask();
        heard.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(l.known(), Some(0));
        let t = Instant::now();
        for _ in 0..1000 {
            l.ask();
            assert_eq!(l.known(), Some(0), "the last answer stands");
        }
        assert!(t.elapsed() < Duration::from_millis(200), "asking never waits");
        assert!(calls.load(Ordering::SeqCst) <= 2, "one hangs, no more are begun");
        // It ends when it is answered after all.
        drop(l);
        drop(free);
    }

    #[test]
    fn a_change_while_it_reads_is_read_too() {
        let (go, wait) = channel::<()>();
        let calls = Arc::new(AtomicUsize::new(0));
        let (n, (said, heard)) = (calls.clone(), channel());
        let (began, begun) = channel();
        let l = Lookup::start("test", move || {
            let _ = began.send(());
            let _ = wait.recv();
            n.fetch_add(1, Ordering::SeqCst)
        }, move || {
            let _ = said.send(());
        });
        l.ask();
        begun.recv_timeout(Duration::from_secs(5)).unwrap();
        l.ask();
        l.ask();
        go.send(()).unwrap();
        go.send(()).unwrap();
        for _ in 0..2 {
            heard.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert_eq!(l.known(), Some(1), "asked twice more, read once more");
    }
}
