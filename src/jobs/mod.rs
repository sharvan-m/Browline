//! Small jobs in plain words: "volume 30", "open brave and youtube music",
//! "at 10 pm turn on night light". Typed only; nothing is sent anywhere, and
//! nothing happens before its sentence was shown.

pub mod habits;
pub mod read;
pub mod run;

use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Job {
    Volume(u8),
    VolumeBy(i8),
    Mute(bool),
    Mic(bool),
    Brightness(u8),
    BrightnessBy(i8),
    Wifi(bool),
    Bluetooth(bool),
    NightLight(bool),
    /// Windows' own dark or light colours.
    Dark(bool),
    Saver(bool),
    /// An app: its id in Windows' Applications folder, and its name.
    Open { id: String, name: String },
    /// Asks the app's windows to close, as their × does.
    Close { id: String, name: String },
    Timer(u32),
    /// Minutes of local time since 1970, and the words.
    Remind { at: i64, what: String },
    PlayPause,
    Next,
    Previous,
    Shot,
    Lock,
    Sleep,
    Restart,
    ShutDown,
    /// Something that asks first, in so many minutes.
    Later(Box<Job>, u32),
    /// Not that any more.
    Cancel,
}

impl Job {
    /// Something that can lose work or the connection: it always asks first,
    /// and is never part of a habit.
    pub fn asks(&self) -> bool {
        match self {
            Job::Sleep | Job::Restart | Job::ShutDown | Job::Close { .. } | Job::Wifi(false) => true,
            Job::Later(j, _) => j.asks(),
            _ => false,
        }
    }

    /// What it does, in a few words.
    pub fn say(&self) -> String {
        let on = |on: bool, a: &'static str, b: &'static str| tr(if on { a } else { b }).to_string();
        match self {
            Job::Volume(v) => trf("Volume to {}%", &[v]),
            Job::VolumeBy(v) => on(*v > 0, k!("Volume up a little"), k!("Volume down a little")),
            Job::Mute(m) => on(*m, k!("Mute the sound"), k!("Sound back on")),
            Job::Mic(m) => on(*m, k!("Mute the microphone"), k!("Microphone back on")),
            Job::Brightness(v) => trf("Brightness to {}%", &[v]),
            Job::BrightnessBy(v) => on(*v > 0, k!("Screen a little brighter"), k!("Screen a little darker")),
            Job::Wifi(o) => on(*o, k!("Wi-Fi on"), k!("Wi-Fi off")),
            Job::Bluetooth(o) => on(*o, k!("Bluetooth on"), k!("Bluetooth off")),
            Job::NightLight(o) => on(*o, k!("Night light on"), k!("Night light off")),
            Job::Dark(o) => on(*o, k!("Windows in dark colours"), k!("Windows in light colours")),
            Job::Saver(o) => on(*o, k!("Energy saver on"), k!("Energy saver off")),
            Job::Open { name, .. } => trf("Open {}", &[name]),
            Job::Close { name, .. } => trf("Close {}", &[name]),
            Job::Timer(m) => trf("Timer for {} min", &[m]),
            Job::Remind { at, what } => {
                let when = crate::calendar::remind::when_text(*at, crate::calendar::remind::now());
                trf("Remind you {}: {}", &[&when, what])
            }
            Job::PlayPause => tr("Play or pause the music").into(),
            Job::Next => tr("Next song").into(),
            Job::Previous => tr("Previous song").into(),
            Job::Shot => tr("Take a screenshot of the whole screen").into(),
            Job::Lock => tr("Lock the PC").into(),
            Job::Sleep => tr("Put the PC to sleep").into(),
            Job::Restart => tr("Restart the PC").into(),
            Job::ShutDown => tr("Shut the PC down").into(),
            // From an hour on, the time says more than the minutes.
            Job::Later(j, m) if *m >= 60 => {
                let t = (crate::calendar::remind::now() + i64::from(*m)).rem_euclid(24 * 60);
                trf("{} at {}", &[&j.say(), &format!("{:02}:{:02}", t / 60, t % 60)])
            }
            Job::Later(j, m) => trf("{} in {} min", &[&j.say(), m]),
            Job::Cancel => tr("Cancel what was going to happen to the PC").into(),
        }
    }

    pub fn glyph(&self) -> char {
        match self {
            Job::Volume(_) | Job::VolumeBy(_) | Job::Mute(false) => '\u{E995}',
            Job::Mute(true) => '\u{E74F}',
            Job::Mic(_) => '\u{E720}',
            Job::Brightness(_) | Job::BrightnessBy(_) => '\u{E706}',
            Job::Wifi(_) => '\u{E701}',
            Job::Bluetooth(_) => '\u{E702}',
            Job::NightLight(_) => '\u{F08C}',
            Job::Dark(_) => '\u{E793}',
            Job::Saver(_) => '\u{E83F}',
            Job::Open { .. } => '\u{E8A7}',
            Job::Close { .. } | Job::Cancel => '\u{E711}',
            Job::Timer(_) => '\u{E916}',
            Job::Remind { .. } => '\u{E787}',
            Job::PlayPause => '\u{E768}',
            Job::Next => '\u{E893}',
            Job::Previous => '\u{E892}',
            Job::Shot => '\u{E722}',
            Job::Lock => '\u{E72E}',
            Job::Sleep | Job::Restart | Job::ShutDown => '\u{E7E8}',
            Job::Later(j, _) => j.glyph(),
        }
    }
}

/// All of them in one sentence.
pub fn say(jobs: &[Job]) -> String {
    jobs.iter().map(Job::say).collect::<Vec<_>>().join(", ")
}
