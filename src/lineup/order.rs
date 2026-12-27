//! The windows in the order they were last used, which one is chosen, and
//! what the typed letters leave (pure).

use super::Item;

/// The windows used most lately, newest first.
#[derive(Default)]
pub struct Recent(Vec<isize>);

/// More than anyone has open.
const KEPT: usize = 200;

impl Recent {
    pub fn used(&mut self, h: isize) {
        self.0.retain(|w| *w != h);
        self.0.insert(0, h);
        self.0.truncate(KEPT);
    }

    /// `open` (front to back, as Windows has them) by last use; those never
    /// seen in front come after, in Windows' order.
    pub fn sort<T>(&self, mut open: Vec<T>, hwnd: impl Fn(&T) -> isize) -> Vec<T> {
        open.sort_by_key(|w| self.0.iter().position(|r| *r == hwnd(w)).unwrap_or(usize::MAX));
        open
    }
}

/// The first choice of `n` windows: the one used before the one in front.
/// With none of them in front (the desktop is), the one used last.
pub fn first(n: usize, one_in_front: bool, back: bool) -> usize {
    match (n, back) {
        (0 | 1, _) => 0,
        (_, true) => n - 1,
        (_, false) => usize::from(one_in_front),
    }
}

/// The next choice. A key held down stops at the end instead of going round.
pub fn step(at: usize, n: usize, back: bool, held: bool) -> usize {
    match (n, back) {
        (0, _) => 0,
        (_, true) if at == 0 => if held { 0 } else { n - 1 },
        (_, true) => at - 1,
        (_, false) if at + 1 >= n => if held { n - 1 } else { 0 },
        (_, false) => at + 1,
    }
}

/// How well `w` answers what was typed: 0 is best, none not at all.
fn answers(w: &Item, typed: &str) -> Option<u8> {
    let (app, title) = (w.app.to_lowercase(), w.title.to_lowercase());
    let word = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|x| x.starts_with(typed));
    if app.starts_with(typed) {
        Some(0)
    } else if word(&app) || word(&title) {
        Some(1)
    } else {
        (app.contains(typed) || title.contains(typed)).then_some(2)
    }
}

/// The windows what was typed leaves, by their place in `all`: the best
/// answers first, and among those the one used last.
pub fn filtered(all: &[Item], typed: &str) -> Vec<usize> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        return (0..all.len()).collect();
    }
    let mut found: Vec<(u8, usize)> = all.iter().enumerate().filter_map(|(i, w)| Some((answers(w, &typed)?, i))).collect();
    found.sort();
    found.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(hwnd: isize, app: &str, title: &str) -> Item {
        Item { hwnd, app: app.into(), title: title.into(), ..Default::default() }
    }

    #[test]
    fn the_last_used_comes_first_and_the_rest_as_windows_has_them() {
        let mut r = Recent::default();
        for h in [1, 2, 3, 2] {
            r.used(h);
        }
        assert_eq!(r.sort(vec![9, 1, 8, 3, 2], |h| *h), [2, 3, 1, 9, 8]);
    }

    #[test]
    fn a_quick_tap_goes_to_the_window_before() {
        assert_eq!(first(5, true, false), 1);
        assert_eq!(first(5, false, false), 0, "from the desktop back to the last one");
        assert_eq!(first(5, true, true), 4, "shift: the one unused longest");
        assert_eq!((first(1, true, false), first(0, true, true)), (0, 0));
    }

    #[test]
    fn it_goes_round_but_a_held_key_stops_at_the_end() {
        assert_eq!(step(4, 5, false, false), 0);
        assert_eq!(step(0, 5, true, false), 4);
        assert_eq!(step(4, 5, false, true), 4);
        assert_eq!(step(0, 5, true, true), 0);
        assert_eq!(step(2, 5, true, false), 1);
        assert_eq!(step(0, 0, false, false), 0);
    }

    #[test]
    fn letters_leave_the_windows_with_them_the_best_first() {
        let all = [win(1, "Notes", "my browser list"), win(2, "Brave", "News"), win(3, "Word", "Abrasive"), win(4, "Mail", "Inbox")];
        assert_eq!(filtered(&all, "br"), [1, 0, 2]);
        assert_eq!(filtered(&all, " BR "), [1, 0, 2]);
        assert_eq!(filtered(&all, ""), [0, 1, 2, 3]);
        assert!(filtered(&all, "zz").is_empty());
    }
}
