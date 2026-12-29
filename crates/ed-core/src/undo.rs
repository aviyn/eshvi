//! Undo. A step is all that one typed command changed; a macro, a `:normal` and an insertion
//! are one step each. The step being made stays open until the core waits for the next
//! command (`Core::sync`).

use std::time::Instant;

use ed_proto::Pos;

use crate::lists::Undoable;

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
    /// When it began.
    when: Instant,
    /// Marks whose lines it deleted.
    pub lost: Vec<(char, Pos)>,
}

#[derive(Debug, Default)]
pub struct History {
    done: Vec<Step>,
    undone: Vec<Step>,
    open: bool,
    /// The next change isn't a part of the last one, even if it is right behind it.
    fresh: bool,
    last_id: u64,
    /// The state (`state`) that is on disk.
    saved: Option<u64>,
    /// While a plugin runs: what could be redone before it changed something.
    kept: Option<Vec<Step>>,
}

/// A point to go back to (`History::mark`).
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    /// How many steps there are, and how many changes the open one has.
    steps: usize,
    changes: usize,
    lost: usize,
    open: bool,
    first: bool,
}

impl History {
    /// For a file as it was read.
    pub fn saved() -> History {
        History { saved: Some(0), ..History::default() }
    }

    pub fn record(&mut self, change: Change, before: Pos) {
        let undone = std::mem::take(&mut self.undone);
        if let Some(kept) = self.kept.as_mut().filter(|k| k.is_empty()) {
            *kept = undone;
        }
        if !self.open {
            self.open = true;
            self.last_id += 1;
            self.done.push(Step { id: self.last_id, changes: Vec::new(), before, when: Instant::now(), lost: Vec::new() });
        }
        let step = self.done.last_mut().expect("the open step");
        // (Typed text, a character at a time.)
        if let Some(last) = step.changes.last_mut() {
            if !self.fresh && change.removed.is_empty() && last.at + last.inserted.len() == change.at {
                last.inserted.push_str(&change.inserted);
                return;
            }
        }
        self.fresh = false;
        step.changes.push(change);
    }

    /// From here on it can be undone as if it had never been (`roll_back`), until `keep`.
    pub fn mark(&mut self) -> Mark {
        let first = self.kept.is_none();
        self.kept.get_or_insert_with(Vec::new);
        // (A change after this isn't part of the one before.)
        self.fresh = true;
        let open = self.done.last().filter(|_| self.open);
        Mark { steps: self.done.len(), changes: open.map_or(0, |s| s.changes.len()), lost: open.map_or(0, |s| s.lost.len()), open: self.open, first }
    }

    pub fn keep(&mut self, mark: Mark) {
        self.fresh = false;
        if mark.first {
            self.kept = None;
        }
    }

    /// Take out what was recorded since `mark`: the changes, the last one first, and the marks
    /// they deleted.
    pub fn roll_back(&mut self, mark: Mark) -> (Vec<Change>, Vec<(char, Pos)>) {
        let (mut changes, mut lost) = (Vec::new(), Vec::new());
        for step in self.done.drain(mark.steps..).rev() {
            changes.extend(step.changes.into_iter().rev());
            lost.extend(step.lost);
        }
        if let Some(step) = self.done.last_mut().filter(|_| mark.open) {
            changes.extend(step.changes.drain(mark.changes..).rev());
            lost.extend(step.lost.drain(mark.lost..));
        }
        self.open = mark.open;
        if let Some(kept) = self.kept.as_mut().filter(|_| !changes.is_empty() && mark.first) {
            self.undone = std::mem::take(kept);
        }
        self.keep(mark);
        (changes, lost)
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

    /// All steps, the last one first, also those that were undone.
    pub fn all(&self) -> Vec<Undoable> {
        // (`undone` has the one to redo next at its end.)
        let undone = self.undone.iter().enumerate().map(|(i, s)| (i as isize - self.undone.len() as isize, s));
        let done = self.done.iter().rev().enumerate().map(|(i, s)| (i as isize, s));
        let row = |(back, step): (isize, &Step)| {
            let first = |of: fn(&Change) -> &String| step.changes.iter().map(of).map(|t| t.trim()).find(|t| !t.is_empty()).unwrap_or_default().to_owned();
            Undoable { back, removed: first(|c| &c.removed), inserted: first(|c| &c.inserted), when: step.when }
        };
        undone.chain(done).map(row).collect()
    }

    /// Which text this is: the same number only for the same text.
    pub fn state(&self) -> u64 {
        self.done.last().map_or(0, |s| s.id)
    }

    /// `state` was written to disk. (What is typed from here on is another state.)
    pub fn set_saved(&mut self, state: u64) {
        self.saved = Some(state);
    }

    /// No text that there was is the one on disk.
    pub fn never_saved(&mut self) {
        self.saved = None;
    }

    pub fn modified(&self) -> bool {
        self.saved != Some(self.state())
    }
}
