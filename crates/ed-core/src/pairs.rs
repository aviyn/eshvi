//! Brackets and what goes with each, and the closing ones that come as one types.

use std::ops::Range;

use ed_proto::{Key, Mode, Pos, ViewId};

use crate::keys::Did;
use crate::text::Text;
use crate::{ops, search, Core};

/// `( )`, `[ ]` and `{ }`.
pub const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// What typing the first one of closes. (Not `'`, which is an apostrophe too, and in
/// SystemVerilog a number's.)
pub const CLOSED: [(char, char); 5] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('`', '`')];

/// What goes with the bracket at `at`, no further than `within`: the bracket itself, and where
/// the other one is.
fn other(text: &Text, at: usize, within: std::ops::Range<usize>) -> Option<usize> {
    let here = text.chars_from(at).next()?;
    let (mut depth, mut place) = (0, at);
    if let Some((open, close)) = BRACKETS.iter().find(|(open, _)| *open == here) {
        for c in text.chars_from(at) {
            if place >= within.end {
                return None;
            }
            depth += i32::from(c == *open) - i32::from(c == *close);
            if depth == 0 {
                return Some(place);
            }
            place += c.len_utf8();
        }
        return None;
    }
    let (open, close) = BRACKETS.iter().find(|(_, close)| *close == here)?;
    for c in text.chars_before(at) {
        place = place.checked_sub(c.len_utf8()).filter(|p| *p >= within.start)?;
        if c == *open && depth == 0 {
            return Some(place);
        }
        depth += i32::from(c == *close) - i32::from(c == *open);
    }
    None
}

impl Core {
    /// Whether what is typed now closes brackets by itself (`:set autopairs`). Not what goes to
    /// several places at once: vimlet knows only the text for those.
    pub(crate) fn pairs(&self) -> bool {
        let keys = &self.keys;
        self.options.autopairs && !keys.literal && !keys.in_block && !keys.repeats && self.view().state.mode() == vimlet::Mode::Insert
    }

    /// The cursor is between two that go together: where the closing one ends.
    pub(crate) fn between(&self, brackets: bool) -> Option<usize> {
        let (text, at) = (&self.file().text, self.view().cursor);
        let pair = (text.chars_before(at).next()?, text.chars_from(at).next()?);
        let any = if brackets { &BRACKETS[..] } else { &CLOSED[..] };
        any.contains(&pair).then(|| at + pair.1.len_utf8())
    }

    /// A character typed in insert mode, with the closing one if it opens something. A closing
    /// one that is there already isn't put there again.
    pub(crate) fn type_with_pairs(&mut self, c: char) -> Did {
        let (text, at) = (&self.file().text, self.view().cursor);
        let before = text.chars_before(at).next();
        let Some(pair) = CLOSED.iter().position(|(a, b)| c == *a || c == *b).filter(|_| before != Some('\\')) else {
            self.feed(Key::Char(c));
            return Did::Done;
        };
        let (open, close) = CLOSED[pair];
        let id = ops::PAIR + 2 * pair as u64;
        if c == close && text.chars_from(at).next() == Some(close) {
            // (To a macro that is something it can't know from the text.)
            if self.keys.unclosed.last() == Some(&c) {
                self.keys.unclosed.pop();
            } else {
                self.keys.exact = true;
            }
            return self.host_edit(id + 1);
        }
        // A quote can be the end of what is open in the line, or the third of three.
        let ends = || {
            let line = text.slice(text.start(text.line_of(at))..at);
            before == Some(c) || line.matches(c).count() % 2 == 1
        };
        if c != open || (open == close && ends()) {
            self.feed(Key::Char(c));
            return Did::Done;
        }
        self.keys.unclosed.push(close);
        self.host_edit(id)
    }

    /// Backspace between two that go together deletes both.
    pub(crate) fn unpair(&mut self) -> Did {
        let closing = self.file().text.chars_from(self.view().cursor).next();
        if self.keys.unclosed.last().copied() == closing {
            self.keys.unclosed.pop();
        } else {
            self.keys.exact = true;
        }
        self.host_edit(ops::UNPAIR)
    }

    /// The bracket that the cursor of `view` is on, or was just typed, and the one that goes with
    /// it, if that shows too (`:set matchparen`).
    pub fn brackets(&self, id: ViewId) -> Option<[Pos; 2]> {
        let view = self.views.get(&id).filter(|_| self.options.matchparen && id == self.active)?;
        if matches!(self.mode(), Mode::Line | Mode::Confirm) {
            return None;
        }
        let text = &self.get(view.file)?.text;
        let shown = self.shown(id);
        let within = text.start(shown.first()?.start)..text.end(shown.last()?.end - 1);
        let is_one = |at: &usize| text.chars_from(*at).next().is_some_and(|c| BRACKETS.iter().any(|(a, b)| c == *a || c == *b));
        // (While typing, the cursor is after the one that was typed.)
        let before = || self.is_inserting().then(|| text.chars_before(view.cursor).next().map(|c| view.cursor - c.len_utf8())).flatten();
        let at = Some(view.cursor).filter(is_one).or_else(|| before().filter(is_one))?;
        Some([at, other(text, at, within)?].map(|at| text.pos(at)))
    }

    /// The word that the cursor of `view` is on, wherever it shows, if that is more than once
    /// (`:set cursorword`).
    pub fn cursor_words(&self, id: ViewId) -> Vec<Range<Pos>> {
        let wanted = self.options.cursorword && id == self.active && self.mode() == Mode::Normal;
        let Some(view) = self.views.get(&id).filter(|_| wanted) else { return vec![] };
        let Some(text) = self.get(view.file).map(|f| &f.text) else { return vec![] };
        let part = |c: char| c.is_alphanumeric() || c == '_';
        if !text.chars_from(view.cursor).next().is_some_and(part) {
            return vec![];
        }
        let Some((word, _)) = search::word_under(text, view.cursor) else { return vec![] };
        let mut found = Vec::new();
        for n in self.shown(id).into_iter().flatten() {
            let line = text.line(n);
            let whole = |at: usize| !line[..at].ends_with(part) && !line[at + word.len()..].starts_with(part);
            let places = line.match_indices(&word).map(|(at, _)| at).filter(|at| whole(*at));
            found.extend(places.map(|at| Pos::new(n as u32, at as u32)..Pos::new(n as u32, (at + word.len()) as u32)));
        }
        if found.len() < 2 {
            found.clear();
        }
        found
    }
}
