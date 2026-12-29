//! Several cursors. Each has a command, a selection and registers of its own. A key that is for
//! all of them is done at one after the other, each being the split's cursor in its turn; the
//! split's own, the main one, is the last. Commands that can't be done so end it.

use std::collections::BTreeMap;
use std::ops::Range;

use ed_proto::{Edit, Key, Pos, ViewId};
use vimlet::{Action, BindingContext, ByteOffset, EditingState, Mode, Register, Selection, Shape};

use crate::keys::Typing;
use crate::registers::{Name, Own};
use crate::search::{self, Case, Pattern};
use crate::text::Text;
use crate::{view, Core, Out};

pub(crate) struct Cursors {
    pub view: ViewId,
    /// All but the main one.
    pub others: Vec<One>,
    /// What `Ctrl-n` looks for, as long as that is selected.
    pattern: Option<Pattern>,
    /// A key is being done at each: where the main one was, which undo goes back to.
    pub from: Option<Pos>,
    /// What each register is for one cursor again: all of theirs.
    joined: BTreeMap<Name, Register>,
}

pub(crate) struct One {
    pub cursor: usize,
    pub selection: Option<Selection>,
    state: EditingState,
    want: Option<(f32, usize)>,
    keys: Typing,
    registers: Own,
    /// Another cursor has deleted the text that it was in.
    gone: bool,
}

/// First keys of commands that are done at each cursor.
const NORMAL: &str = "0123456789\"hjklwWbBeE^$fFtT;,%{}+-_ dcyDCxXsSYiaIAoOpPr~vVJ.g";
const VISUAL: &str = "0123456789\"hjklwWbBeE^$fFtT;,%{}+-_ dcyDCxXsSYpPr~uUovVg";
/// The same after `g`.
const NORMAL_G: &str = "eEjkuU~Js";
const VISUAL_G: &str = "eEjkuU~s";

/// Move a place along with an edit.
pub(crate) fn shift(at: &mut usize, edit: &Edit) {
    let (removed, inserted) = (edit.removed.len(), edit.inserted.len());
    if *at >= edit.at + removed && *at > edit.at {
        *at = *at - removed + inserted;
    } else if *at > edit.at {
        *at = edit.at;
    }
}

impl One {
    /// What another cursor did (`running`), or something else.
    pub fn edited(&mut self, edit: &Edit, running: bool) {
        let to = edit.at + edit.removed.len();
        let inside = match self.state.mode() {
            Mode::Insert => edit.at < self.cursor && self.cursor < to,
            Mode::Normal => edit.at <= self.cursor && self.cursor < to,
            _ => false,
        };
        self.gone |= running && inside;
        let was = self.cursor;
        shift(&mut self.cursor, edit);
        shift(&mut self.keys.insert_start, edit);
        self.keys.edited(edit);
        if let Some(selection) = &mut self.selection {
            shift(&mut selection.anchor.0, edit);
            shift(&mut selection.cursor.0, edit);
        }
        self.want.iter_mut().filter(|(_, at)| *at == was).for_each(|(_, at)| *at = self.cursor);
    }

    /// As `View::settle`.
    pub fn settle(&mut self, text: &Text) {
        let inserting = matches!(self.state.mode(), Mode::Insert | Mode::Replace);
        self.cursor = text.between_characters(self.cursor, inserting);
        if let Some(selection) = &mut self.selection {
            for at in [&mut selection.anchor.0, &mut selection.cursor.0] {
                *at = text.between_characters(*at, false);
            }
        }
    }

    fn start(&self) -> usize {
        self.selection.map_or(self.cursor, |s| s.anchor.0.min(s.cursor.0))
    }

    fn end(&self) -> usize {
        self.selection.map_or(self.cursor, |s| s.anchor.0.max(s.cursor.0))
    }
}

impl Core {
    /// Back to one cursor, the main one.
    pub(crate) fn one_cursor(&mut self) {
        if let Some(cursors) = self.cursors.take() {
            self.registers.together(cursors.joined);
        }
    }

    /// Have the main cursor and another one change places.
    pub(crate) fn swap_cursor(&mut self, with: usize) {
        let Some(one) = self.cursors.as_mut().and_then(|c| c.others.get_mut(with)) else { return };
        let view = self.views.get_mut(&self.active).expect("the active split");
        std::mem::swap(&mut view.cursor, &mut one.cursor);
        std::mem::swap(&mut view.selection, &mut one.selection);
        std::mem::swap(&mut view.state, &mut one.state);
        std::mem::swap(&mut view.want, &mut one.want);
        std::mem::swap(&mut self.keys, &mut one.keys);
        self.keys.keep_shared(&mut one.keys);
        self.registers.swap(&mut one.registers);
    }

    pub(crate) fn others(&self) -> &[One] {
        self.cursors.as_ref().map_or(&[], |c| &c.others)
    }

    /// Where the main cursor's selection starts, or it is.
    fn start(&self) -> usize {
        self.view().selection.map_or(self.view().cursor, |s| s.anchor.0.min(s.cursor.0))
    }

    fn end(&self) -> usize {
        self.view().selection.map_or(self.view().cursor, |s| s.anchor.0.max(s.cursor.0))
    }

    /// Whether an operator waits for a motion's first key.
    fn awaits_motion(&self) -> bool {
        self.keys.at_rest() && self.view().state.binding_context() == BindingContext::OperatorPending && self.view().state.target_prefix().is_none()
    }

    /// `key`, if it has to do with several cursors. `None`: it is only the main one's, as ever.
    pub(crate) fn cursors_key(&mut self, key: &Key) -> Option<bool> {
        if self.is_inserting() {
            return self.cursors.is_some().then(|| self.at_each(key, false));
        }
        let first = self.begins_command();
        if first && *key == Key::Ctrl('n') {
            self.end_pending_at_all();
            return Some(self.add_match());
        }
        self.cursors.as_ref()?;
        let visual = self.view().state.mode().is_visual();
        let of = |list: &str| matches!(key, Key::Char(c) if list.contains(*c));
        if self.keys.after_g() {
            if of(if visual { VISUAL_G } else { NORMAL_G }) {
                return Some(self.at_each(key, false));
            }
            self.one_cursor();
            return None;
        }
        // (`s` jumps to one place.)
        let leaps = self.leaps(key) && (first || self.awaits_motion());
        if self.keys.leap.is_some() || leaps {
            self.one_cursor();
            return None;
        }
        if !first || (*key == Key::Esc && self.is_pending()) {
            if of("/?nN*#") && self.awaits_motion() {
                self.one_cursor();
                return None;
            }
            return Some(self.at_each(key, false));
        }
        match key {
            Key::Char('n' | 'N') => {
                self.end_pending_at_all();
                self.next_cursor(*key == Key::Char('N'));
                Some(true)
            }
            Key::Char('q' | 'Q') => {
                self.end_pending_at_all();
                Some(self.leave_out(*key == Key::Char('q')))
            }
            // (After `v` they are for text objects, as ever.)
            Key::Char('i' | 'a' | 'I' | 'A') if visual => Some(self.at_each(key, self.cursors.as_ref().is_some_and(|c| c.pattern.is_some()))),
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End | Key::Backspace | Key::Delete | Key::Text(_) | Key::Ctrl('a' | 'x') => Some(self.at_each(key, false)),
            _ if of(if visual { VISUAL } else { NORMAL }) => Some(self.at_each(key, false)),
            // (`:w` and the like leave them alone.)
            Key::Char(':') if !visual => None,
            _ => {
                self.one_cursor();
                None
            }
        }
    }

    /// Do `key` at each cursor: whether the main one could. `edge`: it inserts before or after
    /// what is selected.
    fn at_each(&mut self, key: &Key, edge: bool) -> bool {
        let from = self.file().text.pos(self.start());
        let Some(cursors) = &mut self.cursors else { return false };
        cursors.from = Some(from);
        let count = cursors.others.len();
        let register = self.keys.from_register.take();
        // (It was copied here: each gets its own back.)
        let own = matches!(key, Key::Text(text) if register.is_none() && self.registers.copied_apart(text));
        let writes = self.registers.writes;
        let one = |core: &mut Core| {
            if edge {
                return core.insert_at_edge(matches!(key, Key::Char('i' | 'I')));
            }
            let text = match register {
                Some(name) => core.register(name).map(|(text, _)| text),
                None if own => core.registers.own_copy(),
                None => return core.do_one(key.clone()),
            };
            text.is_some_and(|text| core.do_one(Key::Text(text)))
        };
        let mut main = None;
        for i in 0..count {
            if self.others()[i].gone {
                continue;
            }
            self.swap_cursor(i);
            let told = self.out.len();
            let done = one(self);
            // (What there is to say, the main one says.)
            let rest = self.out.split_off(told);
            self.out.extend(rest.into_iter().filter(|o| matches!(o, Out::Edited { .. })));
            // The main one was in what this one has deleted: then this is the main one.
            if self.others()[i].gone && main.is_none() {
                main = Some(done);
            } else {
                self.swap_cursor(i);
            }
        }
        let done = main.unwrap_or_else(|| one(self));
        let wrote = self.registers.writes != writes;
        if let Some(cursors) = &mut self.cursors {
            cursors.from = None;
            cursors.others.retain(|o| !o.gone);
        }
        if wrote {
            self.join_registers();
        }
        self.settle_cursors();
        done
    }

    fn insert_at_edge(&mut self, before: bool) -> bool {
        let (start, end) = (self.start(), self.end());
        self.do_one(Key::Esc);
        self.move_to(if before { start } else { end });
        self.do_one(Key::Char(if before { 'i' } else { 'a' }))
    }

    /// The register written last is all cursors' texts together, for when there is one again.
    fn join_registers(&mut self) {
        let name = self.registers.last();
        let mut all: Vec<(usize, Option<Register>)> = self.others().iter().map(|o| (o.start(), o.registers.of(name))).collect();
        all.push((self.start(), self.registers.own(name)));
        all.sort_by_key(|(at, _)| *at);
        let all: Vec<Register> = all.into_iter().filter_map(|(_, r)| r).collect();
        let lines = all.iter().all(|r| r.shape() == Shape::Line);
        let texts: Vec<&str> = all.iter().map(|r| if lines { r.text() } else { r.text().trim_end_matches('\n') }).collect();
        let joined = Register::from_text(texts.join(if lines { "" } else { "\n" }), if lines { Shape::Line } else { Shape::Character });
        if name == Name::Clipboard {
            self.registers.copy_all(joined.text());
        }
        if let Some(cursors) = &mut self.cursors {
            cursors.joined.insert(name, joined);
        }
    }

    /// Those that couldn't do what the rest did are left out, and so is one of two at one place.
    pub(crate) fn settle_cursors(&mut self) {
        let visual = self.view().state.mode().is_visual();
        let Some(cursors) = self.cursors.as_mut().filter(|c| c.view == self.active) else { return };
        if !visual {
            cursors.pattern = None;
        }
        if cursors.others.is_empty() {
            return;
        }
        if self.view().state.mode() == Mode::Normal && self.line.is_none() {
            if let Some(i) = self.others().iter().position(|o| o.state.mode() == Mode::Insert) {
                self.swap_cursor(i);
            }
        }
        let mode = self.view().state.mode();
        if let Some(cursors) = &mut self.cursors {
            let file = self.files.iter().find(|f| f.id == self.views[&cursors.view].file).expect("a split's file is open");
            cursors.others.iter_mut().for_each(|one| one.settle(&file.text));
        }
        if mode == Mode::Normal {
            for i in 0..self.others().len() {
                let at = self.on_character(self.others()[i].cursor);
                if let Some(one) = self.cursors.as_mut().and_then(|c| c.others.get_mut(i)) {
                    one.cursor = at;
                }
            }
        }
        let (start, end) = (self.start(), self.end());
        let Some(cursors) = &mut self.cursors else { return };
        let mut all = std::mem::take(&mut cursors.others);
        all.retain(|o| o.state.mode() == mode && (o.end() < start || end < o.start()));
        // (They keep their order, which is that in which they came.)
        let mut places: Vec<(usize, usize, usize)> = all.iter().enumerate().map(|(i, o)| (o.start(), o.end(), i)).collect();
        places.sort_unstable();
        let mut twice = vec![false; all.len()];
        let mut last = None;
        for (start, end, i) in places {
            twice[i] = last.is_some_and(|last| start <= last);
            last = last.max(Some(end));
        }
        let mut twice = twice.into_iter();
        all.retain(|_| twice.next() != Some(true));
        cursors.others = all;
    }

    /// Another cursor, which is the main one then. It does what they do: it is inserting too.
    fn add_cursor(&mut self, at: usize, want: Option<(f32, usize)>) {
        self.begin_cursors();
        let inserting = self.is_inserting();
        if let Some(i) = self.others().iter().position(|o| o.cursor == at) {
            return self.swap_cursor(i);
        }
        let one = One { cursor: at, selection: None, state: view::normal(), want, keys: self.keys.for_cursor(), registers: self.registers.own_all(), gone: false };
        let Some(cursors) = &mut self.cursors else { return };
        cursors.others.push(one);
        let last = cursors.others.len() - 1;
        self.swap_cursor(last);
        if inserting {
            self.do_one(Key::Char('i'));
        }
    }

    fn begin_cursors(&mut self) {
        if self.cursors.is_none() {
            self.registers.apart();
            self.cursors = Some(Cursors { view: self.active, others: Vec::new(), pattern: None, from: None, joined: BTreeMap::new() });
        }
    }

    /// `Ctrl-Up` and `Ctrl-Down`: another one in the line above or below.
    pub(crate) fn add_cursor_away(&mut self, up: bool) -> bool {
        let inserting = self.view().state.mode() == Mode::Insert;
        if self.line.is_some() || self.confirm.is_some() || !(inserting || self.view().state.mode() == Mode::Normal) || self.keys.in_block && inserting {
            return false;
        }
        if !inserting {
            self.end_pending_at_all();
        }
        let text = &self.file().text;
        let line = self.pos().line as usize;
        let to = self.view().closed.away(line, 1, up, text.last_line());
        if to == line {
            return false;
        }
        let x = self.column();
        let at = if inserting {
            self.insert_column(to, x)
        } else {
            self.keys.column = x;
            self.on_character(self.same_column(to))
        };
        self.add_cursor(at, Some((x, at)));
        self.settle_cursors();
        true
    }

    /// Another one where the mouse is, or not that one any more.
    pub(crate) fn toggle_cursor(&mut self, at: usize) {
        if self.view().state.mode().is_visual() {
            self.at_each_or_one(&Key::Esc);
        }
        if !matches!(self.view().state.mode(), Mode::Normal | Mode::Insert) || self.keys.in_block && self.is_inserting() {
            return;
        }
        let at = if self.is_inserting() { at } else { self.on_character(at) };
        if at == self.view().cursor {
            if !self.others().is_empty() {
                self.drop_cursor();
            }
        } else if let Some(i) = self.others().iter().position(|o| o.cursor == at) {
            if let Some(cursors) = &mut self.cursors {
                cursors.others.remove(i);
            }
        } else {
            self.add_cursor(at, None);
            self.settle_cursors();
        }
    }

    fn at_each_or_one(&mut self, key: &Key) {
        if self.cursors.is_some() {
            self.at_each(key, false);
        } else {
            self.do_one(key.clone());
        }
    }

    // Matches.

    /// `Ctrl-n`: select the word, or add the next place that has what is selected.
    pub(crate) fn add_match(&mut self) -> bool {
        match self.view().state.mode() {
            Mode::Normal => {
                if !self.select_word() {
                    return false;
                }
                self.begin_cursors();
                for i in 0..self.others().len() {
                    self.swap_cursor(i);
                    self.select_word();
                    self.swap_cursor(i);
                }
                let (start, end) = self.selected_bytes();
                // (Only whole words, as for `*`.)
                let word = search::word_at(&self.file().text, start, true).map(|(pattern, _)| pattern);
                self.look_for(word.unwrap_or_else(|| regex::escape(&self.file().text.slice(start..end))));
                self.settle_cursors();
                true
            }
            Mode::Visual => {
                self.begin_cursors();
                self.keep_pattern();
                let Some(found) = self.next_match() else {
                    self.say("There is no other match");
                    return false;
                };
                self.add_cursor(found.start, None);
                self.select_text(found);
                self.settle_cursors();
                true
            }
            _ => false,
        }
    }

    fn look_for(&mut self, source: String) {
        // (A line break is only looked for if it is written.)
        let pattern = search::compile(&source.replace('\n', "\\n"), self.style, Case { ignore: false, smart: false });
        if let Some(cursors) = &mut self.cursors {
            cursors.pattern = pattern.ok();
        }
    }

    /// The selection may be another than what was looked for.
    fn keep_pattern(&mut self) {
        let (start, end) = self.selected_bytes();
        let text = &self.file().text;
        let line = text.line_of(start);
        let pattern = self.cursors.as_ref().and_then(|c| c.pattern.as_ref());
        if !pattern.is_some_and(|p| p.matches(text, line..line + 1).any(|m| m == (start..end))) {
            self.look_for(regex::escape(&text.slice(start..end)));
        }
    }

    /// The next match after the main cursor that has none yet.
    fn next_match(&self) -> Option<Range<usize>> {
        let cursors = self.cursors.as_ref()?;
        let pattern = cursors.pattern.as_ref()?;
        let mut from = self.start();
        let taken = |at: usize| at == self.start() || cursors.others.iter().any(|o| o.start() == at);
        for _ in 0..cursors.others.len() + 2 {
            let (found, _) = pattern.next(&self.file().text, from, false, false)?;
            if found.is_empty() {
                return None;
            }
            if !taken(found.start) {
                return Some(found);
            }
            from = found.start;
        }
        None
    }

    fn select_word(&mut self) -> bool {
        let Some((word, at)) = search::word_under(&self.file().text, self.view().cursor) else { return false };
        self.select_text(at..at + word.len());
        true
    }

    /// Select these characters, instead of what is selected.
    fn select_text(&mut self, range: Range<usize>) {
        let last = vimlet::TextSource::prev_grapheme(&self.file().text, range.end).max(range.start);
        let visual = self.view().state.mode() == Mode::Visual;
        let view = self.view_mut();
        (view.cursor, view.want) = (last, None);
        view.selection = Some(Selection { anchor: ByteOffset(range.start), cursor: ByteOffset(last), shape: Shape::Character });
        if !visual {
            self.command(Action::Visual(Shape::Character));
        }
        self.uncover();
    }

    /// With the last character.
    fn selected_bytes(&self) -> (usize, usize) {
        let text = &self.file().text;
        (self.start(), vimlet::TextSource::next_grapheme(text, self.end()).min(text.len()))
    }

    /// `n` and `N`: the next cursor in the text is the main one.
    fn next_cursor(&mut self, back: bool) {
        let here = self.start();
        let places = self.others().iter().enumerate().map(|(i, o)| (o.start(), i));
        let next = if back {
            places.max_by_key(|(at, _)| (*at < here, *at))
        } else {
            places.min_by_key(|(at, _)| (*at < here, *at))
        };
        if let Some((_, i)) = next {
            self.swap_cursor(i);
            self.uncover();
        }
    }

    /// `q`: the next match instead of this one. `Q`: without this one.
    fn leave_out(&mut self, skip: bool) -> bool {
        if skip && self.view().state.mode() == Mode::Visual && self.cursors.as_ref().is_some_and(|c| c.pattern.is_some()) {
            self.keep_pattern();
            if let Some(found) = self.next_match() {
                self.select_text(found);
                return true;
            }
        }
        if self.others().is_empty() {
            self.one_cursor();
            return self.do_one(Key::Esc);
        }
        self.drop_cursor();
        true
    }

    /// Without the main one: the one before it is that then.
    fn drop_cursor(&mut self) {
        let here = self.start();
        let before = self.others().iter().enumerate().max_by_key(|(_, o)| (o.start() < here, o.start())).map(|(i, _)| i);
        if let Some(i) = before {
            self.swap_cursor(i);
            if let Some(cursors) = &mut self.cursors {
                cursors.others.remove(i);
            }
            self.uncover();
        }
    }
}
