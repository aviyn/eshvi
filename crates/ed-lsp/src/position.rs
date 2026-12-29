//! Places in a text, as servers count them and as Eshvi does (`Pos`).
//!
//! Eshvi's text has no line break after its last line. Servers get one there, as most files
//! have it, so for them there is one more line, which is empty.

use std::ops::Range;

use ed_proto::{Edit, Pos};
use ropey::Rope;
use serde_json::{json, Value};

/// What a server counts in a line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// What it is unless both sides say otherwise.
    #[default]
    Utf16,
}

fn start(text: &Rope, line: usize) -> usize {
    text.line_to_byte(line)
}

/// Where a line ends, before its line break.
fn end(text: &Rope, line: usize) -> usize {
    if line + 1 < text.len_lines() { text.line_to_byte(line + 1) - 1 } else { text.len_bytes() }
}

/// `at` in bytes from the start; the text's length for one after it.
pub fn byte(text: &Rope, pos: Pos) -> usize {
    let line = pos.line as usize;
    if line >= text.len_lines() {
        return text.len_bytes();
    }
    let at = (start(text, line) + pos.byte as usize).min(end(text, line));
    // (Never in the middle of a character.)
    text.char_to_byte(text.byte_to_char(at))
}

pub fn pos(text: &Rope, at: usize) -> Pos {
    let line = text.byte_to_line(at);
    Pos::new(line as u32, (at - start(text, line)) as u32)
}

/// How far into its line `at` is.
pub fn column(text: &Rope, at: Pos, encoding: Encoding) -> usize {
    let from = start(text, (at.line as usize).min(text.len_lines() - 1));
    let to = byte(text, at);
    match encoding {
        Encoding::Utf8 => to - from,
        Encoding::Utf16 => {
            let units = |byte| text.char_to_utf16_cu(text.byte_to_char(byte));
            units(to) - units(from)
        }
    }
}

pub fn to_server(text: &Rope, at: Pos, encoding: Encoding) -> Value {
    let character = column(text, at, encoding);
    json!({ "line": at.line, "character": character })
}

/// In bytes from the start; one more than the text is long for what is after the line break at
/// its end. `None`: that is no position.
fn at(text: &Rope, value: &Value, encoding: Encoding) -> Option<usize> {
    let line = value["line"].as_u64()? as usize;
    let character = value["character"].as_u64()? as usize;
    if line >= text.len_lines() {
        return Some(text.len_bytes() + 1);
    }
    let (from, end) = (start(text, line), end(text, line));
    Some(match encoding {
        Encoding::Utf8 => byte(text, Pos::new(line as u32, character.min(end - from) as u32)),
        Encoding::Utf16 => {
            let units = |byte| text.char_to_utf16_cu(text.byte_to_char(byte));
            let unit = (units(from) + character).min(units(end));
            text.char_to_byte(text.utf16_cu_to_char(unit))
        }
    })
}

pub fn from_server(text: &Rope, value: &Value, encoding: Encoding) -> Option<Pos> {
    Some(pos(text, at(text, value, encoding)?.min(text.len_bytes())))
}

pub fn range(text: &Rope, value: &Value, encoding: Encoding) -> Option<Range<Pos>> {
    let (start, end) = (from_server(text, &value["start"], encoding)?, from_server(text, &value["end"], encoding)?);
    Some(start..end.max(start))
}

/// The change that a server's `TextEdit` is: its new text is `new`.
pub fn change(text: &Rope, value: &Value, new: &str, encoding: Encoding) -> Option<(Range<Pos>, String)> {
    let (start, end) = (at(text, &value["start"], encoding)?, at(text, &value["end"], encoding)?);
    let last = text.len_bytes();
    let mut new = new.replace("\r\n", "\n");
    if end > last {
        // It takes the line break at the end, which isn't in the text: so neither is the new one.
        if new.ends_with('\n') {
            new.pop();
            if start > last {
                new.insert(0, '\n');
            }
        } else if start > last && !new.is_empty() {
            new.insert(0, '\n');
        }
    }
    let (start, end) = (start.min(last), end.min(last));
    Some((pos(text, start)..pos(text, end.max(start)), new))
}

/// Where `pos` is after `edit`. What is put in right there goes before it, or `after` it.
pub fn moved(pos: Pos, edit: &Edit, after: bool) -> Pos {
    if pos < edit.start || (after && pos == edit.start) {
        pos
    } else if pos < edit.old_end {
        edit.start
    } else {
        let byte = if pos.line == edit.old_end.line { pos.byte - edit.old_end.byte + edit.new_end.byte } else { pos.byte };
        Pos::new(pos.line - edit.old_end.line + edit.new_end.line, byte)
    }
}

/// `edit`, made in `text`.
pub fn apply(text: &mut Rope, edit: &Edit) {
    let from = text.byte_to_char(edit.at);
    if !edit.removed.is_empty() {
        text.remove(from..text.byte_to_char(edit.at + edit.removed.len()));
    }
    if !edit.inserted.is_empty() {
        text.insert(from, &edit.inserted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(line: u32, character: u32) -> Value {
        json!({ "line": line, "character": character })
    }

    #[test]
    fn both_ways_of_counting() {
        let text = Rope::from_str("aé😀b\n\nend");
        // (é is 2 bytes and 1 unit, 😀 is 4 and 2.)
        for (pos, utf8, utf16) in [((0, 1), 1, 1), ((0, 3), 3, 2), ((0, 7), 7, 4), ((0, 8), 8, 5), ((1, 0), 0, 0), ((2, 3), 3, 3)] {
            let pos = Pos::new(pos.0, pos.1);
            for (encoding, character) in [(Encoding::Utf8, utf8), (Encoding::Utf16, utf16)] {
                let there = place(pos.line, character);
                assert_eq!(to_server(&text, pos, encoding), there);
                assert_eq!(from_server(&text, &there, encoding), Some(pos));
            }
        }
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            assert_eq!(from_server(&text, &place(0, 99), encoding), Some(Pos::new(0, 8)), "past the line's end");
            assert_eq!(from_server(&text, &place(9, 0), encoding), Some(Pos::new(2, 3)), "past the text's");
        }
        assert_eq!(from_server(&text, &place(0, 5), Encoding::Utf8), Some(Pos::new(0, 3)), "in a character");
        assert_eq!(from_server(&text, &json!({}), Encoding::Utf8), None);
    }

    /// The text after a change to all that a server has of it.
    fn changed(text: &str, from: (u32, u32), to: (u32, u32), new: &str) -> String {
        let rope = Rope::from_str(text);
        let (range, new) = change(&rope, &json!({ "start": place(from.0, from.1), "end": place(to.0, to.1) }), new, Encoding::Utf8).unwrap();
        format!("{}{new}{}", &text[..byte(&rope, range.start)], &text[byte(&rope, range.end)..])
    }

    #[test]
    fn the_line_break_at_the_end_is_the_servers_only() {
        assert_eq!(changed("a\nb", (0, 0), (2, 0), "x\ny\n"), "x\ny", "all of it");
        assert_eq!(changed("a\nb", (2, 0), (2, 0), "c\n"), "a\nb\nc", "a line after the last");
        assert_eq!(changed("a\nb", (1, 1), (2, 0), "\n"), "a\nb", "only that line break");
        assert_eq!(changed("a\nb", (1, 0), (2, 0), ""), "a\n");
        assert_eq!(changed("a\nb", (1, 1), (1, 1), "\r\nc"), "a\nb\nc");
        assert_eq!(changed("a\nb", (2, 0), (2, 0), ""), "a\nb");
    }

    #[test]
    fn places_move_with_changes() {
        let edit = |start: (u32, u32), old: (u32, u32), new: (u32, u32)| Edit {
            start: Pos::new(start.0, start.1),
            old_end: Pos::new(old.0, old.1),
            new_end: Pos::new(new.0, new.1),
            at: 0,
            removed: String::new(),
            inserted: String::new(),
        };
        let to = |pos: (u32, u32), edit: &Edit, after| {
            let p = moved(Pos::new(pos.0, pos.1), edit, after);
            (p.line, p.byte)
        };
        let typed = edit((1, 4), (1, 4), (1, 6));
        assert_eq!([(1, 3), (1, 4), (1, 5), (2, 4)].map(|p| to(p, &typed, false)), [(1, 3), (1, 6), (1, 7), (2, 4)]);
        assert_eq!(to((1, 4), &typed, true), (1, 4));
        let joined = edit((1, 4), (3, 2), (1, 5));
        assert_eq!([(1, 4), (2, 9), (3, 1), (3, 2), (3, 6), (4, 6)].map(|p| to(p, &joined, false)), [(1, 4), (1, 4), (1, 4), (1, 5), (1, 9), (2, 6)]);
    }
}
