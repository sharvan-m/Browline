//! The shape of every surface: a lens, rounder at the bottom than at the top.

use windows::Foundation::Numerics::Vector2;

use crate::layout::RectF;

/// The lower corners next to the upper ones.
pub const DROP: f32 = 1.8;
const STEPS: usize = 14;

/// A corner of a circle's quarter, a little fuller so no point is felt where
/// it leaves the straight side. `a` from 0 to 1.
fn corner(a: f32) -> (f32, f32) {
    const FULL: f32 = 2.35;
    let t = a * std::f32::consts::FRAC_PI_2;
    (t.cos().max(0.0).powf(2.0 / FULL), t.sin().max(0.0).powf(2.0 / FULL))
}

/// Both radii as they fit into `r`.
pub fn fit(r: RectF, top: f32) -> (f32, f32) {
    let side = r.w.min(r.h * 1.2) / 2.0;
    let bottom = (top * DROP).min(side);
    (top.min(r.h - bottom).min(side).max(0.0), bottom.max(0.0))
}

/// The outline of a lens on `r`, its upper corners `top` round, clockwise
/// from the left end of the upper side.
pub fn outline(r: RectF, top: f32) -> Vec<Vector2> {
    let (t, b) = fit(r, top);
    outline_of(r, [t, t, b, b])
}

/// The same with each corner's own radius: upper left, upper right, lower
/// right, lower left.
pub fn outline_of(r: RectF, [ul, ur, lr, ll]: [f32; 4]) -> Vec<Vector2> {
    let (x1, y1) = (r.x + r.w, r.y + r.h);
    let mut out = Vec::with_capacity(4 * (STEPS + 1));
    let mut turn = |cx: f32, cy: f32, rad: f32, f: fn(f32, f32) -> (f32, f32)| {
        for i in 0..=STEPS {
            let (c, s) = corner(i as f32 / STEPS as f32);
            let (dx, dy) = f(c, s);
            out.push(Vector2 { x: cx + dx * rad, y: cy + dy * rad });
        }
    };
    turn(r.x + ul, r.y + ul, ul, |c, s| (-c, -s));
    turn(x1 - ur, r.y + ur, ur, |c, s| (s, -c));
    turn(x1 - lr, y1 - lr, lr, |c, s| (c, s));
    turn(r.x + ll, y1 - ll, ll, |c, s| (-s, c));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_rounder_at_the_bottom_and_stays_inside() {
        let r = RectF { x: 10.0, y: 20.0, w: 200.0, h: 60.0 };
        let (t, b) = fit(r, 14.0);
        assert!((b / t - DROP).abs() < 0.01);
        let pts = outline(r, 14.0);
        assert!(pts.iter().all(|p| p.x >= 9.99 && p.x <= 210.01 && p.y >= 19.99 && p.y <= 80.01));
        let max = |f: fn(&Vector2) -> f32| pts.iter().map(f).fold(f32::MIN, f32::max);
        assert!((max(|p| p.x) - 210.0).abs() < 0.01 && (max(|p| p.y) - 80.0).abs() < 0.01);
    }

    #[test]
    fn a_small_one_does_not_cross_itself() {
        for (w, h) in [(20.0, 20.0), (8.0, 30.0), (100.0, 4.0), (0.0, 0.0)] {
            let r = RectF { x: 0.0, y: 0.0, w, h };
            let (t, b) = fit(r, 14.0);
            assert!(t >= 0.0 && b >= 0.0 && t + b <= h + 0.01 && 2.0 * b <= w + 0.01, "{w} x {h}: {t} {b}");
        }
    }
}
