//! What the GUI tells the engine (`Command`), and the engine the GUI (`Event`).
//!
//! The engine sends all that one command led to at once, and every event says all there is of
//! its kind (`Frame`: every line on the screen, not only the ones that changed). So the GUI never
//! draws half a change, and when several of a kind are waiting, only the last one matters.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use crate::{Area, Completion, Cursor, Diagnostic, Divider, FileId, Mode, Picker, PickerItem, Popup, Pos, Problems, Progress, Scope, Server, Severity, Side, Signatures, ViewId};

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Keys in Vim's notation, such as `<C-w>v`.
    Keys(String),
    /// Text from the system's clipboard or an input method.
    Paste(String),
    /// Something from a menu, for the active split.
    Do(Do),
    /// The mouse, on the text of a split.
    Pointer { view: ViewId, pos: Pos, press: Press },
    /// Move what a split shows by so many lines and columns.
    Scroll { view: ViewId, lines: i32, columns: i32 },
    /// Show this line at the top.
    ScrollTo { view: ViewId, line: u32 },
    /// Hide the lines that belong to this one, or show them again.
    ToggleFold { view: ViewId, line: u32 },
    /// How many rows of how many columns a split has for text.
    ViewSize { view: ViewId, rows: u32, columns: u32 },
    /// Open a file: in the active split, or beside the given one. A path that isn't absolute
    /// is from the window's folder.
    Open { path: PathBuf, at: Option<Pos>, beside: Option<(ViewId, Side)> },
    SaveAs(PathBuf),
    SelectTab(FileId),
    /// Show an open file in a split, or in a new one beside it, which is active then.
    ShowFile { file: FileId, view: ViewId, beside: Option<Side> },
    CloseTab { file: FileId, unsaved: Unsaved },
    FocusView(ViewId),
    CloseView(ViewId),
    /// Move the line between two splits.
    ResizeSplit { divider: u32, at: f32 },
    /// Give the splits on both sides of a line the same room, or all splits.
    BalanceSplits(Option<u32>),
    MoveSplit { view: ViewId, target: ViewId, to: Place },
    /// A file or folder has another name now.
    PathRenamed { from: PathBuf, to: PathBuf },
    PathDeleted(PathBuf),
    /// The answer to `RecoveryFound`.
    Recover { file: FileId, restore: bool },
    /// The window's folders, its own first.
    Workspace(Vec<PathBuf>),
    /// What `init.lua` sets: the arguments of `:set`, and keys.
    Configure { set: Vec<String>, keymaps: Vec<Keymap> },
    /// Load the plugins again, but for these (`plugin.disable` in `init.lua`). There are none
    /// before the first of this.
    Plugins { disabled: Vec<String> },
    /// The answer to `MacroExists`: write over it.
    SaveMacro { from: char, to: String },
    /// A language can be colored now that couldn't be before, or is another one.
    LanguagesChanged,
    /// The language servers that `init.lua` adds. Those that are as before go on.
    Servers(Vec<Server>),
    /// Accept this item of the completion menu.
    Complete(usize),
    /// Something else is typed in a picker that is `live`. The answer has the same number.
    PickerQuery { id: u64, text: String },
    /// From now on say what all problems are (`ProblemList`), or don't any more.
    ListProblems(bool),
    /// Look whether files were changed on disk (the window has the keyboard again).
    CheckFiles,
    Quit(Unsaved),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    New,
    Save,
    SaveAll,
    Undo,
    Redo,
    Cut,
    Copy,
    SelectAll,
    /// Type what to look for.
    Find,
    FindNext,
    FindPrevious,
    NextTab,
    PreviousTab,
    SplitRight,
    SplitDown,
    /// Hide the lines around the cursor under the first of them, or show those under its line.
    Fold,
    Unfold,
    FoldAll,
    UnfoldAll,
    Definition,
    References,
    NextProblem,
    PreviousProblem,
    /// Go to what is different from what git has, and stage or undo that.
    NextChange,
    PreviousChange,
    StageChange,
    UndoChange,
    /// Pickers for the names in the file or the project, and for what is wrong.
    Symbols,
    ProjectSymbols,
    Problems,
    /// Search the files of the project, for what is selected if something is.
    Grep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// The button went down for the first, second or third time at that place: the cursor goes
    /// there, or the word or line is selected.
    Down(u8),
    /// With Shift: select up to there.
    Extend,
    /// It moved with the button down.
    Drag,
}

/// What happens to changes that aren't saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsaved {
    /// Ask first (`Event::Unsaved`).
    Ask,
    Save,
    Discard,
}

/// Where a split goes, at another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Beside(Side),
    /// The two change places.
    Swap,
}

/// `keymap("n", "<Space>ff", ":PickFiles")`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    /// Vim's letters: `n`, `i`, `v`.
    pub modes: String,
    pub keys: String,
    /// The keys it stands for, or a `:` command.
    pub to: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Frame(Frame),
    /// The open files, in the order of their tabs.
    Tabs(Vec<Tab>),
    /// What is typed after `:`, `/` or `?`; `None` when nothing is any more.
    CommandLine(Option<CommandLine>),
    /// An empty one takes the last away.
    Message { error: bool, text: String },
    Saved(PathBuf),
    /// A change in this file was staged.
    Staged(PathBuf),
    /// There are changes in these files that would be lost by closing `closing`, or by quitting.
    /// The answer is that command again, with `Save` or `Discard`.
    Unsaved { files: Vec<Tab>, closing: Option<FileId> },
    /// This file was just opened, and there is unsaved text of it from an Eshvi that ended
    /// without saving. `changed`: the file itself was changed after that.
    RecoveryFound { file: FileId, name: String, time: SystemTime, changed: bool },
    /// `:TSInstall` and its like.
    Languages { what: Languages, names: Vec<String> },
    /// `:PickFiles`
    PickFiles,
    /// `:PickGrep` and its like: the picker that searches in files.
    Grep(Grep),
    /// `:Explorer` and its like: show it, with the keyboard, or hide it if it has that.
    Panel(Panel),
    /// `Ctrl-w` with `h`, `j`, `k` or `l` where there is no split that way: to what is there.
    Leave(Side),
    /// `:ConfigReload`: run `init.lua` again, and read `config.toml`.
    ConfigReload,
    /// `:macro save to`, where there is a macro of that name.
    MacroExists { from: char, to: String },
    /// Choose one of these places.
    Pick(Picker),
    /// What there is for the `PickerQuery` with this number.
    PickerItems { id: u64, items: Vec<PickerItem> },
    /// About what the cursor is on, or nothing any more.
    Popup(Option<Popup>),
    /// The call that is being typed, for the cursor of the active split.
    Signatures(Option<Signatures>),
    Completion(Option<Completion>),
    /// The files that have problems, open or not.
    Problems(Vec<Problems>),
    /// All of them, by file, while `ListProblems` has it so.
    ProblemList(Vec<(PathBuf, Vec<Diagnostic>)>),
    /// What the language servers work on.
    Progress(Vec<Progress>),
    /// The engine is through: close the window.
    Exited,
}

/// What is around the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Explorer,
    SourceControl,
    /// The one at the bottom, with the terminals.
    Bottom,
    Terminal,
    /// (This one never hides anything.)
    NewTerminal,
    Problems,
    GitOutput,
    /// Claude Code or another coding agent, at the right.
    Agent,
    /// (This one never hides anything.)
    NewAgent,
    /// The agent's in the place of the text, or back at its side.
    MaximizeAgent,
    /// The active file for the agent to look at, or these lines of it (from 0, the last one with
    /// them).
    SendToAgent(Option<(u32, u32)>),
}

/// What a search in files starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grep {
    /// This pattern, in the project.
    Pattern(String),
    /// Just this text, in the project.
    Text(String),
    /// Nothing yet, in the open files only.
    OpenFiles,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Languages {
    Install,
    Update,
    Uninstall,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub file: FileId,
    /// `None`: it has no name yet.
    pub path: Option<PathBuf>,
    pub modified: bool,
    /// Its language's name, if that is known.
    pub language: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandLine {
    pub sign: char,
    pub text: String,
    /// The byte in `text` that the cursor is at.
    pub cursor: u32,
}

/// The editor as it looks now.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub views: Vec<ViewFrame>,
    pub dividers: Vec<Divider>,
    pub active: ViewId,
    pub mode: Mode,
    /// One split has the whole window for now.
    pub zoomed: bool,
    /// The register that a macro is recorded into.
    pub recording: Option<char>,
}

/// What a split shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewFrame {
    pub view: ViewId,
    pub file: FileId,
    /// The text's version: it goes up with every change.
    pub version: u64,
    pub area: Area,
    pub top_line: u32,
    /// How many rows of the top line are above the split's first (it is longer than the split).
    pub skipped_rows: u32,
    /// How many columns are left of the split's first (lines that aren't wrapped).
    pub left: u32,
    pub line_count: u32,
    /// How many cells a tab goes to a multiple of.
    pub tab: u32,
    pub wrap: bool,
    pub number: bool,
    pub relative_number: bool,
    /// The main one first. (There is one, for now.)
    pub cursors: Vec<Cursor>,
    /// Those that are on the screen, from `top_line` on, without the ones that are hidden.
    pub lines: Vec<StyledLine>,
    /// The blocks that those are in, by their first lines (which can be above `top_line`).
    pub scopes: Vec<Scope>,
    /// The names of the code around the cursor, such as a class and its function.
    pub within: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StyledLine {
    /// From 0.
    pub number: u32,
    pub text: Arc<str>,
    /// In the order they go on top of each other.
    pub spans: Vec<Span>,
    /// The worst that is wrong in it.
    pub problem: Option<Severity>,
    /// How it is different from what git has.
    pub change: Option<Change>,
    /// `None`: no lines belong to it.
    pub fold: Option<Folding>,
}

/// Whether the lines that belong to one are hidden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folding {
    Open,
    /// With the end of the block that they are (`}`), if that is hidden too.
    Closed(Arc<str>),
}

/// What was done to a line since it was last staged (`git add`) or committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    /// There were lines right below it, or (the first line only) above it.
    RemovedBelow,
    RemovedAbove,
}

/// A part of a line that has a name. Which color a name has is the GUI's to say.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// In bytes, `end` not included. It is one past the line's end when the line break is in
    /// the span too.
    pub start: u32,
    pub end: u32,
    pub name: Arc<str>,
}

/// The names of what isn't syntax.
pub const SELECTION: &str = "selection";
pub const SEARCH_MATCH: &str = "search.match";
/// The match that the cursor would go to, or that `:s///c` asks about.
pub const SEARCH_CURRENT: &str = "search.current";
/// Code that nothing uses, beside the names of `Severity::span`.
pub const UNUSED: &str = "diagnostic.unused";
