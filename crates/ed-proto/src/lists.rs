//! The lists to choose from that aren't of files, names or problems.

use std::path::PathBuf;

use crate::Pos;

/// `:PickCommands` and its like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum List {
    /// Everything that can be done: the menus' items and the `:` commands.
    Commands,
    OpenFiles,
    /// The files that were open last, in any window.
    RecentFiles,
    /// The folders that were open last.
    RecentFolders,
    /// Those that git knows.
    GitFiles,
    /// The commits that changed the file, or the cursor's line.
    FileHistory,
    LineHistory,
    Lines,
    Marks,
    Jumps,
    Registers,
    Keymaps,
    /// The changes to the file, to go back to before or after one.
    Undo,
    CommandHistory,
    SearchHistory,
    Themes,
    /// The last list again, as it was left.
    Again,
}

/// What the engine knows for one of those.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    /// For the answer (`Command::Choose`).
    pub id: u64,
    pub list: List,
    pub rows: Vec<Choice>,
    /// The one to start on.
    pub selected: usize,
    /// The texts of the open files that aren't as on disk: the places are in these.
    pub unsaved: Vec<(PathBuf, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// Before `text`: a mark's or a register's name, or a keymap's modes.
    pub name: String,
    pub text: String,
    /// More about it.
    pub about: String,
    /// It is a place in this file. (One in a file without a name isn't said here.)
    pub place: Option<(PathBuf, Pos)>,
}
