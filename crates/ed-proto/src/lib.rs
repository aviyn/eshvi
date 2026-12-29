//! The types Eshvi's engine and its GUI share: the commands that go in, the events that come out
//! (`messages.rs`), and what those and the core (`ed-core`) are made of.

mod arrangement;
mod folds;
mod found;
mod key;
mod lists;
mod messages;
mod scripts;
mod servers;

pub use arrangement::*;
pub use folds::{only_ends, Fold, Scope};
pub use found::*;
pub use key::{keys, notation, Key};
pub use lists::*;
pub use messages::*;
pub use scripts::*;
pub use servers::*;

/// A place in a file: its line, and the byte in that line, both from 0. Never a column on the
/// screen, nor a count of characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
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
    /// A block that goes to the end of each of its lines, as after `$`.
    pub to_ends: bool,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Down,
    Up,
    Right,
}

impl Side {
    /// Beside, not above or below.
    pub fn across(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    pub fn after(self) -> bool {
        matches!(self, Side::Right | Side::Down)
    }
}

/// The line between two parts of the window, which can be moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    /// Which one it is, as long as no split comes, goes or moves.
    pub id: u32,
    /// The parts are beside each other, so it goes down; else it goes across.
    pub across: bool,
    /// Where it is, in shares of the window: `at` in the direction it moves in, and `from` and
    /// `to` in the other.
    pub at: f32,
    pub from: f32,
    pub to: f32,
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

/// A line's text, and the hints that are shown in it, in their order.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub text: &'a str,
    pub hints: &'a [Hint],
}

impl<'a> From<&'a str> for Line<'a> {
    fn from(text: &'a str) -> Line<'a> {
        Line { text, hints: &[] }
    }
}

/// How lines are laid out, which the GUI knows and the engine asks: rows of a line are from 0,
/// and `x` is from the start of the row.
pub trait Layout: Send {
    /// How many rows `line` takes, at least 1.
    fn rows(&self, line: Line, room: Room) -> u32;
    /// Where the character at `byte` starts.
    fn x_of(&self, line: Line, byte: u32, room: Room) -> (u32, f32);
    /// The character that is at `x` in `row`, or the row's last one.
    fn byte_at(&self, line: Line, row: u32, x: f32, room: Room) -> u32;
}
