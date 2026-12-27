//! A file that is being edited: its tree is kept, and only what changed is read again.

use std::ops::Range;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use ed_proto::{Edit, Fold, Pos};
use ropey::Rope;
use tree_sitter::{InputEdit, Point, Tree};

use crate::grammar::Grammar;
use crate::spans::{Inner, Reading};
use crate::{folds, Languages, Span};

/// How far into a line there are colors. (In one with all of a program, that is all its text.)
const FAR: usize = 20_000;

pub struct Live {
    languages: Arc<Languages>,
    language: String,
    grammar: Option<Arc<Grammar>>,
    text: Rope,
    /// `None`: it wasn't read yet.
    tree: Option<Tree>,
    /// It was edited since.
    stale: bool,
    /// It was read since `folds` told what is in it.
    unfolded: bool,
    /// The languages in it that were on the screen last.
    inner: Vec<Inner>,
}

fn point(pos: Pos) -> Point {
    Point { row: pos.line as usize, column: pos.byte as usize }
}

impl Live {
    /// Nothing is read before it is asked for. The language may have no grammar (yet).
    pub fn new(languages: Arc<Languages>, language: &str, text: Rope) -> Live {
        Live { languages, language: language.to_owned(), grammar: None, text, tree: None, stale: false, unfolded: false, inner: Vec::new() }
    }

    /// The text was changed by `edits` and is `text` now.
    pub fn edit(&mut self, edits: &[Edit], text: Rope) {
        for edit in edits {
            let (start_byte, old_end_byte) = (edit.at, edit.at + edit.removed.len());
            let input = InputEdit {
                start_byte,
                old_end_byte,
                new_end_byte: edit.at + edit.inserted.len(),
                start_position: point(edit.start),
                old_end_position: point(edit.old_end),
                new_end_position: point(edit.new_end),
            };
            if let Some(tree) = &mut self.tree {
                tree.edit(&input);
                self.stale = true;
            }
            for inner in &mut self.inner {
                let ranges = inner.tree.included_ranges();
                let (first, last) = (ranges.first().map_or(0, |r| r.start_byte), ranges.last().map_or(0, |r| r.end_byte));
                inner.stale |= start_byte <= last && old_end_byte >= first;
                inner.tree.edit(&input);
            }
        }
        self.text = text;
    }

    /// The spans on each of `lines` (which are ranges of them), in bytes from the line's start.
    /// `None` when it was stopped; it can be asked again.
    pub fn colors(&mut self, lines: &[Range<usize>], stop: &AtomicBool) -> Option<Vec<(usize, Vec<Span>)>> {
        // (It can be there now, or be another one.)
        let grammar = self.languages.grammar(&self.language);
        if grammar.as_ref().map(Arc::as_ptr) != self.grammar.as_ref().map(Arc::as_ptr) {
            (self.tree, self.inner, self.grammar) = (None, Vec::new(), grammar);
        }
        let count = self.text.len_lines();
        let lines: Vec<Range<usize>> = lines.iter().map(|l| l.start.min(count)..l.end.min(count)).collect();
        let Some(grammar) = self.grammar.clone() else {
            return Some(lines.into_iter().flatten().map(|l| (l, Vec::new())).collect());
        };
        let mut reading = Reading { languages: &self.languages, text: &self.text, stop, old: std::mem::take(&mut self.inner), inner: Vec::new() };
        if self.tree.is_none() || self.stale {
            let Some(tree) = reading.parse(&grammar, &[], self.tree.as_ref()) else {
                self.inner = reading.old;
                return None;
            };
            (self.tree, self.stale, self.unfolded) = (Some(tree), false, true);
        }
        let tree = self.tree.as_ref().expect("it was just read");
        let mut out = Vec::new();
        for lines in lines {
            let mut line = lines.start;
            while line < lines.end {
                // As many lines at once as aren't too long.
                let first = line;
                while line < lines.end && self.text.line(line).len_bytes() <= FAR {
                    line += 1;
                }
                if first < line {
                    let spans = reading.spans(&grammar, tree, self.start(first)..self.start(line));
                    self.by_line(first..line, &spans, &mut out);
                }
                if line < lines.end {
                    let start = self.start(line);
                    let spans = reading.spans(&grammar, tree, start..start + FAR);
                    self.by_line(line..line + 1, &spans, &mut out);
                    line += 1;
                }
            }
        }
        self.inner = reading.inner;
        Some(out)
    }

    /// What can be folded in all of the text, if `colors` has read it (again) since the last
    /// time.
    pub fn folds(&mut self, stop: &AtomicBool) -> Option<Vec<Fold>> {
        let tree = self.tree.as_ref().filter(|_| self.unfolded && !self.stale)?;
        let folds = folds::folds(tree, &self.text, stop)?;
        self.unfolded = false;
        Some(folds)
    }

    fn start(&self, line: usize) -> usize {
        self.text.line_to_byte(line)
    }

    fn by_line(&self, lines: Range<usize>, spans: &[Span], out: &mut Vec<(usize, Vec<Span>)>) {
        let mut next = 0;
        for line in lines {
            let start = self.start(line);
            // (Without its line break.)
            let end = if line + 1 < self.text.len_lines() { self.start(line + 1) - 1 } else { self.text.len_bytes() };
            next += spans[next..].iter().take_while(|s| s.end <= start).count();
            let on = spans[next..].iter().take_while(|s| s.start < end).map(|s| Span { start: s.start.max(start) - start, end: s.end.min(end) - start, name: s.name.clone() });
            out.push((line, on.filter(|s| s.start < s.end).collect()));
        }
    }
}
