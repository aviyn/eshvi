//! Filling lines up to a width (`gq` and `gw`): paragraphs, comments and lists.

use unicode_width::UnicodeWidthStr;

use crate::options::Indent;

/// What a comment's line can start with, the longest first. A blank or the line's end follows.
const COMMENTS: &[&str] = &["///", "//!", "//", "--", ";;", ";", "#", "%", ">"];

/// How a line starts: the blanks and the comment's sign with those after it, and what a list's
/// item has before its text.
struct Start<'a> {
    before: &'a str,
    item: &'a str,
    text: &'a str,
}

fn start_of<'a>(line: &'a str, stars: bool, prose: bool) -> Start<'a> {
    let blanks = |text: &str| text.len() - text.trim_start().len();
    let mut at = blanks(line);
    let ends = |rest: &str| rest.is_empty() || rest.starts_with([' ', '\t']);
    let sign = |rest: &str| {
        let own = COMMENTS.iter().copied().filter(|c| !prose || *c == ">").chain(stars.then_some("*"));
        own.into_iter().find(|c| rest.strip_prefix(c).is_some_and(ends))
    };
    while let Some(sign) = sign(&line[at..]) {
        at += sign.len();
        at += blanks(&line[at..]);
        if sign != ">" {
            break;
        }
    }
    let rest = &line[at..];
    let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
    let bullet = match rest.as_bytes().get(digits) {
        Some(b'.' | b')') if (1..=3).contains(&digits) => digits + 1,
        Some(b'-' | b'*' | b'+') if digits == 0 => 1,
        _ => 0,
    };
    let bullet = if bullet > 0 && rest[bullet..].starts_with(' ') { bullet + blanks(&rest[bullet..]) } else { 0 };
    Start { before: &line[..at], item: &rest[..bullet], text: rest[bullet..].trim_end() }
}

/// The blanks before a word, and the word.
type Word<'a> = (&'a str, &'a str);

/// The words of a line. (Two blanks after a full stop stay two, as in Vim.)
fn words(mut text: &str) -> Vec<Word<'_>> {
    let mut words = Vec::new();
    let mut before = " ";
    while !text.is_empty() {
        let (word, rest) = text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()));
        words.push((before, word));
        (before, text) = rest.split_at(rest.len() - rest.trim_start().len());
    }
    words
}

/// `lines` with as many words in each as `width` has room for.
pub fn fill(lines: &[String], width: usize, indent: Indent, path: Option<&str>) -> Vec<String> {
    let kind = path.and_then(|p| p.rsplit_once('.')).map_or("", |(_, e)| e);
    let prose = matches!(kind, "md" | "markdown" | "txt" | "rst" | "");
    let stars = matches!(kind, "c" | "h" | "cc" | "cpp" | "hpp" | "java" | "js" | "jsx" | "ts" | "tsx" | "css" | "scss" | "sv" | "svh" | "v" | "vh" | "go" | "kt" | "swift" | "php" | "cs" | "rs");
    let cells = |text: &str| indent.cells(text) + text.trim_start().width();
    let mut new = Vec::new();
    // The paragraph so far: what its first line and the others start with, and its words.
    let mut paragraph: Option<(String, String, Vec<Word>)> = None;
    let end = |paragraph: &mut Option<(String, String, Vec<Word>)>, new: &mut Vec<String>| {
        let Some((first, rest, words)) = paragraph.take() else { return };
        let (mut line, mut empty) = (first, true);
        for (blanks, word) in words {
            if !empty && cells(&line) + blanks.width() + word.width() > width {
                new.push(std::mem::replace(&mut line, rest.clone()));
                empty = true;
            }
            if !empty {
                line.push_str(blanks);
            }
            line.push_str(word);
            empty = false;
        }
        new.push(line);
    };
    let mut fenced = false;
    for (i, line) in lines.iter().enumerate() {
        let start = start_of(line, stars, prose);
        let fence = start.text.starts_with("```") || start.text.starts_with("~~~");
        // (Code, titles and tables in Markdown stay as they are.)
        let kept = fenced || fence || (prose && (start.text.starts_with("# ") || start.text.starts_with("##") || start.text.starts_with('|')));
        fenced ^= fence;
        if start.text.is_empty() || kept {
            end(&mut paragraph, &mut new);
            new.push(if kept { line.clone() } else { start.before.trim_end().to_owned() });
            continue;
        }
        let same = |p: &(String, String, Vec<Word>)| p.1.trim() == start.before.trim();
        if !start.item.is_empty() || !paragraph.as_ref().is_some_and(same) {
            end(&mut paragraph, &mut new);
            let first = format!("{}{}", start.before, start.item);
            // The next line says how the others start, if it is of the same paragraph.
            let next = lines.get(i + 1).map(|l| start_of(l, stars, prose)).filter(|n| !n.text.is_empty() && n.item.is_empty() && n.before.trim() == start.before.trim());
            let rest = match next {
                Some(next) if start.item.is_empty() || next.before.width() > start.before.width() => next.before.to_owned(),
                _ => format!("{}{}", start.before, " ".repeat(start.item.width())),
            };
            paragraph = Some((first, rest, Vec::new()));
        }
        paragraph.as_mut().expect("it was just made").2.extend(words(start.text));
    }
    end(&mut paragraph, &mut new);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(text: &str, width: usize, path: &str) -> String {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        fill(&lines, width, Indent { tabstop: 4, ..Indent::default() }, Some(path)).join("\n")
    }

    #[test]
    fn paragraphs() {
        assert_eq!(filled("one two three four\nfive\n\n\nsix", 10, "a.txt"), "one two\nthree four\nfive\n\n\nsix");
        assert_eq!(filled("  one two\nthree four", 9, "a.txt"), "  one two\nthree\nfour");
        assert_eq!(filled("averyverylongword b", 5, "a.txt"), "averyverylongword\nb");
        assert_eq!(filled("One.  Two\nthree.  Four", 11, "a.txt"), "One.  Two\nthree.\nFour");
        assert_eq!(filled("日本 語 x", 6, "a.txt"), "日本\n語 x");
    }

    #[test]
    fn comments() {
        assert_eq!(filled("\t// one two three\n\t// four", 17, "a.rs"), "\t// one two\n\t// three four");
        assert_eq!(filled("/// one\n/// two\n///\n// three", 40, "a.rs"), "/// one two\n///\n// three");
        assert_eq!(filled("# one\n# two", 40, "a.py"), "# one two");
        assert_eq!(filled(" * one\n * two", 40, "a.c"), " * one two");
    }

    #[test]
    fn lists_and_what_is_no_text() {
        assert_eq!(filled("- one two three\n- four", 9, "a.md"), "- one two\n  three\n- four");
        assert_eq!(filled("// 1. one two three", 13, "a.rs"), "// 1. one two\n//    three");
        assert_eq!(filled("# One\ntwo\nthree\n```\na\nb\n```\n| a |\n| b |", 40, "a.md"), "# One\ntwo three\n```\na\nb\n```\n| a |\n| b |");
        assert_eq!(filled("> one\n> two", 40, "a.md"), "> one two");
    }
}
