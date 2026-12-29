//! `TODO`, `FIXME` and their like in comments, which have colors of their own.

use ed_proto::Span;

/// The words, what each is called, and whether it only counts with `:` or `(` after it: those
/// that a sentence can have too.
const WORDS: &[(&str, &str, bool)] = &[
    ("TODO", "comment.todo", false),
    ("FIXME", "comment.error", false),
    ("XXX", "comment.warning", false),
    ("HACK", "comment.warning", false),
    ("FIX", "comment.error", true),
    ("BUG", "comment.error", true),
    ("ISSUE", "comment.error", true),
    ("WARN", "comment.warning", true),
    ("WARNING", "comment.warning", true),
    ("SAFETY", "comment.note", true),
    ("NOTE", "comment.note", true),
    ("INFO", "comment.note", true),
    ("PERF", "comment.note", true),
    ("TEST", "comment.note", true),
];

/// Give those in the comments of a line their names.
pub fn mark(line: &str, spans: &mut Vec<Span>) {
    let is_comment = |s: &Span| s.name.split('.').next() == Some("comment");
    if !spans.iter().any(is_comment) {
        return;
    }
    let mut found: Vec<Span> = Vec::new();
    let part = |c: char| c.is_alphanumeric() || c == '_';
    for (word, name, signed) in WORDS {
        for (at, _) in line.match_indices(word) {
            let (before, after) = (&line[..at], &line[at + word.len()..]);
            if before.ends_with(part) || after.starts_with(part) || (*signed && !after.starts_with([':', '('])) {
                continue;
            }
            let (start, end) = (at as u32, (at + word.len()) as u32);
            if spans.iter().any(|s| is_comment(s) && s.start <= start && end <= s.end) {
                found.push(Span { start, end, name: (*name).into() });
            }
        }
    }
    spans.extend(found);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_in_comments_and_only_whole_words() {
        let marked = |line: &str, comment: std::ops::Range<u32>| {
            let mut spans = vec![Span { start: comment.start, end: comment.end, name: "comment.documentation".into() }];
            mark(line, &mut spans);
            spans[1..].iter().map(|s| (line[s.start as usize..s.end as usize].to_owned(), s.start, s.name.to_string())).collect::<Vec<_>>()
        };
        let one = |word: &str, at, name: &str| vec![(word.to_owned(), at, name.to_owned())];
        assert_eq!(marked("x // TODO later", 2..15), one("TODO", 5, "comment.todo"));
        assert_eq!(marked("TODO // later", 5..13), []);
        assert_eq!(marked("// FIXME(me): it", 0..16), one("FIXME", 3, "comment.error"));
        assert_eq!(marked("// NOTE: it", 0..11), one("NOTE", 3, "comment.note"));
        assert_eq!(marked("// A NOTE on it, TODOS, MY_TODO", 0..31), []);
        assert_eq!(marked("// WARNING: ü TODO", 0..19), [one("TODO", 15, "comment.todo"), one("WARNING", 3, "comment.warning")].concat());
    }
}
