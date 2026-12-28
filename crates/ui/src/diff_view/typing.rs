//! Typing in the diff: the lines of the new side, where that is a file (or what an agent
//! proposes), can be written in place. The diff is made again as one types; the file isn't
//! touched until it is done (Esc), when what changed goes to the app as one `Edit::Revert`:
//! these lines become those.

use std::collections::BTreeSet;
use std::ops::Range;

use egui::{Event, Key, Modifiers};

use super::model::{Body, Diff, Op, Row, SplitRow};
use super::source::{Job, Span};
use super::{Action, Cursor, DiffView, Edit, Mode, Rows, Side, Status};

/// A place in the new side: a line, and a byte in it.
type At = (usize, usize);

/// Lines `at..at + out.len()` were `out` and became `put`.
#[derive(Clone, Debug)]
struct Step {
    at: usize,
    out: Vec<String>,
    put: Vec<String>,
    before: At,
    after: At,
}

/// What is being typed.
#[derive(Debug)]
pub struct Typing {
    pub section: usize,
    pub line: usize,
    /// The byte of the line that the cursor is before.
    pub col: usize,
    /// The column (in characters) that up and down keep to.
    want: Option<usize>,
    /// The new side as it was.
    was: Vec<String>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The last step was letters: the next ones are part of it.
    letters: bool,
    /// The key that began it still comes as text.
    pub(super) began: bool,
    /// It was handed over, and the app didn't say yet how it went.
    sent: bool,
    /// It couldn't be written: another Esc leaves it.
    refused: bool,
    /// Colors are being made; they are wanted again.
    coloring: bool,
    recolor: bool,
}

#[cfg(test)]
impl Typing {
    pub fn is_coloring(&self) -> bool {
        self.coloring
    }
}

/// How far `new` is `old` from its start and from its end, at whole characters.
fn same_ends(old: &str, new: &str) -> (usize, usize) {
    let head: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum();
    let tail = old[head..].chars().rev().zip(new[head..].chars().rev()).take_while(|(a, b)| a == b).map(|(c, _)| c.len_utf8()).sum();
    (head, tail)
}

/// The colors of a line that was `old` and is `new`, until they are made again.
fn moved_spans(spans: &[Span], old: &str, new: &str) -> Vec<Span> {
    let (head, tail) = same_ends(old, new);
    let to = |at: usize| {
        if at < head {
            at
        } else if at >= old.len() - tail {
            (at + new.len()).saturating_sub(old.len())
        } else {
            head
        }
    };
    let moved = spans.iter().map(|s| Span { start: if s.start <= head { s.start } else { to(s.start) }, end: to(s.end), ..*s });
    moved.filter(|s| s.start < s.end).collect()
}

/// What Tab types in a file with these lines: a tab, or as many spaces as its lines go in by.
fn indent(lines: &[String]) -> String {
    let mut least = None;
    for line in lines {
        if line.starts_with('\t') {
            return "\t".into();
        }
        let n = line.len() - line.trim_start_matches(' ').len();
        if n > 1 && n < line.len() {
            least = Some(least.map_or(n, |l: usize| l.min(n)));
        }
    }
    " ".repeat(least.unwrap_or(4).min(8))
}

/// The start of the word before `col`, and the end of the one after it.
fn word_before(line: &str, col: usize) -> usize {
    let head = line[..col].trim_end();
    let Some(last) = head.chars().next_back() else { return 0 };
    let word = |c: char| c.is_alphanumeric() || c == '_';
    head.trim_end_matches(|c: char| !c.is_whitespace() && word(c) == word(last)).len()
}

fn word_after(line: &str, col: usize) -> usize {
    let rest = line[col..].trim_start();
    let Some(first) = rest.chars().next() else { return line.len() };
    let word = |c: char| c.is_alphanumeric() || c == '_';
    line.len() - rest.trim_start_matches(|c: char| !c.is_whitespace() && word(c) == word(first)).len()
}

impl DiffView {
    pub fn is_typing(&self) -> bool {
        self.typing.is_some()
    }

    /// The new side of section `i` can be typed in.
    pub(super) fn can_type(&self, i: usize) -> bool {
        let Some(s) = self.sections.get(i).filter(|_| self.writable) else { return false };
        let side = s.spec.right == Side::Disk || (self.mode == Mode::Proposal && matches!(s.spec.right, Side::Text(_)));
        side && !s.folded && s.status() != Status::Deleted && s.diff().is_some_and(|d| !d.new.is_empty())
    }

    /// The line of the new side that row `c` is, or (a removed line) is at.
    fn new_line_at(&self, c: Cursor) -> Option<usize> {
        let at = match &self.sections.get(c.section)?.rows.as_ref()?.2 {
            Rows::Unified(v) => match v.get(c.row?)? {
                Row::Line(l) => l.at,
                Row::Fold { .. } => return None,
            },
            Rows::Split(v) => match v.get(c.row?)? {
                SplitRow::Pair { at, .. } => *at,
                SplitRow::Fold { .. } => return None,
            },
        };
        let lines = self.sections[c.section].diff()?.new.len();
        Some(at.min(lines.checked_sub(1)?))
    }

    /// Begin at row `c`: before its first letter, or before the character `column` (tabs count
    /// as the spaces they show as). The app is told, and can say no (`forget_typing`).
    pub(super) fn begin_typing(&mut self, c: Cursor, column: Option<usize>) -> Option<Action> {
        if self.typing.is_some() || !self.can_type(c.section) {
            return None;
        }
        let line = self.new_line_at(c)?;
        let i = c.section;
        // (What is being read of it would take the place of what is typed.)
        self.serial += 1;
        let s = &mut self.sections[i];
        (s.serial, s.requested, s.colors_asked) = (self.serial, false, false);
        let around = self.around(i, line);
        let d = self.diff_mut(i)?;
        d.keep = around;
        let text = d.new[line].clone();
        let col = match column {
            Some(n) => super::paint::byte_at(&text, n),
            None => text.len() - text.trim_start().len(),
        };
        let was = d.new.clone();
        self.anchor = None;
        self.typing = Some(Typing { section: i, line, col, want: None, was, undo: Vec::new(), redo: Vec::new(), letters: false, began: false, sent: false, refused: false, coloring: false, recolor: false });
        self.follow_typing();
        Some(Action::Typing { path: self.sections[i].spec.path.clone() })
    }

    /// The lines of the new side that show around `line`, up to a fold on either side: they stay.
    fn around(&self, i: usize, line: usize) -> Range<usize> {
        let s = &self.sections[i];
        let shown = s.diff().map(|d| d.shown(self.context, &s.expanded).1).unwrap_or_default();
        shown.into_iter().find(|r| r.contains(&line)).unwrap_or(line..line + 1)
    }

    fn diff_mut(&mut self, i: usize) -> Option<&mut Diff> {
        match &mut self.sections.get_mut(i)?.loaded.as_mut()?.body {
            Body::Text(d) => Some(d),
            _ => None,
        }
    }

    /// Nothing of what was typed is kept: the file is read again.
    pub fn forget_typing(&mut self) {
        if let Some(t) = self.typing.take() {
            if let Some(s) = self.sections.get_mut(t.section) {
                s.stale = true;
            }
        }
    }

    /// It is done: what the app is to write, if anything changed. (It says `refresh` when it is
    /// written, or `cancel_edit`: then the typing goes on.)
    pub fn finish_typing(&mut self) -> Option<Action> {
        let t = self.typing.as_ref()?;
        let new = &self.sections[t.section].diff()?.new;
        if *new == t.was {
            self.forget_typing();
            return None;
        }
        let head = t.was.iter().zip(new).take_while(|(a, b)| a == b).count();
        let tail = t.was[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
        let (expect, put) = (t.was[head..t.was.len() - tail].to_vec(), new[head..new.len() - tail].to_vec());
        let path = self.sections[t.section].spec.path.clone();
        self.typing.as_mut()?.sent = true;
        Some(Action::Edit(Edit::Revert { path, start: head, expect, put }))
    }

    /// The app wrote the file at `path` (none: some files), or didn't.
    pub(super) fn typing_written(&mut self, path: Option<&str>) {
        let written = |t: &mut Typing| t.sent && path.is_none_or(|p| self.sections.get(t.section).is_some_and(|s| s.spec.path == p));
        if self.typing.take_if(written).is_some() {
            self.prepare();
        }
    }

    pub(super) fn typing_refused(&mut self) {
        if let Some(t) = self.typing.as_mut().filter(|t| t.sent) {
            (t.sent, t.refused) = (false, true);
        }
    }

    /// What was typed so far of the lines that changed.
    pub fn typed(&self) -> Option<String> {
        let t = self.typing.as_ref()?;
        let new = &self.sections[t.section].diff()?.new;
        let head = t.was.iter().zip(new).take_while(|(a, b)| a == b).count();
        let tail = t.was[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
        Some(new[head..new.len() - tail].join("\n")).filter(|t| !t.is_empty())
    }

    /// The row and the byte the cursor is at in section `i`, to draw it.
    pub(super) fn caret(&self, i: usize) -> Option<At> {
        self.typing.as_ref().filter(|t| t.section == i).map(|t| (t.line, t.col))
    }

    /// Put the cursor at the character `column` of row `c`, if that is in what is typed in.
    /// Whether it is.
    pub(super) fn point_typing(&mut self, c: Cursor, column: usize) -> bool {
        if !self.typing.as_ref().is_some_and(|t| t.section == c.section) {
            return false;
        }
        let Some(line) = self.new_line_at(c) else { return false };
        let col = super::paint::byte_at(self.line_text(line), column);
        self.put_cursor((line, col));
        true
    }

    fn line_text(&self, line: usize) -> &str {
        let text = self.typing.as_ref().and_then(|t| self.sections[t.section].diff()?.new.get(line));
        text.map_or("", String::as_str)
    }

    fn put_cursor(&mut self, (line, col): At) {
        if let Some(t) = &mut self.typing {
            (t.line, t.col, t.want, t.letters) = (line, col, None, false);
        }
        self.follow_typing();
    }

    /// The cursor's row is the one that is typed in, and in view (a fold gives way to it).
    fn follow_typing(&mut self) {
        let Some((i, line, col)) = self.typing.as_ref().map(|t| (t.section, t.line, t.col)) else { return };
        if let Some(d) = self.diff_mut(i) {
            let keep = d.keep.start.min(line)..d.keep.end.max(line + 1);
            if keep != d.keep {
                d.keep = keep;
                self.sections[i].rows = None;
            }
        }
        self.prepare();
        self.place_typing();
        self.reveal(false);
        // (Sideways too, with some room to see what comes next.)
        let x = super::paint::column_of(self.line_text(line), col) as f32 * self.geom.char_w;
        let room = (self.code_w - self.geom.char_w * 4.0).max(self.geom.char_w);
        self.scroll_x = self.scroll_x.clamp((x - room).max(0.0), x);
    }

    /// The cursor's row, as the rows are now.
    pub(super) fn place_typing(&mut self) {
        let Some((i, line)) = self.typing.as_ref().map(|t| (t.section, t.line)) else { return };
        let row = self.sections[i].rows.as_ref().and_then(|(.., rows)| match rows {
            Rows::Unified(v) => v.iter().position(|r| matches!(r, Row::Line(l) if l.new == Some(line))),
            Rows::Split(v) => v.iter().position(|r| matches!(r, SplitRow::Pair { right: Some(c), .. } if c.line == line)),
        });
        self.cursor = Cursor { section: i, row };
    }

    /// Lines `at` of the new side become `put`, and the diff is made again.
    fn replace(&mut self, at: Range<usize>, put: Vec<String>, cursor: At) {
        let Some(i) = self.typing.as_ref().map(|t| t.section) else { return };
        self.serial += 1;
        let serial = self.serial;
        let s = &mut self.sections[i];
        let Some(Body::Text(d)) = s.loaded.as_ref().map(|l| &l.body) else { return };
        let out: Vec<String> = d.new[at.clone()].to_vec();
        let mut new = d.new.clone();
        let count = put.len();
        new.splice(at.clone(), put.iter().cloned());
        let mut next = d.with_new(new);
        next.keep = d.keep.start.min(at.start)..(d.keep.end.max(at.end) + count - at.len());
        // The runs that a click opened are the same ones, by their first line.
        let first = |op: usize| if let Some(Op::Equal { old, .. }) = d.ops.get(op) { Some(*old) } else { None };
        let holds = |line: usize| next.ops.iter().position(|op| matches!(op, Op::Equal { old, len, .. } if (*old..old + len).contains(&line)));
        s.expanded = s.expanded.iter().filter_map(|op| holds(first(*op)?)).collect::<BTreeSet<_>>();
        if let Some(l) = &mut s.loaded {
            if let Some(colors) = &mut l.colors {
                let had: Vec<_> = colors.new.get(at.clone()).map(<[_]>::to_vec).unwrap_or_default();
                // (The first line that was there goes on as the first one, and the last as the last.)
                let of = |k: usize| {
                    let from = if k == 0 { 0 } else { (k + out.len()).checked_sub(count)? };
                    let spans = had.get(from)?.as_ref()?;
                    Some(moved_spans(spans, &out[from], &put[k]))
                };
                let made: Vec<_> = (0..count).map(|k| Some(of(k).unwrap_or_default())).collect();
                if colors.new.len() >= at.end {
                    colors.new.splice(at.clone(), made);
                }
            }
            l.body = Body::Text(next);
        }
        (s.rows, s.serial, s.colors_asked) = (None, serial, false);
        if let Some(t) = &mut self.typing {
            (t.line, t.col, t.want, t.refused) = (cursor.0, cursor.1, None, false);
        }
        self.follow_typing();
        self.color_typing();
    }

    /// Ask for the colors of the new side's lines that show, one time after another.
    fn color_typing(&mut self) {
        let (Some(t), Some(coloring)) = (&mut self.typing, &self.coloring) else { return };
        t.recolor = t.coloring;
        if t.coloring {
            return;
        }
        let s = &self.sections[t.section];
        let Some(d) = s.diff() else { return };
        let shown = (Vec::new(), d.shown(self.context, &s.expanded).1);
        t.coloring = true;
        let job = Job::Colors { index: t.section, serial: s.serial, path: s.spec.path.clone(), old: d.old.clone(), new: d.new.clone(), coloring: coloring.clone(), shown };
        self.worker.send(job, true);
    }

    /// Colors of section `i` came, of what it is now or was before.
    pub(super) fn typing_colored(&mut self, i: usize) {
        let Some(t) = self.typing.as_mut().filter(|t| t.section == i) else { return };
        t.coloring = false;
        if t.recolor {
            self.color_typing();
        }
    }

    /// `from..to` becomes `text`. `letters`: it goes with the letters typed before it.
    fn write(&mut self, from: At, to: At, text: &str, letters: bool) {
        let (a, b) = (self.line_text(from.0)[..from.1].to_owned(), self.line_text(to.0)[to.1..].to_owned());
        let Some(t) = &self.typing else { return };
        let Some(d) = self.sections[t.section].diff() else { return };
        let out = d.new[from.0..=to.0].to_vec();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut put: Vec<String> = format!("{a}{text}").split('\n').map(str::to_owned).collect();
        let last = put.len() - 1;
        let after = (from.0 + last, put[last].len());
        put[last] += &b;
        if put == out {
            return;
        }
        let step = Step { at: from.0, out, put: put.clone(), before: (t.line, t.col), after };
        self.replace(from.0..to.0 + 1, put, after);
        let Some(t) = &mut self.typing else { return };
        t.redo.clear();
        match t.undo.last_mut().filter(|_| letters && t.letters) {
            Some(last) if last.at == step.at && last.put == step.out => (last.put, last.after) = (step.put, step.after),
            _ => t.undo.push(step),
        }
        t.letters = letters;
    }

    fn step_back(&mut self, back: bool) {
        let Some(t) = &mut self.typing else { return };
        let Some(s) = (if back { t.undo.pop() } else { t.redo.pop() }) else { return };
        let (now, then, at) = if back { (&s.put, &s.out, s.before) } else { (&s.out, &s.put, s.after) };
        let (range, then) = (s.at..s.at + now.len(), then.clone());
        self.replace(range, then, at);
        if let Some(t) = &mut self.typing {
            t.letters = false;
            if back { t.redo.push(s) } else { t.undo.push(s) }
        }
    }

    /// Undo or redo what was typed. (After it is written, that is the text's own undo.)
    pub fn undo_typing(&mut self, back: bool) {
        self.step_back(back);
    }

    /// Something pasted.
    pub fn paste(&mut self, text: &str) {
        if let Some(at) = self.typing.as_ref().map(|t| (t.line, t.col)) {
            self.write(at, at, text, false);
        }
    }

    /// The place before (or after) `at`: a character, or a line's end.
    fn beside(&self, (line, col): At, forward: bool) -> At {
        let text = self.line_text(line);
        if forward {
            match text[col..].chars().next() {
                Some(c) => (line, col + c.len_utf8()),
                None if line + 1 < self.lines_typed() => (line + 1, 0),
                None => (line, col),
            }
        } else {
            match text[..col].chars().next_back() {
                Some(c) => (line, col - c.len_utf8()),
                None if line > 0 => (line - 1, self.line_text(line - 1).len()),
                None => (0, 0),
            }
        }
    }

    fn lines_typed(&self) -> usize {
        self.typing.as_ref().and_then(|t| self.sections[t.section].diff()).map_or(0, |d| d.new.len())
    }

    fn move_line(&mut self, by: isize) {
        let Some(t) = &self.typing else { return };
        let want = t.want.unwrap_or_else(|| super::paint::column_of(self.line_text(t.line), t.col));
        let line = t.line.saturating_add_signed(by).min(self.lines_typed().saturating_sub(1));
        self.put_cursor((line, super::paint::byte_at(self.line_text(line), want)));
        if let Some(t) = &mut self.typing {
            t.want = Some(want);
        }
    }

    /// A key, or text, while one types.
    pub fn typing_event(&mut self, event: &Event) -> Option<Action> {
        self.prepare();
        let t = self.typing.as_mut()?;
        match event {
            Event::Text(_) if std::mem::take(&mut t.began) => {}
            Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) => {
                let at = (t.line, t.col);
                self.write(at, at, text, true);
            }
            Event::Paste(text) => self.paste(text),
            Event::Key { key, pressed: true, modifiers, .. } => {
                t.began = false;
                return self.typing_key(*key, *modifiers);
            }
            _ => {}
        }
        None
    }

    fn typing_key(&mut self, key: Key, m: Modifiers) -> Option<Action> {
        let t = self.typing.as_ref()?;
        let at = (t.line, t.col);
        let text = self.line_text(at.0);
        let (len, last) = (text.len(), self.lines_typed().saturating_sub(1));
        let (word, end) = (m.alt, m.mac_cmd);
        let page = self.page();
        match key {
            Key::Escape if t.refused => self.forget_typing(),
            Key::Escape => return self.finish_typing(),
            Key::ArrowLeft if end => self.put_cursor((at.0, 0)),
            Key::ArrowRight if end => self.put_cursor((at.0, len)),
            Key::ArrowLeft if word && at.1 > 0 => self.put_cursor((at.0, word_before(text, at.1))),
            Key::ArrowRight if word && at.1 < len => self.put_cursor((at.0, word_after(text, at.1))),
            Key::ArrowLeft | Key::ArrowRight => self.put_cursor(self.beside(at, key == Key::ArrowRight)),
            Key::ArrowUp if end => self.put_cursor((0, 0)),
            Key::ArrowDown if end => self.put_cursor((last, self.line_text(last).len())),
            Key::ArrowUp => self.move_line(-1),
            Key::ArrowDown => self.move_line(1),
            Key::PageUp => self.move_line(-page),
            Key::PageDown => self.move_line(page),
            Key::Home => self.put_cursor((at.0, 0)),
            Key::End => self.put_cursor((at.0, len)),
            Key::A if m.ctrl => self.put_cursor((at.0, 0)),
            Key::E if m.ctrl => self.put_cursor((at.0, len)),
            Key::Backspace if end && at.1 > 0 => self.write((at.0, 0), at, "", false),
            Key::Backspace if word && at.1 > 0 => self.write((at.0, word_before(text, at.1)), at, "", false),
            Key::W if m.ctrl && at.1 > 0 => self.write((at.0, word_before(text, at.1)), at, "", false),
            Key::Backspace => self.write(self.beside(at, false), at, "", false),
            Key::Delete if word && at.1 < len => self.write(at, (at.0, word_after(text, at.1)), "", false),
            Key::Delete => self.write(at, self.beside(at, true), "", false),
            Key::Enter => {
                let start = text.len() - text.trim_start().len();
                let line = format!("\n{}", &text[..start.min(at.1)]);
                self.write(at, at, &line, false);
            }
            Key::Tab if !m.shift => {
                let typed = self.sections[t.section].diff().map_or_else(String::new, |d| indent(&d.new));
                self.write(at, at, &typed, false);
            }
            _ => {}
        }
        None
    }
}
