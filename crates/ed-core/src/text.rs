//! A file's text. Lines end with a line feed; there is none after the last line, so a file
//! that ends with one (as most do) has it noted beside its text (`File::ending`).

use std::borrow::Cow;
use std::ops::Range;

use ed_proto::Pos;
use ropey::Rope;
use vimlet::TextSource;

#[derive(Clone, Debug, Default)]
pub struct Text(Rope);

impl Text {
    pub fn new(text: &str) -> Text {
        Text(Rope::from_str(text))
    }

    pub fn len(&self) -> usize {
        self.0.len_bytes()
    }

    /// How many lines there are, at least 1.
    pub fn lines(&self) -> usize {
        self.0.len_lines()
    }

    pub fn last_line(&self) -> usize {
        self.lines() - 1
    }

    /// Where line `line` starts; the end of the text, for one past the last.
    pub fn start(&self, line: usize) -> usize {
        if line >= self.lines() {
            self.len()
        } else {
            self.0.line_to_byte(line)
        }
    }

    /// Where line `line` ends, before its line feed.
    pub fn end(&self, line: usize) -> usize {
        if line >= self.last_line() {
            self.len()
        } else {
            self.0.line_to_byte(line + 1) - 1
        }
    }

    /// Line `line`, without its line feed.
    pub fn line(&self, line: usize) -> Cow<'_, str> {
        self.slice(self.start(line)..self.end(line))
    }

    pub fn line_of(&self, byte: usize) -> usize {
        self.0.byte_to_line(byte)
    }

    pub fn slice(&self, range: Range<usize>) -> Cow<'_, str> {
        self.0.byte_slice(range).into()
    }

    /// Whether the last line is empty.
    pub fn ends_empty(&self) -> bool {
        self.start(self.last_line()) == self.len()
    }

    /// The characters from `byte` on.
    pub fn chars_from(&self, byte: usize) -> impl Iterator<Item = char> + '_ {
        self.0.chars_at(self.0.byte_to_char(byte))
    }

    /// Those before `byte`, the last first.
    pub fn chars_before(&self, byte: usize) -> impl Iterator<Item = char> + '_ {
        self.0.chars_at(self.0.byte_to_char(byte)).reversed()
    }

    pub fn pos(&self, byte: usize) -> Pos {
        let line = self.line_of(byte);
        Pos::new(line as u32, (byte - self.start(line)) as u32)
    }

    /// `pos` in bytes from the start. One that isn't in the text gives the nearest place
    /// before it that is.
    pub fn at(&self, pos: Pos) -> usize {
        let line = (pos.line as usize).min(self.last_line());
        let mut at = (self.start(line) + pos.byte as usize).min(self.end(line));
        while !TextSource::is_char_boundary(self, at) {
            at -= 1;
        }
        at
    }

    /// `at`, unless that is inside of what is one character to its reader: then where that starts,
    /// or for `after` where it ends. (vimlet does nothing at a place inside of one.)
    pub fn between_characters(&self, at: usize, after: bool) -> usize {
        if at == 0 || at >= self.len() {
            return at.min(self.len());
        }
        // (After a change it can be between the bytes of a letter, which vimlet can't be asked about.)
        let letter = self.0.char_to_byte(self.0.byte_to_char(at));
        let mut start = if letter == 0 { 0 } else { self.prev_grapheme(letter) };
        let mut end = self.next_grapheme(start);
        if end == letter && letter < at {
            (start, end) = (letter, self.next_grapheme(letter));
        }
        // (A line break of Windows' is one too, where not all are. The cursor stays in its line.)
        if end == at {
            at
        } else if after && !self.slice(start..end).ends_with('\n') {
            end
        } else {
            start
        }
    }

    /// The first character of `line` that isn't blank, or the line's end.
    pub fn first_non_blank(&self, line: usize) -> usize {
        let text = self.line(line);
        self.start(line) + (text.len() - text.trim_start_matches([' ', '\t']).len())
    }

    pub fn replace(&mut self, range: Range<usize>, text: &str) {
        let from = self.0.byte_to_char(range.start);
        if !range.is_empty() {
            self.0.remove(from..self.0.byte_to_char(range.end));
        }
        if !text.is_empty() {
            self.0.insert(from, text);
        }
    }

    pub fn to_text(&self) -> String {
        self.0.to_string()
    }

    pub fn rope(&self) -> &Rope {
        &self.0
    }
}

/// The text as vimlet sees it: when its last line is empty, with a line feed after that too.
/// Otherwise a range of lines that ends where the text does could mean with that line or
/// without it. (`Core::edit` brings its edits back to the text.)
///
/// The last three are here because vimlet would read all the text before a line to find it.
impl TextSource for Text {
    fn len_bytes(&self) -> usize {
        self.len() + usize::from(self.ends_empty())
    }

    fn chunk_at(&self, byte: usize) -> (&str, usize) {
        if byte >= self.len() && self.ends_empty() {
            return ("\n", self.len());
        }
        let (chunk, start, _, _) = self.0.chunk_at_byte(byte);
        (chunk, start)
    }

    fn line_index(&self, byte: usize) -> usize {
        if byte > self.len() { self.lines() } else { self.line_of(byte) }
    }

    fn line_offset(&self, line: usize) -> usize {
        if line >= self.lines() { self.len_bytes() } else { self.start(line) }
    }

    fn line_start(&self, byte: usize) -> usize {
        self.line_offset(self.line_index(byte))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_between_characters() {
        let text = Text::new("a\u{301}\u{1f1f8}\u{1f1fa}\r\nb");
        let of = |at| (text.between_characters(at, false), text.between_characters(at, true));
        assert_eq!([of(0), of(1), of(3), of(7), of(11), of(12), of(13), of(14)], [(0, 0), (0, 3), (3, 3), (3, 11), (11, 11), (11, 11), (13, 13), (14, 14)]);
        // Between the bytes of a letter.
        assert_eq!([of(2), of(5), of(8)], [(0, 3), (3, 11), (3, 11)]);
        assert_eq!((Text::new("xöy").between_characters(2, false), Text::new("xöy").between_characters(2, true)), (1, 3));
    }

    #[test]
    fn lines_and_places() {
        let text = Text::new("one\ntwø\r\u{2028}x\n");
        assert_eq!(text.lines(), 3);
        assert_eq!(text.line(1), "twø\r\u{2028}x");
        assert_eq!(text.line(2), "");
        assert_eq!((text.start(2), text.end(2), text.start(9)), (text.len(), text.len(), text.len()));
        assert_eq!(text.pos(6), Pos::new(1, 2));
        assert_eq!(text.at(Pos::new(1, 3)), 6);
        assert_eq!(text.at(Pos::new(0, 99)), 3);
        assert_eq!(text.at(Pos::new(99, 0)), text.len());
        assert_eq!(Text::new("").lines(), 1);
        // What vimlet sees.
        assert_eq!(TextSource::slice(&text, 0, text.len_bytes()), "one\ntwø\r\u{2028}x\n\n");
        assert_eq!((text.next_line(text.len()), text.line_index(text.len() + 1)), (text.len() + 1, 3));
    }
}
