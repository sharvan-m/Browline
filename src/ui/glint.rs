//! A glint: one short sweep of light across the glasses, then nothing. It
//! costs nothing between two of them.

/// How long one takes, and the time from one of its pictures to the next.
pub const MS: u64 = 720;
pub const FRAME_MS: u32 = 16;
/// The glasses are there first.
pub const WAIT_MS: u32 = 260;
/// The notch glints no more often than this.
const REST_MS: u64 = 10_000;

/// How far across it is (0 to 1), `None` before and after.
pub fn at(started: Option<u64>, now: u64) -> Option<f32> {
    let age = now.checked_sub(started?).filter(|a| *a < MS)?;
    let t = age as f32 / MS as f32;
    Some(t * t * (3.0 - 2.0 * t))
}

/// Whether another may come so long after the last one.
pub fn rested(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|l| now.saturating_sub(l) >= REST_MS)
}

/// Not without Windows' animations, nor while Energy saver is on.
pub fn wanted() -> bool {
    crate::ui::hover::animations_on() && crate::controls::system::energy_saver() != Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_across_once_and_is_over() {
        assert_eq!((at(None, 500), at(Some(600), 500)), (None, None));
        assert_eq!((at(Some(500), 500), at(Some(500), 500 + MS / 2)), (Some(0.0), Some(0.5)));
        assert_eq!(at(Some(500), 500 + MS), None);
    }

    #[test]
    fn the_notch_does_not_glint_all_the_time() {
        assert!(rested(None, 5) && !rested(Some(1_000), 2_000) && rested(Some(1_000), 1_000 + REST_MS));
    }
}
