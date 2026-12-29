//! Markdown previews: a file's Markdown as a page over a split, its own (in place) or one
//! beside it. Eshvi-n has them from Neovim (`preview.lua`), eshvi from its engine. The text
//! is split into its top-level blocks with their source lines, so the view
//! can follow the cursor: the block holding its line is scrolled to the
//! top when the line changes (else the wheel scrolls freely). Prose is
//! rendered by egui_commonmark, code as in LSP hovers (`markdown.rs`),
//! tables here (egui_commonmark's don't wrap: they scroll sideways).

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::text_selection::LabelSelectionState;
use egui::{Color32, FontId, Pos2, Rect, TextStyle, Ui, UiBuilder, Vec2};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use egui_extras::loaders::{file_loader::FileLoader, gif_loader::GifLoader, image_loader::ImageCrateLoader, webp_loader::WebPLoader};
use lists::PreviewWin;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag};
use ui::code::CodeColors;
use ui::fonts::GridFonts;
use ui::icons::IconTextures;
use ui::popup::PopupTheme;
use ui::style::{self, Chrome};

pub mod doc_access;
mod html;
mod math;
mod mermaid;
mod svg;
pub mod web_images;

use html::Align;

/// What a window's egui needs before its first frame, for images (local files and https).
pub fn install(ctx: &egui::Context) {
    // (`egui_extras::install_image_loaders`, with another one for SVG. The last is asked first.)
    ctx.add_bytes_loader(Arc::new(FileLoader::default()));
    ctx.add_image_loader(Arc::new(ImageCrateLoader::default()));
    ctx.add_image_loader(Arc::new(GifLoader::default()));
    ctx.add_image_loader(Arc::new(WebPLoader::default()));
    ctx.add_image_loader(Arc::new(svg::SvgLoader::default()));
    // (After theirs, so asked first: an `<img width>` is drawn at its size.)
    ctx.add_image_loader(Arc::new(ImageSizer::default()));
    // (Ahead of its file loader: regular files of a sane size only.)
    ctx.add_bytes_loader(Arc::new(ImageFileGuard));
    // (After the guard, so first: it takes https and `[preview] web_images` switches it.)
    ctx.add_bytes_loader(Arc::new(web_images::WebImageLoader::default()));
}

/// Set `ui` up for a page: prose in the UI font at `fonts`' size, headings bold and up to 1.6
/// times it (egui_commonmark sizes them between Body and Heading), bold text further from the
/// background than the rest (`emphasis`). `warning`: the color of a formula that isn't TeX.
pub fn style_page(ui: &mut Ui, theme: &PopupTheme, fonts: &GridFonts, warning: Color32) {
    ui::lsp_popups::style_popup_ui(ui, theme);
    let (mut body, mut heading) = (fonts.sidebar_font_id(false), fonts.sidebar_font_id(true));
    (body.size, heading.size) = (fonts.size, fonts.size * 1.6);
    let style = ui.style_mut();
    style.text_styles.insert(TextStyle::Body, body);
    style.text_styles.insert(TextStyle::Heading, heading);
    // (Code nested in a list or quote is egui_commonmark's: Monospace.)
    style.text_styles.insert(TextStyle::Monospace, FontId::monospace(fonts.size));
    style.visuals.override_text_color = None;
    style.visuals.warn_fg_color = warning;
    style.visuals.widgets.noninteractive.fg_stroke.color = theme.fg;
    style.visuals.widgets.inactive.fg_stroke.color = theme.fg;
    style.visuals.widgets.active.fg_stroke.color = ui::popup::emphasis(theme.fg, theme.bg, 0.35);
}

/// Takes the clicked links `doc_access::link` says the editor handles (files, anchors,
/// missing files) out of egui's output, relative to `dir`, and with `refuse` the
/// refused ones too; web and mail links stay for the OS.
pub fn take_links(ctx: &egui::Context, dir: &std::path::Path, refuse: bool) -> Vec<(String, doc_access::LinkTarget)> {
    use doc_access::{link, LinkTarget};
    let mut taken = Vec::new();
    ctx.output_mut(|o| {
        o.commands.retain(|c| match c {
            egui::OutputCommand::OpenUrl(open) => match link(&open.url, dir) {
                LinkTarget::Web(_) | LinkTarget::Mail(_) => true,
                LinkTarget::Refused(_) if !refuse => true,
                target => {
                    taken.push((open.url.clone(), target));
                    false
                }
            },
            _ => true,
        })
    });
    taken
}

/// The room left and right of the text; the scroll bar is in the right one.
const MARGIN: i8 = 28;

/// A quote's bar, as wide as egui_commonmark draws it (beside a nested table,
/// it continues the quote's).
const QUOTE_BAR: f32 = 3.0;
/// How far in from a quote's top and bottom its bar starts and ends (egui_commonmark's).
const QUOTE_INSET: f32 = 5.0;

/// A block as a piece of a top-level quote split by a table in it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Piece {
    /// The quote's own text (Markdown starting with `>`), drawn with egui_commonmark's bar.
    Text,
    /// A block `nested` in the quote, drawn with our bar.
    Nested,
    Other,
}

impl Piece {
    fn of(block: &Block) -> Self {
        match &block.body {
            _ if block.nest.0.first() == Some(&true) => Piece::Nested,
            Body::Markdown(t) if block.nest.0.is_empty() && t.trim_start().starts_with('>') => Piece::Text,
            _ => Piece::Other,
        }
    }

    /// Whether this piece and the `next` one are the same quote, so their bars join.
    fn joins(self, next: Piece) -> bool {
        matches!((self, next), (Piece::Text, Piece::Nested) | (Piece::Nested, Piece::Text) | (Piece::Nested, Piece::Nested))
    }
}

/// Ahead of egui_extras's `file://` loader, which reads whatever a document names, in
/// full: only what `doc_access::image` allows (a regular file under `IMAGE_MAX`) goes on to
/// it. A README's `![](file:///dev/zero)` (or `../../dev/zero`) read until memory ran
/// out; a FIFO blocked a loader thread for good (CODE_REVIEW_2 M2). Says why in the
/// image's place.
pub struct ImageFileGuard;

impl egui::load::BytesLoader for ImageFileGuard {
    fn id(&self) -> &str {
        "eshvi::ImageFileGuard"
    }

    fn load(&self, _: &egui::Context, uri: &str) -> egui::load::BytesLoadResult {
        match crate::doc_access::image(uri) {
            crate::doc_access::ImageSource::Refused(why) => Err(egui::load::LoadError::Loading(format!("Not shown: {why}"))),
            _ => Err(egui::load::LoadError::NotSupported),
        }
    }

    fn forget(&self, _: &str) {}

    fn forget_all(&self) {}

    fn byte_size(&self) -> usize {
        0
    }
}

/// Draws an image at the size its address asks for (`html::SIZE_MARK`: `<img width height>`),
/// which egui_commonmark can't pass on: it shows an image at the size it loads at. This
/// loads the image as egui_extras's loaders do and gives it that source size (a bitmap
/// keeps its pixels, an SVG is drawn at the width it'll be seen at). Added after theirs, so
/// it is asked first; addresses with no size are none of its business.
///
/// It has loaders of its own because egui keeps its list of loaders locked while one
/// loads: asking the context for the plain address from here would wait for itself.
pub struct ImageSizer {
    loaders: Vec<Box<dyn egui::load::ImageLoader + Send + Sync>>,
}

impl Default for ImageSizer {
    fn default() -> Self {
        Self { loaders: vec![Box::new(WebPLoader::default()), Box::new(svg::SvgLoader::default()), Box::new(GifLoader::default()), Box::new(ImageCrateLoader::default())] }
    }
}

impl egui::load::ImageLoader for ImageSizer {
    fn id(&self) -> &str {
        "eshvi::ImageSizer"
    }

    fn load(&self, ctx: &egui::Context, uri: &str, _: egui::load::SizeHint) -> egui::load::ImageLoadResult {
        use egui::load::{ImagePoll, LoadError, SizeHint};
        let (base, Some((width, height))) = html::unsized_uri(uri) else { return Err(LoadError::NotSupported) };
        let ppp = ctx.pixels_per_point();
        let hint = match (width, height) {
            (Some(w), _) => SizeHint::Width((w * ppp).ceil() as u32),
            (None, Some(h)) => SizeHint::Height((h * ppp).ceil() as u32),
            _ => SizeHint::default(),
        };
        let mut result = Err(LoadError::NotSupported);
        for loader in &self.loaders {
            result = loader.load(ctx, base, hint);
            if !matches!(result, Err(LoadError::NotSupported | LoadError::FormatNotSupported { .. })) {
                break;
            }
        }
        match result? {
            ImagePoll::Pending { size } => Ok(ImagePoll::Pending { size }),
            ImagePoll::Ready { image } => {
                let was = image.source_size;
                let size = match (width, height) {
                    (Some(w), Some(h)) => Vec2::new(w, h),
                    (Some(w), None) => Vec2::new(w, w * was.y / was.x.max(1.0)),
                    (None, Some(h)) => Vec2::new(h * was.x / was.y.max(1.0), h),
                    (None, None) => was,
                };
                let mut image = (*image).clone();
                image.source_size = size;
                Ok(ImagePoll::Ready { image: Arc::new(image) })
            }
        }
    }

    fn forget(&self, uri: &str) {
        let base = html::unsized_uri(uri).0;
        self.loaders.iter().for_each(|l| l.forget(base));
    }

    fn forget_all(&self) {
        self.loaders.iter().for_each(|l| l.forget_all());
    }

    fn end_pass(&self, pass_index: u64) {
        self.loaders.iter().for_each(|l| l.end_pass(pass_index));
    }

    fn byte_size(&self) -> usize {
        self.loaders.iter().map(|l| l.byte_size()).sum()
    }

    fn has_pending(&self) -> bool {
        self.loaders.iter().any(|l| l.has_pending())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Code { lang: String, text: String },
    Markdown(String),
    /// Each row's cells as Markdown, the header (when `header`) first.
    Table { align: Vec<Alignment>, rows: Vec<Vec<String>>, header: bool },
    /// An HTML block as Markdown, once for a light page and once for a dark one (a
    /// `<picture>` has a source for each), placed by its wrapper's `align`.
    Html { light: String, dark: String, align: Align },
    /// The `<summary>` of a `<details>` (the blocks after it, up to its `</details>`,
    /// have it as their `fold`).
    Summary { text: String, open: bool },
}

/// A top-level block and the source lines it spans (1-based). A table in a
/// list item or a quote is a block of its own, `nest`ed as it was there
/// (egui_commonmark would put it on the item's line, or flatten it).
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub lines: Range<usize>,
    pub body: Body,
    pub nest: Nest,
    /// Another piece of the same top-level list or quote as the block before
    /// it (split there by a table in it).
    pub more: bool,
    /// The `Summary` block whose `<details>` this block is in (the innermost); the
    /// block is shown only while that and every one around it is open.
    pub fold: Option<usize>,
    /// Where a wrapper (`<div align="center">`...) that is open around this block, however
    /// many blocks of Markdown it was split from its HTML by, puts it (the innermost
    /// that says; left when none).
    pub align: Align,
}

/// The list items and quotes a block is in, outermost first: `true` for a quote.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Nest(pub Vec<bool>);

impl Nest {
    /// In list items, not quotes: text after its table is still the item's
    /// when indented as far.
    fn only_items(&self) -> bool {
        !self.0.is_empty() && !self.0.contains(&true)
    }

    /// How far right its text goes, as egui_commonmark indents it there, and
    /// where its quotes' bars are: an item's text is 4 spaces in a level, and
    /// 4 points after its bullet; a quote's 10 points right of its bar.
    fn indent(&self, space: f32) -> (f32, Vec<f32>) {
        let (mut x, mut run, mut bars) = (0.0, 0, Vec::new());
        let items = |run: usize| if run > 0 { run as f32 * 4.0 * space + 4.0 } else { 0.0 };
        for &quote in &self.0 {
            if quote {
                x += items(std::mem::take(&mut run));
                bars.push(x);
                x += 10.0;
            } else {
                run += 1;
            }
        }
        (x + items(run), bars)
    }
}

/// A table being read: its columns, rows, depth, and where it is.
struct TableRead {
    align: Vec<Alignment>,
    rows: Vec<Vec<String>>,
    depth: usize,
    nest: Nest,
    start: usize,
}


/// Split Markdown into its top-level blocks. Link reference definitions
/// (`[x]: url`) aren't blocks; they are added to each Markdown block so its
/// links still resolve.
pub fn blocks(text: &str) -> Vec<Block> {
    let line_of = |offset: usize| text[..offset.min(text.len())].matches('\n').count() + 1;
    let refs: String = text
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            l.len() - t.len() < 4 && t.starts_with('[') && t.contains("]:") && !t.starts_with("[^")
        })
        .map(|l| format!("\n{l}"))
        .collect();
    // Markdown from `start` to `end`, if there's any.
    let markdown = |out: &mut Vec<Block>, start: usize, end: usize, nest: Nest| {
        let source = &text[start..end];
        let trimmed = source.trim_end();
        if trimmed.trim_start().is_empty() {
            return;
        }
        let first = start + (source.len() - source.trim_start_matches(['\n', '\r']).len());
        let lines = line_of(first)..line_of(start + trimmed.len().saturating_sub(1)) + 1;
        out.push(Block { lines, body: Body::Markdown(format!("{}{refs}", inline_html(source, false))), nest, more: false, fold: None, align: Align::Left });
    };
    // What follows a table in a list or quote, up to `end`: the item's text
    // that goes on after it (indented as far as its line), there still; then
    // the rest of the list or quote.
    let after_table = |out: &mut Vec<Block>, from: usize, end: usize, column: usize, nest: &Nest| {
        let after = &text[from..end];
        let mut cont = 0;
        for line in after.split_inclusive('\n') {
            let indent = line.len() - line.trim_start_matches(' ').len();
            if !line.trim().is_empty() && (!nest.only_items() || indent < column) {
                break;
            }
            cont += line.len();
        }
        let continued: String = after[..cont].split_inclusive('\n').map(|l| &l[column.min(l.len() - l.trim_start_matches(' ').len())..]).collect();
        if !continued.trim().is_empty() {
            let first = from + (after.len() - after.trim_start_matches(['\n', '\r', ' ']).len());
            let lines = line_of(first)..line_of(from + after[..cont].trim_end().len().saturating_sub(1)) + 1;
            out.push(Block { lines, body: Body::Markdown(format!("{}{refs}", inline_html(&continued, false))), nest: nest.clone(), more: false, fold: None, align: Align::Left });
        }
        markdown(out, from + cont, end, Nest::default());
    };
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut code: Option<(String, String)> = None;
    let mut table: Option<TableRead> = None;
    // In a top-level list or quote: the open items and quotes, where the
    // Markdown not yet a block starts (after a table in it), and the column
    // its item's text is at.
    let mut open: Vec<bool> = Vec::new();
    let mut rest: Option<(usize, usize, Nest)> = None;
    // Where each top-level block's pieces start in `out`.
    let mut firsts: Vec<usize> = Vec::new();
    // Where `<details>` open (the index of the summary's block) and close (how many
    // blocks there were), to give the blocks between them their `fold`.
    let mut folds: Vec<Fold> = Vec::new();
    // Where wrappers (`<div align>`...) open and close the same way.
    let mut wraps: Vec<Wrap> = Vec::new();
    // An HTML block in a list item or a quote: its nest, where it starts and its lines of HTML.
    let mut html: Option<(Nest, usize, String)> = None;
    for (event, range) in Parser::new_ext(text, Options::all()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    firsts.push(out.len());
                    start = range.start;
                    rest = None;
                    open.clear();
                    if let Tag::CodeBlock(kind) = &tag {
                        let lang = match kind {
                            CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_owned(),
                            CodeBlockKind::Indented => String::new(),
                        };
                        code = Some((lang, String::new()));
                    }
                }
                match &tag {
                    Tag::HtmlBlock if depth > 0 && table.is_none() => {
                        let line = text[..range.start].rfind('\n').map_or(0, |n| n + 1);
                        let nest = Nest(open.clone());
                        match rest.take() {
                            Some((from, column, nest)) => after_table(&mut out, from, line, column, &nest),
                            None => markdown(&mut out, start, line, Nest::default()),
                        }
                        // On the line of its item's bullet (`- <details>`): the bullet stays, with
                        // nothing after it (a no-break space), the block under it.
                        let before = &text[line..range.start];
                        if !before.trim_start_matches([' ', '>']).is_empty() {
                            let marker = if before.len() - before.trim_start_matches(' ').len() < 4 { before } else { before.trim_start() };
                            let lines = line_of(line)..line_of(line) + 1;
                            out.push(Block { lines, body: Body::Markdown(format!("{marker}\u{a0}{refs}")), nest: Nest::default(), more: false, fold: None, align: Align::Left });
                        }
                        html = Some((nest, range.start, String::new()));
                    }
                    Tag::Item => open.push(false),
                    Tag::BlockQuote(_) => open.push(true),
                    Tag::Table(align) if table.is_none() => {
                        let nest = Nest(open.clone());
                        if depth > 0 {
                            // What's before it in the list or quote (up to its line,
                            // which a quote's `>` starts).
                            let line = text[..range.start].rfind('\n').map_or(0, |n| n + 1);
                            match rest.take() {
                                Some((from, column, nest)) => after_table(&mut out, from, line, column, &nest),
                                None => markdown(&mut out, start, line, Nest::default()),
                            }
                        }
                        table = Some(TableRead { align: align.clone(), rows: Vec::new(), depth, nest, start: range.start });
                    }
                    Tag::TableHead | Tag::TableRow if table.is_some() => table.as_mut().unwrap().rows.push(Vec::new()),
                    Tag::TableCell if table.as_ref().is_some_and(|t| depth == t.depth + 2) => {
                        if let Some(row) = table.as_mut().and_then(|t| t.rows.last_mut()) {
                            row.push(format!("{}{refs}", cell_markdown(&inline_html(&text[range.clone()], true))));
                        }
                    }
                    _ => {}
                }
                depth += 1;
            }
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                if depth == 0 && matches!(end, pulldown_cmark::TagEnd::HtmlBlock) {
                    let first = out.len();
                    let source = &text[start..range.end];
                    html_blocks(&mut out, &mut folds, &mut wraps, source, &Nest::default(), &|o| line_of(start + o));
                    firsts.extend(first..out.len());
                    continue;
                }
                if matches!(end, pulldown_cmark::TagEnd::HtmlBlock) {
                    if let Some((nest, at, source)) = html.take() {
                        // (The lines of the block's HTML have what the item and the quote add
                        // to them taken off; its first line is where it starts.)
                        let first = line_of(at);
                        html_blocks(&mut out, &mut folds, &mut wraps, &source, &nest, &|o| first + source[..o.min(source.len())].matches('\n').count());
                        // The column the block's line starts at: its item's text.
                        let column = at - text[..at].rfind('\n').map_or(0, |n| n + 1);
                        rest = Some((range.end, column, nest));
                        continue;
                    }
                }
                if matches!(end, pulldown_cmark::TagEnd::Item | pulldown_cmark::TagEnd::BlockQuote(_)) {
                    open.pop();
                }
                if table.as_ref().is_some_and(|t| t.depth == depth) && matches!(end, pulldown_cmark::TagEnd::Table) {
                    let t = table.take().unwrap();
                    let lines = line_of(t.start)..line_of(range.end.saturating_sub(1)) + 1;
                    let nest = t.nest.clone();
                    out.push(Block { lines, body: Body::Table { align: t.align, rows: t.rows, header: true }, nest: t.nest, more: false, fold: None, align: Align::Left });
                    if depth > 0 {
                        // The column the table's line starts at: its item's text.
                        let column = t.start - text[..t.start].rfind('\n').map_or(0, |n| n + 1);
                        rest = Some((range.end, column, nest));
                    }
                    continue;
                }
                if depth == 0 {
                    if let Some((from, column, nest)) = rest.take() {
                        after_table(&mut out, from, range.end, column, &nest);
                        continue;
                    }
                    // (A list's range takes the blank line after it.)
                    let end = start + text[start..range.end].trim_end().len();
                    let lines = line_of(start)..line_of(end.saturating_sub(1)) + 1;
                    let body = match code.take() {
                        Some((lang, text)) => Body::Code { lang, text: text.trim_end_matches('\n').to_owned() },
                        _ => Body::Markdown(format!("{}{refs}", inline_html(&text[start..range.end], false))),
                    };
                    out.push(Block { lines, body, nest: Nest::default(), more: false, fold: None, align: Align::Left });
                }
            }
            Event::Html(t) if html.is_some() => {
                if let Some((_, _, source)) = &mut html {
                    source.push_str(&t);
                }
            }
            Event::Text(t) if depth == 1 => {
                if let Some((_, text)) = &mut code {
                    text.push_str(&t);
                }
            }
            // Rules and the like: blocks without a start and end.
            Event::Rule | Event::Html(_) if depth == 0 => {
                firsts.push(out.len());
                let lines = line_of(range.start)..line_of(range.end.saturating_sub(1)) + 1;
                out.push(Block { lines, body: Body::Markdown(text[range].to_owned()), nest: Nest::default(), more: false, fold: None, align: Align::Left });
            }
            _ => {}
        }
    }
    for (i, block) in out.iter_mut().enumerate() {
        block.more = !firsts.contains(&i);
    }
    // The wrappers: a block is in those opened before it and not closed yet; the
    // innermost one that has an alignment places it.
    let mut open: Vec<(&str, Option<Align>)> = Vec::new();
    let mut events = wraps.iter().peekable();
    for (i, block) in out.iter_mut().enumerate() {
        while let Some(w) = events.next_if(|w| w.at() <= i) {
            let later = |name: &String| wraps.iter().skip_while(|e| *e != w).skip(1).any(|e| matches!(e, Wrap::Close(_, n) if n == name));
            match w {
                Wrap::Open(_, name, align) => open.push((name, *align)),
                Wrap::SoftClose(_, name) if later(name) => {}
                Wrap::Close(_, name) | Wrap::SoftClose(_, name) => {
                    if let Some(p) = open.iter().rposition(|(n, _)| n == name) {
                        open.truncate(p);
                    }
                }
            }
        }
        block.align = open.iter().rev().find_map(|(_, a)| *a).unwrap_or_default();
    }
    // The folds: a block is in the `<details>` opened last and not closed yet.
    let mut open: Vec<usize> = Vec::new();
    for (i, block) in out.iter_mut().enumerate() {
        while let Some(at) = folds.iter().position(|f| *f == Fold::Close(i)) {
            folds.remove(at);
            open.pop();
        }
        block.fold = open.last().copied();
        if folds.contains(&Fold::Open(i)) {
            open.push(i);
        }
    }
    out
}

/// A `<details>` opening (at the summary's block) or closing (before the block that
/// was the next).
#[derive(Clone, Copy, PartialEq)]
enum Fold {
    Open(usize),
    Close(usize),
}

/// A wrapper (`<div>`, `<p>`, `<center>`) opening before the block of that index, with
/// the alignment it asks for, or closing there.
#[derive(Clone, Debug, PartialEq)]
enum Wrap {
    Open(usize, String, Option<Align>),
    Close(usize, String),
    /// The end of the HTML block an unclosed `<p>` was in (a `<p>` ends where the HTML
    /// does, unless a `</p>` comes later).
    SoftClose(usize, String),
}

impl Wrap {
    fn at(&self) -> usize {
        match self {
            Wrap::Open(at, ..) | Wrap::Close(at, _) | Wrap::SoftClose(at, _) => *at,
        }
    }
}

/// Inline HTML in a block's Markdown as Markdown (`<br>`, `<kbd>`, `<img>`...).
fn inline_html(source: &str, cell: bool) -> String {
    html::rewrite_inline(source, cell).unwrap_or_else(|| source.to_owned())
}

const WRAPPERS: [&str; 3] = ["div", "p", "center"];

/// The blocks of an HTML block (`source`; `line_of` gives the line of an offset in it), as
/// `nest`ed: its `<details>` and `</details>` are folds (a `Summary` and the end of the
/// fold), a `<table>` a `Table`, the HTML between them blocks of Markdown. A wrapper that
/// isn't closed in it (its `</div>` is in another HTML block, past Markdown), or has a
/// table in it, is a `Wrap` event instead of going into the block's alignment.
fn html_blocks(out: &mut Vec<Block>, folds: &mut Vec<Fold>, wraps: &mut Vec<Wrap>, source: &str, nest: &Nest, line_of: &dyn Fn(usize) -> usize) {
    use html::Tok;
    let toks = html::tokenize(source);
    // Which wrapper tags are split out: unmatched ones, and matched ones around a table.
    let mut split = vec![false; toks.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (k, t) in toks.iter().enumerate() {
        match (&t.tok, t.name()) {
            (Tok::Open { .. }, Some(n)) if WRAPPERS.contains(&n) => stack.push(k),
            (Tok::Close(n), _) if WRAPPERS.contains(&n.as_str()) => match stack.iter().rposition(|&o| toks[o].name() == Some(n)) {
                Some(p) => {
                    let o = stack[p];
                    if toks[o..k].iter().any(|t| matches!((&t.tok, t.name()), (Tok::Open { .. }, Some("table")))) {
                        split[o] = true;
                        split[k] = true;
                    }
                    stack.truncate(p);
                }
                None => split[k] = true,
            },
            _ => {}
        }
    }
    let mut unclosed_p = 0;
    for o in stack {
        split[o] = true;
        unclosed_p += usize::from(toks[o].name() == Some("p"));
    }
    let block = |body: Body, lines: Range<usize>| Block { lines, body, nest: nest.clone(), more: false, fold: None, align: Align::Left };
    // A stretch of the source as a block, if it comes to anything.
    let flush = |out: &mut Vec<Block>, range: Range<usize>| {
        let part = &source[range.clone()];
        let (light, dark) = (html::to_markdown(part, false), html::to_markdown(part, true));
        if light.markdown.trim().is_empty() && dark.markdown.trim().is_empty() {
            return;
        }
        let first = range.start + (part.len() - part.trim_start().len());
        let last = range.start + part.trim_end().len();
        let lines = line_of(first)..line_of(last.saturating_sub(1)) + 1;
        out.push(block(Body::Html { light: light.markdown, dark: dark.markdown, align: light.align }, lines));
    };
    let (mut from, mut k) = (0, 0);
    while k < toks.len() {
        match (&toks[k].tok, toks[k].name()) {
            (Tok::Open { name, attrs }, _) if split[k] => {
                flush(out, from..toks[k].range.start);
                wraps.push(Wrap::Open(out.len(), name.clone(), html::align_of(name, attrs)));
                from = toks[k].range.end;
                k += 1;
            }
            (Tok::Close(name), _) if split[k] => {
                flush(out, from..toks[k].range.start);
                wraps.push(Wrap::Close(out.len(), name.clone()));
                from = toks[k].range.end;
                k += 1;
            }
            (Tok::Open { .. }, Some("table")) => {
                flush(out, from..toks[k].range.start);
                // To its own end (tables in it are part of it), or the end of the source.
                let mut depth = 0;
                let close = (k..toks.len()).find(|&m| {
                    match (&toks[m].tok, toks[m].name()) {
                        (Tok::Open { .. }, Some("table")) => depth += 1,
                        (Tok::Close(_), Some("table")) => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                let end = close.map_or(source.len(), |m| toks[m].range.end);
                if let Some(t) = html::table(&source[toks[k].range.start..end]) {
                    let align = t
                        .align
                        .iter()
                        .map(|a| match a {
                            Align::Left => Alignment::None,
                            Align::Center => Alignment::Center,
                            Align::Right => Alignment::Right,
                        })
                        .collect();
                    let rows = t.rows.iter().map(|r| r.iter().map(|c| cell_markdown(c)).collect()).collect();
                    let lines = line_of(toks[k].range.start)..line_of(end.saturating_sub(1)) + 1;
                    out.push(block(Body::Table { align, rows, header: t.header }, lines));
                }
                from = end;
                k = close.map_or(toks.len(), |m| m + 1);
            }
            (Tok::Open { attrs, .. }, Some("details")) => {
                flush(out, from..toks[k].range.start);
                let open = html::attr(attrs, "open").is_some();
                // The summary: the first tag after it (if it has one), up to its end.
                let next = (k + 1..toks.len()).find(|&j| !matches!(&toks[j].tok, Tok::Text(t) if t.trim().is_empty()));
                let (text, end, last) = match next.filter(|&j| toks[j].name() == Some("summary")) {
                    Some(j) => {
                        let close = (j + 1..toks.len()).find(|&m| matches!(&toks[m].tok, Tok::Close(n) if n == "summary"));
                        let inner_end = close.map_or(source.len(), |m| toks[m].range.start);
                        let end = close.map_or(source.len(), |m| toks[m].range.end);
                        (html::to_markdown(&source[toks[j].range.end..inner_end], false).markdown, end, close.unwrap_or(toks.len() - 1))
                    }
                    None => ("Details".to_owned(), toks[k].range.end, k),
                };
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let lines = line_of(toks[k].range.start)..line_of(end.saturating_sub(1)) + 1;
                folds.push(Fold::Open(out.len()));
                out.push(block(Body::Summary { text, open }, lines));
                from = end;
                k = last + 1;
            }
            (Tok::Close(_), Some("details")) => {
                flush(out, from..toks[k].range.start);
                folds.push(Fold::Close(out.len()));
                from = toks[k].range.end;
                k += 1;
            }
            _ => k += 1,
        }
    }
    flush(out, from..source.len());
    for _ in 0..unclosed_p {
        wraps.push(Wrap::SoftClose(out.len(), "p".into()));
    }
}

/// A cell's source, to be parsed on its own: what would start a block
/// there (`# x`, `- x`, `1. x`, `---`) is escaped, being text in a cell.
fn cell_markdown(source: &str) -> String {
    let mut cell = source.trim().replace("\\|", "|");
    let inline = cell.is_empty() || matches!(Parser::new_ext(&cell, Options::all()).next(), Some(Event::Start(Tag::Paragraph)));
    if !inline {
        if let Some(mark) = cell.find(|c: char| c.is_ascii_punctuation()) {
            cell.insert(mark, '\\');
        }
    }
    cell
}

/// A cell's width on one line, and that of its longest word.
fn cell_widths(ui: &Ui, cell: &str, font: &FontId) -> (f32, f32) {
    let code = TextStyle::Monospace.resolve(ui.style());
    let width = |text: &str, font: &FontId| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size().x;
    let (mut line, mut word) = (0.0f32, 0.0f32);
    for event in Parser::new_ext(cell, Options::all()) {
        let (text, font) = match &event {
            Event::Text(t) => (t, font),
            Event::Code(t) => (t, &code),
            _ => continue,
        };
        line += width(text, font);
        for w in text.split_whitespace() {
            word = word.max(width(w, font));
        }
    }
    (line, word)
}

/// Columns in `room`, as a browser does: as wide as their text when that
/// fits; else each gets its longest word, and shares what's left by how much
/// more it would like. A word over an equal share (a URL) doesn't count as
/// more than that: it breaks, and the other columns keep theirs.
fn column_widths(natural: &[f32], least: &[f32], room: f32) -> Vec<f32> {
    let total: f32 = natural.iter().sum();
    if total <= room {
        return natural.to_vec();
    }
    let fair = room / natural.len() as f32;
    let least: Vec<f32> = least.iter().map(|l| l.min(fair)).collect();
    let floor: f32 = least.iter().sum();
    let share = (room - floor) / (total - floor);
    natural.iter().zip(&least).map(|(n, l)| l + (n - l) * share).collect()
}

/// A table in the width there is, its cells wrapping, with lines between its
/// rows and a bold header (as VS Code's preview). Returns where it went.
fn show_table(ui: &mut Ui, viewer: impl Fn() -> CommonMarkViewer<'static>, cache: &mut CommonMarkCache, align: &[Alignment], rows: &[Vec<String>], header: bool) -> Rect {
    let pad = Vec2::new(f32::from(ui::style::POPUP_PAD.left), f32::from(ui::style::POPUP_PAD.top));
    let body = TextStyle::Body.resolve(ui.style());
    let mut bold = TextStyle::Heading.resolve(ui.style());
    bold.size = body.size;
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    // (A little over: a cell that fits mustn't wrap on rounding.)
    let slack = pad.x * 2.0 + 2.0;
    let (mut natural, mut least) = (vec![slack; columns], vec![slack; columns]);
    let mut lines = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let font = if r == 0 && header { &bold } else { &body };
        let mut in_row = Vec::with_capacity(row.len());
        for (c, cell) in row.iter().enumerate() {
            let (line, word) = cell_widths(ui, cell, font);
            natural[c] = natural[c].max(line + slack);
            least[c] = least[c].max(word + slack);
            in_row.push(line);
        }
        lines.push(in_row);
    }
    let widths = column_widths(&natural, &least, ui.available_width());
    let origin = ui.cursor().min;
    let right = origin.x + widths.iter().sum::<f32>();
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    let mut y = origin.y;
    for (r, row) in rows.iter().enumerate() {
        let mut x = origin.x;
        let mut bottom = y + pad.y * 2.0 + ui.text_style_height(&TextStyle::Body);
        for (c, cell) in row.iter().enumerate() {
            let room = widths[c] - pad.x * 2.0;
            let free = (room - lines[r][c]).max(0.0);
            let shift = match align.get(c) {
                Some(Alignment::Right) => free,
                Some(Alignment::Center) => free / 2.0,
                _ => 0.0,
            };
            let place = Rect::from_min_size(Pos2::new(x + pad.x + shift, y + pad.y), Vec2::new(room - shift, f32::INFINITY));
            let mut ui = ui.new_child(UiBuilder::new().id_salt((r, c)).max_rect(place));
            if r == 0 && header {
                let style = ui.style_mut();
                style.text_styles.insert(TextStyle::Body, bold.clone());
                style.visuals.widgets.noninteractive.fg_stroke.color = style.visuals.widgets.active.fg_stroke.color;
                style.visuals.widgets.inactive.fg_stroke.color = style.visuals.widgets.active.fg_stroke.color;
            }
            viewer().show(&mut ui, cache, cell);
            bottom = bottom.max(ui.min_rect().max.y + pad.y);
            x += widths[c];
        }
        if r + 1 < rows.len() {
            ui.painter().hline(origin.x..=right, bottom, stroke);
        }
        y = bottom;
    }
    let rect = Rect::from_min_max(origin, Pos2::new(right, y));
    ui.advance_cursor_after_rect(rect);
    rect
}

/// What `add` draws, `align`ed in the column. Returns where it went.
///
/// egui_commonmark's paragraphs fill the line, so what the content measures is
/// the shapes it painted: a centered block is drawn where the last frame's
/// measure put it, and moves (once, with a repaint) when that changes, as when
/// an image has loaded.
fn aligned(ui: &mut Ui, align: Align, add: impl FnOnce(&mut Ui)) -> Rect {
    let room = ui.available_rect_before_wrap();
    let full = room.width();
    let id = ui.make_persistent_id("eshvi-html");
    let offset = match align {
        Align::Left => 0.0,
        _ => ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0).clamp(0.0, (full - 1.0).max(0.0)),
    };
    let mut at = room;
    at.min.x += offset;
    let from = next_shape(ui);
    let mut child = ui.new_child(UiBuilder::new().max_rect(at).layout(*ui.layout()));
    add(&mut child);
    if align != Align::Left {
        // The ink of what was painted since `from`: where it is in the room it had.
        let layer = ui.layer_id();
        let ink = ui.ctx().graphics(|g| {
            g.get(layer).map_or(Rect::NOTHING, |l| {
                l.all_entries().skip(from).map(|e| e.shape.visual_bounding_rect()).filter(|r| r.is_positive() && r.is_finite()).fold(Rect::NOTHING, |a, r| a.union(r))
            })
        });
        if ink.is_positive() {
            let inside = ink.min.x - at.min.x;
            let target = match align {
                Align::Center => (full - ink.width()) / 2.0,
                _ => full - ink.width(),
            } - inside;
            // (A little in from the right edge: the text mustn't wrap on rounding.)
            let target = if align == Align::Right { target - 2.0 } else { target }.max(0.0);
            if (target - offset).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(id, target));
                ui.ctx().request_repaint();
            }
        }
    }
    let used = child.min_rect();
    let rect = Rect::from_min_max(Pos2::new(room.min.x, used.min.y), Pos2::new(room.min.x + full.max(used.width()), used.max.y));
    ui.advance_cursor_after_rect(rect);
    rect
}

/// An HTML block's Markdown, `align`ed in the column.
fn show_html(ui: &mut Ui, markdown: &str, align: Align, viewer: impl Fn() -> CommonMarkViewer<'static>, cache: &mut CommonMarkCache) -> Rect {
    aligned(ui, align, |ui| {
        viewer().show(ui, cache, markdown);
    })
}

/// A `<details>`' summary: a chevron (as the tree views') and the text, a click
/// anywhere on the row opening or closing it. Returns where it went, and whether it was clicked.
fn show_summary(ui: &mut Ui, text: &str, open: bool, viewer: impl Fn() -> CommonMarkViewer<'static>, cache: &mut CommonMarkCache) -> (Rect, bool) {
    const GAP: f32 = 18.0;
    let room = ui.available_rect_before_wrap();
    let mut inner = room;
    inner.min.x = (room.min.x + GAP).min(room.max.x);
    let line = ui.text_style_height(&TextStyle::Body);
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(*ui.layout()));
    viewer().show(&mut child, cache, text);
    let row = Rect::from_min_max(room.min, Pos2::new(room.max.x, child.min_rect().max.y.max(room.min.y + line)));
    ui.advance_cursor_after_rect(row);
    let resp = ui.interact(row, ui.make_persistent_id("eshvi-summary"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let color = if resp.hovered() { ui.visuals().widgets.active.fg_stroke.color } else { ui.visuals().widgets.noninteractive.fg_stroke.color };
    ui::explorer_view::paint_chevron(ui.painter(), Pos2::new(room.min.x + 7.0, room.min.y + line / 2.0 + 1.0), open, color);
    (row, resp.clicked())
}

/// A block drawn by `add` where it was nested (a list item, a quote): moved
/// right as far as egui_commonmark moves the item's text, with the quotes'
/// bars at its left. Returns where it went.
fn nested(ui: &mut Ui, nest: &Nest, add: impl FnOnce(&mut Ui) -> Rect) -> Rect {
    if nest.0.is_empty() {
        return add(ui);
    }
    let body = TextStyle::Body.resolve(ui.style());
    let space = ui.fonts_mut(|f| f.glyph_width(&body, ' '));
    let (indent, bars) = nest.indent(space);
    let mut room = ui.available_rect_before_wrap();
    let left = room.min.x;
    room.min.x = (left + indent).min(room.max.x);
    let mut child = ui.new_child(UiBuilder::new().max_rect(room).layout(*ui.layout()));
    let rect = add(&mut child);
    let used = child.min_rect().union(rect);
    let color = ui.visuals().weak_text_color();
    for x in bars {
        // (As egui_commonmark's, in from the ends.)
        ui.painter().vline(left + x, used.min.y + QUOTE_INSET..=used.max.y - QUOTE_INSET, egui::Stroke::new(QUOTE_BAR, color));
    }
    let whole = Rect::from_min_max(Pos2::new(left, used.min.y), used.max);
    ui.advance_cursor_after_rect(whole);
    whole
}

/// A previewed buffer: its blocks, code laid out once.
struct Doc {
    text: String,
    blocks: Vec<Block>,
    code: Vec<Option<LayoutJob>>,
    cache: CommonMarkCache,
    /// Whether each `Summary` block's `<details>` is open (false for the rest).
    open: Vec<bool>,
    /// What a click set, by the summary's text and which of that text it is, so an edit
    /// (which splits the text again) keeps the folds as they were left.
    toggled: HashMap<(String, usize), bool>,
}

/// A `Summary` block's key in `Doc::toggled`.
fn fold_key(blocks: &[Block], i: usize) -> Option<(String, usize)> {
    let Body::Summary { text, .. } = &blocks[i].body else { return None };
    let before = blocks[..i].iter().filter(|b| matches!(&b.body, Body::Summary { text: t, .. } if t == text)).count();
    Some((text.clone(), before))
}

/// Whether block `i` is folded away: some `<details>` it is in is closed.
fn hidden(blocks: &[Block], open: &[bool], i: usize) -> bool {
    let mut at = blocks[i].fold;
    // (A fold is always an earlier block; the count is a stop for bad data.)
    for _ in 0..blocks.len() {
        match at {
            Some(f) if !open[f] => return true,
            Some(f) => at = blocks[f].fold,
            None => return false,
        }
    }
    false
}

/// Whether the wheel only goes on by itself: nobody turned it in this frame, nor moved
/// their fingers on a trackpad.
fn coasts(input: &egui::InputState) -> bool {
    !input.events.iter().any(|e| {
        matches!(e, egui::Event::MouseWheel { phase: egui::TouchPhase::Move, source, .. } if *source != egui::MouseWheelSource::Momentum)
    })
}

#[derive(Default)]
pub struct Previews {
    /// This tab page's preview windows.
    pub wins: Vec<PreviewWin>,
    docs: HashMap<i64, Doc>,
    /// The source line each window last scrolled to.
    scrolled: HashMap<i64, usize>,
    /// The windows that went after the cursor since the wheel was last turned: what is
    /// left of that turn no longer moves them (`coasts`).
    followed: HashSet<i64>,
    /// What each window shows, as the scroll bar wants it (`viewport`).
    views: HashMap<i64, (i64, i64, i64)>,
    /// Where the scroll bar was dragged to, for the next draw.
    goto: HashMap<i64, f32>,
    /// The source line at the top of a preview the user scrolled (with the wheel
    /// or the scroll bar, not the cursor moving it), and its buffer, until read.
    scrolled_top: Option<(i64, usize)>,
    /// The size, text color and syntax theme the code in `docs` was laid out with (it is
    /// again when one changes: a zoom, a new colorscheme or 'background').
    code_key: (f32, Color32, usize),
    /// The shapes each window's blocks were last drawn as (in its layer).
    drawn: HashMap<i64, Vec<Range<usize>>>,
    /// The window the mouse was pressed in, while it is down.
    pressed_in: Option<i64>,
}

impl Previews {
    /// (Texts stay: Neovim sends one again only when it changed.)
    pub fn set_wins(&mut self, wins: Vec<PreviewWin>) {
        self.scrolled.retain(|w, _| wins.iter().any(|p| p.win == *w));
        self.followed.retain(|w| wins.iter().any(|p| p.win == *w));
        self.views.retain(|w, _| wins.iter().any(|p| p.win == *w));
        self.drawn.retain(|w, _| wins.iter().any(|p| p.win == *w));
        self.wins = wins;
    }

    /// The preview's part in view, for its window's scroll bar: its first
    /// pixel, the one after its last, and its height. The window's own
    /// viewport is that of the text behind the preview.
    pub fn viewport(&self, win: i64) -> Option<(i64, i64, i64)> {
        self.views.get(&win).copied()
    }

    /// The scroll bar moved: show from pixel `top` on.
    pub fn scroll_to(&mut self, win: i64, top: i64) {
        self.goto.insert(win, top as f32);
    }

    /// The buffer and source line a user's scroll left at the top of its
    /// preview, once.
    pub fn take_scrolled(&mut self) -> Option<(i64, usize)> {
        self.scrolled_top.take()
    }

    pub fn set_text(&mut self, buf: i64, text: &str) {
        let blocks = blocks(text);
        let toggled = self.docs.remove(&buf).map(|d| d.toggled).unwrap_or_default();
        let open = (0..blocks.len())
            .map(|i| match (&blocks[i].body, fold_key(&blocks, i)) {
                (Body::Summary { open, .. }, Some(key)) => toggled.get(&key).copied().unwrap_or(*open),
                _ => false,
            })
            .collect();
        let doc = Doc { text: text.to_owned(), code: vec![None; blocks.len()], blocks, cache: CommonMarkCache::default(), open, toggled };
        self.docs.insert(buf, doc);
    }

    pub fn win(&self, win: i64) -> Option<&PreviewWin> {
        self.wins.iter().find(|p| p.win == win)
    }

    /// The search's match under the cursor, as drawn last in window `win`:
    /// the shapes of its block, and which of the drawn `text`s there it is
    /// (as many come before it in the block's source).
    pub fn current_match(&self, win: i64) -> Option<(Range<usize>, usize, String)> {
        let p = self.win(win)?;
        let m = p.search.as_ref()?.current.as_ref()?;
        let doc = self.docs.get(&p.buf)?;
        let i = doc.blocks.iter().position(|b| b.lines.contains(&m.line))?;
        let line_at = |line: usize| -> Option<usize> {
            match line {
                1 => Some(0),
                _ => doc.text.match_indices('\n').nth(line - 2).map(|(at, _)| at + 1),
            }
        };
        let source = doc.text.get(line_at(doc.blocks[i].lines.start)?..line_at(m.line)? + m.col)?;
        let nth = source.matches(m.text.as_str()).count();
        Some((self.drawn.get(&win)?.get(i)?.clone(), nth, m.text.clone()))
    }

    /// Draw window `win`'s preview in `rect` (`ui` is already there).
    /// `scrolls`: false while something else is drawn over the pointer.
    /// `fonts` carries the preview's size (`[preview] font_size`, zoomed).
    pub fn show(&mut self, ui: &mut Ui, win: i64, theme: Option<&Arc<dyn CodeColors>>, fonts: &GridFonts, fg: Color32, scrolls: bool, chrome: &Chrome, icons: &mut IconTextures) {
        let Some(p) = self.win(win).cloned() else { return };
        let key = (fonts.size, fg, theme.map_or(0, |t| Arc::as_ptr(t).cast::<()>() as usize));
        if self.code_key != key {
            self.code_key = key;
            for doc in self.docs.values_mut() {
                doc.code.iter_mut().for_each(|c| *c = None);
            }
        }
        let Some(doc) = self.docs.get_mut(&p.buf) else { return };
        // Images by paths relative to the file (`![](assets/a.png)`).
        let base = image_base(&p.path);
        // Scroll to the cursor's block when its line changed.
        let follow = self.scrolled.get(&win) != Some(&p.line);
        self.scrolled.insert(win, p.line);
        let target = doc.blocks.iter().rposition(|b| b.lines.start <= p.line);
        // The window's scroll bar is the one (`paint_scrollbars`): its drags
        // come through `scroll_to`.
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("eshvi-preview", win))
            .auto_shrink([false, false])
            .scroll_source(if scrolls { egui::scroll_area::ScrollSource::MOUSE_WHEEL } else { egui::scroll_area::ScrollSource::NONE })
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        // The wheel over it, or the scroll bar dragged: the user's scroll.
        let hovered = scrolls && ui.rect_contains_pointer(ui.max_rect());
        // (egui gives up going to a block when the wheel moves the page in any frame of it,
        // and a turn of the wheel lasts for several.)
        if follow {
            self.followed.insert(win);
        } else if hovered && !ui.input(coasts) {
            self.followed.remove(&win);
        }
        if hovered && self.followed.contains(&win) {
            ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
        }
        let mut by_user = hovered && ui.input(|i| i.smooth_scroll_delta.y != 0.0);
        if let Some(top) = self.goto.remove(&win) {
            area = area.vertical_scroll_offset(top);
            by_user = true;
        }
        // Text selected by dragging off the top or bottom: the page scrolls along.
        let selected = ui.ctx().with_plugin::<LabelSelectionState, _>(|s| s.has_selection()).unwrap_or(false);
        let (pressed, down, pos, origin) =
            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos(), i.pointer.press_origin()));
        if pressed && scrolls && origin.is_some_and(|at| ui.clip_rect().contains(at)) {
            self.pressed_in = Some(win);
        } else if (pressed || !down) && self.pressed_in == Some(win) {
            self.pressed_in = None;
        }
        let drag = match pos {
            Some(pos) if selected && self.pressed_in == Some(win) => ui::scrollbar::drag_scroll(pos, ui.clip_rect(), ui.text_style_height(&egui::TextStyle::Body)),
            _ => 0.0,
        };
        // (No further than the page goes: it would spring back.)
        let (top, bottom, height) = self.views.get(&win).copied().unwrap_or_default();
        let drag = drag.clamp(-top as f32, (height - bottom).max(0) as f32);
        by_user |= drag != 0.0;
        // Dark by the page's own background (the window's, which `extreme_bg_color` is).
        let bg = ui.visuals().extreme_bg_color;
        let dark = (0.299 * f32::from(bg.r()) + 0.587 * f32::from(bg.g()) + 0.114 * f32::from(bg.b())) < 128.0;
        let mut ends = Vec::with_capacity(doc.blocks.len());
        let mut drawn = Vec::with_capacity(doc.blocks.len());
        let viewer = || CommonMarkViewer::new().default_implicit_uri_scheme(base.clone()).render_math_fn(Some(&crate::math::show));
        // Each Mermaid block's diagram, as far as it is drawn (it is asked for, once, here).
        let colors = crate::mermaid::Colors::new(ui.visuals().code_bg_color, fg, chrome.accent);
        let diagrams: Vec<crate::mermaid::Poll> = doc
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| match &b.body {
                Body::Code { lang, text } if lang.eq_ignore_ascii_case("mermaid") && !hidden(&doc.blocks, &doc.open, i) => crate::mermaid::poll(ui.ctx(), text, colors),
                _ => crate::mermaid::Poll::Pending,
            })
            .collect();
        let (from, mut view) = ((next_shape(ui), widgets(ui)), ui.clip_rect());
        let shown = area.show(ui, |ui| {
            // egui skips the text out of view, and drops a selection with an end in it: with one,
            // all is drawn, and cut to the view after (`cut_to`).
            view = ui.clip_rect();
            if selected {
                ui.set_clip_rect(Rect::from_x_y_ranges(view.x_range(), view.min.y - UNSEEN..=view.max.y + UNSEEN));
            }
            if drag != 0.0 {
                ui.scroll_with_delta_animation(Vec2::new(0.0, -drag), egui::style::ScrollAnimation::none());
                ui.ctx().request_repaint();
            }
            // Code blocks keep their fill; inline code is only the monospace font, on the
            // page's own background.
            let code_fill = ui.visuals().code_bg_color;
            ui.visuals_mut().code_bg_color = Color32::TRANSPARENT;
            egui::Frame::new().inner_margin(egui::Margin::symmetric(MARGIN, 0)).show(ui, |ui| {
                ui.add_space(12.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                // The last block: where it ended, and whether it was a piece of a quote
                // split by a table (the quote's text, or the table in it).
                let mut last: Option<(f32, Piece)> = None;
                let mut bottom = ui.cursor().min.y;
                for (i, block) in doc.blocks.iter().enumerate() {
                    // Folded away: nothing drawn, and it ends where the block before did.
                    if hidden(&doc.blocks, &doc.open, i) {
                        ends.push(bottom);
                        drawn.push(next_shape(ui)..next_shape(ui));
                        continue;
                    }
                    let first = next_shape(ui);
                    let left = ui.available_rect_before_wrap().min.x;
                    let rect = nested(ui, &block.nest, |ui| match &block.body {
                        // Display math, as `$$…$$` is (no code fill), with the copy button for its TeX.
                        Body::Code { lang, text } if lang.eq_ignore_ascii_case("math") => {
                            let fill = ui.visuals().extreme_bg_color;
                            let rect = egui::Frame::new()
                                .inner_margin(ui::style::POPUP_PAD)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    crate::math::show(ui, text, false);
                                })
                                .response
                                .rect;
                            copy_button(ui, icons, chrome, (win, i), rect, fill, fonts.size, text);
                            rect
                        }
                        // A diagram, once it is drawn: in the code block's frame, with the copy button
                        // for its source. Until then, and when it can't be drawn, the code (below).
                        Body::Code { lang, text } if lang.eq_ignore_ascii_case("mermaid") && matches!(&diagrams[i], crate::mermaid::Poll::Ready(_)) => {
                            let crate::mermaid::Poll::Ready(r) = &diagrams[i] else { unreachable!() };
                            let fill = code_fill;
                            let rect = egui::Frame::new()
                                .fill(fill)
                                .corner_radius(ui::style::RADIUS)
                                .inner_margin(ui::style::POPUP_PAD)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    // Down to the column, never up past its natural size.
                                    // (And small enough to be one texture of the GPU's: a very tall diagram would
                                    // otherwise take the app down.)
                                    let room = ui.ctx().input(|i| i.max_texture_side) as f32 / ui.pixels_per_point();
                                    let width = r.size.x.min(ui.available_width()).min(room * r.size.x / r.size.x.max(r.size.y));
                                    let size = Vec2::new(width, r.size.y * width / r.size.x);
                                    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), size.y), egui::Sense::hover());
                                    egui::Image::new(egui::ImageSource::Bytes { uri: r.uri.clone().into(), bytes: r.svg.clone().into() })
                                        .fit_to_exact_size(size)
                                        .paint_at(ui, Rect::from_center_size(rect.center(), size));
                                })
                                .response
                                .rect;
                            copy_button(ui, icons, chrome, (win, i), rect, fill, fonts.size, text);
                            rect
                        }
                        Body::Code { lang, text } => {
                            let pending = lang.eq_ignore_ascii_case("mermaid") && matches!(&diagrams[i], crate::mermaid::Poll::Pending);
                            let error = if let crate::mermaid::Poll::Failed(e) = &diagrams[i] { Some(e) } else { None };
                            let job = doc.code[i]
                                .get_or_insert_with(|| ui::code::highlight(text, lang, theme.map(|t| &**t), fonts, fg))
                                .clone();
                            let fill = code_fill;
                            let rect = egui::Frame::new()
                                .fill(fill)
                                .corner_radius(ui::style::RADIUS)
                                .inner_margin(ui::style::POPUP_PAD)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    // (Dimmed while its diagram is being drawn.)
                                    ui.add_enabled(!pending, egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
                                })
                                .response
                                .rect;
                            copy_button(ui, icons, chrome, (win, i), rect, fill, fonts.size, text);
                            // What is wrong with the diagram, under it.
                            let Some(error) = error else { return rect };
                            let note = ui.label(egui::RichText::new(error.as_str()).color(ui.visuals().warn_fg_color)).rect;
                            rect.union(note)
                        }
                        Body::Markdown(text) => {
                            let from = next_shape(ui);
                            let rect = ui
                                .push_id(i, |ui| match block.align {
                                    Align::Left => viewer().show(ui, &mut doc.cache, text).response.rect,
                                    wrapper => aligned(ui, wrapper, |ui| {
                                        viewer().show(ui, &mut doc.cache, text);
                                    }),
                                })
                                .inner;
                            restyle_copy_buttons(ui, icons, chrome, (win, i), from);
                            rect
                        }
                        Body::Table { align, rows, header } => ui
                            .push_id(i, |ui| match block.align {
                                Align::Left => show_table(ui, viewer, &mut doc.cache, align, rows, *header),
                                wrapper => aligned(ui, wrapper, |ui| {
                                    show_table(ui, viewer, &mut doc.cache, align, rows, *header);
                                }),
                            })
                            .inner,
                        Body::Html { light, dark: dark_md, align } => {
                            let md = if dark { dark_md } else { light };
                            let align = if *align == Align::Left { block.align } else { *align };
                            ui.push_id(i, |ui| show_html(ui, md, align, viewer, &mut doc.cache)).inner
                        }
                        Body::Summary { text, .. } => {
                            let (rect, clicked) = ui.push_id(i, |ui| show_summary(ui, text, doc.open[i], viewer, &mut doc.cache)).inner;
                            if clicked {
                                doc.open[i] = !doc.open[i];
                                if let Some(key) = fold_key(&doc.blocks, i) {
                                    doc.toggled.insert(key, doc.open[i]);
                                }
                            }
                            rect
                        }
                    });
                    // A quote split by a table: its pieces' bars joined across the gaps
                    // (each piece's bar stops short of its ends, as egui_commonmark's do).
                    let piece = Piece::of(block);
                    if let Some((end, before)) = last {
                        if block.more && before.joins(piece) {
                            let color = ui.visuals().weak_text_color();
                            ui.painter().vline(left, (end - QUOTE_INSET)..=(rect.min.y + QUOTE_INSET), egui::Stroke::new(QUOTE_BAR, color));
                        }
                    }
                    last = Some((rect.max.y, piece));
                    bottom = rect.max.y;
                    ends.push(rect.max.y);
                    drawn.push(first..next_shape(ui));
                    if follow && Some(i) == target {
                        ui.scroll_to_rect(rect.expand(12.0), Some(egui::Align::TOP));
                    }
                }
                ui.add_space(24.0);
            });
        });
        if selected {
            cut_to(ui, view, from);
        }
        let top = shown.state.clamped_offset().y;
        // The first block in view, for the Outline to follow: the first that doesn't
        // end above the view's top.
        if by_user && !follow {
            let at = ends.iter().position(|y| *y > shown.inner_rect.min.y + 1.0).unwrap_or(ends.len().saturating_sub(1));
            self.scrolled_top = doc.blocks.get(at).map(|b| (p.buf, b.lines.start));
        }
        self.views.insert(win, (top as i64, (top + shown.inner_rect.height()) as i64, shown.content_size.y as i64));
        self.drawn.insert(win, drawn);
    }
}

/// How far past the view a page with a selection is drawn: all of it.
const UNSEEN: f32 = 1e7;

/// How many widgets `ui`'s layer has so far.
fn widgets(ui: &Ui) -> usize {
    ui.ctx().viewport(|v| v.this_pass.widgets.get_layer(ui.layer_id()).count())
}

/// Cut what was drawn in `ui`'s layer since (the shape, the widget) `from` to `view`, and where
/// it takes the mouse: out of view it would be in the way of what is really there.
fn cut_to(ui: &mut Ui, view: Rect, from: (usize, usize)) {
    let layer = ui.layer_id();
    let end = next_shape(ui);
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for i in from.0..end {
            list.mutate_shape(egui::layers::ShapeIdx(i), |s| s.clip_rect = s.clip_rect.intersect(view));
        }
    });
    let out: Vec<_> = ui.ctx().viewport(|v| {
        let drawn = v.this_pass.widgets.get_layer(layer).skip(from.1);
        drawn.filter(|w| !w.interact_rect.is_negative() && !view.contains_rect(w.interact_rect)).map(|w| (w.id, w.rect)).collect()
    });
    let clip = ui.clip_rect();
    ui.set_clip_rect(view);
    for (id, rect) in out {
        // (Known already: this only moves where it is.)
        ui.interact(rect, id, egui::Sense::hover());
    }
    ui.set_clip_rect(clip);
}

/// How long a code block's copy button shows its check after a click.
const COPIED_FOR: f64 = 1.0;

/// A code block's copy button, at its top right: the Codicons `copy` icon
/// (dim, lit under the pointer, with a fill as the other icon buttons), and
/// `check` for a second after a click. A press copies the block's text.
/// (egui_commonmark's own button, on code nested in a list or a quote, can't
/// be replaced: the blocks drawn here have this one.)
fn copy_button(ui: &mut Ui, icons: &mut IconTextures, chrome: &Chrome, key: (i64, usize), block: Rect, surface: Color32, font: f32, text: &str) {
    let row = (font * 1.6).round();
    let side = style::button_size(row);
    let rect = Rect::from_center_size(Pos2::new(block.max.x - 6.0 - side / 2.0, block.min.y + 6.0 + side / 2.0), Vec2::splat(side));
    let id = ui.make_persistent_id(("eshvi-copy", key));
    let resp = ui.interact(rect, id, egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let now = ui.input(|i| i.time);
    if resp.clicked() {
        ui.ctx().copy_text(text.to_owned());
        ui.memory_mut(|m| m.data.insert_temp(id, now));
    }
    let copied = ui.memory(|m| m.data.get_temp::<f64>(id)).filter(|at| now - at < COPIED_FOR);
    if let Some(at) = copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((COPIED_FOR - (now - at)).max(0.0) + 0.02));
    }
    let hovered = resp.hovered();
    style::paint_button_fill(ui.painter(), rect, chrome, surface, hovered, false);
    let icon = if copied.is_some() { "check" } else { "copy" };
    icons.paint_codicon(ui.painter(), icon, rect.center(), style::icon_size(row), chrome.text(hovered || copied.is_some()));
}

/// Where the next shape painted in `ui`'s layer goes (see `restyle_copy_buttons`).
fn next_shape(ui: &Ui) -> usize {
    ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx().0)
}

/// egui_commonmark's code blocks (nested in a list or a quote, which the
/// blocks drawn here aren't) come with a copy button of its own, a "🗐" or "✔"
/// glyph that can't be turned off or replaced. Its text, painted since shape
/// `from`, is swapped for the Codicons icon in its place (the glyph's own
/// button still takes the click and copies): `copy`, `check` for a second after
/// a press, lit under the pointer.
fn restyle_copy_buttons(ui: &mut Ui, icons: &mut IconTextures, chrome: &Chrome, key: (i64, usize), from: usize) {
    let layer = ui.layer_id();
    let mut found = Vec::new();
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for (idx, clipped) in list.all_entries().enumerate().skip(from) {
            if let egui::Shape::Text(t) = &clipped.shape {
                if matches!(t.galley.text(), "\u{1F5D0}" | "\u{2714}") {
                    found.push((idx, t.visual_bounding_rect()));
                }
            }
        }
        for &(idx, _) in &found {
            list.reset_shape(egui::layers::ShapeIdx(idx));
        }
    });
    let (now, pointer) = ui.input(|i| (i.time, i.pointer.hover_pos()));
    let pressed = ui.input(|i| i.pointer.primary_clicked());
    let surface = ui.visuals().extreme_bg_color;
    for (n, (_, glyph)) in found.into_iter().enumerate() {
        let id = ui.make_persistent_id(("eshvi-nested-copy", key, n));
        let rect = Rect::from_center_size(glyph.center(), Vec2::splat(glyph.width().max(glyph.height()) + 4.0));
        let hovered = pointer.is_some_and(|p| rect.contains(p));
        if hovered && pressed {
            ui.memory_mut(|m| m.data.insert_temp(id, now));
        }
        let copied = ui.memory(|m| m.data.get_temp::<f64>(id)).filter(|at| now - at < COPIED_FOR);
        if let Some(at) = copied {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((COPIED_FOR - (now - at)).max(0.0) + 0.02));
        }
        let side = rect.height().max(14.0);
        let rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
        style::paint_button_fill(ui.painter(), rect, chrome, surface, hovered, false);
        let icon = if copied.is_some() { "check" } else { "copy" };
        icons.paint_codicon(ui.painter(), icon, rect.center(), (side * 0.75).round(), chrome.text(hovered || copied.is_some()));
    }
}

/// What a relative image path is joined to: the file's folder as a
/// `file://` URI (egui_commonmark puts it before paths without a scheme;
/// they load through egui_extras' file loader, scaled down to the width).
/// There's no http loader: web images aren't fetched.
fn image_base(file: &str) -> String {
    let dir = std::path::Path::new(file).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    format!("file://{}/", dir.trim_end_matches('/'))
}

/// The colors a search is marked in: a box in `bg`, the text again in `fg`.
#[derive(Clone, Copy)]
pub struct MarkColors {
    pub bg: Color32,
    pub fg: Option<Color32>,
}

/// The match under the cursor, to mark apart: the `nth` `text` drawn in
/// `shapes` (see `Previews::current_match`).
pub struct CurrentMark<'a> {
    pub shapes: Range<usize>,
    pub nth: usize,
    pub text: &'a str,
    pub colors: MarkColors,
}

/// Marks for `texts` (a search's matches) wherever the text drawn on `layer`
/// since its `from`th shape has them: a box behind each, and its text again
/// on top (the Search group's colors: the page's text color may not read on
/// its background); the `current` match in its own colors, over the rest. A
/// match that wraps gets a box on each row, its text left as it is.
pub fn search_marks(ctx: &egui::Context, layer: egui::LayerId, from: usize, texts: &[String], colors: MarkColors, current: Option<CurrentMark>) -> Vec<egui::Shape> {
    use egui::text::CCursor;
    // Each match: its shape, where in its text, its boxes, and its text
    // again (if on one row) with the font and clip.
    struct Found {
        shape: usize,
        at: usize,
        needle: usize,
        boxes: Vec<Rect>,
        word: Option<(Pos2, FontId, Rect)>,
    }
    let mut found = Vec::new();
    ctx.graphics(|g| {
        let Some(list) = g.get(layer) else { return };
        for (shape, entry) in list.all_entries().enumerate().skip(from) {
            let egui::Shape::Text(t) = &entry.shape else { continue };
            let text = t.galley.text();
            for (needle, word) in texts.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
                for (at, _) in text.match_indices(word.as_str()) {
                    let start = text[..at].chars().count();
                    let end = start + word.chars().count();
                    let pos = |c: usize| t.galley.pos_from_cursor(CCursor::new(c));
                    // One box per row the match is on.
                    let mut rows: Vec<Rect> = Vec::new();
                    for c in start..end {
                        let (here, next) = (pos(c), pos(c + 1));
                        let right = if (next.min.y - here.min.y).abs() < 0.5 {
                            next.min.x
                        } else {
                            t.galley.rows.iter().find(|r| (r.pos.y - here.min.y).abs() < 0.5).map_or(here.max.x, |r| r.rect().max.x)
                        };
                        let cell = Rect::from_min_max(here.min, Pos2::new(right, here.max.y));
                        match rows.last_mut() {
                            Some(last) if (last.min.y - cell.min.y).abs() < 0.5 => *last = last.union(cell),
                            _ => rows.push(cell),
                        }
                    }
                    let clip = entry.clip_rect;
                    // The text again, in the Search color, if on one row.
                    let word = match rows.as_slice() {
                        [row] => {
                            let section = t.galley.job.sections.iter().find(|s| s.byte_range.start.0 <= at && at < s.byte_range.end.0);
                            section.map(|s| (row.translate(t.pos.to_vec2()).min, s.format.font_id.clone(), clip))
                        }
                        _ => None,
                    };
                    let boxes = rows.iter().map(|r| r.translate(t.pos.to_vec2())).filter(|r| clip.intersects(*r)).collect();
                    found.push(Found { shape, at, needle, boxes, word });
                }
            }
        }
    });
    // The current one: the nth of its text in its block's shapes, in the
    // order drawn (the last there if fewer are drawn than in the source).
    let current_at = current.as_ref().and_then(|c| {
        let mut theirs: Vec<usize> =
            (0..found.len()).filter(|&i| c.shapes.contains(&found[i].shape) && texts[found[i].needle] == c.text).collect();
        theirs.sort_by_key(|&i| (found[i].shape, found[i].at));
        theirs.get(c.nth).or(theirs.last()).copied()
    });
    let mut boxes = Vec::new();
    let mut words = Vec::new();
    let mut add = |f: &Found, colors: MarkColors| {
        boxes.extend(f.boxes.iter().map(|r| egui::Shape::rect_filled(r.expand2(Vec2::new(1.0, 0.0)), style::RADIUS, colors.bg)));
        if let (Some(fg), Some((at, font, clip))) = (colors.fg, &f.word) {
            let galley = ctx.fonts_mut(|fonts| fonts.layout_no_wrap(texts[f.needle].clone(), font.clone(), fg));
            if clip.intersects(Rect::from_min_size(*at, galley.size())) {
                words.push(egui::Shape::galley(*at, galley, fg));
            }
        }
    };
    for (i, f) in found.iter().enumerate() {
        if Some(i) != current_at {
            add(f, colors);
        }
    }
    if let (Some(i), Some(c)) = (current_at, &current) {
        add(&found[i], c.colors);
    }
    boxes.extend(words);
    boxes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The previews' scroll tells the Outline which heading is at the top.
    #[test]
    fn a_previews_scroll_picks_the_heading_at_its_top() {
        use ui::tree_view::TreeView;
        use egui_kittest::Harness;
        use lists::{TreeNode, TreeSet};
        let mut md = String::new();
        let mut headings = Vec::new();
        for i in 0..12 {
            headings.push(TreeNode { id: format!("h{i}"), label: format!("Heading {i}"), kind: "H2".into(), line: Some(md.lines().count() + 1), ..Default::default() });
            md.push_str(&format!("## Heading {i}\n\n"));
            for p in 0..4 {
                md.push_str(&format!("Paragraph {p} of section {i}, with enough words in it to take a line or two of the preview.\n\n"));
            }
        }
        let mut t = TreeView::new();
        t.set(TreeSet { view: "outline".into(), gen: 1, nodes: headings.clone(), expand: Some(0), ..Default::default() });
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/n.md".into(), search: None }]);
        previews.set_text(7, &md);
        let fonts = ui::fonts::install(&egui::Context::default(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None);
        let chrome = ui::style::Chrome::new(Color32::BLACK, Color32::WHITE, Color32::BLUE);
        let mut icons = ui::icons::IconTextures::default();
        let mut h = Harness::builder().with_size(Vec2::new(420.0, 300.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                p.show(ui, 1, None, &fonts, Color32::WHITE, true, &chrome, &mut icons);
            },
            previews,
        );
        h.run();
        assert_eq!(h.state_mut().take_scrolled(), None, "following the cursor isn't the user's scroll");
        let (_, _, content) = h.state().viewport(1).expect("drawn");
        assert!(content > 1500);
        let mut seen = Vec::new();
        for top in [0, content / 3, 2 * content / 3, content] {
            h.state_mut().scroll_to(1, top);
            h.run_steps(8);
            let (buf, line) = h.state_mut().take_scrolled().expect("a scroll by the user is reported");
            assert_eq!(buf, 7);
            seen.push(line);
            // The tree picks the last heading at or before it, whichever it is.
            t.select_line(line);
            let want = headings.iter().rfind(|h| h.line.unwrap() <= line).unwrap();
            assert_eq!(t.selected(), Some(want.id.as_str()));
        }
        assert_eq!(seen[0], 1, "the top of the page");
        assert!(seen.windows(2).all(|w| w[0] < w[1]), "further down, further on: {seen:?}");
    }

    #[test]
    fn a_page_follows_the_cursor_while_the_wheel_coasts() {
        use egui::{MouseWheelSource as From, TouchPhase as Phase};
        use egui_kittest::Harness;
        let md: String = (0..200).map(|i| format!("Paragraph {i}\n\n")).collect();
        let at = |line| vec![PreviewWin { win: 1, buf: 7, line, side: false, path: "/x/n.md".into(), search: None }];
        let mut previews = Previews::default();
        previews.set_wins(at(1));
        previews.set_text(7, &md);
        let fonts = ui::fonts::install(&egui::Context::default(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None);
        let chrome = ui::style::Chrome::new(Color32::BLACK, Color32::WHITE, Color32::BLUE);
        let mut icons = ui::icons::IconTextures::default();
        let mut h = Harness::builder().with_size(Vec2::new(420.0, 300.0)).with_step_dt(1.0 / 60.0).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| p.show(ui, 1, None, &fonts, Color32::WHITE, true, &chrome, &mut icons),
            previews,
        );
        // (As in the app: the harness has none.)
        h.ctx.all_styles_mut(|s| s.scroll_animation = egui::style::ScrollAnimation::default());
        let wheel = |y: f32, phase, source| egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, y), modifiers: egui::Modifiers::NONE, phase, source };
        let top = |h: &Harness<Previews>| h.state().viewport(1).unwrap().0;
        h.event(egui::Event::PointerMoved(Pos2::new(200.0, 150.0)));
        h.run();
        // Where the page is with the cursor in the middle, with no wheel.
        h.state_mut().set_wins(at(201));
        h.run_steps(60);
        let middle = top(&h);
        assert!(middle > 1000, "{middle}");
        for source in [From::Wheel, From::Momentum] {
            h.state_mut().set_wins(at(1));
            h.run_steps(60);
            assert_eq!(top(&h), 0);
            h.event(wheel(-300.0, Phase::Move, From::Wheel));
            h.step();
            assert!((1..300).contains(&top(&h)), "it still turns: {}", top(&h));
            // The cursor goes there now, with the rest of the turn to come.
            h.state_mut().set_wins(at(201));
            h.step();
            h.state_mut().take_scrolled();
            for phase in [Phase::Start].into_iter().chain([Phase::Move; 40]).chain([Phase::End]) {
                if source == From::Momentum {
                    h.event(wheel(-5.0, phase, source));
                }
                h.step();
            }
            h.run_steps(20);
            assert_eq!(top(&h), middle, "{source:?}");
            assert_eq!(h.state_mut().take_scrolled(), None);
        }
        // Turned again, it goes by the wheel, on the way to the cursor too.
        h.event(wheel(-100.0, Phase::Move, From::Wheel));
        h.run_steps(40);
        assert!((middle + 90..=middle + 110).contains(&top(&h)), "{} after {middle}", top(&h));
        assert!(h.state_mut().take_scrolled().is_some());
        h.state_mut().set_wins(at(1));
        h.run_steps(4);
        let on_the_way = top(&h);
        assert!(on_the_way > 200 && on_the_way < middle, "{on_the_way}");
        h.event(wheel(-100.0, Phase::Move, From::Wheel));
        h.run_steps(40);
        assert!(top(&h) > 200, "{}", top(&h));
    }

    #[test]
    fn a_search_is_marked_where_the_drawn_text_has_it() {
        let ctx = egui::Context::default();
        let mut marks = Vec::new();
        let mut label = Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let layer = ui.layer_id();
            let from = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.all_entries().len()));
            label = ui.label("say hello and hello again").rect;
            let colors = MarkColors { bg: Color32::YELLOW, fg: Some(Color32::BLACK) };
            marks = search_marks(ui.ctx(), layer, from, &["hello".to_owned(), "absent".to_owned()], colors, None);
        });
        out.textures_delta.clear();
        let boxes: Vec<Rect> = marks.iter().filter_map(|s| if let egui::Shape::Rect(r) = s { Some(r.rect) } else { None }).collect();
        let words: Vec<String> = marks.iter().filter_map(|s| if let egui::Shape::Text(t) = s { Some(t.galley.text().to_owned()) } else { None }).collect();
        assert_eq!(boxes.len(), 2, "{marks:?}");
        assert_eq!(words, ["hello", "hello"]);
        assert!(boxes[0].max.x < boxes[1].min.x, "{boxes:?}");
        for b in &boxes {
            assert!(label.expand(1.5).contains_rect(*b), "{b:?} in {label:?}");
            assert!(b.width() > 10.0, "{b:?}");
        }
    }

    /// A code block's copy button: a press copies the block, and the icon is
    /// a check for a second.
    /// The match under the cursor: the nth of its text in its block, as many
    /// as come before it in the block's source, marked in its own colors.
    #[test]
    fn the_current_match_is_marked_apart() {
        use lists::{PreviewSearch, SearchMatch};
        let md = "Say hi\n\nhello **hello**\nand hello\n";
        let mut previews = Previews::default();
        let current = SearchMatch { line: 4, col: 4, text: "hello".into() };
        let search = PreviewSearch { texts: vec!["hello".into()], current: Some(current), ..Default::default() };
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 4, side: false, path: "/x/n.md".into(), search: Some(search) }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 300.0)).with_accessibility_check(false).build_ui_state(
            move |ui, (p, marks): &mut (Previews, Vec<egui::Shape>)| {
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if !f.is_live(ui.ctx()) {
                    return;
                }
                let layer = ui.layer_id();
                let from = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.all_entries().len()));
                p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                let (shapes, nth, text) = p.current_match(1).expect("a current match");
                assert_eq!(nth, 2, "two before it in its paragraph");
                let colors = MarkColors { bg: Color32::YELLOW, fg: None };
                let current = CurrentMark { shapes, nth, text: &text, colors: MarkColors { bg: Color32::RED, fg: None } };
                *marks = search_marks(ui.ctx(), layer, from, &["hello".to_owned()], colors, Some(current));
            },
            (previews, Vec::new()),
        );
        h.run();
        let marks = &h.state().1;
        let boxes: Vec<(Color32, Rect)> = marks.iter().filter_map(|s| if let egui::Shape::Rect(r) = s { Some((r.fill, r.rect)) } else { None }).collect();
        assert_eq!(boxes.len(), 3, "{boxes:?}");
        let red: Vec<_> = boxes.iter().filter(|(c, _)| *c == Color32::RED).collect();
        assert_eq!(red.len(), 1, "one current: {boxes:?}");
        // The last drawn (on top), and the third in the paragraph (one row).
        assert_eq!(boxes.last().unwrap().0, Color32::RED);
        assert!(boxes.iter().all(|(_, r)| r.min.x <= red[0].1.min.x), "{boxes:?}");
    }

    #[test]
    fn the_copy_button_copies_the_block() {
        let md = "Intro\n\n```rust\nfn main() {}\nlet x = 1;\n```\n";
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/n.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 300.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                // (Fonts are live a pass after they are installed.)
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(ui.ctx()) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        h.run();
        let copied = |h: &egui_kittest::Harness<'_, Previews>| {
            h.output().platform_output.commands.iter().find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
        };
        assert_eq!(copied(&h), None);
        // Pressed in the code block's top right: the frame's 6 and the button's 16 (at 13 pt), 6 in.
        let x = 400.0 - f32::from(MARGIN) - 6.0 - 8.0;
        let mut text = None;
        for y in (30..90).step_by(2) {
            let at = Pos2::new(x, y as f32);
            h.hover_at(at);
            h.run();
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                h.step();
                text = text.or_else(|| copied(&h));
            }
            if text.is_some() {
                break;
            }
        }
        assert_eq!(text.as_deref(), Some("fn main() {}\nlet x = 1;"), "no button where the block's top right is");
    }

    /// Dragging a selection off the bottom (or the top) scrolls the page, and the selection
    /// keeps its start, out of view by then: it is copied whole.
    #[test]
    fn a_selection_dragged_past_the_edge_scrolls_the_page_and_stays() {
        let code: String = (0..40).map(|i| format!("code {i}\n")).collect();
        let list: String = (0..40).map(|i| format!("- item {i} [link](https://example.com/{i})\n")).collect();
        let md = format!("First words\n\n{list}\n```\n{code}```\n\n| a | b |\n|---|---|\n| cell | [l](https://example.com) |\n\nLast words\n");
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/n.md".into(), search: None }]);
        previews.set_text(7, &md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        // The page in the middle, a button above it and one under it, in the same layer.
        let view = Rect::from_min_max(Pos2::new(0.0, 100.0), Pos2::new(400.0, 300.0));
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 400.0)).with_accessibility_check(false).build_ui_state(
            move |ui, (p, clicks): &mut (Previews, usize)| {
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if !f.is_live(ui.ctx()) {
                    return;
                }
                for (id, y) in [("above", 0.0), ("under", 300.0)] {
                    let rect = Rect::from_min_size(Pos2::new(0.0, y), Vec2::new(400.0, 100.0));
                    *clicks += usize::from(ui.interact(rect, egui::Id::unique(id), egui::Sense::click()).clicked());
                }
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(view));
                child.set_clip_rect(view);
                p.show(&mut child, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
            },
            (previews, 0),
        );
        h.run();
        type H = egui_kittest::Harness<'static, (Previews, usize)>;
        let button = |h: &mut H, pos, pressed| {
            h.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            h.step();
        };
        let to = |h: &mut H, pos| {
            h.hover_at(pos);
            h.step();
        };
        let top = |h: &H| h.state().0.viewport(1).unwrap().0;
        let copied = |h: &mut H| {
            h.event(egui::Event::Copy);
            h.step();
            h.output().platform_output.commands.iter().find_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None })
        };
        // All that was drawn and takes the mouse is in the page's place.
        let inside = |h: &H| {
            let texts = h.output().shapes.iter().filter(|s| matches!(s.shape, egui::Shape::Text(_)));
            assert!(texts.clone().count() > 0);
            assert!(texts.into_iter().all(|s| s.clip_rect.is_negative() || view.contains_rect(s.clip_rect)));
            h.ctx.viewport(|v| {
                let links = v.prev_pass.widgets.layers().flat_map(|(_, w)| w).filter(|w| w.sense.senses_click() && w.rect.width() < 300.0);
                assert!(links.into_iter().all(|w| w.interact_rect.is_negative() || view.contains_rect(w.interact_rect)));
            });
        };
        let start = Pos2::new(f32::from(MARGIN) + 2.0, 120.0);
        to(&mut h, start);
        button(&mut h, start, true);
        to(&mut h, Pos2::new(200.0, 200.0));
        assert_eq!(top(&h), 0, "in the page: no scrolling");
        to(&mut h, Pos2::new(200.0, 350.0));
        for _ in 0..20 {
            h.step();
        }
        let part = top(&h);
        assert!(part > 50, "{part}");
        inside(&h);
        for _ in 0..400 {
            h.step();
        }
        let (_, bottom, height) = h.state().0.viewport(1).unwrap();
        assert!((bottom - height).abs() <= 1, "at the end: {bottom} of {height}");
        // It stays there, at rest.
        h.run();
        button(&mut h, Pos2::new(200.0, 350.0), false);
        inside(&h);
        let text = copied(&mut h).expect("a selection");
        assert!(text.contains("irst words") && text.contains("item 20") && text.contains("code 39") && text.ends_with("Last words"), "{text}");
        assert_eq!(h.state().1, 0);
        // Let go, it scrolls no more; the wheel moves the page, not the selection.
        to(&mut h, Pos2::new(200.0, 50.0));
        h.run();
        assert_eq!(top(&h), bottom - 200);
        to(&mut h, Pos2::new(200.0, 200.0));
        h.event(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, 300.0), modifiers: egui::Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel });
        h.run_steps(40);
        assert!(top(&h) < bottom - 300);
        assert_eq!(copied(&mut h).as_deref(), Some(text.as_str()));
        // A click beside the page is what is there's, not a link's out of view.
        for y in [50.0, 350.0] {
            for x in (20..390).step_by(40) {
                let at = Pos2::new(x as f32, y);
                to(&mut h, at);
                inside(&h);
                let before = h.state().1;
                button(&mut h, at, true);
                button(&mut h, at, false);
                assert_eq!(h.state().1, before + 1);
                assert!(!h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::OpenUrl(_))));
            }
        }
        // Up, from the end.
        let (_, _, height) = h.state().0.viewport(1).unwrap();
        h.state_mut().0.scroll_to(1, height - 200);
        h.run_steps(3);
        let end = Pos2::new(f32::from(MARGIN) + 60.0, 300.0 - 24.0 - 12.0 - 4.0);
        to(&mut h, end);
        button(&mut h, end, true);
        to(&mut h, Pos2::new(40.0, 50.0));
        for _ in 0..500 {
            h.step();
        }
        assert_eq!(top(&h), 0);
        button(&mut h, Pos2::new(40.0, 50.0), false);
        let text = copied(&mut h).expect("a selection");
        assert!(text.starts_with("First words") && text.contains("code 39") && text.contains("cell"), "{text}");
    }

    #[test]
    fn images_are_relative_to_the_file() {
        assert_eq!(image_base("/Users/a/proj/README.md"), "file:///Users/a/proj/");
        assert_eq!(image_base("/README.md"), "file:///");
    }

    #[test]
    fn a_table_is_a_block_of_cells() {
        let md = "Intro\n\n| Name | `a\\|b` | Right |\n|---|:-:|--:|\n| - not a list | **bold** [d] | 1. |\n| x |\n\n[d]: https://example.com\n";
        let b = blocks(md);
        assert_eq!(b[1].lines, 3..7);
        let Body::Table { align, rows, .. } = &b[1].body else { panic!("{:?}", b[1].body) };
        assert_eq!(align, &[Alignment::None, Alignment::Center, Alignment::Right]);
        let refs = "\n[d]: https://example.com";
        let cell = |r: usize, c: usize| rows[r][c].strip_suffix(refs).unwrap_or_else(|| panic!("{}", rows[r][c]));
        assert_eq!((cell(0, 0), cell(0, 1), cell(0, 2)), ("Name", "`a|b`", "Right"));
        // Text in a cell, though it would start a block on its own.
        assert_eq!((cell(1, 0), cell(1, 1), cell(1, 2)), ("\\- not a list", "**bold** [d]", "1\\."));
        assert_eq!(cell(2, 0), "x");
        for cell in rows.iter().flatten().filter(|c| !c.starts_with(refs)) {
            assert!(matches!(Parser::new_ext(cell, Options::all()).next(), Some(Event::Start(Tag::Paragraph))), "{cell}");
        }
    }

    #[test]
    fn columns_share_the_room() {
        assert_eq!(column_widths(&[50.0, 100.0], &[20.0, 30.0], 300.0), [50.0, 100.0], "as wide as their text");
        // 100 over: each keeps its longest word, the rest goes by what's wanted.
        let w = column_widths(&[50.0, 150.0], &[50.0, 30.0], 100.0);
        assert_eq!(w, [50.0, 50.0]);
        // A word too long for its share doesn't squeeze the other columns.
        assert_eq!(column_widths(&[60.0, 900.0, 40.0], &[60.0, 800.0, 40.0], 300.0), [60.0, 200.0, 40.0]);
    }

    /// A table narrower than its text: nothing to scroll sideways, the
    /// cells wrap and the row grows.
    #[test]
    fn a_table_wraps_in_its_room() {
        use ui::style::testing::themes;
        let md = "| Option | Meaning | Default |\n|---|---|--:|\n| `scrollbar` | Whether a window has a scroll bar: shown while it scrolls and on approach, always, or never | auto |\n| **tabs** | The tab pages' look, see https://example.com/a/very/long/link/that/has/no/spaces/at/all/and/must/break and [the notes](NOTES.md) | wide |\n";
        let Body::Table { align, rows, .. } = blocks(md).remove(0).body else { panic!() };
        let mut results = egui_kittest::SnapshotResults::new();
        for (name, chrome, theme) in themes() {
            let (mut cache, placed) = (CommonMarkCache::default(), std::cell::Cell::new(Rect::NOTHING));
            let mut h = egui_kittest::Harness::builder()
                .with_size(Vec2::new(360.0, 260.0))
                .with_pixels_per_point(2.0)
                .with_accessibility_check(false)
                .wgpu()
                .build_ui(|ui| {
                    ui.ctx().set_theme(if chrome.bg.r() < 128 { egui::Theme::Dark } else { egui::Theme::Light });
                    egui::Frame::new().fill(theme.bg).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        ui::lsp_popups::style_popup_ui(ui, &theme);
                        placed.set(show_table(ui, CommonMarkViewer::new, &mut cache, &align, &rows, true));
                    });
                });
            h.run();
            h.snapshot(format!("preview_table_{name}"));
            results.extend_harness(&mut h);
            drop(h);
            let r = placed.get();
            assert!(r.width() <= 360.0, "{r:?}");
            assert!(r.height() > 100.0, "the long cell wraps: {r:?}");
        }
        results.unwrap();
    }

    #[test]
    fn splits_into_blocks_with_their_lines() {
        let md = "# Title\n\nSome *text*\nover two lines.\n\n```rust\nfn main() {}\n```\n\n- a\n- b\n\n---\n\nSee [docs][d].\n\n[d]: https://example.com\n";
        let b = blocks(md);
        let lines: Vec<_> = b.iter().map(|b| b.lines.clone()).collect();
        assert_eq!(lines, [1..2, 3..5, 6..9, 10..12, 13..14, 15..16]);
        assert_eq!(b[2].body, Body::Code { lang: "rust".into(), text: "fn main() {}".into() });
        // The reference definition goes with every Markdown block.
        let Body::Markdown(see) = &b[5].body else { panic!() };
        assert!(see.starts_with("See [docs][d].") && see.contains("[d]: https://example.com"), "{see}");
        assert!(matches!(&b[0].body, Body::Markdown(t) if t.starts_with("# Title")));
    }

    /// A table in a list item or a quote is a block of its own, nested as it was;
    /// the item's text after it stays the item's, the rest of the list goes on.
    #[test]
    fn a_nested_table_is_a_block_of_its_own() {
        let md = "- Item\n\n\n  | K | A |\n  |---|---|\n  | a | 1 |\n\n  More of it.\n- Next\n  - Inner\n\n    | K | A |\n    |---|---|\n    | n | 2 |\n\n> Quote\n>\n> | K | A |\n> |---|---|\n> | c | 3 |\n>\n> More.\n";
        let b = blocks(md);
        let shown: Vec<(Range<usize>, Vec<bool>, &str)> = b
            .iter()
            .map(|b| {
                let what = match &b.body {
                    Body::Markdown(t) => t.trim(),
                    Body::Table { .. } => "table",
                    Body::Code { .. } => "code",
                    _ => "other",
                };
                (b.lines.clone(), b.nest.0.clone(), what)
            })
            .collect();
        assert_eq!(
            shown,
            [
                (1..2, vec![], "- Item"),
                (4..7, vec![false], "table"),
                (8..9, vec![false], "More of it."),
                (9..11, vec![], "- Next\n  - Inner"),
                (12..15, vec![false, false], "table"),
                (16..18, vec![], "> Quote\n>"),
                (18..21, vec![true], "table"),
                (21..23, vec![], ">\n> More."),
            ]
        );
        let Body::Table { rows, .. } = &b[6].body else { panic!() };
        assert_eq!(rows, &[vec!["K".to_owned(), "A".to_owned()], vec!["c".to_owned(), "3".to_owned()]]);
    }

    #[test]
    fn nesting_moves_right_as_egui_commonmark_does() {
        assert_eq!(Nest(vec![]).indent(3.0), (0.0, vec![]));
        assert_eq!(Nest(vec![false]).indent(3.0), (16.0, vec![]), "4 spaces and 4 points");
        assert_eq!(Nest(vec![false, false]).indent(3.0), (28.0, vec![]));
        assert_eq!(Nest(vec![true]).indent(3.0), (10.0, vec![0.0]));
        assert_eq!(Nest(vec![true, false]).indent(3.0), (26.0, vec![0.0]));
        assert_eq!(Nest(vec![false, true]).indent(3.0), (26.0, vec![16.0]));
    }

    /// Drawn: the item's table under its text, where the text starts, not at the end of its line.
    #[test]
    fn a_table_in_a_list_item_starts_under_its_text() {
        let md = "- A list item\n\n  | Key | Action |\n  |---|---|\n  | a | one |\n";
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/n.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 300.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(ui.ctx()) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        h.run();
        let texts: Vec<(String, Rect)> = h
            .output()
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                _ => None,
            })
            .collect();
        let at = |s: &str| texts.iter().find(|(t, _)| t == s).map(|(_, r)| *r).unwrap_or_else(|| panic!("no {s:?} in {texts:?}"));
        let (item, key) = (at("A list item"), at("Key"));
        assert!(key.min.y > item.max.y, "under the item's line: {key:?} {item:?}");
        assert!(key.min.x >= item.min.x && key.min.x < item.min.x + 20.0, "where its text starts: {key:?} {item:?}");
    }

    #[test]
    fn a_quote_split_by_its_table_has_one_bar() {
        let md = "> Before the table\n>\n> | Key | Action |\n> |---|---|\n> | a | one |\n>\n> After the table\n";
        let kinds: Vec<Piece> = blocks(md).iter().map(Piece::of).collect();
        assert_eq!(kinds, vec![Piece::Text, Piece::Nested, Piece::Text]);
        assert_eq!(blocks(md).iter().map(|b| b.more).collect::<Vec<_>>(), vec![false, true, true]);
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/q.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 400.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(ui.ctx()) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        h.run();
        let shapes = h.output().shapes.clone();
        let text_at = |s: &str| {
            shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == s => Some(t.visual_bounding_rect()),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {s:?}"))
        };
        let (before, after) = (text_at("Before the table"), text_at("After the table"));
        // The bars: thin, tall shapes left of the text, as y ranges.
        let mut bars: Vec<(f32, f32)> = shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::LineSegment { points, .. } if points[0].x == points[1].x && points[0].x < before.min.x => {
                    Some((points[0].y.min(points[1].y), points[0].y.max(points[1].y)))
                }
                egui::Shape::Rect(r) if r.rect.width() <= 4.0 && r.rect.height() > 4.0 && r.rect.max.x <= before.min.x => {
                    Some((r.rect.min.y, r.rect.max.y))
                }
                _ => None,
            })
            .collect();
        bars.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(!bars.is_empty(), "no bar in {shapes:?}");
        // One run from beside "Before" to beside "After", no gap.
        let mut reach = bars[0].1;
        for &(top, bottom) in &bars[1..] {
            assert!(top <= reach + 0.5, "a gap from {reach} to {top}: {bars:?}");
            reach = reach.max(bottom);
        }
        assert!(bars[0].0 <= before.center().y && reach >= after.center().y, "{bars:?} {before:?} {after:?}");
    }

    #[test]
    fn two_quotes_one_starting_with_a_table_keep_their_own_bars() {
        let md = "> The first quote\n\n> | Key | Action |\n> |---|---|\n> | a | one |\n>\n> The second's text\n";
        let got: Vec<(Piece, bool)> = blocks(md).iter().map(|b| (Piece::of(b), b.more)).collect();
        // The second quote's table is the first of its pieces: not joined to the first quote.
        assert_eq!(got, vec![(Piece::Text, false), (Piece::Nested, false), (Piece::Text, true)]);
        // Nor are two plain quotes, or a quote and a list after it.
        let more: Vec<bool> = blocks("> one\n\n> two\n\n- three\n").iter().map(|b| b.more).collect();
        assert_eq!(more, vec![false, false, false]);
    }

    #[test]
    fn the_image_guard_answers_before_egui_extras_for_a_folder() {
        let dir = std::env::temp_dir().join(format!("eshvi-img-guard {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Registered as main.rs does, it answers before egui_extras's file loader
        // (which would start reading: `Pending`).
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        ctx.add_bytes_loader(std::sync::Arc::new(ImageFileGuard));
        match ctx.try_load_bytes(&format!("file://{}", dir.display())) {
            Err(egui::load::LoadError::Loading(why)) => assert_eq!(why, "Not shown: not a file"),
            Err(e) => panic!("{e}"),
            Ok(_) => panic!("egui_extras took it"),
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn inline_html_in_a_paragraph_is_rewritten_but_not_in_code() {
        let md = "Press <kbd>\u{2318}</kbd> and `<b>x</b>`<br>next <img src=\"a.png\" alt=\"i\"> <!-- hidden -->\n\n| A<br>B | `<i>c</i>` |\n|---|---|\n| <b>x</b> | y |\n";
        let b = blocks(md);
        let Body::Markdown(t) = &b[0].body else { panic!("{:?}", b[0].body) };
        assert!(t.contains("`\u{2318}`") && t.contains("`<b>x</b>`") && t.contains("![i](a.png)"), "{t}");
        assert!(!t.contains("<kbd>") && !t.contains("hidden") && t.contains("\\\n"), "{t}");
        assert_eq!(b[0].lines, 1..2);
        let Body::Table { rows, .. } = &b[1].body else { panic!("{:?}", b[1].body) };
        assert!(rows[0][0].starts_with("A B") && rows[0][1].starts_with("`<i>c</i>`") && rows[1][0].starts_with("**x**"), "{rows:?}");
    }

    #[test]
    fn a_centered_html_block_is_an_html_body() {
        let md = "<p align=\"center\"><picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"d.png\"><img src=\"l.png\" width=\"96\"></picture></p>\n\nText\n\n<!-- only a comment -->\n\n<h2 align=\"center\">Title</h2>\n";
        let b = blocks(md);
        assert_eq!(b.len(), 3, "{b:?}");
        assert_eq!(b[0].body, Body::Html { light: "![](l.png#eshvi-size=96x)".into(), dark: "![](d.png#eshvi-size=96x)".into(), align: Align::Center });
        assert_eq!(b[0].lines, 1..2);
        assert_eq!(b[2].body, Body::Html { light: "## Title".into(), dark: "## Title".into(), align: Align::Center });
        assert_eq!(b[2].lines, 7..8);
    }

    #[test]
    fn details_give_the_blocks_inside_their_fold() {
        let md = "Intro\n\n<details>\n<summary>One</summary>\n\nInner text\n\n<details open>\n<summary>Two <b>x</b></summary>\n\nDeep\n\n</details>\n\nBack in one\n\n</details>\n\nOutside\n";
        let b = blocks(md);
        let what: Vec<String> = b
            .iter()
            .map(|b| match &b.body {
                Body::Markdown(t) => t.trim().to_owned(),
                Body::Summary { text, open } => format!("{text}|{open}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(what, ["Intro", "One|false", "Inner text", "Two **x**|true", "Deep", "Back in one", "Outside"]);
        assert_eq!(b.iter().map(|b| b.fold).collect::<Vec<_>>(), [None, None, Some(1), Some(1), Some(3), Some(1), None]);
        assert_eq!(b[1].lines, 3..5);
        // One block with all of it: the summary, its text, the end.
        let b = blocks("<details><summary>S</summary>inside</details>\nafter\n");
        assert!(matches!(&b[0].body, Body::Summary { text, open: false } if text == "S"), "{b:?}");
        assert!(matches!(&b[1].body, Body::Html { light, .. } if light == "inside"), "{b:?}");
        assert_eq!(b[1].fold, Some(0));
        // An end with no start, a start with no end, and no summary.
        let b = blocks("</details>\n\ntext\n\n<details>\n\nin\n");
        assert_eq!(b.iter().map(|b| b.fold).collect::<Vec<_>>(), [None, None, Some(1)]);
        assert!(matches!(&b[1].body, Body::Summary { text, .. } if text == "Details"), "{b:?}");
        assert!(matches!(&b[2].body, Body::Markdown(t) if t.trim() == "in"), "{b:?}");
    }

    /// Text drawn by `Previews::show` of `md` (a click at `press` first, if any).
    fn drawn_texts(md: &str, press: Option<Pos2>) -> Vec<String> {
        drawn(md, press).into_iter().map(|(t, _)| t).collect()
    }

    /// Text drawn by `Previews::show` of `md` and where it went (a click at `press` first, if any).
    fn drawn(md: &str, press: Option<Pos2>) -> Vec<(String, Rect)> {
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/h.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 400.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(ui.ctx()) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        h.run();
        if let Some(at) = press {
            h.hover_at(at);
            h.run();
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
                h.step();
            }
            h.run();
        }
        h.output().shapes.iter().filter_map(|c| if let egui::Shape::Text(t) = &c.shape { Some((t.galley.text().to_owned(), t.visual_bounding_rect())) } else { None }).collect()
    }

    /// Where the text `s` was drawn.
    fn at(texts: &[(String, Rect)], s: &str) -> Rect {
        texts.iter().find(|(t, _)| t.contains(s)).unwrap_or_else(|| panic!("no {s:?} in {texts:?}")).1
    }

    #[test]
    fn an_html_table_is_a_table_body() {
        let md = "Before\n\n<table>\n<thead><tr><th>Key</th><th align=\"right\">Action</th></tr></thead>\n<tbody>\n<tr><td colspan=\"2\">**wide** <kbd>K</kbd></td></tr>\n<tr><td>b</td><td>two<br>lines</td></tr>\n</tbody>\n</table>\n\nAfter\n";
        let b = blocks(md);
        assert_eq!(b.len(), 3, "{b:?}");
        let Body::Table { align, rows, header } = &b[1].body else { panic!("{:?}", b[1].body) };
        assert!(*header);
        assert_eq!(align, &[Alignment::None, Alignment::Right]);
        assert_eq!(rows, &[vec!["Key", "Action"], vec!["**wide** `K`"], vec!["b", "two lines"]]);
        assert_eq!(b[1].lines, 3..10);
        assert_eq!(b[2].lines, 11..12);
        // In a centered wrapper, and in a `<details>`: still the table, and the wrapper centers it.
        let b = blocks("<div align=\"center\">\n<table><tr><td>a</td></tr></table>\n</div>\n");
        assert_eq!(b.len(), 1, "{b:?}");
        assert!(matches!(&b[0].body, Body::Table { header: false, rows, .. } if rows == &[vec!["a"]]));
        assert_eq!(b[0].align, Align::Center);
        let b = blocks("<details><summary>S</summary>\n<table><tr><th>h</th></tr><tr><td>c</td></tr></table>\n</details>\nafter\n");
        let what: Vec<&str> = b.iter().map(|b| match &b.body { Body::Summary { .. } => "summary", Body::Table { header: true, .. } => "table", Body::Markdown(_) | Body::Html { .. } => "text", _ => "other" }).collect();
        assert_eq!(what, ["summary", "table", "text"], "{b:?}");
        assert_eq!(b[1].fold, Some(0));
        assert_eq!(b[2].fold, None);
        // A table cut short, or with nothing in it.
        let b = blocks("<table>\n<tr><td>open\n");
        assert!(matches!(&b[0].body, Body::Table { rows, .. } if rows == &[vec!["open"]]), "{b:?}");
        assert!(blocks("<table></table>\n").is_empty());
    }

    #[test]
    fn a_wrapper_split_by_blank_lines_aligns_what_is_between() {
        let al = |md: &str| blocks(md).iter().map(|b| b.align).collect::<Vec<_>>();
        let md = "Before\n\n<div align=\"center\">\n\n# Title\n\nSome *text*\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n</div>\n\nAfter\n";
        assert_eq!(al(md), [Align::Left, Align::Center, Align::Center, Align::Center, Align::Left]);
        let b = blocks(md);
        assert!(matches!(&b[3].body, Body::Table { .. }), "{b:?}");
        // The other tags, and right.
        assert_eq!(al("<p align=right>\n\ntext\n\n</p>\n\nout\n"), [Align::Right, Align::Left]);
        assert_eq!(al("<center>\n\ntext\n\n</center>\n\nout\n"), [Align::Center, Align::Left]);
        // The innermost that says wins; one that says nothing is as the one around it.
        let nested = "<div align=\"center\">\n\none\n\n<div align=\"right\">\n\ntwo\n\n</div>\n\nthree\n\n<div>\n\nfour\n\n</div>\n\n</div>\n\nfive\n";
        assert_eq!(al(nested), [Align::Center, Align::Right, Align::Center, Align::Center, Align::Left]);
        // Not closed: to the end of the document. A `<p>` not closed ends with its HTML.
        assert_eq!(al("a\n\n<div align=center>\n\nb\n\nc\n"), [Align::Left, Align::Center, Align::Center]);
        assert_eq!(al("a\n\n<p align=center>\ntext\n\nb\n"), [Align::Left, Align::Center, Align::Left]);
        // An end with no start does nothing.
        assert_eq!(al("a\n\n</div>\n\nb\n"), [Align::Left, Align::Left]);
        // One in one HTML block is as it was: the block's own.
        let b = blocks("<p align=\"center\">x</p>\n\ny\n");
        assert!(matches!(&b[0].body, Body::Html { align: Align::Center, .. }) && b[0].align == Align::Left && b[1].align == Align::Left, "{b:?}");
        // The HTML inside the wrapper's own block is aligned by it too.
        let b = blocks("<div align=\"center\">\n<img src=\"a.png\">\n\ntext\n\n</div>\n");
        assert_eq!(b.iter().map(|b| b.align).collect::<Vec<_>>(), [Align::Center, Align::Center], "{b:?}");
    }

    #[test]
    fn html_in_a_list_item_or_a_quote_is_converted_and_stays_nested() {
        let md = "- one\n\n  <p>Some <b>bold</b> and <kbd>K</kbd></p>\n\n  tail text\n- two\n\nAfter\n";
        let b = blocks(md);
        let what: Vec<String> = b.iter().map(|b| match &b.body { Body::Markdown(t) => format!("md {}", t.trim()), Body::Html { light, .. } => format!("html {light}"), o => format!("{o:?}") }).collect();
        assert_eq!(what, ["md - one", "html Some **bold** and `K`", "md tail text", "md - two", "md After"], "{b:?}");
        assert_eq!(b.iter().map(|b| b.nest.0.clone()).collect::<Vec<_>>(), [vec![], vec![false], vec![false], vec![], vec![]]);
        // In a quote: its `>` marks off the lines, and the block is in the quote.
        let md = "> Quote\n>\n> <div align=\"center\">\n> <h3>Head</h3>\n> <img src=\"a.png\" width=\"50\">\n> </div>\n>\n> more\n";
        let b = blocks(md);
        assert_eq!(b.len(), 3, "{b:?}");
        assert_eq!(b[1].body, Body::Html { light: "### Head\n\n![](a.png#eshvi-size=50x)".into(), dark: "### Head\n\n![](a.png#eshvi-size=50x)".into(), align: Align::Center });
        assert_eq!(b[1].nest, Nest(vec![true]));
        assert_eq!(b[1].lines, 3..7);
        assert!(matches!(&b[2].body, Body::Markdown(t) if t.contains("more")), "{b:?}");
        // A comment alone in a list item draws nothing; a bullet on the block's own line keeps its text.
        let b = blocks("- a\n\n  <!-- hidden -->\n\n  b\n");
        assert!(b.iter().all(|b| !format!("{:?}", b.body).contains("hidden")), "{b:?}");
    }

    #[test]
    fn an_html_table_draws_its_cells() {
        let texts = drawn_texts("<table>\n<tr><th>Head</th><th>Other</th></tr>\n<tr><td>**cell** one</td><td>two</td></tr>\n</table>\n", None);
        let has = |s: &str| texts.iter().any(|t| t.contains(s));
        assert!(has("Head") && has("Other") && has("cell") && has("two") && !texts.iter().any(|t| t.contains("<t") || t.contains("**")), "{texts:?}");
    }

    #[test]
    fn markdown_between_a_split_wrapper_is_drawn_centered() {
        let left = drawn("Plain words\n", None);
        let centered = drawn("<div align=\"center\">\n\nPlain words\n\n</div>\n", None);
        let (l, c) = (at(&left, "Plain words"), at(&centered, "Plain words"));
        assert!((c.center().x - 200.0).abs() < 8.0, "{c:?}");
        assert!(c.min.x > l.min.x + 40.0, "{l:?} {c:?}");
        let right = drawn("<div align=\"right\">\n\nPlain words\n\n</div>\n", None);
        assert!(at(&right, "Plain words").min.x > c.min.x + 40.0, "{right:?}");
        // After the wrapper's end it is at the left again.
        let after = drawn("<div align=\"center\">\n\nin\n\n</div>\n\nPlain words\n", None);
        assert!((at(&after, "Plain words").min.x - l.min.x).abs() < 1.0, "{after:?}");
    }

    #[test]
    fn html_in_a_list_item_is_not_drawn_as_tags() {
        let texts = drawn_texts("- one\n\n  <p>Some <b>bold</b> words</p>\n\n- two\n", None);
        assert!(texts.iter().any(|t| t.contains("Some")) && !texts.iter().any(|t| t.contains('<')), "{texts:?}");
    }

    /// A PNG of `w` by `h` pixels in a new folder.
    fn png_file(w: u32, h: u32) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("eshvi-img-size {} {w}x{h}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![200u8; (w * h * 4) as usize]).unwrap();
        (dir, path)
    }

    /// The size an image at `uri` is shown at, once loaded.
    fn loaded_size(ctx: &egui::Context, uri: &str) -> Option<Vec2> {
        for _ in 0..200 {
            if let Ok(egui::load::TexturePoll::Ready { texture }) = ctx.try_load_texture(uri, egui::TextureOptions::default(), egui::load::SizeHint::default()) {
                return Some(texture.size);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn an_image_is_drawn_at_the_size_its_address_asks_for() {
        let (dir, path) = png_file(80, 40);
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        ctx.add_bytes_loader(std::sync::Arc::new(ImageFileGuard));
        ctx.add_image_loader(std::sync::Arc::new(ImageSizer::default()));
        let uri = format!("file://{}", path.display());
        // The image as it is, then by width, by height, by both, and bigger than itself.
        assert_eq!(loaded_size(&ctx, &uri), Some(Vec2::new(80.0, 40.0)));
        assert_eq!(loaded_size(&ctx, &format!("{uri}#eshvi-size=20x")), Some(Vec2::new(20.0, 10.0)));
        assert_eq!(loaded_size(&ctx, &format!("{uri}#eshvi-size=x10")), Some(Vec2::new(20.0, 10.0)));
        assert_eq!(loaded_size(&ctx, &format!("{uri}#eshvi-size=30x30")), Some(Vec2::new(30.0, 30.0)));
        assert_eq!(loaded_size(&ctx, &format!("{uri}#eshvi-size=160x")), Some(Vec2::new(160.0, 80.0)));
        // One that can't be loaded is an error as before.
        assert!(loaded_size(&ctx, &format!("file://{}/none.png#eshvi-size=20x", dir.display())).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_img_with_a_width_among_text_is_that_wide_in_the_preview() {
        let (dir, path) = png_file(80, 40);
        let md = format!("Text <img src=\"file://{}\" width=\"30\"> more\n", path.display());
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/h.md".into(), search: None }]);
        previews.set_text(7, &md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 300.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                let ctx = ui.ctx().clone();
                if !ctx.is_loader_installed("eshvi::ImageSizer") {
                    egui_extras::install_image_loaders(&ctx);
                    ctx.add_bytes_loader(std::sync::Arc::new(ImageFileGuard));
                    ctx.add_image_loader(std::sync::Arc::new(ImageSizer::default()));
                }
                let f = fonts.get_or_insert_with(|| ui::fonts::install(&ctx, &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(&ctx) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        let mut width = None;
        for _ in 0..200 {
            h.run();
            width = h.output().shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.brush.is_some() => Some(r.rect.width()),
                _ => None,
            });
            if width.is_some_and(|w| (w - 30.0).abs() < 1.0) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(dir);
        assert!(width.is_some_and(|w| (w - 30.0).abs() < 1.0), "{width:?}");
    }

    #[test]
    fn a_folded_details_draws_its_summary_only() {
        let body = "\n<summary>More</summary>\n\nHidden *content*\n\n</details>\n\nAfter\n";
        let has = |texts: &[String], s: &str| texts.iter().any(|t| t.contains(s));
        let closed = drawn_texts(&format!("<details>{body}"), None);
        assert!(has(&closed, "More") && has(&closed, "After") && !has(&closed, "Hidden"), "{closed:?}");
        let open = drawn_texts(&format!("<details open>{body}"), None);
        assert!(has(&open, "More") && has(&open, "Hidden") && has(&open, "After"), "{open:?}");
        // A click on the summary opens it.
        let y = (12..60).step_by(4).map(|y| y as f32).find(|y| has(&drawn_texts(&format!("<details>{body}"), Some(Pos2::new(60.0, *y))), "Hidden"));
        assert!(y.is_some(), "no click opened it");
    }

    #[test]
    fn folds_survive_an_edit_and_keep_what_a_click_set() {
        let md = "<details>\n<summary>A</summary>\n\ninside\n\n</details>\n";
        let mut previews = Previews::default();
        previews.set_text(7, md);
        let doc = previews.docs.get_mut(&7).unwrap();
        assert_eq!(doc.open, [false, false]);
        doc.open[0] = true;
        doc.toggled.insert(fold_key(&doc.blocks, 0).unwrap(), true);
        previews.set_text(7, &format!("Title\n\n{md}"));
        let doc = &previews.docs[&7];
        assert_eq!(doc.open, [false, true, false]);
        assert!(!hidden(&doc.blocks, &doc.open, 2) && hidden(&doc.blocks, &[false, false, false], 2));
    }

    #[test]
    fn display_math_and_math_fences_are_one_block_each() {
        let md = "Text $a$ and $b$.\n\n$$\nx^2 +\ny\n$$\n\n```math\n\\frac{a}{b}\n```\n\nafter\n";
        let b = blocks(md);
        assert_eq!(b.len(), 4, "{b:?}");
        assert!(matches!(&b[1].body, Body::Markdown(t) if t.starts_with("$$\nx^2 +\ny\n$$")));
        assert!(matches!(&b[2].body, Body::Code { lang, text } if lang == "math" && text == "\\frac{a}{b}"));
    }

    #[test]
    fn math_is_drawn_as_images_not_as_dollars() {
        let md = "Where $x^2$ is a square.\n\n$$\\frac{a}{b}$$\n\n```math\nE=mc^2\n```\n\nA broken $\\foo$ one.\n";
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/m.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 400.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                egui_extras::install_image_loaders(ui.ctx());
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(ui.ctx()) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        // (Each SVG is loaded on a frame of its own.)
        for _ in 0..20 {
            h.step();
        }
        let shapes = h.output().shapes.clone();
        let images = shapes.iter().filter(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.brush.is_some())).count();
        assert_eq!(images, 3, "an image for each formula");
        let texts: Vec<String> = shapes.iter().filter_map(|c| if let egui::Shape::Text(t) = &c.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        assert!(!texts.iter().any(|t| t.contains("$$") || t.contains("x^2")), "{texts:?}");
        // The one that isn't TeX stays as its source, in the warning color.
        assert!(texts.iter().any(|t| t == "\\foo"), "{texts:?}");
    }

    #[test]
    fn a_mermaid_block_is_code_until_its_diagram_is_drawn_then_an_image() {
        let md = "```mermaid\ngraph TD; Pv1-->Pv2\n```\n\n```mermaid\nnot a diagram at all\n```\n";
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/m.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(500.0, 500.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                egui_extras::install_image_loaders(ui.ctx());
                let f = fonts.get_or_insert_with(|| ui::fonts::install(ui.ctx(), &ui::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                if f.is_live(ui.ctx()) {
                    p.show(ui, 1, None, f, Color32::WHITE, true, &chrome, &mut icons);
                }
            },
            previews,
        );
        let images = |h: &egui_kittest::Harness<Previews>| h.output().shapes.iter().filter(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.brush.is_some())).count();
        let texts = |h: &egui_kittest::Harness<Previews>| -> Vec<String> {
            h.output().shapes.iter().filter_map(|c| if let egui::Shape::Text(t) = &c.shape { Some(t.galley.text().to_owned()) } else { None }).collect()
        };
        // (The first frames draw the code; the diagram lands from its thread.)
        for _ in 0..200 {
            h.step();
            if images(&h) == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for _ in 0..5 {
            h.step();
        }
        assert_eq!(images(&h), 1, "an image for the diagram");
        let texts = texts(&h);
        assert!(!texts.iter().any(|t| t.contains("Pv1-->Pv2")), "{texts:?}");
        // The one that isn't Mermaid stays as its source, with the reason under it.
        assert!(texts.iter().any(|t| t.contains("not a diagram at all")), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("no Mermaid diagram")), "{texts:?}");
    }

    #[test]
    fn follows_the_cursor_to_its_block() {
        let b = blocks("# A\n\ntext\n\n## B\n\nmore\n");
        let at = |line: usize| b.iter().rposition(|b| b.lines.start <= line);
        assert_eq!(at(1), Some(0));
        assert_eq!(at(4), Some(1));
        assert_eq!(at(5), Some(2));
        assert_eq!(at(99), Some(3));
    }
}
