//! How full the connected Bluetooth devices are, as Windows knows it.
//!
//! One thread of its own asks: when a device comes or goes, a few times just
//! after (the number arrives late, and may first be the one from last time),
//! and once a minute while something is connected. Devices are told apart by
//! their address, never by name.

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::bluetooth;
use crate::events::{AppEvent, EventSender};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Audio,
    Mouse,
    Keyboard,
    Gamepad,
    Other,
}

impl Kind {
    pub fn glyph(self) -> char {
        match self {
            Kind::Audio => '\u{E7F6}',
            Kind::Mouse => '\u{E962}',
            Kind::Keyboard => '\u{E92E}',
            Kind::Gamepad => '\u{E7FC}',
            Kind::Other => '\u{E702}',
        }
    }

    /// From a classic device's class.
    pub fn of_class(class: u32) -> Kind {
        match ((class >> 8) & 0x1F, (class >> 6) & 3, (class >> 2) & 0xF) {
            (4, _, _) => Kind::Audio,
            (5, _, 1 | 2) => Kind::Gamepad,
            (5, 1 | 3, _) => Kind::Keyboard,
            (5, 2, _) => Kind::Mouse,
            _ => Kind::Other,
        }
    }

    /// From what a Bluetooth LE device says it looks like.
    pub fn of_appearance(a: u16) -> Kind {
        match (a, a >> 6) {
            (961, _) => Kind::Keyboard,
            (962, _) => Kind::Mouse,
            (963 | 964, _) => Kind::Gamepad,
            (_, 33 | 34 | 37) => Kind::Audio,
            _ => Kind::Other,
        }
    }
}

/// A connected device; `percent` is None while Windows doesn't know it.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub address: String,
    pub name: String,
    pub kind: Kind,
    pub percent: Option<u8>,
}

static KNOWN: Mutex<Vec<Device>> = Mutex::new(Vec::new());
static ASK: OnceLock<Sender<()>> = OnceLock::new();

const SOON: Duration = Duration::from_secs(1);
/// Looks after a device came or went.
const LOOKS: u32 = 10;
const LATER: Duration = Duration::from_secs(60);

/// Starts looking, or looks again now.
pub fn look(tx: &EventSender) {
    let tx = tx.clone();
    let ask = ASK.get_or_init(move || {
        let (send, asked) = channel();
        crate::net::spawn("device-batteries", move || {
            let mut looks = LOOKS;
            loop {
                let now = with_batteries(bluetooth::connected_devices(), bluetooth::reported);
                let some = !now.is_empty();
                let changed = KNOWN.lock().is_ok_and(|mut k| std::mem::replace(&mut *k, now.clone()) != now);
                if changed {
                    tx.send(AppEvent::Batteries);
                }
                looks = looks.saturating_sub(1);
                let heard = match (looks > 0, some) {
                    (true, _) => asked.recv_timeout(SOON),
                    (false, true) => asked.recv_timeout(LATER),
                    (false, false) => asked.recv().map_err(|_| RecvTimeoutError::Disconnected),
                };
                match heard {
                    Ok(()) => looks = LOOKS,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        send
    });
    let _ = ask.send(());
}

/// Gives each connected device the number Windows holds for its address.
/// Windows keeps old numbers of devices that are away: those match nobody.
fn with_batteries(mut on: Vec<Device>, reported: impl FnOnce() -> Vec<(String, u8)>) -> Vec<Device> {
    if on.is_empty() {
        return on;
    }
    let all = reported();
    for d in &mut on {
        d.percent = all.iter().find(|(id, p)| *p <= 100 && bluetooth::address_in_path(&d.address, id)).map(|(_, p)| *p);
    }
    on
}

/// The connected devices.
pub fn known() -> Vec<Device> {
    KNOWN.lock().map(|k| k.clone()).unwrap_or_default()
}

pub fn percent(address: &str) -> Option<u8> {
    KNOWN.lock().ok()?.iter().find(|d| d.address == address)?.percent
}

/// The emptiest one: the one ring on the dock.
pub fn lowest(all: &[Device]) -> Option<(u8, Kind)> {
    all.iter().filter_map(|d| Some((d.percent?, d.kind))).min_by_key(|(p, _)| *p)
}

/// The tip: every connected device, a dash for one that doesn't say.
pub fn words(all: &[Device]) -> String {
    let line = |d: &Device| format!("{}  {}", d.name, d.percent.map_or("\u{2013}".into(), |p| format!("{p}%")));
    all.iter().map(line).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(address: &str, kind: Kind) -> Device {
        Device { address: address.into(), name: "Buds".into(), kind, percent: None }
    }

    #[test]
    fn a_number_belongs_to_an_address_never_to_a_name() {
        let on = vec![dev("a1:b2:c3:d4:e5:f6", Kind::Audio), dev("00:00:00:00:00:02", Kind::Mouse)];
        let old = || (r"BTHENUM\{0000111E}_X\7&0&001122334455_C0".to_string(), 100);
        let none = with_batteries(on.clone(), || vec![old()]);
        assert!(none.iter().all(|d| d.percent.is_none()), "an old one of a device that is away");
        assert_eq!(lowest(&none), None, "unknown is not 0 or 100");
        let late = with_batteries(on, || vec![old(), (r"BTHENUM\{0000111E}_X\7&0&A1B2C3D4E5F6_C0".into(), 81), (r"BTHLE\DEV_000000000002\8&1".into(), 35)]);
        assert_eq!(late.iter().map(|d| d.percent).collect::<Vec<_>>(), [Some(81), Some(35)]);
        assert_eq!(lowest(&late), Some((35, Kind::Mouse)));
        assert_eq!(words(&late), "Buds  81%\nBuds  35%");
        assert!(with_batteries(Vec::new(), || panic!("nothing to ask for")).is_empty());
    }

    #[test]
    fn devices_say_what_they_are() {
        assert_eq!([0x240404, 0x002580, 0x002540, 0x002508].map(Kind::of_class), [Kind::Audio, Kind::Mouse, Kind::Keyboard, Kind::Gamepad]);
        assert_eq!([961, 962, 964, 0x0941, 0].map(Kind::of_appearance), [Kind::Keyboard, Kind::Mouse, Kind::Gamepad, Kind::Audio, Kind::Other]);
    }

    /// No names or addresses: where Windows keeps the numbers.
    #[test]
    #[ignore = "reads this PC's Bluetooth"]
    fn live_where_the_numbers_are() {
        let on = bluetooth::connected_devices();
        for (id, _) in bluetooth::reported() {
            println!("battery on {} node, connected: {}", id.split('\\').next().unwrap_or(""), on.iter().any(|d| bluetooth::address_in_path(&d.address, &id)));
        }
        println!("connected: {}", on.len());
    }
}
