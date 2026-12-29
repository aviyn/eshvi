//! Patterns: `/`, `?`, `n`, `*`, `gn` and `:s` all search here. A pattern is a Rust regular
//! expression, plus Vim's `\c` and `\C`. Vim's own patterns can become another `Style`.

use std::ops::Range;

use regex::{Regex, RegexBuilder};

use crate::text::Text;

/// What a pattern is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Rust,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Case {
    pub ignore: bool,
    /// Unless there is a capital in the pattern.
    pub smart: bool,
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub regex: Regex,
    /// It has a line break in it, so it is looked for in the whole text. Any other is looked
    /// for line by line: `\s+$` or `[^,]*` don't go on in the next line, as in Vim.
    whole: bool,
}

/// The pattern `source` means, or what is wrong with it.
pub fn compile(source: &str, style: Style, case: Case) -> Result<Pattern, String> {
    let Style::Rust = style;
    let mut ignore = None;
    let mut pattern = String::with_capacity(source.len());
    let (mut whole, mut capital) = (false, false);
    let mut chars = source.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            capital |= c.is_uppercase();
            pattern.push(c);
            continue;
        }
        match chars.next() {
            Some('c') => ignore = Some(true),
            Some('C') => ignore = ignore.or(Some(false)),
            // (Escaped where a pattern ends with it. It means nothing in Rust's.)
            Some('/') => pattern.push('/'),
            Some(next) => {
                whole |= next == 'n';
                pattern.extend(['\\', next]);
            }
            None => pattern.push('\\'),
        }
    }
    let ignore = ignore.unwrap_or(case.ignore && !(case.smart && capital));
    let regex = RegexBuilder::new(&pattern).case_insensitive(ignore).multi_line(true).build().map_err(|e| {
        // Its last line is the reason; those before point at the place, for a fixed font.
        let error = e.to_string();
        let reason = error.lines().last().unwrap_or_default().trim_start_matches("error: ").to_owned();
        with_hint(format!("Not a pattern: {source} ({reason})"), source)
    })?;
    Ok(Pattern { regex, whole })
}

/// A match and what its groups matched, in bytes of the text.
pub struct Match {
    pub range: Range<usize>,
    pub groups: Vec<Option<Range<usize>>>,
}

impl Pattern {
    /// The matches that start in `lines`, in order.
    pub fn matches<'a>(&'a self, text: &'a Text, lines: Range<usize>) -> Box<dyn Iterator<Item = Range<usize>> + 'a> {
        if self.whole {
            let found = self.captures(text, lines);
            return Box::new(found.into_iter().map(|m| m.range));
        }
        Box::new(lines.flat_map(move |line| {
            let start = text.start(line);
            let line = text.line(line);
            let found: Vec<_> = self.regex.find_iter(&line).map(|m| start + m.start()..start + m.end()).collect();
            found
        }))
    }

    /// The same, with their groups.
    pub fn captures(&self, text: &Text, lines: Range<usize>) -> Vec<Match> {
        let found = |part: &str, start: usize| {
            let shift = |m: regex::Match| start + m.start()..start + m.end();
            self.regex
                .captures_iter(part)
                .map(|c| Match { range: shift(c.get(0).expect("the match")), groups: c.iter().map(|g| g.map(shift)).collect() })
                .collect::<Vec<_>>()
        };
        if self.whole {
            let mut all = found(&text.to_text(), 0);
            let within = text.start(lines.start)..if lines.end > text.last_line() { text.len() + 1 } else { text.start(lines.end) };
            all.retain(|m| within.contains(&m.range.start));
            return all;
        }
        lines.flat_map(|line| found(&text.line(line), text.start(line))).collect()
    }

    /// The next match that starts after `from` (before it, if `backward`), and whether that
    /// was past the text's end. With `here`, one that starts at `from` counts.
    pub fn next(&self, text: &Text, from: usize, backward: bool, here: bool) -> Option<(Range<usize>, bool)> {
        // Where the cursor would be for a match: on a character of the line.
        let place = |m: &Range<usize>| {
            let line = text.line_of(m.start);
            let (start, end) = (text.start(line), text.end(line));
            if m.start == end && end > start { text.at(ed_proto::Pos::new(line as u32, (end - start - 1) as u32)) } else { m.start }
        };
        let line = text.line_of(from.min(text.len()));
        let count = text.lines();
        if self.whole {
            let all: Vec<_> = self.matches(text, 0..count).collect();
            let near = |m: &&Range<usize>| if backward { place(m) < from } else { place(m) > from } || (here && place(m) == from);
            let found = if backward { all.iter().rev().find(near) } else { all.iter().find(near) };
            return match found {
                Some(m) => Some((m.clone(), false)),
                None => (if backward { all.last() } else { all.first() }).map(|m| (m.clone(), true)),
            };
        }
        let in_line = |line: usize, near: &dyn Fn(usize) -> bool| {
            let mut found = self.matches(text, line..line + 1).filter(|m| near(place(m)));
            if backward { found.last() } else { found.next() }
        };
        let near = |at: usize| if backward { at < from } else { at > from } || (here && at == from);
        if let Some(m) = in_line(line, &near) {
            return Some((m, false));
        }
        for step in 1..=count {
            let (at, wrapped) = if backward { ((line + count - step) % count, step > line) } else { ((line + step) % count, line + step >= count) };
            if let Some(m) = in_line(at, &|_| true) {
                return Some((m, wrapped));
            }
        }
        None
    }
}

/// `message`, and how to write `pattern` here if it looks like one of Vim's.
pub fn with_hint(message: String, pattern: &str) -> String {
    match from_vim(pattern) {
        None => message,
        Some(None) => format!("{message}. This looks like a Vim pattern, and Rust's have no such thing"),
        Some(Some(rust)) => format!("{message}. This looks like a Vim pattern: here it is {rust}"),
    }
}

/// For a pattern that has something only Vim's have: what it is as Rust's, if it can be.
fn from_vim(vim: &str) -> Option<Option<String>> {
    if !["\\(", "\\|", "\\+", "\\{", "\\zs", "\\ze", "\\@", "\\="].iter().any(|sign| vim.contains(sign)) {
        return None;
    }
    let mut rust = String::new();
    let mut chars = vim.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // Characters in Vim's, signs in Rust's.
            '(' | ')' | '|' | '+' | '?' | '{' | '}' => rust.extend(['\\', c]),
            '\\' => match chars.next() {
                Some(c @ ('(' | ')' | '|' | '+')) => rust.push(c),
                Some('=' | '?') => rust.push('?'),
                Some('{') => {
                    let mut count = String::new();
                    for c in chars.by_ref().take_while(|c| *c != '}') {
                        if c != '\\' {
                            count.push(c);
                        }
                    }
                    let (lazy, count) = count.strip_prefix('-').map_or(("", count.as_str()), |c| ("?", c));
                    match count {
                        "" | "," => rust.push('*'),
                        _ if count.starts_with(',') => rust.push_str(&format!("{{0{count}}}")),
                        _ => rust.push_str(&format!("{{{count}}}")),
                    }
                    rust.push_str(lazy);
                }
                Some('z' | '@') => return Some(None),
                Some(c) => rust.extend(['\\', c]),
                None => rust.push('\\'),
            },
            c => rust.push(c),
        }
    }
    Some(Regex::new(&rust).is_ok().then_some(rust))
}

/// The pattern for the word at `at` or after it in its line, and where the word is: for `*`, and
/// for `g*` if it doesn't have to be a `whole` one.
pub fn word_at(text: &Text, at: usize, whole: bool) -> Option<(String, usize)> {
    let (word, at) = word_under(text, at)?;
    let pattern = if whole && word.starts_with(in_word) { format!(r"\<{word}\>") } else { regex::escape(&word) };
    Some((pattern, at))
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word at `at` or after it in its line, or else what else there is, and where that is.
pub fn word_under(text: &Text, at: usize) -> Option<(String, usize)> {
    let line = text.line_of(at);
    let start = text.start(line);
    let line = text.line(line);
    let run = |of: &dyn Fn(char) -> bool| {
        // From the start of what the cursor is on.
        let mut from = at - start;
        if line[from..].starts_with(of) {
            from = line[..from].rfind(|c| !of(c)).map_or(0, |i| i + line[i..].chars().next().map_or(0, char::len_utf8));
        } else {
            from += line[from..].find(of)?;
        }
        let end = line[from..].find(|c| !of(c)).map_or(line.len(), |i| from + i);
        Some((line[from..end].to_owned(), start + from))
    };
    run(&in_word).or_else(|| run(&|c: char| !c.is_whitespace()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXACT: Case = Case { ignore: false, smart: false };

    fn found(pattern: &str, case: Case, text: &str) -> Vec<String> {
        let text = Text::new(text);
        let pattern = compile(pattern, Style::Rust, case).unwrap();
        let found: Vec<_> = pattern.matches(&text, 0..text.lines()).map(|m| text.slice(m).into_owned()).collect();
        found
    }

    #[test]
    fn case() {
        let smart = Case { ignore: true, smart: true };
        assert_eq!(found("foo", EXACT, "foo Foo FOO"), ["foo"]);
        assert_eq!(found(r"foo\c", EXACT, "foo Foo FOO"), ["foo", "Foo", "FOO"]);
        assert_eq!(found("foo", smart, "foo Foo FOO"), ["foo", "Foo", "FOO"]);
        assert_eq!(found("Foo", smart, "foo Foo FOO"), ["Foo"]);
        assert_eq!(found(r"\Cfoo", smart, "foo Foo FOO"), ["foo"]);
        // An escape's letter is no capital.
        assert_eq!(found(r"foo\W", smart, "foo Foo FOO."), ["foo ", "Foo ", "FOO."]);
    }

    #[test]
    fn a_match_stays_in_its_line() {
        assert_eq!(found(r"\s+$", EXACT, "a  \n\n  b \n"), ["  ", " "]);
        assert_eq!(found("[^,]+", EXACT, "a,b\nc"), ["a", "b", "c"]);
        assert_eq!(found("^.", EXACT, "ab\ncd"), ["a", "c"]);
        assert_eq!(found(r"b\nc", EXACT, "ab\ncd"), ["b\nc"]);
        assert_eq!(found(r"^c", EXACT, "ab\ncd"), ["c"]);
        assert_eq!(found(r"\<a\>", EXACT, "a ab a"), ["a", "a"]);
        assert_eq!(found("src\\/main", EXACT, "src/main"), ["src/main"]);
    }

    #[test]
    fn next_goes_around() {
        let text = Text::new("a b\na");
        let a = compile("a", Style::Rust, EXACT).unwrap();
        assert_eq!(a.next(&text, 0, false, false), Some((4..5, false)));
        assert_eq!(a.next(&text, 4, false, false), Some((0..1, true)));
        assert_eq!(a.next(&text, 0, true, false), Some((4..5, true)));
        assert_eq!(a.next(&text, 4, true, false), Some((0..1, false)));
        assert_eq!(a.next(&text, 4, true, true), Some((4..5, false)));
        assert_eq!(compile("x", Style::Rust, EXACT).unwrap().next(&text, 0, false, false), None);
        // A match at a line's end isn't found again from its last character.
        let end = compile("$", Style::Rust, EXACT).unwrap();
        assert_eq!(end.next(&text, 2, false, false), Some((5..5, false)));
        let only = Text::new("one a");
        assert_eq!(a.next(&only, 4, false, false), Some((4..5, true)));
        assert_eq!(a.next(&only, 4, true, false), Some((4..5, true)));
    }

    #[test]
    fn vims_patterns_get_a_hint() {
        for (vim, rust) in [
            (r"\(foo\|bar\)", "(foo|bar)"),
            (r"a\+", "a+"),
            (r"a\=b", "a?b"),
            (r"a.\{-}b", "a.*?b"),
            (r"a\{2,3}", "a{2,3}"),
            (r"foo(\(x\))", r"foo\((x)\)"),
        ] {
            assert_eq!(from_vim(vim), Some(Some(rust.to_owned())), "{vim}");
        }
        assert_eq!(from_vim(r"foo\zsbar"), Some(None));
        assert_eq!(from_vim(r"foo\@="), Some(None));
        assert_eq!(from_vim(r"\<foo\> \d+ (x|y)"), None);
        let error = compile("foo(", Style::Rust, EXACT).unwrap_err();
        assert!(error.contains("unclosed group"), "{error}");
    }

    #[test]
    fn the_word_for_star() {
        let text = Text::new("  föö-bar +++");
        assert_eq!(word_at(&text, 0, true), Some((r"\<föö\>".into(), 2)));
        assert_eq!(word_at(&text, 0, false), Some(("föö".into(), 2)));
        assert_eq!(word_at(&text, 5, true), Some((r"\<föö\>".into(), 2)));
        assert_eq!(word_at(&text, 7, true), Some((r"\<bar\>".into(), 8)));
        assert_eq!(word_at(&text, 12, true), Some((r"\+\+\+".into(), 12)));
        assert_eq!(word_at(&Text::new(""), 0, true), None);
    }
}
