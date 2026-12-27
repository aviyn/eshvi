//! A split's text on its grid: the lines of a `ViewFrame`, wrapped as the engine does, with
//! their numbers and in the theme's colors.

use std::collections::HashMap;

use ed_engine::{places, Cells};
use ed_proto::{Change, Layout, Mode, Pos, Room, Severity, ViewFrame, SEARCH_CURRENT, SEARCH_MATCH, SELECTION};
use grid::{CursorShape, Editor, Grid, HlId, LineCell, ModeInfo};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::theme::{Style, Theme, LAST_GROUP};

/// The highlights in use on the grids: each style once.
pub struct Inks {
    ids: HashMap<Style, HlId>,
}

impl Inks {
    pub fn new() -> Self {
        Self { ids: HashMap::new() }
    }

    fn id(&mut self, editor: &mut Editor, style: Style) -> HlId {
        if style == Style::default() {
            return 0;
        }
        let next = LAST_GROUP + 1 + self.ids.len() as HlId;
        *self.ids.entry(style).or_insert_with(|| {
            editor.hl.insert(next, style.attr());
            next
        })
    }
}

/// The columns before the text: one at the very edge for what is different from what git has,
/// one for what is wrong in a line, the line numbers if `view` shows them, and an empty one.
pub fn gutter(view: &ViewFrame) -> usize {
    MARKS + if view.number || view.relative_number { (view.line_count.max(1).ilog10() as usize + 1).max(3) } else { 0 }
}

/// The columns of the gutter without the numbers.
const MARKS: usize = 3;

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
}

fn room(view: &ViewFrame, columns: usize) -> Room {
    Room { width: columns as f32, tab: view.tab, wrap: view.wrap }
}

/// Put what `view` shows on the grid `id` of this size.
pub fn fill(editor: &mut Editor, inks: &mut Inks, theme: &Theme, view: &ViewFrame, id: u64, cols: usize, rows: usize) -> Shown {
    let gutter = gutter(view).min(cols.saturating_sub(1));
    let columns = cols.saturating_sub(gutter + SPARE).max(1);
    let mut shown = Shown { gutter, columns, ..Shown::default() };
    let cursor = view.cursors.first().map(|c| c.pos);
    let mut out: Vec<Vec<Cell>> = Vec::with_capacity(rows);
    for line in &view.lines {
        if out.len() >= rows {
            break;
        }
        let skip = if line.number == view.top_line { view.skipped_rows } else { 0 };
        let here = cursor.filter(|c| c.line == line.number);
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
            if let Some(problem) = line.problem.filter(|_| gutter >= MARKS) {
                out[first][1] = Cell { text: "●".into(), style: sign(theme, problem) };
            }
        }
        let left = if view.wrap { 0 } else { view.left };
        let mut cells = 0;
        let mut spans = Marks::new(line.spans.iter().map(|s| (s.start, s.end, name(theme, &s.name))).collect());
        let texts = line.text.graphemes(true).map(Some).chain([None]);
        for ((at, row, x), text) in places(&line.text, room(view, columns)).zip(texts) {
            let wide = match text {
                None => 1,
                Some("\t") => view.tab.max(1) - cells % view.tab.max(1),
                Some(t) => (t.width() as u32).max(1),
            };
            cells += wide;
            if row < skip {
                continue;
            }
            let row = row - skip;
            if first + row as usize >= rows {
                break;
            }
            add(&mut out, row);
            if here.is_some_and(|c| c.byte as usize == at) && x >= left && (x - left) as usize <= columns {
                shown.cursor = Some((first + row as usize, (gutter + (x - left) as usize).min(cols - 1)));
            }
            let style = spans.at(at as u32);
            if text.is_none() && style == Style::default() {
                continue;
            }
            // (The line's end is a cell of its own only when it is selected.)
            for (i, x) in (x..x + wide).enumerate() {
                let Some(col) = x.checked_sub(left).map(|x| gutter + x as usize).filter(|c| *c < cols) else { continue };
                let text = match text {
                    Some("\t") | None => " ".to_owned(),
                    // (One that is cut off at the left.)
                    Some(_) if i > 0 && x == left => " ".to_owned(),
                    Some(_) if i > 0 => String::new(),
                    Some(t) => visible(t),
                };
                out[first + row as usize][col] = Cell { text, style };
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
    }
    out.resize(rows, vec![Cell::default(); cols]);
    write(editor, inks, id, cols, &out);
    shown
}

#[derive(Clone, PartialEq)]
struct Cell {
    /// Empty: the second half of the one before.
    text: String,
    style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Self { text: " ".into(), style: Style::default() }
    }
}

/// How a name looks. What isn't syntax is the theme's `[ui]`'s.
fn name(theme: &Theme, name: &str) -> Style {
    match name {
        SELECTION | SEARCH_MATCH | SEARCH_CURRENT => theme.ui(name),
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
fn visible(text: &str) -> String {
    match text.chars().next() {
        Some(c @ '\0'..='\x1f') => char::from_u32(0x2400 + c as u32).unwrap_or('?').to_string(),
        Some('\x7f') => '\u{2421}'.to_string(),
        Some('\u{80}'..='\u{9f}') => '\u{fffd}'.to_string(),
        _ => text.to_owned(),
    }
}

fn number(row: &mut [Cell], view: &ViewFrame, line: u32, cursor: Option<Pos>, gutter: usize, theme: &Theme) {
    if !view.number && !view.relative_number {
        return;
    }
    let current = cursor.is_some_and(|c| c.line == line);
    let away = cursor.map_or(0, |c| c.line.abs_diff(line));
    let n = if view.relative_number && !(current && view.number) { away } else { line + 1 };
    let style = theme.ui(if current { "line_number.current" } else { "line_number" });
    let text = n.to_string();
    // (A column between them and the text.)
    let end = gutter.saturating_sub(1);
    for (i, c) in text.chars().enumerate() {
        if let Some(cell) = (end + i).checked_sub(text.len()).and_then(|col| row.get_mut(col)) {
            *cell = Cell { text: c.to_string(), style };
        }
    }
}

/// Change the rows that are different. (The renderer keeps the others as laid out before.)
fn write(editor: &mut Editor, inks: &mut Inks, id: u64, cols: usize, rows: &[Vec<Cell>]) {
    let mut grid = editor.grids.remove(&id).unwrap_or_else(|| Grid::new(cols, rows.len()));
    grid.resize(cols, rows.len());
    for (r, row) in rows.iter().enumerate() {
        let cells: Vec<LineCell> = row.iter().map(|c| LineCell { text: c.text.clone(), hl_id: inks.id(editor, c.style), repeat: 1 }).collect();
        let same = grid.row(r).iter().zip(&cells).all(|(a, b)| a.text == b.text && a.hl_id == b.hl_id);
        if !same {
            grid.put_line(r, 0, &cells);
        }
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
    let byte = Cells.byte_at(&line.text, of_line, x, room);
    // Right of the text it is the line's end, on its last row.
    let past = |byte: u32| {
        let last = Cells.rows(&line.text, room).saturating_sub(1) == of_line;
        let end = Cells.x_of(&line.text, line.text.len() as u32, room).1;
        if last && x >= end { line.text.len() as u32 } else { byte }
    };
    Pos::new(number, past(byte))
}

/// The row and column of the grid that show `pos`, if any do.
pub fn cell_of(view: &ViewFrame, shown: &Shown, pos: Pos) -> Option<(usize, usize)> {
    let line = view.lines.iter().find(|l| l.number == pos.line)?;
    let (_, of_line, x) = places(&line.text, room(view, shown.columns)).take_while(|(at, ..)| *at <= pos.byte as usize).last()?;
    let row = shown.rows.iter().position(|r| *r == (pos.line, of_line))?;
    let x = x.checked_sub(if view.wrap { 0 } else { view.left }).filter(|x| *x as usize <= shown.columns)?;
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
        let lines: Vec<StyledLine> = lines.iter().enumerate().map(|(i, l)| StyledLine { number: i as u32, text: (*l).into(), spans: vec![], problem: None, change: None }).collect();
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
            cursors: vec![Cursor::default()],
            within: vec![],
            lines,
        }
    }

    /// The rows of a grid of this size, and what is where.
    fn filled(view: &ViewFrame, cols: usize, rows: usize) -> (Vec<String>, Shown, Editor) {
        let mut editor = Editor::new();
        let shown = fill(&mut editor, &mut Inks::new(), &Theme::own(), view, 7, cols, rows);
        (editor.grid_text(7).iter().map(|r| r.trim_end().to_owned()).collect(), shown, editor)
    }

    #[test]
    fn long_lines_wrap_as_in_the_engine() {
        // (Three columns before the text, and one after it.)
        let mut v = view(&["abcdefgh", "a\tb", "日本語"]);
        let (text, shown, _) = filled(&v, 8, 7);
        assert_eq!(text, ["   abcd", "   efgh", "   a", "   b", "   日本", "   語", ""]);
        assert_eq!(shown.rows, [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1)]);
        assert_eq!((shown.gutter, shown.columns), (3, 4));
        // After a row that is full.
        v.cursors[0].pos = Pos::new(0, 8);
        assert_eq!(filled(&v, 8, 7).1.cursor, Some((1, 7)));
        // A top line that begins further up.
        v.skipped_rows = 1;
        let (text, shown, _) = filled(&v, 8, 2);
        assert_eq!((&text[..], &shown.rows[..]), (&["   efgh".to_owned(), "   a".to_owned()][..], &[(0, 1), (1, 0)][..]));
    }

    #[test]
    fn lines_that_are_not_wrapped_can_be_moved_sideways() {
        let mut v = view(&["abcdefgh", "日本語", ""]);
        (v.wrap, v.left) = (false, 3);
        v.cursors[0].pos = Pos::new(0, 4);
        let (text, shown, _) = filled(&v, 8, 3);
        assert_eq!(text, ["   defgh", "    語", ""]);
        assert_eq!(shown.cursor, Some((0, 4)));
        assert_eq!(pos_at(&v, &shown, 0, 4.0), Pos::new(0, 4));
    }

    #[test]
    fn numbers() {
        let mut v = view(&["a", "b", "c"]);
        v.number = true;
        v.cursors[0].pos.line = 1;
        assert_eq!(filled(&v, 10, 3).0, ["    1 a", "    2 b", "    3 c"]);
        v.relative_number = true;
        assert_eq!(filled(&v, 10, 3).0, ["    1 a", "    2 b", "    1 c"]);
        v.number = false;
        assert_eq!(filled(&v, 10, 3).0, ["    1 a", "    0 b", "    1 c"]);
        v.line_count = 12345;
        assert_eq!(gutter(&v), 8);
    }

    #[test]
    fn a_place_in_the_text_for_every_cell() {
        let v = view(&["abcdefgh", "", "xy"]);
        let shown = filled(&v, 8, 9).1;
        for ((row, col), pos) in [((0, 3.4), (0, 0)), ((0, 6.0), (0, 3)), ((0, 7.9), (0, 3)), ((1, 0.0), (0, 4)), ((1, 7.5), (0, 8)), ((2, 5.0), (1, 0)), ((3, 4.0), (2, 1)), ((3, 5.0), (2, 2)), ((7, 1.0), (2, 2))] {
            assert_eq!(pos_at(&v, &shown, row, col), Pos::new(pos.0, pos.1), "{row} {col}");
        }
    }

    #[test]
    fn spans_go_on_top_of_each_other() {
        let mut v = view(&["fn x", ""]);
        let span = |start, end, name: &str| Span { start, end, name: name.into() };
        v.lines[0].spans = vec![span(0, 2, "keyword"), span(1, 5, SELECTION)];
        v.lines[1].spans = vec![span(0, 1, SELECTION)];
        let (_, _, editor) = filled(&v, 11, 2);
        let look = |row: usize, col: usize| {
            let attr = editor.hl_attr(editor.grids[&7].cell(row, col).unwrap().hl_id);
            (attr.foreground, attr.background)
        };
        let (keyword, selection) = (Some(0x9d79d6), Some(0x2b3b51));
        assert_eq!([3, 4, 5, 7, 8].map(|c| look(0, c)), [(keyword, None), (keyword, selection), (None, selection), (None, selection), (None, None)]);
        assert_eq!([look(1, 3), look(1, 4)], [(None, selection), (None, None)]);
    }

    #[test]
    fn what_is_wrong_is_marked() {
        let mut v = view(&["let x", "ok"]);
        v.number = true;
        v.lines[0].problem = Some(Severity::Warning);
        v.lines[0].spans = [(4, 5, "diagnostic.warning"), (0, 3, ed_proto::UNUSED)].map(|(start, end, name)| Span { start, end, name: name.into() }).to_vec();
        let (text, _, editor) = filled(&v, 14, 2);
        assert_eq!(text, [" ●  1 let x", "    2 ok"]);
        let look = |col: usize| editor.hl_attr(editor.grids[&7].cell(0, col).unwrap().hl_id).clone();
        assert_eq!((look(1).foreground, look(1).underline), (Some(0xdbc074), grid::Underline::None));
        assert_eq!((look(10).special, look(10).underline, look(10).foreground), (Some(0xdbc074), grid::Underline::Curl, None));
        assert_eq!((look(6).foreground, look(6).underline), (Some(0x738091), grid::Underline::None));
        v.number = false;
        assert_eq!(filled(&v, 14, 2).0, [" ● let x", "   ok"]);
    }

    #[test]
    fn what_git_has_otherwise_is_marked_at_the_edge() {
        let mut v = view(&["abcdefgh", "b", "c", "d"]);
        v.number = true;
        let changes = [Some(Change::Modified), Some(Change::Added), None, Some(Change::RemovedBelow)];
        v.lines.iter_mut().zip(changes).for_each(|(l, c)| l.change = c);
        v.lines[1].problem = Some(Severity::Error);
        let (text, _, editor) = filled(&v, 11, 5);
        assert_eq!(text, ["▎   1 abcd", "▎     efgh", "▎●  2 b", "    3 c", "▁   4 d"]);
        let color = |row: usize, col: usize| editor.hl_attr(editor.grids[&7].cell(row, col).unwrap().hl_id).foreground;
        assert_eq!([color(0, 0), color(1, 0), color(2, 0), color(4, 0)], [Some(0x719cd6), Some(0x719cd6), Some(0x81b29a), Some(0xc94f6d)]);
        v.lines[0].change = Some(Change::RemovedAbove);
        v.number = false;
        assert_eq!(filled(&v, 8, 5).0, ["▔  abcd", "   efgh", "▎● b", "   c", "▁  d"]);
        // There is no room for them.
        assert_eq!(filled(&v, 3, 5).0[0], "  a");
    }

    #[test]
    fn a_cell_for_every_place_that_shows() {
        let mut v = view(&["abcdefgh", "a\tb"]);
        let shown = filled(&v, 8, 3).1;
        for ((line, byte), cell) in [((0, 0), Some((0, 3))), ((0, 5), Some((1, 4))), ((0, 8), Some((1, 7))), ((1, 1), Some((2, 4))), ((1, 2), None), ((2, 0), None)] {
            assert_eq!(cell_of(&v, &shown, Pos::new(line, byte)), cell, "{line} {byte}");
        }
        (v.wrap, v.left) = (false, 3);
        let shown = filled(&v, 8, 3).1;
        assert_eq!([2, 3, 5, 8].map(|b| cell_of(&v, &shown, Pos::new(0, b))), [None, Some((0, 3)), Some((0, 5)), None]);
    }

    #[test]
    fn rows_that_stay_the_same_are_left_alone() {
        let (mut editor, mut inks, theme) = (Editor::new(), Inks::new(), Theme::own());
        let mut v = view(&["one", "two"]);
        let a = fill(&mut editor, &mut inks, &theme, &v, 7, 9, 2);
        let versions = |e: &Editor| [0, 1].map(|r| e.grids[&7].row_version(r));
        let before = versions(&editor);
        v.lines[1].text = "2".into();
        let b = fill(&mut editor, &mut inks, &theme, &v, 7, 9, 2);
        let after = versions(&editor);
        assert!(before[0] == after[0] && before[1] != after[1]);
        assert_eq!(moved(&a, &b), 0);
        // One line further down.
        v.lines.remove(0);
        v.top_line = 1;
        let c = fill(&mut editor, &mut inks, &theme, &v, 7, 9, 2);
        assert_eq!((moved(&b, &c), moved(&c, &b)), (1, -1));
    }

    #[test]
    fn control_characters_have_a_sign() {
        assert_eq!(filled(&view(&["a\x1b\r\x7f"]), 9, 1).0, ["   a␛␍␡"]);
    }
}
