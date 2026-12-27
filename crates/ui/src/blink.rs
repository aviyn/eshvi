//! The cursor's blinking.

use std::time::{Duration, Instant};

use grid::Editor;

/// Cursor blinking per 'guicursor' (blinkwait/blinkon/blinkoff).
pub struct Blink {
    pub enabled: bool,
    /// When the cursor last moved or changed mode.
    since: Instant,
    key: (u64, usize, usize, usize),
}

impl Blink {
    pub fn new(enabled: bool) -> Self {
        Self { enabled, since: Instant::now(), key: (0, 0, 0, 0) }
    }

    /// Whether the cursor is visible now, and when that next changes.
    pub fn state(&mut self, editor: &Editor) -> (bool, Option<Duration>) {
        let key = (editor.cursor.grid, editor.cursor.row, editor.cursor.col, editor.mode_idx);
        if key != self.key {
            self.key = key;
            self.since = Instant::now();
        }
        let Some(mode) = editor.current_mode() else { return (true, None) };
        let (wait, on, off) = (mode.blinkwait, mode.blinkon, mode.blinkoff);
        if !self.enabled || wait == 0 || on == 0 || off == 0 {
            return (true, None);
        }
        let t = self.since.elapsed().as_millis() as u64;
        if t < wait {
            return (true, Some(Duration::from_millis(wait - t)));
        }
        // After blinkwait: off for blinkoff, then on for blinkon, repeating.
        let phase = (t - wait) % (on + off);
        if phase < off {
            (false, Some(Duration::from_millis(off - phase)))
        } else {
            (true, Some(Duration::from_millis(on + off - phase)))
        }
    }
}
