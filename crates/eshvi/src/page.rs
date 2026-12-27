//! A page of text on the grid: what the window shows until there are files to open.

use grid::{DefaultColors, Editor, Grid, HlAttr, HlId, LineCell};

/// The grid it is on.
pub const GRID: u64 = 1;

const TITLE: HlId = 1;
const FAINT: HlId = 2;
const WRONG: HlId = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    Plain,
    Title,
    Faint,
    /// An error.
    Wrong,
}

/// An editor in Eshvi's colors, with nothing on it.
pub fn editor() -> Editor {
    let mut editor = Editor::new();
    editor.default_colors = DefaultColors { fg: 0xcdcecf, bg: 0x192330, sp: 0xc94f6d };
    editor.hl.insert(TITLE, HlAttr { foreground: Some(0x719cd6), bold: true, ..Default::default() });
    editor.hl.insert(FAINT, HlAttr { foreground: Some(0x738091), ..Default::default() });
    editor.hl.insert(WRONG, HlAttr { foreground: Some(0xc94f6d), ..Default::default() });
    editor.hl_generation += 1;
    editor
}

/// The page's margins, in cells.
pub const LEFT: usize = 4;
const TOP: usize = 2;

/// Put `lines` on a grid of this size: wrapped at spaces, with a margin. Returns the row after
/// them.
pub fn fill(editor: &mut Editor, cols: usize, rows: usize, lines: &[(Look, String)]) -> usize {
    let mut grid = Grid::new(cols, rows);
    let mut next = TOP;
    let width = cols.saturating_sub(2 * LEFT).max(1);
    let rows_of = lines.iter().flat_map(|(look, text)| wrap(text, width).into_iter().map(move |row| (*look, row)));
    for ((look, text), row) in rows_of.zip(TOP..rows) {
        next = row + 1;
        let hl_id = match look {
            Look::Plain => 0,
            Look::Title => TITLE,
            Look::Faint => FAINT,
            Look::Wrong => WRONG,
        };
        let cells: Vec<LineCell> = text.chars().take(cols.saturating_sub(LEFT)).map(|c| LineCell { text: c.to_string(), hl_id, repeat: 1 }).collect();
        if !cells.is_empty() {
            grid.put_line(row, LEFT, &cells);
        }
    }
    editor.grids.insert(GRID, grid);
    next
}

/// `text` in rows of at most `width` characters, split at spaces; a longer word is cut.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    for word in text.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        let row = rows.last_mut().unwrap();
        let used = row.chars().count();
        if used > 0 && used + 1 + word.len() <= width {
            row.push(' ');
            row.extend(word);
            continue;
        }
        if used > 0 {
            rows.push(String::new());
        }
        while word.len() > width {
            let rest = word.split_off(width);
            rows.last_mut().unwrap().extend(word);
            rows.push(String::new());
            word = rest;
        }
        rows.last_mut().unwrap().extend(word);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_wrap_at_spaces() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefgh ij", 3), ["abc", "def", "gh", "ij"]);
        assert_eq!(wrap("", 3), [""]);
    }

    #[test]
    fn a_window_of_any_size_has_a_page() {
        let mut ed = editor();
        for (cols, rows) in [(80, 24), (5, 3), (1, 1)] {
            fill(&mut ed, cols, rows, &[(Look::Title, "Eshvi".into()), (Look::Plain, "some more text".into())]);
            assert_eq!((ed.grids[&GRID].width(), ed.grids[&GRID].height()), (cols, rows));
        }
        assert_eq!(fill(&mut ed, 80, 24, &[(Look::Title, "Eshvi".into())]), 3);
        assert_eq!(ed.grid_text(GRID)[2].trim_end(), "    Eshvi");
    }
}
