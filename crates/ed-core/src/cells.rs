//! The layout that counts cells: every character is one or two wide.

use ed_proto::{Layout, Room};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub struct Cells;

/// Every character of `line` with where it is (its byte, row and cell), then the line's end.
pub fn places<'a>(line: &'a str, room: Room) -> impl Iterator<Item = (usize, u32, u32)> + 'a {
    let width = (room.width as u32).max(1);
    let tab = room.tab.max(1);
    // Cells since the line's start, for tabs; then the place.
    let (mut cells, mut row, mut x) = (0, 0, 0);
    line.grapheme_indices(true).map(|(i, g)| (i, Some(g))).chain([(line.len(), None)]).map(move |(i, g)| {
        let wide = match g {
            None => 1,
            Some("\t") => tab - cells % tab,
            Some(g) => (g.width() as u32).max(1),
        };
        // (The end needs no row of its own.)
        if room.wrap && g.is_some() && x > 0 && x + wide > width {
            row += 1;
            x = 0;
        }
        let place = (i, row, x);
        cells += wide;
        x += wide;
        // A tab wider than what is left of its row goes on in the next.
        if room.wrap && g == Some("\t") && x > width {
            row += x / width;
            x %= width;
        }
        place
    })
}

impl Layout for Cells {
    fn rows(&self, line: &str, room: Room) -> u32 {
        // (Most lines are short, and all are asked about when the cursor goes far.)
        if !room.wrap || (line.len() < room.width as usize && line.is_ascii() && !line.contains('\t')) {
            return 1;
        }
        places(line, room).last().map_or(1, |(_, row, _)| row + 1)
    }

    fn x_of(&self, line: &str, byte: u32, room: Room) -> (u32, f32) {
        let (_, row, x) = places(line, room).take_while(|(i, ..)| *i <= byte as usize).last().unwrap_or_default();
        (row, x as f32)
    }

    fn byte_at(&self, line: &str, row: u32, x: f32, room: Room) -> u32 {
        let on = places(line, room).filter(|(i, r, _)| *r == row && (*i < line.len() || line.is_empty()));
        let mut best = None;
        for (i, _, start) in on {
            if best.is_none() || start as f32 <= x {
                best = Some(i);
            }
        }
        best.unwrap_or(line.len()) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping() {
        let room = Room { width: 4.0, tab: 4, wrap: true };
        assert_eq!(Cells.rows("", room), 1);
        assert_eq!(Cells.rows("abcd", room), 1);
        assert_eq!(Cells.rows("abcde", room), 2);
        assert_eq!(Cells.x_of("abcde", 4, room), (1, 0.0));
        assert_eq!(Cells.byte_at("abcdef", 1, 1.0, room), 5);
        assert_eq!(Cells.byte_at("abcdef", 1, 9.0, room), 5);
        // A character of two cells doesn't fit in the last one.
        assert_eq!(Cells.x_of("abc日", 3, room), (1, 0.0));
        assert_eq!(Cells.x_of("a\tb", 2, room), (1, 0.0));
        assert_eq!(Cells.rows("abcde", Room { wrap: false, ..room }), 1);
        assert_eq!(Cells.x_of("a\tb", 2, Room { wrap: false, ..room }), (0, 4.0));
    }
}
