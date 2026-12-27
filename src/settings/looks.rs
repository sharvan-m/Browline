//! Complete looks: one click changes the theme, the notch, its clock and the
//! taskbar's shape together. Each is as different from the others as it can
//! be; everything can still be changed one by one below them.

use super::edit::{Change, set_value, toml_string};
use crate::config::{BarShape, BarWidth, ClockStyle, Config, Idle, Shape, Transparency};

pub struct Whole {
    pub name: &'static str,
    theme: &'static str,
    /// The round pill instead of the notch.
    pill: bool,
    transparency: (&'static str, Transparency),
    clock: (&'static str, ClockStyle),
    /// The clock in its own colour.
    tint: bool,
    idle: (&'static str, Idle),
    bar: (&'static str, BarShape),
    width: (&'static str, BarWidth),
}

const SOLID: (&str, Transparency) = ("off", Transparency::Off);
const SOME: (&str, Transparency) = ("some", Transparency::Some);
const CLEAR: (&str, Transparency) = ("more", Transparency::More);
const FRAME: (&str, BarShape) = ("frame", BarShape::Frame);
const LENS: (&str, BarShape) = ("island", BarShape::Island);
const NOTCH: (&str, BarShape) = ("notch", BarShape::Notch);
const FIT: (&str, BarWidth) = ("fit", BarWidth::Fit);
const FULL: (&str, BarWidth) = ("full", BarWidth::Full);

pub const ALL: [Whole; 6] = [
    Whole { name: "Browline", theme: "browline", pill: false, transparency: SOME, clock: ("simple", ClockStyle::Simple), tint: false, idle: ("both", Idle::Both), bar: FRAME, width: FIT },
    Whole { name: k!("Reading room"), theme: "light", pill: false, transparency: SOLID, clock: ("serif", ClockStyle::Serif), tint: true, idle: ("both", Idle::Both), bar: NOTCH, width: FIT },
    Whole { name: k!("Clear glass"), theme: "glass", pill: true, transparency: CLEAR, clock: ("thin", ClockStyle::Thin), tint: false, idle: ("clock", Idle::Clock), bar: LENS, width: FIT },
    Whole { name: k!("Night neon"), theme: "violet", pill: true, transparency: SOME, clock: ("neon", ClockStyle::Neon), tint: true, idle: ("clock", Idle::Clock), bar: FRAME, width: FIT },
    Whole { name: k!("Alarm clock"), theme: "black", pill: false, transparency: SOLID, clock: ("digital", ClockStyle::Digital), tint: true, idle: ("clock", Idle::Clock), bar: NOTCH, width: FULL },
    Whole { name: k!("Your picture"), theme: crate::config::WALLPAPER_THEME, pill: false, transparency: CLEAR, clock: ("simple", ClockStyle::Simple), tint: false, idle: ("logo", Idle::Logo), bar: LENS, width: FIT },
];

impl Whole {
    /// What a click on it writes.
    pub fn changes(&self) -> Vec<Change> {
        let words = |t: &str, k: &str, v: &str| (t.to_string(), k.to_string(), toml_string(v));
        let switch = |t: &str, k: &str, v: bool| (t.to_string(), k.to_string(), v.to_string());
        vec![
            words("", "theme", self.theme),
            switch("island", "dynamic_island", self.pill),
            words("island", "transparency", self.transparency.0),
            words("island", "clock_style", self.clock.0),
            switch("island", "clock_tint", self.tint),
            words("island", "idle", self.idle.0),
            words("taskbar", "shape", self.bar.0),
            words("taskbar", "width", self.width.0),
        ]
    }

    /// Whether `c` looks like it now.
    pub fn is(&self, c: &Config) -> bool {
        let i = &c.island;
        c.theme == self.theme
            && (i.shape == Shape::Floating) == self.pill
            && i.transparency.unwrap_or_default() == self.transparency.1
            && i.clock_style == self.clock.1
            && i.clock_tint == self.tint
            && i.idle == self.idle.1
            && c.taskbar.shape == self.bar.1
            && c.taskbar.width == self.width.1
    }

    /// The settings of a PC that has it, with our taskbar on: for its picture.
    pub fn config(&self) -> Config {
        let text = self.changes().iter().fold("[taskbar]\nenabled = true\n".to_string(), |t, (table, k, v)| set_value(&t, table, k, v));
        crate::config::parse(&text).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_look_is_what_it_writes_and_no_two_are_alike() {
        for (i, a) in ALL.iter().enumerate() {
            let c = a.config();
            assert!(c.taskbar.enabled && a.is(&c), "{}", a.name);
            for (j, b) in ALL.iter().enumerate() {
                assert_eq!(b.is(&c), i == j, "{} and {}", a.name, b.name);
                if i != j {
                    assert_ne!(a.theme, b.theme);
                }
            }
        }
    }
}
