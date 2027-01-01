//! Where the windows stand (DIP, pure): on one line, or two or more when
//! there are many. The chosen one is larger; the others move aside.

use crate::layout::RectF;

pub const PAD: f32 = 32.0;
const GAP: f32 = 16.0;
/// The chosen one next to the others.
pub const LARGE: f32 = 1.3;
/// Room over a line for the brow, and under it for the apps' icons.
const OVER: f32 = 12.0;
pub const ICON: f32 = 20.0;
const UNDER: f32 = 8.0 + ICON;
/// The line at the bottom: the chosen one's title.
pub const FOOT: f32 = 40.0;
const LEAST_W: f32 = 420.0;
/// How narrow and how wide a window's picture is next to its height.
const NARROW: f32 = 0.6;
const WIDE: f32 = 2.2;
/// How much of the screen it takes at most.
const SHARE: (f32, f32) = (0.86, 0.74);

/// The shape of a window's picture.
pub fn aspect(w: f32, h: f32) -> f32 {
    if w <= 0.0 || h <= 0.0 { 1.4 } else { (w / h).clamp(NARROW, WIDE) }
}

/// How large everything is: fixed while it is open, so the glass stays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stand {
    /// A picture's height.
    pub h: f32,
    pub size: (f32, f32),
    /// How long a line may get, without what the chosen one adds.
    line: f32,
}

fn width(a: f32, h: f32) -> f32 {
    (a * h).round()
}

fn length(a: &[f32], h: f32) -> f32 {
    a.iter().map(|a| width(*a, h)).sum::<f32>() + GAP * a.len().saturating_sub(1) as f32
}

/// Splits windows into lines no longer than `line`, about equally long: the
/// number in each.
fn split(a: &[f32], h: f32, line: f32) -> Vec<usize> {
    let fill = |most: f32| {
        let mut rows = vec![0];
        let mut at = 0.0;
        for x in a {
            let w = width(*x, h);
            if at > 0.0 && at + GAP + w > most {
                rows.push(0);
                at = 0.0;
            }
            at += w + if at > 0.0 { GAP } else { 0.0 };
            *rows.last_mut().unwrap() += 1;
        }
        rows
    };
    let least = fill(line);
    // As many lines, but shorter ones, so that the last isn't nearly empty.
    let mut most = length(a, h) / least.len() as f32;
    while most < line {
        let rows = fill(most);
        if rows.len() == least.len() {
            return rows;
        }
        most += 24.0;
    }
    least
}

fn pitch(h: f32) -> f32 {
    OVER + h * LARGE + UNDER
}

/// How large it can be for windows of these shapes on a screen of `room`.
pub fn stand(aspects: &[f32], room: (f32, f32)) -> Stand {
    let most = (room.0 * SHARE.0, room.1 * SHARE.1);
    let widest = aspects.iter().copied().fold(1.0, f32::max);
    let at = |h: f32| {
        let extra = (widest * h * (LARGE - 1.0)).ceil();
        let line = most.0 - 2.0 * PAD - extra;
        let rows = split(aspects, h, line);
        let tall = 2.0 * PAD + FOOT + rows.len() as f32 * pitch(h) + GAP * (rows.len() - 1) as f32;
        (rows, extra, line, tall)
    };
    // One line while the pictures stay large; then more lines, smaller ones.
    let steps = [(1, 96.0), (2, 84.0), (3, 64.0), (usize::MAX, 30.0)];
    let found = steps.into_iter().find_map(|(lines, least)| {
        let mut h = 136.0;
        while h >= least {
            let (rows, extra, line, tall) = at(h);
            if rows.len() <= lines && tall <= most.1 {
                return Some((h, rows, extra, line, tall));
            }
            h -= 4.0;
        }
        None
    });
    let (h, rows, extra, line, tall) = found.unwrap_or_else(|| {
        let (rows, extra, line, tall) = at(30.0);
        (30.0, rows, extra, line, tall.min(most.1))
    });
    let mut i = 0;
    let longest = rows.iter().map(|n| { i += n; length(&aspects[i - n..i], h) }).fold(0.0, f32::max);
    Stand { h, size: ((longest + extra + 2.0 * PAD).max(LEAST_W).min(most.0).round(), tall.round()), line }
}

/// Each picture's place, and how many windows each line has.
pub fn places(s: &Stand, aspects: &[f32], chosen: usize) -> (Vec<RectF>, Vec<usize>) {
    if aspects.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let rows = split(aspects, s.h, s.line);
    let whole = rows.len() as f32 * pitch(s.h) + GAP * (rows.len() - 1) as f32;
    let mut y = PAD + ((s.size.1 - 2.0 * PAD - FOOT - whole) / 2.0).max(0.0);
    let mut out = Vec::with_capacity(aspects.len());
    for &n in &rows {
        let from = out.len();
        let size = |i: usize| if i == chosen { (width(aspects[i], s.h * LARGE), (s.h * LARGE).round()) } else { (width(aspects[i], s.h), s.h) };
        let long = (from..from + n).map(|i| size(i).0).sum::<f32>() + GAP * (n - 1) as f32;
        let mut x = ((s.size.0 - long) / 2.0).round();
        let floor = (y + OVER + s.h * LARGE).round();
        for i in from..from + n {
            let (w, h) = size(i);
            out.push(RectF { x, y: floor - h, w, h });
            x += w + GAP;
        }
        y += pitch(s.h) + GAP;
    }
    (out, rows)
}

/// The app's icon under a picture.
pub fn icon_under(r: RectF) -> RectF {
    RectF { x: r.x + (r.w - ICON) / 2.0, y: r.y + r.h + 8.0, w: ICON, h: ICON }
}

/// The window at a point: its picture or the icon under it.
pub fn at(places: &[RectF], x: f32, y: f32) -> Option<usize> {
    places.iter().position(|r| RectF { x: r.x - GAP / 2.0, w: r.w + GAP, h: r.h + UNDER, ..*r }.contains(x, y))
}

/// Whether there is a line over the chosen one's, and one under it.
pub fn other_rows(rows: &[usize], chosen: usize) -> (bool, bool) {
    let first = rows.first().copied().unwrap_or(0);
    let last = rows.last().copied().unwrap_or(0);
    (chosen >= first && !rows.is_empty(), chosen + last < rows.iter().sum())
}

/// The window over or under the chosen one, in the line before or after.
pub fn beside(places: &[RectF], rows: &[usize], chosen: usize, down: bool) -> usize {
    let mut from = 0;
    let Some(row) = rows.iter().position(|n| { from += n; chosen < from }) else { return chosen };
    let to = if down { row + 1 } else { row.wrapping_sub(1) };
    let Some(&n) = rows.get(to) else { return chosen };
    let first: usize = rows[..to].iter().sum();
    let mid = |r: &RectF| r.x + r.w / 2.0;
    let x = mid(&places[chosen]);
    (first..first + n).min_by(|a, b| (mid(&places[*a]) - x).abs().total_cmp(&(mid(&places[*b]) - x).abs())).unwrap_or(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: (f32, f32) = (1536.0, 864.0);

    fn shapes(n: usize) -> Vec<f32> {
        (0..n).map(|i| [1.78, 0.7, 1.3, 1.78, 2.2][i % 5]).collect()
    }

    #[test]
    fn it_is_known_where_there_are_other_lines() {
        assert_eq!([0, 3, 4, 6].map(|i| other_rows(&[4, 3], i)), [(false, true), (false, true), (true, false), (true, false)]);
        assert_eq!(other_rows(&[2, 2, 2], 3), (true, true));
        assert_eq!((other_rows(&[5], 2), other_rows(&[], 0)), ((false, false), (false, false)));
    }

    #[test]
    fn everything_is_inside_and_nothing_touches() {
        for room in [ROOM, (1280.0, 720.0), (1080.0, 1920.0), (3440.0, 1440.0)] {
            for n in 1..50 {
                let a = shapes(n);
                let s = stand(&a, room);
                assert!(s.size.0 <= room.0 * 0.87 && s.size.1 <= room.1 * 0.75, "{n} on {room:?}: {s:?}");
                for chosen in 0..n {
                    let (p, rows) = places(&s, &a, chosen);
                    assert_eq!((p.len(), rows.iter().sum::<usize>()), (n, n));
                    for (i, r) in p.iter().enumerate() {
                        assert!(r.x >= PAD - 1.0 && r.x + r.w <= s.size.0 - PAD + 1.0, "{n}/{chosen} on {room:?}: {r:?} in {s:?}");
                        assert!(r.y >= PAD - 1.0 && r.y + r.h + UNDER <= s.size.1 - PAD - FOOT + 1.0, "{n}/{chosen} on {room:?}: {r:?} in {s:?}");
                        assert!(p[..i].iter().all(|q| q.x + q.w <= r.x || q.y + q.h <= r.y || q.y >= r.y + r.h || r.x + r.w <= q.x));
                    }
                }
            }
        }
    }

    #[test]
    fn few_stand_on_one_line_and_many_on_more() {
        let rows = |n: usize| { let a = shapes(n); places(&stand(&a, ROOM), &a, 0).1.len() };
        assert_eq!((rows(1), rows(4), rows(6)), (1, 1, 1));
        assert_eq!(rows(12), 2);
        assert!(rows(30) >= 3);
        assert!(stand(&shapes(3), ROOM).h > stand(&shapes(30), ROOM).h);
    }

    #[test]
    fn the_glass_stays_as_the_choice_goes_on_and_the_chosen_one_is_larger() {
        let a = shapes(5);
        let s = stand(&a, ROOM);
        let (p, _) = places(&s, &a, 2);
        assert!((p[2].h / p[0].h - LARGE).abs() < 0.02);
        assert_eq!(p[2].y + p[2].h, p[0].y + p[0].h, "they stand on one line");
    }

    #[test]
    fn up_and_down_go_to_the_nearest_in_the_next_line() {
        let a = shapes(12);
        let s = stand(&a, ROOM);
        let (p, rows) = places(&s, &a, 0);
        let under = beside(&p, &rows, 0, true);
        assert_eq!(under, rows[0], "the first of the second line");
        let (p, rows) = places(&s, &a, under);
        assert_eq!(beside(&p, &rows, under, false), 0);
        assert_eq!(beside(&p, &rows, under, true), under, "there is no third");
        assert_eq!(beside(&p, &rows, 0, false), 0);
    }

    #[test]
    fn a_point_is_a_window_or_nothing() {
        let a = shapes(3);
        let (p, _) = places(&stand(&a, ROOM), &a, 1);
        let r = p[2];
        assert_eq!(at(&p, r.x + 5.0, r.y + 5.0), Some(2));
        let i = icon_under(r);
        assert_eq!(at(&p, i.x + 3.0, i.y + 3.0), Some(2));
        assert_eq!(at(&p, 1.0, 1.0), None);
    }
}
