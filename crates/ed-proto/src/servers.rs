//! What language servers know, as the engine hands it to the GUI.

use std::path::PathBuf;
use std::sync::Arc;

use crate::{FileId, Pos, ViewId};

/// `lsp.server("rust_analyzer", { cmd = { "rust-analyzer" }, filetypes = { "rust" }, … })`
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    /// The program and its arguments.
    pub cmd: Vec<String>,
    /// The languages it is for.
    pub filetypes: Vec<String>,
    /// Files or folders that are in a project's folder, the one to look for first first.
    pub root_markers: Vec<String>,
    /// It isn't started for a file whose folders have none of those.
    pub needs_root: bool,
    /// In JSON; empty: none.
    pub settings: String,
    pub init_options: String,
    pub env: Vec<(String, String)>,
}

/// One that runs, for a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Running {
    /// What it calls itself, or else its name in the settings.
    pub name: String,
    pub root: PathBuf,
    /// What it can be asked with `workspace/executeCommand`.
    pub commands: Vec<String>,
    /// It counts places in a line in bytes, not in UTF-16.
    pub utf8: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    /// What the text that it is about is called in a span.
    pub fn span(self) -> &'static str {
        match self {
            Severity::Error => "diagnostic.error",
            Severity::Warning => "diagnostic.warning",
            Severity::Info => "diagnostic.info",
            Severity::Hint => "diagnostic.hint",
        }
    }
}

/// Something that is wrong with a text, or could be better.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: Pos,
    pub end: Pos,
    pub severity: Severity,
    pub message: String,
    /// Who says so (`rustc`), and what it calls it (`E0425`); each can be empty.
    pub source: String,
    pub code: String,
    /// It is about code that nothing uses.
    pub unused: bool,
}

/// One of a list, with the columns where it starts and ends as other programs count them: in
/// UTF-16 units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub is: Diagnostic,
    pub utf16: (u32, u32),
}

/// How many problems a file has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problems {
    pub path: PathBuf,
    pub errors: u32,
    pub warnings: u32,
}

/// About what is at a place, until the next key.
#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    pub view: ViewId,
    pub at: Pos,
    pub about: About,
}

#[derive(Clone, Debug, PartialEq)]
pub enum About {
    /// In Markdown.
    Hover(String),
    Diagnostics(Vec<Diagnostic>),
}

/// The functions that a call can be of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signatures {
    pub list: Vec<Signature>,
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    pub parameters: Vec<Parameter>,
    /// The parameter that is being typed.
    pub active: Option<usize>,
}

/// A part of the signature's label, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parameter {
    pub start: usize,
    pub end: usize,
    pub docs: String,
}

/// The menu of what a word can be completed to.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub view: ViewId,
    /// Where the word starts.
    pub at: Pos,
    pub items: Arc<[CompletionItem]>,
    pub selected: usize,
    /// About the selected one, in Markdown, once that was asked for.
    pub docs: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    /// What it is, by the name servers have for it (`Function`); empty: a word of the text.
    pub kind: &'static str,
    /// Its type, or where it is from.
    pub detail: String,
}

/// A list to choose a place from.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub title: String,
    pub items: Vec<PickerItem>,
    /// The items are for what is typed (`Command::PickerQuery`, `Event::PickerItems`).
    pub live: bool,
    /// The one to start on.
    pub selected: usize,
    /// The texts of the open files that aren't as on disk: the places are in these.
    pub unsaved: Vec<(PathBuf, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PickerItem {
    pub path: PathBuf,
    pub pos: Pos,
    pub what: Listed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Listed {
    /// Its line, and the bytes of it that it is.
    Place { line: String, start: usize, end: usize },
    /// `depth`: how many others it is in. `of`: more about it, such as what it is in.
    Symbol { name: String, kind: &'static str, depth: usize, of: String },
    Diagnostic(Diagnostic),
}

/// What a server is at: a percentage is from 0 to 100.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub server: String,
    pub task: String,
    pub percent: Option<u32>,
}

/// Something that a server can do about the cursor's place, or about what is selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub title: String,
    /// "Quick Fix", "Extract"… Empty if it isn't known.
    pub kind: &'static str,
}

/// Something that a server says between the words of a text, such as a type that isn't written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub at: Pos,
    /// With the spaces around it.
    pub text: Arc<str>,
    /// It is about what is after it, such as an argument's name, not about what is before it.
    pub of_next: bool,
}

/// A name that a file defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub detail: String,
    /// As servers call it (`Function`); that of a heading in Markdown is `H1` to `H6`.
    pub kind: &'static str,
    /// All of it, with its body.
    pub start: Pos,
    pub end: Pos,
    /// Its name.
    pub at: Pos,
    /// How many others it is in.
    pub depth: usize,
}

/// What the active file defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Names {
    pub file: FileId,
    /// In the order of the text, each before those that are in it, or why nobody knows them.
    pub list: Result<Arc<[Symbol]>, String>,
}
