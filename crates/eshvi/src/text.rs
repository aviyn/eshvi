//! A split's text on its grid: the lines of a `ViewFrame`, wrapped as the engine does, with
//! their numbers and in the theme's colors.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use ed_engine::{places, Cells, Shows};
use ed_proto::{Change, Folding, Layout, Line, Mode, Pos, Room, Scope, Severity, StyledLine, ViewFrame, BRACKET, SEARCH_CURRENT, SEARCH_MATCH, SELECTION};
use grid::{CursorShape, Editor, Grid, HlId, ModeInfo};
use ui::renderer::{CHEVRONS, GUIDE};
use unicode_width::UnicodeWidthChar;

use crate::theme::{Style, Theme, LAST_GROUP};

/// The highlights in use on the grids: each style once.
pub struct Inks {
    ids: HashMap<Style, HlId>,
    /// The one asked for last: most cells look like the one before them.
    last: (Style, HlId),
}

impl Inks {
    pub fn new() -> Self {
        Self { ids: HashMap::new(), last: (Style::default(), 0) }
    }

    fn id(&mut self, editor: &mut Editor, style: Style) -> HlId {
        if style == Style::default() {
            return 0;
        }
        if style != self.last.0 {
            let next = LAST_GROUP + 1 + self.ids.len() as HlId;
            let id = *self.ids.entry(style).or_insert_with(|| {
                editor.hl.insert(next, style.attr());
                next
            });
            self.last = (style, id);
        }
        self.last.1
    }
}

/// The columns before the text: one at the very edge for what is different from what git has,
/// one for what is wrong in a line, the line numbers if `view` shows them, an empty one, one for
/// the arrow of a line that others belong to, and another empty one.
/// All but the last have a background of their own (`shade`).
pub fn gutter(view: &ViewFrame) -> usize {
    MARKS + if view.number || view.relative_number { (view.line_count.max(1).ilog10() as usize + 1).max(3) } else { 0 }
}

/// The columns of the gutter without the numbers.
const MARKS: usize = 5;

/// How many of the columns before the text have the gutter's background. (A split that is too
/// narrow has none.)
pub fn shade(gutter: usize) -> usize {
    if gutter < MARKS { 0 } else { gutter - 1 }
}

/// Columns at the right that no text is in: the cursor after a full row's last character is
/// there.
pub const SPARE: usize = 1;

/// What is where in a split.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub gutter: usize,
    /// Columns that text has.
    pub columns: usize,
    /// Each row's line (its number, from 0) and which of that line's rows it is. There are
    /// fewer than the grid has where the text ends.
    pub rows: Vec<(u32, u32)>,
    /// Where the cursor is on the grid, if it is.
    pub cursor: Option<(usize, usize)>,
    /// The same for the others, if there are several.
    pub others: Vec<(usize, usize)>,
    pub folds: Vec<FoldAt>,
    /// The rows of the line that the cursor is in, as they are without it: once the text was
    /// scrolled and the cursor is in another, this one glides away as any does.
    pub plain: Vec<(usize, Vec<grid::Cell>)>,
}

/// Where a line that others belong to can be clicked.
#[derive(Clone, Debug, PartialEq)]
pub struct FoldAt {
    pub line: u32,
    /// The row that has its arrow.
    row: usize,
    /// The dots for what is hidden: their row and columns.
    dots: Option<(usize, Range<usize>)>,
}

/// What shows only while the mouse or the cursor is there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lit {
    /// The arrows of lines that others belong to and that aren't folded.
    pub arrows: bool,
    /// The blocks that have a line at their edge.
    pub scopes: Vec<Scope>,
    /// What is typed goes in at the cursor, so that is before a hint about what it is after.
    pub typing: bool,
    /// The text rushes by: the cursor's line looks as the others do.
    pub fast: bool,
}

/// The innermost block that `line` is in.
pub fn scope_at(view: &ViewFrame, line: u32) -> Option<Scope> {
    view.scopes.iter().rev().find(|s| (s.first..=s.last).contains(&line)).copied()
}

fn room(view: &ViewFrame, columns: usize) -> Room {
    Room { width: columns as f32, tab: view.tab, wrap: view.wrap }
}

fn laid_out(line: &StyledLine) -> Line<'_> {
    Line { text: &line.text, hints: &line.hints }
}

/// Put what `view` shows on the grid `id` of this size. `before` is what it shows until now.
#[allow(clippy::too_many_arguments)]
pub fn fill(editor: &mut Editor, inks: &mut Inks, theme: &Theme, view: &ViewFrame, lit: &Lit, id: u64, cols: usize, rows: usize, before: Option<&Shown>) -> Shown {
    let gutter = gutter(view).min(cols.saturating_sub(1));
    let columns = cols.saturating_sub(gutter + SPARE).max(1);
    let mut shown = Shown { gutter, columns, ..Shown::default() };
    let cursor = view.cursors.first().map(|c| c.pos);
    let mut others: Vec<Pos> = view.cursors.iter().skip(1).map(|c| c.pos).collect();
    others.sort_unstable();
    let mut out: Vec<Vec<Cell>> = Vec::with_capacity(rows);
    for line in &view.lines {
        if out.len() >= rows {
            break;
        }
        let skip = if line.number == view.top_line { view.skipped_rows } else { 0 };
        let here = cursor.filter(|c| c.line == line.number);
        let others_here = &others[others.partition_point(|c| c.line < line.number)..others.partition_point(|c| c.line <= line.number)];
        let first = out.len();
        let mut add = |out: &mut Vec<Vec<Cell>>, row: u32| {
            while out.len() <= first + row as usize && out.len() < rows {
                shown.rows.push((line.number, skip + (out.len() - first) as u32));
                out.push(vec![Cell::default(); cols]);
            }
        };
        add(&mut out, 0);
        if skip == 0 {
            number(&mut out[first], view, line.number, cursor, gutter, theme);
            if let Some(fold) = line.fold.as_ref().filter(|_| gutter >= MARKS) {
                shown.folds.push(FoldAt { line: line.number, row: first, dots: None });
                let open = *fold == Folding::Open;
                if lit.arrows || !open {
                    out[first][gutter - 2] = Cell { text: CHEVRONS[usize::from(open)].into(), style: Style { fg: theme.ui("line_number").fg, ..Style::default() } };
                }
            }
            if let Some(problem) = line.problem.filter(|_| gutter >= MARKS) {
                out[first][1] = Cell { text: "●".into(), style: sign(theme, problem) };
            }
        }
        let left = if view.wrap { 0 } else { view.left };
        let mut end = 0;
        let mut spans = Marks::new(line.spans.iter().map(|s| (s.start, s.end, name(theme, &s.name))).collect());
        let letters: Vec<(usize, char)> = view.jump.iter().flatten().filter(|(at, _)| at.line == line.number).map(|(at, c)| (at.byte as usize, *c)).collect();
        let faint = view.jump.as_ref().map(|_| theme.faint());
        // Where a cursor is not on the character, but before what is said of the one before it.
        let before = |at: usize| lit.typing && line.hints.iter().find(|h| h.at.byte as usize == at).is_some_and(|h| !h.of_next);
        let mut hinted = None;
        for ed_engine::Place { byte: at, row, x, wide, shows } in places(laid_out(line), room(view, columns)) {
            let is_hint = matches!(shows, Shows::Hint(_));
            let first_here = hinted.replace(at) != Some(at);
            if row < skip {
                continue;
            }
            let row = row - skip;
            if first + row as usize >= rows {
                break;
            }
            add(&mut out, row);
            if x >= left && (x - left) as usize <= columns && if before(at) { first_here } else { !is_hint } {
                let place = (first + row as usize, (gutter + (x - left) as usize).min(cols - 1));
                if here.is_some_and(|c| c.byte as usize == at) {
                    shown.cursor = Some(place);
                }
                if others_here.iter().any(|c| c.byte as usize == at) {
                    shown.others.push(place);
                }
            }
            if shows == Shows::End {
                end = gutter + x.saturating_sub(left) as usize;
            }
            let style = if is_hint {
                let selected = line.spans.iter().any(|s| &*s.name == SELECTION && (s.start as usize) < at && at < s.end as usize);
                Style { bg: theme.ui(SELECTION).bg.filter(|_| selected), ..theme.inlay_hint() }
            } else {
                spans.at(at as u32)
            };
            // (Only the places to jump to stand out.)
            let style = match faint {
                Some(faint) if !line.spans.iter().any(|s| &*s.name == SEARCH_MATCH && (s.start as usize..s.end as usize).contains(&at)) => Style { bg: style.bg, ..faint },
                _ => style,
            };
            let letter = letters.iter().find(|(byte, _)| *byte == at && !is_hint).map(|(_, c)| *c);
            if let (Some(letter), Some(col)) = (letter, x.checked_sub(left).map(|x| gutter + x as usize).filter(|c| *c < cols)) {
                out[first + row as usize][col] = Cell { text: letter.to_string().into(), style: theme.jump() };
                // (What it is on top of can be wider.)
                (col + 1..(col + wide as usize).min(cols)).for_each(|c| out[first + row as usize][c] = Cell::default());
                continue;
            }
            if shows == Shows::End && style == Style::default() {
                continue;
            }
            // (The line's end is a cell of its own only when it is selected.)
            for (i, x) in (x..x + wide).enumerate() {
                let Some(col) = x.checked_sub(left).map(|x| gutter + x as usize).filter(|c| *c < cols) else { continue };
                let text = match shows {
                    Shows::Char("\t") | Shows::End => " ".into(),
                    // (One that is cut off at the left.)
                    _ if i > 0 && x == left => " ".into(),
                    _ if i > 0 => "".into(),
                    Shows::Char(t) | Shows::Hint(t) => visible(t),
                };
                out[first + row as usize][col] = Cell { text, style };
            }
        }
        if skip == 0 {
            for scope in lit.scopes.iter().filter(|s| s.first < line.number && line.number <= s.last) {
                put_guide(&mut out[first], theme, view, &line.text, scope.column, gutter, columns);
            }
        }
        // (Not where the line goes on below the split.)
        if let Some(Folding::Closed(tail)) = line.fold.as_ref().filter(|_| end > 0) {
            let row = out.len() - 1;
            let dots = put_dots(&mut out[row], theme, tail, gutter, end);
            if let Some(at) = shown.folds.last_mut().filter(|f| f.line == line.number) {
                at.dots = Some((row, dots));
            }
        }
        if let Some(change) = line.change.filter(|_| gutter >= MARKS) {
            // (Lines that aren't there any more were at one edge of this one.)
            let (rows, mark) = match change {
                Change::Added | Change::Modified => (first..out.len(), "▎"),
                Change::RemovedBelow => (out.len() - 1..out.len(), "▁"),
                Change::RemovedAbove => (first..first + 1, "▔"),
            };
            rows.for_each(|row| out[row][0] = Cell { text: mark.into(), style: theme.change(change) });
        }
        if here.is_some() {
            let (current, other) = (theme.ui("line_number.current"), theme.ui("line_number"));
            let mut plain = out[first..].to_vec();
            plain.iter_mut().flat_map(|row| row.iter_mut().take(gutter)).filter(|c| c.style == current).for_each(|c| c.style = other);
            let mut cells = |row: &[Cell]| row.iter().map(|c| grid::Cell { text: c.text.clone().into_owned(), hl_id: inks.id(editor, c.style) }).collect();
            shown.plain = plain.iter().zip(first..).map(|(row, at)| (at, cells(row))).collect();
            if lit.fast {
                out.splice(first.., plain);
            } else if view.cursor_line {
                let behind = theme.cursor_line();
                let of_text = out[first..].iter_mut().flat_map(|row| row.iter_mut().skip(shade(gutter)));
                of_text.filter(|cell| cell.style.bg.is_none()).for_each(|cell| cell.style.bg = Some(behind));
            }
        }
    }
    out.resize(rows, vec![Cell::default(); cols]);
    write(editor, inks, id, cols, &out, before.map_or(0, |before| moved(before, &shown)));
    shown
}

/// The line at a block's edge, in a row of the block: before its text, or where it has none.
fn put_guide(row: &mut [Cell], theme: &Theme, view: &ViewFrame, text: &str, column: u32, gutter: usize, columns: usize) {
    let blanks = text.chars().take_while(|c| matches!(c, ' ' | '\t'));
    let tab = view.tab.max(1);
    let indent = blanks.fold(0, |n, c| if c == '\t' { n + tab - n % tab } else { n + 1 });
    if indent <= column && !text.trim().is_empty() {
        return;
    }
    let left = if view.wrap { 0 } else { view.left };
    let Some(col) = column.checked_sub(left).map(|c| c as usize).filter(|c| *c < columns) else { return };
    if let Some(cell) = row.get_mut(gutter + col) {
        *cell = Cell { text: GUIDE.into(), style: Style { fg: theme.guide().fg, ..cell.style } };
    }
}

/// Dots for hidden lines after the text that ends before column `end`, and what ends them. The
/// columns that they are in.
fn put_dots(row: &mut [Cell<'_>], theme: &Theme, tail: &str, gutter: usize, end: usize) -> Range<usize> {
    let mut cells: Vec<Cell> = [" ", "⋯", " "].map(|t| Cell { text: t.into(), style: theme.fold() }).into();
    let style = theme.syntax(if tail.starts_with(|c: char| c.is_alphabetic()) { "keyword" } else { "punctuation" }).unwrap_or_default();
    let tail: Vec<Cell> = tail.chars().filter(|c| c.width() == Some(1)).take(TAIL).map(|c| Cell { text: c.to_string().into(), style }).collect();
    // (Only with room for all of it.)
    if !tail.is_empty() && end + 1 + cells.len() + 1 + tail.len() <= row.len() {
        cells.push(Cell::default());
        cells.extend(tail);
    }
    // With no room for the dots either, they are on top of the text's end.
    cells.truncate(row.len() - gutter);
    let from = (end + 1).min(row.len() - cells.len());
    let to = from + cells.len();
    row[from..to].clone_from_slice(&cells);
    from..to.min(from + 3)
}

/// As much is shown of what ends a fold.
const TAIL: usize = 24;

#[derive(Clone, PartialEq)]
struct Cell<'a> {
    /// Empty: the second half of the one before.
    text: Cow<'a, str>,
    style: Style,
}

impl Default for Cell<'_> {
    fn default() -> Self {
        Self { text: " ".into(), style: Style::default() }
    }
}

/// How a name looks. What isn't syntax is the theme's `[ui]`'s.
fn name(theme: &Theme, name: &str) -> Style {
    match name {
        SELECTION | SEARCH_MATCH | SEARCH_CURRENT => theme.ui(name),
        BRACKET => theme.bracket(),
        _ if name.starts_with("diagnostic.") => theme.problem(name),
        _ => theme.syntax(name).unwrap_or_default(),
    }
}

/// The mark at the left of a line that something is wrong in.
fn sign(theme: &Theme, severity: Severity) -> Style {
    let name = match severity {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Info => "info",
        Severity::Hint => "hint",
    };
    Style { fg: theme.ui(name).fg, ..Style::default() }
}

/// The spans of a line, asked about from left to right.
struct Marks {
    spans: Vec<(u32, u32, Style)>,
    /// The style until the next place where one starts or ends.
    now: Style,
    until: u32,
}

impl Marks {
    fn new(spans: Vec<(u32, u32, Style)>) -> Self {
        Self { spans, now: Style::default(), until: 0 }
    }

    fn at(&mut self, byte: u32) -> Style {
        if byte >= self.until {
            self.now = self.spans.iter().filter(|(s, e, _)| (*s..*e).contains(&byte)).fold(Style::default(), |under, (_, _, top)| under.with(*top));
            self.until = self.spans.iter().flat_map(|(s, e, _)| [*s, *e]).filter(|p| *p > byte).min().unwrap_or(u32::MAX);
        }
        self.now
    }
}

/// A character as it is shown: one that has no look of its own gets a sign for it.
fn visible(text: &str) -> Cow<'_, str> {
    match text.chars().next() {
        Some(c @ '\0'..='\x1f') => char::from_u32(0x2400 + c as u32).unwrap_or('?').to_string().into(),
        Some('\x7f') => "\u{2421}".into(),
        Some('\u{80}'..='\u{9f}') => "\u{fffd}".into(),
        _ => text.into(),
    }
}

fn number(row: &mut [Cell], view: &ViewFrame, line: u32, cursor: Option<Pos>, gutter: usize, theme: &Theme) {
    if !view.number && !view.relative_number {
        return;
    }
    let current = cursor.is_some_and(|c| c.line == line);
    // (Hidden lines don't count, as they don't for `j`.)
    let place = |line: u32| view.lines.binary_search_by_key(&line, |l| l.number).ok();
    let away = cursor.map_or(0, |c| match (place(c.line), place(line)) {
        (Some(a), Some(b)) => a.abs_diff(b) as u32,
        _ => c.line.abs_diff(line),
    });
    let n = if view.relative_number && !(current && view.number) { away } else { line + 1 };
    let style = theme.ui(if current { "line_number.current" } else { "line_number" });
    let text = n.to_string();
    let end = gutter.saturating_sub(3);
    for (i, c) in text.chars().enumerate() {
        if let Some(cell) = (end + i).checked_sub(text.len()).and_then(|col| row.get_mut(col)) {
            *cell = Cell { text: c.to_string().into(), style };
        }
    }
}

/// Change the rows that are different, after what is there went up by `moved` rows. (The renderer
/// keeps the others as laid out before.)
fn write(editor: &mut Editor, inks: &mut Inks, id: u64, cols: usize, rows: &[Vec<Cell>], moved: i64) {
    let mut grid = editor.grids.remove(&id).unwrap_or_else(|| Grid::new(cols, rows.len()));
    grid.resize(cols, rows.len());
    grid.scroll(0, rows.len(), 0, cols, moved);
    for (r, row) in rows.iter().enumerate() {
        grid.set_row(r, row.iter().map(|c| (&*c.text, inks.id(editor, c.style))));
    }
    editor.grids.insert(id, grid);
}

/// The place in the text that a cell shows, or the nearest one.
pub fn pos_at(view: &ViewFrame, shown: &Shown, row: usize, col: f32) -> Pos {
    let Some(&(number, of_line)) = shown.rows.get(row).or(shown.rows.last()) else { return Pos::default() };
    let Some(line) = view.lines.iter().find(|l| l.number == number) else { return Pos::new(number, 0) };
    let x = (col - shown.gutter as f32).max(0.0) + if view.wrap { 0.0 } else { view.left as f32 };
    // (Below the text it is the end of the last line.)
    let x = if row >= shown.rows.len() { f32::MAX } else { x };
    let room = room(view, shown.columns);
    // Right of the text it is the line's end, on its last row.
    let end = places(laid_out(line), room).find(|p| p.byte == line.text.len() && p.row == of_line);
    let past = end.is_some_and(|p| x >= p.x as f32);
    Pos::new(number, if past { line.text.len() as u32 } else { Cells.byte_at(laid_out(line), of_line, x, room) })
}

/// The line whose fold a click on this cell is for.
pub fn fold_at(shown: &Shown, row: usize, col: usize) -> Option<u32> {
    let arrow = shown.gutter.saturating_sub(2)..shown.gutter;
    let on = |f: &&FoldAt| (f.row == row && arrow.contains(&col)) || f.dots.as_ref().is_some_and(|(r, cols)| *r == row && cols.contains(&col));
    shown.folds.iter().find(on).map(|f| f.line)
}

/// The row and column of the grid that show `pos`, if any do.
pub fn cell_of(view: &ViewFrame, shown: &Shown, pos: Pos) -> Option<(usize, usize)> {
    let line = view.lines.iter().find(|l| l.number == pos.line)?;
    let place = places(laid_out(line), room(view, shown.columns)).take_while(|p| p.byte <= pos.byte as usize).last()?;
    let row = shown.rows.iter().position(|r| *r == (pos.line, place.row))?;
    let x = place.x.checked_sub(if view.wrap { 0 } else { view.left }).filter(|x| *x as usize <= shown.columns)?;
    Some((row, shown.gutter + x as usize))
}

/// How many rows the text moved up from `old` to `new` (down, if negative), when they show some
/// of the same lines.
pub fn moved(old: &Shown, new: &Shown) -> i64 {
    let (Some(first), Some(before)) = (new.rows.first(), old.rows.first()) else { return 0 };
    if let Some(i) = old.rows.iter().position(|r| r == first) {
        return i as i64;
    }
    new.rows.iter().position(|r| r == before).map_or(0, |i| -(i as i64))
}

/// The cursor's looks, one for each `mode_index`.
pub fn cursor_shapes() -> Vec<ModeInfo> {
    let cursor = |name: &str, cursor_shape, percentage| ModeInfo {
        name: name.into(),
        cursor_shape,
        cell_percentage: Some(percentage),
        blinkwait: 700,
        blinkon: 400,
        blinkoff: 250,
        ..Default::default()
    };
    vec![cursor("normal", CursorShape::Block, 100), cursor("insert", CursorShape::Vertical, 15), cursor("replace", CursorShape::Horizontal, 20)]
}

pub fn mode_index(mode: Mode) -> usize {
    match mode {
        Mode::Insert => 1,
        Mode::Replace => 2,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use ed_proto::{Area, Cursor, FileId, Span, StyledLine, ViewId};

    use super::*;

    fn view(lines: &[&str]) -> ViewFrame {
        let lines: Vec<StyledLine> = lines.iter().enumerate().map(|(i, l)| StyledLine { number: i as u32, text: (*l).into(), hints: vec![], spans: vec![], problem: None, change: None, fold: None }).collect();
        ViewFrame {
            view: ViewId(1),
            file: FileId(1),
            version: 0,
            area: Area { x: 0.0, y: 0.0, width: 1.0, height: 1.0 },
            top_line: 0,
            skipped_rows: 0,
            left: 0,
            line_count: lines.len() as u32,
            tab: 4,
            wrap: true,
            number: false,
            relative_number: false,
            cursor_line: false,
            cursors: vec![Cursor::default()],
            scopes: vec![],
            within: vec![],
            jump: None,
            lines,
        }
    }

    /// The rows of a grid of this size, and what is where.
    fn filled(view: &ViewFrame, cols: usize, rows: usize) -> (Vec<String>, Shown, Editor) {
        let mut editor = Editor::new();
        let shown = fill(&mut editor, &mut Inks::new(), &Theme::own(), view, &Lit::default(), 7, cols, rows, None);
        (editor.grid_text(7).iter().map(|r| r.trim_end().to_owned()).collect(), shown, editor)
    }

    #[test]
    fn long_lines_wrap_as_in_the_engine() {
        // (Five columns before the text, and one after it.)
        let mut v = view(&["abcdefgh", "a\tb", "日本語"]);
        let (text, shown, _) = filled(&v, 10, 7);
        assert_eq!(text, ["     abcd", "     efgh", "     a", "     b", "     日本", "     語", ""]);
        assert_eq!(shown.rows, [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1)]);
        assert_eq!((shown.gutter, shown.columns), (5, 4));
        // After a row that is full.
        v.cursors[0].pos = Pos::new(0, 8);
        assert_eq!(filled(&v, 10, 7).1.cursor, Some((1, 9)));
        // A top line that begins further up.
        v.skipped_rows = 1;
        let (text, shown, _) = filled(&v, 10, 2);
        assert_eq!((&text[..], &shown.rows[..]), (&["     efgh".to_owned(), "     a".to_owned()][..], &[(0, 1), (1, 0)][..]));
    }

    #[test]
    fn lines_that_are_not_wrapped_can_be_moved_sideways() {
        let mut v = view(&["abcdefgh", "日本語", ""]);
        (v.wrap, v.left) = (false, 3);
        v.cursors[0].pos = Pos::new(0, 4);
        let (text, shown, _) = filled(&v, 10, 3);
        assert_eq!(text, ["     defgh", "      語", ""]);
        assert_eq!(shown.cursor, Some((0, 6)));
        assert_eq!(pos_at(&v, &shown, 0, 6.0), Pos::new(0, 4));
    }

    #[test]
    fn hints_are_between_the_characters() {
        let hint = |byte, text: &str, of_next| ed_proto::Hint { at: Pos::new(0, byte), text: text.into(), of_next };
        let mut v = view(&["ab(c)", "d"]);
        v.lines[0].hints = vec![hint(2, ":i", false), hint(3, "x:", true), hint(5, " !", false)];
        let fill = |v: &ViewFrame, typing: bool| {
            let mut editor = Editor::new();
            let shown = fill(&mut editor, &mut Inks::new(), &Theme::own(), v, &Lit { typing, ..Lit::default() }, 7, 15, 3, None);
            (editor, shown)
        };
        let (editor, shown) = fill(&v, false);
        assert_eq!(editor.grid_text(7).iter().map(|r| r.trim_end()).collect::<Vec<_>>(), ["     ab:i(x:c)", "      !", "     d"]);
        let color = |col| editor.hl_attr(editor.grids[&7].cell(0, col).unwrap().hl_id).foreground;
        assert_eq!([6, 7, 8, 9].map(color), [None, Some(0x71839b), Some(0x71839b), None]);
        // A click on one is on the character that it is before.
        for ((row, col), byte) in [((0, 6.0), 1), ((0, 7.5), 2), ((0, 9.0), 2), ((0, 10.0), 3), ((0, 12.0), 3), ((1, 6.0), 5)] {
            assert_eq!(pos_at(&v, &shown, row, col), Pos::new(0, byte), "{row} {col}");
        }
        // What is typed comes before what is said of it, but after the name of an argument.
        for (byte, normal, typing) in [(2, (0, 9), (0, 7)), (3, (0, 12), (0, 12)), (5, (1, 7), (1, 5)), (1, (0, 6), (0, 6))] {
            v.cursors[0].pos.byte = byte;
            assert_eq!([false, true].map(|t| fill(&v, t).1.cursor), [Some(normal), Some(typing)], "{byte}");
        }
        assert_eq!(cell_of(&v, &shown, Pos::new(0, 3)), Some((0, 12)));
    }

    #[test]
    fn the_cursors_line_has_a_background() {
        let mut v = view(&["ab", "abcdefg"]);
        v.cursors[0].pos.line = 1;
        v.lines[1].spans = vec![Span { start: 0, end: 1, name: SELECTION.into() }, Span { start: 1, end: 2, name: BRACKET.into() }];
        let behind = |v: &ViewFrame| {
            let editor = filled(v, 11, 4).2;
            (0..4).map(|row| (0..11).map(|col| editor.hl_attr(editor.grids[&7].cell(row, col).unwrap().hl_id).background).collect()).collect::<Vec<Vec<_>>>()
        };
        let (line, selected, bracket) = (Some(0x29394f), Some(0x2b3b51), Some(0x3c5372));
        let row = [None, None, None, None, selected, bracket];
        assert_eq!(behind(&v)[1][1..7], row, "none without `cursorline`");
        v.cursor_line = true;
        let all = behind(&v);
        assert_eq!((&all[0], &all[3]), (&vec![None; 11], &vec![None; 11]));
        assert_eq!(all[1][..7], [None, None, None, None, line, selected, bracket], "not behind the numbers");
        // To the edge, in each of its rows.
        assert!(all[1][7..].iter().chain(&all[2][4..]).all(|c| *c == line), "{all:?}");
    }

    #[test]
    fn numbers() {
        let mut v = view(&["a", "b", "c"]);
        v.number = true;
        v.cursors[0].pos.line = 1;
        assert_eq!(filled(&v, 11, 3).0, ["    1   a", "    2   b", "    3   c"]);
        v.relative_number = true;
        assert_eq!(filled(&v, 11, 3).0, ["    1   a", "    2   b", "    1   c"]);
        v.number = false;
        assert_eq!(filled(&v, 11, 3).0, ["    1   a", "    0   b", "    1   c"]);
        v.line_count = 12345;
        assert_eq!((gutter(&v), shade(10), shade(5), shade(4)), (10, 9, 4, 0));
    }

    #[test]
    fn folds() {
        let mut v = view(&["fn a() {", "x", "y", "abcdefghij"]);
        v.number = true;
        v.lines[0].fold = Some(Folding::Closed("}".into()));
        v.lines[2].fold = Some(Folding::Open);
        v.lines[3].fold = Some(Folding::Closed("end".into()));
        v.lines.remove(1);
        v.cursors[0].pos.line = 2;
        v.relative_number = true;
        let (text, shown, _) = filled(&v, 23, 5);
        let closed = CHEVRONS[0];
        assert_eq!(text, [format!("    1 {closed} fn a() {{  ⋯  }}"), "    3   y".into(), format!("    1 {closed} abcdefghij  ⋯"), "".into(), "".into()]);
        for ((row, col), line) in [((0, 6), Some(0)), ((0, 7), Some(0)), ((0, 5), None), ((0, 8), None), ((0, 17), Some(0)), ((0, 19), Some(0)), ((0, 20), None), ((1, 6), Some(2)), ((2, 20), Some(3)), ((3, 6), None)] {
            assert_eq!(fold_at(&shown, row, col), line, "{row} {col}");
        }
        // The other arrows are there while the mouse is on the numbers.
        let mut editor = Editor::new();
        fill(&mut editor, &mut Inks::new(), &Theme::own(), &v, &Lit { arrows: true, ..Lit::default() }, 7, 23, 5, None);
        assert_eq!(editor.grid_text(7)[1].trim_end(), format!("    3 {} y", CHEVRONS[1]));
        // With no room after the text, the dots are on top of its end.
        assert_eq!(filled(&v, 19, 5).0[0], format!("    1 {closed} fn a() {{ ⋯"));
        assert_eq!(filled(&v, 15, 5).0[..2], [format!("    1 {closed} fn a()"), "         {  ⋯".into()]);
        assert_eq!(filled(&v, 3, 40).0.len(), 40);
    }

    #[test]
    fn a_line_at_the_edge_of_a_block() {
        let mut v = view(&["  if a {", "    b", "", "\tc\td", " # e  f", "  }"]);
        v.scopes = vec![Scope { first: 0, last: 5, column: 2 }, Scope { first: 1, last: 2, column: 4 }];
        assert_eq!([0, 2, 3, 6].map(|l| scope_at(&v, l).map(|s| s.first)), [Some(0), Some(1), Some(0), None]);
        let rows = |v: &ViewFrame| {
            let mut editor = Editor::new();
            let lit = Lit { scopes: vec![v.scopes[0]], ..Lit::default() };
            fill(&mut editor, &mut Inks::new(), &Theme::own(), v, &lit, 7, 20, 6, None);
            (0..6).map(|r| editor.grid_text(7)[r].replace(GUIDE, "|").trim_end().to_owned()).collect::<Vec<_>>()
        };
        // Not over text, and not on the lines that begin and end it.
        assert_eq!(rows(&v), ["       if a {", "       | b", "       |", "       | c   d", "      # e  f", "       }"]);
        // Moved sideways: it is still at the block's edge, or out of the split.
        (v.wrap, v.left) = (false, 1);
        assert_eq!(rows(&v)[1..4], ["      | b", "      |", "      | c   d"]);
        v.left = 3;
        assert_eq!(rows(&v)[1..4], ["      b", "", "      c   d"]);
    }

    #[test]
    fn a_place_in_the_text_for_every_cell() {
        let v = view(&["abcdefgh", "", "xy"]);
        let shown = filled(&v, 10, 9).1;
        for ((row, col), pos) in [((0, 5.4), (0, 0)), ((0, 8.0), (0, 3)), ((0, 9.9), (0, 3)), ((1, 0.0), (0, 4)), ((1, 9.5), (0, 8)), ((2, 7.0), (1, 0)), ((3, 6.0), (2, 1)), ((3, 7.0), (2, 2)), ((7, 1.0), (2, 2))] {
            assert_eq!(pos_at(&v, &shown, row, col), Pos::new(pos.0, pos.1), "{row} {col}");
        }
    }

    #[test]
    fn spans_go_on_top_of_each_other() {
        let mut v = view(&["fn x", ""]);
        let span = |start, end, name: &str| Span { start, end, name: name.into() };
        v.lines[0].spans = vec![span(0, 2, "keyword"), span(1, 5, SELECTION)];
        v.lines[1].spans = vec![span(0, 1, SELECTION)];
        let (_, _, editor) = filled(&v, 13, 2);
        let look = |row: usize, col: usize| {
            let attr = editor.hl_attr(editor.grids[&7].cell(row, col).unwrap().hl_id);
            (attr.foreground, attr.background)
        };
        let (keyword, selection) = (Some(0x9d79d6), Some(0x2b3b51));
        assert_eq!([5, 6, 7, 9, 10].map(|c| look(0, c)), [(keyword, None), (keyword, selection), (None, selection), (None, selection), (None, None)]);
        assert_eq!([look(1, 5), look(1, 6)], [(None, selection), (None, None)]);
    }

    #[test]
    fn letters_to_jump_by() {
        let mut v = view(&["foo\tfoo", "日日foo"]);
        let found = |start, end| Span { start, end, name: SEARCH_MATCH.into() };
        v.lines[0].spans = vec![Span { start: 0, end: 7, name: "keyword".into() }, found(0, 2), found(4, 7)];
        v.lines[1].spans = vec![found(0, 3)];
        v.jump = Some(vec![(Pos::new(0, 2), 'a'), (Pos::new(0, 7), 's'), (Pos::new(1, 3), 'd')]);
        let (text, _, editor) = filled(&v, 20, 2);
        assert_eq!(text, ["     foa foos", "     日d foo"]);
        let look = |row: usize, col: usize| {
            let attr = editor.hl_attr(editor.grids[&7].cell(row, col).unwrap().hl_id);
            (attr.foreground, attr.background)
        };
        let theme = Theme::own();
        let (keyword, letter, faint) = (Some(0x9d79d6), theme.jump(), theme.faint().fg);
        assert_eq!(look(0, 5), (keyword, theme.ui(SEARCH_MATCH).bg));
        assert_eq!([look(0, 7), look(0, 12), look(1, 7)], [(letter.fg, letter.bg); 3]);
        assert_eq!(look(1, 9), (faint, None));
    }

    #[test]
    fn what_is_wrong_is_marked() {
        let mut v = view(&["let x", "ok"]);
        v.number = true;
        v.lines[0].problem = Some(Severity::Warning);
        v.lines[0].spans = [(4, 5, "diagnostic.warning"), (0, 3, ed_proto::UNUSED)].map(|(start, end, name)| Span { start, end, name: name.into() }).to_vec();
        let (text, _, editor) = filled(&v, 15, 2);
        assert_eq!(text, [" ●  1   let x", "    2   ok"]);
        let look = |col: usize| editor.hl_attr(editor.grids[&7].cell(0, col).unwrap().hl_id).clone();
        assert_eq!((look(1).foreground, look(1).underline), (Some(0xdbc074), grid::Underline::None));
        assert_eq!((look(12).special, look(12).underline, look(12).foreground), (Some(0xdbc074), grid::Underline::Curl, None));
        assert_eq!((look(8).foreground, look(8).underline), (Some(0x738091), grid::Underline::None));
        v.number = false;
        assert_eq!(filled(&v, 15, 2).0, [" ●   let x", "     ok"]);
    }

    #[test]
    fn what_git_has_otherwise_is_marked_at_the_edge() {
        let mut v = view(&["abcdefgh", "b", "c", "d"]);
        v.number = true;
        let changes = [Some(Change::Modified), Some(Change::Added), None, Some(Change::RemovedBelow)];
        v.lines.iter_mut().zip(changes).for_each(|(l, c)| l.change = c);
        v.lines[1].problem = Some(Severity::Error);
        let (text, _, editor) = filled(&v, 13, 5);
        assert_eq!(text, ["▎   1   abcd", "▎       efgh", "▎●  2   b", "    3   c", "▁   4   d"]);
        let color = |row: usize, col: usize| editor.hl_attr(editor.grids[&7].cell(row, col).unwrap().hl_id).foreground;
        assert_eq!([color(0, 0), color(1, 0), color(2, 0), color(4, 0)], [Some(0x719cd6), Some(0x719cd6), Some(0x81b29a), Some(0xc94f6d)]);
        v.lines[0].change = Some(Change::RemovedAbove);
        v.number = false;
        assert_eq!(filled(&v, 10, 5).0, ["▔    abcd", "     efgh", "▎●   b", "     c", "▁    d"]);
        // There is no room for them.
        assert_eq!(filled(&v, 3, 5).0[0], "  a");
    }

    #[test]
    fn a_cell_for_every_place_that_shows() {
        let mut v = view(&["abcdefgh", "a\tb"]);
        let shown = filled(&v, 10, 3).1;
        for ((line, byte), cell) in [((0, 0), Some((0, 5))), ((0, 5), Some((1, 6))), ((0, 8), Some((1, 9))), ((1, 1), Some((2, 6))), ((1, 2), None), ((2, 0), None)] {
            assert_eq!(cell_of(&v, &shown, Pos::new(line, byte)), cell, "{line} {byte}");
        }
        (v.wrap, v.left) = (false, 3);
        let shown = filled(&v, 10, 3).1;
        assert_eq!([2, 3, 5, 8].map(|b| cell_of(&v, &shown, Pos::new(0, b))), [None, Some((0, 5)), Some((0, 7)), None]);
    }

    #[test]
    fn rows_that_stay_the_same_are_left_alone() {
        let (mut editor, mut inks, theme) = (Editor::new(), Inks::new(), Theme::own());
        let mut v = view(&["one", "two"]);
        let a = fill(&mut editor, &mut inks, &theme, &v, &Lit::default(), 7, 10, 2, None);
        let versions = |e: &Editor| [0, 1].map(|r| e.grids[&7].row_version(r));
        let before = versions(&editor);
        v.lines[1].text = "2".into();
        let b = fill(&mut editor, &mut inks, &theme, &v, &Lit::default(), 7, 10, 2, None);
        let after = versions(&editor);
        assert!(before[0] == after[0] && before[1] != after[1]);
        assert_eq!(moved(&a, &b), 0);
        // One line further down.
        v.lines.remove(0);
        v.top_line = 1;
        let c = fill(&mut editor, &mut inks, &theme, &v, &Lit::default(), 7, 10, 2, None);
        assert_eq!((moved(&b, &c), moved(&c, &b)), (1, -1));
        // The row that went up is still that row.
        v.lines.push(StyledLine { number: 2, text: "three".into(), ..v.lines[0].clone() });
        let d = fill(&mut editor, &mut inks, &theme, &v, &Lit::default(), 7, 10, 2, Some(&c));
        let before = versions(&editor);
        v.lines.remove(0);
        v.top_line = 2;
        fill(&mut editor, &mut inks, &theme, &v, &Lit::default(), 7, 10, 2, Some(&d));
        assert_eq!((versions(&editor)[0], editor.grid_text(7)[0].trim_end()), (before[1], "     thre"));
    }

    #[test]
    fn control_characters_have_a_sign() {
        assert_eq!(filled(&view(&["a\x1b\r\x7f"]), 10, 1).0, ["     a␛␍␡"]);
    }
}
