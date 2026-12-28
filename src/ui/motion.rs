//! How everything moves: one set of times and one spring, used everywhere.
//!
//! | name    | for                             |
//! |---------|---------------------------------|
//! | tap     | pressed, pointed at             |
//! | glide   | the brow, marks, sliders        |
//! | open    | panels and what grows out       |
//! | content | what is inside a panel          |
//!
//! Nothing ever goes past where it is going: large things that swing look
//! nervous, and people ask to turn that off.

/// Pressed, or the light under the pointer (ms).
pub const TAP_MS: i64 = 100;
/// A mark on its way to its next place, a page, a switch (ms).
pub const GLIDE_MS: u64 = 180;
/// A panel's fade while it opens, and while it goes (ms).
pub const OPEN_MS: i64 = 160;
pub const CLOSE_MS: i64 = 110;
/// What is inside comes a little after its panel, from a little below (DIP).
pub const CONTENT_MS: i64 = 110;
pub const CONTENT_WAIT_MS: i64 = 20;
pub const CONTENT_RISE: f32 = 6.0;
/// What was inside goes quickly.
pub const CONTENT_OUT_MS: i64 = 60;
/// One frame, where a timer draws them.
pub const FRAME_MS: u32 = 15;

/// The compositor's springs: no swing, and how long one takes (100 ns). It
/// is there in about six times its period.
pub const DAMPING: f32 = 1.0;
pub const PERIOD_100NS: i64 = 380_000;
/// Going away takes this much of the time coming takes.
pub const AWAY: f32 = 0.7;
/// The notch itself is waited for more often than anything else: open in
/// about 145 ms, and gone in about 125, of this much of a spring's time.
pub const NOTCH: f32 = 0.58;
pub const NOTCH_AWAY: f32 = 0.5;
/// So long a notch that closes can still be caught (ms).
pub const CLOSING_MS: u64 = 150;
/// A small mark is quicker than a panel.
pub const MARK: f32 = 0.75;

/// Quick at first, then it settles: `t` from 0 to 1.
pub fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// How far something is that began `ms` ago and takes `whole`.
pub fn way(ms: u64, whole: u64) -> f32 {
    ease(ms as f32 / whole.max(1) as f32)
}

/// A number on its way to another. It can be sent elsewhere at any time and
/// goes on from where it is, as fast as it was. It never swings past.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    pub at: f32,
    to: f32,
    speed: f32,
}

/// About 180 ms to look still.
const OMEGA: f32 = 32.0;
const REST: f32 = 0.05;
const REST_SPEED: f32 = 3.0;

impl Spring {
    pub fn still(at: f32) -> Self {
        Self { at, to: at, speed: 0.0 }
    }

    pub fn send(&mut self, to: f32) {
        self.to = to;
    }

    pub fn jump(&mut self, to: f32) {
        *self = Self::still(to);
    }

    pub fn goal(&self) -> f32 {
        self.to
    }

    pub fn moving(&self) -> bool {
        self.at != self.to
    }

    /// `dt` seconds later, `pace` times slower than usual. Whether it still
    /// moves.
    pub fn step(&mut self, dt: f32, pace: f32) -> bool {
        let w = OMEGA / pace.max(0.1);
        let dt = dt.clamp(0.0, 0.05);
        let from = self.at - self.to;
        let carry = (self.speed + w * from) * dt;
        let e = (-w * dt).exp();
        let next = (from + carry) * e;
        self.speed = (self.speed - w * carry) * e;
        // Thrown past its goal by its own speed: it stops there.
        let past = from != 0.0 && next * from < 0.0;
        if past || (next.abs() < REST && self.speed.abs() < REST_SPEED) {
            *self = Self::still(self.to);
        } else {
            self.at = self.to + next;
        }
        self.moving()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(s: &mut Spring, fps: f32) -> Vec<f32> {
        let mut v = Vec::new();
        while s.step(1.0 / fps, 1.0) && v.len() < 1000 {
            v.push(s.at);
        }
        v
    }

    #[test]
    fn it_arrives_soon_and_never_goes_past() {
        let mut s = Spring::still(0.0);
        s.send(300.0);
        let p = path(&mut s, 60.0);
        assert_eq!(s.at, 300.0);
        assert!(p.iter().all(|x| (0.0..=300.0).contains(x)));
        let seen = p.iter().position(|x| *x > 294.0).unwrap();
        assert!((8..=13).contains(&seen), "looks still after {seen} frames of 60 a second");
    }

    /// How long (ms) a compositor's spring of `pace` takes to 99 %: it is as
    /// `Spring`, with its period for one over OMEGA.
    fn there(pace: f32) -> f32 {
        let (period, mut t) = (PERIOD_100NS as f32 * pace / 10_000.0, 0.0f32);
        while (1.0 + t / period) * (-t / period).exp() > 0.01 {
            t += 1.0;
        }
        t
    }

    #[test]
    fn the_notch_is_open_and_gone_in_time() {
        // With the look that finds the pointer (15) and its stay (60 and a
        // timer's grain), a pointed-at notch is open within 250 ms.
        assert!(15.0 + 60.0 + 15.0 + there(NOTCH) <= 250.0, "{}", there(NOTCH));
        assert!(15.0 + 60.0 + 15.0 + (CONTENT_WAIT_MS + CONTENT_MS) as f32 <= 250.0);
        assert!(there(NOTCH_AWAY) <= CLOSING_MS as f32, "{}", there(NOTCH_AWAY));
    }

    #[test]
    fn it_turns_round_from_where_it_is_and_keeps_its_speed() {
        let mut s = Spring::still(0.0);
        s.send(300.0);
        for _ in 0..4 {
            s.step(1.0 / 60.0, 1.0);
        }
        let at = s.at;
        s.send(0.0);
        s.step(1.0 / 120.0, 1.0);
        assert!((s.at - at).abs() < 30.0, "no jump: {at} to {}", s.at);
        let p = path(&mut s, 60.0);
        assert_eq!(s.at, 0.0);
        assert!(p.iter().all(|x| *x >= 0.0));
    }

    #[test]
    fn the_frame_rate_does_not_matter() {
        let after = |fps: f32| {
            let mut s = Spring::still(0.0);
            s.send(100.0);
            (0..(0.1 * fps) as usize).for_each(|_| {
                s.step(1.0 / fps, 1.0);
            });
            s.at
        };
        assert!((after(60.0) - after(120.0)).abs() < 0.5);
    }

    #[test]
    fn a_calm_pace_takes_longer() {
        let frames = |pace: f32| {
            let mut s = Spring::still(0.0);
            s.send(100.0);
            let mut n = 0;
            while s.step(1.0 / 60.0, pace) {
                n += 1;
            }
            n
        };
        assert!(frames(1.5) > frames(1.0) && frames(1.0) > frames(0.6));
    }
}
