//! The headings of a Markdown file, which are what it defines.

use ed_proto::{Pos, Symbol};
use ed_syntax::Rope;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

const KINDS: [&str; 6] = ["H1", "H2", "H3", "H4", "H5", "H6"];

/// Each with all that is below it, up to the next one of its level or a higher one.
pub fn headings(text: &Rope) -> Vec<Symbol> {
    let source = text.to_string();
    let options = Options::ENABLE_YAML_STYLE_METADATA_BLOCKS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_HEADING_ATTRIBUTES;
    let mut found: Vec<(HeadingLevel, usize, String)> = Vec::new();
    let mut inside = false;
    for (event, range) in Parser::new_ext(&source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                inside = true;
                found.push((level, range.start, String::new()));
            }
            Event::End(TagEnd::Heading(_)) => inside = false,
            Event::Text(part) | Event::Code(part) if inside => found.last_mut().expect("it began").2 += &part,
            Event::SoftBreak | Event::HardBreak if inside => found.last_mut().expect("it began").2.push(' '),
            _ => {}
        }
    }
    found.retain_mut(|(_, _, name)| {
        *name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        !name.is_empty()
    });
    let line_of = |byte: usize| text.byte_to_line(byte);
    let last = text.len_lines() - 1;
    let end_of = |line: usize| {
        let long: usize = text.line(line).chars().filter(|c| !matches!(c, '\n' | '\r')).map(char::len_utf8).sum();
        Pos::new(line as u32, long as u32)
    };
    let mut around: Vec<HeadingLevel> = Vec::new();
    let mut out = Vec::new();
    for (i, (level, byte, name)) in found.iter().enumerate() {
        around.retain(|l| l < level);
        let next = found[i + 1..].iter().find(|(l, ..)| l <= level).map(|(_, byte, _)| line_of(*byte));
        let line = line_of(*byte);
        let start = Pos::new(line as u32, 0);
        // (Two can't be in one line, but in a quote or a list odd things are.)
        let end = end_of(next.map_or(last, |n| n.saturating_sub(1)).max(line));
        out.push(Symbol { name: name.clone(), detail: String::new(), kind: KINDS[*level as usize - 1], start, end, at: start, depth: around.len() });
        around.push(*level);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<(String, &'static str, usize, u32, Pos)> {
        headings(&Rope::from_str(text)).into_iter().map(|s| (s.name, s.kind, s.depth, s.start.line, s.end)).collect()
    }

    #[test]
    fn headings_are_nested_by_their_levels() {
        let found = all("# One\ntext\n### Three *deep*\n## Two `code` ##\nlast\n\n# [Link](x.md)\n");
        let is = |name: &str, kind, depth, line, end: (u32, u32)| (name.to_owned(), kind, depth, line, Pos::new(end.0, end.1));
        assert_eq!(found, [
            is("One", "H1", 0, 0, (5, 0)),
            is("Three deep", "H3", 1, 2, (2, 16)),
            is("Two code", "H2", 1, 3, (5, 0)),
            is("Link", "H1", 0, 6, (7, 0)),
        ]);
    }

    #[test]
    fn code_and_what_is_before_the_text_have_none() {
        let names = |text: &str| all(text).into_iter().map(|h| h.0).collect::<Vec<_>>();
        assert_eq!(names("---\ntitle: x\n---\n\nUnder\nlined\n===\n\n```sh\n# not this\n```\n\n    # nor this\n\n#nor this\n\n#\n"), ["Under lined"]);
        assert_eq!(names(""), [""; 0]);
    }
}
