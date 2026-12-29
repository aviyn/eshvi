//! `Ctrl-a` and `Ctrl-x`: numbers as Neovim reads them, decimal, `0x` and `0b`.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;
use vimlet::{Shape, TextSource};

use crate::keys::Did;
use crate::{ops, Core};

/// `digits` with zeros before them. (`format!` can't do that many of them.)
fn padded(digits: &str, width: usize) -> String {
    "0".repeat(width.saturating_sub(digits.len())) + digits
}

/// Add `by` to the number at `at` in `line`, or to the first one after it: what to replace,
/// and by what.
pub fn add(line: &str, at: usize, by: i64) -> Option<(Range<usize>, String)> {
    static NUMBER: OnceLock<Regex> = OnceLock::new();
    let number = NUMBER.get_or_init(|| Regex::new(r"0[xX][0-9a-fA-F]+|0[bB][01]+|-?[0-9]+").expect("a pattern"));
    let found = number.find_iter(line).find(|m| m.end() > at)?;
    let text = found.as_str();
    let new = match text.get(..2) {
        Some(sign @ ("0x" | "0X" | "0b" | "0B")) => {
            let digits = &text[2..];
            let hex = sign.eq_ignore_ascii_case("0x");
            let value = u64::from_str_radix(digits, if hex { 16 } else { 2 }).ok()?.wrapping_add_signed(by);
            let width = digits.len();
            // Capitals, if its last letter is one.
            let capital = digits.chars().rev().find(char::is_ascii_alphabetic).is_some_and(|c| c.is_ascii_uppercase());
            let digits = match (hex, capital) {
                (true, true) => format!("{value:X}"),
                (true, false) => format!("{value:x}"),
                _ => format!("{value:b}"),
            };
            format!("{sign}{}", padded(&digits, width))
        }
        _ => {
            let digits = text.trim_start_matches('-');
            let value = text.parse::<i64>().ok()?.checked_add(by)?;
            // `007` stays three digits.
            let width = if digits.starts_with('0') { digits.len() } else { 1 };
            format!("{}{}", if value < 0 { "-" } else { "" }, padded(&value.unsigned_abs().to_string(), width))
        }
    };
    Some((found.range(), new))
}

impl Core {
    pub(crate) fn add(&mut self, up: bool, count: usize) -> Did {
        self.view_mut().state.set_count(count);
        self.host_edit(if up { ops::INCREASE } else { ops::DECREASE })
    }

    /// Add to the first number that is selected in each line.
    pub(crate) fn add_to_lines(&mut self, by: i64) -> Did {
        let Some(selection) = self.view().selection else { return Did::Failed };
        let text = &self.file().text;
        let (from, to) = (selection.anchor.0.min(selection.cursor.0), selection.anchor.0.max(selection.cursor.0));
        let to = text.next_grapheme(to);
        let mut parts = Vec::new();
        if let Shape::Block { .. } = selection.shape {
            parts = self.block(selection);
        } else {
            for line in text.line_of(from)..=text.line_of(to.saturating_sub(1).max(from)) {
                let whole = text.start(line)..text.end(line);
                parts.push(if selection.shape == Shape::Line { whole } else { whole.start.max(from)..whole.end.min(to).max(whole.start.max(from)) });
            }
        }
        let changes: Vec<_> = parts
            .into_iter()
            .filter_map(|part| {
                let (range, new) = add(&text.slice(part.clone()), 0, by)?;
                Some((part.start + range.start..part.start + range.end, new))
            })
            .collect();
        let start = if selection.shape == Shape::Line { text.start(text.line_of(from)) } else { from };
        self.feed(ed_proto::Key::Esc);
        if changes.is_empty() {
            return Did::Failed;
        }
        let id = self.view().file;
        self.change(id, changes);
        // (`.` would need the selection's size. It does nothing, instead of the change before.)
        self.session.clear_last_change();
        self.move_to(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn added(line: &str, at: usize, by: i64) -> String {
        let (range, new) = add(line, at, by).unwrap();
        format!("{}{new}{}", &line[..range.start], &line[range.end..])
    }

    #[test]
    fn numbers() {
        assert_eq!(added("a 9 b", 0, 1), "a 10 b");
        assert_eq!(added("a -1 b", 0, 1), "a 0 b");
        assert_eq!(added("a 1 b", 0, -3), "a -2 b");
        assert_eq!(added("007", 0, 1), "008");
        assert_eq!(added("0x0F", 0, 1), "0x10");
        assert_eq!(added("0xfF", 0, 1), "0x100");
        assert_eq!(added("0xab", 3, 1), "0xac");
        assert_eq!(added("0b011", 0, 1), "0b100");
        assert_eq!(added("1 2 3", 1, 5), "1 7 3");
        assert_eq!(add("1 a", 1, 1), None);
        assert_eq!(add("99999999999999999999", 0, 1), None);
        let zeros = "0".repeat(70_000);
        assert_eq!(added(&format!("{zeros}9"), 0, 1), format!("{}10", &zeros[1..]));
        assert_eq!(added(&format!("0x{zeros}F"), 0, 1), format!("0x{}10", &zeros[1..]));
    }
}
