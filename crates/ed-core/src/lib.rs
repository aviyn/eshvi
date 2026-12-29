//! Eshvi's text and Vim keys. A key goes in; the text and cursor change, and what the core
//! can't do itself, such as writing a file, comes out (`Core::take`). It has no threads, and
//! reads and writes nothing.
//!
//! vimlet reads the keys of most commands and says what to change (`keys.rs` has the ones it
//! doesn't know, `ops.rs` does what it says). It depends on nothing here, and nothing outside
//! this crate sees it.
//!
//! `tests/vim.rs` compares the core with Vim.

mod cells;
mod commands;
mod cursors;
mod ex;
mod fields;
mod file;
mod fill;
mod folds;
mod global;
mod following;
mod indent;
mod keys;
mod leap;
mod links;
mod line;
mod lists;
mod marks;
mod numbers;
mod objects;
mod ops;
mod options;
mod pairs;
mod pointer;
mod record;
mod registers;
mod screen;
mod scripts;
mod search;
mod snippet;
mod splits;
mod substitute;
mod surround;
mod text;
mod tidy;
mod undo;
mod view;

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::rc::Rc;

use ed_proto::{Area, Arrangement, Cursor, Design, Edit, FileId, Fold, Hint, Jump, Layout, List, Mode, OneView, OpenFile, Pos, Selection, Shape, ViewId};

pub use cells::{places, Cells, Place, Shows};
pub use commands::{built_in, new_name, About, Takes};
pub use following::{goes_on, FOLLOWING, OBJECTS};
pub use lists::{Marked, Undoable};
pub use options::{Indent, Look, Options, Setting};
pub use registers::{Clipboard, Private};
pub use scripts::{Bound, Call, Kind, Scripts};
pub use search::Style;
pub use substitute::Replacement;
pub use ed_proto::{Covered, Grep, Languages, Lines, Panel, Side, Step, Stopped};

use file::File;
use folds::Closed;
use registers::{Name, Registers};
use splits::Splits;
use view::View;

/// What the core tells or asks its user, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    /// A file's text changed. `version` is what it is after the last of `edits`.
    Edited { file: FileId, version: u64, edits: Vec<Edit> },
    /// Something to show. An empty one takes the last away.
    Message { error: bool, text: String },
    /// Write the file (`Core::contents`) to `path`, or to its own; then `Core::written`.
    /// `force` is `:w!`: even if it was changed on disk.
    Write { file: FileId, path: Option<String>, force: bool },
    /// Open a file (`Core::open`), in a new split at `split` of this one if that is given.
    Open { path: String, split: Option<Side>, at: Option<Pos> },
    /// `gf`: open the file with this name, which is in `from`.
    GoToFile { name: String, line: Option<u32>, split: Option<Side>, from: FileId },
    /// `gx`
    OpenLink(String),
    /// Read the file again (`Core::reload`).
    Read { file: FileId },
    /// `Scripts::do_now` did one of these three already: this is where that was, by its own number.
    Did(u64),
    /// For the language servers.
    Ask { what: Ask, view: ViewId, file: FileId, pos: Pos },
    /// `]c`, `[c`, `:StageChange` and `:UndoChange`: what is different from what git has.
    Change { what: OnChange, file: FileId, pos: Pos },
    /// `:TSInstall` and its like, with the languages it names.
    Languages { what: Languages, names: Vec<String> },
    /// `:g/pattern/`: the lines that have it, or with `:v` those that don't.
    Found { title: String, file: FileId, at: Vec<Pos> },
    /// `]q` and its like: go through what was found.
    GoToFound(Jump),
    /// `:make`, with what is after it, and `:MakeStop`.
    Make(String),
    StopMake,
    /// `:Replace/old/new/`
    Replace { old: String, new: String },
    /// `:PickFiles`
    PickFiles,
    /// `:PickMarks` and its like
    List(List),
    /// `:PickGrep`, `:PickGrepWord` and `:PickGrepOpen`
    Grep(Grep),
    /// `:Explorer` and its like
    Panel(Panel),
    /// `:Hierarchy` and its like
    Design(Design),
    /// `:Keys`
    NextKeys,
    /// There is no split that way.
    Leave(Side),
    /// `:macro`, for what isn't only playing one.
    Macro(Macro),
    /// `:Snippets`
    Snippets,
    /// `:ConfigReload`
    ConfigReload,
    /// The file isn't open any more. `path` is what it had, and `pos` where the cursor was in it.
    Closed { file: FileId, path: Option<String>, pos: Pos },
    /// The last file was closed, or `:qa`.
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Macro {
    /// Give the macro of a letter a name. One that has the name is written over by `force`.
    Save { from: char, to: String, force: bool },
    Edit(String),
    List,
}

/// What to do with a change since the file was last staged or committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnChange {
    /// Go to the next one.
    Next,
    Previous,
    /// The one the cursor is on.
    Stage,
    Undo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// `gd`
    Definition,
    /// `gr`
    References,
    /// `gI`
    Implementation,
    /// `gy`
    TypeDefinition,
    /// `gD`
    Declaration,
    /// `K`
    Hover,
    /// `gl`: the messages on this line.
    Diagnostic,
    /// `]d` and `[d`
    NextDiagnostic,
    PreviousDiagnostic,
    /// `:PickSymbols`, `:PickProjectSymbols` and `:PickProblems`
    Symbols,
    ProjectSymbols,
    Problems,
    /// `:Rename name`
    Rename(String),
    Format,
    /// `g.` and `:CodeActions`: what can be done about the cursor's place, or what is selected.
    Actions(Range<Pos>),
    /// `:LspInfo`, `:LspRestart` and `:LspLog`
    Info,
    Restart,
    Log,
}

/// What `/` or `n` looks for.
#[derive(Clone, Debug)]
struct Search {
    source: String,
    backward: bool,
    /// Whether `smartcase` counts, which it doesn't for `*`.
    typed: bool,
}

pub struct Core {
    /// In the order of their tabs. There is always one.
    files: Vec<File>,
    views: BTreeMap<ViewId, View>,
    splits: Splits,
    active: ViewId,
    last_id: u32,
    /// `A` to `Z`: a file's path, and its place there. (That of an open file is in `file`.)
    global_marks: BTreeMap<char, GlobalMark>,

    session: vimlet::Session,
    keys: keys::Typing,
    /// There are several cursors in the active split.
    cursors: Option<cursors::Cursors>,
    /// The snippets that are being filled in, each in the one before.
    fields: Vec<fields::Fields>,
    registers: Registers,
    options: Options,
    style: Style,
    layout: Box<dyn Layout>,

    line: Option<line::Line>,
    /// What was typed after `:`, and after `/` and `?`.
    lines: [Vec<String>; 2],
    search: Option<Search>,
    /// What `/` looked for as an operator's motion, for `.`.
    asked_for: Option<Search>,
    /// The text that the last operator with `s` went to.
    leapt: Option<Search>,
    /// `:noh` was given since the last search.
    unlit: bool,
    /// What `gsh` marks.
    around_shown: Vec<std::ops::Range<Pos>>,
    confirm: Option<substitute::Confirm>,
    substituted: Option<substitute::Substituted>,
    /// Splits to close once their file is written (`:wq`).
    closing: HashMap<FileId, ViewId>,
    out: Vec<Out>,
    /// Whether `out` has a `Write`, `Open` or `Read` that wasn't there before.
    for_files: bool,
    /// Who keeps and runs macros and plugins, and the keys that those have.
    scripts: Rc<dyn Scripts>,
    bound: Vec<Bound>,
    /// The pattern that a script looked for last.
    found: Option<(String, search::Pattern)>,
}

#[derive(Clone, Debug)]
struct GlobalMark {
    file: Option<FileId>,
    path: Option<String>,
    pos: Pos,
}

impl Core {
    /// With one empty file, and a clipboard of its own.
    pub fn new() -> Core {
        Core::with(Options::default(), Box::new(Private::default()), Box::new(Cells))
    }

    pub fn with(options: Options, clipboard: Box<dyn Clipboard>, layout: Box<dyn Layout>) -> Core {
        let (file, view) = (FileId(0), ViewId(0));
        Core {
            files: vec![File::new(file, None, "", options.indent)],
            views: BTreeMap::from([(view, View::new(file, options.look))]),
            splits: Splits::new(view),
            active: view,
            last_id: 0,
            global_marks: BTreeMap::new(),
            session: vimlet::Session::new(),
            keys: keys::Typing::default(),
            cursors: None,
            fields: Vec::new(),
            registers: Registers::new(clipboard),
            options,
            style: Style::default(),
            layout,
            line: None,
            lines: Default::default(),
            search: None,
            asked_for: None,
            leapt: None,
            unlit: false,
            around_shown: Vec::new(),
            confirm: None,
            substituted: None,
            closing: HashMap::new(),
            out: Vec::new(),
            for_files: false,
            scripts: Rc::new(scripts::Kept::default()),
            bound: Vec::new(),
            found: None,
        }
    }

    /// What there is to tell or do since the last time.
    pub fn take(&mut self) -> Vec<Out> {
        self.for_files = false;
        std::mem::take(&mut self.out)
    }

    /// Only what changed files, and what there is to say. The rest stays for `take`.
    pub fn take_edits(&mut self) -> Vec<Out> {
        let (edits, rest) = std::mem::take(&mut self.out).into_iter().partition(|o| matches!(o, Out::Edited { .. } | Out::Message { .. }));
        self.out = rest;
        edits
    }

    fn view(&self) -> &View {
        &self.views[&self.active]
    }

    fn view_mut(&mut self) -> &mut View {
        self.views.get_mut(&self.active).expect("the active split")
    }

    /// The file in the active split.
    fn file(&self) -> &File {
        self.get(self.view().file).expect("a split's file is open")
    }

    fn file_mut(&mut self) -> &mut File {
        let id = self.view().file;
        self.files.iter_mut().find(|f| f.id == id).expect("a split's file is open")
    }

    fn get(&self, id: FileId) -> Option<&File> {
        self.files.iter().find(|f| f.id == id)
    }

    /// Where the cursor of the active split is.
    fn pos(&self) -> Pos {
        self.file().text.pos(self.view().cursor)
    }

    fn place(&self) -> marks::Place {
        marks::Place { file: self.view().file, pos: self.pos() }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.out.push(Out::Message { error: false, text: text.into() });
    }

    fn complain(&mut self, text: impl Into<String>) {
        self.out.push(Out::Message { error: true, text: text.into() });
    }

    fn id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    // What there is to show.

    pub fn mode(&self) -> Mode {
        match self.view().state.mode() {
            _ if self.line.is_some() => Mode::Line,
            _ if self.confirm.is_some() => Mode::Confirm,
            vimlet::Mode::Normal => Mode::Normal,
            vimlet::Mode::Insert => Mode::Insert,
            vimlet::Mode::Replace => Mode::Replace,
            vimlet::Mode::Visual => Mode::Visual,
            vimlet::Mode::VisualLine => Mode::VisualLine,
            vimlet::Mode::VisualBlock => Mode::VisualBlock,
        }
    }

    /// While something is typed after `:`, `/` or `?`: that sign, the text, and the byte in it
    /// that the cursor is at.
    pub fn line(&self) -> Option<(char, &str, usize)> {
        self.line.as_ref().map(|l| (l.sign, l.edit.text(), l.edit.caret().0))
    }

    /// The register a macro is being recorded into.
    pub fn recording(&self) -> Option<char> {
        self.keys.recording()
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn active(&self) -> ViewId {
        self.active
    }

    /// The splits and their places; only one while it is zoomed.
    pub fn areas(&self) -> Vec<(ViewId, Area)> {
        self.splits.areas()
    }

    /// The open files, in the order of their tabs.
    pub fn files(&self) -> Vec<FileId> {
        self.files.iter().map(|f| f.id).collect()
    }

    pub fn file_of(&self, view: ViewId) -> Option<FileId> {
        self.views.get(&view).map(|v| v.file)
    }

    pub fn path(&self, file: FileId) -> Option<&str> {
        self.get(file)?.path.as_deref()
    }

    pub fn modified(&self, file: FileId) -> bool {
        self.get(file).is_some_and(|f| f.history.modified())
    }

    pub fn version(&self, file: FileId) -> u64 {
        self.get(file).map_or(0, |f| f.version)
    }

    pub fn line_count(&self, file: FileId) -> usize {
        self.get(file).map_or(0, |f| f.text.lines())
    }

    /// A line's text, without its line break.
    pub fn text_of_line(&self, file: FileId, line: usize) -> String {
        self.get(file).filter(|f| line < f.text.lines()).map_or(String::new(), |f| f.text.line(line).into_owned())
    }

    /// The text with a line feed between lines, and none at the end.
    pub fn text(&self, file: FileId) -> String {
        self.get(file).map_or(String::new(), |f| f.text.to_text())
    }

    /// The same, for other threads: it is not a copy.
    pub fn rope(&self, file: FileId) -> ropey::Rope {
        self.get(file).map_or(ropey::Rope::new(), |f| f.text.rope().clone())
    }

    /// Whether the last line ends with a line break on disk. (It has none in `rope`.)
    pub fn ends_with_break(&self, file: FileId) -> bool {
        self.get(file).is_some_and(File::ends_with_break)
    }

    /// The text as it is written to disk.
    pub fn contents(&self, file: FileId) -> String {
        self.get(file).map_or(String::new(), |f| f.contents())
    }

    /// The first line that `view` shows.
    pub fn top(&self, view: ViewId) -> usize {
        self.views.get(&view).map_or(0, |v| v.top)
    }

    /// How many rows of that line are above the split's first, and how many columns left of it.
    pub fn skipped(&self, view: ViewId) -> (u32, u32) {
        self.views.get(&view).map_or((0, 0), |v| (v.skip, v.left))
    }

    /// The lines of `view` that show, with one that shows in part. Where lines are hidden, there
    /// is more than one range.
    pub fn shown(&self, view: ViewId) -> Vec<Range<usize>> {
        let Some(v) = self.views.get(&view) else { return Vec::new() };
        let last = self.get(v.file).map_or(0, |f| f.text.last_line());
        let top = v.top.min(last);
        let bottom = self.bottom(v, top);
        v.runs(top, v.closed.after(bottom, last).unwrap_or(bottom))
    }

    /// Whether the language servers say what words are (`:set semantictokens`).
    pub fn wants_tokens(&self) -> bool {
        self.options.semantictokens
    }

    /// Whether hints are to be shown (`:set inlayhints`).
    pub fn wants_hints(&self) -> bool {
        self.options.inlayhints
    }

    pub fn hints_on(&self, file: FileId, line: usize) -> &[Hint] {
        self.get(file).map_or(&[], |f| f.hints_on(line))
    }

    /// These are the hints in `file` now, in the order of the text.
    pub fn set_hints(&mut self, file: FileId, hints: Vec<Hint>) {
        if self.get(file).is_none_or(|f| f.hints == hints) {
            return;
        }
        let there = |core: &Core, view: ViewId, v: &View| {
            let line = core.get(file).map_or(0, |f| f.text.line_of(v.cursor));
            core.shown(view).iter().any(|lines| lines.contains(&line))
        };
        let views: Vec<ViewId> = self.views.iter().filter(|(_, v)| v.file == file).filter(|(id, v)| there(self, **id, v)).map(|(id, _)| *id).collect();
        self.files.iter_mut().filter(|f| f.id == file).for_each(|f| f.hints = hints.clone());
        // (Lines can have more rows than before.)
        views.into_iter().for_each(|v| self.reveal(v));
    }

    pub fn indent_of(&self, file: FileId) -> Indent {
        self.get(file).map_or(self.options.indent, |f| f.indent)
    }

    pub fn look(&self, view: ViewId) -> Look {
        self.views.get(&view).map_or(self.options.look, |v| v.look)
    }

    /// The cursors in `view`, the main one first.
    pub fn cursors(&self, id: ViewId) -> Vec<Cursor> {
        let Some(view) = self.views.get(&id) else { return Vec::new() };
        let Some(file) = self.get(view.file) else { return Vec::new() };
        let selection = |s: vimlet::Selection| Selection {
            anchor: file.text.pos(s.anchor.0),
            shape: match s.shape {
                vimlet::Shape::Character => Shape::Chars,
                vimlet::Shape::Line => Shape::Lines,
                vimlet::Shape::Block { .. } => Shape::Block,
            },
            to_ends: matches!(s.shape, vimlet::Shape::Block { .. }) && view.want.is_some_and(|(x, at)| x == f32::MAX && at == view.cursor),
        };
        let one = |at: usize, selected: Option<vimlet::Selection>| Cursor { pos: file.text.pos(at), selection: selected.map(selection) };
        let others = self.cursors.iter().filter(|c| c.view == id).flat_map(|c| &c.others).map(|o| one(o.cursor, o.selection));
        std::iter::once(one(view.cursor, view.selection)).chain(others).collect()
    }

    /// What is selected, in `lines` of the active split: a line and its bytes, which end one
    /// past the line's end where its line break is selected too.
    pub fn selected_on(&self, lines: Range<usize>) -> Vec<(usize, Range<usize>)> {
        let others = self.cursors.iter().flat_map(|c| &c.others).filter_map(|o| o.selection);
        let field = self.field().map(|f| {
            let last = f.end.line as usize;
            let on = move |line: usize| if line == last { f.end.byte as usize } else { self.file().text.line(line).len() + 1 };
            (lines.start.max(f.start.line as usize)..lines.end.min(last + 1)).map(move |line| (line, if line == f.start.line as usize { f.start.byte as usize } else { 0 }..on(line)))
        });
        self.view().selection.into_iter().chain(others).flat_map(|s| self.selection_on(s, lines.clone())).chain(field.into_iter().flatten()).collect()
    }

    fn selection_on(&self, selection: vimlet::Selection, lines: Range<usize>) -> Vec<(usize, Range<usize>)> {
        let text = &self.file().text;
        let lines = lines.start..lines.end.min(text.lines());
        if matches!(selection.shape, vimlet::Shape::Block { .. }) {
            let ranges = self.block_target(selection, Some(lines)).ranges;
            return ranges.iter().map(|r| r.as_range()).map(|r| {
                let line = text.line_of(r.start);
                (line, r.start - text.start(line)..r.end - text.start(line))
            }).collect();
        }
        let (a, b) = (selection.anchor.0.min(selection.cursor.0), selection.anchor.0.max(selection.cursor.0));
        let (first, last) = (text.line_of(a), text.line_of(b));
        let whole = selection.shape == vimlet::Shape::Line;
        let of = |line: usize| {
            let (start, end) = (text.start(line), text.end(line));
            let from = if whole || line > first { 0 } else { a - start };
            let to = if whole || line < last || b >= end { end + 1 } else { vimlet::TextSource::next_grapheme(text, b) };
            (line, from..to - start)
        };
        (first.max(lines.start)..(last + 1).min(lines.end)).map(of).collect()
    }

    /// What is typed after `/` so far, or was searched for last, in `lines` of `view`.
    pub fn matches(&self, view: ViewId, lines: Range<usize>) -> Vec<Range<Pos>> {
        let Some(file) = self.views.get(&view).and_then(|v| self.get(v.file)) else { return Vec::new() };
        let lines = lines.start.min(file.text.lines())..lines.end.min(file.text.lines());
        let pattern = match self.typed_pattern() {
            Some(pattern) => Some(pattern),
            None if self.options.hlsearch && !self.unlit => self.search.as_ref().and_then(|s| self.pattern(s).ok()),
            None => None,
        };
        let Some(pattern) = pattern else { return Vec::new() };
        let found = pattern.matches(&file.text, lines).filter(|m| !m.is_empty()).map(|m| file.text.pos(m.start)..file.text.pos(m.end));
        found.collect()
    }

    /// The match that `:s///c` asks about.
    pub fn asked(&self) -> Option<Range<Pos>> {
        let range = self.confirm.as_ref()?.asked()?;
        let text = &self.file().text;
        Some(text.pos(range.start)..text.pos(range.end))
    }

    /// The text in a register: `'"'` is the unnamed one. `true` is for whole lines.
    pub fn register(&mut self, name: char) -> Option<(String, bool)> {
        let register = self.registers.get(Name::new(name)?)?;
        Some((register.text().to_owned(), register.shape() == vimlet::Shape::Line))
    }

    // What its user tells it.

    /// How many rows of how many cells `view` has.
    pub fn resize(&mut self, view: ViewId, rows: u32, columns: u32) {
        if let Some(view) = self.views.get_mut(&view) {
            (view.rows, view.columns) = (rows.max(1), columns.max(1));
        }
        self.reveal(view);
    }

    /// Keys in Vim's notation.
    pub fn keys(&mut self, notation: &str) {
        ed_proto::keys(notation).into_iter().for_each(|k| self.key(k));
    }

    /// A file's own indentation, which its language says.
    pub fn set_indent(&mut self, file: FileId, indent: Indent) {
        if let Some(file) = self.files.iter_mut().find(|f| f.id == file) {
            file.indent = indent;
        }
    }

    /// Show a file that was read: in a new split at `split` of the active one, or in that one.
    /// One that is open already is only shown.
    pub fn open(&mut self, path: &str, contents: &str, split: Option<Side>, at: Option<Pos>) -> FileId {
        let open = self.files.iter().find(|f| f.path.as_deref() == Some(path)).map(|f| f.id);
        let id = open.unwrap_or_else(|| {
            let id = FileId(self.id());
            let tab = self.files.iter().position(|f| f.id == self.view().file).map_or(0, |i| i + 1);
            self.files.insert(tab, File::new(id, Some(path.to_owned()), contents, self.options.indent));
            for mark in self.global_marks.values_mut().filter(|m| m.file.is_none() && m.path.as_deref() == Some(path)) {
                mark.file = Some(id);
            }
            id
        });
        let before = self.view().file;
        if at.is_some() {
            self.end_typing();
        }
        let from = self.place();
        if let Some(side) = split {
            self.split(side);
        }
        self.show(id);
        if let Some(pos) = at {
            self.jump_to(pos);
            if self.place() != from {
                self.view_mut().jumps.leave(from);
            }
            self.uncover();
            self.reveal(self.active);
        }
        // The empty file that Eshvi starts with was only there because one has to be.
        if before != id && self.get(before).is_some_and(File::untouched) && self.views.values().all(|v| v.file != before) {
            self.forget(before);
        }
        self.sync();
        id
    }

    /// Which files are open and how the window is divided.
    pub fn arrangement(&self) -> Arrangement {
        let named: Vec<&File> = self.files.iter().filter(|f| f.path.is_some()).collect();
        let cursor = |f: &File| {
            let shown = std::iter::once(self.active).chain(self.splits.views()).map(|v| &self.views[&v]).find(|v| v.file == f.id);
            shown.map_or(f.cursor, |v| f.text.pos(v.cursor))
        };
        let view = |id: ViewId| {
            let view = &self.views[&id];
            let file = self.get(view.file).expect("a split's file is open");
            OneView {
                file: named.iter().position(|f| f.id == view.file),
                cursor: file.text.pos(view.cursor),
                top: view.top as u32,
                closed: view.closed.folds().to_vec(),
                lines: file.text.lines() as u32,
                active: id == self.active,
            }
        };
        Arrangement {
            files: named.iter().map(|f| OpenFile { path: f.path.as_deref().unwrap_or_default().into(), cursor: cursor(f) }).collect(),
            splits: Some(self.splits.to_keep(&view)),
        }
    }

    /// Divide the window as it was. `files` are those of `kept`, which are open again, but for
    /// those that couldn't be.
    pub fn arrange(&mut self, kept: &Arrangement, files: &[Option<FileId>]) {
        for (was, id) in kept.files.iter().zip(files) {
            if let Some(file) = self.files.iter_mut().find(|f| Some(f.id) == *id) {
                file.cursor = file.text.pos(file.text.at(was.cursor));
            }
        }
        self.one_cursor();
        let (mut views, mut active) = (BTreeMap::new(), None);
        let splits = kept.splits.as_ref().and_then(|splits| {
            Splits::from_kept(splits, &mut |one| {
                let file = one.file.and_then(|i| *files.get(i)?)?;
                let text = &self.get(file)?.text;
                let mut view = View::new(file, self.options.look);
                view.cursor = text.at(one.cursor);
                view.top = (one.top as usize).min(text.last_line());
                // (Of a text that is another one now they would hide something else.)
                let fit = |f: &Fold| f.first < f.last && (f.last as usize) < text.lines();
                if text.lines() == one.lines as usize && one.closed.iter().all(fit) {
                    view.closed = Closed::new(one.closed.clone());
                }
                let id = ViewId(self.id());
                views.insert(id, view);
                if one.active {
                    active = Some(id);
                }
                Some(id)
            })
        });
        let before = self.view().file;
        match splits {
            Some(splits) => {
                self.active = active.unwrap_or_else(|| splits.views()[0]);
                (self.splits, self.views) = (splits, views);
                for view in self.splits.views() {
                    let was = std::mem::replace(&mut self.active, view);
                    self.uncover();
                    self.active = was;
                }
            }
            None => {
                let Some(first) = files.iter().flatten().next() else { return };
                self.show(*first);
            }
        }
        if self.get(before).is_some_and(File::untouched) && self.views.values().all(|v| v.file != before) {
            self.forget(before);
        }
    }

    /// A file that was read gets a tab, and nothing else changes. Its path isn't open yet.
    pub fn add_file(&mut self, path: &str, contents: &str) -> FileId {
        let id = FileId(self.id());
        // (After those that were added before it.)
        self.files.push(File::new(id, Some(path.to_owned()), contents, self.options.indent));
        id
    }

    /// The active split shows `file`, which was just opened: put the cursor where it was once.
    /// That is no jump.
    pub fn go_back_to(&mut self, file: FileId, pos: Pos) {
        if self.view().file == file {
            self.end_typing();
            // (There can be fewer lines now.)
            let line = pos.line.min(self.file().text.last_line() as u32);
            self.jump_to(if line == pos.line { pos } else { Pos::new(line, 0) });
            self.uncover();
            self.center();
        }
    }

    /// An empty file with no name, in the active split.
    pub fn new_file(&mut self) -> FileId {
        let id = FileId(self.id());
        let tab = self.files.iter().position(|f| f.id == self.view().file).map_or(0, |i| i + 1);
        self.files.insert(tab, File::new(id, None, "", self.options.indent));
        self.select(id);
        id
    }

    /// A file has another path now.
    pub fn rename(&mut self, file: FileId, path: Option<&str>) {
        if let Some(file) = self.files.iter_mut().find(|f| f.id == file) {
            file.path = path.map(str::to_owned);
        }
    }

    /// The file on disk has `contents` now, and so should this. It is a change to undo.
    pub fn reload(&mut self, file: FileId, contents: &str) {
        self.replace(file, contents);
        if let Some(file) = self.files.iter_mut().find(|f| f.id == file) {
            let state = file.history.state();
            file.history.set_saved(state);
        }
    }

    /// Give a file another text, which isn't saved. It is a change to undo.
    pub fn replace(&mut self, file: FileId, contents: &str) {
        if self.get(file).is_none() {
            return;
        }
        // (What is typed into several lines, or over others, counts on those being there.)
        if self.view().file == file && (self.is_inserting() && self.keys.in_block || self.view().state.mode() == vimlet::Mode::Replace) {
            self.leave_insert();
        }
        let like = File::new(file, None, contents, self.options.indent);
        let (old, new) = (self.text(file), like.text.to_text());
        if old != new {
            // Only what is between the start and the end they share, so that marks stay.
            let start = alike(old.chars(), new.chars());
            let end = alike(old[start..].chars().rev(), new[start..].chars().rev());
            self.change_elsewhere(file, vec![(start..old.len() - end, new[start..new.len() - end].to_owned())]);
        }
        let file = self.files.iter_mut().find(|f| f.id == file).expect("it was there");
        if file.end_lines_as(&like) {
            // (Undo gives the old text, but not the old line breaks.)
            file.history.never_saved();
        }
        file.history.close();
        self.sync();
    }

    /// Make changes that a language server or git says, each to the text as it is now. What is being
    /// typed goes on, and undoing it undoes them too.
    pub fn apply(&mut self, id: FileId, mut changes: Vec<(Range<Pos>, String)>) -> Result<(), String> {
        let Some(file) = self.get(id) else { return Err("The file isn't open any more".into()) };
        let inserting = self.view().file == id && matches!(self.view().state.mode(), vimlet::Mode::Insert | vimlet::Mode::Replace);
        // (Those lines are where the insertion started, for vimlet.)
        if inserting && (self.keys.in_block || self.view().state.mode() == vimlet::Mode::Replace) {
            return Err("The text can't be changed elsewhere while several lines are typed into, or replaced".into());
        }
        changes.sort_by_key(|(range, _)| (range.start, range.end));
        let mut all: Vec<(Range<usize>, String)> = Vec::new();
        for (range, new) in changes {
            let (start, end) = (file.text.at(range.start), file.text.at(range.end));
            if start > end || all.last().is_some_and(|(before, _)| before.end > start) {
                return Err("The changes don't fit together, and none was made".into());
            }
            // Only what is different, so that marks and the cursor stay.
            let new = new.replace("\r\n", "\n");
            let old = file.text.slice(start..end);
            let head = alike(old.chars(), new.chars());
            let tail = alike(old[head..].chars().rev(), new[head..].chars().rev());
            all.push((start + head..end - tail, new[head..new.len() - tail].to_owned()));
        }
        all.retain(|(range, new)| !range.is_empty() || !new.is_empty());
        // A cursor in a changed part stays in that part's line, and in its column.
        let mut cursors = Vec::new();
        for (view, v) in self.views.iter().filter(|(_, v)| v.file == id) {
            let Some(i) = all.iter().position(|(r, _)| r.start < v.cursor && v.cursor < r.end) else { continue };
            let (range, new) = &all[i];
            let start = all[..i].iter().fold(range.start, |at, (r, new)| at + new.len() - r.len());
            cursors.push((*view, file.text.pos(range.start), file.text.pos(v.cursor), start..start + new.len()));
        }
        self.change_elsewhere(id, all);
        for (view, from, at, part) in cursors {
            let text = &self.files.iter().find(|f| f.id == id).expect("it was there").text;
            let start = text.pos(part.start);
            let byte = if at.line == from.line { at.byte - from.byte + start.byte } else { at.byte };
            let view = self.views.get_mut(&view).expect("it was there");
            view.cursor = text.at(Pos::new(at.line - from.line + start.line, byte)).min(part.end);
            view.settle(text);
        }
        if !inserting && self.view().file == id {
            let on = self.on_character(self.view().cursor);
            self.view_mut().cursor = on;
        }
        self.uncover();
        self.sync();
        self.reveal(self.active);
        Ok(())
    }

    /// Make changes that nobody typed.
    fn change_elsewhere(&mut self, id: FileId, changes: ops::Changes) {
        if self.view().file == id {
            self.keys.insert_start = moved_with(self.keys.insert_start, &changes);
        }
        self.change(id, changes);
        self.look_for_leaps_again(id);
    }

    /// Write a file to its own path, or to `path`.
    pub fn save(&mut self, file: FileId, path: Option<String>, force: bool) {
        if let Err(error) = self.write(file, path, force) {
            self.complain(error);
        }
    }

    /// `:set`, for all files and splits there are and will be.
    pub fn configure(&mut self, arg: &str) -> Result<(), String> {
        let before = self.options.clone();
        self.options.set(arg)?;
        let Options { indent, look, .. } = self.options;
        self.registers.shared = self.options.clipboard;
        if indent != before.indent {
            self.files.iter_mut().for_each(|f| f.indent = indent);
        }
        if look != before.look {
            self.views.values_mut().for_each(|v| v.look = look);
        }
        Ok(())
    }

    /// Whether a command was begun that needs more keys.
    pub fn is_pending(&self) -> bool {
        self.keys.is_pending() || self.view().state.has_pending_input()
    }

    /// How writing a file went, which `Out::Write` asked for: to `path`, or why it didn't.
    pub fn written(&mut self, file: FileId, result: Result<&str, String>) {
        let closing = self.closing.remove(&file);
        let Some(of) = self.files.iter_mut().find(|f| f.id == file) else { return };
        let state = of.writing.take();
        match result {
            Err(error) => self.complain(error),
            Ok(path) => {
                // (`:w other` writes a copy, unless the file had no path yet.)
                if of.path.get_or_insert_with(|| path.to_owned()) == path {
                    state.into_iter().for_each(|s| of.history.set_saved(s));
                }
                // (It can be gone meanwhile, or show another file.)
                if let Some(view) = closing.filter(|v| self.file_of(*v) == Some(file)) {
                    if let Err(error) = self.close(view, false) {
                        self.complain(error);
                    }
                }
            }
        }
        self.sync();
    }

    // Files and splits.

    /// Show `file` in the active split, with the cursor where it was there last.
    fn show(&mut self, file: FileId) {
        if self.view().file == file {
            return;
        }
        self.leave_file();
        let (cursor, closed) = self.get(file).map_or_else(Default::default, |f| (f.text.at(f.cursor), f.closed.clone()));
        let view = self.view_mut();
        view.file = file;
        view.closed = closed;
        view.cursor = cursor;
        (view.top, view.skip, view.left) = (0, 0, 0);
        view.jumps.shows(file);
        self.uncover();
        self.center();
    }

    /// End what goes on in the active split, and note where its cursor is.
    fn leave_file(&mut self) {
        self.stop_asking();
        self.one_cursor();
        // (Or the rest of a command that began here would be done there.)
        self.keys.forget_begun();
        let pos = self.pos();
        let closed = self.view().closed.clone();
        let file = self.file_mut();
        (file.cursor, file.closed) = (pos, closed);
        let view = self.view_mut();
        view.selection = None;
        view.state = view::normal();
        view.x = None;
    }

    /// The marks, jumps and the last insertion's end in the active file.
    fn places(&mut self) -> impl Iterator<Item = &mut Pos> {
        let id = self.views[&self.active].file;
        let file = self.files.iter_mut().find(|f| f.id == id).expect("a split's file is open");
        let jumps = self.views.values_mut().flat_map(move |v| v.jumps.places(id));
        let global = self.global_marks.values_mut().filter(move |m| m.file == Some(id)).map(|m| &mut m.pos);
        file.marks.values_mut().chain(&mut file.inserted).chain(jumps).chain(global)
    }

    /// The tab `by` further, or tab number `to`.
    fn go_to_tab(&mut self, to: Option<usize>, by: isize) -> bool {
        let count = self.files.len();
        let now = self.files.iter().position(|f| f.id == self.view().file).unwrap_or(0);
        let to = match to {
            Some(to) if !(1..=count).contains(&to) => return false,
            Some(to) => to - 1,
            None => (now as isize + by).rem_euclid(count as isize) as usize,
        };
        let file = self.files[to].id;
        self.show(file);
        true
    }

    /// Divide the active split; the new one, which shows the same, is active then.
    fn split(&mut self, side: Side) {
        let new = ViewId(self.id());
        self.splits.split(self.active, new, side);
        let from = self.view();
        let mut view = View::new(from.file, from.look);
        (view.cursor, view.top, view.rows, view.columns) = (from.cursor, from.top, from.rows, from.columns);
        (view.skip, view.left) = (from.skip, from.left);
        view.jumps = from.jumps.clone();
        view.closed = from.closed.clone();
        self.views.insert(new, view);
        self.focus(new);
    }

    /// Make `view` the active split.
    pub fn focus(&mut self, view: ViewId) {
        if view == self.active || !self.views.contains_key(&view) {
            return;
        }
        self.leave_file();
        self.active = view;
        self.uncover();
        if self.splits.zoomed() {
            self.splits.zoom(Some(view));
        }
    }

    /// `:q`: close a split; the last one closes its file, and the last file the window.
    fn close(&mut self, view: ViewId, force: bool) -> Result<(), String> {
        if self.views.len() > 1 {
            self.remove_view(view);
            return Ok(());
        }
        let file = self.view().file;
        if !force {
            self.keep_changes(file)?;
        }
        self.close_file(file);
        Ok(())
    }

    /// `:close`: only the split, never its file.
    fn close_split(&mut self) -> Result<(), String> {
        if self.views.len() < 2 {
            return Err("This is the only split".into());
        }
        self.remove_view(self.active);
        Ok(())
    }

    /// Refuse to lose what isn't written.
    fn keep_changes(&self, file: FileId) -> Result<(), String> {
        match self.get(file) {
            Some(f) if f.history.modified() => {
                Err(format!("{} has changes that aren't written (add ! to drop them)", f.path.as_deref().unwrap_or("The unnamed file")))
            }
            _ => Ok(()),
        }
    }

    fn remove_view(&mut self, view: ViewId) {
        if view == self.active {
            let sides = [Side::Left, Side::Up, Side::Right, Side::Down];
            let next = sides.iter().find_map(|s| self.splits.beside(view, *s)).or_else(|| self.splits.views().into_iter().find(|v| *v != view));
            next.into_iter().for_each(|v| self.focus(v));
        }
        self.splits.remove(view);
        self.views.remove(&view);
    }

    /// Close a file whatever is in it. Splits that show it get the next one.
    pub fn close_file(&mut self, file: FileId) {
        let Some(tab) = self.files.iter().position(|f| f.id == file) else { return };
        let next = self.files.get(tab + 1).or_else(|| self.files.get(tab.wrapping_sub(1))).map(|f| f.id);
        let Some(next) = next else {
            self.out.push(Out::Quit);
            return;
        };
        let active = self.active;
        // (The active one last: its cursor is the one that the file is left with.)
        for view in self.splits.views().into_iter().filter(|v| *v != active).chain([active]) {
            if self.views[&view].file == file {
                self.active = view;
                self.show(next);
            }
        }
        self.active = active;
        self.forget(file);
    }

    fn forget(&mut self, file: FileId) {
        let Some(at) = self.files.iter().position(|f| f.id == file) else { return };
        let File { path, cursor, .. } = self.files.remove(at);
        self.closing.remove(&file);
        self.views.values_mut().for_each(|v| v.jumps.closed(file));
        self.global_marks.values_mut().filter(|m| m.file == Some(file)).for_each(|m| m.file = None);
        self.out.push(Out::Closed { file, path, pos: cursor });
    }
}

/// Where `at` is after `changes`, which are in order. Inside of one, it is where that starts.
fn moved_with(at: usize, changes: &ops::Changes) -> usize {
    let mut to = at;
    for (range, new) in changes.iter().take_while(|(r, _)| r.start < at) {
        if range.end > at {
            return to - (at - range.start);
        }
        to = to + new.len() - range.len();
    }
    to
}

/// How many bytes both start with.
fn alike(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum()
}

impl Default for Core {
    fn default() -> Core {
        Core::new()
    }
}
