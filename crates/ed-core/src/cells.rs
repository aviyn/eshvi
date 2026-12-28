//! The layout that counts cells: every character is one or two wide.

use ed_proto::{Layout, Line, Room};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub struct Cells;

/// Something in a line that has cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows<'a> {
    Char(&'a str),
    /// A character of a hint.
    Hint(&'a str),
    End,
}

/// What is where in a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place<'a> {
    /// The text's byte that is there, or the one after a hint.
    pub byte: usize,
    pub row: u32,
    pub x: u32,
    /// How many cells it has.
    pub wide: u32,
    pub shows: Shows<'a>,
}

/// Every character of `line` with its hints, then the line's end.
pub fn places<'a>(line: Line<'a>, room: Room) -> impl Iterator<Item = Place<'a>> + 'a {
    let width = (room.width as u32).max(1);
    let tab = room.tab.max(1);
    // Cells since the line's start, for tabs; then the place.
    let (mut cells, mut row, mut x) = (0, 0, 0);
    let mut hints = line.hints.iter().peekable();
    let chars = line.text.grapheme_indices(true).map(|(i, g)| (i, Shows::Char(g))).chain([(line.text.len(), Shows::End)]);
    let all = chars.flat_map(move |(byte, shows)| {
        let mut here = Vec::new();
        while let Some(hint) = hints.next_if(|h| h.at.byte as usize <= byte || shows == Shows::End) {
            here.extend(hint.text.graphemes(true).map(|g| (byte, Shows::Hint(g))));
        }
        here.into_iter().chain([(byte, shows)])
    });
    all.map(move |(byte, shows)| {
        let tabs = shows == Shows::Char("\t");
        let wide = match shows {
            Shows::End => 1,
            Shows::Char(_) if tabs => tab - cells % tab,
            Shows::Char(g) | Shows::Hint(g) => (g.width() as u32).max(1),
        };
        // (The end needs no row of its own.)
        if room.wrap && shows != Shows::End && x > 0 && x + wide > width {
            row += 1;
            x = 0;
        }
        let place = Place { byte, row, x, wide, shows };
        cells += wide;
        x += wide;
        // A tab wider than what is left of its row goes on in the next.
        if room.wrap && tabs && x > width {
            row += x / width;
            x %= width;
        }
        place
    })
}

impl Layout for Cells {
    fn rows(&self, line: Line, room: Room) -> u32 {
        // (Most lines are short, and all are asked about when the cursor goes far.)
        let text = line.text;
        if !room.wrap || (line.hints.is_empty() && text.len() < room.width as usize && text.is_ascii() && !text.contains('\t')) {
            return 1;
        }
        places(line, room).last().map_or(1, |p| p.row + 1)
    }

    fn x_of(&self, line: Line, byte: u32, room: Room) -> (u32, f32) {
        let place = places(line, room).take_while(|p| p.byte <= byte as usize).last();
        place.map_or((0, 0.0), |p| (p.row, p.x as f32))
    }

    fn byte_at(&self, line: Line, row: u32, x: f32, room: Room) -> u32 {
        let end = line.text.len();
        let on = places(line, room).filter(|p| p.row == row && (p.byte < end || end == 0));
        let mut best = None;
        for place in on {
            if best.is_none() || place.x as f32 <= x {
                best = Some(place.byte);
            }
        }
        // (Only a hint after the text is in this row: the character before it.)
        best.or_else(|| line.text.grapheme_indices(true).next_back().map(|(i, _)| i).filter(|_| !line.hints.is_empty())).unwrap_or(end) as u32
    }
}

#[cfg(test)]
mod tests {
    use ed_proto::{Hint, Pos};

    use super::*;

    #[test]
    fn wrapping() {
        let room = Room { width: 4.0, tab: 4, wrap: true };
        assert_eq!(Cells.rows("".into(), room), 1);
        assert_eq!(Cells.rows("abcd".into(), room), 1);
        assert_eq!(Cells.rows("abcde".into(), room), 2);
        assert_eq!(Cells.x_of("abcde".into(), 4, room), (1, 0.0));
        assert_eq!(Cells.byte_at("abcdef".into(), 1, 1.0, room), 5);
        assert_eq!(Cells.byte_at("abcdef".into(), 1, 9.0, room), 5);
        // A character of two cells doesn't fit in the last one.
        assert_eq!(Cells.x_of("abc日".into(), 3, room), (1, 0.0));
        assert_eq!(Cells.x_of("a\tb".into(), 2, room), (1, 0.0));
        assert_eq!(Cells.rows("abcde".into(), Room { wrap: false, ..room }), 1);
        assert_eq!(Cells.x_of("a\tb".into(), 2, Room { wrap: false, ..room }), (0, 4.0));
    }

    #[test]
    fn hints_take_room() {
        let hint = |byte, text: &str| Hint { at: Pos::new(0, byte), text: text.into(), of_next: false };
        let room = Room { width: 5.0, tab: 4, wrap: true };
        let hints = [hint(1, ":i"), hint(3, "!")];
        let line = Line { text: "abc", hints: &hints };
        // `a:ibc`, then `!`.
        assert_eq!((Cells.rows(line, room), Cells.rows("abc".into(), room)), (2, 1));
        assert_eq!([0, 1, 2, 3].map(|b| Cells.x_of(line, b, room)), [(0, 0.0), (0, 3.0), (0, 4.0), (1, 1.0)]);
        // One is a place of what is after it.
        assert_eq!([0.0, 1.0, 2.0, 3.0, 4.0].map(|x| Cells.byte_at(line, 0, x, room)), [0, 1, 1, 1, 2]);
        assert_eq!(Cells.byte_at(line, 1, 0.0, room), 2);
        // One for a text that was longer is at the end.
        let line = Line { text: "", hints: &hints };
        assert_eq!((Cells.x_of(line, 0, room), Cells.byte_at(line, 0, 1.0, room)), ((0, 3.0), 0));
    }
}
