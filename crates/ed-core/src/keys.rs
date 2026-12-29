//! Keys: which are vimlet's, and the commands it doesn't know.
//!
//! Before a command is complete, what was typed of it is in `Typing` (a register, a count, the
//! first key of `zz`) or, once vimlet has seen a key of it, in the split's `EditingState`.

use ed_proto::{Jump, Key, Pos};
use vimlet::{Action, Binding, BindingContext, Command, Input, InputOrigin, Lifecycle, Mode, Shape, Step, TargetRequest};

use crate::file::Selected;
use crate::leap::Leap;
use crate::marks::Place;
use crate::ops::{self, Target};
use crate::record::{Recorder, State};
use crate::scripts::{Bound, Call, Kind};
use crate::registers::Name;
use crate::surround::{Surround, SURROUND};
use crate::tidy::{self, LINES};
use ed_proto::Side;
use crate::{links, objects, Ask, Core, GlobalMark, OnChange, Out};

/// How far a key got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Did {
    /// The command needs more keys.
    More,
    Done,
    /// It couldn't be done, or there is no such command. That ends a macro, as in Vim.
    Failed,
}

impl Did {
    pub fn when(done: bool) -> Did {
        if done { Did::Done } else { Did::Failed }
    }
}

/// The first key of a command that is the core's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prefix {
    Register,
    Mark,
    Record,
    Play,
    Z,
    G,
    /// `Ctrl-w`, and a count typed after it.
    Window(Option<usize>),
    /// `[` (back) or `]`.
    Bracket { back: bool },
    /// `gs`
    Surround(Surround),
    /// `Z`
    Quit,
}

const COUNT: usize = 100_000;

#[derive(Default)]
pub struct Typing {
    pub(crate) prefix: Option<Prefix>,
    /// `Ctrl-r` was typed in insert mode or after `:`, and the register's name is next.
    pub inserting_register: bool,
    /// The text to insert is this register's: each cursor has its own.
    pub from_register: Option<char>,
    count: Option<usize>,
    /// A count typed before the register's name.
    first_count: Option<usize>,
    /// The register typed for this command.
    pub register: Option<Name>,
    /// That of the last change, which `.` uses again.
    pub changed_with: Option<Name>,
    /// Whether the command is `.`.
    pub repeating: bool,
    /// Whether an operator waits for its motion.
    pub operating: bool,
    /// Where the cursor was before a command that jumps.
    pub jump: Option<Place>,
    /// An operation of vimlet's that waits for the pattern being typed.
    pub waiting: Option<vimlet::HostOperation>,
    /// Whether the last operation of vimlet's couldn't be done.
    pub failed: bool,
    /// Where `Target::Place` is.
    pub to: usize,
    /// For the operator that waits: its last key, its count, and the one typed after it.
    operator: Option<(char, usize)>,
    motion_count: usize,
    /// `3.` makes this the count of the next `.` as well.
    pub repeat_count: Option<usize>,
    /// The text's length when vimlet last changed it or took from it, and from where that was.
    pub text_length: usize,
    pub taken_from: Option<usize>,
    /// What an operator took, as Vim has it: whole lines or not.
    pub lines: Option<(String, Shape)>,
    /// Whether there was a selection when the command was completed.
    pub selected: bool,
    /// Whether the operator's target is a text object.
    pub object: bool,
    /// Whether the operator found nothing to take.
    pub nothing: bool,
    /// For `aw`: where the line's indentation ends, if the cursor is after that.
    pub indent_end: Option<usize>,
    /// Where the text object that the core found for an operator starts.
    pub object_start: Option<usize>,
    /// The operator's motion goes nowhere, which isn't a failure.
    pub nowhere: bool,
    /// For `A` in a block: where its first line ends, and how many blanks it needs there.
    pub pad: Option<(usize, usize)>,
    /// Where the text object that the core selects ends.
    pub select_to: Option<usize>,
    /// The column that the cursor was in before the command. Those that go to another line
    /// (`G`, `dd`, `Ctrl-d`) keep to it, as in Neovim, where `startofline` is off.
    pub column: f32,
    /// Whether the operator deletes lines as such, and so keeps the column.
    pub keep_column: bool,
    /// The operator's motion is one that has what it deletes go to `"1`, however short it is.
    pub far: bool,
    /// Where the cursor was when an operator of the core's own began.
    pub was_at: usize,
    /// Whether vimlet pasted, so that what it deleted was the text pasted over.
    pub pasting: bool,

    recording: Option<Recorder>,
    /// The macro that was recorded last.
    recorded: Option<char>,
    /// That which was played last, for `@@`.
    pub last_macro: Option<String>,
    /// The macro to play now, and how often.
    pub plays: Option<(String, usize)>,
    /// How many macros and plugins are inside each other.
    pub depth: usize,
    /// How many macros were played for the last key typed; 1 for a plugin or a `:normal`.
    pub played: usize,
    /// The last line that was typed to its end: its sign, and the text.
    entered: Option<(char, String)>,
    /// Something was done that a recording can only have as the very keys.
    pub exact: bool,

    /// Keys that could become a plugin's.
    pub begun: Vec<Key>,
    /// Text for an insertion is being typed: none of it is a plugin's keys.
    pub literal: bool,
    /// A jump by letters is being typed.
    pub leap: Option<Leap>,
    /// What `gsa` is about to go around.
    pub around: Vec<std::ops::Range<usize>>,
    /// What the key that is typed is for the recording, if that isn't the key itself.
    record_as: Option<Key>,
    /// The plugin's operator that waits for its motion, and its last key.
    operator_of: Option<(u64, Key)>,
    /// The one of the last change, for `.`.
    changed_by: Option<u64>,
    /// What an operator is to be run on, once vimlet is through with it.
    pub call: Option<Call>,
    /// A plugin runs: it can't leave its file.
    pub confined: bool,
    /// Inside a `:g`.
    pub global: bool,
    /// A plugin's that can put in a snippet, which it does once it has ended: this one.
    pub may_snippet: bool,
    pub snippet: Option<String>,
    /// It is only asked for a text object.
    pub reading: bool,

    /// How many `:normal`s are inside each other.
    pub normals: usize,

    /// Where the insertion started, which `Ctrl-w` stops at once.
    pub insert_start: usize,
    /// A key moved the cursor in insert mode, and nothing was typed since.
    pub moved_in_insert: bool,
    /// The cursor is after blanks that the core put there, which go if nothing follows them.
    pub indented: bool,
    /// Whether the last change was of a block that goes to every line's end, as after `$`.
    pub changed_to_ends: bool,
    /// How many lines and columns the last changed block had, for `.`.
    pub block_size: (usize, usize),
    /// Whether the last changed selection was of whole lines, for the same.
    pub changed_lines: bool,
    /// The block that vimlet asked about last. (For `.` there is no selection to look at.)
    pub block_asked: Option<vimlet::Selection>,
    /// For `A` in such a block: the lines after the first, and where the typed text starts.
    pub append_to: Option<(std::ops::Range<usize>, usize)>,
    /// Whether this is `c` for a block.
    pub block: bool,
    /// Whether what is typed goes to several lines.
    pub in_block: bool,
    /// What is typed is put there several times, as after `3i`.
    pub repeats: bool,
    /// The closing brackets and quotes that came by themselves in this insertion, and that
    /// weren't typed since.
    pub unclosed: Vec<char>,
    /// For `3o`: the count, and the indentation each line gets.
    pub opened: Option<(usize, String)>,
    /// For `o` on a line that others are hidden under: the place whose indentation counts.
    pub indent_like: Option<usize>,
    /// Whether the last change was an operator on lines with hidden ones among them, and how
    /// many of them showed: `.` counts those that show again.
    pub over_folds: Option<(LinesOperator, usize)>,
}

/// An operator, by its last key: for whole lines that is typed again. And whose it is, if it is a
/// plugin's.
pub type LinesOperator = (char, Option<(u64, Key)>);

impl Typing {
    pub fn recording(&self) -> Option<char> {
        self.recording.as_ref().map(|r| r.name)
    }

    /// For a plugin that runs in what `self` is doing.
    pub fn for_plugin(&self, reading: bool) -> Typing {
        Typing { depth: self.depth + 1, normals: self.normals, played: self.played.max(1), column: self.column, confined: true, reading, ..Typing::default() }
    }

    /// For one more cursor: what `.` needs to know of the last change.
    pub fn for_cursor(&self) -> Typing {
        Typing {
            changed_with: self.changed_with,
            repeat_count: self.repeat_count,
            changed_by: self.changed_by,
            changed_to_ends: self.changed_to_ends,
            block_size: self.block_size,
            changed_lines: self.changed_lines,
            over_folds: self.over_folds.clone(),
            ..Typing::default()
        }
    }

    /// `other` was in the place of `self` until now: this takes back what isn't a cursor's.
    pub fn keep_shared(&mut self, other: &mut Typing) {
        use std::mem::swap;
        swap(&mut self.recording, &mut other.recording);
        swap(&mut self.recorded, &mut other.recorded);
        swap(&mut self.last_macro, &mut other.last_macro);
        swap(&mut self.plays, &mut other.plays);
        swap(&mut self.depth, &mut other.depth);
        swap(&mut self.played, &mut other.played);
        swap(&mut self.normals, &mut other.normals);
        swap(&mut self.entered, &mut other.entered);
        swap(&mut self.exact, &mut other.exact);
        swap(&mut self.record_as, &mut other.record_as);
        swap(&mut self.begun, &mut other.begun);
        swap(&mut self.literal, &mut other.literal);
    }

    pub fn count(&self) -> Option<usize> {
        self.count
    }

    /// The count typed after an operator, or 1.
    pub fn motion_count(&self) -> usize {
        if self.operator.is_some() { self.motion_count.max(1) } else { 1 }
    }

    /// Whether no command of the core's own is being typed.
    pub fn at_rest(&self) -> bool {
        self.prefix.is_none()
    }

    /// The text was changed by something else than what is typed.
    pub fn edited(&mut self, edit: &ed_proto::Edit) {
        for range in &mut self.around {
            crate::cursors::shift(&mut range.start, edit);
            crate::cursors::shift(&mut range.end, edit);
        }
    }

    pub fn await_surround(&mut self, next: Surround) {
        self.prefix = Some(Prefix::Surround(next));
    }

    /// How many keys of the command being typed are recorded.
    pub fn recorded_keys(&self) -> Option<usize> {
        self.recording.as_ref().map(Recorder::typed)
    }

    /// Record `keys` for those from number `from` on, and `last` for the one that is typed now.
    pub fn record_instead(&mut self, from: usize, keys: Vec<Key>, last: Key) {
        if let Some(recorder) = &mut self.recording {
            recorder.replace(from, keys);
            self.record_as = Some(last);
        }
    }

    pub fn after_g(&self) -> bool {
        self.prefix == Some(Prefix::G)
    }

    pub fn note_operator(&mut self, id: u64) {
        self.changed_by = Some(id);
    }

    pub fn note_line(&mut self, sign: char, text: &str) {
        self.entered = Some((sign, text.to_owned()));
    }

    /// The macro that `:macro save` is about.
    pub fn letter(&self) -> Option<char> {
        let played = || self.last_macro.as_ref().filter(|m| m.len() == 1)?.chars().next();
        self.recorded.or_else(played)
    }

    /// The plugin's operator for the change being made.
    pub fn operates_for(&self) -> Option<u64> {
        if self.repeating { self.changed_by } else { self.operator_of.as_ref().map(|(id, _)| *id) }
    }

    pub fn is_pending(&self) -> bool {
        !self.begun.is_empty() || self.prefix.is_some() || self.count.is_some() || self.first_count.is_some() || self.register.is_some() || self.inserting_register || self.leap.is_some()
    }

    /// What was typed of a command that isn't complete.
    pub fn forget_begun(&mut self) {
        self.begun.clear();
        self.inserting_register = false;
        (self.prefix, self.count, self.first_count, self.register) = (None, None, None, None);
        (self.operator, self.operator_of, self.leap) = (None, None, None);
    }

    /// An operator that waits for a motion, and how many times that is to be done.
    pub fn lines_operator(&self) -> Option<(LinesOperator, usize)> {
        self.operator.map(|(c, count)| ((c, self.operator_of.clone()), count.max(1).saturating_mul(self.motion_count.max(1))))
    }

    pub fn take_count(&mut self) -> Option<usize> {
        let count = match (self.first_count.take(), self.count.take()) {
            (Some(a), Some(b)) => Some(a.saturating_mul(b)),
            (a, b) => a.or(b),
        };
        count.map(|c| c.min(COUNT))
    }
}

impl Core {
    /// A key was typed.
    pub fn key(&mut self, key: Key) {
        if matches!(key, Key::Named(_)) && above_or_below(&key).is_none() && !self.bound.iter().any(|b| b.keys.contains(&key)) {
            return;
        }
        let several = self.cursors.is_some();
        let before = self.keys.recording.is_some().then(|| self.record_state());
        if let (Some(before), Some(recorder)) = (&before, &mut self.keys.recording) {
            recorder.settle(before);
        }
        (self.keys.played, self.keys.exact, self.keys.entered) = (0, false, None);
        self.around_shown.clear();
        // (`@@` in a macro would mean that macro itself.)
        let again = key == Key::Char('@') && self.keys.prefix == Some(Prefix::Play);
        let last = self.keys.last_macro.as_ref().filter(|m| again && m.len() == 1).and_then(|m| m.chars().next());
        self.press(key.clone());
        let played = self.play_next();
        self.report(played);
        self.keys.exact |= several || self.cursors.is_some();
        if let Some(before) = before {
            let after = self.record_state();
            let (entered, exact) = (self.keys.entered.take(), self.keys.exact);
            if let Some(recorder) = &mut self.keys.recording {
                recorder.key(self.keys.record_as.take().or(last.map(Key::Char)).unwrap_or(key), &before, &after, entered, exact);
            }
        }
        self.sync();
        self.reveal(self.active);
    }

    /// Typed keys that could become a plugin's are taken as they are: nothing followed.
    pub fn give_up_keys(&mut self) {
        self.flush_bound();
        let played = self.play_next();
        self.report(played);
        self.sync();
        self.reveal(self.active);
    }

    /// Whether typed text waits for the next key, which could make it a plugin's.
    pub fn holds_text(&self) -> bool {
        !self.keys.begun.is_empty() && self.is_inserting()
    }

    fn record_state(&self) -> State {
        let mode = self.view().state.mode();
        State {
            line: self.line.as_ref().map(|l| l.edit.text().to_owned()),
            inserting: self.is_inserting(),
            selecting: mode.is_visual(),
            unclosed: !self.keys.unclosed.is_empty(),
            at_rest: mode == Mode::Normal && self.line.is_none() && self.confirm.is_none() && !self.is_pending(),
        }
    }

    /// The core waits for a key: what was changed since the last is a step to undo, unless
    /// that goes on.
    pub(crate) fn sync(&mut self) {
        let inserting = matches!(self.view().state.mode(), Mode::Insert | Mode::Replace);
        if !inserting && self.confirm.is_none() {
            self.files.iter_mut().for_each(|f| f.history.close());
        }
        self.settle_view();
        self.settle_cursors();
        self.settle_fields();
    }

    /// `:normal`: type `keys`, and end what they leave open.
    pub(crate) fn play_normal(&mut self, keys: &[Key]) {
        self.keys.played = self.keys.played.max(1);
        // (A command that can't be done ends it, which isn't said, as in Vim.)
        let mut played = self.type_keys(keys).and_then(|()| self.play_next());
        self.keys.plays = None;
        if played.as_ref().is_err_and(|stopped| stopped.expected) {
            played = Ok(());
        }
        self.report(played);
        self.end_open();
    }

    /// One key, typed or played. Whether what it completed could be done.
    pub(crate) fn press(&mut self, key: Key) -> bool {
        if self.confirm.is_some() {
            self.answer(&key);
            return true;
        }
        let inserting = matches!(self.view().state.mode(), Mode::Insert | Mode::Replace);
        let key = match key {
            Key::Char(name) if std::mem::take(&mut self.keys.inserting_register) => match self.register(name) {
                Some((text, _)) => {
                    self.keys.from_register = Some(name);
                    Key::Text(text)
                }
                // (Another cursor can have something there.)
                None if self.cursors.is_some() => {
                    self.keys.from_register = Some(name);
                    Key::Text(String::new())
                }
                None => return self.finish(Did::Failed),
            },
            Key::Ctrl('r') if self.line.is_some() || inserting => {
                self.keys.inserting_register = true;
                return true;
            }
            key => {
                self.keys.inserting_register = false;
                key
            }
        };
        // Plugins' keys: where a command starts, or in inserted text.
        let waiting = !self.keys.begun.is_empty();
        if waiting || (!self.bound.is_empty() && !self.keys.literal && self.begins_command()) {
            self.keys.begun.push(key);
            return self.take_bound(false);
        }
        let done = self.do_key(key);
        self.begin_snippet(done)
    }

    /// A key that isn't a plugin's.
    fn do_key(&mut self, key: Key) -> bool {
        if matches!(key, Key::Named(_)) {
            return above_or_below(&key).is_none_or(|up| self.add_cursor_away(up));
        }
        if self.fields_key(&key) {
            return true;
        }
        let done = self.do_at_cursors(key);
        self.settle_fields();
        done
    }

    fn do_at_cursors(&mut self, key: Key) -> bool {
        // (Plugins have only the main cursor.)
        if self.line.is_none() && !self.keys.confined {
            if let Some(done) = self.cursors_key(&key) {
                return done;
            }
        }
        self.keys.from_register = None;
        self.do_one(key)
    }

    /// After a key: what a plugin that ran asked for. `done`: whether the key could be done.
    fn begin_snippet(&mut self, done: bool) -> bool {
        let Some(snippet) = self.keys.snippet.take() else { return done };
        // (What is typed after it isn't only text, for a macro.)
        self.keys.exact = true;
        if self.view().state.mode().is_visual() {
            self.do_key(Key::Esc);
        }
        (self.is_inserting() || self.do_key(Key::Char('i'))) && self.do_key(Key::Snippet(snippet))
    }

    /// The same for the main cursor only.
    pub(crate) fn do_one(&mut self, key: Key) -> bool {
        let did = if self.line.is_some() {
            self.line_key(key)
        } else if self.is_inserting() {
            self.insert_key(key)
        } else {
            self.command_key(key)
        };
        let done = self.finish(did);
        match self.keys.call.take() {
            Some(call) => self.call(&call),
            None => done,
        }
    }

    /// Run something of a plugin's, and say what goes wrong.
    fn call(&mut self, call: &Call) -> bool {
        if let Call::Operator { id, .. } = call {
            if id & SURROUND != 0 {
                let did = self.put_around(*id);
                return self.finish(did);
            }
            if id & LINES != 0 {
                let did = self.tidy(call);
                return self.finish(did);
            }
        }
        let result = self.run_script(call);
        if let Err(stopped) = &result {
            self.complain(stopped.text.clone());
        }
        self.finish(Did::when(result.is_ok()))
    }

    /// Whether the next key is the first of a command, but for its count and register.
    pub(crate) fn begins_command(&self) -> bool {
        self.line.is_none() && self.confirm.is_none() && self.keys.prefix.is_none() && self.keys.leap.is_none() && !self.view().state.has_pending_input()
    }

    /// Do what was begun: a plugin's keys, or else these keys themselves. `all`: nothing follows
    /// that could make them more.
    fn take_bound(&mut self, all: bool) -> bool {
        while !self.keys.begun.is_empty() {
            let mode = match self.view().state.mode() {
                Mode::Normal => 'n',
                Mode::Insert | Mode::Replace => 'i',
                _ => 'v',
            };
            let begun = &self.keys.begun;
            let of = || self.bound.iter().filter(|b| b.what != Kind::Object && !b.keys.is_empty() && b.modes.contains(mode));
            let first = self.begins_command();
            if !all && first && of().any(|b| b.keys.len() > begun.len() && b.keys.starts_with(begun)) {
                return true;
            }
            let found = of().filter(|b| first && begun.starts_with(&b.keys)).max_by_key(|b| b.keys.len()).cloned();
            let done = match found {
                Some(bound) => {
                    self.keys.begun.drain(..bound.keys.len());
                    let rest = std::mem::take(&mut self.keys.begun);
                    let done = self.bound_keys(&bound);
                    self.keys.begun = rest;
                    done
                }
                None => {
                    let key = self.keys.begun.remove(0);
                    let rest = std::mem::take(&mut self.keys.begun);
                    let done = self.do_key(key);
                    self.keys.begun = rest;
                    done
                }
            };
            let done = self.begin_snippet(done);
            if !done {
                self.keys.begun.clear();
                return false;
            }
        }
        true
    }

    pub(crate) fn flush_bound(&mut self) {
        self.take_bound(true);
    }

    /// Give an operator that is being typed to a plugin.
    pub fn operate_for(&mut self, plugin: (u64, Key)) {
        self.keys.operator_of = Some(plugin);
    }

    fn bound_keys(&mut self, bound: &Bound) -> bool {
        if self.view().state.mode().is_visual() {
            self.select_hidden();
        }
        match bound.what {
            Kind::Operator => {
                let did = self.begin_operator(bound.id, bound.keys.last().cloned().unwrap_or(Key::Esc));
                let done = self.finish(did);
                match self.keys.call.take() {
                    Some(call) => self.call(&call),
                    None => done,
                }
            }
            _ => {
                self.keys.exact |= self.is_inserting();
                let count = self.keys.take_count();
                self.call(&Call::Function { id: bound.id, count })
            }
        }
    }

    /// Begin an operator that vimlet doesn't know. `last`, typed again, is for whole lines.
    pub(crate) fn begin_operator(&mut self, id: u64, last: Key) -> Did {
        self.keys.operating = false;
        self.view_mut().x = None;
        self.keys.column = self.column();
        self.set_operator(if let Key::Char(c) = last { c } else { '\0' });
        self.keys.operator_of = Some((id, last));
        self.keys.was_at = self.view().cursor;
        // (vimlet knows one that does nothing itself, as this.)
        self.feed_g('q')
    }

    /// Clean up after a complete command.
    pub(crate) fn finish(&mut self, did: Did) -> bool {
        if did == Did::More {
            return true;
        }
        if self.view().state.mode() == Mode::Normal {
            // (Esc can end a selection that went on to the line break.)
            let (at, on) = (self.view().cursor, self.on_character(self.view().cursor));
            if at != on {
                self.view_mut().cursor = on;
            }
        }
        self.keys.indent_like = None;
        self.uncover();
        if let Some(from) = self.keys.jump.take().filter(|_| self.cursors.is_none()) {
            let to = self.place();
            if did == Did::Done && (from.file, from.pos) != (to.file, to.pos) {
                self.view_mut().jumps.leave(from);
            }
        }
        self.clear_command();
        did == Did::Done
    }

    /// Give up a command that isn't complete.
    pub(crate) fn end_pending(&mut self) {
        if self.view().state.has_pending_input() {
            self.with_vimlet(|session, state, _| session.lifecycle(state, Lifecycle::CancelPending));
        }
        self.clear_command();
    }

    /// The same for all cursors, of which each has begun it.
    pub(crate) fn end_pending_at_all(&mut self) {
        self.end_pending();
        for i in 0..self.others().len() {
            self.swap_cursor(i);
            self.end_pending();
            self.swap_cursor(i);
        }
    }

    fn clear_command(&mut self) {
        let keys = &mut self.keys;
        keys.forget_begun();
        (keys.repeating, keys.operating, keys.far, keys.jump) = (false, false, false, None);
    }

    /// The text object of a plugin's for these keys.
    fn object_of(&self, first: Option<char>, key: &Key) -> Option<u64> {
        let first = first.filter(|c| matches!(c, 'i' | 'a'))?;
        self.bound.iter().rev().find(|b| b.what == Kind::Object && matches!(&b.keys[..], [f, k] if *f == Key::Char(first) && k == key)).map(|b| b.id)
    }

    /// A key in normal or visual mode.
    pub(crate) fn command_key(&mut self, key: Key) -> Did {
        let key = if key == Key::Ctrl('c') { Key::Esc } else { key };
        if matches!(key, Key::Snippet(_)) {
            return Did::Failed;
        }
        if let Some(leap) = self.keys.leap.take() {
            return self.leap_key(leap, key);
        }
        if let Some(prefix) = self.keys.prefix.take() {
            return self.second_key(prefix, key);
        }
        if self.view().state.binding_context() == BindingContext::OperatorPending {
            if let Some(did) = self.operate_on_folds(&key) {
                return did;
            }
            if self.too_far(&key) {
                self.feed(Key::Esc);
                return Did::Failed;
            }
        }
        self.keys.object = matches!(self.view().state.target_prefix(), Some('i' | 'a'));
        let state = &self.view().state;
        let visual = state.mode().is_visual();
        match state.binding_context() {
            // Whatever it is belongs to the key before it, such as `f` or `i`.
            BindingContext::Literal => match (state.target_prefix(), &key) {
                (first, _) if self.object_of(first, &key).is_some() => {
                    let id = ops::OBJECTS + self.object_of(first, &key).expect("it was found");
                    self.input(key, Binding::Command(Command::new(Action::Target(TargetRequest::Syntax { id }), 0)))
                }
                (Some('i'), Key::Char(c)) if objects::brackets(*c).is_some() => {
                    let target = match objects::brackets(*c) {
                        Some(('(', _)) => Target::InRound,
                        Some(('{', _)) => Target::InCurly,
                        Some(('[', _)) => Target::InSquare,
                        _ => Target::InAngle,
                    };
                    let version = self.file().version;
                    let did = self.target(key, target);
                    self.go_nowhere(did, version)
                }
                (Some('a'), Key::Char(c @ ('w' | 'W'))) if !visual && self.on_empty_line() => {
                    let target = if *c == 'w' { Target::AroundEmpty } else { Target::AroundEmptyBig };
                    self.target(key, target)
                }
                (Some('a'), Key::Char(c)) if objects::brackets(*c).is_some() => {
                    let before = (self.view().cursor, self.view().selection);
                    self.go_into_brackets(*c);
                    let did = self.feed(key);
                    if did == Did::Failed {
                        let view = self.view_mut();
                        (view.cursor, view.selection) = before;
                    }
                    did
                }
                (Some('a'), Key::Char('w' | 'W')) => {
                    let text = &self.file().text;
                    let first = text.first_non_blank(text.line_of(self.view().cursor));
                    self.keys.indent_end = Some(first).filter(|f| self.view().cursor >= *f);
                    let did = self.feed(key);
                    if let (Some(to), Some(s)) = (self.keys.indent_end.take(), self.view().selection) {
                        if s.anchor.0 < to && to <= s.cursor.0 {
                            self.view_mut().selection = Some(vimlet::Selection { anchor: vimlet::ByteOffset(to), ..s });
                        }
                    }
                    did
                }
                (Some('a'), Key::Char('p')) if self.no_paragraph() => {
                    self.with_vimlet(|session, state, _| session.lifecycle(state, Lifecycle::CancelPending));
                    Did::Failed
                }
                (Some('i'), Key::Char('t')) => self.target(key, Target::InTag),
                (Some('a'), Key::Char('t')) => self.target(key, Target::Tag),
                (Some('i' | 'a'), Key::Char('p')) if visual => {
                    let did = self.feed(key);
                    let text = &self.file().text;
                    let start = text.start(text.line_of(self.view().cursor));
                    let view = self.view_mut();
                    if let Some(selection) = view.selection.as_mut().filter(|s| s.shape == Shape::Line) {
                        (view.cursor, selection.cursor.0) = (start, start);
                    }
                    did
                }
                _ => self.feed(key),
            },
            BindingContext::OperatorPending => {
                let after_g = state.target_prefix() == Some('g');
                if state.target_prefix().is_none() && self.leaps(&key) {
                    return self.begin_leap(key == Key::Char('S'));
                }
                self.keys.operating = true;
                self.keys.far = !after_g && matches!(key, Key::Char('%' | '(' | ')' | '`' | '/' | '?' | 'n' | 'N' | '{' | '}'));
                let version = self.file().version;
                let nowhere = match key {
                    Key::Char('0') => self.view().cursor == self.file().text.start(self.pos().line as usize),
                    Key::Char('^') => self.view().cursor == self.on_character(self.file().text.first_non_blank(self.pos().line as usize)),
                    _ => false,
                };
                let last = self.keys.operator_of.as_ref().map(|(_, last)| last.clone());
                let did = match key {
                    // A plugin's: its last key again is for whole lines.
                    _ if !after_g && last.as_ref() == Some(&key) => self.feed(Key::Char('q')),
                    Key::Char('q') if last.is_some() => {
                        self.feed(Key::Esc);
                        Did::Failed
                    }
                    // (There is no word before.)
                    Key::Char('e' | 'E') if after_g && self.view().cursor == 0 => {
                        self.feed(Key::Esc);
                        Did::Failed
                    }
                    Key::Char('n') if after_g => self.target(key, Target::Match),
                    Key::Char('N') if after_g => self.target(key, Target::MatchBefore),
                    Key::Char('j') if after_g => self.target(key, Target::RowDown),
                    Key::Char('k') if after_g => self.target(key, Target::RowUp),
                    Key::Char('e') if after_g => self.target(key, Target::BackEnd),
                    Key::Char('E') if after_g => self.target(key, Target::BackEndBig),
                    Key::Char('*') if after_g => self.target(key, Target::PartWord),
                    Key::Char('#') if after_g => self.target(key, Target::PartWordBefore),
                    _ if after_g => self.feed(key),
                    Key::Char('b') => self.target(key, Target::Back),
                    Key::Char('B') => self.target(key, Target::BackBig),
                    Key::Char('H') => self.target(key, Target::Top),
                    Key::Char('M') => self.target(key, Target::Middle),
                    Key::Char('L') => self.target(key, Target::Bottom),
                    Key::Char('*') => self.target(key, Target::Word),
                    Key::Char('#') => self.target(key, Target::WordBefore),
                    Key::Char('+') | Key::Enter => self.target(key, Target::LineBelow),
                    Key::Char('-') => self.target(key, Target::LineAbove),
                    Key::Char('_') => self.target(key, Target::LineHere),
                    _ => self.feed(key),
                };
                self.keys.nowhere |= nowhere;
                self.go_nowhere(did, version)
            }
            _ => self.first_key(key),
        }
    }

    /// Whether `key` completes an operator on lines after the last one, as `dj` does there. Vim
    /// doesn't do that at all, and vimlet would take the lines that there are.
    fn too_far(&mut self, key: &Key) -> bool {
        if let Key::Char(c @ '0'..='9') = key {
            if *c != '0' || self.keys.motion_count > 0 {
                self.keys.motion_count = (self.keys.motion_count * 10 + (*c as usize - '0' as usize)).min(COUNT);
                return false;
            }
        }
        let Some((operator, count)) = self.keys.operator else { return false };
        let several = count.max(1) * self.keys.motion_count.max(1) > 1;
        let last = self.pos().line as usize == self.file().text.last_line();
        last && match key {
            Key::Char('j') => self.view().state.target_prefix().is_none(),
            Key::Down => true,
            Key::Char('$') => several,
            Key::Char(c) => *c == operator && several && self.view().state.target_prefix().is_none(),
            _ => false,
        }
    }

    fn first_key(&mut self, key: Key) -> Did {
        let visual = self.view().state.mode().is_visual();
        self.keys.operating = false;
        if !matches!(key, Key::Char('g' | '0'..='9')) {
            self.view_mut().x = None;
        }
        if matches!(key, Key::Char('^') | Key::Home) || (key == Key::Char('0') && self.keys.count.is_none()) {
            self.view_mut().want = None;
        }
        if self.leaps(&key) {
            return self.begin_leap(key == Key::Char('S'));
        }
        self.keys.column = self.column();
        let takes = |c: char| "dDxXcCsSyY<>=JuU~rpP:".contains(c);
        if visual && (matches!(key, Key::Char(c) if takes(c)) || matches!(key, Key::Delete | Key::Backspace | Key::Text(_))) {
            self.select_hidden();
        }
        let prefix = match key {
            Key::Char(c @ '0'..='9') if c != '0' || self.keys.count.is_some() => {
                let digit = c as usize - '0' as usize;
                self.keys.count = Some((self.keys.count.unwrap_or(0) * 10 + digit).min(COUNT));
                return Did::More;
            }
            Key::Char('"') => {
                self.keys.first_count = self.keys.take_count();
                Prefix::Register
            }
            Key::Char('m') => Prefix::Mark,
            Key::Char('z') => Prefix::Z,
            Key::Char('g') => Prefix::G,
            Key::Char('@') => Prefix::Play,
            Key::Char('Z') => Prefix::Quit,
            Key::Char(c @ ('[' | ']')) => Prefix::Bracket { back: c == '[' },
            Key::Ctrl('w') => Prefix::Window(None),
            Key::Char('q') => match self.keys.recording.take() {
                // (Ended by the `q` typed now, which isn't part of it.)
                Some(recorder) => {
                    let name = recorder.name;
                    self.keys.recorded = Some(name);
                    let scripts = self.scripts.clone();
                    if let Err(error) = scripts.record(name, recorder.end()) {
                        self.complain(error);
                    }
                    return Did::Done;
                }
                None => Prefix::Record,
            },
            Key::Char(':') => {
                let count = self.keys.take_count();
                let range = match count {
                    _ if visual => {
                        self.end_selection();
                        self.keys.column = self.column();
                        "'<,'>".to_owned()
                    }
                    Some(1) => ".".to_owned(),
                    Some(n) => format!(".,.+{}", n - 1),
                    None => String::new(),
                };
                self.open_line(':', &range);
                return Did::Done;
            }
            Key::Esc => {
                self.clear_command();
                self.feed(key);
                return Did::Done;
            }
            Key::Text(text) => return self.paste(&text),
            Key::Char('J') => return self.join(ops::JOIN),
            Key::Char('j' | 'k') | Key::Down | Key::Up => {
                let (line, last) = (self.pos().line as usize, self.file().text.last_line());
                let up = matches!(key, Key::Char('k') | Key::Up);
                let count = self.keys.take_count().unwrap_or(1);
                let to = self.view().closed.away(line, count, up, last);
                let count = to.abs_diff(line);
                if count == 0 {
                    return Did::Failed;
                }
                if self.in_block() && self.view().want.is_none_or(|(x, at)| x == f32::MAX || at != self.view().cursor) {
                    // (vimlet has the block's corners.)
                    let to_ends = self.block_to_ends();
                    self.keys.count = Some(count);
                    let did = self.feed_counted(key);
                    self.view_mut().want = to_ends.then_some((f32::MAX, self.view().cursor));
                    return did;
                }
                return self.go_to_line(Some(to));
            }
            Key::Char('X' | 'Y' | 'R' | 'S') if visual => return self.whole_lines_of_selection(key),
            Key::Char('D' | 'C') if visual && !self.in_block() => return self.whole_lines_of_selection(key),
            Key::Char(c @ ('I' | 'A')) if visual && !self.in_block() => {
                let Some(s) = self.view().selection else { return Did::Failed };
                let text = &self.file().text;
                let at = if c == 'I' { text.start(text.line_of(s.anchor.0.min(s.cursor.0))) } else { s.anchor.0.max(s.cursor.0) };
                self.end_selection();
                self.move_to(at);
                return self.feed(Key::Char(if c == 'I' { 'i' } else { 'a' }));
            }
            Key::Char('l' | ' ') | Key::Right if visual => return self.right_in_selection(),
            Key::Char('$') | Key::End if self.keys.count.is_some_and(|c| c > 1) && self.pos().line as usize == self.file().text.last_line() => {
                return Did::Failed;
            }
            Key::Ctrl('v') if !visual && self.keys.column == f32::MAX => {
                // (After `$` the block goes to every line's end.)
                self.feed_counted(key);
                return self.first_key(Key::Char('$'));
            }
            Key::Char('$') | Key::End if visual => {
                let did = self.feed_counted(key);
                if !self.in_block() {
                    self.keys.column = f32::MAX;
                    return self.go_to_line(Some(self.pos().line as usize));
                }
                self.view_mut().want = Some((f32::MAX, self.view().cursor));
                return did;
            }
            Key::Char('$') | Key::End => {
                let did = self.feed_counted(key);
                self.view_mut().want = Some((f32::MAX, self.view().cursor));
                return did;
            }
            Key::Char('+') | Key::Enter => return self.command(Action::Target(Target::LineBelow.request())),
            Key::Char('-') => return self.command(Action::Target(Target::LineAbove.request())),
            Key::Char('_') => return self.command(Action::Target(Target::LineHere.request())),
            Key::Char('=') => return self.begin_operator(tidy::INDENT, key),
            Key::Char('&') if !visual => {
                let lines = self.keys.take_count().map_or(String::new(), |n| format!(".,.+{}", n - 1));
                return self.do_line(&format!("{lines}s"));
            }
            Key::Char(c @ ('d' | 'c' | 'y' | '<' | '>')) if !visual => {
                self.set_operator(c);
                return self.feed_counted(key);
            }
            Key::Char('b') => return self.command(Action::Target(Target::Back.request())),
            Key::Char('B') => return self.command(Action::Target(Target::BackBig.request())),
            // (On an empty line these do nothing, and that is no failure.)
            Key::Char('x' | 'D') | Key::Delete if !visual && self.on_empty_line() => return Did::Done,
            Key::Char('*') => return self.jump_target(Target::Word),
            Key::Char('#') => return self.jump_target(Target::WordBefore),
            Key::Char('H') => return self.jump_target(Target::Top),
            Key::Char('M') => return self.jump_target(Target::Middle),
            Key::Char('L') => return self.jump_target(Target::Bottom),
            Key::Ctrl(c @ ('d' | 'u')) => {
                let count = self.keys.take_count();
                let to = self.half_page(c == 'u', count);
                return self.go_to_line(to);
            }
            Key::Ctrl('f' | 'b') | Key::PageDown | Key::PageUp => {
                let count = self.keys.take_count().unwrap_or(1);
                let to = self.page(matches!(key, Key::Ctrl('b') | Key::PageUp), count);
                return self.go_to_line(to);
            }
            Key::Ctrl('o') => return self.go_back(-1),
            Key::Tab => return self.go_back(1),
            Key::Ctrl(c @ ('a' | 'x')) => {
                let count = self.keys.take_count().unwrap_or(1) as i64;
                let by = if c == 'a' { count } else { -count };
                return if visual { self.add_to_lines(by) } else { self.add(c == 'a', count as usize) };
            }
            Key::Char('K') => return self.ask(Ask::Hover),
            // (vimlet's own `U` is a guess at Vim's, and isn't among Eshvi's commands.)
            Key::Char('U') if !visual => return Did::Failed,
            Key::Char('G') => {
                self.keys.jump = Some(self.place());
                let last = self.keys.count.is_none() && self.view().state.mode() != Mode::Visual;
                let did = self.feed_counted(key);
                let line = self.pos().line as usize;
                // (To see the last line itself, its number says so.)
                let line = if last { self.view().closed.first(line) } else { line };
                return if did == Did::Done { self.go_to_line(Some(line)) } else { did };
            }
            Key::Char('%') if self.keys.count.is_some() => {
                self.keys.jump = Some(self.place());
                self.feed_counted(key);
                return self.go_to_line(Some(self.pos().line as usize));
            }
            Key::Char('%' | '(' | ')' | '{' | '}' | '/' | '?' | 'n' | 'N' | '\'' | '`') => {
                self.keys.jump = Some(self.place());
                return self.feed_counted(key);
            }
            Key::Char('.') if self.keys.over_folds.is_some() && !visual => {
                let Some((operator, count)) = self.keys.over_folds.clone() else { return Did::Failed };
                self.keys.register = self.keys.register.or(self.keys.changed_with);
                let count = self.keys.take_count().unwrap_or(count);
                return self.operate_from_here(operator, count);
            }
            Key::Char('.') => {
                self.keys.repeating = true;
                self.keys.operating = true;
                // (`"1p` and then `.` puts back what was deleted before that, and so on.)
                if let (None, Some(Name::Deleted(n @ 1..=8))) = (self.keys.register, self.keys.changed_with) {
                    self.keys.changed_with = Some(Name::Deleted(n + 1));
                }
                self.keys.register = self.keys.register.or(self.keys.changed_with);
                self.load_register();
                let typed = self.keys.take_count();
                self.keys.repeat_count = typed.or(self.keys.repeat_count);
                self.keys.count = self.keys.repeat_count;
                return self.feed_counted(key);
            }
            Key::Char('p' | 'P') if !self.load_register() => return Did::Failed,
            Key::Char(c @ ('Y' | 'S')) if !visual && !self.view().closed.is_empty() => {
                let count = self.keys.take_count().unwrap_or(1);
                return self.operate_from_here((if c == 'Y' { 'y' } else { 'c' }, None), count);
            }
            Key::Char('o' | 'p') if !visual => {
                if key == Key::Char('o') || self.session.registers().get('"').is_some_and(|r| r.shape() == Shape::Line) {
                    self.go_to_hidden_end();
                }
                return self.feed_counted(key);
            }
            _ => return self.feed_counted(key),
        };
        self.keys.prefix = Some(prefix);
        Did::More
    }

    fn second_key(&mut self, prefix: Prefix, key: Key) -> Did {
        if key == Key::Esc {
            return Did::Done;
        }
        let c = match key {
            Key::Char(c) => c,
            // `Ctrl-w Ctrl-v` is `Ctrl-w v`.
            Key::Ctrl(c) if matches!(prefix, Prefix::Window(_)) => c,
            _ => return Did::Failed,
        };
        match prefix {
            Prefix::Register => match Name::new(c) {
                Some(name) => {
                    self.keys.register = Some(name);
                    Did::More
                }
                None => {
                    self.complain(format!("There is no register \"{c}"));
                    Did::Failed
                }
            },
            Prefix::Mark => self.set_mark(c),
            Prefix::Record => {
                if !c.is_ascii_lowercase() {
                    return Did::Failed;
                }
                // (One that is being played can't be told from what is typed.)
                if self.keys.played == 0 {
                    self.keys.recording = Some(Recorder::new(c, self.view().state.mode().is_visual()));
                }
                Did::Done
            }
            Prefix::Play => self.play(c),
            Prefix::Z => {
                if !matches!(c, 'z' | 't' | 'b') {
                    let count = self.keys.take_count().unwrap_or(1);
                    return self.fold_key(c, count).unwrap_or(Did::Failed);
                }
                if let Some(line) = self.keys.take_count() {
                    self.go_to_line(Some(line - 1));
                }
                self.put_line(c);
                Did::Done
            }
            Prefix::G => self.g_key(c),
            Prefix::Window(count) => {
                if let Some(digit) = c.to_digit(10) {
                    self.keys.prefix = Some(Prefix::Window(Some((count.unwrap_or(0) * 10 + digit as usize).min(COUNT))));
                    return Did::More;
                }
                let count = count.or_else(|| self.keys.take_count());
                self.window_key(c, count)
            }
            Prefix::Surround(so_far) => self.surround_key(so_far, c),
            Prefix::Quit => match c {
                'Z' => self.do_line("x"),
                'Q' => self.do_line("q!"),
                _ => Did::Failed,
            },
            Prefix::Bracket { back } => match c {
                'd' => self.ask(if back { Ask::PreviousDiagnostic } else { Ask::NextDiagnostic }),
                'c' => self.on_change(if back { OnChange::Previous } else { OnChange::Next }),
                'q' | 'Q' => {
                    let count = self.keys.take_count().unwrap_or(1);
                    self.step(match (c, back) {
                        ('q', false) => Jump::Next(count),
                        ('q', true) => Jump::Previous(count),
                        (_, false) => Jump::Last,
                        (_, true) => Jump::First,
                    })
                }
                _ => Did::Failed,
            },
        }
    }

    /// After `g`, in normal and visual mode.
    fn g_key(&mut self, c: char) -> Did {
        let visual = self.view().state.mode().is_visual();
        if !matches!(c, 'j' | 'k') {
            self.view_mut().x = None;
        }
        if visual && matches!(c, 'u' | 'U' | '~' | 'J' | 's' | 'q' | 'w') {
            self.select_hidden();
        }
        match c {
            's' => {
                self.keys.await_surround(Surround::Which);
                Did::More
            }
            'g' => {
                self.keys.jump = Some(self.place());
                let did = self.feed_g(c);
                let line = self.pos().line as usize;
                if did == Did::Done { self.go_to_line(Some(line)) } else { did }
            }
            'u' | 'U' | '~' if !visual => {
                self.set_operator(c);
                self.feed_g(c)
            }
            'e' => self.command(Action::Target(Target::BackEnd.request())),
            'E' => self.command(Action::Target(Target::BackEndBig.request())),
            'u' | 'U' | '~' => self.feed_g(c),
            'J' => self.join(ops::JOIN_PLAIN),
            'j' => self.command(Action::Target(Target::RowDown.request())),
            'k' => self.command(Action::Target(Target::RowUp.request())),
            'v' => self.select_again(),
            '*' => self.jump_target(Target::PartWord),
            '#' => self.jump_target(Target::PartWordBefore),
            'q' => self.begin_operator(tidy::FILL, Key::Char('q')),
            'w' => self.begin_operator(tidy::FILL_HERE, Key::Char('w')),
            '&' if !visual => self.do_line("%s&r"),
            ';' | ',' => {
                let count = self.keys.take_count().unwrap_or(1) as isize;
                self.go_to_change(if c == ';' { -count } else { count })
            }
            'f' | 'F' => self.go_to_file(c == 'F', None),
            'x' => self.go_to_link(),
            'n' | 'N' => {
                let target = if c == 'n' { Target::Match } else { Target::MatchBefore };
                let did = self.command(Action::SelectTarget(target.request()));
                if c == 'N' && did == Did::Done {
                    return self.command(Action::SwapVisual);
                }
                did
            }
            'd' => self.ask(Ask::Definition),
            'r' => self.ask(Ask::References),
            'I' => self.ask(Ask::Implementation),
            'y' => self.ask(Ask::TypeDefinition),
            'D' => self.ask(Ask::Declaration),
            'l' => self.ask(Ask::Diagnostic),
            '.' => {
                let selected = self.view().selection.is_some();
                if visual {
                    self.feed(Key::Esc);
                }
                let part = self.file().selected.filter(|_| selected).map(|s| self.part_of(s));
                self.ask(Ask::Actions(part.unwrap_or(self.pos()..self.pos())))
            }
            't' | 'T' if !self.may("go to another file") => Did::Failed,
            't' => {
                let to = self.keys.take_count();
                Did::when(self.go_to_tab(to, 1))
            }
            'T' => {
                let count = self.keys.take_count().unwrap_or(1);
                Did::when(self.go_to_tab(None, -(count as isize)))
            }
            'i' if !visual => {
                if let Some(pos) = self.file().inserted {
                    let at = self.file().text.at(pos);
                    self.view_mut().cursor = at;
                }
                self.feed_counted(Key::Char('i'))
            }
            _ => Did::Failed,
        }
    }

    /// After `Ctrl-w`.
    fn window_key(&mut self, c: char, count: Option<usize>) -> Did {
        if !self.may("change the splits") {
            return Did::Failed;
        }
        let side = |c: char| match c.to_ascii_lowercase() {
            'h' => Side::Left,
            'j' => Side::Down,
            'k' => Side::Up,
            _ => Side::Right,
        };
        let view = self.active;
        match c {
            's' | 'v' => self.split(self.options.side(c == 'v')),
            'h' | 'j' | 'k' | 'l' => {
                let mut moved = false;
                for _ in 0..count.unwrap_or(1) {
                    let Some(next) = self.splits.beside(self.active, side(c)) else { break };
                    self.focus(next);
                    moved = true;
                }
                if !moved {
                    self.out.push(Out::Leave(side(c)));
                }
                return Did::when(moved);
            }
            'H' | 'J' | 'K' | 'L' => self.splits.move_to(view, side(c)),
            'q' | 'c' => {
                let closed = if c == 'q' { self.close(view, false) } else { self.close_split() };
                if let Err(error) = closed {
                    self.complain(error);
                    return Did::Failed;
                }
            }
            'f' | 'F' => return self.go_to_file(c == 'F', Some(self.options.side(false))),
            'o' => self.only(),
            '=' => self.splits.balance(),
            'z' => {
                let zoom = (!self.splits.zoomed()).then_some(view);
                self.splits.zoom(zoom);
            }
            '<' | '>' | '+' | '-' => {
                let across = matches!(c, '<' | '>');
                let Some((_, area)) = self.splits.areas().into_iter().find(|(v, _)| *v == view) else { return Did::Failed };
                let shown = self.view();
                // The window's share that one row or column is.
                let one = if across { area.width / shown.columns as f32 } else { area.height / shown.rows as f32 };
                let by = one * count.unwrap_or(1) as f32;
                self.splits.resize(view, across, if matches!(c, '<' | '-') { -by } else { by });
            }
            _ => return Did::Failed,
        }
        Did::Done
    }

    /// Do what `text` is after `:`.
    fn do_line(&mut self, text: &str) -> Did {
        self.keys.exact = true;
        match self.execute(text) {
            Ok(()) => Did::Done,
            Err(error) => {
                self.complain(error);
                Did::Failed
            }
        }
    }

    /// `g;` and `g,`: to where the text was changed before, and back.
    fn go_to_change(&mut self, by: isize) -> Did {
        match self.file_mut().changed.go(by) {
            Ok(pos) => {
                self.jump_to(pos);
                Did::Done
            }
            Err(why) => {
                self.complain(why);
                Did::Failed
            }
        }
    }

    /// `gf`, `gF` (which goes to the line after the name, too) and `Ctrl-w f`.
    fn go_to_file(&mut self, to_line: bool, split: Option<Side>) -> Did {
        if !self.may("go to another file") {
            return Did::Failed;
        }
        let (text, view) = (&self.file().text, self.view());
        let found = match self.picked() {
            Some(name) => Some((name, None)),
            None => links::file_at(&text.line(text.line_of(view.cursor)), view.cursor - text.start(text.line_of(view.cursor))),
        };
        if self.view().selection.is_some() {
            self.feed(Key::Esc);
        }
        let Some((name, line)) = found else {
            self.complain("There is no file's name here");
            return Did::Failed;
        };
        let line = line.filter(|_| to_line);
        self.ask_for(Out::GoToFile { name, line, split, from: self.view().file });
        Did::Done
    }

    /// `gx`
    fn go_to_link(&mut self) -> Did {
        if !self.may("open a link") {
            return Did::Failed;
        }
        let text = &self.file().text;
        let (line, cursor) = (text.line_of(self.view().cursor), self.view().cursor);
        let found = links::link_at(&self.picked().unwrap_or(text.line(line).into_owned()), cursor - text.start(line));
        if self.view().selection.is_some() {
            self.feed(Key::Esc);
        }
        match found {
            Some(link) => {
                self.out.push(Out::OpenLink(link));
                Did::Done
            }
            None => {
                self.complain("There is no link here (gf goes to a file)");
                Did::Failed
            }
        }
    }

    /// What is selected, if that is within a line.
    fn picked(&self) -> Option<String> {
        let s = self.view().selection.filter(|s| s.shape == Shape::Character)?;
        let text = &self.file().text;
        let (from, to) = (s.anchor.0.min(s.cursor.0), s.anchor.0.max(s.cursor.0));
        let end = vimlet::TextSource::next_grapheme(text, to).min(text.end(text.line_of(to)));
        Some(text.slice(from..end).trim().to_owned()).filter(|t| !t.is_empty() && !t.contains('\n'))
    }

    /// What goes on now jumps away from here.
    pub(crate) fn keys_jump(&mut self) {
        self.keys.jump = Some(self.place());
    }

    pub(crate) fn only(&mut self) {
        let active = self.active;
        for view in self.splits.views() {
            if view != active {
                self.remove_view(view);
            }
        }
    }

    pub(crate) fn ask(&mut self, what: Ask) -> Did {
        if !self.may("ask a language server") {
            return Did::Failed;
        }
        let (view, file, pos) = (self.active, self.view().file, self.pos());
        self.out.push(Out::Ask { what, view, file, pos });
        Did::Done
    }

    pub(crate) fn step(&mut self, to: Jump) -> Did {
        if !self.may("go to another file") {
            return Did::Failed;
        }
        self.out.push(Out::GoToFound(to));
        Did::Done
    }

    pub(crate) fn on_change(&mut self, what: OnChange) -> Did {
        if !self.may("ask git") {
            return Did::Failed;
        }
        let (file, pos) = (self.view().file, self.pos());
        self.out.push(Out::Change { what, file, pos });
        Did::Done
    }

    fn play(&mut self, name: char) -> Did {
        let count = self.keys.take_count().unwrap_or(1);
        let name = if name == '@' { self.keys.last_macro.clone() } else { Some(name.to_string()) };
        let Some(name) = name else { return Did::Failed };
        match self.play_macro(&name, count) {
            Ok(()) => Did::Done,
            Err(error) => {
                self.complain(error);
                Did::Failed
            }
        }
    }

    /// Have a macro played once this command is through.
    pub(crate) fn play_macro(&mut self, name: &str, times: usize) -> Result<(), String> {
        if !self.scripts.has_macro(name) {
            return Err(format!("There is no macro {name}"));
        }
        self.keys.last_macro = Some(name.to_owned());
        self.keys.plays = Some((name.to_owned(), times));
        Ok(())
    }

    // Marks and jumps.

    fn set_mark(&mut self, name: char) -> Did {
        let pos = self.pos();
        match name {
            'a'..='z' => {
                self.file_mut().marks.insert(name, pos);
            }
            'A'..='Z' => {
                let file = self.file();
                let mark = GlobalMark { file: Some(file.id), path: file.path.clone(), pos };
                self.global_marks.insert(name, mark);
            }
            '\'' | '`' => {
                let place = self.place();
                self.view_mut().jumps.leave(place);
            }
            _ => return Did::Failed,
        }
        Did::Done
    }

    /// Where a mark is in the active file.
    pub(crate) fn mark(&self, name: char) -> Option<Pos> {
        let file = self.file();
        let selected = |first: bool| {
            let s = file.selected?;
            let (from, to) = (s.anchor.min(s.cursor), s.anchor.max(s.cursor));
            Some(if first { from } else { to })
        };
        match name {
            '\'' | '`' => Some(self.view().jumps.previous.filter(|p| p.file == file.id).map_or(Pos::default(), |p| p.pos)),
            '<' => selected(true),
            '>' => selected(false),
            'A'..='Z' => self.global_marks.get(&name).filter(|m| m.file == Some(file.id)).map(|m| m.pos),
            // (Where the text was changed last, and where the last insertion ended.)
            '.' => file.changed.last(),
            '^' => file.inserted,
            _ => file.marks.get(&name).copied(),
        }
    }

    /// Go to a mark that is in another file. Whether it is.
    pub(crate) fn go_to_other_file(&mut self, name: char, line: bool) -> bool {
        let Some(mark) = self.global_marks.get(&name).cloned() else { return false };
        if mark.file != Some(self.view().file) && !self.may("go to another file") {
            return false;
        }
        let pos = if line { Pos::new(mark.pos.line, 0) } else { mark.pos };
        match (mark.file, mark.path) {
            (Some(file), _) if file == self.view().file => return false,
            (Some(file), _) => {
                let from = self.place();
                self.show(file);
                self.view_mut().jumps.leave(from);
                self.jump_to(pos);
            }
            (None, Some(path)) => self.ask_for(Out::Open { path, split: None, at: Some(pos) }),
            (None, None) => return false,
        }
        true
    }

    /// `Ctrl-o` and `Ctrl-i`.
    fn go_back(&mut self, by: isize) -> Did {
        let count = self.keys.take_count().unwrap_or(1) as isize;
        let here = self.place();
        if !self.may("go to another place that you were at") {
            return Did::Failed;
        }
        let Some(place) = self.view_mut().jumps.go(by * count, here) else { return Did::Failed };
        self.show(place.file);
        self.jump_to(place.pos);
        Did::Done
    }

    /// Put the cursor at `pos`.
    pub(crate) fn jump_to(&mut self, pos: Pos) {
        let at = self.file().text.at(pos);
        self.move_to(at);
    }

    /// The same, in bytes. A selection goes on to there.
    pub(crate) fn move_to(&mut self, at: usize) -> Did {
        self.keys.to = at;
        self.keys.operating = false;
        self.command(Action::Target(Target::Place.request()))
    }

    pub(crate) fn go_to_line(&mut self, line: Option<usize>) -> Did {
        let Some(line) = line else { return Did::Failed };
        let at = self.same_column(line);
        let did = self.move_to(at);
        let column = self.keys.column;
        let view = self.view_mut();
        // (vimlet would keep a selection to the characters.)
        view.cursor = at;
        if let Some(selection) = &mut view.selection {
            selection.cursor.0 = at;
        }
        view.want = Some((column, at));
        did
    }

    /// The column that a command to another line keeps to. On a tab that is its last one, where
    /// Vim shows the cursor.
    pub(crate) fn column(&self) -> f32 {
        let text = &self.file().text;
        let (view, line) = (self.view(), self.pos().line as usize);
        if let Some((x, _)) = view.want.filter(|(_, at)| *at == view.cursor) {
            return x;
        }
        let (content, at) = (text.line(line), view.cursor - text.start(line));
        let x = |at: usize| self.layout.x_of((&*content).into(), at as u32, self.endless()).1;
        let inserting = matches!(view.state.mode(), Mode::Insert | Mode::Replace);
        if content[at..].starts_with('\t') && !inserting { x(at + 1) - 1.0 } else { x(at) }
    }

    /// The character of `line` that is in the column where the command started.
    pub(crate) fn same_column(&self, line: usize) -> usize {
        let text = &self.file().text;
        let line = line.min(text.last_line());
        let (content, x, room) = (text.line(line), self.keys.column, self.endless());
        let visual = self.view().state.mode().is_visual();
        // (A selection can go on to the line's end, with the line break.)
        if visual && x >= self.layout.x_of((&*content).into(), content.len() as u32, room).1 {
            return text.end(line);
        }
        text.start(line) + self.layout.byte_at((&*content).into(), 0, x, room) as usize
    }

    /// Room for a whole line in one row.
    fn endless(&self) -> ed_proto::Room {
        self.file().endless()
    }

    // Vimlet.

    /// Give vimlet a key.
    pub(crate) fn feed(&mut self, key: Key) -> Did {
        self.input(key, Binding::Default)
    }

    /// The first key of a command, with the count typed before it.
    fn feed_counted(&mut self, key: Key) -> Did {
        self.give_count();
        let (before, visual) = (self.view().cursor, self.view().state.mode().is_visual());
        let did = self.feed(key.clone());
        // vimlet doesn't say when a motion can't go anywhere. In Vim that ends a macro.
        let moves = matches!(key, Key::Char('h' | 'l' | 'w' | 'W' | 'e' | 'E' | '(' | ')' | '{' | '}' | ' ') | Key::Left | Key::Right | Key::Backspace);
        if moves && did == Did::Done && !visual && self.view().cursor == before {
            return Did::Failed;
        }
        did
    }

    fn feed_g(&mut self, c: char) -> Did {
        self.give_count();
        match self.feed(Key::Char('g')) {
            Did::More => self.feed(Key::Char(c)),
            did => did,
        }
    }

    fn set_operator(&mut self, key: char) {
        let count = self.keys.take_count();
        self.keys.operator = Some((key, count.unwrap_or(1)));
        self.keys.motion_count = 0;
        self.keys.count = count;
    }

    /// Back to normal mode, with the cursor where the selection starts.
    fn end_selection(&mut self) {
        let Some(s) = self.view().selection else { return };
        self.feed(Key::Esc);
        let mut to = s.anchor.0.min(s.cursor.0);
        if s.shape == Shape::Line {
            to = self.file().text.start(self.file().text.line_of(to));
        }
        self.move_to(to);
    }

    /// Whether the selected block goes to the end of each of its lines, as after `$`.
    pub(crate) fn block_to_ends(&self) -> bool {
        if self.keys.repeating {
            return self.keys.changed_to_ends;
        }
        self.in_block() && self.view().want.is_some_and(|(x, at)| x == f32::MAX && at == self.view().cursor)
    }

    fn in_block(&self) -> bool {
        self.view().selection.is_some_and(|s| matches!(s.shape, Shape::Block { .. }))
    }

    /// `X`, `Y`, `S` and the like, which take the lines that the selection is in.
    fn whole_lines_of_selection(&mut self, key: Key) -> Did {
        if self.view().selection.is_some_and(|s| s.shape != Shape::Line) {
            let register = self.keys.register;
            self.feed(Key::Char('V'));
            self.keys.register = register;
        }
        self.keys.take_count();
        self.feed(Key::Char(match key {
            Key::Char('X' | 'D') => 'd',
            Key::Char('Y') => 'y',
            _ => 'c',
        }))
    }

    /// Outside of any brackets, `da(` takes the next ones, as Neovim does.
    fn go_into_brackets(&mut self, name: char) {
        let Some((open, close)) = objects::brackets(name) else { return };
        let view = self.view();
        if view.selection.is_some_and(|s| s.anchor != s.cursor) {
            return;
        }
        let text = &self.file().text;
        let Some(at) = objects::next_brackets(text, view.cursor, open, close) else { return };
        let view = self.view_mut();
        view.cursor = at;
        if let Some(s) = &mut view.selection {
            (s.anchor.0, s.cursor.0) = (at, at);
        }
    }

    /// Whether there are only empty lines from here on, which `ap` needs a paragraph after.
    fn no_paragraph(&self) -> bool {
        let text = &self.file().text;
        let from = text.line_of(self.view().cursor);
        (from..text.lines()).all(|line| text.start(line) == text.end(line))
    }

    /// A motion that goes nowhere, such as `d0` at the line's start, is no failure, and `c`
    /// inserts then. (For vimlet it is one.)
    pub(crate) fn go_nowhere(&mut self, did: Did, version: u64) -> Did {
        if !std::mem::take(&mut self.keys.nowhere) || did == Did::More || self.file().version != version {
            return did;
        }
        if self.view().state.mode() == Mode::Normal && self.keys.operator_of.is_none() && matches!(self.keys.operator, Some(('c', _))) {
            return self.feed(Key::Char('i'));
        }
        Did::Done
    }

    fn on_empty_line(&self) -> bool {
        self.file().text.line(self.pos().line as usize).is_empty()
    }

    /// `J` and `gJ`. (vimlet's leaves a selected line alone, where Vim joins the next one to it.)
    fn join(&mut self, id: u64) -> Did {
        let mut count = self.keys.take_count().unwrap_or(1);
        if let Some(s) = self.view().selection {
            let text = &self.file().text;
            count = text.line_of(s.anchor.0).abs_diff(text.line_of(s.cursor.0)) + 1;
            self.end_selection();
        }
        self.view_mut().state.set_count(count);
        self.host_edit(id)
    }

    /// `l` in visual mode: it can go to the line's end, after the last character.
    fn right_in_selection(&mut self) -> Did {
        let count = self.keys.take_count().unwrap_or(1);
        let text = &self.file().text;
        let from = self.view().cursor;
        let end = text.end(text.line_of(from));
        if from >= end {
            return Did::Failed;
        }
        let mut to = from;
        for _ in 0..count {
            to = vimlet::TextSource::next_grapheme(text, to).min(end);
        }
        // (vimlet itself would stay on a character. It is told, so that it forgets the column
        // that `j` keeps to.)
        self.move_to(to);
        let view = self.view_mut();
        view.cursor = to;
        if let Some(selection) = &mut view.selection {
            selection.cursor.0 = to;
        }
        Did::Done
    }

    fn give_count(&mut self) {
        let count = self.keys.take_count().unwrap_or(0);
        self.view_mut().state.set_count(count);
    }

    /// `key` is one of the core's own motions or text objects.
    pub(crate) fn target(&mut self, key: Key, target: Target) -> Did {
        self.input(key, Binding::Command(Command::new(Action::Target(target.request()), 0)))
    }

    fn jump_target(&mut self, target: Target) -> Did {
        self.keys.jump = Some(self.place());
        self.command(Action::Target(target.request()))
    }

    /// Have vimlet do a command that has no key of its own.
    pub(crate) fn command(&mut self, action: Action) -> Did {
        let count = self.keys.take_count().unwrap_or(0);
        self.view_mut().state.set_count(count);
        self.input(Key::Char(' '), Binding::Command(Command::new(action, 0)))
    }

    /// Select what was selected last (`gv`).
    fn select_again(&mut self) -> Did {
        let Some(last) = self.file().selected else { return Did::Failed };
        if self.view().state.mode().is_visual() {
            self.feed(Key::Esc);
        }
        let text = &self.file().text;
        let (anchor, cursor) = (text.at(last.anchor), text.at(last.cursor));
        let view = self.view_mut();
        view.cursor = cursor;
        // (vimlet starts a selection where there is one already.)
        view.selection = Some(vimlet::Selection { anchor: vimlet::ByteOffset(anchor), cursor: vimlet::ByteOffset(cursor), shape: last.shape });
        self.command(Action::Visual(last.shape))
    }

    /// What was changed or put somewhere leaves the cursor between two characters, and after the
    /// place where the insertion began.
    pub(crate) fn settle_view(&mut self) {
        let view = self.views.get_mut(&self.active).expect("the active split");
        let file = self.files.iter().find(|f| f.id == view.file).expect("a split's file is open");
        view.settle(&file.text);
        self.keys.insert_start = self.keys.insert_start.min(view.cursor);
    }

    fn input(&mut self, key: Key, binding: Binding) -> Did {
        self.settle_view();
        // (If this key ends the selection, an edit that it makes moves this along.)
        if let Some(s) = self.view().selection {
            let text = &self.file().text;
            let selected = Selected { anchor: text.pos(s.anchor.0), cursor: text.pos(s.cursor.0), shape: s.shape };
            self.file_mut().selected = Some(selected);
        }
        self.keys.failed = false;
        self.keys.pasting = false;
        self.keys.lines = None;
        self.keys.selected = self.view().selection.is_some();
        // (For a yank, which is no edit.)
        self.keys.text_length = self.file().text.len();
        self.keys.taken_from = Some(self.view().selection.map_or(self.view().cursor, |s| s.anchor.0.min(s.cursor.0)));
        self.keys.nothing = false;
        (self.keys.nowhere, self.keys.object_start, self.keys.select_to) = (false, None, None);
        let written = self.registers_before();
        let step = {
            let input = Input { key: ops::key(key.clone()), origin: InputOrigin::Injected, binding };
            self.with_vimlet(|session, state, view| session.handle(state, input, view))
        };
        let did = self.carry_out(step, key == Key::Esc);
        self.take_registers(written);
        if did == Did::Failed {
            self.with_vimlet(|session, state, _| session.lifecycle(state, Lifecycle::CancelPending));
        }
        did
    }

    /// Do what vimlet asks until it asks for nothing more.
    pub(crate) fn carry_out(&mut self, mut step: Step, mut acted: bool) -> Did {
        loop {
            step = match step {
                Step::HostOperation(op) => {
                    acted = true;
                    match self.perform(&op) {
                        Some(result) => self.with_vimlet(|session, state, view| session.resume(state, result, view)),
                        None => {
                            self.keys.waiting = Some(op);
                            return Did::More;
                        }
                    }
                }
                Step::AwaitingInput => return Did::More,
                Step::Consumed if self.view().state.has_pending_input() => return Did::More,
                Step::Consumed => return Did::when(acted && !self.keys.failed),
                // (Macros aren't vimlet's here, so there is none for it to replay.)
                Step::Unhandled | Step::Error(_) | Step::Replay(_) => return Did::Failed,
            };
        }
    }

    pub(crate) fn with_vimlet<T>(&mut self, f: impl FnOnce(&mut vimlet::Session, &mut vimlet::EditingState, vimlet::DocumentView) -> T) -> T {
        let view = self.views.get_mut(&self.active).expect("the active split");
        let file = self.files.iter().find(|f| f.id == view.file).expect("a split's file is open");
        let geometry = vimlet::TerminalGeometry { tabstop: file.indent.tab() };
        let document = ops::document(file, view.cursor, view.selection, &geometry);
        f(&mut self.session, &mut view.state, document)
    }

    /// Paste `text` at the cursor, or over the selection.
    fn paste(&mut self, text: &str) -> Did {
        let register = vimlet::Register::from_text(text.replace("\r\n", "\n"), vimlet::Shape::Character);
        self.keys.register = None;
        self.session.registers_mut().set('"', register);
        self.input(Key::Char('P'), Binding::Command(Command::new(Action::Paste { before: true }, 0)))
    }
}

/// `Ctrl-Up` and `Ctrl-Down`, which make another cursor: whether it is above.
fn above_or_below(key: &Key) -> Option<bool> {
    let Key::Named(name) = key else { return None };
    match name.as_str() {
        "C-up" => Some(true),
        "C-down" => Some(false),
        _ => None,
    }
}

/// For a request that vimlet leaves to the core.
impl Target {
    pub fn request(self) -> TargetRequest {
        TargetRequest::Syntax { id: self as u64 }
    }
}

impl Core {
    /// A key in insert or replace mode.
    fn insert_key(&mut self, key: Key) -> Did {
        let replacing = self.view().state.mode() == Mode::Replace;
        match key {
            Key::Esc | Key::Ctrl('c') => self.feed(Key::Esc),
            Key::Tab if self.file().indent.expandtab => {
                let (text, cursor, indent) = (&self.file().text, self.view().cursor, self.file().indent);
                let start = text.start(text.line_of(cursor));
                let x = self.layout.x_of((&*text.slice(start..cursor)).into(), (cursor - start) as u32, self.endless()).1 as usize;
                self.feed(Key::Text(" ".repeat(indent.tab() - x % indent.tab())))
            }
            Key::Up | Key::Down => self.insert_line_away(key),
            Key::Char(c) if self.pairs() => self.type_with_pairs(c),
            Key::Backspace | Key::Ctrl('h') if self.pairs() && self.between(false).is_some() => self.unpair(),
            Key::Enter if !replacing => self.new_line(),
            Key::Ctrl('w') if !replacing => self.host_edit(ops::DELETE_WORD),
            Key::Ctrl('u') if !replacing => self.host_edit(ops::DELETE_LINE),
            // (Whoever has a completion menu takes them.)
            Key::Ctrl('n' | 'p' | ' ' | '@') => Did::Done,
            Key::Text(text) => self.feed(Key::Text(text.replace("\r\n", "\n"))),
            Key::Snippet(snippet) => self.insert_snippet(&snippet),
            _ => {
                self.feed(key);
                Did::Done
            }
        }
    }

    /// `Up` and `Down` in insert mode: they can go to a line's end.
    fn insert_line_away(&mut self, key: Key) -> Did {
        let text = &self.file().text;
        let line = self.pos().line as usize;
        let closed = &self.view().closed;
        let to = if key == Key::Up { closed.before(line) } else { closed.after(line, text.last_line()) };
        let Some(to) = to else { return Did::Done };
        let x = self.column();
        let at = self.insert_column(to, x);
        self.feed(key);
        self.keys.insert_start = at;
        let view = self.view_mut();
        (view.cursor, view.want) = (at, Some((x, at)));
        Did::Done
    }

    /// Column `x` of `line`, or its end.
    pub(crate) fn insert_column(&self, line: usize, x: f32) -> usize {
        let (text, room) = (&self.file().text, self.endless());
        let content = text.line(line);
        let end = self.layout.x_of((&*content).into(), content.len() as u32, room).1;
        text.start(line) + if x >= end { content.len() } else { self.layout.byte_at((&*content).into(), 0, x, room) as usize }
    }

    /// Have vimlet ask for an edit that is the core's own, which `.` then repeats.
    pub(crate) fn host_edit(&mut self, id: u64) -> Did {
        self.input(Key::Char(' '), Binding::Host(vimlet::HostCommand { id, repeatable: true }))
    }
}
