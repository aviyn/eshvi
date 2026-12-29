//! What the GUI tells the engine (`Command`), and the engine the GUI (`Event`).
//!
//! The engine sends all that one command led to at once, and every event says all there is of
//! its kind (`Frame`: every line on the screen, not only the ones that changed). So the GUI never
//! draws half a change, and when several of a kind are waiting, only the last one matters.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::Value;

use crate::{Area, Arrangement, Build, Choices, Completion, Cursor, Divider, FileId, Found, FoundPlace, Hint, Jump, List, Mode, Names, Offer, Picker, PickerItem, Popup, Pos, Problem, Problems, Progress, Running, Scope, Server, Severity, Side, Signatures, Swap, ViewId};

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
    /// Write an open file (`Event::Saved`, or a message that says why not).
    Save(FileId),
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
    /// What the settings say: the arguments of `:set`, and keys.
    Configure { set: Vec<String>, keymaps: Vec<Keymap> },
    /// Load the plugins again, but for these (`[plugins] disabled`). There are none before the
    /// first of this. `init`: the code of `init.lua`, if its keymaps run functions, and the
    /// settings that it reads.
    /// `programs`: what they may run.
    Plugins { disabled: Vec<String>, programs: Vec<String>, init: Option<(String, Value)> },
    /// The answer to `MacroExists`: write over it.
    SaveMacro { from: char, to: String },
    /// A language can be colored now that couldn't be before, or is another one.
    LanguagesChanged,
    /// The language servers there are. Those that are as before go on.
    Servers(Vec<Server>),
    /// Accept this item of the completion menu.
    Complete(usize),
    /// Something else is typed in a picker that is `live`. The answer has the same number.
    PickerQuery { id: u64, text: String },
    /// Do this one of what `Event::Actions` offered.
    RunAction { id: u64, index: usize },
    /// Do or go to this one of `Event::Choose`.
    Choose { id: u64, index: usize },
    /// This is the list that `]q` goes through now (`Event::Found`), and the first place in it is
    /// gone to.
    Found { title: String, places: Vec<FoundPlace> },
    GoToFound(Jump),
    /// Say what replacing `old` by `new` makes of these files and the open ones (`Replacing`).
    PlanReplace { old: String, new: String, files: Vec<PathBuf> },
    /// Do that. None of the files is saved.
    Replace(Vec<Swap>),
    /// Ask a language server something that Eshvi knows nothing about (`ServerAnswer` has the same
    /// number). `server` is what it calls itself. `cursor`: also say what file and place the
    /// cursor is at, in the first of `arguments` if there are any.
    AskServer { id: u64, server: String, method: String, params: Value, cursor: bool },
    /// From now on say what all problems are (`ProblemList`), or don't any more.
    ListProblems(bool),
    /// From now on say which files are open and how the window is divided (`Arranged`).
    FollowArrangement,
    /// Open these files in these splits, in a window that has nothing in it yet.
    Arrange(Arrangement),
    /// From now on say what the cursor of the active split is on (`Selected`), or don't any more.
    FollowSelection(bool),
    /// From now on say what the whole text of these files is (`Text`), and of no others.
    FollowTexts(Vec<FileId>),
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
    /// Another cursor: at the next place with the word or the selection, or in the next line.
    AddMatch,
    CursorAbove,
    CursorBelow,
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
    TypeDefinition,
    Declaration,
    References,
    NextProblem,
    PreviousProblem,
    /// Go through what was found (`Event::Found`).
    NextFound,
    PreviousFound,
    /// Choose something that a language server can do here.
    Actions,
    /// Show hints, or don't.
    Hints,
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
    /// Go to a file by its name.
    Files,
    List(List),
    /// Show what can be typed next, or no longer.
    NextKeys,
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
    /// With Option: another cursor there, or without the one that is.
    Add,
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

/// `keymap("n", "<Space>ff", ":PickFiles", { desc = "Files" })`
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    /// Vim's letters: `n`, `i`, `v`.
    pub modes: String,
    pub keys: String,
    /// The keys it stands for, or a `:` command. With nothing here, `desc` is a name for all that
    /// begins with `keys`; without that too, they stand for nothing any more.
    pub to: String,
    /// What it does, if that was said.
    pub desc: String,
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
    /// Which place of a list it is at now. It takes the place of the last one that is still seen.
    Place(String),
    Saved(PathBuf),
    /// This file couldn't be (a message says why too).
    NotSaved { path: Option<PathBuf>, why: String },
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
    /// `:PickFiles`, with the files that were open last. `query`: what to look for already.
    PickFiles { recent: Vec<PathBuf>, query: String },
    /// `gx`
    OpenLink(String),
    /// `:PickRecent`, with those files.
    PickRecent(Vec<PathBuf>),
    /// `:PickThemes` and the others that the GUI knows all of itself.
    List(List),
    /// Choose one of these (`Command::Choose`).
    Choose(Choices),
    /// `:PickGrep` and its like: the picker that searches in files.
    Grep(Grep),
    /// The list that `]q` goes through, when it is another one, or at another place.
    Found(Found),
    /// `:make`, while it runs. (Unlike the others these are parts: each one matters.)
    Build(Build),
    /// `:Replace/old/new/`: look for the files that have it (`PlanReplace`).
    Replace { old: String, new: String },
    /// The answer: what there is to look at before it is done. `places`: how many are replaced.
    Replacing { old: String, new: String, files: Vec<Swap>, places: usize },
    /// `:Explorer` and its like: show it, with the keyboard, or hide it if it has that.
    Panel(Panel),
    /// `:Hierarchy` and its like.
    Design(Design),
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
    /// Choose one of these to be done (`RunAction`).
    Actions { id: u64, all: Vec<Offer> },
    /// What can be typed next, or that nothing is waited for any more.
    NextKeys(Option<NextKeys>),
    /// About what the cursor is on, or nothing any more.
    Popup(Option<Popup>),
    /// The call that is being typed, for the cursor of the active split.
    Signatures(Option<Signatures>),
    Completion(Option<Completion>),
    /// What the active file defines, when that is another thing.
    Names(Names),
    /// The files that have problems, open or not.
    Problems(Vec<Problems>),
    /// All of them, by file, while `ListProblems` has it so.
    ProblemList(Vec<(PathBuf, Vec<Problem>)>),
    /// After `FollowArrangement`, when it is another one.
    Arranged(Arrangement),
    /// What is selected, when that is another thing, while `FollowSelection` has it so. Nothing
    /// is said of a file without a name.
    Selected(Selected),
    /// The whole text of a file of `FollowTexts`, now or after it was changed.
    Text { file: FileId, text: String },
    /// What a server said to `AskServer`, or why there is no answer.
    ServerAnswer { id: u64, answer: Result<Value, String> },
    /// A server said something that Eshvi knows nothing about.
    ServerSaid { server: String, method: String, params: Value },
    /// The language servers that run, when they are others.
    Servers(Vec<Running>),
    /// What the language servers work on.
    Progress(Vec<Progress>),
    /// Keys that came after something that takes the keyboard (`takes_keyboard`), and before the
    /// window knew of that. They weren't meant for the text: they go to what has the keyboard now.
    TypedAhead(String),
    /// The engine is through: close the window.
    Exited,
}

impl Event {
    /// Whether something else than the text may have the keyboard once the window hears this.
    pub fn takes_keyboard(&self) -> bool {
        use Event::*;
        matches!(
            self,
            PickFiles { .. } | PickRecent(_) | List(_) | Choose(_) | Replacing { .. } | Grep(_) | Pick(_) | Actions { .. } | Panel(_) | Design(_) | Leave(_) | MacroExists { .. } | RecoveryFound { .. } | Unsaved { .. }
        )
    }
}

/// What can follow the keys typed so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NextKeys {
    pub typed: String,
    pub keys: Vec<NextKey>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NextKey {
    /// As `Command::Keys` takes it.
    pub key: String,
    pub what: String,
    /// More keys can follow this one.
    pub more: bool,
}

/// What is around the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Explorer,
    /// The names of the active file, below the explorer.
    Outline(Pane),
    SourceControl,
    /// Stop what git is doing. (It hides nothing.)
    CancelGit,
    /// Open what Eshvi itself wrote down. (Nor does this.)
    Log,
    /// The one at the bottom, with the terminals.
    Bottom,
    Terminal,
    /// (This one never hides anything.)
    NewTerminal,
    Problems,
    /// The places that were found.
    Found(Pane),
    /// What `:make` said.
    BuildOutput(Pane),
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
    /// The edit that an agent waits for an answer about.
    ProposedEdit,
    /// The active file's Markdown as a page, in its place or beside it, or no longer.
    Preview { beside: bool },
}

/// What to do with a part of the side bar, or of the panel at the bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Toggle,
    Show,
    Hide,
    /// Show it, with the keyboard, or give that back to the text.
    Focus,
}

/// What to do with a chip's design (`:Hierarchy`, `:TraceDrivers` and so on).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Design {
    Hierarchy,
    /// Look for a part of the hierarchy.
    Search,
    /// What drives the signal at the cursor, or reads it.
    Trace(Signal),
    /// The same past all wires and ports, where it is made or used.
    Endpoints(Signal),
    /// To where this module's instance is.
    Up,
    /// The instance that the module at the cursor is looked at as.
    Select,
    /// The file of the design's top, or this one.
    Top(Option<String>),
    /// The list of the design's files.
    Build(String),
    /// Show what is at the cursor in the waveforms, with all that is in it or not.
    AddToWaves { all: bool },
    OpenWaveform(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Drivers,
    Loads,
}

/// What is selected in the active split, or where its cursor is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub path: PathBuf,
    /// Lines and what is before the place in them, from 0 and in UTF-16, as others count it.
    pub start: (u32, u32),
    pub end: (u32, u32),
    /// `None`: nothing is selected.
    pub text: Option<String>,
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
    /// Hints are to be shown, where there are any.
    pub inlay_hints: bool,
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
    /// The line with the cursor has a background of its own.
    pub cursor_line: bool,
    /// The main one first. (There is one, for now.)
    pub cursors: Vec<Cursor>,
    /// Those that are on the screen, from `top_line` on, without the ones that are hidden.
    pub lines: Vec<StyledLine>,
    /// The blocks that those are in, by their first lines (which can be above `top_line`).
    pub scopes: Vec<Scope>,
    /// The names of the code around the cursor, such as a class and its function.
    pub within: Vec<String>,
    /// A jump by letters is being typed (`s`): the letters to type, each on top of what is
    /// there. The places that they go to are matches of a search.
    pub jump: Option<Vec<(Pos, char)>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StyledLine {
    /// From 0.
    pub number: u32,
    pub text: Arc<str>,
    /// What is shown between its characters.
    pub hints: Vec<Hint>,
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
/// The bracket at the cursor, and the one that goes with it.
pub const BRACKET: &str = "bracket.match";
/// The word at the cursor, wherever it shows.
pub const WORD: &str = "word";
/// Code that nothing uses, beside the names of `Severity::span`.
pub const UNUSED: &str = "diagnostic.unused";
