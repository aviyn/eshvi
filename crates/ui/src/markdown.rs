//! Markdown in LSP popups, laid out like VS Code's hovers: code blocks as
//! plain code in the editor font, highlighted with the colorscheme's colors
//! (no box, no copy button), sections split by thin rules, and the prose
//! rendered by egui_commonmark.

use egui::text::LayoutJob;
use egui::{Color32, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};

use crate::code::{highlight, CodeColors};
use crate::fonts::GridFonts;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// A fenced code block and its language (the fence's info string).
    Code { lang: String, text: String },
    /// A thematic break (`---`).
    Rule,
    Prose(String),
}

/// Split markdown into code blocks, rules and the prose between them.
pub fn split(markdown: &str) -> Vec<Block> {
    fn flush(blocks: &mut Vec<Block>, prose: &mut String) {
        let text = prose.trim();
        if !text.is_empty() {
            blocks.push(Block::Prose(text.to_owned()));
        }
        prose.clear();
    }
    let mut blocks = Vec::new();
    let mut prose = String::new();
    let mut after_blank = true;
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let indented = line.len() - trimmed.len() > 3;
        if let Some((fence, len)) = (!indented).then(|| fence(trimmed)).flatten() {
            flush(&mut blocks, &mut prose);
            let lang = trimmed[len..].split_whitespace().next().unwrap_or("").to_owned();
            let mut code = Vec::new();
            for line in lines.by_ref() {
                let t = line.trim();
                if t.len() >= len && t.chars().all(|c| c == fence) {
                    break;
                }
                code.push(line);
            }
            blocks.push(Block::Code { lang, text: code.join("\n") });
            after_blank = true;
        } else if !indented && after_blank && is_rule(trimmed) {
            // (After a paragraph line, `---` underlines a heading instead.)
            flush(&mut blocks, &mut prose);
            blocks.push(Block::Rule);
        } else {
            prose.push_str(line);
            prose.push('\n');
            after_blank = trimmed.is_empty();
        }
    }
    flush(&mut blocks, &mut prose);
    // No rules at the edges or twice in a row.
    let mut out: Vec<Block> = Vec::with_capacity(blocks.len());
    for b in blocks {
        if b == Block::Rule && out.last().is_none_or(|l| *l == Block::Rule) {
            continue;
        }
        out.push(b);
    }
    if out.last() == Some(&Block::Rule) {
        out.pop();
    }
    out
}

/// A code fence (``` or ~~~, at least 3): its character and length.
fn fence(line: &str) -> Option<(char, usize)> {
    let c = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = line.chars().take_while(|x| *x == c).count();
    (len >= 3 && !(c == '`' && line[len..].contains('`'))).then_some((c, len))
}

fn is_rule(line: &str) -> bool {
    let chars: Vec<char> = line.chars().filter(|c| !c.is_whitespace()).collect();
    chars.len() >= 3 && ['-', '*', '_'].iter().any(|r| chars.iter().all(|c| c == r))
}

/// Markdown split into blocks, with the code laid out once.
pub struct Rendered {
    blocks: Vec<Block>,
    code: Vec<Option<LayoutJob>>,
    cache: CommonMarkCache,
}

/// Lua's language server links its manual through a VS Code command
/// (`command:extension.lua.doc?["en-us/54/manual.html/pdf-string.find"]`),
/// which nothing else can open: the same page on lua.org instead.
fn open_lua_manual_links(markdown: &str) -> String {
    const START: &str = "command:extension.lua.doc?[\"";
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(at) = rest.find(START) {
        let after = &rest[at + START.len()..];
        let Some(end) = after.find("\"]") else { break };
        // "en-us/54/manual.html/pdf-string.find"
        let mut parts = after[..end].splitn(4, '/');
        let (_, version, _, anchor) = (parts.next(), parts.next().unwrap_or(""), parts.next(), parts.next().unwrap_or(""));
        out.push_str(&rest[..at]);
        match version.as_bytes() {
            [major, minor] => out.push_str(&format!(
                "https://www.lua.org/manual/{}.{}/manual.html#{anchor}",
                *major as char, *minor as char
            )),
            _ => out.push_str(&rest[at..at + START.len() + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Links to nothing defined: Rust's intra-doc links (``[`Acquire`]``,
/// `[Vec::new][]`), which rust-analyzer leaves in completion docs, would show
/// with their brackets. Their text alone instead.
fn unlink_undefined_references(markdown: &str) -> String {
    use pulldown_cmark::{BrokenLink, LinkType, Options, Parser};
    let mut spans = Vec::new();
    let callback = |link: BrokenLink| {
        spans.push((link.span, link.link_type));
        None
    };
    Parser::new_with_broken_link_callback(markdown, Options::ENABLE_TABLES, Some(callback)).for_each(drop);
    let mut out = String::with_capacity(markdown.len());
    let mut at = 0;
    for (span, kind) in spans {
        let source = &markdown[span.clone()];
        // `[text]`, `[text][]` (the span leaves its `[]` out) or `[text][label]`.
        let inner = source.strip_prefix('[');
        let (text, end) = match kind {
            LinkType::Collapsed | LinkType::CollapsedUnknown => {
                (inner.and_then(|t| t.strip_suffix(']')), span.end + if markdown[span.end..].starts_with("[]") { 2 } else { 0 })
            }
            LinkType::Shortcut | LinkType::ShortcutUnknown => (inner.and_then(|t| t.strip_suffix(']')), span.end),
            _ => (inner.and_then(|t| t.rfind("][").map(|end| &t[..end])), span.end),
        };
        if let (Some(text), true) = (text, span.start >= at) {
            out.push_str(&markdown[at..span.start]);
            out.push_str(text);
            at = end;
        }
    }
    out.push_str(&markdown[at..]);
    out
}

impl Rendered {
    pub fn new(markdown: &str) -> Self {
        let blocks = split(&unlink_undefined_references(&open_lua_manual_links(markdown)));
        Self { code: vec![None; blocks.len()], blocks, cache: CommonMarkCache::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn show(&mut self, ui: &mut Ui, colors: Option<&dyn CodeColors>, fonts: &GridFonts, fg: Color32) {
        ui.spacing_mut().item_spacing.y = 6.0;
        for (i, block) in self.blocks.iter().enumerate() {
            match block {
                Block::Code { lang, text } => {
                    let job = self.code[i].get_or_insert_with(|| highlight(text, lang, colors, fonts, fg)).clone();
                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
                }
                Block::Rule => {
                    ui.separator();
                }
                Block::Prose(text) => {
                    ui.push_id(i, |ui| CommonMarkViewer::new().show(ui, &mut self.cache, text));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_to_nothing_defined_show_their_text_alone() {
        let doc = "With [`Acquire`] (or stronger) and [Relaxed][] or [it][SeqCst], see [docs].\n\n\
                   `[in code]` and [a link](https://e.com).\n\n```rust\nlet a = [x];\n```\n\n[docs]: https://doc.rust-lang.org\n";
        assert_eq!(
            unlink_undefined_references(doc),
            "With `Acquire` (or stronger) and Relaxed or it, see [docs].\n\n\
             `[in code]` and [a link](https://e.com).\n\n```rust\nlet a = [x];\n```\n\n[docs]: https://doc.rust-lang.org\n"
        );
    }

    fn code(lang: &str, text: &str) -> Block {
        Block::Code { lang: lang.into(), text: text.into() }
    }

    #[test]
    fn lua_manual_links_go_to_lua_org() {
        let md = r#"see [§6.4.1](command:extension.lua.doc?["en-us/54/manual.html/6.4.1"]) and [View documents](command:extension.lua.doc?["en-us/53/manual.html/pdf-string.find"])."#;
        assert_eq!(
            open_lua_manual_links(md),
            "see [§6.4.1](https://www.lua.org/manual/5.4/manual.html#6.4.1) and [View documents](https://www.lua.org/manual/5.3/manual.html#pdf-string.find)."
        );
        // Others, and anything not as expected, stay.
        for same in ["[a](https://x.y)", r#"[a](command:extension.lua.doc?["odd"])"#, "command:extension.lua.doc?[\"cut"] {
            assert_eq!(open_lua_manual_links(same), same);
        }
    }

    #[test]
    fn splits_a_rust_analyzer_hover() {
        let md = "```rust\neshvi::cmdline\n```\n\n```rust\nfn chunk_job(\n    job: &mut LayoutJob,\n)\n```\n\n---\n\nAppend *chunks* to `job`.\n";
        assert_eq!(
            split(md),
            [
                code("rust", "eshvi::cmdline"),
                code("rust", "fn chunk_job(\n    job: &mut LayoutJob,\n)"),
                Block::Rule,
                Block::Prose("Append *chunks* to `job`.".into()),
            ]
        );
    }

    #[test]
    fn rules_headings_and_fences() {
        // A setext heading's underline is not a rule; edge/double rules go.
        assert_eq!(
            split("---\nTitle\n---\n\n***\n___\ntext\n\n---"),
            [Block::Prose("Title\n---".into()), Block::Rule, Block::Prose("text".into())]
        );
        // Tildes, longer fences, an unterminated block, info string words.
        assert_eq!(split("~~~~lua extra\nx = 1\n~~~~"), [code("lua", "x = 1")]);
        assert_eq!(split("````\nhas ``` inside\n````"), [code("", "has ``` inside")]);
        assert_eq!(split("```python\nopen"), [code("python", "open")]);
        // Inline code is not a fence.
        assert_eq!(split("``` a ` b"), [Block::Prose("``` a ` b".into())]);
    }
}
