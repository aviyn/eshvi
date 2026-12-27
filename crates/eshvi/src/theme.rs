//! Eshvi's colors: which one each name that `ed-syntax` gives has. (Theme files are to come;
//! this is the one there is.)

use std::ops::Range;
use std::sync::Arc;

use ed_syntax::Languages;
use egui::Color32;
use ui::code::{CodeColors, Span};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub fg: u32,
    pub bold: bool,
    pub italic: bool,
}

const fn fg(fg: u32) -> Style {
    Style { fg, bold: false, italic: false }
}

/// Night: the colors behind the text are `page::editor`'s.
const SYNTAX: [(&str, Style); 27] = [
    ("attribute", fg(0xdbc074)),
    ("boolean", fg(0xf4a261)),
    ("comment", Style { italic: true, ..fg(0x738091) }),
    ("constant", fg(0xf4a261)),
    ("constructor", fg(0xdbc074)),
    ("function", fg(0x719cd6)),
    ("function.builtin", fg(0xc94f6d)),
    ("function.macro", fg(0xc94f6d)),
    ("keyword", fg(0x9d79d6)),
    ("label", fg(0x9d79d6)),
    ("markup.heading", Style { bold: true, ..fg(0x719cd6) }),
    ("markup.italic", Style { italic: true, ..fg(0xcdcecf) }),
    ("markup.link", fg(0x63cdcf)),
    ("markup.raw", fg(0x81b29a)),
    ("markup.strong", Style { bold: true, ..fg(0xcdcecf) }),
    ("module", fg(0x63cdcf)),
    ("number", fg(0xf4a261)),
    ("operator", fg(0xaeafb0)),
    ("property", fg(0x8cafd2)),
    ("punctuation", fg(0xaeafb0)),
    ("string", fg(0x81b29a)),
    ("string.escape", fg(0xf4a261)),
    ("string.regexp", fg(0xf4a261)),
    ("string.special", fg(0x63cdcf)),
    ("tag", fg(0x719cd6)),
    ("type", fg(0xdbc074)),
    ("variable.builtin", fg(0xc94f6d)),
];

/// The style of a name, or of the longest first part of it that has one (`function.macro`,
/// then `function`).
pub fn style(name: &str) -> Option<Style> {
    let mut name = name;
    loop {
        if let Some((_, style)) = SYNTAX.iter().find(|(n, _)| *n == name) {
            return Some(*style);
        }
        name = &name[..name.rfind('.')?];
    }
}

/// Code in popups: read by the grammars that files use, in the theme's colors.
pub struct Colors(pub Arc<Languages>);

impl CodeColors for Colors {
    /// (All of it is read, whatever the `ranges`: a grammar needs what is before them.)
    fn spans(&self, lines: &[String], ranges: &[Range<usize>], lang: &str, _: Color32) -> Option<Vec<Option<Vec<Span>>>> {
        let text = lines.join("\n");
        let found = self.0.highlight(&text, lang)?;
        let mut out = vec![None; lines.len()];
        let (mut start, mut next) = (0, 0);
        for (i, line) in lines.iter().enumerate() {
            let end = start + line.len();
            while found.get(next).is_some_and(|s| s.end <= start) {
                next += 1;
            }
            if ranges.iter().any(|r| r.contains(&i)) {
                let on_line = found[next..].iter().take_while(|s| s.start < end);
                let spans = on_line.filter(|s| s.start.max(start) < s.end.min(end)).filter_map(|s| {
                    let Style { fg, bold, italic } = style(&s.name)?;
                    Some(Span { start: s.start.max(start) - start, end: s.end.min(end) - start, color: ui::renderer::rgb(fg), bold, italic })
                });
                out[i] = Some(spans.collect());
            }
            start = end + 1;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_without_a_style_has_its_first_parts() {
        assert_eq!(style("function.macro"), Some(fg(0xc94f6d)));
        assert_eq!(style("function.method"), style("function"));
        assert_eq!(style("keyword.conditional.ternary"), style("keyword"));
        assert_eq!(style("variable"), None);
        assert_eq!(style("variable.parameter"), None);
        assert!(SYNTAX.is_sorted_by(|a, b| a.0 < b.0));
    }

    #[test]
    fn a_span_over_lines_is_on_each_of_them() {
        let nowhere = std::env::temp_dir().join("eshvi-has-nothing-here");
        let colors = Colors(Arc::new(Languages::new(nowhere.clone(), nowhere)));
        let lines: Vec<String> = ["/* é", "", "end */ fn f() {}", "fn g() {}"].map(String::from).to_vec();
        let first = 0..3;
        let spans = colors.spans(&lines, std::slice::from_ref(&first), "rs", Color32::WHITE).unwrap();
        let on = |i: usize| spans[i].as_ref().map(|s| s.iter().map(|s| (&lines[i][s.start..s.end], s.color, s.italic)).collect::<Vec<_>>());
        let (comment, keyword) = (ui::renderer::rgb(0x738091), ui::renderer::rgb(0x9d79d6));
        assert_eq!(on(0).unwrap(), [("/* é", comment, true)]);
        assert_eq!(on(1).unwrap(), []);
        assert_eq!(on(2).unwrap()[..2], [("end */", comment, true), ("fn", keyword, false)]);
        assert_eq!(on(3), None);
        assert!(colors.spans(&lines, std::slice::from_ref(&first), "klingon", Color32::WHITE).is_none());
    }
}
