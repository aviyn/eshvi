//! Undo. A step is all that one typed command changed; a macro, a `:normal` and an insertion
//! are one step each. The step being made stays open until the core waits for the next
//! command (`Core::sync`).

use ed_proto::Pos;

#[derive(Clone, Debug)]
pub struct Change {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

#[derive(Clone, Debug)]
pub struct Step {
    id: u64,
    /// In the order they were made.
    pub changes: Vec<Change>,
    /// Where the cursor was.
    pub before: Pos,
    /// Marks whose lines it deleted.
    pub lost: Vec<(char, Pos)>,
}

#[derive(Debug, Default)]
pub struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    open: bool,
    last_id: u64,
    /// The state (`state`) that is on disk.
    saved: Option<u64>,
}

impl History {
    /// For a file as it was read.
    pub fn saved() -> History {
        History { saved: Some(0), ..History::default() }
    }

    pub fn record(&mut self, change: Change, before: Pos) {
        self.undone.clear();
        if !self.open {
            self.open = true;
            self.last_id += 1;
            self.done.push(Step { id: self.last_id, changes: Vec::new(), before, lost: Vec::new() });
        }
        let step = self.done.last_mut().expect("the open step");
        // (Typed text, a character at a time.)
        if let Some(last) = step.changes.last_mut() {
            if change.removed.is_empty() && last.at + last.inserted.len() == change.at {
                last.inserted.push_str(&change.inserted);
                return;
            }
        }
        step.changes.push(change);
    }

    /// The marks that the last change deleted.
    pub fn lost(&mut self, marks: impl IntoIterator<Item = (char, Pos)>) {
        if let Some(step) = self.done.last_mut().filter(|_| self.open) {
            step.lost.extend(marks);
        }
    }

    /// The step is complete.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// The step to undo now. It counts as undone.
    pub fn undo(&mut self) -> Option<&Step> {
        self.open = false;
        self.undone.push(self.done.pop()?);
        self.undone.last()
    }

    pub fn redo(&mut self) -> Option<&Step> {
        self.open = false;
        self.done.push(self.undone.pop()?);
        self.done.last()
    }

    /// Which text this is: the same number only for the same text.
    pub fn state(&self) -> u64 {
        self.done.last().map_or(0, |s| s.id)
    }

    /// `state` was written to disk. (What is typed from here on is another state.)
    pub fn set_saved(&mut self, state: u64) {
        self.saved = Some(state);
    }

    pub fn modified(&self) -> bool {
        self.saved != Some(self.state())
    }
}
