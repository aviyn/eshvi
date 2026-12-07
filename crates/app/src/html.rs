//! The HTML a README uses, turned into Markdown for the preview
//! (`preview.rs`): a small tokenizer and a converter. The subset is
//! comments (hidden), `<br>`, `<p>`/`<div>`/`<center>` with their alignment,
//! `<h1>`-`<h6>`, `<img>`, `<a>`, `<b>`/`<strong>`, `<i>`/`<em>`,
//! `<s>`/`<del>`/`<strike>`, `<code>`/`<kbd>`, `<sub>`/`<sup>` (plain text),
//! `<hr>`, lists, and `<picture>` (its dark or light `<source>`). Other tags
//! are dropped and their text kept; `<script>`, `<style>`, `<iframe>`,
//! `<object>`, `<form>` go with their contents. `<details>` is the preview's
//! (`preview.rs` splits it out before it gets here).

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser};

/// Where a block of HTML sits in the column (from `align=` on its wrapper).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    /// Text between tags, as written (entities not decoded).
    Text(String),
    /// Markdown to keep as it is (the text between inline HTML).
    Raw(String),
    Open { name: String, attrs: Vec<(String, String)> },
    Close(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub range: Range<usize>,
}

impl Token {
    pub fn name(&self) -> Option<&str> {
        match &self.tok {
            Tok::Open { name, .. } | Tok::Close(name) => Some(name),
            _ => None,
        }
    }
}

/// `attrs`' value for `name`, if the tag has it.
pub fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// The tags of `src` and the text between them. Comments and declarations are
/// left out; so are `<script>` and `<style>` with what is in them. A `<` that
/// doesn't start a tag is text.
pub fn tokenize(src: &str) -> Vec<Token> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let (mut i, mut from) = (0, 0);
    let text = |out: &mut Vec<Token>, from: usize, to: usize| {
        if to > from {
            out.push(Token { tok: Tok::Text(src[from..to].to_owned()), range: from..to });
        }
    };
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &src[i..];
        // What the tag is, and how long: None where it isn't one.
        let found: Option<(usize, Option<Tok>)> = if let Some(comment) = rest.strip_prefix("<!--") {
            Some((comment.find("-->").map_or(rest.len(), |e| e + 7), None))
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest.find('>').map(|e| (e + 1, None))
        } else if let Some(r) = rest.strip_prefix("</") {
            let name: String = r.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            match (name.is_empty(), rest.find('>')) {
                (false, Some(e)) => Some((e + 1, Some(Tok::Close(name.to_ascii_lowercase())))),
                _ => None,
            }
        } else {
            open_tag(rest).map(|(len, name, attrs)| {
                if name == "script" || name == "style" {
                    // To its end tag (or the end of the text): raw text, not HTML.
                    let lower = rest.to_ascii_lowercase();
                    let end = lower.find(&format!("</{name}")).and_then(|e| lower[e..].find('>').map(|g| e + g + 1));
                    (end.unwrap_or(rest.len()), None)
                } else {
                    (len, Some(Tok::Open { name, attrs }))
                }
            })
        };
        match found {
            Some((len, tok)) => {
                text(&mut out, from, i);
                if let Some(tok) = tok {
                    out.push(Token { tok, range: i..i + len });
                }
                i += len;
                from = i;
            }
            None => i += 1,
        }
    }
    text(&mut out, from, src.len());
    out
}

/// A tag's attributes: names and values.
type Attrs = Vec<(String, String)>;

/// An open tag at the start of `rest`: its length, lowercase name and
/// attributes (names lowercase, values with their entities decoded).
fn open_tag(rest: &str) -> Option<(usize, String, Attrs)> {
    let b = rest.as_bytes();
    if !b.get(1)?.is_ascii_alphabetic() {
        return None;
    }
    let mut j = 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
        j += 1;
    }
    let name = rest[1..j].to_ascii_lowercase();
    let mut attrs = Vec::new();
    loop {
        while j < b.len() && (b[j].is_ascii_whitespace() || b[j] == b'/') {
            j += 1;
        }
        if b.get(j)? == &b'>' {
            return Some((j + 1, name, attrs));
        }
        let from = j;
        while j < b.len() && !b[j].is_ascii_whitespace() && !matches!(b[j], b'=' | b'>' | b'/') {
            j += 1;
        }
        if j == from {
            // A stray `=`: skip it.
            j += 1;
            continue;
        }
        let key = rest[from..j].to_ascii_lowercase();
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut value = String::new();
        if b.get(j) == Some(&b'=') {
            j += 1;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            match b.get(j)? {
                q @ (b'"' | b'\'') => {
                    let end = rest[j + 1..].find(*q as char)?;
                    value = decode(&rest[j + 1..j + 1 + end]);
                    j += end + 2;
                }
                _ => {
                    let from = j;
                    while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' {
                        j += 1;
                    }
                    value = decode(&rest[from..j]);
                }
            }
        }
        attrs.push((key, value));
    }
}

/// `s` with its character references (`&amp;`, `&#39;`, `&#x27;`) decoded; ones
/// not known stay as written.
pub fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match entity(rest) {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The character `&name;` at the start of `s` stands for, and its length.
fn entity(s: &str) -> Option<(char, usize)> {
    let semi = s.char_indices().take(12).find(|(_, c)| *c == ';')?.0;
    let name = &s[1..semi];
    let c = if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        char::from_u32(code).filter(|c| *c != '\0')?
    } else {
        match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            "copy" => '\u{a9}',
            "reg" => '\u{ae}',
            "trade" => '\u{2122}',
            "hellip" => '\u{2026}',
            "mdash" => '\u{2014}',
            "ndash" => '\u{2013}',
            "middot" => '\u{b7}',
            "bull" => '\u{2022}',
            "laquo" => '\u{ab}',
            "raquo" => '\u{bb}',
            "larr" => '\u{2190}',
            "rarr" => '\u{2192}',
            _ => return None,
        }
    };
    Some((c, semi + 1))
}

/// The alignment a tag asks for (`align=`, `<center>`, `text-align` in `style`), if it does.
pub fn align_of(name: &str, attrs: &[(String, String)]) -> Option<Align> {
    let style: String = attr(attrs, "style").unwrap_or("").to_ascii_lowercase().split_whitespace().collect();
    let word = attr(attrs, "align").map(str::to_ascii_lowercase).unwrap_or_else(|| {
        if name == "center" || style.contains("text-align:center") {
            "center".into()
        } else if style.contains("text-align:right") {
            "right".into()
        } else if style.contains("text-align:left") {
            "left".into()
        } else {
            String::new()
        }
    });
    match word.trim() {
        "center" | "middle" => Some(Align::Center),
        "right" => Some(Align::Right),
        "left" => Some(Align::Left),
        _ => None,
    }
}

/// What an image's address ends with to give its size (HTML `width` and `height` in
/// pixels). egui_commonmark draws an image at its own size and has no way to pass
/// another, so the size travels in the address (`preview::ImageSizer` reads it).
pub const SIZE_MARK: &str = "eshvi-size=";

/// `src` with the size `width` and `height` ask for, if either is a number of pixels.
fn sized(src: &str, width: Option<&str>, height: Option<&str>) -> String {
    let px = |v: Option<&str>| v.and_then(|v| v.trim().trim_end_matches("px").trim().parse::<f32>().ok()).filter(|v| v.is_finite() && *v >= 8.0 && *v <= 10_000.0);
    let (w, h) = (px(width), px(height));
    if w.is_none() && h.is_none() {
        return src.to_owned();
    }
    let part = |v: Option<f32>| v.map_or(String::new(), |v| format!("{}", v.round() as u32));
    let join = if src.contains('#') { '&' } else { '#' };
    format!("{src}{join}{SIZE_MARK}{}x{}", part(w), part(h))
}

/// The width and height an image is asked to be, either missing.
pub type ImageSize = (Option<f32>, Option<f32>);

/// `uri` without a size from `sized`, and the size: width and height, either missing.
pub fn unsized_uri(uri: &str) -> (&str, Option<ImageSize>) {
    let Some(at) = uri.rfind(SIZE_MARK) else { return (uri, None) };
    let Some(base) = uri[..at].strip_suffix(['#', '&']) else { return (uri, None) };
    let Some((w, h)) = uri[at + SIZE_MARK.len()..].split_once('x') else { return (uri, None) };
    (base, Some((w.parse().ok(), h.parse().ok())))
}

/// Tags that open and close around text: matched pairs only are rewritten.
const PAIRED: [&str; 10] = ["a", "b", "strong", "i", "em", "code", "kbd", "s", "del", "strike"];
/// Dropped with what is in them.
const SKIPPED: [&str; 3] = ["iframe", "object", "form"];

/// What a stretch of HTML came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Converted {
    pub markdown: String,
    /// From the first wrapper with an alignment.
    pub align: Align,
}

/// `src` (HTML) as Markdown, its `<picture>`s showing their `dark` or light source.
pub fn to_markdown(src: &str, dark: bool) -> Converted {
    let mut c = convert(&tokenize(src), dark, false);
    end_clean(&mut c.markdown);
    c.markdown = c.markdown.trim_start_matches('\n').to_owned();
    c
}

/// `src` (Markdown) with its inline HTML rewritten as Markdown, if it has any.
/// `cell`: in a table cell, where a `<br>` can't break the line.
pub fn rewrite_inline(src: &str, cell: bool) -> Option<String> {
    if !src.contains('<') {
        return None;
    }
    let mut toks = Vec::new();
    let mut at = 0;
    for (event, range) in Parser::new_ext(src, Options::all()).into_offset_iter() {
        if !matches!(event, Event::InlineHtml(_)) || range.start < at {
            continue;
        }
        let mut end = range.end;
        // A comment over several lines comes in pieces: take it whole.
        if src[range.clone()].starts_with("<!--") && !src[range.clone()].contains("-->") {
            end = src[range.start..].find("-->").map_or(src.len(), |e| range.start + e + 3);
        }
        if range.start > at {
            toks.push(Token { tok: Tok::Raw(src[at..range.start].to_owned()), range: at..range.start });
        }
        for t in tokenize(&src[range.start..end]) {
            toks.push(Token { tok: t.tok, range: range.start + t.range.start..range.start + t.range.end });
        }
        at = end;
    }
    if at == 0 && toks.is_empty() {
        return None;
    }
    if at < src.len() {
        toks.push(Token { tok: Tok::Raw(src[at..].to_owned()), range: at..src.len() });
    }
    Some(convert(&toks, false, cell).markdown)
}

/// A `<picture>`'s sources by the scheme they're for.
#[derive(Default)]
struct Picture {
    dark: Option<String>,
    light: Option<String>,
}

enum Mark {
    Wrap(&'static str),
    Link(Option<String>),
}

struct Frame {
    name: String,
    mark: Mark,
    /// How long the output was after the opening mark: no more, no text.
    len: usize,
}

#[derive(Default)]
struct Conv {
    out: String,
    align: Align,
    dark: bool,
    cell: bool,
    /// Nothing but the mark just opened is before: a space is not kept.
    fresh: bool,
    /// The text of a code span being read, and `<code>`s inside it.
    code: Option<(String, usize)>,
    frames: Vec<Frame>,
    skip: Option<(String, usize)>,
    picture: Option<Picture>,
    heading: bool,
}

fn convert(toks: &[Token], dark: bool, cell: bool) -> Converted {
    let mut paired = vec![false; toks.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        match &t.tok {
            Tok::Open { name, .. } if PAIRED.contains(&name.as_str()) => stack.push(k),
            Tok::Close(name) if PAIRED.contains(&name.as_str()) => {
                if let Some(p) = stack.iter().rposition(|&o| toks[o].name() == Some(name)) {
                    paired[stack[p]] = true;
                    paired[k] = true;
                    stack.truncate(p);
                }
            }
            _ => {}
        }
    }
    let mut c = Conv { dark, cell, ..Conv::default() };
    for (k, t) in toks.iter().enumerate() {
        c.token(&t.tok, paired[k]);
    }
    Converted { markdown: c.out, align: c.align }
}

impl Conv {
    fn token(&mut self, tok: &Tok, paired: bool) {
        if let Some((name, depth)) = &mut self.skip {
            match tok {
                Tok::Open { name: n, .. } if n == name => *depth += 1,
                Tok::Close(n) if n == name => {
                    *depth -= 1;
                    if *depth == 0 {
                        self.skip = None;
                    }
                }
                _ => {}
            }
            return;
        }
        match tok {
            Tok::Text(t) => {
                let t = decode(t);
                match &mut self.code {
                    Some((code, _)) => push_collapsed(code, &t),
                    None => self.text(&t),
                }
            }
            Tok::Raw(r) => match &mut self.code {
                Some((code, _)) => code.push_str(r),
                None => {
                    self.out.push_str(r);
                    self.fresh = false;
                }
            },
            Tok::Open { name, attrs } => self.open(name, attrs, paired),
            Tok::Close(name) => self.close(name, paired),
        }
    }

    fn open(&mut self, name: &str, attrs: &[(String, String)], paired: bool) {
        if let Some((_, depth)) = &mut self.code {
            if paired && matches!(name, "code" | "kbd") {
                *depth += 1;
            }
            return;
        }
        match name {
            "br" => {
                if self.heading || self.cell {
                    self.out.push(' ');
                } else {
                    self.out.push_str("\\\n");
                }
            }
            "hr" => {
                self.block_break();
                self.out.push_str("---");
                self.block_break();
            }
            "p" | "div" | "center" | "summary" | "ul" | "ol" | "table" | "tr" | "blockquote" => {
                self.block_break();
                self.align_from(name, attrs);
            }
            "li" => {
                self.line_break();
                self.out.push_str("- ");
                self.fresh = true;
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.block_break();
                self.align_from(name, attrs);
                self.out.push_str(&"#".repeat(usize::from(name.as_bytes()[1] - b'0')));
                self.out.push(' ');
                self.fresh = true;
                self.heading = true;
            }
            "img" => self.image(attrs),
            "picture" => self.picture = Some(Picture::default()),
            "source" => {
                if let Some(p) = &mut self.picture {
                    let media: String = attr(attrs, "media").unwrap_or("").to_ascii_lowercase().split_whitespace().collect();
                    let url = attr(attrs, "srcset").or(attr(attrs, "src")).and_then(|s| s.split(',').next()).and_then(|s| s.split_whitespace().next());
                    if let Some(url) = url {
                        if media.contains("prefers-color-scheme:dark") {
                            p.dark.get_or_insert_with(|| url.to_owned());
                        } else if media.contains("prefers-color-scheme:light") {
                            p.light.get_or_insert_with(|| url.to_owned());
                        }
                    }
                }
            }
            "td" | "th" => {
                if !self.out.is_empty() && !self.out.ends_with([' ', '\n']) {
                    self.out.push(' ');
                }
            }
            n if SKIPPED.contains(&n) => self.skip = Some((n.to_owned(), 1)),
            "code" | "kbd" if paired => self.code = Some((String::new(), 0)),
            "a" if paired => {
                let href = attr(attrs, "href").filter(|h| !h.trim().is_empty()).map(|h| h.trim().to_owned());
                if href.is_some() {
                    self.out.push('[');
                }
                self.frames.push(Frame { name: "a".into(), mark: Mark::Link(href), len: self.out.len() });
                self.fresh = true;
            }
            "b" | "strong" | "i" | "em" | "s" | "del" | "strike" if paired => {
                let marker = match name {
                    "b" | "strong" => "**",
                    "i" | "em" => "*",
                    _ => "~~",
                };
                self.out.push_str(marker);
                self.frames.push(Frame { name: name.to_owned(), mark: Mark::Wrap(marker), len: self.out.len() });
                self.fresh = true;
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &str, paired: bool) {
        if let Some((_, depth)) = &mut self.code {
            if paired && matches!(name, "code" | "kbd") {
                if *depth > 0 {
                    *depth -= 1;
                } else if let Some((code, _)) = self.code.take() {
                    self.code_span(&code);
                }
            }
            return;
        }
        match name {
            "p" | "div" | "center" | "summary" | "ul" | "ol" | "table" | "tr" | "blockquote" => self.block_break(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.heading = false;
                self.block_break();
            }
            "picture" => self.picture = None,
            "a" | "b" | "strong" | "i" | "em" | "s" | "del" | "strike" if paired => {
                let Some(at) = self.frames.iter().rposition(|f| f.name == name) else { return };
                let frame = self.frames.remove(at);
                self.frames.truncate(at);
                let empty = self.out.len() == frame.len;
                match frame.mark {
                    Mark::Wrap(m) if empty => self.out.truncate(self.out.len() - m.len()),
                    Mark::Link(Some(_)) if empty => self.out.truncate(self.out.len() - 1),
                    Mark::Wrap(m) => self.close_mark(m.to_owned()),
                    Mark::Link(Some(href)) => self.close_mark(format!("]({})", destination(&href))),
                    Mark::Link(None) => {}
                }
            }
            _ => {}
        }
    }

    /// `mark` after the text, moving the spaces that end it past the mark
    /// (Markdown's `**x **` isn't bold).
    fn close_mark(&mut self, mark: String) {
        let kept = self.out.trim_end_matches(' ').len();
        let spaces = self.out.split_off(kept);
        self.out.push_str(&mark);
        self.out.push_str(&spaces);
    }

    fn code_span(&mut self, code: &str) {
        let code = code.trim();
        if code.is_empty() {
            return;
        }
        // A fence one longer than the longest run of backticks inside.
        let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest + 1);
        let pad = if code.starts_with('`') || code.ends_with('`') { " " } else { "" };
        self.out.push_str(&format!("{fence}{pad}{code}{pad}{fence}"));
        self.fresh = false;
    }

    fn align_from(&mut self, name: &str, attrs: &[(String, String)]) {
        if self.align == Align::Left {
            self.align = align_of(name, attrs).unwrap_or_default();
        }
    }

    fn image(&mut self, attrs: &[(String, String)]) {
        let src = attr(attrs, "src").map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
        let chosen = self.picture.as_ref().and_then(|p| if self.dark { p.dark.clone() } else { p.light.clone() });
        let Some(src) = chosen.or(src) else { return };
        let alt: String = attr(attrs, "alt").unwrap_or("").chars().map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
        let alt = alt.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]");
        let src = sized(&src, attr(attrs, "width"), attr(attrs, "height"));
        self.out.push_str(&format!("![{alt}]({})", destination(&src)));
        self.fresh = false;
    }

    /// Text as HTML shows it (runs of white space are one space), made safe
    /// as Markdown.
    fn text(&mut self, t: &str) {
        let mut space = false;
        for c in t.chars() {
            if c.is_ascii_whitespace() {
                space = true;
                continue;
            }
            if space {
                if !(self.out.is_empty() || self.out.ends_with([' ', '\n']) || self.fresh) {
                    self.out.push(' ');
                }
                space = false;
            }
            self.fresh = false;
            let line = self.out.rfind('\n').map_or(0, |n| n + 1);
            let start = line == self.out.len();
            let numbered = !start && c.is_ascii_punctuation() && matches!(c, '.' | ')') && self.out[line..].bytes().all(|b| b.is_ascii_digit());
            if matches!(c, '\\' | '*' | '_' | '[' | ']' | '<' | '>' | '`' | '~' | '&' | '|') || (start && matches!(c, '#' | '-' | '+' | '=')) || numbered {
                self.out.push('\\');
            }
            self.out.push(c);
        }
        if space && !(self.out.is_empty() || self.out.ends_with([' ', '\n'])) && !self.fresh {
            self.out.push(' ');
        }
    }

    /// A new line, if not on one.
    fn line_break(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    /// A blank line before what comes next (none at the start).
    fn block_break(&mut self) {
        self.fresh = true;
        end_clean(&mut self.out);
        if !self.out.is_empty() {
            self.out.push_str("\n\n");
        }
    }
}

/// `s` without the white space and the hard break (`\` before a newline) at its end.
fn end_clean(s: &mut String) {
    loop {
        let kept = s.trim_end_matches([' ', '\n']).len();
        s.truncate(kept);
        // An odd number of backslashes: the last is a break, not an escaped one.
        if s.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1 {
            s.pop();
        } else {
            return;
        }
    }
}

/// `text` added to `out` with its white space collapsed.
fn push_collapsed(out: &mut String, text: &str) {
    let mut space = false;
    for c in text.chars() {
        if c.is_ascii_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space && !out.is_empty() {
        out.push(' ');
    }
}

/// A link or image's address as Markdown: in `<>` when it has spaces or parentheses.
fn destination(url: &str) -> String {
    let url = url.trim().replace('<', "%3C").replace('>', "%3E").replace(['\n', '\r'], "");
    if url.contains([' ', '(', ')']) { format!("<{url}>") } else { url }
}

/// A `<table>` as the preview draws tables: each row's cells as Markdown (one line each),
/// the columns' alignment, and whether the first row is a header (it is in `<thead>` or
/// all `<th>`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub align: Vec<Align>,
    pub rows: Vec<Vec<String>>,
    pub header: bool,
}

/// Tags that make a cell's content blocks of HTML, to be converted as such (else it is
/// Markdown with inline HTML in it).
const BLOCK_TAGS: [&str; 15] = ["p", "div", "center", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6", "table", "blockquote", "pre"];

/// A cell's Markdown with the inline HTML in it rewritten. (A cell that starts with a tag
/// would be a block of HTML on its own: a zero-width space in front makes it text.)
fn inline(src: &str) -> String {
    const LEAD: char = '\u{200b}';
    let lead = format!("{LEAD}{src}");
    let done = rewrite_inline(&lead, true).unwrap_or(lead);
    done.strip_prefix(LEAD).unwrap_or(&done).to_owned()
}

/// A cell's content as one line of Markdown.
fn cell(src: &str) -> String {
    let blocky = tokenize(src).iter().any(|t| matches!(&t.tok, Tok::Open { name, .. } if BLOCK_TAGS.contains(&name.as_str())));
    let md = if blocky { to_markdown(src, false).markdown } else { inline(src) };
    md.replace("\\\n", " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The table `src` holds (from its `<table>` on; what follows its `</table>` is not read).
/// A row with fewer cells than another is left so; `colspan` and `rowspan` are not read;
/// a table inside a cell is flattened into the cell's text; text outside the cells is
/// dropped. A table with no cells is `None`.
pub fn table(src: &str) -> Option<Table> {
    let toks = tokenize(src);
    let mut t = Table::default();
    let (mut depth, mut thead) = (0usize, false);
    // Whether each row is a header, the row being read, and the cell being read: where
    // its content starts and its alignment.
    let mut heads: Vec<bool> = Vec::new();
    let mut row: Option<(bool, Vec<String>)> = None;
    let mut open: Option<(usize, Option<Align>)> = None;
    let mut all_th = true;
    let mut stop = src.len();
    let end_cell = |t: &mut Table, thead: bool, row: &mut Option<(bool, Vec<String>)>, open: &mut Option<(usize, Option<Align>)>, to: usize| {
        if let Some((from, align)) = open.take() {
            let (_, cells) = row.get_or_insert_with(|| (thead, Vec::new()));
            let column = cells.len();
            cells.push(cell(&src[from..to.max(from)]));
            if t.align.len() <= column {
                t.align.resize(column + 1, Align::Left);
                t.align[column] = align.unwrap_or_default();
            } else if let Some(a) = align.filter(|_| t.align[column] == Align::Left) {
                t.align[column] = a;
            }
        }
    };
    let end_row = |t: &mut Table, heads: &mut Vec<bool>, row: &mut Option<(bool, Vec<String>)>, all_th: &mut bool| {
        if let Some((head, cells)) = row.take() {
            if !cells.is_empty() {
                heads.push(head || *all_th);
                t.rows.push(cells);
            }
        }
        *all_th = true;
    };
    for tok in &toks {
        let name = tok.name();
        match (&tok.tok, name) {
            (Tok::Open { .. }, Some("table")) => {
                depth += 1;
                continue;
            }
            (Tok::Close(_), Some("table")) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    stop = tok.range.start;
                    break;
                }
                continue;
            }
            _ if depth != 1 => continue,
            (Tok::Open { .. }, Some("thead")) => thead = true,
            (Tok::Close(_), Some("thead")) => {
                end_cell(&mut t, thead, &mut row, &mut open, tok.range.start);
                end_row(&mut t, &mut heads, &mut row, &mut all_th);
                thead = false;
            }
            (Tok::Open { .. }, Some("tr")) | (Tok::Close(_), Some("tr")) => {
                end_cell(&mut t, thead, &mut row, &mut open, tok.range.start);
                end_row(&mut t, &mut heads, &mut row, &mut all_th);
                if matches!(tok.tok, Tok::Open { .. }) {
                    row = Some((thead, Vec::new()));
                }
            }
            (Tok::Open { attrs, .. }, Some(n @ ("td" | "th"))) => {
                end_cell(&mut t, thead, &mut row, &mut open, tok.range.start);
                all_th &= n == "th";
                open = Some((tok.range.end, align_of(n, attrs)));
            }
            (Tok::Close(_), Some("td" | "th")) => end_cell(&mut t, thead, &mut row, &mut open, tok.range.start),
            _ => {}
        }
    }
    end_cell(&mut t, thead, &mut row, &mut open, stop);
    end_row(&mut t, &mut heads, &mut row, &mut all_th);
    t.header = heads.first().copied().unwrap_or(false);
    (!t.rows.is_empty()).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(html: &str) -> String {
        to_markdown(html, false).markdown
    }

    #[test]
    fn comments_scripts_and_unknown_tags_go_but_text_stays() {
        assert_eq!(md("a <!-- hidden --> b"), "a b");
        assert_eq!(md("a<script>alert('<b>')</script>b<style>p{}</style>"), "ab");
        assert_eq!(md("<span class=x>one</span> <blink>two</blink>"), "one two");
        assert_eq!(md("<iframe src=x>inside <iframe>deep</iframe> more</iframe>after"), "after");
        assert_eq!(md("<form><input name=a>text</form>kept"), "kept");
        assert_eq!(md("1 < 2 and 3 > 2"), "1 \\< 2 and 3 \\> 2");
    }

    #[test]
    fn inline_tags_become_markdown() {
        assert_eq!(md("<b>bold</b> <strong>strong</strong> <i>it</i> <em>em</em>"), "**bold** **strong** *it* *em*");
        assert_eq!(md("<s>a</s><del>b</del><strike>c</strike>"), "~~a~~~~b~~~~c~~");
        assert_eq!(md("<kbd>\u{2318}</kbd> + <kbd>P</kbd> <code>a`b</code>"), "`\u{2318}` + `P` ``a`b``");
        assert_eq!(md("H<sub>2</sub>O x<sup>2</sup>"), "H2O x2");
        assert_eq!(md("<a href=\"https://x.org/a b\">link <b>bold </b></a>"), "[link **bold**](<https://x.org/a b>) ".trim_end());
        assert_eq!(md("one<br>two<br/>three"), "one\\\ntwo\\\nthree");
        assert_eq!(md("<hr>"), "---");
        assert_eq!(md("<b>never closed and <i>x</i>"), "never closed and *x*");
        assert_eq!(md("</b>stray</i>"), "stray");
        assert_eq!(md("<b></b><a href=x></a>after"), "after");
    }

    #[test]
    fn blocks_become_paragraphs_and_headings() {
        assert_eq!(md("<p align=\"center\">one</p><div>two</div>"), "one\n\ntwo");
        assert_eq!(md("<h2 align='center'>Title <i>x</i></h2>text"), "## Title *x*\n\ntext");
        assert_eq!(md("<ul><li>a</li><li>b</li></ul>"), "- a\n- b");
        assert_eq!(md("<p>- not a list<br># nor a heading</p>"), "\\- not a list\\\n\\# nor a heading");
        assert_eq!(md("<p>1. not a list</p>"), "1\\. not a list");
        assert_eq!(md("<h1>a<br>b</h1>"), "# a b");
    }

    #[test]
    fn alignment_comes_from_the_first_wrapper() {
        let a = |s: &str| to_markdown(s, false).align;
        assert_eq!(a("<p align=center>x</p>"), Align::Center);
        assert_eq!(a("<div align=\"right\"><p align=center>x</p></div>"), Align::Right);
        assert_eq!(a("<h3 align=RIGHT>x</h3>"), Align::Right);
        assert_eq!(a("<center>x</center>"), Align::Center);
        assert_eq!(a("<div style=\"text-align: center\">x</div>"), Align::Center);
        assert_eq!(a("<p>x</p>"), Align::Left);
    }

    #[test]
    fn entities_are_decoded() {
        assert_eq!(decode("&amp; &lt;b&gt; &quot;q&quot; &#39;s&#39; &#x41;&#66; &copy; &unknown; &#0; & x"), "& <b> \"q\" 's' AB \u{a9} &unknown; &#0; & x");
        assert_eq!(decode("a&nbsp;b"), "a\u{a0}b");
        assert_eq!(md("a &amp; b &lt;c&gt;"), "a \\& b \\<c\\>");
        // In attributes too.
        assert_eq!(md("<a href=\"x?a=1&amp;b=2\">t</a>"), "[t](x?a=1&b=2)");
    }

    #[test]
    fn attributes_in_any_quote_style_or_none() {
        let t = tokenize("<img src=\"a.png\" alt='A B' width=96 hidden data-x = \"1\">");
        let Tok::Open { name, attrs } = &t[0].tok else { panic!("{t:?}") };
        assert_eq!(name, "img");
        let get = |k: &str| attr(attrs, k);
        assert_eq!((get("src"), get("alt"), get("width"), get("hidden"), get("data-x")), (Some("a.png"), Some("A B"), Some("96"), Some(""), Some("1")));
    }

    #[test]
    fn images_keep_their_alt_and_say_their_size() {
        assert_eq!(md("<img src=\"https://x/a b.png\" alt=\"a [b]\" width=\"96\">"), "![a \\[b\\]](<https://x/a b.png#eshvi-size=96x>)");
        assert_eq!(md("<img src=a.png height=40px>"), "![](a.png#eshvi-size=x40)");
        assert_eq!(md("<img src=a.png width=10 height=20>"), "![](a.png#eshvi-size=10x20)");
        // Any image of several has its own size; a size too small, in percent or not a number is none.
        assert_eq!(md("<img src=a.png width=10><img src=b.png width=300>"), "![](a.png#eshvi-size=10x)![](b.png#eshvi-size=300x)");
        assert_eq!(md("<img src=a.png width=50%><img src=b.png width=2 height=x>"), "![](a.png)![](b.png)");
        // An address with a fragment of its own keeps it.
        assert_eq!(md("<img src=\"a.svg#x\" width=50>"), "![](a.svg#x&eshvi-size=50x)");
        assert_eq!(rewrite_inline("text <img src=a.png width=64> text", false).unwrap(), "text ![](a.png#eshvi-size=64x) text");
        assert_eq!(unsized_uri("file:///a.png#eshvi-size=96x"), ("file:///a.png", Some((Some(96.0), None))));
        assert_eq!(unsized_uri("a.svg#x&eshvi-size=x40"), ("a.svg#x", Some((None, Some(40.0)))));
        assert_eq!(unsized_uri("a.png#eshvi-size=bad"), ("a.png#eshvi-size=bad", None));
        assert_eq!(unsized_uri("a.png"), ("a.png", None));
        assert_eq!(md("<img alt=x>"), "");
    }

    #[test]
    fn a_table_has_its_header_rows_cells_and_alignment() {
        let t = table("<table><thead><tr><th>Name</th><th align=\"right\">Qty</th></tr></thead><tbody><tr><td>*a* <b>b</b></td><td align=center>1</td></tr><tr><td>c<br>d</td><td style=\"text-align: right\">2 &amp; 3</td></tr></tbody></table>").unwrap();
        assert!(t.header);
        assert_eq!(t.rows, [vec!["Name", "Qty"], vec!["*a* **b**", "1"], vec!["c d", "2 &amp; 3"]]);
        // The first cell in a column that says decides.
        assert_eq!(t.align, [Align::Left, Align::Right]);
        let t = table("<table><tr><td align=center>x</td></tr><tr><td align=right>y</td></tr></table>").unwrap();
        assert!(!t.header);
        assert_eq!(t.align, [Align::Center]);
        // A row of `<th>` is a header without a `<thead>`.
        assert!(table("<table><tr><th>a</th></tr><tr><td>b</td></tr></table>").unwrap().header);
        assert!(!table("<table><tr><td>a</td></tr><tr><th>b</th></tr></table>").unwrap().header);
    }

    #[test]
    fn a_table_cell_may_be_markdown_html_or_blocks() {
        let t = table("<table><tr><td>`<b>code</b>` and <kbd>K</kbd></td><td><p>one</p><p>two</p></td><td><ul><li>a</li><li>b</li></ul></td><td><img src=l.png width=20></td></tr></table>").unwrap();
        assert_eq!(t.rows[0], ["`<b>code</b>` and `K`", "one two", "- a - b", "![](l.png#eshvi-size=20x)"]);
        // A table in a cell is its text.
        let t = table("<table><tr><td><table><tr><td>in</td></tr></table></td><td>out</td></tr></table>").unwrap();
        assert_eq!(t.rows, [vec!["in", "out"]]);
    }

    #[test]
    fn malformed_tables_still_make_rows() {
        // colspan is not read; cells and rows not closed end at the next one.
        let t = table("<table><tr><td colspan=2>wide<td>b<tr><td>c<td>d<td>e</table>").unwrap();
        assert_eq!(t.rows, [vec!["wide", "b"], vec!["c", "d", "e"]]);
        // Not closed at all; text between rows is dropped; cells outside a row make one.
        let t = table("<table>stray<tr>x<td>a</td></tr>more<td>b").unwrap();
        assert_eq!(t.rows, [vec!["a"], vec!["b"]]);
        assert_eq!(table("<table></table>"), None);
        assert_eq!(table("<table><tr></tr><tr><td></td></tr></table>").unwrap().rows, [vec![""]]);
        // Stops at its own end.
        assert_eq!(table("<table><tr><td>a</td></tr></table><td>after</td>").unwrap().rows, [vec!["a"]]);
        for s in ["<table", "<table><tr", "</table>", "<td>x</td>", "<table><thead>", "<table></tr></td></th></thead>"] {
            let _ = table(s);
        }
    }

    #[test]
    fn a_picture_shows_its_dark_or_light_source_else_its_img() {
        let html = "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"dark.png 1x, dark2.png 2x\"><source media=\"(prefers-color-scheme: light)\" srcset=\"light.png\"><img src=\"plain.png\" alt=\"logo\"></picture>";
        assert_eq!(to_markdown(html, true).markdown, "![logo](dark.png)");
        assert_eq!(to_markdown(html, false).markdown, "![logo](light.png)");
        let only_dark = "<picture><source media='(prefers-color-scheme:dark)' srcset=d.png><img src=plain.png></picture>";
        assert_eq!(to_markdown(only_dark, true).markdown, "![](d.png)");
        assert_eq!(to_markdown(only_dark, false).markdown, "![](plain.png)");
        // A source with no scheme (a format) is not a choice.
        assert_eq!(to_markdown("<picture><source srcset=a.webp><img src=a.png></picture>", true).markdown, "![](a.png)");
    }

    #[test]
    fn inline_html_in_markdown_is_rewritten_and_code_is_not() {
        let got = rewrite_inline("Press <kbd>\u{2318}</kbd> + <kbd>P</kbd> *now*<br>next `<b>not html</b>` <b>bold</b> x<sup>2</sup>", false).unwrap();
        assert_eq!(got, "Press `\u{2318}` + `P` *now*\\\nnext `<b>not html</b>` **bold** x2");
        assert_eq!(rewrite_inline("only `<b>code</b>` and text", false), None);
        assert_eq!(rewrite_inline("no html here", false), None);
        assert_eq!(rewrite_inline("a<br>b", true).unwrap(), "a b");
        assert_eq!(rewrite_inline("[<img src=\"a.png\" alt=\"x\">](https://l.org) <!-- c\nmore --> end", false).unwrap(), "[![x](a.png)](https://l.org)  end");
        assert_eq!(rewrite_inline("<a href=\"https://x.org\"><img src=\"https://i.org/a.svg\"></a>", false).unwrap(), "[![](https://i.org/a.svg)](https://x.org)");
    }

    #[test]
    fn malformed_input_is_fine() {
        for s in ["<", "<a", "<a href=\"x", "<!--", "<!-- x", "</", "</a", "<b <i>", "&", "&#", "<p align=>", "<img src>", "<a href=\"\">x</a>", "<<>>", "\u{1f600}<b>\u{1f600}</b>"] {
            let _ = md(s);
            let _ = rewrite_inline(s, false);
        }
    }
}
