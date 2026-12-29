//! What vimlet asks for: edits, undo, and the places that only the core knows.

use std::ops::Range;

use ed_proto::{Covered, FileId, Key, Pos};
use vimlet::{
    Action, AppliedEdit, ByteOffset, DocumentVersion, DocumentView, EditTarget, HistoryCommand, HostOperation, HostOutcome, HostResult, InsertStyle, Mode,
    Motion, MotionResolver, OperationKind, Operator, Register, ResolvedRange, Shape, TargetRequest, TerminalGeometry, TextObjectKind,
    TextObjectScope, TextRange, Transaction,
};

use crate::cursors::shift;
use crate::file::{File, Selected};
use crate::keys::Did;
use crate::pairs::CLOSED;
use crate::registers::Name;
use crate::scripts::Call;
use crate::search::{self, Case, Pattern};
use crate::surround::SURROUND;
use crate::text::Text;
use crate::{objects, Core, Out, Search};

/// Edits of the core's own that vimlet knows by number, so that `.` repeats them.
pub const INCREASE: u64 = 1;
pub const DECREASE: u64 = 2;
/// `Ctrl-w`, `Ctrl-u` and Enter in insert mode.
pub const DELETE_WORD: u64 = 3;
pub const DELETE_LINE: u64 = 4;
pub const NEW_LINE: u64 = 5;
/// `J` and `gJ`
pub const JOIN: u64 = 6;
pub const JOIN_PLAIN: u64 = 7;
/// Backspace between two that go together, and Enter between brackets.
pub const UNPAIR: u64 = 8;
pub const OPEN_BETWEEN: u64 = 9;
/// Two numbers for each of `pairs::CLOSED`: both of them, and a step over the closing one.
pub const PAIR: u64 = 1 << 8;

/// Places and text objects that the core finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// `Typing::to`
    Place,
    /// `gj` and `gk`
    RowDown,
    RowUp,
    /// `H`, `M` and `L`
    Top,
    Middle,
    Bottom,
    /// `*` and `#`
    Word,
    WordBefore,
    /// `gn` and `gN`
    Match,
    MatchBefore,
    /// `it` and `at`
    InTag,
    Tag,
    /// The search typed for an operator, when `.` repeats it.
    Searched,
    /// `b`, `B`, `ge` and `gE`. (vimlet's don't stop at an empty line.)
    Back,
    BackBig,
    BackEnd,
    BackEndBig,
    /// `i(`, `i{`, `i[` and `i<`: over several lines they leave the brackets theirs.
    InRound,
    InCurly,
    InSquare,
    InAngle,
    /// `aw` and `aW` on an empty line.
    AroundEmpty,
    AroundEmptyBig,
    /// Where `s` in an operator goes, and the next such place, for `.`.
    Leap,
    LeapAgain,
    /// `g*` and `g#`
    PartWord,
    PartWordBefore,
    /// `+`, `-` and `_`
    LineBelow,
    LineAbove,
    LineHere,
    /// A text object of a plugin's, whichever.
    Plugins,
}

/// The text objects of plugins have the numbers from here on.
pub const OBJECTS: u64 = 1 << 32;

/// The target that vimlet knows by this number.
fn target_of(id: u64) -> Target {
    if id >= OBJECTS { Target::Plugins } else { TARGETS[id as usize] }
}

const TARGETS: [Target; 30] = [
    Target::Place,
    Target::RowDown,
    Target::RowUp,
    Target::Top,
    Target::Middle,
    Target::Bottom,
    Target::Word,
    Target::WordBefore,
    Target::Match,
    Target::MatchBefore,
    Target::InTag,
    Target::Tag,
    Target::Searched,
    Target::Back,
    Target::BackBig,
    Target::BackEnd,
    Target::BackEndBig,
    Target::InRound,
    Target::InCurly,
    Target::InSquare,
    Target::InAngle,
    Target::AroundEmpty,
    Target::AroundEmptyBig,
    Target::Leap,
    Target::LeapAgain,
    Target::PartWord,
    Target::PartWordBefore,
    Target::LineBelow,
    Target::LineAbove,
    Target::LineHere,
];

pub fn key(key: Key) -> vimlet::Key {
    match key {
        Key::Char(c) => vimlet::Key::Char(c),
        Key::Ctrl(c) => vimlet::Key::Ctrl(c),
        Key::Esc => vimlet::Key::Escape,
        Key::Enter => vimlet::Key::Enter,
        Key::Tab => vimlet::Key::Tab,
        Key::Backspace => vimlet::Key::Backspace,
        Key::Delete => vimlet::Key::Delete,
        Key::Left => vimlet::Key::Left,
        Key::Right => vimlet::Key::Right,
        Key::Up => vimlet::Key::Up,
        Key::Down => vimlet::Key::Down,
        Key::Home => vimlet::Key::Home,
        Key::End => vimlet::Key::End,
        Key::ShiftTab => vimlet::Key::Named("BackTab".into()),
        Key::PageUp => vimlet::Key::Named("PageUp".into()),
        Key::PageDown => vimlet::Key::Named("PageDown".into()),
        Key::Text(text) | Key::Snippet(text) => vimlet::Key::Text(text),
        Key::Named(name) => vimlet::Key::Named(name),
    }
}

pub fn document<'a>(file: &'a File, cursor: usize, selection: Option<vimlet::Selection>, geometry: &'a TerminalGeometry) -> DocumentView<'a> {
    DocumentView { text: &file.text, version: version(file), cursor: ByteOffset(cursor), selection, opaque: &[], geometry }
}

fn version(file: &File) -> DocumentVersion {
    DocumentVersion { id: file.id.0.into(), revision: file.version }
}

/// What `registers_before` found, for `take_registers`.
pub struct Written(u64);

/// What to replace, and by what.
pub(crate) type Changes = Vec<(Range<usize>, String)>;

impl Core {
    // Registers. vimlet pastes its unnamed one, and writes what it yanks and deletes there.

    /// Put the text of the register that was typed (or the unnamed one) where vimlet pastes
    /// from. Whether there is any.
    pub(crate) fn load_register(&mut self) -> bool {
        let register = self.registers.get(self.keys.register.unwrap_or(Name::Unnamed));
        let any = register.is_some();
        self.session.registers_mut().set('"', register.unwrap_or_else(|| Register::from_text("", Shape::Character)));
        any
    }

    pub(crate) fn registers_before(&mut self) -> Written {
        // vimlet writes a yank to `0` as well. With this there, a yank can be told from a delete.
        self.session.registers_mut().set('0', no_yank());
        Written(self.session.registers().unnamed_revision())
    }

    /// Put what vimlet has yanked or deleted in the register it is for.
    pub(crate) fn take_registers(&mut self, before: Written) {
        let registers = self.session.registers();
        if registers.unnamed_revision() == before.0 {
            return;
        }
        let Some(text) = registers.get('"').cloned() else { return };
        let yanked = registers.get('0') != Some(&no_yank());
        // (What was pasted over isn't for the register that was pasted.)
        let name = self.keys.register.filter(|_| !self.keys.pasting).unwrap_or(Name::Unnamed);
        let mut text = self.without_last_line_break(text);
        // (An empty text has nothing to take, and neither has an empty selection.)
        if !yanked && (std::mem::take(&mut self.keys.nothing) || self.keys.text_length == 0 || text.text().is_empty()) {
            return;
        }
        if let Some((taken, shape)) = self.keys.lines.take().filter(|_| !yanked && !matches!(text.shape(), Shape::Block { .. })) {
            // (A selection of characters is as vimlet has it.)
            if !self.keys.selected || text.shape() == Shape::Line {
                text = Register::from_text(taken, shape);
            }
        }
        if !yanked && text.text().is_empty() {
            return;
        }
        if let Some(at) = self.keys.object_start.take().filter(|_| yanked) {
            self.view_mut().cursor = at;
        }
        if yanked && self.keys.object && text.shape() == Shape::Character {
            text = self.without_line_start(text);
            // (`yaw` leaves out the indentation, as `daw` does.)
            let at = self.view().cursor;
            if let Some(to) = self.keys.indent_end.filter(|to| at < *to && to - at < text.text().len()) {
                text = Register::from_text(&text.text()[to - at..], Shape::Character);
                self.view_mut().cursor = to;
            }
        }
        if yanked {
            self.registers.yank(name, text);
        } else {
            self.registers.delete(name, text, self.keys.far);
        }
    }

    /// A motion to the text's end, such as `y}`, takes the line feed that only vimlet sees.
    fn without_last_line_break(&self, register: Register) -> Register {
        let text = register.text();
        let from = (self.keys.text_length + 1).checked_sub(text.len());
        match (text.strip_suffix('\n'), from) {
            (Some(rest), Some(from)) if register.shape() == Shape::Character && self.keys.taken_from == Some(from) => {
                Register::from_text(rest, Shape::Character)
            }
            _ => register,
        }
    }

    /// What ends where a line starts is yanked without that line break; or as lines, if it
    /// starts where a line does too.
    fn without_line_start(&self, register: Register) -> Register {
        let text = &self.file().text;
        let at = self.view().cursor;
        match register.text().strip_suffix('\n') {
            Some("") => register,
            Some(_) if at <= text.first_non_blank(text.line_of(at)) => {
                let start = text.start(text.line_of(at));
                Register::from_text(format!("{}{}", text.slice(start..at), register.text()), Shape::Line)
            }
            Some(rest) if rest.contains('\n') => Register::from_text(rest, Shape::Character),
            _ => register,
        }
    }

    /// The lines that an operator takes instead of `range`, which starts and ends in different
    /// ones: when there are only blanks before it, and it ends where a line starts, or
    /// (deleting) with only blanks after it.
    fn whole_lines(&self, range: &Range<usize>, deleting: bool) -> Option<Range<usize>> {
        let text = &self.file().text;
        let (start, end) = (range.start, range.end.min(text.len()));
        let (first, last) = (text.line_of(start), text.line_of(end));
        if first == last || start > text.first_non_blank(first) {
            return None;
        }
        if end == text.start(last) {
            Some(first..last)
        } else {
            (deleting && text.slice(end..text.end(last)).trim_matches([' ', '\t']).is_empty()).then_some(first..last + 1)
        }
    }

    // Edits.

    /// Make `changes`, which are in order and in the text as it is now, and tell everything
    /// that has places in the file. A cursor at a change goes to its start.
    pub(crate) fn change(&mut self, id: FileId, changes: Changes) {
        // (Undo goes back to a line that shows.)
        let here = |pos: Pos| match self.view().closed.first(pos.line as usize) {
            line if line == pos.line as usize => pos,
            line => Pos::new(line as u32, 0),
        };
        let from = self.cursors.as_ref().and_then(|c| c.from);
        let before = if self.view().file == id { here(from.unwrap_or_else(|| self.pos())) } else { self.get(id).map_or(Pos::default(), |f| f.cursor) };
        let Some(file) = self.files.iter_mut().find(|f| f.id == id) else { return };
        let mut edits = Vec::new();
        for (range, text) in changes.into_iter().flat_map(|(range, new)| line_by_line(&file.text, range, new)).collect::<Vec<_>>().into_iter().rev() {
            if file.text.slice(range.clone()) != text {
                edits.push(file.change(range, &text, before));
            }
        }
        self.edited(id, edits);
    }

    pub(crate) fn edited(&mut self, id: FileId, edits: Vec<ed_proto::Edit>) {
        if edits.is_empty() {
            return;
        }
        let active = self.active;
        if self.view().file == id {
            edits.iter().for_each(|edit| self.keys.edited(edit));
            self.edited_while_asking();
        }
        for fields in self.fields.iter_mut().filter(|f| f.file == id) {
            edits.iter().for_each(|edit| fields.edited(edit));
        }
        for (view_id, view) in &mut self.views {
            for edit in &edits {
                view.jumps.edited(id, edit);
                if view.file != id {
                    continue;
                }
                view.closed.edited(edit);
                shift(&mut view.cursor, edit);
                if let Some(selection) = &mut view.selection {
                    shift(&mut selection.anchor.0, edit);
                    shift(&mut selection.cursor.0, edit);
                }
                // The other splits go on showing the same lines.
                if *view_id != active && (edit.old_end.line as usize) < view.top {
                    view.top = view.top + edit.new_end.line as usize - edit.old_end.line as usize;
                }
            }
        }
        if let Some(cursors) = self.cursors.as_mut().filter(|c| self.views.get(&c.view).is_some_and(|v| v.file == id)) {
            let running = cursors.from.is_some();
            cursors.others.iter_mut().for_each(|one| edits.iter().for_each(|edit| one.edited(edit, running)));
        }
        for mark in self.global_marks.values_mut().filter(|m| m.file == Some(id)) {
            for edit in &edits {
                mark.pos = crate::marks::moved(mark.pos, edit).unwrap_or(edit.start);
            }
        }
        // (What was beside a cursor can have become one character with what is there now.)
        let Some(file) = self.files.iter().find(|f| f.id == id) else { return };
        self.views.values_mut().filter(|v| v.file == id).for_each(|v| v.settle(&file.text));
        if let Some(cursors) = self.cursors.as_mut().filter(|c| self.views.get(&c.view).is_some_and(|v| v.file == id)) {
            cursors.others.iter_mut().for_each(|one| one.settle(&file.text));
        }
        self.out.push(Out::Edited { file: id, version: file.version, edits });
    }

    /// Undo or redo `count` steps. Where the cursor goes, or `None` if there was none.
    fn undo(&mut self, redo: bool, count: usize) -> Option<usize> {
        let mut cursor = None;
        for _ in 0..count {
            let Some((edits, at)) = self.file_mut().undo(redo) else {
                self.say(if redo { "Already at the newest change" } else { "Already at the oldest change" });
                break;
            };
            let id = self.view().file;
            self.edited(id, edits);
            self.view_mut().cursor = at;
            cursor = Some(at);
        }
        cursor
    }

    // Vimlet's operations.

    pub(crate) fn result(&self, op: &HostOperation, outcome: HostOutcome) -> HostResult {
        let view = self.view();
        HostResult { operation: op.id, before: op.expected, after: version(self.file()), cursor: ByteOffset(view.cursor), selection: view.selection, outcome }
    }

    /// Do `op`. `None` when it has to wait for what is typed next.
    pub(crate) fn perform(&mut self, op: &HostOperation) -> Option<HostResult> {
        let version = self.file().version;
        let applied = |core: &Core, edits: Vec<AppliedEdit>| HostOutcome::Applied { changed: core.file().version != version, edits };
        if self.keys.repeating && self.beyond_the_end() {
            self.keys.failed = true;
            return Some(self.result(op, HostOutcome::Rejected));
        }
        let outcome = match &op.kind {
            OperationKind::Move { cursor, selection } => {
                // (After the last line there is nothing.)
                let end = self.file().text.len();
                let cursor = if cursor.0 > end { self.on_character(end) } else { cursor.0 };
                let mut selection = *selection;
                let mut cursor = cursor;
                if let Some(selection) = &mut selection {
                    // (All of what the core found, with a line break at its end.)
                    if let Some(end) = self.keys.select_to.take() {
                        cursor = vimlet::TextSource::prev_grapheme(&self.file().text, end);
                    }
                    selection.cursor.0 = cursor;
                }
                let view = self.view_mut();
                (view.cursor, view.selection) = (cursor, selection);
                applied(self, Vec::new())
            }
            OperationKind::Edit { replacements, cursor, selection, transaction } => {
                let changes = replacements.iter().map(|r| (r.range.as_range(), r.text.clone())).collect();
                let edits = self.edit(changes, cursor.0, *selection, *transaction);
                applied(self, edits)
            }
            OperationKind::History { .. } if !self.may("undo, as it is one step itself") => HostOutcome::Rejected,
            OperationKind::History { command, count } => {
                let cursor = match command {
                    HistoryCommand::Undo => self.undo(false, *count),
                    HistoryCommand::Redo => self.undo(true, *count),
                    HistoryCommand::UndoLine => None,
                };
                if let Some(cursor) = cursor {
                    let cursor = self.on_character(cursor);
                    let view = self.view_mut();
                    (view.cursor, view.selection) = (cursor, None);
                }
                self.keys.failed = cursor.is_none();
                HostOutcome::Applied { edits: Vec::new(), changed: cursor.is_some() }
            }
            OperationKind::Transform { operator: operator @ (Operator::Indent | Operator::Outdent), range, count } => {
                // `3>` indents a selection three times; `3>>` indents three lines.
                let selected = matches!(self.view().state.pending_edit_command().map(|c| c.action), Some(Action::Operate { target: EditTarget::Selection, .. }));
                self.note_register();
                self.keys.keep_column = !matches!(range.shape, Shape::Block { .. });
                let times = if selected { *count } else { 1 };
                let (changes, cursor) = self.indent(range, times, *operator == Operator::Outdent);
                let edits = self.edit(changes, cursor, None, Transaction::Atomic);
                applied(self, edits)
            }
            OperationKind::Host { command, count } => match self.own_edit(command.id, *count) {
                Some((changes, cursor)) => {
                    let inserting = matches!(self.view().state.mode(), Mode::Insert);
                    let edits = self.edit(changes, cursor, None, if inserting { Transaction::Continue } else { Transaction::Atomic });
                    applied(self, edits)
                }
                None => HostOutcome::Rejected,
            },
            OperationKind::Resolve { request, count } => self.find(*request, *count)?,
            // (`gq`, which stands for the plugins' operators.)
            OperationKind::Transform { range, .. } => match self.keys.operates_for() {
                Some(id) => self.plugins_operator(id, range),
                None => HostOutcome::Rejected,
            },
        };
        if outcome == HostOutcome::Rejected {
            self.keys.failed = true;
        }
        self.settle_view();
        Some(self.result(op, outcome))
    }

    /// The operator is a plugin's: note what it is for, as it can only run once vimlet is through.
    fn plugins_operator(&mut self, id: u64, range: &ResolvedRange) -> HostOutcome {
        self.note_register();
        self.keys.note_operator(id);
        if id & SURROUND != 0 {
            self.note_around(range);
        }
        let text = &self.file().text;
        let end = text.len();
        let from = range.ranges.iter().map(|r| r.start.0).min().unwrap_or(0).min(end);
        let to = range.ranges.iter().map(|r| r.end.0).max().unwrap_or(0).min(end);
        let shape = match range.shape {
            Shape::Character => ed_proto::Shape::Chars,
            Shape::Line => ed_proto::Shape::Lines,
            Shape::Block { .. } => ed_proto::Shape::Block,
        };
        let last = last_line(text, from, to, shape);
        self.keys.call = Some(Call::Operator { id, on: Covered { from: text.pos(from), to: text.pos(to), last, shape } });
        let view = self.view_mut();
        (view.cursor, view.selection, view.want) = (from, None, None);
        // (As if there had been something to change: only then `.` repeats it.)
        let nothing = AppliedEdit { range: TextRange::new(from, from), removed: String::new(), inserted: String::new() };
        HostOutcome::Applied { edits: vec![nothing], changed: false }
    }

    fn plugins_object(&mut self, id: u64, count: usize) -> HostOutcome {
        match self.ask_for_object(id, count.max(1)) {
            Ok(Some(range)) => {
                let text = &self.file().text;
                let (from, to) = (text.at(range.start), text.at(range.end));
                if from >= to {
                    return HostOutcome::Rejected;
                }
                self.keys.object_start = Some(from);
                HostOutcome::Target(ResolvedRange::character(from, to))
            }
            Ok(None) => HostOutcome::Rejected,
            Err(error) => {
                self.complain(error);
                HostOutcome::Rejected
            }
        }
    }

    /// `.` uses the register of the change it repeats.
    fn note_register(&mut self) {
        if !self.keys.repeating {
            self.keys.changed_to_ends = self.block_to_ends();
            self.keys.changed_lines = self.view().selection.is_some_and(|s| s.shape == Shape::Line);
            self.keys.changed_with = self.keys.register;
            self.keys.repeat_count = None;
            self.keys.over_folds = None;
        }
    }

    /// Whether the change that `.` repeats needs lines after the last one. Vim doesn't do those
    /// at all.
    fn beyond_the_end(&self) -> bool {
        let last = self.pos().line as usize == self.file().text.last_line();
        last && self.view().state.pending_edit_command().is_some_and(|c| match c.action {
            Action::Operate { target: EditTarget::Lines, .. } => c.count > 1,
            Action::Operate { target: EditTarget::Motion(Motion::Down), .. } => true,
            Action::Operate { target: EditTarget::Motion(Motion::LineEnd), .. } => c.count > 1,
            _ => false,
        })
    }

    /// What Vim does in another way than vimlet.
    fn adjust(&mut self, action: Action, changes: &mut Changes, cursor: &mut usize) {
        let text = &self.file().text.clone();
        match action {
            Action::Operate { operator: operator @ (Operator::Delete | Operator::Change), target } => {
                let [(range, new)] = &mut changes[..] else { return };
                let deleting = operator == Operator::Delete;
                // (A motion that ends where a line starts isn't one by lines in itself.)
                let all_lines = match self.view().selection {
                    Some(s) => s.shape == Shape::Line,
                    None if target == EditTarget::Selection => self.keys.changed_lines,
                    None => !by_characters(target),
                };
                self.keys.keep_column = deleting && all_lines;
                let lines = match target {
                    _ if !by_characters(target) => None,
                    EditTarget::Host(TargetRequest::Syntax { id }) if !deleting && matches!(target_of(id), Target::AroundEmpty | Target::AroundEmptyBig) => None,
                    // (On an empty last line there is nothing for `dw`.)
                    _ if deleting && self.view().cursor == text.len() && text.ends_empty() && range.end > text.len() => {
                        (self.keys.text_length, self.keys.nothing) = (text.len(), true);
                        *cursor = self.view().cursor;
                        changes.clear();
                        return;
                    }
                    // (These take the empty line that they end at.)
                    EditTarget::Host(TargetRequest::Syntax { id })
                        if deleting
                            && matches!(target_of(id), Target::AroundEmpty | Target::AroundEmptyBig | Target::BackEnd | Target::BackEndBig)
                            && range.end == text.start(text.line_of(range.end))
                            && range.start == text.start(text.line_of(range.start)) =>
                    {
                        Some(text.line_of(range.start)..text.line_of(range.end) + 1)
                    }
                    _ => self.whole_lines(range, deleting),
                };
                if let EditTarget::Object(TextObjectScope::Around, TextObjectKind::Word | TextObjectKind::BigWord) = target {
                    // A word that is the line's last goes with the blanks before it, but not
                    // with the line's indentation.
                    let first = text.first_non_blank(text.line_of(self.view().cursor));
                    if range.start < first && self.view().cursor >= first && text.line_of(range.start) == text.line_of(first) {
                        (range.start, *cursor) = (first, first);
                    }
                }
                let of = |lines: &Range<usize>| text.slice(text.start(lines.start)..text.end(lines.end - 1)).into_owned() + "\n";
                match lines {
                    Some(lines) if deleting => {
                        self.keys.lines = Some((of(&lines), Shape::Line));
                        self.keys.keep_column = range.end.min(text.len()) != text.start(lines.end)
                            || lines.end >= text.lines()
                            || (matches!(target, EditTarget::Motion(Motion::Word { .. })) && !text.line(lines.end - 1).is_empty());
                        *new = String::new();
                        let start = text.start(lines.start);
                        if lines.end < text.lines() {
                            *range = start..text.start(lines.end);
                            let line = text.line(lines.end);
                            *cursor = start + line.len() - line.trim_start_matches([' ', '\t']).len();
                        } else {
                            *range = start.saturating_sub(1)..text.len();
                            *cursor = if lines.start > 0 { text.first_non_blank(lines.start - 1) } else { 0 };
                        }
                    }
                    Some(lines) => {
                        self.keys.lines = Some((of(&lines), Shape::Line));
                        *new = self.indentation(text.start(lines.start));
                        *range = text.start(lines.start)..text.end(lines.end - 1);
                        *cursor = range.start + new.len();
                    }
                    // (vimlet leaves out the last line's break when that line is empty.)
                    None if !deleting && matches!(target, EditTarget::Motion(Motion::Word { .. })) => {
                        self.keys.lines = Some((text.slice(range.start..range.end.min(text.len())).into_owned(), Shape::Character));
                    }
                    None if !deleting && all_lines => {
                        let lines = text.line_of(range.start)..text.line_of(range.end.min(text.len())) + 1;
                        self.keys.lines = Some((of(&lines), Shape::Line));
                    }
                    None => {}
                }
                // Undo goes back to where the change starts.
                if target == EditTarget::Lines && !deleting {
                    self.view_mut().cursor = range.start;
                }
                let object = match target {
                    EditTarget::Host(TargetRequest::Syntax { id }) => {
                        matches!(target_of(id), Target::InRound | Target::InCurly | Target::InSquare | Target::InAngle | Target::InTag | Target::Tag | Target::Match | Target::MatchBefore | Target::Plugins)
                    }
                    target => matches!(target, EditTarget::Object(..)),
                };
                if object {
                    self.view_mut().cursor = range.start.min(text.len());
                } else if by_characters(target) {
                    let start = range.start.min(self.view().cursor);
                    self.view_mut().cursor = start;
                }
            }
            Action::ReplaceChar('\n' | '\r') if self.view().selection.is_none() => {
                // The new line starts where this one does.
                let [(range, new)] = &mut changes[..] else { return };
                let line = text.line_of(range.start);
                // (`.` of what was done to a selection, with only a line break here.)
                if range.end > text.end(line) {
                    return;
                }
                let indent = self.indentation(range.start);
                let rest = text.slice(range.end..text.end(line));
                let kept = rest.trim_start_matches([' ', '\t']).len();
                let indent = if kept == 0 { "" } else { &indent[..indent.len().min(range.start - text.start(line))] };
                range.end += rest.len() - kept;
                *new = format!("\n{indent}");
                // (As Esc does after an insertion, a character back.)
                *cursor = range.start + 1 + indent.len().saturating_sub(1);
            }
            Action::BlockInsert { append: true } => {
                let Some(s) = self.keys.block_asked else { return };
                if self.block_to_ends() {
                    let first = text.line_of(s.anchor.0.min(s.cursor.0));
                    self.keys.append_to = Some((first + 1..(first + self.keys.block_size.0).min(text.lines()), *cursor));
                    return;
                }
                // The first line gets blanks up to the block as well, if it is short.
                let geometry = TerminalGeometry { tabstop: self.file().indent.tab() };
                let resolver = MotionResolver::from_view(document(self.file(), self.view().cursor, None, &geometry));
                let (a, b) = (s.anchor.0, s.cursor.0);
                let right = resolver.column(a).max(resolver.column(b)) + 1;
                let end = text.end(text.line_of(a.min(b)));
                let short = right.saturating_sub(resolver.column(end));
                if *cursor == end && short > 0 {
                    self.keys.pad = Some((end, short));
                }
            }
            Action::Paste { .. } => {
                let Some(register) = self.session.registers().get('"') else { return };
                match (register.shape(), self.view().selection) {
                    // One text for each line of a block: the cursor goes to the end of the first.
                    (Shape::Character, Some(s)) if matches!(s.shape, Shape::Block { .. }) => {
                        // (Several lines are put there once.)
                        if changes[0].1.contains('\n') {
                            changes[1..].iter_mut().for_each(|(_, new)| new.clear());
                        }
                        let (range, new) = &changes[0];
                        *cursor = range.start + new.char_indices().next_back().filter(|_| !new.contains('\n')).map_or(0, |(i, _)| i);
                    }
                    (Shape::Block { width }, _) => {
                        // What is after a short row stays in line with the rest.
                        let count = self.view().state.pending_edit_command().map_or(1, |c| c.count.max(1));
                        for ((range, new), row) in changes.iter_mut().zip(register.text().split('\n')).filter(|((_, new), _)| !new.contains('\n')) {
                            if row.contains('\t') {
                                continue;
                            }
                            let short = " ".repeat(width.saturating_sub(unicode_width::UnicodeWidthStr::width(row)));
                            if let Some(before) = new.strip_suffix(&row.repeat(count)) {
                                *new = format!("{before}{}{row}", format!("{row}{short}").repeat(count - 1));
                            }
                            if range.end < text.end(text.line_of(range.end.min(text.len()))) {
                                new.push_str(&short);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// An edit of the active file.
    fn edit(&mut self, mut changes: Changes, mut cursor: usize, selection: Option<vimlet::Selection>, transaction: Transaction) -> Vec<AppliedEdit> {
        let (mut put_above, mut want) = (None, None);
        match transaction {
            Transaction::Atomic | Transaction::Begin => {
                let command = self.view().state.pending_edit_command().copied();
                if let Some(command) = command {
                    self.keys.pasting = matches!(command.action, Action::Paste { .. });
                    self.note_register();
                    self.adjust(command.action, &mut changes, &mut cursor);
                    // (With whole lines selected, the cursor goes to the start of the first.)
                    let changes_case = matches!(command.action, Action::ToggleCase | Action::Operate { operator: Operator::Lowercase | Operator::Uppercase | Operator::ToggleCase, .. });
                    if let Some(s) = self.view().selection.filter(|s| changes_case && s.shape == Shape::Line) {
                        let text = &self.file().text;
                        cursor = text.start(text.line_of(s.anchor.0.min(s.cursor.0)));
                    }
                    // (`gUj` leaves it where it is, and `gUip` goes to where that starts.)
                    if let (true, Action::Operate { target, .. }) = (changes_case && self.view().selection.is_none(), command.action) {
                        match target {
                            EditTarget::Lines => cursor = cursor.min(self.view().cursor),
                            EditTarget::Motion(Motion::Down) => cursor = self.view().cursor,
                            EditTarget::Object(_, TextObjectKind::Paragraph) => cursor = changes.first().map_or(cursor, |(r, _)| r.start),
                            _ => {}
                        }
                        if let Some((range, _)) = changes.first() {
                            self.view_mut().cursor = range.start;
                        }
                    }
                }
                if transaction == Transaction::Begin {
                    self.keys.repeats = matches!(command, Some(c) if c.count > 1 && matches!(c.action, Action::Insert(_)));
                    self.keys.unclosed.clear();
                    self.keys.indented = false;
                    self.keys.opened = None;
                    // (After a key that moved the cursor the other lines still wait for Esc.)
                    let block = self.view().selection.is_some_and(|s| matches!(s.shape, Shape::Block { .. }));
                    self.keys.in_block = block || self.keys.in_block && self.is_inserting();
                    self.keys.block = block
                        && matches!(command.map(|c| c.action), Some(Action::Operate { .. }));
                    match command.map(|c| (c.action, c.count)) {
                        Some((Action::Insert(style @ (InsertStyle::OpenBelow | InsertStyle::OpenAbove)), count)) => {
                            let like = self.keys.indent_like.take().unwrap_or(self.view().cursor);
                            let indent = self.indentation(like);
                            if let Some((_, text)) = changes.first_mut() {
                                *text = if style == InsertStyle::OpenBelow { format!("\n{indent}") } else { format!("{indent}\n") };
                            }
                            cursor += indent.len();
                            put_above = (style == InsertStyle::OpenAbove).then(|| self.pos().line);
                            self.keys.indented = !indent.is_empty();
                            self.keys.opened = Some((count, indent));
                        }
                        // (`cc` keeps the line's indentation.)
                        Some((Action::Operate { operator: Operator::Change, .. }, _)) => {
                            let text = &self.file().text;
                            self.keys.indented = changes.first().is_some_and(|(r, new)| !new.is_empty() && text.end(text.line_of(r.end.min(text.len()))) == r.end);
                        }
                        _ => {}
                    }
                }
            }
            Transaction::Continue => {
                let blank = |text: &str| text.starts_with('\n') && text.len() > 1 && text[1..].trim_matches([' ', '\t']).is_empty();
                self.keys.indented = match &changes[..] {
                    // (Between brackets: the closing one is in a line of its own.)
                    [(range, text)] if cursor < range.start + text.len() => blank(&text[..cursor.saturating_sub(range.start)]),
                    [(_, text)] => blank(text) && self.view().cursor == self.file().text.end(self.pos().line as usize),
                    _ => false,
                };
            }
            Transaction::BreakInsert => (self.keys.indented, self.keys.repeats) = (false, false),
            Transaction::End => {
                self.keys.in_block = false;
                let at = self.view().cursor;
                let (mut end, mut empty_lines) = (at, 0);
                if let Some((count, indent)) = self.keys.opened.take() {
                    if changes.is_empty() && self.file().text.line(self.pos().line as usize) == indent {
                        empty_lines = count.saturating_sub(1);
                    }
                    // `3o`: vimlet repeats what was typed, a line each time.
                    if let Some((_, text)) = changes.iter_mut().find(|(r, text)| r.start == at && text.starts_with('\n') && count > 1) {
                        let line = &text[1..text.len() / (count - 1)];
                        *text = format!("\n{indent}{line}").repeat(count - 1);
                        cursor = at + text.len() - text.chars().next_back().map_or(0, char::len_utf8);
                    }
                }
                if let Some((_, text)) = changes.iter().find(|(r, _)| r.start == at) {
                    end += text.len();
                }
                // Blanks that nothing was typed after.
                if std::mem::take(&mut self.keys.indented) && changes.is_empty() {
                    let text = &self.file().text;
                    let start = text.start(text.line_of(at));
                    changes.push((start..at, String::new()));
                    (cursor, end) = (start, start);
                }
                if let Some((lines, start)) = self.keys.append_to.take() {
                    // The same text at the end of each line. (vimlet would put it in one column.)
                    let text = &self.file().text;
                    let typed = text.slice(start.min(at)..at).into_owned();
                    changes = lines.map(|l| (text.end(l)..text.end(l), typed.clone())).collect();
                }
                if let Some((at, short)) = self.keys.pad.take() {
                    changes.insert(0, (at..at, " ".repeat(short)));
                }
                // `3o` that nothing was typed for.
                if empty_lines > 0 {
                    match changes.first_mut() {
                        Some((_, new)) => new.push_str(&"\n".repeat(empty_lines)),
                        None => changes.push((at..at, "\n".repeat(empty_lines))),
                    }
                    cursor += empty_lines;
                    end += empty_lines;
                }
                self.keys.to = end;
                if std::mem::take(&mut self.keys.block) {
                    // (After `c` it stays where the text was typed; after `I` and `A` it goes back.)
                    cursor = at.saturating_sub(1);
                }
            }
        }
        let text = &self.file().text;
        let applied: Vec<AppliedEdit> = changes
            .iter()
            .map(|(range, new)| AppliedEdit {
                range: TextRange::new(range.start, range.end),
                removed: vimlet::TextSource::slice(text, range.start, range.end).into_owned(),
                inserted: new.clone(),
            })
            .collect();
        let end = text.len();
        (self.keys.text_length, self.keys.taken_from) = (end, changes.first().map(|(r, _)| r.start));
        for (range, new) in changes.iter_mut().filter(|(range, _)| range.end > end) {
            // The line feed after the last line isn't in the text.
            if range.start > end {
                new.insert(0, '\n');
            }
            if new.ends_with('\n') {
                new.pop();
            }
            *range = range.start.min(end)..end;
        }
        let id = self.view().file;
        let pasted_over = self.view().selection.filter(|_| self.keys.pasting).zip(changes.first().map(|(r, new)| (r.start, new.len())));
        // Undo goes back to where the change starts, if that is before the cursor.
        if let Some(s) = self.view().selection {
            let (text, from) = (&self.file().text, s.anchor.0.min(s.cursor.0));
            self.view_mut().cursor = if s.shape == Shape::Line { text.start(text.line_of(from)) } else { from };
        }
        let moved_to = self.view().cursor;
        self.change(id, changes);
        if let Some(line) = put_above {
            // (An edit at a line's start doesn't say that the line itself is another now.)
            self.places().filter(|p| p.line == line).for_each(|p| p.line += 1);
        }
        if let Some((s, (start, length))) = pasted_over {
            // `gv` selects what was pasted.
            let text = &self.file().text;
            let end = start + length;
            let end = if end > start && end == text.start(text.line_of(end)) { end - 1 } else { end };
            let last = vimlet::TextSource::prev_grapheme(text, end).max(start);
            self.file_mut().selected = Some(Selected { anchor: text.pos(start), cursor: text.pos(last), shape: s.shape });
        }
        cursor = cursor.min(self.file().text.len());
        if std::mem::take(&mut self.keys.keep_column) {
            cursor = self.same_column(self.file().text.line_of(cursor));
            want = (self.keys.column == f32::MAX).then_some((f32::MAX, cursor));
        }
        if transaction == Transaction::End {
            let end = self.file().text.pos(self.keys.to.min(self.file().text.len()));
            self.file_mut().inserted = Some(end);
        }
        if matches!(transaction, Transaction::Atomic | Transaction::End) {
            cursor = self.on_character(cursor);
        } else if matches!(transaction, Transaction::Begin | Transaction::BreakInsert) {
            // (After a key that moved the cursor, this is what was typed there first.)
            self.keys.insert_start = if self.keys.moved_in_insert { moved_to } else { cursor };
        }
        self.keys.moved_in_insert = transaction == Transaction::BreakInsert;
        // (Backspace can go before where the insertion started.)
        self.keys.insert_start = self.keys.insert_start.min(cursor);
        if transaction == Transaction::BreakInsert && self.keys.played == 0 {
            self.file_mut().history.close();
        }
        let view = self.view_mut();
        (view.cursor, view.selection, view.want) = (cursor, selection, want);
        applied
    }

    /// `at`, or the character before it when that is where a line ends.
    pub(crate) fn on_character(&self, at: usize) -> usize {
        let geometry = TerminalGeometry { tabstop: self.file().indent.tab() };
        MotionResolver::from_view(document(self.file(), at.min(self.file().text.len()), None, &geometry)).normal_cursor(at)
    }

    /// The blanks that the line of `at` starts with, up to there.
    fn indentation(&self, at: usize) -> String {
        let text = &self.file().text;
        let line = text.line_of(at);
        text.slice(text.start(line)..text.first_non_blank(line)).into_owned()
    }

    /// Enter in insert mode: the new line starts where the line does.
    pub(crate) fn new_line(&mut self) -> Did {
        if self.pairs() && self.between(true).is_some() {
            self.keys.exact = true;
            return self.host_edit(OPEN_BETWEEN);
        }
        let Some((changes, _)) = self.own_edit(NEW_LINE, 1) else { return Did::Failed };
        match &changes[..] {
            // (vimlet knows this as typed text, which `3i` repeats.)
            [(range, text)] if range.is_empty() => self.feed(Key::Text(text.clone())),
            _ => self.host_edit(NEW_LINE),
        }
    }

    /// The edits that have a number, and where the cursor goes.
    fn own_edit(&self, id: u64, count: usize) -> Option<(Changes, usize)> {
        let (text, cursor) = (&self.file().text, self.view().cursor);
        let line = text.line_of(cursor);
        let start = text.start(line);
        match id {
            INCREASE | DECREASE => {
                let by = if id == INCREASE { count as i64 } else { -(count as i64) };
                let (range, new) = crate::numbers::add(&text.line(line), cursor - start, by)?;
                let at = start + range.start;
                let end = at + new.len() - 1;
                Some((vec![(at..start + range.end, new)], end))
            }
            // (At the text's start there is nothing. To refuse that would end the insertion
            // that `.` repeats.)
            DELETE_WORD | DELETE_LINE if cursor == 0 => Some((Vec::new(), 0)),
            DELETE_WORD | DELETE_LINE if cursor == start => {
                // As Backspace: the line before goes on with this one.
                let at = start - 1;
                Some((vec![(at..start, String::new())], at))
            }
            DELETE_WORD | DELETE_LINE => {
                // What was typed now goes first, then what was there before.
                let from = if self.keys.insert_start < cursor { self.keys.insert_start.max(start) } else { start };
                let before = text.slice(from..cursor);
                let at = if id == DELETE_WORD {
                    from + objects::word_before(&before)
                } else {
                    let first = text.first_non_blank(line);
                    if first < cursor { from.max(first) } else { from }
                };
                Some((vec![(at..cursor, String::new())], at))
            }
            JOIN | JOIN_PLAIN => {
                let last = (line + count.max(2) - 1).min(text.last_line());
                if last == line {
                    return None;
                }
                let mut changes = Vec::new();
                // The end of the line so far, in the text as it becomes.
                let (mut length, mut at) = (text.end(line) - start, 0);
                let mut before = text.line(line).chars().next_back();
                for next in line + 1..=last {
                    let content = text.line(next);
                    let rest = if id == JOIN { content.trim_start_matches([' ', '\t']) } else { &content };
                    let space = id == JOIN && length > 0 && !rest.is_empty() && !rest.starts_with(')') && !matches!(before, Some(' ' | '\t'));
                    changes.push((text.end(next - 1)..text.end(next) - rest.len(), if space { " " } else { "" }.to_owned()));
                    at = start + length;
                    length += usize::from(space) + rest.len();
                    before = rest.chars().next_back().or(before);
                }
                Some((changes, at))
            }
            NEW_LINE => {
                let indent = self.indentation(cursor);
                // Blanks after the cursor don't go to the new line, and those that the core put
                // before it don't stay.
                let rest = text.slice(cursor..text.end(line));
                let after = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                let before = if self.keys.indented { start } else { cursor };
                let indent = &indent[..indent.len().min(cursor - start)];
                Some((vec![(before..cursor + after, format!("\n{indent}"))], before + 1 + indent.len()))
            }
            OPEN_BETWEEN if self.between(true).is_some() => {
                let indent = self.indentation(cursor);
                let of = self.file().indent;
                let inner = of.blanks(of.cells(&indent) + of.width());
                Some((vec![(cursor..cursor, format!("\n{inner}\n{indent}"))], cursor + 1 + inner.len()))
            }
            OPEN_BETWEEN => self.own_edit(NEW_LINE, count),
            UNPAIR if cursor == 0 => Some((Vec::new(), 0)),
            UNPAIR => {
                let at = vimlet::TextSource::prev_grapheme(text, cursor);
                Some((vec![(at..self.between(false).unwrap_or(cursor), String::new())], at))
            }
            _ if id & SURROUND != 0 => self.change_around(id, count),
            _ if id >= PAIR => {
                let (open, close) = *CLOSED.get((id - PAIR) as usize / 2)?;
                if (id - PAIR).is_multiple_of(2) {
                    return Some((vec![(cursor..cursor, format!("{open}{close}"))], cursor + open.len_utf8()));
                }
                // (It becomes what it is, as only an edit is repeated.)
                let after = cursor + close.len_utf8();
                Some((vec![(cursor..if text.chars_from(cursor).next() == Some(close) { after } else { cursor }, close.to_string())], after))
            }
            _ => None,
        }
    }

    /// `>` and `<`.
    fn indent(&self, range: &ResolvedRange, times: usize, out: bool) -> (Vec<(Range<usize>, String)>, usize) {
        let file = self.file();
        let (text, indent) = (&file.text, file.indent);
        let by = indent.width() * times;
        let mut changes = Vec::new();
        if let Shape::Block { .. } = range.shape {
            // Only what is right of the block's left side moves.
            let geometry = TerminalGeometry { tabstop: indent.tab() };
            let resolver = MotionResolver::from_view(document(file, self.view().cursor, None, &geometry));
            for row in range.ranges.iter().filter(|r| !r.is_empty()) {
                let at = row.start.0;
                let line = text.line_of(at);
                let rest = text.slice(at..text.end(line));
                let blank = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                let from = resolver.column(at);
                let to = resolver.column(at + blank);
                let new = if out { from.max(to.saturating_sub(by)) } else { to + by };
                // (Tabs count from the line's start.)
                let blanks = if indent.expandtab || new / indent.tab() == from / indent.tab() {
                    " ".repeat(new - from)
                } else {
                    let tabs = new / indent.tab() - from / indent.tab();
                    "\t".repeat(tabs) + &" ".repeat(new % indent.tab())
                };
                changes.push((at..at + blank, blanks));
            }
            let cursor = range.ranges.first().map_or(0, |r| r.start.0);
            return (changes, cursor);
        }
        let first = text.line_of(range.ranges[0].start.0);
        let end = range.ranges[0].end.0;
        // (A range of lines ends at the start of the next.)
        let last = text.line_of(if end > range.ranges[0].start.0 { end - 1 } else { end });
        for line in first..=last {
            let content = text.line(line);
            if content.is_empty() {
                continue;
            }
            let old = content.len() - content.trim_start_matches([' ', '\t']).len();
            let cells = indent.cells(&content);
            let new = indent.blanks(if out { cells.saturating_sub(by) } else { cells + by });
            changes.push((text.start(line)..text.start(line) + old, new));
        }
        let blanks = match changes.first() {
            Some((range, new)) if text.line_of(range.start) == first => new.len(),
            _ => 0,
        };
        (changes, text.start(first) + blanks)
    }

    /// The part of each line that a block selection has.
    pub(crate) fn block(&self, selection: vimlet::Selection) -> Vec<Range<usize>> {
        self.block_target(selection, None).ranges.iter().map(|r| r.as_range()).collect()
    }

    /// `within`: only of these lines.
    pub(crate) fn block_target(&self, selection: vimlet::Selection, within: Option<Range<usize>>) -> ResolvedRange {
        let geometry = TerminalGeometry { tabstop: self.file().indent.tab() };
        let (view, text) = (self.view(), &self.file().text);
        let resolver = MotionResolver::from_view(document(self.file(), view.cursor, view.selection, &geometry));
        // (For `.` vimlet can want lines after the last.)
        let (a, b) = (selection.anchor.0.min(text.len()), selection.cursor.0.min(text.len()));
        let columns = resolver.block_columns(vimlet::Selection { anchor: ByteOffset(a), cursor: ByteOffset(b), ..selection });
        // (vimlet counts the width from here.)
        let left = columns.start;
        let mut lines = text.line_of(a.min(b))..text.line_of(a.max(b)) + 1;
        let (mut from, mut to) = (left, columns.end);
        if self.keys.repeating {
            // As many lines as there are, and as wide as before even if the last one is short.
            let (rows, width) = self.keys.block_size;
            lines.end = (lines.start + rows).min(text.lines());
            to = left + width;
        } else if self.block_to_ends() {
            // (After `$` the cursor is past the last character.)
            from = resolver.column(a).min(resolver.column(text.end(text.line_of(b))));
            to = left + 1;
        }
        let to_ends = self.block_to_ends();
        // (`at_column` doesn't go past the last character.)
        let at = |start: usize, end: usize, column: usize| {
            let at = resolver.at_column(start, column);
            if at < end && resolver.column(resolver.next(at)) <= column { end } else { at }
        };
        if let Some(within) = within {
            lines = lines.start.max(within.start)..lines.end.min(within.end);
        }
        let mut ranges = Vec::new();
        for line in lines {
            let (start, end) = (text.start(line), text.end(line));
            let first = at(start, end, from);
            let last = if to_ends { end } else { resolver.next(at(start, end, to - 1)).min(end) };
            if to_ends {
                to = to.max(resolver.column(end));
            }
            ranges.push(TextRange::new(first, last));
        }
        ResolvedRange { ranges, shape: Shape::Block { width: to - left } }
    }

    // Places.

    /// `None` for one that has to be typed first (`/`).
    fn find(&mut self, request: TargetRequest, count: usize) -> Option<HostOutcome> {
        let target = match request {
            TargetRequest::Search { backward, repeat: false } => {
                self.open_line(if backward { '?' } else { '/' }, "");
                return None;
            }
            TargetRequest::Search { backward, repeat: true } => return Some(self.at(|core| core.search_from_cursor(count, backward))),
            TargetRequest::Mark { name, linewise } => return Some(self.find_mark(name, linewise)),
            TargetRequest::Block { selection } => {
                self.keys.block_asked = Some(selection);
                let block = self.block_target(selection, None);
                if let (Shape::Block { width }, false) = (block.shape, self.keys.repeating) {
                    self.keys.block_size = (block.ranges.len(), width);
                }
                return Some(HostOutcome::Target(block));
            }
            TargetRequest::Geometry { .. } => return Some(HostOutcome::Rejected),
            TargetRequest::Syntax { id } if id >= OBJECTS => return Some(self.plugins_object(id - OBJECTS, count)),
            TargetRequest::Syntax { id } => target_of(id),
        };
        Some(match target {
            Target::Plugins => HostOutcome::Rejected,
            Target::Place => {
                let to = self.keys.to;
                HostOutcome::Target(ResolvedRange::character(to, to))
            }
            Target::Leap => match self.place_target(self.keys.to) {
                HostOutcome::Target(range) => HostOutcome::RememberedTarget { range, replay: Target::LeapAgain.request() },
                outcome => outcome,
            },
            Target::LeapAgain => self.leap_again(count),
            Target::RowDown | Target::RowUp => self.at(|core| core.rows_away(target == Target::RowUp, count)),
            Target::Top | Target::Middle | Target::Bottom => {
                let line = self.screen_line(match target { Target::Top => 'H', Target::Middle => 'M', _ => 'L' }, count);
                if self.keys.operating {
                    self.line_target(line)
                } else {
                    let at = self.same_column(line);
                    HostOutcome::Target(ResolvedRange::character(at, at))
                }
            }
            Target::LineBelow | Target::LineAbove | Target::LineHere => {
                let (line, last) = (self.pos().line as usize, self.file().text.last_line());
                let count = count.max(1) - usize::from(target == Target::LineHere);
                let to = self.view().closed.away(line, count, target == Target::LineAbove, last);
                if count > 0 && to == line {
                    return Some(HostOutcome::Rejected);
                }
                self.line_target(to)
            }
            Target::Word | Target::WordBefore | Target::PartWord | Target::PartWordBefore => self.at(|core| {
                let whole = matches!(target, Target::Word | Target::WordBefore);
                let (source, at) = search::word_at(&core.file().text, core.view().cursor, whole)?;
                let backward = matches!(target, Target::WordBefore | Target::PartWordBefore);
                let history = &mut core.lines[1];
                history.retain(|h| *h != source);
                history.push(source.clone());
                core.search = Some(Search { source, backward, typed: false });
                core.search_from(at, count, false)
            }),
            Target::Searched => {
                let Some(search) = self.asked_for.clone() else { return Some(HostOutcome::Rejected) };
                self.search = Some(search);
                self.at(|core| core.search_from_cursor(count, false))
            }
            Target::Back | Target::BackBig => self.at(|core| {
                let view = core.view();
                let (at, all) = objects::word_back(&core.file().text, view.cursor, count, false, target == Target::BackBig)?;
                (all || !core.keys.operating).then_some(at)
            }),
            Target::BackEnd | Target::BackEndBig => {
                let (text, cursor) = (&self.file().text, self.view().cursor);
                let found = objects::word_back(text, cursor, count, true, target == Target::BackEndBig);
                match found.filter(|(_, all)| *all || !self.keys.operating).map(|(at, _)| at) {
                    Some(at) if self.keys.operating => {
                        // (An empty line has no character that the cursor is on.)
                        let next = vimlet::TextSource::next_grapheme(text, cursor);
                        let end = if cursor == text.end(text.line_of(cursor)) { cursor } else { next };
                        HostOutcome::Target(ResolvedRange::character(at, end))
                    }
                    Some(at) => HostOutcome::Target(ResolvedRange::character(at, at)),
                    None => HostOutcome::Rejected,
                }
            }
            Target::InRound | Target::InCurly | Target::InSquare | Target::InAngle => {
                let (open, close) = match target {
                    Target::InRound => ('(', ')'),
                    Target::InCurly => ('{', '}'),
                    Target::InSquare => ('[', ']'),
                    _ => ('<', '>'),
                };
                let (text, cursor) = (&self.file().text, self.view().cursor);
                let Some(mut range) = objects::in_brackets(text, cursor, self.selected(), open, close, count) else { return Some(HostOutcome::Rejected) };
                if self.keys.operating {
                    // What starts after the bracket on its line leaves the last line break.
                    let first = text.line_of(range.start);
                    if range.start > text.first_non_blank(first) && text.line_of(range.end) > first && range.end == text.start(text.line_of(range.end)) {
                        range.end -= 1;
                    }
                    self.keys.object_start = Some(range.start);
                    if range.is_empty() {
                        // Nothing to take. (`c` goes on inside.)
                        self.view_mut().cursor = range.start;
                        self.keys.nowhere = true;
                        return Some(HostOutcome::Rejected);
                    }
                } else {
                    self.keys.select_to = Some(range.end);
                }
                HostOutcome::Target(ResolvedRange::character(range.start, range.end))
            }
            Target::AroundEmpty | Target::AroundEmptyBig => {
                let (text, cursor) = (&self.file().text, self.view().cursor);
                match objects::around_empty(text, cursor, count, target == Target::AroundEmptyBig) {
                    Some(end) => HostOutcome::Target(ResolvedRange::character(cursor, end)),
                    None => HostOutcome::Rejected,
                }
            }
            Target::Match | Target::MatchBefore => match self.find_match(target == Target::MatchBefore, count) {
                Some(m) => HostOutcome::Target(ResolvedRange::character(m.start, m.end)),
                None => HostOutcome::Rejected,
            },
            Target::InTag | Target::Tag => {
                match objects::tag(&self.file().text.to_text(), self.view().cursor, self.selected(), target == Target::Tag, count) {
                    Some(tag) => {
                        if !self.keys.operating {
                            self.keys.select_to = Some(tag.end);
                        }
                        HostOutcome::Target(ResolvedRange::character(tag.start, tag.end))
                    }
                    None => HostOutcome::Rejected,
                }
            }
        })
    }

    /// The selection, if it is of more than one character.
    fn selected(&self) -> Option<Range<usize>> {
        let s = self.view().selection.filter(|s| s.anchor != s.cursor)?;
        let (from, to) = (s.anchor.0.min(s.cursor.0), s.anchor.0.max(s.cursor.0));
        Some(from..vimlet::TextSource::next_grapheme(&self.file().text, to).min(self.file().text.len()))
    }

    /// For a motion to the place that `find` gives: where it goes, or what an operator takes.
    fn at(&mut self, find: impl FnOnce(&mut Core) -> Option<usize>) -> HostOutcome {
        match find(self) {
            Some(at) => self.place_target(at),
            None => HostOutcome::Rejected,
        }
    }

    pub(crate) fn place_target(&mut self, at: usize) -> HostOutcome {
        if !self.keys.operating {
            return HostOutcome::Target(ResolvedRange::character(at, at));
        }
        self.keys.nowhere = at == self.view().cursor;
        self.keys.object_start = Some(at.min(self.view().cursor));
        let geometry = TerminalGeometry { tabstop: self.file().indent.tab() };
        let view = document(self.file(), self.view().cursor, None, &geometry);
        MotionResolver::from_view(view).exclusive_range(ByteOffset(at)).map_or(HostOutcome::Rejected, HostOutcome::Target)
    }

    /// The same for a motion to a line.
    fn line_target(&mut self, line: usize) -> HostOutcome {
        let text = &self.file().text;
        let line = line.min(text.last_line());
        if !self.keys.operating {
            let at = text.first_non_blank(line);
            return HostOutcome::Target(ResolvedRange::character(at, at));
        }
        let here = text.line_of(self.view().cursor);
        self.keys.object_start = (line <= here).then(|| text.first_non_blank(line).min(self.view().cursor));
        let text = &self.file().text;
        let geometry = TerminalGeometry { tabstop: self.file().indent.tab() };
        let resolver = MotionResolver::from_view(document(self.file(), self.view().cursor, None, &geometry));
        HostOutcome::Target(resolver.lines(text.start(line), text.start(here)))
    }

    fn find_mark(&mut self, name: char, linewise: bool) -> HostOutcome {
        match self.mark(name) {
            Some(pos) if linewise => self.line_target(pos.line as usize),
            Some(pos) => {
                let at = self.file().text.at(pos);
                self.place_target(at)
            }
            None if !self.keys.operating && self.go_to_other_file(name, linewise) => HostOutcome::Rejected,
            None => {
                self.complain(format!("The mark {name} isn't set"));
                HostOutcome::Rejected
            }
        }
    }

    // Searching.

    pub(crate) fn pattern(&self, search: &Search) -> Result<Pattern, String> {
        let case = Case { ignore: self.options.ignorecase, smart: self.options.smartcase && search.typed };
        search::compile(&search.source, self.style, case)
    }

    /// The pattern searched for last.
    pub(crate) fn last_pattern(&self) -> Result<(Search, Pattern), String> {
        let search = self.search.clone().ok_or("Nothing was searched for yet")?;
        let pattern = self.pattern(&search)?;
        Ok((search, pattern))
    }

    pub(crate) fn search_from_cursor(&mut self, count: usize, reverse: bool) -> Option<usize> {
        self.search_from(self.view().cursor, count, reverse)
    }

    /// Match number `count` from `from`, in the last search's direction or the other. Says so
    /// when there is none.
    fn search_from(&mut self, from: usize, count: usize, reverse: bool) -> Option<usize> {
        self.unlit = false;
        let (search, pattern) = match self.last_pattern() {
            Ok(found) => found,
            Err(error) => {
                self.complain(error);
                return None;
            }
        };
        let backward = search.backward != reverse;
        let (mut at, mut around) = (from, false);
        for _ in 0..count.max(1) {
            let Some((found, wrapped)) = pattern.next(&self.file().text, at, backward, false) else {
                self.complain(search::with_hint(format!("Not found: {}", search.source), &search.source));
                return None;
            };
            at = self.on_character(found.start);
            around |= wrapped;
        }
        if around {
            self.say(if backward { "Went on from the end" } else { "Went on from the start" });
        }
        Some(at)
    }

    /// The outcome for `/` that was typed. `.` looks for the same again.
    pub(crate) fn found_by_typing(&mut self, at: usize) -> HostOutcome {
        match self.place_target(at) {
            HostOutcome::Target(range) if self.keys.operating => {
                self.asked_for = self.search.clone();
                HostOutcome::RememberedTarget { range, replay: Target::Searched.request() }
            }
            outcome => outcome,
        }
    }

    /// `gn`: the match that the cursor is on, or the next one. A selection grows to it.
    fn find_match(&mut self, backward: bool, count: usize) -> Option<Range<usize>> {
        let (_, pattern) = self.last_pattern().map_err(|e| self.complain(e)).ok()?;
        let view = self.view();
        let (text, cursor) = (&self.file().text, view.cursor);
        let line = text.line_of(cursor);
        let on = pattern.matches(text, line..line + 1).find(|m| m.contains(&cursor) || m.start == cursor);
        // (A selection of more than one character starts from its end.)
        // (One character that is selected already is a match done.)
        let done = view.selection.is_some() && on.as_ref().is_some_and(|m| vimlet::TextSource::next_grapheme(text, cursor) >= m.end);
        let on = on.filter(|_| !done);
        let anchor = view.selection.map(|s| s.anchor.0).filter(|a| done || *a != cursor);
        let mut found = match on.filter(|_| anchor.is_none()) {
            Some(on) => on,
            None => pattern.next(text, cursor, backward, false)?.0,
        };
        for _ in 1..count {
            found = pattern.next(text, found.start, backward, false)?.0;
        }
        if found.is_empty() {
            // (A match for `^` or `$` is the character there.)
            found.end = vimlet::TextSource::next_grapheme(text, found.start).min(text.end(text.line_of(found.start)));
        }
        Some(match anchor {
            Some(anchor) if backward => found.start..vimlet::TextSource::next_grapheme(text, anchor).max(found.end),
            // (After the last match it is the first one, before the selection.)
            Some(anchor) => anchor.min(found.start)..vimlet::TextSource::next_grapheme(text, anchor).max(found.end),
            None => found,
        })
    }
}

/// A change of several lines to as many others, a line at a time: then marks in them stay.
fn line_by_line(text: &Text, range: Range<usize>, new: String) -> Vec<(Range<usize>, String)> {
    let old = text.slice(range.clone());
    let breaks = |s: &str| s.matches('\n').count();
    if breaks(&old) == 0 || breaks(&old) != breaks(&new) {
        return vec![(range, new)];
    }
    let mut at = range.start;
    let one = |(old, new): (&str, &str)| {
        let start = at;
        at += old.len() + 1;
        (start..start + old.len(), new.to_owned())
    };
    old.split('\n').zip(new.split('\n')).map(one).collect()
}

/// Whether an operator takes characters with `target`, not lines from the start.
fn by_characters(target: EditTarget) -> bool {
    match target {
        EditTarget::Selection | EditTarget::Lines | EditTarget::Object(_, TextObjectKind::Paragraph) => false,
        EditTarget::Motion(motion) => {
            !matches!(motion, Motion::Down | Motion::Up | Motion::FirstLine | Motion::LastLine | Motion::Percent | Motion::NextLineFirstNonBlank)
        }
        EditTarget::Host(TargetRequest::Mark { linewise, .. }) => !linewise,
        EditTarget::Host(TargetRequest::Syntax { id }) => !matches!(target_of(id), Target::Top | Target::Middle | Target::Bottom | Target::LineBelow | Target::LineAbove | Target::LineHere),
        _ => true,
    }
}

/// The last line of what is from `from` to `to`, which isn't in it.
pub fn last_line(text: &Text, from: usize, to: usize, shape: ed_proto::Shape) -> u32 {
    let line = text.line_of(to);
    // (It ends where that line starts, unless it is the text's last one, and empty.)
    let before = to > from && to == text.start(line) && (shape != ed_proto::Shape::Lines || to < text.len());
    (line - usize::from(before)) as u32
}

fn no_yank() -> Register {
    Register::from_text("", Shape::Block { width: usize::MAX })
}
