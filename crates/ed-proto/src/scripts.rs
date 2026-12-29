//! What macros and plugins are made of, for the core that they work on and the Lua they are in.

use crate::{Pos, Shape};

/// A step of a macro: one whole command, as its file has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// `ed.normal(keys, text)`: a command, and what it inserts.
    Normal { keys: String, text: Option<String> },
    /// `ed.search(pattern)`: `/pattern`.
    Search(String),
    /// `ed.cmd(text)`: `:text`.
    Cmd(String),
    /// `ed.keys(keys)`: exactly these keys, whatever they leave open.
    Keys(String),
    /// `ed.paste(text)`: text that came at once, which isn't indented as typed text is.
    Paste(String),
    /// `ed.snippet(text)`: a snippet as VS Code has them. Tab goes through its places.
    Snippet(String),
}

/// Why a macro or a plugin ended before its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    pub text: String,
    /// A command couldn't be done, such as `j` on the last line. For a macro that is how it is
    /// meant to end.
    pub expected: bool,
}

impl Stopped {
    pub fn wrong(text: impl Into<String>) -> Stopped {
        Stopped { text: text.into(), expected: false }
    }
}

/// The lines a command is for when none are given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lines {
    /// It takes none.
    None,
    Cursor,
    All,
}

/// What an operator is to work on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Covered {
    pub from: Pos,
    /// Not in it.
    pub to: Pos,
    /// The last line that something of it is in.
    pub last: u32,
    pub shape: Shape,
}
