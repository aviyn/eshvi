//! What trees, pickers and the popups at the cursor show, as plain data. The shared panels (`ui`) draw it, and each app fills
//! it its own way: eshvi-n from Neovim's messages (`nvim-bridge`), eshvi itself.

/// What `gui_tree_set` carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeSet {
    pub view: String,
    pub gen: i64,
    pub parent: Option<String>,
    pub nodes: Vec<TreeNode>,
    /// Shown in place of rows ("No symbols found").
    pub message: Option<String>,
    /// How many levels are open at first.
    pub expand: Option<usize>,
    /// The buffer the tree is of.
    pub buf: Option<i64>,
    /// Nodes have a right-click menu (`menu` in the source).
    pub menu: bool,
    /// `Eshvi.tree.update`: merge into what the app has, by id, instead of
    /// replacing it.
    pub merge: bool,
}

/// What `gui_tree_register` carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeRegister {
    pub view: String,
    /// The view has a place of its own in the side bar.
    pub side: Option<TreeSide>,
    /// Keys the source wants while the view has the keyboard.
    pub keys: Vec<String>,
}

/// A tree view's side bar button, title and header buttons.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeSide {
    pub title: String,
    /// A codicon's name.
    pub icon: String,
    pub tooltip: String,
    pub buttons: Vec<TreeButton>,
    /// The groups of nodes the header's Filter menu shows or hides; none, no menu.
    pub filters: Vec<TreeFilter>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeButton {
    pub icon: String,
    pub tooltip: String,
}

/// One toggle of a tree view's Filter menu: the nodes whose `group` is `id`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeFilter {
    pub id: String,
    pub label: String,
    /// Off when the view registers (the default, or what the user last chose).
    pub hidden: bool,
}

/// One node of a tree view, as `tree.lua` sends it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub hint: String,
    /// An LSP `SymbolKind`'s name.
    pub kind: String,
    /// A glyph drawn before the label, in the color `fg` (of the group `hl`), or two or three
    /// letters, which are drawn as the kinds are.
    pub icon: String,
    pub hl: String,
    pub fg: Option<u32>,
    pub tooltip: String,
    pub line: Option<usize>,
    pub end_line: Option<usize>,
    /// It has children, even if they aren't here yet.
    pub expandable: bool,
    /// The filter it answers to (`TreeFilter::id`); empty, it is always shown.
    pub group: String,
    /// Starts open the first time the app receives it (a later update doesn't reopen it once the user closed it).
    pub open: bool,
    /// Only holds other rows: accepting it opens or closes it.
    pub folder: bool,
    pub children: Vec<TreeNode>,
}

/// A picker's contents and kind, as `picker.lua` sends them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerOpen {
    pub id: i64,
    /// The field's placeholder ("Find files", a select's prompt).
    pub title: String,
    /// "files" and "git_files" (the app walks `cwd`), "smart" (Neovim's
    /// `items` first, then the walk) or "items" (Neovim's alone).
    pub source: String,
    pub cwd: String,
    /// The window's other folders, by name: walked and searched too, and what their files
    /// are shown with ("two/src/a.rs").
    pub folders: Vec<(String, std::path::PathBuf)>,
    /// Rows are files: an icon, the name, then the folder.
    pub files: bool,
    /// Tab marks rows.
    pub multi: bool,
    /// A file the walk leaves out (the one being edited, for "smart").
    pub exclude: Option<String>,
    pub items: Vec<PickerItem>,
    /// A preview of the selected row goes beside the list.
    pub preview: bool,
    /// What the field starts with (grep's query).
    pub query: String,
    /// Grep: the query is text, not a pattern.
    pub literal: bool,
    /// Grep: only these files (the listed buffers'), else the folder's.
    pub grep_files: Option<Vec<String>>,
    /// Grep only the files under the folder with one of these extensions.
    pub extensions: Option<Vec<String>>,
    /// The row selected to start with, from 1 (0: the first).
    pub selected: usize,
    /// Rows show their line number (the buffer's lines).
    pub numbered: bool,
    /// The app doesn't filter: it asks Neovim (`Eshvi.picker.query`) for the
    /// rows of each query, and Neovim answers with `gui_picker_items`.
    pub live: bool,
    /// What is shown in place of rows while the query is empty ("Type to
    /// search symbols").
    pub hint: String,
    /// Tell Neovim (`Eshvi.picker.selected`) when the selection has stayed on
    /// a row a moment (the colorschemes, applied live).
    pub on_select: bool,
    /// The row to select once the rows are there (a resumed picker): the
    /// row with this `text`, `path` and `lnum`.
    pub want: Option<PickerWant>,
}

/// A row named by what it shows, for a resumed picker's selection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerWant {
    pub text: String,
    pub path: Option<String>,
    pub lnum: Option<usize>,
}

/// What the picker held when it closed, for `Eshvi.picker.resume`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerState {
    pub query: String,
    /// The selected row.
    pub row: Option<PickerWant>,
}

/// One row Neovim knows. Its place in `PickerOpen::items` (from 1) is what
/// the answer names it by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerItem {
    /// What is matched and shown first (a file's path relative to the
    /// picker's folder, as far as it is under it).
    pub text: String,
    /// Dim, after `text`.
    pub desc: String,
    /// The file's full path.
    pub path: Option<String>,
    pub lnum: Option<usize>,
    pub col: Option<usize>,
    /// "buffer" or "recent": ranked a little above the rest.
    pub group: Option<String>,
    /// The buffer it is in, whose text (saved or not) the preview shows.
    pub buf: Option<i64>,
    /// A symbol's kind ("Function", "Method"…): drawn as the completion
    /// menu's badge.
    pub kind: Option<String>,
    /// How deep in its parents a symbol is.
    pub depth: usize,
    /// A diagnostic's severity, 1 (error) to 4 (hint).
    pub severity: Option<u8>,
    /// What the filter matches, when it isn't `text` alone.
    pub search: Option<String>,
    /// A location's line, shown after its file.
    pub line: Option<PickerLine>,
    /// Stretches of the target line (bytes) the preview marks.
    pub marks: Vec<(usize, usize)>,
    /// Dim, at the row's right (a shortcut).
    pub hint: String,
    /// Dim, before `text` (a keymap's mode).
    pub prefix: String,
    /// `desc` in the grid's font (a register's text).
    pub mono: bool,
    /// A menu item's action: the row is left out while the menu greys that item.
    pub gate: Option<String>,
}

/// The line a location is on, as the row shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerLine {
    /// Trimmed, and cut if long.
    pub text: String,
    /// The location's stretches in `text` (bytes).
    pub ranges: Vec<(usize, usize)>,
    /// The same in the whole line, which the preview shows.
    pub line_ranges: Vec<(usize, usize)>,
}

/// What the picker's user chose, for `Eshvi.picker.accept`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerChoice {
    /// The row's place in the open message's items (from 1), if it had one.
    pub idx: Option<usize>,
    /// A file the app found itself (the walk).
    pub path: Option<String>,
    pub lnum: Option<usize>,
    pub col: Option<usize>,
    /// The row's text, for a quickfix entry (a grep match's line).
    pub text: Option<String>,
}

/// What the picker's preview shows, from `Eshvi.picker.preview`: a window of
/// a file (or buffer) around `lnum`, with the colors treesitter gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerPreview {
    /// The request this answers.
    pub req: i64,
    /// The file asked for, as asked (the buffer's name for a buffer).
    pub path: String,
    /// The buffer asked for, if it was one.
    pub buf: Option<i64>,
    /// The file's line number of `lines[0]` (from 1).
    pub first_line: usize,
    /// A window of the text (a line's bytes that aren't UTF-8 are `?`).
    pub lines: Vec<String>,
    /// Colors, in the order to apply them.
    pub spans: Vec<PreviewSpan>,
    /// The line the window is around.
    pub lnum: usize,
    /// How many lines the file has.
    pub total: usize,
    /// Instead of lines: "Binary file", "Too large to preview", …
    pub note: String,
}

/// A colored stretch of one line of a preview.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PreviewSpan {
    /// Index into the answer's `lines`.
    pub line: usize,
    /// Bytes from the line's start, `start` to `end` (not included).
    pub start: usize,
    pub end: usize,
    /// 0xRRGGBB.
    pub fg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
}

/// A part of a signature.
#[derive(Clone, Debug, PartialEq)]
pub struct Parameter {
    /// Byte range of the parameter in the signature label.
    pub start: usize,
    pub end: usize,
    pub documentation: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub label: String,
    pub documentation: String,
    pub parameters: Vec<Parameter>,
    /// Per-signature active parameter (overrides the global one).
    pub active_parameter: Option<usize>,
}

/// The functions that a call can be of.
#[derive(Clone, Debug, PartialEq)]
pub struct SignatureHelp {
    pub signatures: Vec<Signature>,
    pub active_signature: usize,
    pub active_parameter: Option<usize>,
}

impl SignatureHelp {
    pub fn active(&self) -> Option<(&Signature, Option<usize>)> {
        let sig = self.signatures.get(self.active_signature).or(self.signatures.first())?;
        Some((sig, sig.active_parameter.or(self.active_parameter)))
    }
}

/// Something that is wrong at the cursor.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: grid::Severity,
    pub message: String,
    pub source: String,
    pub code: String,
}

/// The popups at the cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    Hover,
    Signature,
    Diagnostic,
}

/// A window showing a Markdown preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewWin {
    pub win: i64,
    /// The Markdown buffer shown.
    pub buf: i64,
    /// The source line to show (1-based): the cursor's.
    pub line: usize,
    /// A window of its own beside the file (else the file's, in place).
    pub side: bool,
    /// The file (for its links to files beside it).
    pub path: String,
    /// The search highlighted in the buffer ('hlsearch'), if any.
    pub search: Option<PreviewSearch>,
}

/// A search to mark in a preview: the different texts it matches in the
/// buffer, and the Search group's colors (0xRRGGBB); the match under the
/// cursor, and CurSearch's colors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewSearch {
    pub texts: Vec<String>,
    pub bg: Option<u32>,
    pub fg: Option<u32>,
    pub current: Option<SearchMatch>,
    pub cur_bg: Option<u32>,
    pub cur_fg: Option<u32>,
}

/// One match of a search: its line (1-based), its byte column (0-based) and text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchMatch {
    pub line: usize,
    pub col: usize,
    pub text: String,
}
