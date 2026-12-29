//! An open file: its text, undo and marks.

use std::collections::BTreeMap;
use std::ops::Range;

use ed_proto::{Edit, FileId, Fold, Hint, Line, Pos, Room};

use crate::folds::{self, Closed};
use crate::global::Marked;
use crate::marks::{moved, Changed};
use crate::options::Indent;
use crate::text::Text;
use crate::undo::{Change, History, Mark};

/// What was selected last, for `gv` and `'<,'>`.
#[derive(Clone, Copy, Debug)]
pub struct Selected {
    pub anchor: Pos,
    pub cursor: Pos,
    pub shape: vimlet::Shape,
}

/// Places in a file that a user or a command set.
pub struct Places {
    marks: BTreeMap<char, Pos>,
    selected: Option<Selected>,
    inserted: Option<Pos>,
}

pub struct File {
    pub id: FileId,
    pub path: Option<String>,
    pub text: Text,
    /// Its last line ends with a line break too.
    ending: bool,
    /// It had nothing in it, not even a line break.
    empty: bool,
    /// Its line breaks are Windows'. They aren't in `text`.
    crlf: bool,
    pub version: u64,
    pub history: History,
    /// `a` to `z`.
    pub marks: BTreeMap<char, Pos>,
    pub selected: Option<Selected>,
    /// Where the last insertion ended, for `gi`.
    pub inserted: Option<Pos>,
    /// Where it was changed, for `g;`.
    pub changed: Changed,
    /// Where the cursor was when no split showed it any more.
    pub cursor: Pos,
    /// And what was folded there.
    pub closed: Closed,
    /// What can be folded, as its grammar has it.
    pub folds: Option<Vec<Fold>>,
    /// What is shown between its characters, in the order of the text.
    pub hints: Vec<Hint>,
    pub indent: Indent,
    /// The lines that `:g` hasn't come to yet.
    pub marked: Marked,
    /// The state being written, until the engine says how that went.
    pub writing: Option<u64>,
}

impl File {
    pub fn new(id: FileId, path: Option<String>, contents: &str, indent: Indent) -> File {
        let (text, ending, crlf) = split(contents);
        File {
            id,
            path,
            text,
            ending,
            empty: contents.is_empty(),
            crlf,
            version: 0,
            history: History::saved(),
            marks: BTreeMap::new(),
            selected: None,
            inserted: None,
            changed: Changed::default(),
            cursor: Pos::default(),
            closed: Closed::default(),
            folds: None,
            hints: Vec::new(),
            indent,
            marked: Marked::default(),
            writing: None,
        }
    }

    /// Room for a whole line in one row.
    pub fn endless(&self) -> Room {
        Room { width: f32::MAX, tab: self.indent.tabstop, wrap: false }
    }

    /// The hints in a line.
    pub fn hints_on(&self, line: usize) -> &[Hint] {
        let until = |line: usize| self.hints.partition_point(|h| (h.at.line as usize) < line);
        &self.hints[until(line)..until(line + 1)]
    }

    /// The line `number`, whose text is `text`, as it is shown.
    pub fn line<'a>(&'a self, text: &'a str, number: usize) -> Line<'a> {
        Line { text, hints: self.hints_on(number) }
    }

    /// Its line breaks and the end of its last line are to be as in `other`. Whether they weren't.
    pub fn end_lines_as(&mut self, other: &File) -> bool {
        let ends = |f: &File| (f.ending, f.crlf, f.empty);
        let differ = ends(self) != ends(other);
        (self.ending, self.crlf, self.empty) = ends(other);
        differ
    }

    /// Whether its last line ends with a line break on disk. (That one isn't in `text`.)
    pub fn ends_with_break(&self) -> bool {
        self.ending && !(self.empty && self.text.len() == 0)
    }

    /// What goes to disk.
    pub fn contents(&self) -> String {
        let mut text = self.text.to_text();
        if self.ends_with_break() {
            text.push('\n');
        }
        if self.crlf {
            text = text.replace('\n', "\r\n");
        }
        text
    }

    /// Whether there is nothing in it, and never was.
    pub fn untouched(&self) -> bool {
        self.path.is_none() && self.text.len() == 0 && !self.history.modified()
    }

    /// Replace `range` by `text`, with the cursor at `before`.
    pub fn change(&mut self, range: Range<usize>, text: &str, before: Pos) -> Edit {
        let edit = self.replace(range, text);
        self.history.record(Change { at: edit.at, removed: edit.removed.clone(), inserted: edit.inserted.clone() }, before);
        let lost = self.keep_places(&edit);
        self.history.lost(lost);
        edit
    }

    /// Undo what was changed since `mark`, as if it had never been.
    pub fn roll_back(&mut self, mark: Mark) -> Vec<Edit> {
        let (changes, lost) = self.history.roll_back(mark);
        let mut edits = Vec::new();
        for change in changes {
            let edit = self.replace(change.at..change.at + change.inserted.len(), &change.removed);
            self.keep_places(&edit);
            edits.push(edit);
        }
        self.marks.extend(lost);
        edits
    }

    /// The marks and the like, to put them back (`set_places`).
    pub fn places(&self) -> Places {
        Places { marks: self.marks.clone(), selected: self.selected, inserted: self.inserted }
    }

    pub fn set_places(&mut self, places: Places) {
        (self.marks, self.selected, self.inserted) = (places.marks, places.selected, places.inserted);
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> Edit {
        let (start, old_end) = (self.text.pos(range.start), self.text.pos(range.end));
        let removed = self.text.slice(range.clone()).into_owned();
        let at = range.start;
        self.text.replace(range, text);
        self.version += 1;
        Edit { start, old_end, new_end: self.text.pos(at + text.len()), at, removed, inserted: text.to_owned() }
    }

    /// Move the marks along with `edit`. Those whose lines it deleted are gone.
    fn keep_places(&mut self, edit: &Edit) -> Vec<(char, Pos)> {
        let mut lost = Vec::new();
        self.marks.retain(|name, pos| match moved(*pos, edit) {
            Some(new) => {
                *pos = new;
                true
            }
            None => {
                lost.push((*name, *pos));
                false
            }
        });
        let near = |pos: &mut Pos| *pos = moved(*pos, edit).unwrap_or(edit.start);
        if let Some(selected) = &mut self.selected {
            near(&mut selected.anchor);
            near(&mut selected.cursor);
        }
        self.inserted.iter_mut().for_each(near);
        near(&mut self.cursor);
        self.changed.edited(edit);
        self.marked.edited(edit);
        self.closed.edited(edit);
        if let Some(known) = &mut self.folds {
            *known = folds::moved(known, edit);
        }
        if !self.hints.is_empty() {
            self.keep_hints(edit);
        }
        lost
    }

    /// Move the hints along with `edit`. Those of what it deleted are gone.
    fn keep_hints(&mut self, edit: &Edit) {
        let (start, old, new) = (edit.start, edit.old_end, edit.new_end);
        self.hints.retain_mut(|h| {
            // (What is typed at its place goes on the other side of what it is about.)
            let stays = h.at < start || (h.at == start && (h.of_next || old > start));
            if stays {
                return true;
            }
            if h.at < old {
                return false;
            }
            let byte = if h.at.line == old.line { h.at.byte - old.byte + new.byte } else { h.at.byte };
            h.at = Pos::new(h.at.line - old.line + new.line, byte);
            true
        });
        self.hints.sort_by_key(|h| h.at);
    }

    /// Undo or redo one step: what changed, and where the cursor goes. `None` when there is
    /// none.
    pub fn undo(&mut self, redo: bool) -> Option<(Vec<Edit>, usize)> {
        let step = if redo { self.history.redo() } else { self.history.undo() }?.clone();
        let mut edits = Vec::new();
        // The first and last line that are different now.
        let (mut first, mut last) = (usize::MAX, 0);
        let mut one = |file: &mut File, at: usize, removed: &str, inserted: &str| {
            let line = file.text.line_of(at);
            let old = file.text.line(line).into_owned();
            let edit = file.replace(at..at + removed.len(), inserted);
            file.keep_places(&edit);
            let same = file.text.line(line) == old;
            // (Lines counted before this change move with it.)
            if first != usize::MAX && line < first {
                last = (last + edit.new_end.line as usize).saturating_sub(edit.old_end.line as usize);
            }
            first = first.min(line + usize::from(same));
            last = last.max(edit.new_end.line as usize);
            edits.push(edit);
        };
        if redo {
            step.changes.iter().for_each(|c| one(self, c.at, &c.removed, &c.inserted));
        } else {
            step.changes.iter().rev().for_each(|c| one(self, c.at, &c.inserted, &c.removed));
            self.marks.extend(step.lost.iter().copied());
        }
        // As Vim does: back to where the cursor was, unless that is away from the change.
        let before = step.before.line as usize;
        let cursor = if (first.saturating_sub(1)..=last + 1).contains(&before) && before <= self.text.last_line() {
            self.text.at(step.before)
        } else {
            self.text.first_non_blank(first.min(self.text.last_line()))
        };
        Some((edits, cursor))
    }
}

/// The text of a file that has `contents`, whether its last line has a line break, and whether
/// they are Windows'.
pub fn split(contents: &str) -> (Text, bool, bool) {
    let crlf = contents.contains("\r\n") && contents.bytes().filter(|b| *b == b'\n').count() == contents.matches("\r\n").count();
    let contents = if crlf { contents.replace("\r\n", "\n").into() } else { std::borrow::Cow::Borrowed(contents) };
    match contents.strip_suffix('\n') {
        Some(text) => (Text::new(text), true, crlf),
        // (What is typed into an empty file gets a line break at its end.)
        None => (Text::new(&contents), contents.is_empty(), crlf),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(contents: &str) -> File {
        File::new(FileId(1), None, contents, Indent::default())
    }

    #[test]
    fn hints_stay_with_what_they_are_about() {
        let mut f = file("let x = f(1);\n");
        let hint = |byte, text: &str, of_next| Hint { at: Pos::new(0, byte), text: text.into(), of_next };
        f.hints = vec![hint(5, ": i32", false), hint(10, "a: ", true)];
        let is = |f: &File| f.hints.iter().map(|h| (h.at.line, h.at.byte)).collect::<Vec<_>>();
        f.change(5..5, "y", Pos::default());
        assert_eq!(is(&f), [(0, 6), (0, 11)]);
        f.change(11..11, "2", Pos::default());
        assert_eq!(is(&f), [(0, 6), (0, 11)]);
        f.change(0..0, "\n  ", Pos::default());
        assert_eq!((is(&f), f.hints_on(0).len(), f.hints_on(1).len()), (vec![(1, 8), (1, 13)], 0, 2));
        // What it was about is gone.
        f.change(7..10, "", Pos::default());
        assert_eq!(is(&f), [(1, 10)]);
        f.undo(false).unwrap();
        assert_eq!(is(&f), [(0, 10)]);
    }

    #[test]
    fn a_file_is_written_as_it_was_read() {
        for contents in ["", "\n", "a", "a\n", "a\n\n", "a\r\nb\r\n", "a\r\nb", "a\r\nb\n", "\r"] {
            assert_eq!(file(contents).contents(), contents, "{contents:?}");
        }
        assert_eq!(file("a\r\nb\r\n").text.to_text(), "a\nb");
        assert_eq!(file("a\r\nb\n").text.line(0), "a\r");
    }

    #[test]
    fn what_is_typed_into_an_empty_file_ends_with_a_line_break() {
        let mut file = file("");
        file.change(0..0, "hello", Pos::default());
        assert_eq!(file.contents(), "hello\n");
        file.undo(false);
        assert_eq!(file.contents(), "");
    }

    #[test]
    fn what_goes_wrong_was_never_there() {
        let mut file = file("one\ntwo\nthree\n");
        file.marks.insert('a', Pos::new(1, 1));
        file.change(0..0, "x", Pos::default());
        file.history.close();
        file.change(1..1, "y", Pos::default());
        file.history.close();
        file.undo(false).unwrap();
        let state = file.history.state();
        // With nothing open: there is no step then, and there is still something to redo.
        let mark = file.history.mark();
        file.change(1..1, "z", Pos::default());
        file.change(6..10, "", Pos::default());
        let inner = file.history.mark();
        file.change(0..0, "q", Pos::default());
        assert_eq!(file.roll_back(inner).len(), 1);
        assert_eq!(file.text.to_text(), "xzone\nthree");
        assert_eq!(file.roll_back(mark).len(), 2);
        assert_eq!((file.text.to_text().as_str(), file.history.state()), ("xone\ntwo\nthree", state));
        assert_eq!(file.marks[&'a'], Pos::new(1, 1));
        file.undo(true).unwrap();
        assert_eq!(file.text.to_text(), "xyone\ntwo\nthree");
        // In a step that goes on, only what came after the mark.
        file.change(2..2, "a", Pos::default());
        let mark = file.history.mark();
        file.change(3..3, "b", Pos::default());
        file.roll_back(mark);
        file.change(3..3, "c", Pos::default());
        assert_eq!(file.text.to_text(), "xyacone\ntwo\nthree");
        file.undo(false).unwrap();
        assert_eq!(file.text.to_text(), "xyone\ntwo\nthree");
    }

    #[test]
    fn undo_brings_marks_back_and_knows_the_saved_text() {
        let mut file = file("one\ntwo\nthree\n");
        file.marks.insert('a', Pos::new(1, 2));
        file.marks.insert('b', Pos::new(2, 1));
        assert!(!file.history.modified());
        file.change(4..8, "", Pos::new(1, 0));
        file.history.close();
        assert!(file.history.modified());
        assert_eq!(file.marks.iter().collect::<Vec<_>>(), [(&'b', &Pos::new(1, 1))]);
        let (edits, cursor) = file.undo(false).unwrap();
        assert_eq!((edits.len(), cursor), (1, 4));
        assert_eq!(file.marks.iter().collect::<Vec<_>>(), [(&'a', &Pos::new(1, 2)), (&'b', &Pos::new(2, 1))]);
        assert!(!file.history.modified());
        file.undo(true).unwrap();
        assert_eq!(file.text.to_text(), "one\nthree");
        // Another text than the saved one, after as many changes.
        let state = file.history.state();
        file.history.set_saved(state);
        file.undo(false).unwrap();
        file.change(0..1, "", Pos::default());
        assert!(file.history.modified());
    }
}
