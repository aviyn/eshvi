//! Text objects that vimlet doesn't have: tags, and what `Ctrl-w` deletes.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::text::Text;

/// Where the last word of `text` starts, with the blanks after it.
pub fn word_before(text: &str) -> usize {
    let class = |g: &str| match g.chars().next() {
        Some(c) if c.is_whitespace() => 0,
        Some(c) if c.is_alphanumeric() || c == '_' => 1,
        _ => 2,
    };
    let word = text.trim_end_matches([' ', '\t']);
    let Some(last) = word.graphemes(true).next_back().map(class) else { return 0 };
    word.grapheme_indices(true).rev().take_while(|(_, g)| class(g) == last).last().map_or(0, |(i, _)| i)
}

/// The brackets that `i` and `a` know by `name`.
pub fn brackets(name: char) -> Option<(char, char)> {
    Some(match name {
        '(' | ')' | 'b' => ('(', ')'),
        '{' | '}' | 'B' => ('{', '}'),
        '[' | ']' => ('[', ']'),
        '<' | '>' => ('<', '>'),
        _ => return None,
    })
}

/// The bracket that `from` is in, looking back from there.
fn opening(text: &Text, from: usize, open: char, close: char) -> Option<usize> {
    let (mut depth, mut at) = (0, from);
    for c in text.chars_before(from) {
        at -= c.len_utf8();
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return Some(at);
            }
            depth -= 1;
        }
    }
    None
}

/// Where what opens at `opens` is closed.
fn closing(text: &Text, opens: usize, open: char, close: char) -> Option<usize> {
    let (mut depth, mut at) = (0, opens);
    for c in text.chars_from(opens) {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(at);
            }
        }
        at += c.len_utf8();
    }
    None
}

/// The brackets around `at`, which can be on one of them; or those `count` out.
pub fn around(text: &Text, at: usize, open: char, close: char, count: usize) -> Option<(usize, usize)> {
    let mut opens = if text.chars_from(at).next() == Some(open) { at } else { opening(text, at, open, close)? };
    for _ in 1..count {
        opens = opening(text, opens, open, close)?;
    }
    Some((opens, closing(text, opens, open, close)?))
}

/// What is inside the brackets around `at` (or `count` brackets out), or in the next ones.
/// What is selected already grows to the brackets around it.
pub fn in_brackets(text: &Text, at: usize, selected: Option<Range<usize>>, open: char, close: char, count: usize) -> Option<Range<usize>> {
    let around = |from| opening(text, from, open, close);
    let closes = |opens| closing(text, opens, open, close);
    let start = selected.as_ref().map_or(at, |s| s.start);
    let mut opens = match text.chars_from(start).next() {
        Some(c) if c == open => start,
        _ => around(start).or_else(|| next_brackets(text, start, open, close).filter(|_| selected.is_none()))?,
    };
    for _ in 1..count.max(1) {
        opens = around(opens)?;
    }
    loop {
        let closed = closes(opens)?;
        let (mut from, mut to) = (opens + open.len_utf8(), closed);
        // Brackets that end their line, and start it, keep it.
        let line = text.line_of(closed);
        if line > text.line_of(from) && text.first_non_blank(line) == closed {
            to = text.start(line);
        }
        if from == text.end(text.line_of(from)) && from < to {
            from += 1;
        }
        let range = from..to.max(from);
        if selected.as_ref().is_none_or(|s| range.start <= s.start && s.end <= range.end && range != *s) {
            return Some(range);
        }
        opens = around(opens)?;
    }
}

/// Where `aw` on the empty line at `at` ends: with the next word, or at the next empty line.
pub fn around_empty(text: &Text, at: usize, count: usize, big: bool) -> Option<usize> {
    use vimlet::TextSource;
    let class = |c: char| if c.is_whitespace() { 0 } else if big || c.is_alphanumeric() || c == '_' { 1 } else { 2 };
    let mut at = at;
    for _ in 0..count.max(1) {
        loop {
            if at >= text.len() {
                return None;
            }
            at = text.next_grapheme(at);
            let line = text.line_of(at);
            if text.start(line) == text.end(line) || text.char_at(at).is_some_and(|c| class(c) != 0) {
                break;
            }
        }
        if let Some(word) = text.char_at(at).map(class).filter(|c| *c != 0) {
            while at < text.len() && text.char_at(at).map(class) == Some(word) {
                at = text.next_grapheme(at);
            }
        }
    }
    Some(at)
}

/// Where the next brackets after `at` open, unless `at` is in some.
pub fn next_brackets(text: &Text, at: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    let here = text.chars_from(at).next();
    if here == Some(open) || here == Some(close) {
        return None;
    }
    for c in text.chars_before(at) {
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return None;
            }
            depth -= 1;
        }
    }
    let mut found = at;
    for c in text.chars_from(at) {
        if c == open {
            return Some(found);
        }
        found += c.len_utf8();
    }
    None
}

/// Where word number `count` before `at` starts (or ends), and whether there are that many. An
/// empty line is a word.
pub fn word_back(text: &Text, at: usize, count: usize, end: bool, big: bool) -> Option<(usize, bool)> {
    use vimlet::TextSource;
    if at == 0 {
        return None;
    }
    let class = |at: usize| match text.char_at(at) {
        None => 0,
        Some(c) if c.is_whitespace() => 0,
        Some(c) if big || c.is_alphanumeric() || c == '_' => 1,
        _ => 2,
    };
    let empty = |at: usize| text.start(text.line_of(at)) == at && text.end(text.line_of(at)) == at;
    let mut at = at;
    for i in 0..count.max(1) {
        if at == 0 {
            return Some((0, i > 0 && !empty(0)));
        }
        if end {
            // Out of this word first.
            let here = class(at);
            while at > 0 && here != 0 && class(at) == here {
                at = text.prev_grapheme(at);
            }
            if here == 0 {
                at = text.prev_grapheme(at);
            }
        } else {
            at = text.prev_grapheme(at);
        }
        while at > 0 && class(at) == 0 && !empty(at) {
            at = text.prev_grapheme(at);
        }
        if !end && class(at) != 0 {
            while at > 0 && class(text.prev_grapheme(at)) == class(at) {
                at = text.prev_grapheme(at);
            }
        }
    }
    Some((at, true))
}

struct Tag {
    /// From `<a>` to `</a>`, and what is between them.
    whole: Range<usize>,
    inner: Range<usize>,
}

/// The tags of `text` that are closed, inner ones before those around them.
fn tags(text: &str) -> Vec<Tag> {
    let mut open: Vec<(&str, Range<usize>)> = Vec::new();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find('<').map(|i| at + i) {
        if text[start..].starts_with("<!--") {
            at = text[start..].find("-->").map_or(text.len(), |i| start + i + 3);
            continue;
        }
        let Some(end) = text[start..].find('>').map(|i| start + i + 1) else { break };
        let body = &text[start + 1..end - 1];
        // (`a < b` starts no tag; the next `<` may.)
        let (closes, name) = match body.strip_prefix('/') {
            Some(name) => (true, name),
            None => (false, body),
        };
        let name = &name[..name.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(name.len())];
        if name.is_empty() || name.contains('<') || !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            at = start + 1;
            continue;
        }
        at = end;
        if closes {
            if let Some(i) = open.iter().rposition(|(n, _)| n.eq_ignore_ascii_case(name)) {
                let (_, from) = open.swap_remove(i);
                open.truncate(i);
                found.push(Tag { whole: from.start..end, inner: from.end..start });
            }
        } else if !body.ends_with('/') {
            open.push((name, start..end));
        }
    }
    found
}

/// `it` (or `at`, if `whole`) at `cursor`: tag number `count` around it. When something is
/// selected, what is around that.
pub fn tag(text: &str, cursor: usize, selected: Option<Range<usize>>, whole: bool, count: usize) -> Option<Range<usize>> {
    // (In the indentation, the tag that the line starts with.)
    let line = &text[text[..cursor].rfind('\n').map_or(0, |i| i + 1)..];
    let first = text.len() - line.trim_start_matches([' ', '\t']).len();
    let cursor = if selected.is_none() { cursor.max(first) } else { cursor };
    let mut around: Vec<Tag> = tags(text).into_iter().filter(|t| t.whole.contains(&cursor)).collect();
    around.sort_by_key(|t| t.whole.len());
    let Some(selected) = selected else {
        let tag = around.into_iter().nth(count.max(1) - 1)?;
        return Some(if whole { tag.whole } else { tag.inner });
    };
    // What is selected may be all that is in a tag; then `it` takes the tag itself.
    let larger = |r: &Range<usize>| r.start <= selected.start && r.end >= selected.end && *r != selected;
    let all = around.into_iter().flat_map(|t| if whole { vec![t.whole] } else { vec![t.inner, t.whole] });
    all.filter(larger).nth(count.max(1) - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_around_the_cursor() {
        let text = r#"<ul class="x"><li>one</li><br/><LI>two</li> a < b <i></ul>"#;
        let get = |cursor, whole, count| tag(text, cursor, None, whole, count).map(|r| &text[r]);
        assert_eq!(get(19, false, 1), Some("one"));
        assert_eq!(get(15, true, 1), Some("<li>one</li>"));
        assert_eq!(get(36, false, 1), Some("two"));
        assert_eq!(get(19, true, 2), Some(text));
        assert_eq!(get(45, true, 1), Some(text));
        assert_eq!(get(19, false, 3), None);
        assert_eq!(tag(text, 19, Some(18..21), false, 1), Some(14..26));
        assert_eq!(tag("a < b", 0, None, false, 1), None);
    }

    #[test]
    fn the_word_that_ctrl_w_deletes() {
        for (text, start) in [("one two", 4), ("one two  ", 4), ("one, ", 3), ("one", 0), ("   ", 0), ("", 0), ("a héé", 2)] {
            assert_eq!(word_before(text), start, "{text:?}");
        }
    }
}
