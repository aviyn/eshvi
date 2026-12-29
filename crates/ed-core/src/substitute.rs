//! `:s`, and what it asks with the flag `c`.

use std::collections::VecDeque;
use std::ops::Range;

use ed_proto::Key;

use crate::search::{self, Case, Match};
use crate::text::Text;
use crate::{Core, Search};

/// A part of what is put for a match.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    /// `\1`; 0 is the whole match, `&`.
    Group(usize),
    /// `\u` and its like: for the next character, or until `\E`.
    Case { upper: bool, all: bool },
    CaseEnd,
}

/// The last `:s`.
#[derive(Clone)]
pub struct Substituted {
    old: String,
    new: String,
    flags: String,
}

/// What to put for each match that is left.
pub struct Confirm {
    /// Where they are in the text as it was, and what to put there.
    left: VecDeque<(Range<usize>, String)>,
    /// How much longer the text became before the next one.
    shift: isize,
    replaced: usize,
    /// It is changing the text itself.
    changing: bool,
}

impl Confirm {
    /// The one that is asked about.
    pub fn asked(&self) -> Option<Range<usize>> {
        self.left.front().map(|(range, _)| moved(range, self.shift))
    }
}

fn moved(range: &Range<usize>, by: isize) -> Range<usize> {
    range.start.saturating_add_signed(by)..range.end.saturating_add_signed(by)
}

/// The first `N` parts of `/old/new/g`, at the delimiter it starts with, and the rest.
pub fn split<const N: usize>(args: &str) -> Option<([String; N], &str)> {
    let delimiter = args.chars().next().filter(|c| !c.is_alphanumeric() && !matches!(c, '\\' | '"' | ' '))?;
    let mut rest = &args[delimiter.len_utf8()..];
    let mut parts = [const { String::new() }; N];
    for part in &mut parts {
        let mut chars = rest.char_indices();
        let mut end = rest.len();
        while let Some((i, c)) = chars.next() {
            if c == delimiter {
                end = i;
                break;
            }
            match chars.as_str().chars().next() {
                Some(next) if c == '\\' => {
                    chars.next();
                    if next != delimiter {
                        part.push(c);
                    }
                    part.push(next);
                }
                _ => part.push(c),
            }
        }
        rest = rest.get(end + delimiter.len_utf8()..).unwrap_or("");
    }
    Some((parts, rest))
}

fn template(text: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let part = match c {
            '&' => Part::Group(0),
            '\\' => match chars.next() {
                Some(d @ '0'..='9') => Part::Group(d as usize - '0' as usize),
                Some(u @ ('u' | 'U' | 'l' | 'L')) => Part::Case { upper: u.eq_ignore_ascii_case(&'u'), all: u.is_uppercase() },
                Some('e' | 'E') => Part::CaseEnd,
                Some(c) => {
                    plain.push(match c {
                        'n' | 'r' => '\n',
                        't' => '\t',
                        c => c,
                    });
                    continue;
                }
                None => {
                    plain.push('\\');
                    continue;
                }
            },
            c => {
                plain.push(c);
                continue;
            }
        };
        if !plain.is_empty() {
            parts.push(Part::Text(std::mem::take(&mut plain)));
        }
        parts.push(part);
    }
    if !plain.is_empty() {
        parts.push(Part::Text(plain));
    }
    parts
}

fn fill(template: &[Part], text: &Text, found: &Match) -> String {
    let mut new = String::new();
    // For the next character, and for all until `\E`: upper or lower case.
    let (mut one, mut all) = (None, None);
    for part in template {
        let piece = match part {
            Part::Text(text) => std::borrow::Cow::Borrowed(text.as_str()),
            Part::Group(n) => match found.groups.get(*n) {
                Some(Some(range)) => text.slice(range.clone()),
                _ => continue,
            },
            Part::Case { upper, all: true } => {
                all = Some(*upper);
                continue;
            }
            Part::Case { upper, all: false } => {
                one = Some(*upper);
                continue;
            }
            Part::CaseEnd => {
                (one, all) = (None, None);
                continue;
            }
        };
        for c in piece.chars() {
            match one.take().or(all) {
                Some(true) => new.extend(c.to_uppercase()),
                Some(false) => new.extend(c.to_lowercase()),
                None => new.push(c),
            }
        }
    }
    new
}

/// What `:Replace` does to a text: all matches in all lines, as `:%s///g` does, but with capitals
/// that count only where the pattern has one, as in the search in files.
pub struct Replacement {
    pattern: search::Pattern,
    template: Vec<Part>,
}

impl Replacement {
    pub fn new(old: &str, new: &str) -> Result<Replacement, String> {
        let pattern = search::compile(old, Default::default(), Case { ignore: true, smart: true })?;
        Ok(Replacement { pattern, template: template(new) })
    }

    /// The text that a file with `contents` has once it is open: its last line has no end.
    pub fn text(contents: &str) -> String {
        crate::file::split(contents).0.to_text()
    }

    /// The new text, and how many matches there were; `None` without any.
    pub fn of(&self, text: &str) -> Option<(String, usize)> {
        let text = Text::new(text);
        let found = self.pattern.captures(&text, 0..text.lines());
        let (mut new, mut from) = (String::new(), 0);
        for found in &found {
            new += &text.slice(from..found.range.start);
            new += &fill(&self.template, &text, found);
            from = found.range.end;
        }
        new += &text.slice(from..text.len());
        (!found.is_empty()).then_some((new, found.len()))
    }
}

impl Core {
    /// `:s` with nothing after it is the last one again, and `:s&` with its flags too.
    pub(crate) fn substitute(&mut self, args: &str, lines: Range<usize>) -> Result<(), String> {
        let last = || self.substituted.clone().ok_or_else(|| "Nothing was replaced yet (:s/old/new/)".to_owned());
        let (old, new, flags) = if args.is_empty() || args.starts_with('&') {
            // (With `r` it is the pattern that was looked for last.)
            let (last, args) = (last()?, args.trim_end());
            let args = args.strip_suffix('r').map(|args| (String::new(), args)).unwrap_or((last.old, args));
            (args.0, last.new, args.1)
        } else {
            let ([old, new], flags) = split(args).ok_or(":s needs a pattern (:s/old/new/)")?;
            (old, new, flags)
        };
        let flags = flags.trim();
        let flags = match flags.strip_prefix('&') {
            Some(more) => last()?.flags + more,
            None => flags.to_owned(),
        };
        if let Some(c) = flags.chars().find(|c| !"gic".contains(*c)) {
            return Err(format!(":s has no flag {c}"));
        }
        if self.keys.global && flags.contains('c') {
            return Err(":s can't ask in a :g".into());
        }
        let [every, ignore, ask] = ['g', 'i', 'c'].map(|f| flags.contains(f));
        if !old.is_empty() {
            self.search = Some(Search { source: old, backward: false, typed: true });
        }
        let (search, mut pattern) = self.last_pattern()?;
        if ignore {
            pattern = search::compile(&search.source, self.style, Case { ignore: true, smart: false })?;
        }
        self.unlit = false;
        self.substituted = Some(Substituted { old: search.source.clone(), new: new.clone(), flags: flags.clone() });
        let template = template(&new);
        let text = &self.file().text;
        let mut last_line = None;
        let left: VecDeque<_> = pattern
            .captures(text, lines)
            .into_iter()
            .filter(|m| every || last_line.replace(text.line_of(m.range.start)) != Some(text.line_of(m.range.start)))
            .map(|m| (m.range.clone(), fill(&template, text, &m)))
            .collect();
        // (`:g` goes on with its next line.)
        if left.is_empty() && self.keys.global {
            return Ok(());
        }
        if left.is_empty() {
            return Err(search::with_hint(format!("Not found: {}", search.source), &search.source));
        }
        self.keys_jump();
        self.confirm = Some(Confirm { left, shift: 0, replaced: 0, changing: false });
        if ask {
            self.ask_next(None);
        } else {
            self.replace_all();
        }
        Ok(())
    }

    /// Put the cursor at the match to ask about, or end.
    /// `put` is where the text ends that was put for the last one.
    fn ask_next(&mut self, put: Option<usize>) {
        match self.confirm.as_ref().and_then(Confirm::asked) {
            Some(range) => {
                self.view_mut().cursor = self.file().text.between_characters(range.start, false);
                self.reveal(self.active);
            }
            None => {
                // (At the line's start when it was put last, else where the cursor is.)
                let line = put.map(|end| self.file().text.line_of(end));
                if let Some(line) = line {
                    self.view_mut().cursor = self.file().text.start(line);
                }
                self.end_substitute(None);
            }
        }
    }

    /// The answer for the match that `:s///c` is at.
    pub(crate) fn answer(&mut self, key: &Key) {
        match key {
            Key::Char('y' | 'l') => {
                let Some(confirm) = &mut self.confirm else { return };
                let Some((range, new)) = confirm.left.pop_front() else { return };
                let at = moved(&range, confirm.shift);
                confirm.shift += new.len() as isize - range.len() as isize;
                confirm.replaced += 1;
                if *key == Key::Char('l') {
                    confirm.left.clear();
                }
                let end = at.start + new.len();
                // (Undo goes back to the line's start.)
                let line = self.pos().line as usize;
                self.view_mut().cursor = self.file().text.start(line);
                self.put_asked(vec![(at, new)]);
                self.ask_next(Some(end));
            }
            Key::Char('n') => {
                self.confirm.as_mut().and_then(|c| c.left.pop_front());
                self.ask_next(None);
            }
            Key::Char('a') => self.replace_all(),
            Key::Char('q') | Key::Esc | Key::Ctrl('c') => self.end_substitute(None),
            _ => {}
        }
    }

    fn replace_all(&mut self) {
        let Some(confirm) = &mut self.confirm else { return };
        let mut grown = confirm.shift;
        let mut end = 0;
        let changes: Vec<_> = confirm
            .left
            .drain(..)
            .map(|(range, new)| {
                end = range.start.saturating_add_signed(grown) + new.len();
                grown += new.len() as isize - range.len() as isize;
                (moved(&range, confirm.shift), new)
            })
            .collect();
        confirm.replaced += changes.len();
        // (Undo goes back to the first line that is changed.)
        if let (0, Some((range, _))) = (confirm.replaced - changes.len(), changes.first()) {
            let text = &self.file().text;
            self.view_mut().cursor = text.start(text.line_of(range.start));
        }
        self.put_asked(changes);
        self.end_substitute(Some(end));
    }

    fn put_asked(&mut self, changes: crate::ops::Changes) {
        let set = |core: &mut Core, changing| core.confirm.iter_mut().for_each(|c| c.changing = changing);
        set(self, true);
        self.change(self.view().file, changes);
        set(self, false);
    }

    /// Its file was changed. If that was something else, the places are others now.
    pub(crate) fn edited_while_asking(&mut self) {
        if self.confirm.as_ref().is_some_and(|c| !c.changing) {
            self.confirm = None;
            self.say("The text was changed, so :s doesn't ask any further");
        }
    }

    /// Another file or split is about to be the active one.
    pub(crate) fn stop_asking(&mut self) {
        self.end_substitute(None);
    }

    /// `end` is where the last text that was put ends. Without it the cursor stays at the match
    /// asked about last.
    fn end_substitute(&mut self, end: Option<usize>) {
        let Some(confirm) = self.confirm.take() else { return };
        let text = &self.file().text;
        let at = match end {
            Some(end) => text.first_non_blank(text.line_of(end.min(text.len()))),
            None => self.view().cursor,
        };
        self.move_to(self.on_character(at));
        if confirm.replaced > 2 && !self.keys.global {
            self.say(format!("{} replaced", confirm.replaced));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiters() {
        let parts = |args| split(args).map(|([old, new], flags)| format!("{old} | {new} | {flags}"));
        assert_eq!(parts("/a/b/gc").as_deref(), Some("a | b | gc"));
        assert_eq!(parts("/a").as_deref(), Some("a |  | "));
        assert_eq!(parts("#a/b#c#").as_deref(), Some("a/b | c | "));
        assert_eq!(parts(r"/a\/b\d\\/\//").as_deref(), Some(r"a/b\d\\ | / | "));
        assert_eq!((parts(""), parts("abc")), (None, None));
    }

    #[test]
    fn what_is_put() {
        let text = Text::new("key: value");
        let pattern = search::compile(r"(\w+): (\w+)(x)?", Default::default(), Case { ignore: false, smart: false }).unwrap();
        let found = &pattern.captures(&text, 0..1)[0];
        for (new, expected) in [
            (r"\2 = \1", "value = key"),
            (r"[&]\&", "[key: value]&"),
            (r"\u\1 \U\2\E!", "Key VALUE!"),
            (r"\3a\tb\r\\", "a\tb\n\\"),
        ] {
            assert_eq!(fill(&template(new), &text, found), expected, "{new}");
        }
    }
}
