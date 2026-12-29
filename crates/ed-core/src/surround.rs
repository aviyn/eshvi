//! What goes around a text: `gsa`, `gsd`, `gsr`, `gsf`, `gsF` and `gsh`, as in mini.surround.

use std::ops::Range;

use ed_proto::{Key, Pos};
use vimlet::Shape;

use crate::keys::Did;
use crate::text::Text;
use crate::{objects, ops, Core};

/// What `.` does again has a number that says all: this, which of the three it is, and the
/// characters typed (21 bits each, 0 for none yet).
pub const SURROUND: u64 = 1 << 63;
const DELETE: u64 = 1 << 62;
const REPLACE: u64 = 1 << 61;

/// How far such a command is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surround {
    /// `gs`
    Which,
    /// For what was covered (`Typing::around`), what goes around it is next.
    Add,
    Delete,
    Replace(Option<char>),
    /// Go to where it is, or back.
    Find { back: bool },
    /// Mark it until the next key.
    Show,
}

fn number(c: char) -> u64 {
    u64::from(u32::from(c))
}

fn character(id: u64) -> Option<char> {
    char::from_u32((id & 0x1F_FFFF) as u32).filter(|c| *c != '\0')
}

/// What `name` puts before and after a text. An opening bracket puts blanks inside.
fn signs(name: char) -> Option<(String, String)> {
    let name = if name == 'q' { '"' } else { name };
    match objects::brackets(name) {
        Some((open, close)) if name == open => Some((format!("{open} "), format!(" {close}"))),
        Some((open, close)) => Some((open.into(), close.into())),
        None if name.is_alphanumeric() || name.is_control() => None,
        None => Some((name.into(), name.into())),
    }
}

/// The two parts that `name` means around `at`: what is before, and what is after.
fn around(text: &Text, at: usize, name: char, count: usize) -> Option<(Range<usize>, Range<usize>)> {
    let brackets = |(open, close): (char, char)| objects::around(text, at, open, close, count).map(|(a, b)| (a..a + 1, b..b + 1));
    let smallest = |of: Vec<(Range<usize>, Range<usize>)>| of.into_iter().min_by_key(|(a, b)| b.end - a.start);
    match name {
        'b' => smallest(crate::pairs::BRACKETS.into_iter().filter_map(brackets).collect()),
        'q' => smallest(['"', '\'', '`'].into_iter().filter_map(|c| quotes(text, at, c)).collect()),
        't' => {
            let whole = text.to_text();
            let of = |outer| objects::tag(&whole, at, None, outer, count);
            let (outer, inner) = (of(true)?, of(false)?);
            Some((outer.start..inner.start, inner.end..outer.end))
        }
        // A call: the name goes too.
        'f' => (1..).map_while(|n| objects::around(text, at, '(', ')', n)).find_map(|(open, close)| {
            let name: usize = text.chars_before(open).take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '$')).map(char::len_utf8).sum();
            (name > 0).then(|| (open - name..open + 1, close..close + 1))
        }),
        _ => match objects::brackets(name) {
            Some(pair) => {
                let (mut before, mut after) = brackets(pair)?;
                if name == pair.0 {
                    let blank = |c: &char| c.is_whitespace();
                    before.end += text.chars_from(before.end).take_while(blank).map(char::len_utf8).sum::<usize>().min(after.start - before.end);
                    after.start -= text.chars_before(after.start).take_while(blank).map(char::len_utf8).sum::<usize>().min(after.start - before.end);
                }
                Some((before, after))
            }
            None if name.is_alphanumeric() || name.is_control() => None,
            None => quotes(text, at, name),
        },
    }
}

/// The same for what is the same on both sides, in the line. Quotes go in pairs from its start;
/// for anything else, or where that finds none, they are the nearest two.
fn quotes(text: &Text, at: usize, sign: char) -> Option<(Range<usize>, Range<usize>)> {
    let start = text.start(text.line_of(at));
    let line = text.line(text.line_of(at));
    let mut escaped = false;
    let mut found = Vec::new();
    for (i, c) in line.char_indices() {
        if c == sign && !escaped {
            found.push(start + i);
        }
        escaped = c == '\\' && !escaped;
    }
    let around = |(a, b): &(usize, usize)| *a <= at && at <= *b;
    let paired = || found.as_chunks().0.iter().map(|[a, b]| (*a, *b)).find(around);
    let nearest = || found.windows(2).map(|two| (two[0], two[1])).find(around);
    let two = if matches!(sign, '"' | '\'' | '`') { paired().or_else(nearest) } else { nearest() };
    two.map(|(a, b)| (a..a + sign.len_utf8(), b..b + sign.len_utf8()))
}

impl Core {
    /// What is typed after `gs`.
    pub(crate) fn surround_key(&mut self, so_far: Surround, c: char) -> Did {
        let next = match (so_far, c) {
            // (An operator of the core's own that vimlet knows as a plugin's. Whole lines have
            // no key: `gsaa` begins with a text object.)
            (Surround::Which, 'a') => return self.begin_operator(SURROUND, Key::Named("gsa".into())),
            (Surround::Which, 'd') if self.view().selection.is_none() => Surround::Delete,
            (Surround::Which, 'r') if self.view().selection.is_none() => Surround::Replace(None),
            (Surround::Which, 'f' | 'F') if self.view().selection.is_none() => Surround::Find { back: c == 'F' },
            (Surround::Which, 'h') if self.view().selection.is_none() => Surround::Show,
            (Surround::Which, _) => return Did::Failed,
            (Surround::Replace(None), c) => Surround::Replace(Some(c)),
            (Surround::Find { .. } | Surround::Show, c) => return self.find_around(so_far, c),
            (Surround::Delete, c) => return self.surround_edit(DELETE | number(c)),
            (Surround::Replace(Some(old)), new) => return self.surround_edit(REPLACE | number(old) << 21 | number(new)),
            (Surround::Add, c) => {
                let id = SURROUND | number(c);
                self.keys.note_operator(id);
                if let Some(((_, Some((of, _))), _)) = &mut self.keys.over_folds {
                    *of = id;
                }
                return self.put_around(id);
            }
        };
        self.keys.await_surround(next);
        Did::More
    }

    fn surround_edit(&mut self, id: u64) -> Did {
        let count = self.keys.count().unwrap_or(0);
        self.view_mut().state.set_count(count);
        self.host_edit(SURROUND | id)
    }

    /// `gsf`, `gsF` and `gsh`
    fn find_around(&mut self, how: Surround, name: char) -> Did {
        let count = self.keys.count().unwrap_or(1).max(1);
        let (text, cursor) = (&self.file().text, self.view().cursor);
        let around = around(text, cursor, name, if how == Surround::Show { count } else { 1 });
        let Some((left, right)) = around.filter(|(a, b)| !a.is_empty() && !b.is_empty()) else {
            self.complain(format!("There is no {name} around this"));
            return Did::Failed;
        };
        let Surround::Find { back } = how else {
            self.around_shown = vec![text.pos(left.start)..text.pos(left.end), text.pos(right.start)..text.pos(right.end)];
            return Did::Done;
        };
        // The first and the last character of each part, round and round.
        let last = |r: &Range<usize>| r.end - text.chars_before(r.end).next().map_or(0, char::len_utf8);
        let mut stops = vec![left.start, last(&left), right.start, last(&right)];
        stops.dedup();
        let mut at = cursor;
        for _ in 0..count.min(stops.len() * 2) {
            let next = if back { stops.iter().rev().find(|s| **s < at).or(stops.last()) } else { stops.iter().find(|s| **s > at).or(stops.first()) };
            at = *next.expect("there are some");
        }
        self.move_to(at);
        Did::Done
    }

    /// What `gsh` marks, until the next key.
    pub fn shown_around(&self) -> &[Range<Pos>] {
        &self.around_shown
    }

    /// Note what the operator covered.
    pub(crate) fn note_around(&mut self, range: &vimlet::ResolvedRange) {
        let text = &self.file().text;
        let one = |r: &vimlet::TextRange| {
            let (mut start, mut end) = (r.start.0.min(text.len()), r.end.0.min(text.len()));
            if range.shape == Shape::Line {
                start = text.first_non_blank(text.line_of(start));
                end = text.end(ops::last_line(text, start, end, ed_proto::Shape::Lines) as usize);
            } else if !self.keys.selected {
                // (`gsaw` takes the word, not the blanks after it.)
                end = start + text.slice(start..end).trim_end().len();
            }
            start..end
        };
        let ranges = range.ranges.iter().map(one).filter(|r| r.start < r.end).collect();
        self.keys.around = ranges;
    }

    /// Once vimlet is through with `gsa` and its motion: ask what to put there, or put it, if
    /// `.` knows.
    pub(crate) fn put_around(&mut self, id: u64) -> Did {
        let Some(name) = character(id) else {
            self.keys.await_surround(Surround::Add);
            return Did::More;
        };
        let Some((before, after)) = signs(name) else {
            self.complain(format!("{name} is nothing that goes around a text"));
            return Did::Failed;
        };
        let ranges = std::mem::take(&mut self.keys.around);
        let Some(first) = ranges.first().map(|r| r.start) else { return Did::Failed };
        let changes = ranges.into_iter().flat_map(|r| [(r.start..r.start, before.clone()), (r.end..r.end, after.clone())]).collect();
        let file = self.view().file;
        self.change(file, changes);
        self.view_mut().cursor = self.on_character(first + before.len());
        Did::Done
    }

    /// The edit that `gsd` or `gsr` is, and where the cursor goes.
    pub(crate) fn change_around(&self, id: u64, count: usize) -> Option<(ops::Changes, usize)> {
        let (old, new) = if id & DELETE != 0 { (character(id)?, None) } else { (character(id >> 21)?, character(id)) };
        let (before, after) = new.map_or(Some(Default::default()), signs)?;
        let (left, right) = around(&self.file().text, self.view().cursor, old, count.max(1))?;
        let at = left.start + before.len();
        Some((vec![(left, before), (right, after)], at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_around_a_place() {
        let of = |text: &str, name| {
            let at = text.find('|').unwrap();
            let text = Text::new(&text.replacen('|', "", 1));
            around(&text, at, name, 1).map(|(a, b)| (text.slice(a).into_owned(), text.slice(b).into_owned()))
        };
        let two = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
        assert_eq!(of("f( a|b )", ')'), two("(", ")"));
        assert_eq!(of("f( a|b )", '('), two("( ", " )"));
        assert_eq!(of("f(  | )", '('), two("(   ", ")"));
        assert_eq!(of("(a [b|])", 'b'), two("[", "]"));
        assert_eq!(of("\"a\" |b \"c\"", '"'), two("\"", "\""));
        assert_eq!(of("'\"a|\"'", 'q'), two("\"", "\""));
        assert_eq!(of("*a|*", '*'), two("*", "*"));
        assert_eq!(of("<a b=1>x|</a>", 't'), two("<a b=1>", "</a>"));
        assert_eq!(of("x + a.b((c|), d)", 'f'), two("a.b(", ")"));
        assert_eq!(of("(c|)", 'f'), None);
        assert_eq!(of("a|", ')'), None);
        assert_eq!(of("xa|x", 'x'), None);
    }
}
