//! Macros and plugins. The core knows no Lua: whoever runs it is a `Scripts`, and what a script
//! does to the text comes back here. Everything in here is about the active split's file.
//!
//! A macro does what its commands do, up to the first that can't be done. A plugin stays in its
//! file: it can't write or open one, and an error undoes all that it did.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use ed_proto::{notation, Covered, FileId, Key, Lines, Pos, Shape, Step, Stopped, ViewId};
use vimlet::Mode;

use crate::keys::Did;
use crate::ops::last_line;
use crate::registers::Name;
use crate::search::{compile, Case};
use crate::view::{self, View};
use crate::{alike, Core, Out};

/// Keys that a plugin has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound {
    pub what: Kind,
    /// Vim's letters: `n`, `i`, `v`. (An operator is for `n` and `v`.)
    pub modes: String,
    /// For a text object: `i` or `a`, and another one.
    pub keys: Vec<Key>,
    /// Never used for another one later, as `.` can mean it.
    pub id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Operator,
    Function,
    Object,
}

/// Something of a plugin's to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// `:Name args`. The lines are from 0, the last one with them.
    Command { name: String, lines: Option<(usize, usize)>, bang: bool, text: String },
    /// On what a motion or a selection covers.
    Operator { id: u64, on: Covered },
    Function { id: u64, count: Option<usize> },
    /// It gives the range, and changes nothing.
    Object { id: u64, count: usize },
    /// `before_save`
    Save { id: u64 },
    /// `:lua code`
    Code(String),
    /// A program that a plugin ran has ended.
    Ended { id: u64 },
}

/// Who keeps macros and runs them, and plugins. None of these is called while another command of
/// vimlet's is under way, but for `Call::Object`.
pub trait Scripts {
    /// Keep a macro. One with no steps is as if there were none.
    fn record(&self, name: char, steps: Vec<Step>) -> Result<(), String>;

    fn has_macro(&self, name: &str) -> bool;

    /// Write, open or read a file (`Out::Write`, `Open` or `Read`) before a macro goes on: what
    /// follows is for that file. Whether that could be done; why not was said. (Whoever has no
    /// files leaves it for `Core::take`.)
    fn do_now(&self, core: &mut Core, what: Out) -> bool {
        core.out.push(what);
        true
    }

    /// Play a macro up to `times` times, and say how often that was. It is less when the macro
    /// ended with playing another one (`Core::plays_next`), which has to come first.
    fn play(&self, core: &mut Core, name: &str, times: usize) -> Result<usize, Stopped>;

    /// Whether there is a plugin's command of this name.
    fn command(&self, _name: &str) -> Option<Lines> {
        None
    }

    /// What a snippet's variable is that has nothing to do with the text: the date, for one.
    fn variable(&self, _core: &Core, _file: FileId, _name: &str) -> Option<String> {
        None
    }

    fn run(&self, _core: &mut Core, _call: &Call) -> Result<Option<Range<Pos>>, Stopped> {
        Err(Stopped::wrong("There are no plugins here"))
    }
}

/// Without Lua, macros are only known as long as the core is.
#[derive(Default)]
pub struct Kept(RefCell<BTreeMap<char, Rc<[Step]>>>);

impl Scripts for Kept {
    fn record(&self, name: char, steps: Vec<Step>) -> Result<(), String> {
        self.0.borrow_mut().insert(name, steps.into());
        Ok(())
    }

    fn has_macro(&self, name: &str) -> bool {
        self.steps(name).is_some()
    }

    fn play(&self, core: &mut Core, name: &str, times: usize) -> Result<usize, Stopped> {
        let steps = self.steps(name).unwrap_or_default();
        for time in 1..=times {
            steps.iter().try_for_each(|step| core.do_step(step))?;
            if core.plays_next() {
                return Ok(time);
            }
        }
        Ok(times)
    }
}

impl Kept {
    fn steps(&self, name: &str) -> Option<Rc<[Step]>> {
        let mut name = name.chars();
        self.0.borrow().get(&name.next().filter(|_| name.next().is_none())?).filter(|s| !s.is_empty()).cloned()
    }
}

/// Macros and plugins that play each other.
const DEPTH: usize = 50;
/// One that plays itself at its end would never end, if nothing in it fails.
const MOST_TIMES: usize = 1_000_000;
/// The split that `before_save` is in: no split shows it. The other one is where an insertion
/// started, meanwhile.
const HIDDEN: ViewId = ViewId(u32::MAX);
const START: ViewId = ViewId(u32::MAX - 1);

impl Core {
    /// Whoever runs macros and plugins.
    pub fn set_scripts(&mut self, scripts: Rc<dyn Scripts>) {
        self.scripts = scripts;
    }

    /// The keys that plugins have.
    pub fn bind(&mut self, bound: Vec<Bound>) {
        self.bound = bound;
    }

    // Playing macros.

    /// Whether the last command was to play a macro, which hasn't begun yet: a macro that plays
    /// itself at its end isn't in itself then.
    pub fn plays_next(&self) -> bool {
        self.keys.plays.is_some()
    }

    /// Play the macro that is next, and those that it ends with.
    pub fn play_next(&mut self) -> Result<(), Stopped> {
        let mut left: Vec<(String, usize)> = Vec::new();
        if self.keys.plays.is_none() {
            return Ok(());
        }
        if self.keys.depth >= DEPTH {
            self.keys.plays = None;
            return Err(Stopped::wrong("The macro was stopped: it plays itself without an end"));
        }
        self.keys.depth += 1;
        let scripts = self.scripts.clone();
        let result = loop {
            left.extend(self.keys.plays.take());
            let Some((name, times)) = left.last().cloned() else { break Ok(()) };
            match scripts.play(self, &name, times) {
                Err(stopped) => break Err(stopped),
                Ok(done) => {
                    self.keys.played += done.max(1);
                    let last = left.last_mut().expect("it was there");
                    last.1 = last.1.saturating_sub(done.max(1));
                    if last.1 == 0 {
                        left.pop();
                    }
                }
            }
            if self.keys.played > MOST_TIMES {
                break Err(Stopped::wrong("The macro was stopped: it was played a million times"));
            }
        };
        self.keys.plays = None;
        self.keys.depth -= 1;
        result
    }

    /// Say why it stopped.
    pub(crate) fn report(&mut self, result: Result<(), Stopped>) -> bool {
        match result {
            Ok(()) => return true,
            Err(Stopped { text, expected: true }) => self.say(text),
            Err(Stopped { text, .. }) => self.complain(text),
        }
        false
    }

    /// Before a script does something: what the last command left to do.
    pub fn settle(&mut self) -> Result<(), Stopped> {
        if self.keys.reading {
            return Err(Stopped::wrong("A text object can only read the text"));
        }
        self.play_next()?;
        if self.confirm.is_some() {
            self.press(Key::Esc);
        }
        Ok(())
    }

    /// Something for a file, which can't be done in here.
    pub(crate) fn ask_for(&mut self, what: Out) {
        self.for_files = true;
        self.out.push(what);
    }

    /// `Scripts::do_now` did it, and has more to tell.
    pub fn did(&mut self, number: u64) {
        self.out.push(Out::Did(number));
    }

    /// Have the files written and opened that were asked for, while keys are played. Whether
    /// that went well.
    fn files_now(&mut self) -> bool {
        if !std::mem::take(&mut self.for_files) {
            return true;
        }
        let is = |out: &Out| matches!(out, Out::Write { .. } | Out::Open { .. } | Out::Read { .. });
        let first = self.out.iter().position(is).unwrap_or(self.out.len());
        let asked = self.out.split_off(first);
        let scripts = self.scripts.clone();
        let mut went = true;
        for out in asked {
            if is(&out) {
                went &= scripts.do_now(self, out);
            } else {
                self.out.push(out);
            }
        }
        went
    }

    // What `ed` does.

    pub fn do_step(&mut self, step: &Step) -> Result<(), Stopped> {
        match step {
            Step::Normal { keys, text } => self.do_normal(keys, text.as_deref()),
            Step::Search(pattern) => self.do_search(pattern),
            Step::Cmd(text) => self.do_cmd(text),
            Step::Keys(keys) => self.do_keys(keys),
            Step::Paste(text) => self.do_paste(text),
            Step::Snippet(text) => self.do_snippet(text),
        }
    }

    /// A whole command, and the text that it inserts. What it leaves open is ended.
    pub fn do_normal(&mut self, keys: &str, text: Option<&str>) -> Result<(), Stopped> {
        self.settle()?;
        let mut result = self.type_keys(&ed_proto::keys(keys));
        if let (Ok(()), Some(text)) = (&result, text) {
            if self.is_inserting() {
                self.keys.literal = true;
                result = self.type_keys(&text.chars().map(Key::typing).collect::<Vec<_>>());
                self.keys.literal = false;
            } else {
                result = Err(Stopped::wrong(format!("{keys} inserts nothing, so it takes no text")));
            }
        }
        self.end_open();
        result
    }

    /// Exactly these keys.
    pub fn do_keys(&mut self, keys: &str) -> Result<(), Stopped> {
        self.settle()?;
        self.type_keys(&ed_proto::keys(keys))
    }

    pub fn do_paste(&mut self, text: &str) -> Result<(), Stopped> {
        self.settle()?;
        self.type_keys(&[Key::Text(text.to_owned())])
    }

    /// A snippet, which goes on until its last place, or the insertion's end. A plugin's goes in
    /// once that has ended, where the cursor is then.
    pub fn do_snippet(&mut self, snippet: &str) -> Result<(), Stopped> {
        self.settle()?;
        if !self.is_inserting() && self.keys.may_snippet {
            self.keys.snippet = Some(snippet.to_owned());
            return Ok(());
        }
        if !self.is_inserting() {
            return Err(Stopped::wrong("A snippet can only be put in while inserting"));
        }
        self.type_keys(&[Key::Snippet(snippet.to_owned())])
    }

    /// `/pattern`
    pub fn do_search(&mut self, pattern: &str) -> Result<(), Stopped> {
        self.settle()?;
        let said = self.out.len();
        let went = self.press(Key::Char('/')) && self.press(Key::Text(pattern.to_owned())) && self.press(Key::Enter);
        if went { Ok(()) } else { Err(self.stopped(said, format!("There is no {pattern}"))) }
    }

    /// `:text`
    pub fn do_cmd(&mut self, text: &str) -> Result<(), Stopped> {
        self.settle()?;
        let said = self.out.len();
        if self.is_inserting() {
            self.press(Key::Esc);
        }
        match self.execute(text) {
            Ok(()) => {
                self.finish(Did::Done);
                if self.files_now() { Ok(()) } else { Err(self.stopped(said, text.to_owned())) }
            }
            Err(error) => {
                self.finish(Did::Failed);
                self.complain(error);
                Err(self.stopped(said, text.to_owned()))
            }
        }
    }

    pub(crate) fn is_inserting(&self) -> bool {
        matches!(self.view().state.mode(), Mode::Insert | Mode::Replace)
    }

    /// Play keys, up to the first that couldn't be done.
    pub(crate) fn type_keys(&mut self, keys: &[Key]) -> Result<(), Stopped> {
        for key in keys {
            self.play_next()?;
            let said = self.out.len();
            if !self.press(key.clone()) || !self.files_now() {
                return Err(self.stopped(said, format!("{} couldn't be done", notation(keys))));
            }
        }
        Ok(())
    }

    /// Why something couldn't be done: what was said since `said`, or `what`.
    fn stopped(&mut self, said: usize, what: String) -> Stopped {
        let mut why = None;
        let since = self.out.split_off(said.min(self.out.len()));
        for out in since {
            match out {
                Out::Message { error: true, text } => why = Some(text),
                out => self.out.push(out),
            }
        }
        Stopped { text: why.unwrap_or(what), expected: true }
    }

    /// End what keys left open.
    pub(crate) fn end_open(&mut self) {
        self.flush_bound();
        for _ in 0..3 {
            if self.line.is_some() || self.confirm.is_some() || self.is_pending() || self.view().state.owns_escape() {
                self.press(Key::Esc);
            }
        }
        self.end_pending();
    }

    /// The active split's file.
    pub fn here(&self) -> FileId {
        self.view().file
    }

    /// The text of `range`, or all of it.
    pub fn text_in(&self, range: Option<Range<Pos>>) -> String {
        let text = &self.file().text;
        match range {
            None => text.to_text(),
            Some(range) => {
                let (from, to) = (text.at(range.start), text.at(range.end));
                text.slice(from..to.max(from)).into_owned()
            }
        }
    }

    /// Put `new` for `range`. The cursor stays in its line and column, if those are still there.
    pub fn put(&mut self, range: Range<Pos>, new: &str) {
        let text = &self.file().text;
        let (from, to) = (text.at(range.start), text.at(range.end));
        let to = to.max(from);
        let new = new.replace("\r\n", "\n");
        let old = text.slice(from..to);
        if old == new {
            return;
        }
        // (Only what is different, line by line where there are as many, so that marks stay.)
        let mut changes = Vec::new();
        let mut one = |at: usize, old: &str, new: &str| {
            if old != new {
                let head = alike(old.chars(), new.chars());
                let tail = alike(old[head..].chars().rev(), new[head..].chars().rev());
                changes.push((at + head..at + old.len() - tail, new[head..new.len() - tail].to_owned()));
            }
        };
        if old.matches('\n').count() == new.matches('\n').count() {
            let mut at = from;
            for (old, new) in old.split('\n').zip(new.split('\n')) {
                one(at, old, new);
                at += old.len() + 1;
            }
        } else {
            one(from, &old, &new);
        }
        let cursor = self.view().cursor;
        let inside = changes.iter().any(|(r, _)| r.start < cursor && cursor < r.end);
        let pos = self.pos();
        let id = self.here();
        self.change(id, changes);
        if inside {
            let at = self.file().text.at(pos);
            self.view_mut().cursor = at;
        }
    }

    pub fn place_cursor(&mut self, pos: Pos) {
        let at = self.file().text.at(pos);
        let view = self.view_mut();
        (view.cursor, view.want) = (at, None);
        if let Some(selection) = &mut view.selection {
            selection.cursor.0 = at;
        }
    }

    /// What is selected.
    pub fn selected_range(&self) -> Option<Covered> {
        let (view, text) = (self.view(), &self.file().text);
        let selection = view.selection?;
        let (a, b) = (selection.anchor.0.min(view.cursor), selection.anchor.0.max(view.cursor));
        let (from, to, shape) = match selection.shape {
            vimlet::Shape::Line => (text.start(text.line_of(a)), text.start(text.line_of(b) + 1), Shape::Lines),
            vimlet::Shape::Character => (a, vimlet::TextSource::next_grapheme(text, b).min(text.len()), Shape::Chars),
            vimlet::Shape::Block { .. } => (a, vimlet::TextSource::next_grapheme(text, b).min(text.len()), Shape::Block),
        };
        Some(Covered { from: text.pos(from), to: text.pos(to), last: last_line(text, from, to, shape), shape })
    }

    /// Select `range`; one with nothing in it is a place for the cursor.
    pub fn select_range(&mut self, range: Range<Pos>) {
        self.end_open();
        let text = &self.file().text;
        let (from, to) = (text.at(range.start), text.at(range.end));
        self.view_mut().cursor = from;
        if to > from {
            let last = vimlet::TextSource::prev_grapheme(&self.file().text, to).max(from);
            self.press(Key::Char('v'));
            let view = self.view_mut();
            (view.cursor, view.want) = (last, None);
            if let Some(selection) = &mut view.selection {
                selection.cursor.0 = last;
            }
        }
    }

    /// The first match of `pattern` (a Rust regular expression) at `from` or after it.
    pub fn find_from(&mut self, pattern: &str, from: Pos) -> Result<Option<Range<Pos>>, String> {
        if self.found.as_ref().is_none_or(|(source, _)| source != pattern) {
            let new = compile(pattern, self.style, Case { ignore: false, smart: false })?;
            self.found = Some((pattern.to_owned(), new));
        }
        let (text, from) = (&self.file().text, self.file().text.at(from));
        let (_, pattern) = self.found.as_ref().expect("it was just made");
        let line = text.line_of(from);
        let found = pattern.matches(text, line..text.lines()).find(|m| m.start >= from);
        Ok(found.map(|m| text.pos(m.start)..text.pos(m.end)))
    }

    /// Text that ends with a line break is whole lines.
    pub fn set_register(&mut self, name: char, text: &str) -> Result<(), String> {
        let name = Name::new(name).ok_or_else(|| format!("There is no register \"{name}"))?;
        let shape = if text.ends_with('\n') { vimlet::Shape::Line } else { vimlet::Shape::Character };
        self.registers.set(name, vimlet::Register::from_text(text, shape));
        Ok(())
    }

    pub fn tell(&mut self, error: bool, text: &str) {
        if error { self.complain(text) } else { self.say(text) }
    }

    // Plugins.

    /// Refuse what a plugin mustn't do.
    pub(crate) fn may(&mut self, what: &str) -> bool {
        if self.keys.confined {
            self.complain(format!("A plugin can't {what}"));
        }
        !self.keys.confined
    }

    /// Run something of a plugin's: one step to undo, and none if it goes wrong.
    pub(crate) fn run_script(&mut self, call: &Call) -> Result<Option<Range<Pos>>, Stopped> {
        if self.keys.depth >= DEPTH {
            return Err(Stopped::wrong("The plugin was stopped: it runs itself without an end"));
        }
        let inserting = self.is_inserting();
        if inserting && (self.keys.in_block || self.view().state.mode() == Mode::Replace) {
            return Err(Stopped::wrong("Plugins can't run while several lines are typed into, or replaced"));
        }
        if inserting {
            // (What was typed until now is a step of its own.)
            self.break_insertion();
        }
        let (file, active) = (self.here(), self.active);
        let scripts = self.scripts.clone();
        // What a plugin does is no command that `.` repeats or `n` goes on with.
        let mut own = self.keys.for_plugin(false);
        own.may_snippet = matches!(call, Call::Function { .. } | Call::Command { .. } | Call::Code(_));
        let keys = std::mem::replace(&mut self.keys, own);
        let session = std::mem::take(&mut self.session);
        let state = inserting.then(|| std::mem::replace(&mut self.view_mut().state, view::normal()));
        let search = (self.search.clone(), self.asked_for.clone(), self.unlit, self.lines.clone());
        let registers = self.registers.kept();
        let before = (self.view().cursor, self.view().selection, self.file().places());
        let mark = self.file_mut().history.mark();

        let mut result = scripts.run(self, call).and_then(|range| self.settle().map(|()| range));

        debug_assert_eq!((self.here(), self.active), (file, active));
        if inserting || !self.view().state.mode().is_visual() {
            self.end_open();
        }
        // (`Typing::failed` and the like were its own.)
        let snippet = std::mem::replace(&mut self.keys, keys).snippet;
        self.keys.snippet = snippet.filter(|_| result.is_ok());
        self.session = session;
        (self.search, self.asked_for, self.unlit, self.lines) = search;
        if let Err(stopped) = &mut result {
            stopped.expected = false;
            let edits = self.file_mut().roll_back(mark);
            self.edited(file, edits);
            self.registers.restore(registers);
            self.file_mut().set_places(before.2);
            if !self.view().state.mode().is_visual() || before.1.is_some() {
                let view = self.view_mut();
                (view.cursor, view.selection, view.want) = (before.0, before.1, None);
            }
        } else {
            self.file_mut().history.keep(mark);
        }
        if let Some(state) = state {
            let view = self.view_mut();
            (view.state, view.selection) = (state, None);
            self.keys.insert_start = self.view().cursor;
        } else if self.view().selection.is_none() {
            let on = self.on_character(self.view().cursor);
            self.view_mut().cursor = on;
        }
        result
    }

    /// What a plugin's text object is, from the cursor. (vimlet waits for that.)
    pub(crate) fn ask_for_object(&mut self, id: u64, count: usize) -> Result<Option<Range<Pos>>, String> {
        let own = self.keys.for_plugin(true);
        let keys = std::mem::replace(&mut self.keys, own);
        let scripts = self.scripts.clone();
        let result = scripts.run(self, &Call::Object { id, count });
        self.keys = keys;
        result.map_err(|stopped| stopped.text)
    }

    /// Whether what runs may only read the text.
    pub fn is_reading(&self) -> bool {
        self.keys.reading
    }

    pub fn run_before_save(&mut self, file: FileId, calls: &[u64]) -> Vec<Stopped> {
        self.run_aside(file, &calls.iter().map(|id| Call::Save { id: *id }).collect::<Vec<_>>())
    }

    /// Run functions of plugins on `file`, whatever goes on in the splits that show it. Each
    /// is a step to undo, and one that goes wrong doesn't keep the rest from running.
    pub fn run_aside(&mut self, file: FileId, calls: &[Call]) -> Vec<Stopped> {
        let Some(of) = self.get(file) else { return Vec::new() };
        if calls.is_empty() {
            return Vec::new();
        }
        let shown = self.view().file == file;
        let inserting = shown && self.is_inserting();
        if inserting && (self.keys.in_block || self.view().state.mode() == Mode::Replace) {
            return vec![Stopped::wrong("Plugins didn't run: several lines are typed into, or replaced")];
        }
        let mut hidden = View::new(file, self.options.look);
        hidden.cursor = if shown { self.view().cursor } else { of.text.at(of.cursor) };
        let mut start = View::new(file, self.options.look);
        start.cursor = self.keys.insert_start.min(of.text.len());
        self.views.extend([(HIDDEN, hidden), (START, start)]);
        let active = std::mem::replace(&mut self.active, HIDDEN);
        let mut wrong = Vec::new();
        for call in calls {
            self.file_mut().history.close();
            wrong.extend(self.run_script(call).err());
        }
        let file = self.file_mut();
        file.history.close();
        // (This is the text that is written.)
        if file.writing.is_some() {
            file.writing = Some(file.history.state());
        }
        self.active = active;
        self.views.remove(&HIDDEN);
        let start = self.views.remove(&START).map_or(0, |v| v.cursor);
        if inserting {
            self.keys.insert_start = start.min(self.view().cursor);
        } else if shown && self.view().selection.is_none() {
            let at = self.on_character(self.view().cursor);
            self.view_mut().cursor = at;
        }
        wrong
    }
}
