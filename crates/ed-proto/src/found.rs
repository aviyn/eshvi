//! Lists of places in files, to go to one after another, and replacing in many files.

use std::path::PathBuf;
use std::sync::Arc;

use crate::{Pos, Severity};

/// What `]q` goes through: what a search in files, `:g/pattern/` or `:make` found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// What was looked for, or run.
    pub title: String,
    /// Those of one file are together.
    pub places: Arc<Vec<FoundPlace>>,
    /// The one that was gone to last.
    pub at: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundPlace {
    pub path: PathBuf,
    pub pos: Pos,
    /// The line, or what is wrong with it.
    pub text: String,
    /// `None`: nothing is said to be wrong.
    pub severity: Option<Severity>,
}

/// What `:make` runs, and what that says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Build {
    Began { what: String, folder: PathBuf },
    /// The next of its output, as it came.
    Said(Vec<u8>),
    Ended { ok: bool, how: String },
}

/// Which place of the list to go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    /// So many further.
    Next(usize),
    Previous(usize),
    First,
    Last,
    /// By its number, from 0; or the last one again.
    To(Option<usize>),
}

/// A file's text, and what it is to be instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swap {
    pub path: PathBuf,
    pub old: Arc<str>,
    pub new: Arc<str>,
}
