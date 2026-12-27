//! Code in popups, previews and diffs. How it is colored is each app's own (`CodeColors`):
//! eshvi-n reads it with syntect, eshvi with the tree-sitter grammars its files use.

use std::ops::Range;

use egui::text::{LayoutJob, TextFormat};
use egui::Color32;

use crate::fonts::GridFonts;

/// A colored stretch of a line of highlighted code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub color: Color32,
    pub bold: bool,
    pub italic: bool,
}

/// What colors code.
pub trait CodeColors: Send + Sync {
    /// The spans of `lines` (byte ranges in each line) in the language that a code fence or a
    /// file extension calls `lang`, for the lines in `ranges` (in order); the others are
    /// `None`, and so is all when the language is unknown. `fg` is the plain text color.
    fn spans(&self, lines: &[String], ranges: &[Range<usize>], lang: &str, fg: Color32) -> Option<Vec<Option<Vec<Span>>>>;
}

/// The file's language as its extension (which is how `CodeColors` knows it).
pub fn language(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(_, ext)| ext)
}

/// Code laid out in the editor font, colored when `colors` knows the language; `fg` is the
/// plain text color.
pub fn highlight(code: &str, lang: &str, colors: Option<&dyn CodeColors>, fonts: &GridFonts, fg: Color32) -> LayoutJob {
    let format = |color: Color32, bold: bool, italic: bool| {
        let (font_id, fake_italic) = fonts.font_id(bold, italic);
        TextFormat { font_id, color, italics: fake_italic, ..Default::default() }
    };
    let plain = format(fg, false, false);
    let mut job = LayoutJob::default();
    let lines: Vec<String> = code.split('\n').map(str::to_owned).collect();
    let all = 0..lines.len();
    let spans = colors.and_then(|c| c.spans(&lines, std::slice::from_ref(&all), lang, fg)).unwrap_or_default();
    for (i, line) in lines.iter().enumerate() {
        let mut at = 0;
        for s in spans.get(i).and_then(Option::as_ref).into_iter().flatten() {
            if s.start > at {
                job.append(&line[at..s.start], 0.0, plain.clone());
            }
            job.append(&line[s.start..s.end], 0.0, format(s.color, s.bold, s.italic));
            at = s.end;
        }
        let end = if i + 1 < lines.len() { "\n" } else { "" };
        if at < line.len() || !end.is_empty() {
            job.append(&format!("{}{end}", &line[at..]), 0.0, plain.clone());
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Colors each line's first word, and knows one language.
    struct FirstWord;

    impl CodeColors for FirstWord {
        fn spans(&self, lines: &[String], _: &[Range<usize>], lang: &str, _: Color32) -> Option<Vec<Option<Vec<Span>>>> {
            let word = |l: &String| {
                let start = l.len() - l.trim_start().len();
                let end = start + l.trim_start().split(' ').next().unwrap().len();
                Some(if start < end { vec![Span { start, end, color: Color32::RED, bold: false, italic: false }] } else { vec![] })
            };
            (lang == "x").then(|| lines.iter().map(word).collect())
        }
    }

    #[test]
    fn the_text_is_kept_whole_around_the_spans() {
        let fonts = GridFonts::uninstalled(14.0);
        for code in ["let é = 1;\n  let b\n\nend", "", "one", "\n", "a b\n"] {
            for lang in ["x", "unknown"] {
                let job = highlight(code, lang, Some(&FirstWord), &fonts, Color32::WHITE);
                assert_eq!(job.text, code);
                let red: Vec<&str> = job.sections.iter().filter(|s| s.format.color == Color32::RED).map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0]).collect();
                let words: Vec<&str> = if lang == "x" { code.lines().filter_map(|l| l.split_whitespace().next()).collect() } else { vec![] };
                assert_eq!(red, words, "{code:?} {lang}");
            }
        }
    }
}
