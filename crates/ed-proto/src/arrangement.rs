//! Which files are open and how the window is divided, to be kept until the window opens again.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Fold, Pos};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    /// The open files, in the order of their tabs, without those that have no name.
    pub files: Vec<OpenFile>,
    pub splits: Option<Split>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenFile {
    pub path: PathBuf,
    /// Where the cursor was in it last.
    pub cursor: Pos,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Split {
    View(OneView),
    /// Side by side (`across`) or one above the other, each with its share.
    Group { across: bool, parts: Vec<(f32, Split)> },
}

/// What one split shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OneView {
    /// Its place in `Arrangement::files`; `None`: one without a name.
    pub file: Option<usize>,
    pub cursor: Pos,
    pub top: u32,
    /// The folds that are closed, in a text of so many lines.
    pub closed: Vec<Fold>,
    pub lines: u32,
    pub active: bool,
}
