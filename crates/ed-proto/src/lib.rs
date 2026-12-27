//! The types Eshvi's engine and its GUI share. The commands and events themselves come with
//! the engine; so far these are what the core (`ed-core`) needs.

mod key;

pub use key::{keys, Key};

/// A place in a file: its line, and the byte in that line, both from 0. Never a column on the
/// screen, nor a count of characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub line: u32,
    pub byte: u32,
}

impl Pos {
    pub const fn new(line: u32, byte: u32) -> Pos {
        Pos { line, byte }
    }
}

/// A cursor, and what it has selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub pos: Pos,
    pub selection: Option<Selection>,
}

/// What is between the cursor and `anchor`, with both ends in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Pos,
    pub shape: Shape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    #[default]
    Chars,
    Lines,
    Block,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
    VisualBlock,
    /// Typing after `:`, `/` or `?`.
    Line,
    /// `:s///c` asks about a match.
    Confirm,
}

/// One split.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ViewId(pub u32);

/// One open file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

/// A split's share of the window: all of it is `0, 0, 1, 1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One change to a file's text: what was from `start` to `old_end` now is from `start` to
/// `new_end`. A version's changes are in the order they were made, each in the text that the
/// one before it left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub start: Pos,
    pub old_end: Pos,
    pub new_end: Pos,
    /// `start`, in bytes from the start of the file.
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

/// The room that lines are laid out in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// In the layout's own units: cells, for one that counts cells.
    pub width: f32,
    /// How many spaces a tab goes to a multiple of.
    pub tab: u32,
    /// Whether a line too long for `width` goes on in another row.
    pub wrap: bool,
}

/// How lines are laid out, which the GUI knows and the engine asks: rows of a line are from 0,
/// and `x` is from the start of the row.
pub trait Layout: Send {
    /// How many rows `line` takes, at least 1.
    fn rows(&self, line: &str, room: Room) -> u32;
    /// Where the character at `byte` starts.
    fn x_of(&self, line: &str, byte: u32, room: Room) -> (u32, f32);
    /// The character that is at `x` in `row`, or the row's last one.
    fn byte_at(&self, line: &str, row: u32, x: f32, room: Room) -> u32;
}
