//! Small pictures of copies, read on a thread of their own and only for
//! what is on view, so that Paste opens at once however much it holds.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::render::device::RenderDevice;
use crate::render::image::{decode_pixels, upload_pbgra};
use crate::taskbar::icons::icon_pixels;

/// The longer side of a picture as it is kept (px).
const PX: u32 = 320;
const ICON_PX: i32 = 40;
/// As many are kept, besides those on view.
const KEPT: usize = 36;

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Picture(PathBuf),
    /// The icon of a copied file.
    File(String),
}

#[derive(Default)]
struct Wanted {
    /// What is on view and not there yet, in its order.
    list: Vec<(u64, Source)>,
    /// Read, or being read.
    taken: HashSet<u64>,
    over: bool,
}

#[derive(Default)]
pub struct Thumbs {
    have: HashMap<u64, ID2D1Bitmap1>,
    wanted: Arc<(Mutex<Wanted>, Condvar)>,
    started: bool,
}

/// The next to read. Those that went off view meanwhile are not in the list.
fn next(w: &mut Wanted) -> Option<(u64, Source)> {
    let i = w.list.iter().position(|(id, _)| !w.taken.contains(id))?;
    let got = w.list.remove(i);
    w.taken.insert(got.0);
    Some(got)
}

fn read(of: &Source) -> Option<(u32, u32, Vec<u8>)> {
    match of {
        Source::Picture(path) => decode_pixels(&std::fs::read(path).ok()?, PX).ok(),
        Source::File(path) => icon_pixels(path, ICON_PX).ok(),
    }
}

impl Thumbs {
    pub fn start(&mut self, tx: &EventSender) {
        if std::mem::replace(&mut self.started, true) {
            return;
        }
        let (wanted, tx) = (self.wanted.clone(), tx.clone());
        let run = move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            loop {
                let (id, of) = {
                    let Ok(mut w) = wanted.0.lock() else { return };
                    loop {
                        if w.over {
                            return;
                        }
                        if let Some(n) = next(&mut w) {
                            break n;
                        }
                        let Ok(again) = wanted.1.wait(w) else { return };
                        w = again;
                    }
                };
                tx.send(AppEvent::ClipThumb { id, picture: read(&of) });
            }
        };
        if let Err(e) = std::thread::Builder::new().name("clip-thumbs".into()).spawn(run) {
            log::debug(&format!("clipboard pictures: {e}"));
        }
    }

    pub fn get(&self, id: u64) -> Option<&ID2D1Bitmap1> {
        self.have.get(&id)
    }

    /// What is on view now; what is missing of it gets read.
    pub fn want(&mut self, on_view: Vec<(u64, Source)>) {
        if self.have.len() > KEPT + on_view.len() {
            let gone: Vec<u64> = self.have.keys().copied().filter(|id| !on_view.iter().any(|(v, _)| v == id)).collect();
            gone.into_iter().for_each(|id| self.forget(id));
        }
        let list: Vec<_> = on_view.into_iter().filter(|(id, _)| !self.have.contains_key(id)).collect();
        if let Ok(mut w) = self.wanted.0.lock() {
            w.list = list;
        }
        self.wanted.1.notify_one();
    }

    pub fn add(&mut self, dev: &RenderDevice, id: u64, picture: Option<&(u32, u32, Vec<u8>)>) {
        // One that can't be read stays taken: it isn't tried on every draw.
        if let Some((w, h, px)) = picture
            && let Ok(b) = upload_pbgra(dev, *w, *h, px)
        {
            self.have.insert(id, b);
        }
    }

    pub fn forget(&mut self, id: u64) {
        self.have.remove(&id);
        if let Ok(mut w) = self.wanted.0.lock() {
            w.taken.remove(&id);
        }
    }

    pub fn clear(&mut self) {
        self.have.clear();
        if let Ok(mut w) = self.wanted.0.lock() {
            w.taken.clear();
        }
    }

    #[cfg(test)]
    pub fn put(&mut self, id: u64, b: ID2D1Bitmap1) {
        self.have.insert(id, b);
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        if let Ok(mut w) = self.wanted.0.lock() {
            w.over = true;
        }
        self.wanted.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_on_view_is_read_and_each_once() {
        let mut t = Thumbs::default();
        let of = |ids: &[u64]| ids.iter().map(|i| (*i, Source::File(format!("{i}")))).collect::<Vec<_>>();
        t.want(of(&[1, 2, 3]));
        let one = |t: &Thumbs| next(&mut t.wanted.0.lock().unwrap()).map(|n| n.0);
        assert_eq!(one(&t), Some(1));
        // Scrolled on before 2 and 3 were read; 1 is on its way.
        t.want(of(&[1, 40, 41]));
        assert_eq!([one(&t), one(&t), one(&t)], [Some(40), Some(41), None]);
        t.forget(1);
        t.want(of(&[1]));
        assert_eq!(one(&t), Some(1), "forgotten: read again");
    }
}
