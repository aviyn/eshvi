//! Markdown previews (`:EshviPreview`, `preview.lua`): a buffer's Markdown
//! rendered over a window, its own (in place) or one beside it. The text
//! is split into its top-level blocks with their source lines, so the view
//! can follow the cursor: the block holding its line is scrolled to the
//! top when the line changes (else the wheel scrolls freely). Prose is
//! rendered by egui_commonmark, code as in LSP hovers (`markdown.rs`),
//! tables here (egui_commonmark's don't wrap: they scroll sideways).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{Color32, FontId, Pos2, Rect, TextStyle, Ui, UiBuilder, Vec2};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use nvim_bridge::gui::PreviewWin;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag};
use syntect::highlighting::Theme;

use crate::fonts::GridFonts;
use crate::icons::IconTextures;
use crate::style::{self, Chrome};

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

/// The largest image file a document may show (bytes).
const IMAGE_MAX: u64 = 50 * 1024 * 1024;

/// Ahead of egui_extras's `file://` loader, which reads whatever a document names, in
/// full: only a regular file under `IMAGE_MAX` goes on to it. A README's
/// `![](file:///dev/zero)` (or `../../dev/zero`) read until memory ran out; a FIFO
/// blocked a loader thread for good (CODE_REVIEW_2 M2). Says why in the image's place.
pub struct ImageFileGuard;

impl ImageFileGuard {
    /// Why `uri` mustn't be read, if it mustn't. As egui_extras does: the path as
    /// written, else percent-decoded.
    pub fn refusal(uri: &str) -> Option<String> {
        let rest = uri.strip_prefix("file://")?;
        let decoded = percent_decode(rest);
        let meta = std::fs::metadata(rest).or_else(|e| decoded.as_deref().map_or(Err(e), std::fs::metadata));
        match meta {
            Ok(m) if !m.is_file() => Some("not a file".into()),
            Ok(m) if m.len() > IMAGE_MAX => Some(format!("larger than {} MB", IMAGE_MAX / (1024 * 1024))),
            _ => None,
        }
    }
}

/// `s` with its `%XX` escapes decoded, if it has any.
fn percent_decode(s: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let (b, mut out, mut i, mut any) = (s.as_bytes(), Vec::with_capacity(s.len()), 0, false);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if let (b'%', Some(hi), Some(lo)) = (b[i], b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c))) {
            out.push((hi * 16 + lo) as u8);
            (i, any) = (i + 3, true);
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    any.then(|| std::ffi::OsString::from_vec(out).into())
}

impl egui::load::BytesLoader for ImageFileGuard {
    fn id(&self) -> &str {
        "eshvi::ImageFileGuard"
    }

    fn load(&self, _: &egui::Context, uri: &str) -> egui::load::BytesLoadResult {
        match Self::refusal(uri) {
            Some(why) => Err(egui::load::LoadError::Loading(format!("Not shown: {why}"))),
            None => Err(egui::load::LoadError::NotSupported),
        }
    }

    fn forget(&self, _: &str) {}

    fn forget_all(&self) {}

    fn byte_size(&self) -> usize {
        0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Code { lang: String, text: String },
    Markdown(String),
    /// Each row's cells as Markdown, the header first.
    Table { align: Vec<Alignment>, rows: Vec<Vec<String>> },
}

/// A top-level block and the source lines it spans (1-based). A table in a
/// list item or a quote is a block of its own, `nest`ed as it was there
/// (egui_commonmark would put it on the item's line, or flatten it).
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub lines: Range<usize>,
    pub body: Body,
    pub nest: Nest,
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
        out.push(Block { lines, body: Body::Markdown(format!("{source}{refs}")), nest });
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
            out.push(Block { lines, body: Body::Markdown(format!("{continued}{refs}")), nest: nest.clone() });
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
    for (event, range) in Parser::new_ext(text, Options::all()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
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
                            row.push(format!("{}{refs}", cell_markdown(&text[range.clone()])));
                        }
                    }
                    _ => {}
                }
                depth += 1;
            }
            Event::End(end) => {
                depth = depth.saturating_sub(1);
                if matches!(end, pulldown_cmark::TagEnd::Item | pulldown_cmark::TagEnd::BlockQuote(_)) {
                    open.pop();
                }
                if table.as_ref().is_some_and(|t| t.depth == depth) && matches!(end, pulldown_cmark::TagEnd::Table) {
                    let t = table.take().unwrap();
                    let lines = line_of(t.start)..line_of(range.end.saturating_sub(1)) + 1;
                    let nest = t.nest.clone();
                    out.push(Block { lines, body: Body::Table { align: t.align, rows: t.rows }, nest: t.nest });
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
                        _ => Body::Markdown(format!("{}{refs}", &text[start..range.end])),
                    };
                    out.push(Block { lines, body, nest: Nest::default() });
                }
            }
            Event::Text(t) if depth == 1 => {
                if let Some((_, text)) = &mut code {
                    text.push_str(&t);
                }
            }
            // Rules and the like: blocks without a start and end.
            Event::Rule | Event::Html(_) if depth == 0 => {
                let lines = line_of(range.start)..line_of(range.end.saturating_sub(1)) + 1;
                out.push(Block { lines, body: Body::Markdown(text[range].to_owned()), nest: Nest::default() });
            }
            _ => {}
        }
    }
    out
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
fn show_table(ui: &mut Ui, viewer: impl Fn() -> CommonMarkViewer<'static>, cache: &mut CommonMarkCache, align: &[Alignment], rows: &[Vec<String>]) -> Rect {
    let pad = Vec2::new(f32::from(crate::style::POPUP_PAD.left), f32::from(crate::style::POPUP_PAD.top));
    let body = TextStyle::Body.resolve(ui.style());
    let mut bold = TextStyle::Heading.resolve(ui.style());
    bold.size = body.size;
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    // (A little over: a cell that fits mustn't wrap on rounding.)
    let slack = pad.x * 2.0 + 2.0;
    let (mut natural, mut least) = (vec![slack; columns], vec![slack; columns]);
    let mut lines = Vec::with_capacity(rows.len());
    for (r, row) in rows.iter().enumerate() {
        let font = if r == 0 { &bold } else { &body };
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
            if r == 0 {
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
}

#[derive(Default)]
pub struct Previews {
    /// This tab page's preview windows.
    pub wins: Vec<PreviewWin>,
    docs: HashMap<i64, Doc>,
    /// The source line each window last scrolled to.
    scrolled: HashMap<i64, usize>,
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
}

impl Previews {
    /// (Texts stay: Neovim sends one again only when it changed.)
    pub fn set_wins(&mut self, wins: Vec<PreviewWin>) {
        self.scrolled.retain(|w, _| wins.iter().any(|p| p.win == *w));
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
        let doc = Doc { text: text.to_owned(), code: vec![None; blocks.len()], blocks, cache: CommonMarkCache::default() };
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
    #[allow(clippy::too_many_arguments)]
    pub fn show(&mut self, ui: &mut Ui, win: i64, theme: Option<&Arc<Theme>>, fonts: &GridFonts, fg: Color32, scrolls: bool, chrome: &Chrome, icons: &mut IconTextures) {
        let Some(p) = self.win(win).cloned() else { return };
        let key = (fonts.size, fg, theme.map_or(0, |t| Arc::as_ptr(t) as usize));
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
        let mut by_user = scrolls && ui.input(|i| i.smooth_scroll_delta.y != 0.0) && ui.rect_contains_pointer(ui.max_rect());
        if let Some(top) = self.goto.remove(&win) {
            area = area.vertical_scroll_offset(top);
            by_user = true;
        }
        let mut ends = Vec::with_capacity(doc.blocks.len());
        let mut drawn = Vec::with_capacity(doc.blocks.len());
        let viewer = || CommonMarkViewer::new().default_implicit_uri_scheme(base.clone());
        let shown = area.show(ui, |ui| {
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
                for (i, block) in doc.blocks.iter().enumerate() {
                    let first = next_shape(ui);
                    let left = ui.available_rect_before_wrap().min.x;
                    let rect = nested(ui, &block.nest, |ui| match &block.body {
                        Body::Code { lang, text } => {
                            let job = doc.code[i]
                                .get_or_insert_with(|| crate::markdown::highlight(text, lang, theme.map(|t| &**t), fonts, fg))
                                .clone();
                            let fill = code_fill;
                            let rect = egui::Frame::new()
                                .fill(fill)
                                .corner_radius(crate::style::RADIUS)
                                .inner_margin(crate::style::POPUP_PAD)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap));
                                })
                                .response
                                .rect;
                            copy_button(ui, icons, chrome, (win, i), rect, fill, fonts.size, text);
                            rect
                        }
                        Body::Markdown(text) => {
                            let from = next_shape(ui);
                            let rect = ui.push_id(i, |ui| viewer().show(ui, &mut doc.cache, text)).response.rect;
                            restyle_copy_buttons(ui, icons, chrome, (win, i), from);
                            rect
                        }
                        Body::Table { align, rows } => {
                            ui.push_id(i, |ui| show_table(ui, viewer, &mut doc.cache, align, rows)).inner
                        }
                    });
                    // A quote split by a table: its pieces' bars joined across the gaps
                    // (each piece's bar stops short of its ends, as egui_commonmark's do).
                    let piece = Piece::of(block);
                    if let Some((end, before)) = last {
                        if before.joins(piece) {
                            let color = ui.visuals().weak_text_color();
                            ui.painter().vline(left, (end - QUOTE_INSET)..=(rect.min.y + QUOTE_INSET), egui::Stroke::new(QUOTE_BAR, color));
                        }
                    }
                    last = Some((rect.max.y, piece));
                    ends.push(rect.max.y);
                    drawn.push(first..next_shape(ui));
                    if follow && Some(i) == target {
                        ui.scroll_to_rect(rect.expand(12.0), Some(egui::Align::TOP));
                    }
                }
                ui.add_space(24.0);
            });
        });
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

/// How long a code block's copy button shows its check after a click.
const COPIED_FOR: f64 = 1.0;

/// A code block's copy button, at its top right: the Codicons `copy` icon
/// (dim, lit under the pointer, with a fill as the other icon buttons), and
/// `check` for a second after a click. A press copies the block's text.
/// (egui_commonmark's own button, on code nested in a list or a quote, can't
/// be replaced: the blocks drawn here have this one.)
#[allow(clippy::too_many_arguments)]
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
        use nvim_bridge::gui::{PreviewSearch, SearchMatch};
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
                let f = fonts.get_or_insert_with(|| crate::fonts::install(ui.ctx(), &crate::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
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
                let f = fonts.get_or_insert_with(|| crate::fonts::install(ui.ctx(), &crate::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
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
        let Body::Table { align, rows } = &b[1].body else { panic!("{:?}", b[1].body) };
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
        use crate::style::tests::themes;
        let md = "| Option | Meaning | Default |\n|---|---|--:|\n| `scrollbar` | Whether a window has a scroll bar: shown while it scrolls and on approach, always, or never | auto |\n| **tabs** | The tab pages' look, see https://example.com/a/very/long/link/that/has/no/spaces/at/all/and/must/break and [the notes](NOTES.md) | wide |\n";
        let Body::Table { align, rows } = blocks(md).remove(0).body else { panic!() };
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
                        crate::lsp_popups::LspPopups::style_popup_ui(ui, &theme);
                        placed.set(show_table(ui, CommonMarkViewer::new, &mut cache, &align, &rows));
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
                let f = fonts.get_or_insert_with(|| crate::fonts::install(ui.ctx(), &crate::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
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
        let mut previews = Previews::default();
        previews.set_wins(vec![PreviewWin { win: 1, buf: 7, line: 1, side: false, path: "/x/q.md".into(), search: None }]);
        previews.set_text(7, md);
        let chrome = Chrome::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut icons = IconTextures::default();
        let mut fonts: Option<GridFonts> = None;
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(400.0, 400.0)).with_accessibility_check(false).build_ui_state(
            move |ui, p: &mut Previews| {
                let f = fonts.get_or_insert_with(|| crate::fonts::install(ui.ctx(), &crate::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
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
    fn an_image_is_read_only_from_a_regular_file_of_a_sane_size() {
        let refusal = ImageFileGuard::refusal;
        assert_eq!(refusal("file:///dev/zero").as_deref(), Some("not a file"));
        let dir = std::env::temp_dir().join(format!("eshvi-img {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        std::fs::write(&png, b"not really a png").unwrap();
        // A folder, as written and percent-encoded; a file is left to egui_extras.
        assert_eq!(refusal(&format!("file://{}", dir.display())).as_deref(), Some("not a file"));
        assert_eq!(refusal(&format!("file://{}", dir.display().to_string().replace(' ', "%20"))).as_deref(), Some("not a file"));
        assert_eq!(refusal(&format!("file://{}", png.display())), None);
        // Too large (sparse: nothing is written).
        let big = dir.join("big.png");
        std::fs::File::create(&big).unwrap().set_len(IMAGE_MAX + 1).unwrap();
        assert_eq!(refusal(&format!("file://{}", big.display())).as_deref(), Some("larger than 50 MB"));
        // Not a file URI, or nothing there: not ours to say.
        assert_eq!(refusal("https://example.com/a.png"), None);
        assert_eq!(refusal("file:///no/such/file.png"), None);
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
    fn follows_the_cursor_to_its_block() {
        let b = blocks("# A\n\ntext\n\n## B\n\nmore\n");
        let at = |line: usize| b.iter().rposition(|b| b.lines.start <= line);
        assert_eq!(at(1), Some(0));
        assert_eq!(at(4), Some(1));
        assert_eq!(at(5), Some(2));
        assert_eq!(at(99), Some(3));
    }
}
