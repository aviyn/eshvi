//! A float's border: how it is told from the cells of a grid (box drawing glyphs, a blank
//! frame, a shadow, or rules above and below), and its parts.

use grid::Cell;

const BORDER_CHARS: &str = "─│╭╮╰╯┌┐└┘═║╔╗╚╝━┃┏┓┗┛";
const HORIZONTAL_CHARS: &str = "─═━";

fn is_border(text: &str) -> bool {
    is_one_of(text, BORDER_CHARS)
}

fn is_one_of(text: &str, chars: &str) -> bool {
    let mut it = text.chars();
    it.next().is_some_and(|c| chars.contains(c)) && it.next().is_none()
}

/// A float's border drawn with box-drawing characters (or blank cells).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Border {
    pub(super) border_hl: u64,
    /// Highlight of the content, used for the hidden border cells.
    pub(super) inner_hl: u64,
    pub(super) kind: BorderKind,
    /// The edge is blank cells in the border's highlight (Neovim's `solid`
    /// border), not line glyphs.
    pub(super) blank: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BorderKind {
    /// All four sides: drawn as an outline along the layer's edge.
    Frame,
    /// Only a top and/or bottom edge (snacks' picker input and preview):
    /// drawn as a rule through the middle of that row.
    Rules { top: bool, bottom: bool },
    /// Neovim's `shadow` border: a see-through (blended) right column and
    /// bottom row. Left undrawn; the float gets the GUI's own shadow.
    Shadow,
}

/// Detect a float's border: a full box (all corners and both side edges)
/// of line glyphs; a shadow (`blended` tells which highlights are
/// see-through); a box of blank cells in a highlight of its own (`solid`);
/// else top/bottom rows that are all horizontal lines but for one title.
pub(super) fn detect_border(grid: &grid::Grid, blended: &dyn Fn(u64) -> bool) -> Option<Border> {
    let (w, h) = (grid.width(), grid.height());
    if w < 3 || h < 2 {
        return None;
    }
    let border_at = |r: usize, c: usize| grid.cell(r, c).is_some_and(|cell| is_border(&cell.text));
    let corners = [(0, 0), (0, w - 1), (h - 1, 0), (h - 1, w - 1)];
    let sides = |at: &dyn Fn(usize, usize) -> bool| {
        h >= 3 && corners.iter().all(|&(r, c)| at(r, c)) && (1..h - 1).all(|r| at(r, 0) && at(r, w - 1))
    };
    if sides(&border_at) {
        let (border_hl, inner_hl) = (grid.cell(0, 0)?.hl_id, grid.cell(1, 1)?.hl_id);
        return Some(Border { border_hl, inner_hl, kind: BorderKind::Frame, blank: false });
    }
    let blank_at = |r: usize, c: usize, hl: Option<u64>| {
        grid.cell(r, c).is_some_and(|cell| cell.text.trim().is_empty() && hl.is_none_or(|hl| cell.hl_id == hl))
    };
    let see_through = |r: usize, c: usize| blank_at(r, c, None) && grid.cell(r, c).is_some_and(|cell| blended(cell.hl_id));
    // (Not a float that is see-through as a whole, 'winblend'.)
    let solid_content = grid.cell(0, 0).is_some_and(|cell| !blended(cell.hl_id));
    if solid_content && (0..h).all(|r| see_through(r, w - 1)) && (0..w).all(|c| see_through(h - 1, c)) {
        let (border_hl, inner_hl) = (grid.cell(h - 1, w - 1)?.hl_id, grid.cell(0, 0)?.hl_id);
        return Some(Border { border_hl, inner_hl, kind: BorderKind::Shadow, blank: true });
    }
    let (border_hl, inner_hl) = (grid.cell(0, 0)?.hl_id, grid.cell(h.min(2) - 1, 1)?.hl_id);
    let solid = Border { border_hl, inner_hl, kind: BorderKind::Frame, blank: true };
    // A border row: all border, or with a title on it, which never spans
    // all the way from one corner to the other. A row of content between
    // side borders alone (blink.cmp's documentation: `border = { " ", "",
    // "", " ", "", "", " ", " " }`, padding on the left and right) does.
    let edge_row = |r: usize| {
        let cells = grid.row(r);
        let changes = cells.windows(2).filter(|p| solid.is_edge(&p[0]) != solid.is_edge(&p[1])).count();
        changes == 0 || (changes == 2 && (solid.is_edge(&cells[1]) || solid.is_edge(&cells[w - 2])))
    };
    if inner_hl != border_hl && sides(&|r, c| blank_at(r, c, Some(border_hl))) && edge_row(0) && edge_row(h - 1) {
        return Some(solid);
    }
    let (top, bottom) = (is_rule_row(grid, 0), is_rule_row(grid, h - 1));
    let rule_row = match (top, bottom) {
        (true, _) => 0,
        (false, true) => h - 1,
        (false, false) => return None,
    };
    // A float that is nothing but rules has no content to match.
    let content_row = (0..h).find(|&r| !(r == 0 && top || r == h - 1 && bottom))?;
    Some(Border {
        border_hl: grid.cell(rule_row, 0)?.hl_id,
        inner_hl: grid.cell(content_row, 0)?.hl_id,
        kind: BorderKind::Rules { top, bottom },
        blank: false,
    })
}


/// Whether `grid` (a float) has a border of any kind.
pub fn has_border(grid: &grid::Grid) -> bool {
    detect_border(grid, &|_| false).is_some()
}

/// Whether `grid` (a float) has a full box border, drawn as a frame.
pub fn has_frame(grid: &grid::Grid) -> bool {
    detect_border(grid, &|_| false).is_some_and(|b| b.kind == BorderKind::Frame)
}

/// A row of horizontal line glyphs, from edge to edge, except for one run of
/// other text (a title).
fn is_rule_row(grid: &grid::Grid, row: usize) -> bool {
    let line = |c: &Cell| is_one_of(&c.text, HORIZONTAL_CHARS);
    let cells = grid.row(row);
    let (Some(first), Some(last)) = (cells.first(), cells.last()) else { return false };
    if !line(first) || !line(last) {
        return false;
    }
    // Line, then at most one stretch of text, then line again.
    let changes = cells.windows(2).filter(|p| line(&p[0]) != line(&p[1])).count();
    changes == 0 || changes == 2
}

impl Border {
    /// The rows drawn as border: the outline's top and bottom, or the rules.
    pub(super) fn edge_rows(&self, height: usize) -> Vec<usize> {
        let last = height - 1;
        match self.kind {
            BorderKind::Frame => vec![0, last],
            BorderKind::Rules { top, bottom } => {
                [(top, 0), (bottom, last)].into_iter().filter_map(|(on, r)| on.then_some(r)).collect()
            }
            BorderKind::Shadow => Vec::new(),
        }
    }

    /// A cell of the edge itself: a line glyph, or for a blank border a
    /// blank cell in the border's highlight (not a title's padding).
    pub(super) fn is_edge(&self, cell: &Cell) -> bool {
        if self.blank {
            cell.text.trim().is_empty() && cell.hl_id == self.border_hl
        } else {
            is_border(&cell.text)
        }
    }

    /// The columns `[start, end)` of text on a top/bottom border row (a
    /// float's title or footer), if any.
    pub(super) fn label_span(&self, grid: &grid::Grid, row: usize) -> Option<(usize, usize)> {
        let w = grid.width();
        let cols: Vec<usize> = (1..w - 1).filter(|&c| grid.cell(row, c).is_some_and(|cell| !self.is_edge(cell))).collect();
        Some((*cols.first()?, cols.last()? + 1))
    }

    /// The label's columns without the blank cells padding it (`" Files "`).
    pub(super) fn trimmed_label(&self, grid: &grid::Grid, row: usize, (c0, c1): (usize, usize)) -> Option<(usize, usize)> {
        let cells = &grid.row(row)[c0..c1];
        let blank = |c: &Cell| c.text.trim().is_empty();
        let start = cells.iter().position(|c| !blank(c))?;
        let end = cells.iter().rposition(|c| !blank(c))? + 1;
        Some((c0 + start, c0 + end))
    }

    /// Whether the title row is drawn as a header strip inside the frame
    /// (only a full frame's top row).
    pub(super) fn is_header(&self, row: usize) -> bool {
        self.kind == BorderKind::Frame && row == 0
    }

    /// The column a header title starts at, lined up with the content: the
    /// first column with text on any row inside the frame (which-key indents
    /// its keys by one), at most a few columns in; 1 for an empty float
    /// (snacks' box, its input and list are floats of their own).
    pub(super) fn content_col(&self, grid: &grid::Grid) -> usize {
        let (w, h) = (grid.width(), grid.height());
        let first_text = |r: usize| (1..w - 1).find(|&c| grid.cell(r, c).is_some_and(|cell| !cell.text.trim().is_empty()));
        (1..h - 1).filter_map(first_text).min().unwrap_or(1).min(4)
    }

    /// A row with border glyphs replaced by blank content cells. Other text
    /// on the border (titles) is kept.
    pub(super) fn mask_row(&self, grid: &grid::Grid, row: usize) -> Vec<Cell> {
        let edge_row = self.edge_rows(grid.height()).contains(&row);
        let frame = self.kind == BorderKind::Frame;
        let last = grid.width() - 1;
        grid.row(row)
            .iter()
            .enumerate()
            .map(|(col, cell)| {
                if (edge_row || frame && (col == 0 || col == last)) && self.is_edge(cell) {
                    Cell { text: " ".into(), hl_id: self.inner_hl }
                } else {
                    cell.clone()
                }
            })
            .collect()
    }
}

/// A label on a border line hugs the right end when it was placed there
/// (a footer's hints); otherwise it starts at the left, like a section label.
pub(super) fn label_at_right(width: usize, (c0, c1): (usize, usize)) -> bool {
    let (before, after) = (c0.saturating_sub(1), width.saturating_sub(c1 + 1));
    after <= 2 && before > after
}

#[cfg(test)]
mod tests {
    use super::{detect_border, Border, BorderKind};
    use grid::{Grid, LineCell};

    fn grid_from(rows: &[&str], hl: u64) -> Grid {
        let w = rows[0].chars().count();
        let mut g = Grid::new(w, rows.len());
        for (r, s) in rows.iter().enumerate() {
            let cells: Vec<_> = s.chars().map(|c| LineCell { text: c.to_string(), hl_id: hl, repeat: 1 }).collect();
            g.put_line(r, 0, &cells);
        }
        g
    }

    #[test]
    fn detects_box_borders_and_keeps_titles() {
        let mut g = grid_from(&["╭ Hover ─╮", "│ text   │", "╰────────╯"], 7);
        g.put_line(1, 1, &[LineCell { text: " ".into(), hl_id: 9, repeat: 8 }]);
        let b = detect_border(&g, &|_| false).unwrap();
        assert_eq!(b, Border { border_hl: 7, inner_hl: 9, kind: BorderKind::Frame, blank: false });
        let top: String = b.mask_row(&g, 0).iter().map(|c| c.text.as_str()).collect();
        assert_eq!(top, "  Hover   ");
        // The title's columns, drawn on the outline; no footer.
        assert_eq!(b.label_span(&g, 0), Some((1, 8)));
        assert_eq!(b.label_span(&g, 2), None);
        // Drawn without its padding, as the frame's header.
        assert_eq!(b.trimmed_label(&g, 0, (1, 8)), Some((2, 7)));
        assert!(b.is_header(0) && !b.is_header(2));
        // The title lines up with the content's first text column.
        let keys = grid_from(&["╭ Space ─╮", "│ b  Bufs│", "│ e  Expl│", "╰────────╯"], 7);
        assert_eq!(detect_border(&keys, &|_| false).unwrap().content_col(&keys), 2);
        let empty = grid_from(&["╭ Box ─╮", "│      │", "│      │", "╰──────╯"], 7);
        assert_eq!(detect_border(&empty, &|_| false).unwrap().content_col(&empty), 1);
        assert!(detect_border(&grid_from(&["abc", "def", "ghi"], 0), &|_| false).is_none());
    }

    #[test]
    fn detects_solid_and_shadow_borders() {
        // `solid`: blank cells in the border's highlight (5) all round, with
        // a title in its own (6); content in 9.
        let mut g = grid_from(&["  Name  ", "        ", "        "], 5);
        g.put_line(0, 2, &[
            LineCell { text: "N".into(), hl_id: 6, repeat: 1 },
            LineCell { text: "a".into(), hl_id: 6, repeat: 1 },
            LineCell { text: "m".into(), hl_id: 6, repeat: 1 },
            LineCell { text: "e".into(), hl_id: 6, repeat: 1 },
        ]);
        g.put_line(1, 1, &[LineCell { text: "x".into(), hl_id: 9, repeat: 6 }]);
        let b = detect_border(&g, &|_| false).unwrap();
        assert_eq!(b, Border { border_hl: 5, inner_hl: 9, kind: BorderKind::Frame, blank: true });
        assert_eq!(b.label_span(&g, 0), Some((2, 6)));
        assert_eq!(b.label_span(&g, 2), None);
        let side: String = b.mask_row(&g, 1).iter().map(|c| c.text.as_str()).collect();
        assert_eq!(side, " xxxxxx ");
        // Padding in the content's own highlight is not a border.
        let plain = grid_from(&["    ", " ab ", "    "], 9);
        assert!(detect_border(&plain, &|_| false).is_none());
        // Padding on the sides alone (blink.cmp's docs): its first and last
        // rows are content, not a title and a footer.
        let mut sides = grid_from(&[" fn find() ", " Looks for ", " @return   "], 5);
        for r in 0..3 {
            sides.put_line(r, 1, &[LineCell { text: " ".into(), hl_id: 9, repeat: 9 }]);
        }
        assert!(detect_border(&sides, &|_| false).is_none());

        // `shadow`: a see-through right column and bottom row (highlight 8).
        let mut g = grid_from(&["ab ", "cd ", "   "], 9);
        g.put_line(0, 2, &[LineCell { text: " ".into(), hl_id: 8, repeat: 1 }]);
        g.put_line(1, 2, &[LineCell { text: " ".into(), hl_id: 8, repeat: 1 }]);
        g.put_line(2, 0, &[LineCell { text: " ".into(), hl_id: 8, repeat: 3 }]);
        let blended = |hl: u64| hl == 8;
        assert_eq!(detect_border(&g, &blended).unwrap().kind, BorderKind::Shadow);
        // Not without blending, nor for a float see-through as a whole.
        assert!(detect_border(&g, &|_| false).is_none());
        assert!(detect_border(&g, &|_| true).is_none());
    }

    #[test]
    fn detects_top_and_bottom_rules() {
        // snacks' picker preview: a rule with a title on top, no sides.
        let mut g = grid_from(&["── main.rs ──", "fn main() {} "], 7);
        g.put_line(1, 0, &[LineCell { text: "f".into(), hl_id: 9, repeat: 1 }]);
        let b = detect_border(&g, &|_| false).unwrap();
        assert_eq!(b, Border { border_hl: 7, inner_hl: 9, kind: BorderKind::Rules { top: true, bottom: false }, blank: false });
        let top: String = b.mask_row(&g, 0).iter().map(|c| c.text.as_str()).collect();
        assert_eq!(top, "   main.rs   ");
        assert_eq!(b.label_span(&g, 0), Some((2, 11)));
        assert!(!b.is_header(0));
        // Content rows keep their text, side glyphs included.
        let row: String = b.mask_row(&g, 1).iter().map(|c| c.text.as_str()).collect();
        assert_eq!(row, "fn main() {} ");

        // The picker's input: a rule below.
        let b = detect_border(&grid_from(&["> query", "───────"], 3), &|_| false).unwrap();
        assert_eq!(b.kind, BorderKind::Rules { top: false, bottom: true });
        assert_eq!(b.edge_rows(2), [1]);

        // Not rules: line glyphs that don't reach both edges, two titles,
        // or a float with nothing but rules.
        assert!(detect_border(&grid_from(&["── x", "text"], 0), &|_| false).is_none());
        assert!(detect_border(&grid_from(&["─ a ─ b ─", "text text"], 0), &|_| false).is_none());
        assert!(detect_border(&grid_from(&["───", "───"], 0), &|_| false).is_none());
    }

    #[test]
    fn labels_keep_a_right_placement_only() {
        use super::label_at_right;
        // "╰─── esc close ─╯": hints at the right stay there.
        assert!(label_at_right(20, (12, 18)));
        // Centered and left-placed labels start at the left.
        assert!(!label_at_right(20, (7, 13)));
        assert!(!label_at_right(20, (1, 6)));
        // A label filling the row.
        assert!(!label_at_right(8, (1, 7)));
    }

}
