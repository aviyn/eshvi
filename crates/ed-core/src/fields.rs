//! Filling in a snippet: Tab goes from one place to the next, and what is typed in one goes to
//! all with its number. That ends with the insertion, and when the cursor goes elsewhere.

use std::ops::Range;

use ed_proto::{Edit, FileId, Key, Pos, ViewId};
use vimlet::Mode;

use crate::keys::Did;
use crate::snippet::{fill, Place, LONGEST};
use crate::Core;

/// More snippets than this in each other aren't kept.
const DEEPEST: usize = 20;

/// A snippet that is being filled in.
pub(crate) struct Fields {
    view: ViewId,
    pub file: FileId,
    /// In the order of the snippet, each before those in it; the first is all of it.
    places: Vec<Place>,
    /// Those to go to, in that order: which of `places`.
    stops: Vec<usize>,
    now: usize,
    /// All of what is in the place is selected: what is typed goes instead of it.
    fresh: bool,
    writing: Writing,
}

/// What a change of the text belongs to.
#[derive(Clone, Copy)]
enum Writing {
    /// The place where the cursor is.
    Now,
    Place(usize),
    /// Another snippet, that this one is in: something before all of it, or after.
    Around { before: bool },
}

impl Fields {
    fn place(&self) -> &Place {
        &self.places[self.stops[self.now]]
    }

    fn is_within(&self, place: usize, around: usize) -> bool {
        std::iter::successors(Some(place), |p| self.places[*p].within).any(|p| p == around)
    }

    /// Move the places along with a change of the text. What is put in where one ends and the
    /// next one starts belongs to the one that is written to.
    pub fn edited(&mut self, edit: &Edit) {
        let (at, old, new) = (edit.at, edit.at + edit.removed.len(), edit.at + edit.inserted.len());
        for i in 0..self.places.len() {
            let (grows, after) = match self.writing {
                Writing::Now => (self.is_within(self.stops[self.now], i), i > self.stops[self.now]),
                Writing::Place(to) => (self.is_within(to, i), i > to),
                Writing::Around { before } => (false, before),
            };
            let Range { start, end } = self.places[i].range;
            let past = |place: usize| place - old + new;
            // (Only where nothing is taken away it can be put in on either side.)
            let start = match start {
                _ if at < start && old <= start => past(start),
                _ if at < start => if grows { at } else { new },
                _ if at == start && old == at && after && !grows => new,
                _ => start,
            };
            let end = match end {
                _ if at < end && old <= end => past(end),
                _ if at < end => if grows { new } else { at },
                _ if at == end && old == at && (grows || (after && start == new)) => new,
                _ => end,
            };
            self.places[i].range = start..end.max(start);
        }
    }

    /// What was in the place is taken out, and so are the places in it.
    fn emptied(&mut self) {
        let around = self.stops[self.now];
        for i in around + 1..self.places.len() {
            self.places[i].gone |= self.is_within(i, around);
        }
        self.fresh = false;
    }
}

impl Core {
    /// Insert a snippet, and go to its first place. (With several cursors, and where the text
    /// goes to several places, it is only text.)
    pub(crate) fn insert_snippet(&mut self, snippet: &str) -> Did {
        let snippet = self.indented(snippet);
        let filled = fill(&snippet, &mut |name| self.variable(name));
        let mut stops: Vec<usize> = (1..filled.places.len()).filter(|i| filled.places[*i].main).collect();
        // (0 is where it ends: after all others.)
        stops.sort_by_key(|i| filled.places[*i].number.wrapping_sub(1));
        let from = self.view().cursor;
        if !filled.text.is_empty() {
            self.feed(Key::Text(filled.text.clone()));
        }
        let one = self.cursors.is_none() && !self.keys.in_block && !self.keys.repeats && self.view().state.mode() == Mode::Insert;
        let first = &filled.places[stops[0]].range;
        if !one {
            let behind = &filled.text[first.end..];
            if self.cursors.is_some() && !behind.contains('\n') {
                for _ in behind.chars() {
                    self.feed(Key::Left);
                }
            }
            return Did::Done;
        }
        let mut places = filled.places;
        places.iter_mut().for_each(|p| p.range = p.range.start + from..p.range.end + from);
        if self.fields.len() == DEEPEST {
            self.fields.remove(0);
        }
        self.fields.push(Fields { view: self.active, file: self.view().file, places, stops, now: 0, fresh: false, writing: Writing::Now });
        self.go_to_field(0);
        Did::Done
    }

    /// Its lines are indented as the cursor's is, and each Tab before one is an indentation.
    fn indented(&self, snippet: &str) -> String {
        let text = &self.file().text;
        let line = text.line_of(self.view().cursor);
        let blanks = text.slice(text.start(line)..text.first_non_blank(line).min(self.view().cursor)).into_owned();
        let indent = self.file().indent;
        let one = if indent.expandtab { " ".repeat(indent.width()) } else { indent.blanks(indent.width()) };
        let mut out = String::new();
        for (i, line) in snippet.replace("\r\n", "\n").split('\n').enumerate() {
            if i == 0 {
                out.push_str(line);
                continue;
            }
            let rest = line.trim_start_matches('\t');
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&blanks);
                out.push_str(&one.repeat(line.len() - rest.len()));
            }
            out.push_str(rest);
        }
        out
    }

    /// What a snippet's variable is now: empty if there is nothing.
    fn variable(&mut self, name: &str) -> Option<String> {
        let file = self.file();
        let (at, path) = (self.pos(), file.path.clone().unwrap_or_default());
        let (folder, own) = path.rsplit_once('/').unwrap_or(("", &path));
        let word = || {
            let line = file.text.line(at.line as usize).into_owned();
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let (before, after) = line.split_at((at.byte as usize).min(line.len()));
            let start = before.trim_end_matches(is_word).len();
            let end = before.len() + after.find(|c| !is_word(c)).unwrap_or(after.len());
            line[start..end].to_owned()
        };
        Some(match name {
            "TM_SELECTED_TEXT" => String::new(),
            "TM_CURRENT_LINE" => file.text.line(at.line as usize).into_owned(),
            "TM_CURRENT_WORD" => word(),
            "TM_LINE_INDEX" => at.line.to_string(),
            "TM_LINE_NUMBER" => (at.line + 1).to_string(),
            "TM_FILENAME" => own.to_owned(),
            "TM_FILENAME_BASE" => own.rsplit_once('.').map_or(own, |(base, _)| if base.is_empty() { own } else { base }).to_owned(),
            "TM_DIRECTORY" => folder.to_owned(),
            "TM_FILEPATH" => path.clone(),
            "CURSOR_INDEX" => "0".into(),
            "CURSOR_NUMBER" => "1".into(),
            "CLIPBOARD" => self.register('+').map(|(text, _)| text).unwrap_or_default(),
            name => {
                let (scripts, file) = (self.scripts.clone(), file.id);
                return scripts.variable(self, file, name);
            }
        })
    }

    /// Put the cursor at the end of a place, whose text is selected then.
    fn go_to_field(&mut self, stop: usize) {
        let Some(fields) = self.fields.last_mut() else { return };
        fields.now = stop;
        let place = fields.place();
        let (range, last) = (place.range.clone(), place.number == 0);
        fields.fresh = !range.is_empty();
        if last && range.is_empty() {
            self.fields.pop();
        }
        // (Without a move, `.` still has all of the insertion.)
        if self.view().cursor != range.end {
            self.put_cursor(range.end);
        }
    }

    /// The next place, or the one before. Where a snippet in another one ends, that goes on.
    /// Whether there was one to go to, or to leave.
    fn next_field(&mut self, back: bool) -> bool {
        self.settle_fields();
        let mut left = false;
        while let Some(fields) = self.fields.last() {
            let there = |stop: &usize| !fields.places[fields.stops[*stop]].gone;
            let next = if back { (0..fields.now).rev().find(there) } else { (fields.now + 1..fields.stops.len()).find(there) };
            match next {
                Some(stop) => {
                    self.go_to_field(stop);
                    return true;
                }
                // (There is nothing before it.)
                None if back && self.fields.len() == 1 => return true,
                None => {
                    self.fields.pop();
                    left = true;
                }
            }
        }
        left
    }

    /// A key while a snippet is filled in: whether that was all there is to it.
    pub(crate) fn fields_key(&mut self, key: &Key) -> bool {
        if self.fields.is_empty() || self.keys.literal || self.line.is_some() {
            return false;
        }
        self.settle_fields();
        match key {
            Key::Tab => return self.next_field(false),
            Key::ShiftTab => return self.next_field(true),
            _ => {}
        }
        let Some(fields) = self.fields.last_mut().filter(|f| f.fresh) else { return false };
        match key {
            Key::Char(_) | Key::Text(_) | Key::Snippet(_) | Key::Enter => {
                self.empty_field();
                false
            }
            Key::Backspace | Key::Delete | Key::Ctrl('h' | 'w' | 'u') => {
                self.empty_field();
                true
            }
            Key::Left => {
                fields.fresh = false;
                let start = fields.place().range.start;
                self.put_cursor(start);
                true
            }
            Key::Right => {
                fields.fresh = false;
                true
            }
            // (Those of the completion menu.)
            Key::Ctrl('n' | 'p' | ' ' | '@') => false,
            _ => {
                fields.fresh = false;
                false
            }
        }
    }

    /// Take out what is selected in the place where the cursor is.
    pub fn empty_field(&mut self) {
        let Some(fields) = self.fields.last_mut().filter(|f| f.fresh) else { return };
        let (file, range) = (fields.file, fields.place().range.clone());
        self.change_elsewhere(file, vec![(range, String::new())]);
        self.fields.last_mut().into_iter().for_each(Fields::emptied);
    }

    /// After a key, or whatever else: end what can't go on, and write to the places that have
    /// what is in others.
    pub(crate) fn settle_fields(&mut self) {
        if self.fields.is_empty() {
            return;
        }
        if self.view().state.mode() != Mode::Insert || self.cursors.is_some() || self.keys.in_block {
            return self.fields.clear();
        }
        let (view, file, at) = (self.active, self.view().file, self.view().cursor);
        let has = |place: &Place| place.range.start <= at && at <= place.range.end;
        while self.fields.last().is_some_and(|f| (f.view, f.file) != (view, file) || !has(&f.places[0])) {
            self.fields.pop();
        }
        let Some(fields) = self.fields.last_mut() else { return };
        if !has(fields.place()) {
            // The cursor went to another one, by itself: the innermost there.
            let stops = fields.stops.iter().enumerate().map(|(stop, i)| (stop, &fields.places[*i]));
            let there = stops.filter(|(_, p)| !p.gone && has(p)).min_by_key(|(_, p)| p.range.len()).map(|(stop, _)| stop);
            fields.fresh = false;
            fields.now = there.unwrap_or(fields.now);
        }
        fields.fresh &= fields.place().range.end == at;
        self.write_fields();
        if self.fields.last().is_some_and(|f| f.place().number == 0 && f.place().range.is_empty() && has(f.place())) {
            self.fields.pop();
        }
    }

    /// Whose a change of place `i` of a snippet is, for those in it and for itself.
    fn write_to(&mut self, level: usize, i: usize) {
        let fields = &self.fields[level];
        let (place, now) = (fields.places[i].range.clone(), fields.stops[fields.now]);
        for inner in &mut self.fields[level + 1..] {
            let all = &inner.places[0].range;
            // (Where both are nothing at the same place, the order of the outer one's says it.)
            let before = place.end <= all.start && (place.start < all.end || i < now);
            inner.writing = Writing::Around { before };
        }
        self.fields[level].writing = Writing::Place(i);
    }

    fn write_fields(&mut self) {
        // (One can be in what goes to another.)
        for _ in 0..3 {
            let mut same = true;
            let here = self.view().file;
            for level in (0..self.fields.len()).rev().filter(|l| self.fields[*l].file == here).collect::<Vec<_>>() {
                for i in 1..self.fields[level].places.len() {
                    let fields = &self.fields[level];
                    let place = &fields.places[i];
                    let main = fields.places.iter().find(|p| p.main && p.number == place.number);
                    let Some(main) = main.filter(|m| !place.main && !place.gone && !m.gone) else { continue };
                    let (file, text) = (fields.file, &self.file().text);
                    let overlaps = |other: &Range<usize>| place.range.start < other.end && other.start < place.range.end;
                    // (After changes from elsewhere. It would grow without an end.)
                    if overlaps(&main.range) || main.range.len() > LONGEST || self.fields[level + 1..].iter().any(|f| overlaps(&f.places[0].range)) {
                        self.fields[level].places[i].gone = true;
                        continue;
                    }
                    let said = text.slice(main.range.clone()).into_owned();
                    let new = place.change.as_ref().map_or(said.clone(), |c| c.of(&said));
                    let range = place.range.clone();
                    if text.slice(range.clone()) == new {
                        continue;
                    }
                    same = false;
                    self.write_to(level, i);
                    self.change_elsewhere(file, vec![(range, new)]);
                    self.fields.iter_mut().for_each(|f| f.writing = Writing::Now);
                }
            }
            if same {
                return;
            }
        }
    }

    // What there is to show.

    /// Tab goes on to somewhere.
    pub fn in_snippet(&self) -> bool {
        !self.fields.is_empty()
    }

    /// What is selected of a snippet, for something else to be typed instead.
    pub fn field(&self) -> Option<Range<Pos>> {
        let fields = self.fields.last().filter(|f| f.fresh && f.view == self.active)?;
        let (text, range) = (&self.file().text, &fields.place().range);
        Some(text.pos(range.start)..text.pos(range.end))
    }

    /// What there is to choose from for that.
    pub fn choices(&self) -> &[String] {
        self.fields.last().filter(|f| f.fresh).map_or(&[], |f| &f.place().choices)
    }
}
