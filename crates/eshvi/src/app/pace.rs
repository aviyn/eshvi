//! How fast the mouse scrolls a split. The cursor can't leave the split, so the text pushes it
//! along: while that is fast it would only flicker from line to line, and isn't shown.

use std::time::Instant;

use ed_proto::ViewId;

/// How long a row counts, in seconds (to a third of it). So the pace is a tenth of the rows a second.
const LASTS: f32 = 0.1;
/// The cursor goes at about 50 rows a second, which one notch of a wheel isn't.
const FAST: f32 = 5.0;
/// And it is back at 15. (Between them it stays as it is.)
const SLOW: f32 = 1.5;

#[derive(Default)]
pub struct Pace {
    /// Where it was last, and how fast then.
    last: Option<(ViewId, f32, Instant)>,
    fast: bool,
}

impl Pace {
    /// The text of `view` moved by this many rows.
    pub fn moved(&mut self, view: ViewId, rows: f32, now: Instant) {
        let before = self.last.filter(|(v, ..)| *v == view);
        self.fast &= before.is_some();
        let pace = before.map_or(0.0, |(_, pace, at)| left(pace, at, now)) + rows;
        self.last = Some((view, pace, now));
        self.fast |= pace >= FAST;
    }

    /// The split where it is too fast for the cursor. It has to be asked again until there is none.
    pub fn fast(&mut self, now: Instant) -> Option<ViewId> {
        let (view, pace, at) = self.last?;
        self.fast &= left(pace, at, now) > SLOW;
        self.fast.then_some(view)
    }

    /// The cursor is wanted now.
    pub fn stop(&mut self) {
        *self = Self::default();
    }
}

fn left(pace: f32, at: Instant, now: Instant) -> f32 {
    pace * (-now.saturating_duration_since(at).as_secs_f32() / LASTS).exp()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn fast_is_until_it_is_slow() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        // Rows in every one of these many milliseconds, for a second.
        let is_fast = |rows: f32, every: u64| {
            let mut pace = Pace::default();
            (0..1000 / every).for_each(|i| pace.moved(ViewId(1), rows, at(i * every)));
            pace.fast(at(1000)).is_some()
        };
        assert_eq!([(1.0, 50), (3.0, 100), (1.0, 16), (3.0, 16)].map(|(rows, every)| is_fast(rows, every)), [false, false, true, true]);
        let mut pace = Pace::default();
        assert_eq!(pace.fast(at(0)), None);
        pace.moved(ViewId(1), 3.0, at(0));
        assert_eq!(pace.fast(at(0)), None, "one notch");
        pace.moved(ViewId(1), 7.0, at(10));
        // It is back soon after the last row, and doesn't go again for a few.
        assert_eq!([10, 100, 250].map(|ms| pace.fast(at(ms))), [Some(ViewId(1)), Some(ViewId(1)), None]);
        pace.moved(ViewId(1), 1.0, at(251));
        assert_eq!(pace.fast(at(251)), None);
        // Another split has its own.
        pace.moved(ViewId(1), 50.0, at(260));
        pace.moved(ViewId(2), 1.0, at(261));
        assert_eq!(pace.fast(at(261)), None);
        pace.moved(ViewId(2), 50.0, at(262));
        pace.stop();
        assert_eq!(pace.fast(at(262)), None);
    }
}
