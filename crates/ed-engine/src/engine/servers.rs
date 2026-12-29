//! What the language servers are asked by a key or command, and what is done with the answers.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ed_core::Ask;
use ed_lsp::{Action, Answer, Asker, Change, Config, Location, News, Question, Servers};
use ed_proto::{About, Command, Completion, Diagnostic, Edit, Event, FileId, Hint, Listed, Names, Offer, Picker, PickerItem, Popup, Pos, Problem, Problems, Progress, Running, Server, Severity, Signatures, Symbol, ViewId};

use super::State;
use crate::completion::Menu;
use crate::disk;
use crate::headings::headings;
use crate::tokens::Tokens;

/// The names in a file are asked for this long after its last change.
const QUIET: Duration = Duration::from_millis(400);
/// What a server must have to be asked for them.
const NAMES: &str = "documentSymbolProvider";
/// And for hints. Those are asked for so many lines above and below what is shown too.
const HINTS: &str = "inlayHintProvider";
const AROUND: u32 = 100;
/// And for what the words are, which is asked for at once if a file has no more lines than this.
const TOKENS: &str = "semanticTokensProvider";
const FEW: usize = 5000;

/// By file.
type AllProblems = Vec<(PathBuf, Vec<Problem>)>;

/// The language servers, what they were asked, and what of theirs is shown.
pub struct Help {
    pub servers: Servers,
    /// As the settings have them.
    list: Vec<Server>,
    waiting: Vec<Waiting>,
    pub menu: Option<Menu>,
    pub signatures: Option<Signatures>,
    popup: Option<Popup>,
    outlines: HashMap<FileId, Outline>,
    hinted: HashMap<FileId, Said>,
    pub tokens: Tokens,
    /// What was asked for of them.
    worded: HashMap<FileId, Said>,
    /// How many outlines there were.
    outlined: u64,
    /// The file that a picker for the project's names was opened from.
    picking: Option<FileId>,
    offered: Option<Offered>,
    /// The GUI shows a list of all problems: what it was told last, if it was told yet.
    listed: Option<Option<AllProblems>>,
    shown: Shown,
}

/// What servers can do, to choose from.
struct Offered {
    /// The question's number.
    id: u64,
    file: FileId,
    /// Of the text that they are for.
    version: u64,
    all: Vec<Action>,
}

/// The changes to several files that were made.
#[derive(Default)]
pub(super) struct Made {
    places: usize,
    pub files: Vec<PathBuf>,
    /// Why there are files that weren't changed.
    pub wrong: Option<String>,
}

/// What the GUI has.
#[derive(Default)]
struct Shown {
    popup: Option<Popup>,
    signatures: Option<Signatures>,
    completion: Option<Completion>,
    problems: Vec<Problems>,
    progress: Vec<Progress>,
    running: Vec<Running>,
    /// Whose names, and which (`Outline::number`), or why there are none.
    names: Option<(FileId, Result<u64, String>)>,
}

/// The names that a file defines, moved along to the text as it is now.
#[derive(Default)]
struct Outline {
    symbols: Vec<Symbol>,
    /// The version that they are of, or that they were asked for.
    version: Option<u64>,
    /// The servers that were asked (`Servers::able`). Others, or the same started again, are asked too.
    of: Vec<(u64, u64)>,
    changed: Option<Instant>,
    /// It is Markdown: its headings are its names, and no server is asked.
    markdown: bool,
    /// The names, or where they are, were said to be others so many outlines ago. 0: they aren't
    /// known yet.
    number: u64,
    /// They were moved since.
    moved: bool,
}

/// What the hints were asked for that a file has, or what is known of its words.
struct Said {
    version: u64,
    /// The servers, as `Outline::of`.
    of: Vec<(u64, u64)>,
    lines: Range<u32>,
}

/// A question to the servers, and where the cursor was.
struct Waiting {
    ask: u64,
    view: ViewId,
    file: FileId,
    at: Pos,
    wants: Wants,
    /// Why there is no answer, as a server said it.
    why: Option<String>,
}

/// What was asked for, with the answers until now.
pub enum Wants {
    /// With who says it.
    Hover(Vec<(u64, String)>),
    /// `none`: what to say when there are none.
    Places { title: &'static str, none: &'static str, found: Vec<Location> },
    Signatures,
    Completion,
    /// All there is to know of an item in the menu.
    Item { server: u64, index: usize },
    /// The changes that go with an item that was accepted.
    Import,
    /// `pick`: to choose one from.
    Symbols { pick: bool, found: Option<Vec<Symbol>> },
    /// For the picker's query with this number.
    ProjectSymbols { id: u64, found: Vec<PickerItem> },
    Rename(String),
    Format,
    /// `version`: of the text that they are for.
    Actions { version: u64, found: Vec<Action> },
    /// What the chosen one is.
    Action(Box<Action>),
    Hints(Vec<Hint>),
    Tokens,
    /// The command that was the rest of it. Only a failure is of interest.
    Command,
    /// For the GUI, with this number.
    Other(u64),
}

impl Help {
    pub fn new(logs: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Help {
        Help {
            servers: Servers::new(logs, wake),
            list: Vec::new(),
            waiting: Vec::new(),
            menu: None,
            signatures: None,
            popup: None,
            outlines: HashMap::new(),
            hinted: HashMap::new(),
            tokens: Tokens::default(),
            worded: HashMap::new(),
            outlined: 0,
            picking: None,
            offered: None,
            listed: None,
            shown: Shown::default(),
        }
    }

    pub fn edited(&mut self, file: FileId, version: u64, edits: &[Edit]) {
        self.servers.edited(file, version, edits);
        self.tokens.edited(file, edits);
        let outline = self.outlines.entry(file).or_default();
        outline.changed = Some(Instant::now());
        outline.moved = true;
        for s in &mut outline.symbols {
            for edit in edits {
                s.start = ed_lsp::moved(s.start, edit, false);
                s.end = ed_lsp::moved(s.end, edit, true).max(s.start);
                s.at = ed_lsp::moved(s.at, edit, false);
            }
        }
    }

    pub fn closed(&mut self, file: FileId) {
        self.servers.close(file);
        self.outlines.remove(&file);
        self.hinted.remove(&file);
        self.worded.remove(&file);
        self.tokens.forget(file);
        self.waiting.retain(|w| w.file != file || matches!(w.wants, Wants::Other(_)));
    }

    /// Nothing is typed any more.
    pub fn stop(&mut self) {
        (self.menu, self.signatures) = (None, None);
        self.waiting.retain(|w| !matches!(w.wants, Wants::Completion | Wants::Signatures | Wants::Item { .. }));
    }

    /// What `at` is in, the outermost first: a class and its function.
    pub fn within(&self, file: FileId, at: Pos) -> Vec<String> {
        let part = |s: &&Symbol| !matches!(s.kind, "Variable" | "Constant" | "Field" | "Property" | "EnumMember" | "String" | "Number" | "Boolean" | "Array" | "Key" | "Null");
        let around = |s: &&Symbol| s.start <= at && at <= s.end;
        self.outlines.get(&file).into_iter().flat_map(|o| &o.symbols).filter(part).filter(around).map(|s| s.name.clone()).collect()
    }

    /// The language of `file`, which can be another one now.
    pub fn set_language(&mut self, file: FileId, language: Option<&str>) {
        let markdown = language == Some("markdown");
        if self.outlines.get(&file).is_some_and(|o| o.markdown) != markdown {
            self.outlines.insert(file, Outline { markdown, ..Outline::default() });
        }
    }

    /// The names of `file` are others, or elsewhere.
    fn outlined(&mut self, file: FileId, symbols: Option<Vec<Symbol>>) {
        self.outlined += 1;
        let outline = self.outlines.entry(file).or_default();
        let same = outline.number > 0 && !outline.moved && symbols.as_ref().is_none_or(|s| *s == outline.symbols);
        if let Some(symbols) = symbols {
            outline.symbols = symbols;
        }
        outline.moved = false;
        if !same {
            outline.number = self.outlined;
        }
    }

    /// What there is to say of the names in `file`; `None`: that isn't known yet.
    fn names(&self, file: FileId) -> Option<Result<u64, String>> {
        let outline = self.outlines.get(&file);
        let markdown = outline.is_some_and(|o| o.markdown);
        if !markdown && !self.servers.can(file, NAMES) {
            return Some(Err(self.servers.why_not(file)));
        }
        outline.map(|o| o.number).filter(|n| *n > 0).map(Ok)
    }

    fn is_waiting(&self, for_what: impl Fn(&Waiting) -> bool) -> bool {
        self.waiting.iter().any(for_what)
    }

    /// The names of `file` are to be asked for, and from when on.
    fn names_due(&self, file: FileId, version: u64) -> Option<Instant> {
        let outline = self.outlines.get(&file);
        if let Some(outline) = outline.filter(|o| o.markdown) {
            return (outline.version != Some(version)).then(|| outline.changed.map_or_else(Instant::now, |t| t + QUIET));
        }
        let able = self.servers.able(file, NAMES);
        let old = outline.is_none_or(|o| o.version != Some(version) || o.of != able);
        let asked = self.is_waiting(|w| w.file == file && matches!(w.wants, Wants::Symbols { .. }));
        (old && !asked && !able.is_empty()).then(|| outline.and_then(|o| o.changed).map_or_else(Instant::now, |t| t + QUIET))
    }

    /// The same for the hints in these lines of it.
    fn hints_due(&self, file: FileId, version: u64, lines: &Range<u32>) -> Option<Instant> {
        let asked = self.is_waiting(|w| w.file == file && matches!(w.wants, Wants::Hints(_)));
        if asked { None } else { self.due(HINTS, self.hinted.get(&file), file, version, lines) }
    }

    /// And for what its words are.
    fn tokens_due(&self, file: FileId, version: u64, lines: &Range<u32>) -> Option<Instant> {
        let asked = self.is_waiting(|w| w.file == file && matches!(w.wants, Wants::Tokens));
        if asked { None } else { self.due(TOKENS, self.worded.get(&file), file, version, lines) }
    }

    /// `said`: what is known already of what `provider` says.
    fn due(&self, provider: &str, said: Option<&Said>, file: FileId, version: u64, lines: &Range<u32>) -> Option<Instant> {
        let able = self.servers.able(file, provider);
        if able.is_empty() {
            return None;
        }
        match said {
            Some(h) if h.version == version && h.of == able => {
                let has = h.lines.start <= lines.start && lines.end <= h.lines.end;
                (!has).then(Instant::now)
            }
            _ => Some(self.outlines.get(&file).and_then(|o| o.changed).map_or_else(Instant::now, |t| t + QUIET)),
        }
    }
}

impl State {
    /// `None`: the same as before, whose languages can have other names now.
    pub(super) fn set_servers(&mut self, servers: Option<Vec<Server>>) {
        if let Some(servers) = servers {
            self.help.list = servers;
        }
        let read = |text: &str| Some(text).filter(|t| !t.is_empty()).and_then(|t| serde_json::from_str(t).ok());
        let config = |s: &Server| Config {
            name: s.name.clone(),
            cmd: s.cmd.clone(),
            filetypes: s.filetypes.iter().map(|f| self.languages.name(f).unwrap_or_else(|| f.clone())).collect(),
            root_markers: s.root_markers.clone(),
            needs_root: s.needs_root,
            settings: read(&s.settings),
            init_options: read(&s.init_options),
            env: s.env.clone(),
        };
        let configs = self.help.list.iter().map(config).collect();
        self.help.servers.configure(configs);
    }

    // Asking.

    /// Ask the servers. Whether one will answer; else it was said why not, unless `quietly`.
    pub(super) fn question(&mut self, question: &Question, wants: Wants, view: ViewId, file: FileId, at: Pos, quietly: bool) -> Option<u64> {
        match self.help.servers.ask(file, question) {
            Ok(ask) => {
                // (Only the last of these is answered.)
                if matches!(wants, Wants::Signatures | Wants::Completion | Wants::Symbols { .. } | Wants::ProjectSymbols { .. } | Wants::Actions { .. } | Wants::Hints(_) | Wants::Tokens) {
                    let same = std::mem::discriminant(&wants);
                    self.help.waiting.retain(|w| w.file != file || std::mem::discriminant(&w.wants) != same);
                }
                self.help.waiting.push(Waiting { ask, view, file, at, wants, why: None });
                Some(ask)
            }
            Err(why) => {
                if !quietly {
                    self.complain(why);
                }
                None
            }
        }
    }

    /// Ask for the rest of an item, of which the server hasn't said all yet.
    pub(super) fn ask_of_item(&mut self, server: u64, item: &ed_lsp::Item, wants: Wants, view: ViewId, file: FileId, at: Pos) {
        if let Some(ask) = self.help.servers.resolve(server, file, at, item) {
            self.help.waiting.push(Waiting { ask, view, file, at, wants, why: None });
        }
    }

    pub(super) fn asked(&mut self, what: Ask, view: ViewId, file: FileId, at: Pos) {
        let places = |title, none| Wants::Places { title, none, found: Vec::new() };
        let (question, wants) = match what {
            Ask::Hover => (Question::Hover(at), Wants::Hover(Vec::new())),
            Ask::Definition => (Question::Definition(at), places("Definitions", "No definition found")),
            Ask::References => (Question::References(at), places("References", "No references found")),
            Ask::Implementation => (Question::Implementation(at), places("Implementations", "No implementation found")),
            Ask::TypeDefinition => (Question::TypeDefinition(at), places("Type definitions", "No type definition found")),
            Ask::Declaration => (Question::Declaration(at), places("Declarations", "No declaration found")),
            Ask::Rename(name) => (Question::Rename(at, name.clone()), Wants::Rename(name)),
            Ask::Format => {
                let indent = self.core.indent_of(file);
                let columns = if indent.shiftwidth == 0 { indent.tabstop } else { indent.shiftwidth };
                (Question::Format { columns, spaces: indent.expandtab }, Wants::Format)
            }
            Ask::Actions(part) => (Question::Actions(part), Wants::Actions { version: self.core.version(file), found: Vec::new() }),
            Ask::Diagnostic => {
                let found = self.help.servers.diagnostics_on(file, at.line..at.line + 1);
                return if found.is_empty() { self.say("Nothing is wrong in this line") } else { self.pop_up(view, at, About::Diagnostics(found)) };
            }
            Ask::NextDiagnostic | Ask::PreviousDiagnostic => return self.go_to_problem(view, file, at, what == Ask::PreviousDiagnostic),
            Ask::Problems => return self.pick_problem(file, at),
            Ask::Symbols if self.help.outlines.get(&file).is_some_and(|o| o.markdown) => {
                self.read_headings(file);
                let found = self.help.outlines[&file].symbols.clone();
                return if found.is_empty() { self.say("There are no headings in this file") } else { self.pick_symbol(file, at, found) };
            }
            Ask::Symbols => {
                let known = self.help.outlines.get(&file).filter(|o| o.version == Some(self.core.version(file)) && !o.symbols.is_empty());
                if let Some(symbols) = known.map(|o| o.symbols.clone()) {
                    return self.pick_symbol(file, at, symbols);
                }
                (Question::Symbols, Wants::Symbols { pick: true, found: None })
            }
            Ask::ProjectSymbols => {
                // (What is typed there is asked for: `look_for_symbols`.)
                self.help.picking = Some(file);
                if self.help.servers.can(file, "workspaceSymbolProvider") {
                    self.pick("Symbols in the project", Vec::new(), true, 0);
                    return;
                }
                (Question::ProjectSymbols(String::new()), Wants::ProjectSymbols { id: 0, found: Vec::new() })
            }
            Ask::Info => {
                let info = self.help.servers.info(file);
                return self.say(info);
            }
            Ask::Restart => {
                return match self.help.servers.restart(Some(file)) {
                    0 => self.complain("There is no language server to restart for this file"),
                    1 => self.say("The language server is started again"),
                    n => self.say(format!("{n} language servers are started again")),
                }
            }
            Ask::Log => {
                return match self.help.servers.log_path(file) {
                    Some(path) => self.open(&path, None, None),
                    None => self.complain("No language server was started yet"),
                }
            }
        };
        self.question(&question, wants, view, file, at, false);
    }

    fn read_headings(&mut self, file: FileId) {
        let version = self.core.version(file);
        if self.help.outlines.get(&file).is_some_and(|o| o.version != Some(version)) {
            self.help.outlined(file, Some(headings(&self.core.rope(file))));
            self.help.outlines.entry(file).or_default().version = Some(version);
        }
    }

    /// Something else is typed in the picker for the project's names.
    pub(super) fn look_for_symbols(&mut self, id: u64, text: String) {
        let Some(file) = self.help.picking else { return };
        let wants = Wants::ProjectSymbols { id, found: Vec::new() };
        if self.question(&Question::ProjectSymbols(text), wants, self.core.active(), file, Pos::default(), true).is_none() {
            self.events.push(Event::PickerItems { id, items: Vec::new() });
        }
    }

    /// Ask a server what only the GUI knows about.
    pub(super) fn ask_server(&mut self, id: u64, server: &str, method: &str, params: serde_json::Value, cursor: bool) {
        let (view, file, at) = (self.core.active(), self.file(), self.cursor());
        match self.help.servers.ask_server(server, method, params, file, cursor.then_some(at)) {
            Ok(ask) => self.help.waiting.push(Waiting { ask, view, file, at, wants: Wants::Other(id), why: None }),
            Err(why) => self.events.push(Event::ServerAnswer { id, answer: Err(why) }),
        }
    }

    // What they say.

    /// When to do something without a command: ask for names, or show words.
    pub(super) fn next_help(&self) -> Option<Instant> {
        let names = self.visible().into_iter().filter_map(|f| self.help.names_due(f, self.core.version(f)));
        let hints = self.lines_that_show(self.core.wants_hints()).into_iter().filter_map(|(f, lines)| self.help.hints_due(f, self.core.version(f), &lines));
        let tokens = self.lines_that_show(self.core.wants_tokens()).into_iter().filter_map(|(f, lines)| self.help.tokens_due(f, self.core.version(f), &lines));
        names.chain(hints).chain(tokens).chain(self.help.servers.next()).chain(self.help.menu.as_ref().and_then(Menu::next)).min()
    }

    /// The files that splits show, each once.
    fn visible(&self) -> Vec<FileId> {
        let mut files: Vec<FileId> = self.core.areas().into_iter().filter_map(|(view, _)| self.core.file_of(view)).collect();
        files.sort();
        files.dedup();
        files
    }

    /// The lines of each file that show, if something is `wanted` for them.
    fn lines_that_show(&self, wanted: bool) -> Vec<(FileId, Range<u32>)> {
        let mut all: Vec<(FileId, Range<u32>)> = Vec::new();
        let views = if wanted { self.core.areas() } else { Vec::new() };
        for (view, _) in views {
            let shown = self.core.shown(view);
            let (Some(file), Some(first), Some(last)) = (self.core.file_of(view), shown.first(), shown.last()) else { continue };
            let lines = first.start as u32..last.end as u32;
            match all.iter_mut().find(|(f, _)| *f == file) {
                Some((_, all)) => *all = all.start.min(lines.start)..all.end.max(lines.end),
                None => all.push((file, lines)),
            }
        }
        all
    }

    /// Ask for the hints of what shows, where they aren't known, and take those away that nobody
    /// wants or says any more.
    fn look_for_hints(&mut self) {
        let wanted = self.lines_that_show(self.core.wants_hints());
        let gone: Vec<FileId> = self.help.hinted.keys().copied().filter(|f| !self.core.wants_hints() || !self.help.servers.can(*f, HINTS)).collect();
        for file in gone {
            self.help.hinted.remove(&file);
            self.core.set_hints(file, Vec::new());
        }
        for (file, lines) in wanted {
            let version = self.core.version(file);
            if self.help.hints_due(file, version, &lines).is_none_or(|t| t > Instant::now()) {
                continue;
            }
            let (lines, part) = self.around(file, lines);
            let of = self.help.servers.able(file, HINTS);
            self.help.hinted.insert(file, Said { version, of, lines });
            self.question(&Question::Hints(part), Wants::Hints(Vec::new()), self.core.active(), file, Pos::default(), true);
        }
    }

    /// These lines and some around them, and the text in those.
    fn around(&self, file: FileId, lines: Range<u32>) -> (Range<u32>, Range<Pos>) {
        let count = self.core.line_count(file) as u32;
        let lines = lines.start.saturating_sub(AROUND)..(lines.end + AROUND).min(count);
        let last = lines.end.saturating_sub(1);
        let end = Pos::new(last, self.core.text_of_line(file, last as usize).len() as u32);
        (lines.clone(), Pos::new(lines.start, 0)..end)
    }

    /// The same for what the words are.
    fn look_for_tokens(&mut self) {
        let wanted = self.lines_that_show(self.core.wants_tokens());
        let gone: Vec<FileId> = self.help.worded.keys().copied().filter(|f| !self.core.wants_tokens() || !self.help.servers.can(*f, TOKENS)).collect();
        for file in gone {
            self.help.worded.remove(&file);
            self.help.tokens.forget(file);
        }
        for (file, lines) in wanted {
            let version = self.core.version(file);
            if self.help.tokens_due(file, version, &lines).is_none_or(|t| t > Instant::now()) {
                continue;
            }
            let of = self.help.servers.able(file, TOKENS);
            self.help.tokens.only(file, &of);
            let count = self.core.line_count(file);
            let (lines, part) = if count <= FEW { (0..count as u32, None) } else { let (lines, part) = self.around(file, lines); (lines, Some(part)) };
            self.help.worded.insert(file, Said { version, of, lines });
            self.question(&Question::Tokens(part), Wants::Tokens, self.core.active(), file, Pos::default(), true);
        }
    }

    /// Say what all problems are, if the GUI wants to know.
    fn list_problems(&mut self) {
        let Some(said) = &mut self.help.listed else { return };
        let all = self.help.servers.all_diagnostics();
        if said.as_ref() != Some(&all) {
            *said = Some(all.clone());
            self.events.push(Event::ProblemList(all));
        }
    }

    pub(super) fn want_problems(&mut self, wanted: bool) {
        self.help.listed = wanted.then_some(None);
        self.list_problems();
    }

    pub(super) fn hear_servers(&mut self) {
        self.help.servers.flush();
        for news in self.help.servers.hear() {
            match news {
                News::Answer { ask, answer, last, stale } => self.answer(ask, answer, last, stale),
                News::Message { error, text } => self.message(error, text),
                News::Diagnostics => {
                    self.list_problems();
                    let problems = self.help.servers.problems();
                    if problems != self.help.shown.problems {
                        self.help.shown.problems = problems.clone();
                        self.events.push(Event::Problems(problems));
                    }
                }
                News::Show(place) => self.open(&place.path, None, Some(place.start)),
                News::Change { by, changes } => self.change_for(&by, changes),
                News::Hints => self.help.hinted.values_mut().for_each(|h| h.of.clear()),
                News::Tokens => self.help.worded.values_mut().for_each(|w| w.of.clear()),
                News::Said { server, method, params } => self.events.push(Event::ServerSaid { server, method, params }),
                News::Progress => {
                    let running = self.help.servers.running();
                    if running != self.help.shown.running {
                        self.help.shown.running = running.clone();
                        self.events.push(Event::Servers(running));
                    }
                    let progress = self.help.servers.progress();
                    if progress != self.help.shown.progress {
                        self.help.shown.progress = progress.clone();
                        self.events.push(Event::Progress(progress));
                    }
                }
            }
        }
        self.look_for_words();
        for file in self.visible() {
            let version = self.core.version(file);
            if self.help.names_due(file, version).is_some_and(|t| t <= Instant::now()) {
                if self.help.outlines.get(&file).is_some_and(|o| o.markdown) {
                    self.read_headings(file);
                    continue;
                }
                // (Until there is an answer, they are where they were moved to.)
                if self.help.outlines.get(&file).is_some_and(|o| o.number > 0 && o.moved) {
                    self.help.outlined(file, None);
                }
                let of = self.help.servers.able(file, NAMES);
                let outline = self.help.outlines.entry(file).or_default();
                (outline.version, outline.of) = (Some(version), of);
                self.question(&Question::Symbols, Wants::Symbols { pick: false, found: None }, self.core.active(), file, Pos::default(), true);
            }
        }
        self.look_for_hints();
        self.look_for_tokens();
        self.carry_out();
    }

    fn answer(&mut self, ask: u64, answer: Answer, last: bool, stale: bool) {
        let Some(at) = self.help.waiting.iter().position(|w| w.ask == ask) else { return };
        let waiting = &mut self.help.waiting[at];
        match (&mut waiting.wants, answer) {
            (_, Answer::Nothing(why)) => waiting.why = why.or(waiting.why.take()),
            (Wants::Hover(found), Answer::Hover { server, text }) if !found.iter().any(|(_, t)| *t == text) => found.push((server, text)),
            (Wants::Places { found, .. }, Answer::Places(places)) => {
                for place in places {
                    // (Servers can differ in how much of it they mean.)
                    if !found.iter().any(|f| (&f.path, f.start) == (&place.path, place.start)) {
                        found.push(place);
                    }
                }
            }
            (Wants::Symbols { found, .. }, Answer::Symbols(mut symbols)) => {
                let found = found.get_or_insert_default();
                found.append(&mut symbols);
                found.sort_by_key(|s| (s.start, s.depth));
            }
            (Wants::ProjectSymbols { found, .. }, Answer::ProjectSymbols(symbols)) => {
                let item = |(at, name, kind, of): (Location, String, &'static str, String)| PickerItem { path: at.path, pos: at.start, what: Listed::Symbol { name, kind, depth: 0, of } };
                found.extend(symbols.into_iter().map(item));
            }
            (Wants::Completion, Answer::Completion { server, items, more }) => {
                let version = self.core.version(waiting.file);
                if let Some(menu) = self.help.menu.as_mut().filter(|m| m.ask.is_some_and(|(a, _)| a == ask)) {
                    let order: Vec<u64> = self.help.servers.able(waiting.file, "completionProvider").into_iter().map(|(id, _)| id).collect();
                    menu.add(ask, server, &order, version, items, more);
                }
            }
            (Wants::Item { server, index }, Answer::Item(item)) => {
                let version = self.core.version(waiting.file);
                if let Some(menu) = &mut self.help.menu {
                    menu.learn(*server, *index, version, *item);
                }
            }
            (Wants::Import, Answer::Item(item)) => {
                let file = waiting.file;
                self.change(file, item.more);
            }
            (Wants::Signatures, Answer::Signatures(signatures)) => {
                self.help.signatures = signatures;
            }
            (Wants::Rename(_), Answer::Renamed(_)) | (Wants::Format, Answer::Formatted(_)) | (Wants::Action(_), Answer::Action { .. }) if stale => {
                waiting.why = Some("The text was changed meanwhile, so nothing was done".into());
            }
            (Wants::Rename(name), Answer::Renamed(changes)) => {
                let name = name.clone();
                self.help.waiting.remove(at);
                return self.rename(&name, changes);
            }
            (Wants::Format, Answer::Formatted(changes)) => {
                let file = waiting.file;
                self.help.waiting.remove(at);
                // (Many servers send the whole text, whether it is another or not.)
                let version = self.core.version(file);
                if let Err(why) = self.core.apply(file, changes) {
                    self.complain(why);
                    return self.carry_out();
                }
                self.carry_out();
                if self.core.version(file) != version {
                    return;
                }
                // (A formatter that can't read the text changes nothing either.)
                let wrong = self.help.servers.diagnostics(file).iter().any(|d| d.severity == Severity::Error);
                return self.say(if wrong { "Nothing was formatted: there are errors in this file" } else { "It is formatted already" });
            }
            (Wants::Hints(found), Answer::Hints(mut hints)) => {
                found.append(&mut hints);
                found.sort_by_key(|h| h.at);
            }
            (Wants::Tokens, Answer::Tokens { server, lines, words, since }) => {
                let file = waiting.file;
                // (If they aren't wanted any more, this is too late.)
                if self.help.worded.contains_key(&file) {
                    self.help.tokens.say(file, server, lines, words, &since);
                    let of = self.help.servers.able(file, TOKENS);
                    self.help.tokens.only(file, &of);
                }
            }
            (Wants::Actions { found, .. }, Answer::Actions(mut actions)) => found.append(&mut actions),
            (Wants::Action(action), Answer::Action { changes, command }) => {
                let action = action.clone();
                self.help.waiting.remove(at);
                return self.carry_out_action(&action, changes, command);
            }
            (Wants::Command, Answer::Other(Err(why))) => {
                self.help.waiting.remove(at);
                return self.complain(why);
            }
            (Wants::Other(id), Answer::Other(answer)) => {
                let id = *id;
                self.help.waiting.remove(at);
                return self.events.push(Event::ServerAnswer { id, answer });
            }
            _ => {}
        }
        if last {
            let waiting = self.help.waiting.remove(at);
            self.answered(waiting);
        } else if matches!(self.help.waiting[at].wants, Wants::Completion) {
            self.narrow_menu();
        }
    }

    /// All servers answered.
    fn answered(&mut self, waiting: Waiting) {
        let Waiting { ask, view, file, at, wants, why } = waiting;
        // (What the user went away from is of no interest any more.)
        let here = self.core.active() == view && self.file() == file && self.cursor() == at;
        match wants {
            Wants::Hover(found) if here && found.is_empty() => self.nothing(why, "Nothing is known about this"),
            Wants::Hover(mut found) if here => {
                // (Whichever answered first.)
                let order = self.help.servers.able(file, "hoverProvider");
                found.sort_by_key(|(server, _)| order.iter().position(|(id, _)| id == server));
                let texts: Vec<String> = found.into_iter().map(|(_, text)| text).collect();
                self.pop_up(view, at, About::Hover(texts.join("\n\n---\n\n")));
            }
            Wants::Places { title, none, found } if here => match &found[..] {
                [] => self.nothing(why, none),
                [one] => self.open(&one.path.clone(), None, Some(one.start)),
                _ => {
                    let (own, mut found) = (self.path(file), found);
                    found.sort_by(|a, b| (Some(&a.path) != own.as_ref(), &a.path, a.start).cmp(&(Some(&b.path) != own.as_ref(), &b.path, b.start)));
                    let item = |l: Location| {
                        let end = if l.end.line == l.start.line { l.end.byte as usize } else { l.line.len() };
                        PickerItem { path: l.path, pos: l.start, what: Listed::Place { start: l.start.byte as usize, end: end.max(l.start.byte as usize), line: l.line } }
                    };
                    self.pick(title, found.into_iter().map(item).collect(), false, 0);
                }
            },
            Wants::Symbols { pick, found } => {
                // (Without an answer, what was known before is still better.)
                self.help.outlined(file, found.clone());
                let found = found.unwrap_or_default();
                if pick && found.is_empty() {
                    self.nothing(why, "There are no names in this file");
                } else if pick && self.file() == file {
                    self.pick_symbol(file, self.cursor(), found);
                }
            }
            Wants::ProjectSymbols { id, found } => self.events.push(Event::PickerItems { id, items: found }),
            Wants::Completion => {
                if let Some(menu) = self.help.menu.as_mut().filter(|m| m.ask.is_some_and(|(a, _)| a == ask)) {
                    menu.answered(ask);
                    self.narrow_menu();
                }
            }
            // (Without an answer, those that are there are still better. If they aren't wanted any
            // more, this one is too late.)
            Wants::Hints(found) if why.is_none() && self.help.hinted.contains_key(&file) => self.core.set_hints(file, found),
            Wants::Actions { .. } if !here => {}
            Wants::Actions { found, .. } if found.is_empty() => self.nothing(why, "There is nothing to do here"),
            Wants::Actions { version, mut found } => {
                // (What is wrong first, and the most likely of that.)
                found.sort_by_key(|a| (rank(&a.kind), !a.preferred));
                let all = found.iter().map(|a| Offer { title: a.title.clone(), kind: called(&a.kind) }).collect();
                self.help.offered = Some(Offered { id: ask, file, version, all: found });
                self.events.push(Event::Actions { id: ask, all });
            }
            Wants::Action(_) => self.nothing(why, "The language server has nothing to change here"),
            // (It is gone.)
            Wants::Other(id) => self.events.push(Event::ServerAnswer { id, answer: Err("The language server ended".into()) }),
            Wants::Rename(_) | Wants::Format => self.nothing(why, "The language server has nothing to change here"),
            _ => {}
        }
    }

    /// There is no answer: say why, and what may be the reason.
    fn nothing(&mut self, why: Option<String>, none: &str) {
        if let Some(why) = why {
            return self.complain(why);
        }
        let busy = self.help.servers.progress().into_iter().next().map(|p| {
            let percent = p.percent.map_or(String::new(), |n| format!(" {n}%"));
            format!(" ({} is still at it: {}{percent})", p.server, p.task)
        });
        self.say(format!("{none}{}", busy.unwrap_or_default()));
    }

    // Changing texts.

    /// Make changes to an open file, a server's or git's.
    pub(super) fn change(&mut self, file: FileId, changes: Vec<Change>) {
        if let Err(why) = self.try_change(file, changes) {
            self.complain(why);
        }
    }

    fn try_change(&mut self, file: FileId, changes: Vec<Change>) -> Result<(), String> {
        if changes.is_empty() {
            return Ok(());
        }
        let result = self.core.apply(file, changes);
        self.carry_out();
        result
    }

    /// Do what was chosen of what `Event::Actions` offered.
    pub(super) fn run_action(&mut self, id: u64, index: usize) {
        let Some(offered) = self.help.offered.take_if(|o| o.id == id) else { return };
        let Offered { file, version, mut all, .. } = offered;
        if index >= all.len() {
            return;
        }
        // (`Core::version` would go wrong with one that is closed.)
        if !self.core.files().contains(&file) || self.core.version(file) != version {
            return self.complain("The text was changed meanwhile, so nothing was done");
        }
        let action = all.swap_remove(index);
        match self.help.servers.choose(file, &action) {
            Ok(ask) => {
                let (view, at) = (self.core.active(), self.cursor());
                self.help.waiting.push(Waiting { ask, view, file, at, wants: Wants::Action(Box::new(action)), why: None });
            }
            Err(why) => self.complain(why),
        }
    }

    fn carry_out_action(&mut self, action: &Action, changes: Vec<(PathBuf, Vec<Change>)>, command: Option<serde_json::Value>) {
        if changes.is_empty() && command.is_none() {
            return self.nothing(None, "The language server has nothing to change here");
        }
        if let Err(why) = self.change_all(changes) {
            return self.complain(why);
        }
        let Some(command) = command else { return };
        match self.help.servers.run_command(action, &command) {
            Ok(ask) => {
                let (view, file, at) = (self.core.active(), self.file(), self.cursor());
                self.help.waiting.push(Waiting { ask, view, file, at, wants: Wants::Command, why: None });
            }
            Err(why) => self.complain(why),
        }
    }

    /// Changes that a server asked for by itself, such as while it runs a command.
    fn change_for(&mut self, by: &Asker, changes: Vec<(PathBuf, Vec<Change>)>) {
        let made = self.change_all(changes);
        if let Err(why) = &made {
            self.complain(why.clone());
        }
        self.help.servers.changed(by, made);
    }

    /// The same as `apply_all`. That others than the active file were changed is said.
    fn change_all(&mut self, changes: Vec<(PathBuf, Vec<Change>)>) -> Result<(), String> {
        let own = self.path(self.file());
        let made = self.apply_all(changes).map_err(|why| format!("Nothing was changed: {why}"))?;
        match made.files.iter().filter(|path| Some(*path) != own.as_ref()).count() {
            0 => {}
            1 => self.say("One other file was changed, which isn't saved yet (:wa saves it)"),
            n => self.say(format!("{n} other files were changed, which aren't saved yet (:wa saves them)")),
        }
        made.wrong.map_or(Ok(()), Err)
    }

    fn rename(&mut self, name: &str, changes: Vec<(PathBuf, Vec<Change>)>) {
        let Made { places, files, wrong } = match self.apply_all(changes) {
            Ok(made) => made,
            Err(why) => return self.complain(format!("Nothing was renamed: {why}")),
        };
        let is_wrong = wrong.is_some();
        wrong.into_iter().for_each(|why| self.complain(why));
        if places == 0 && is_wrong {
            return;
        }
        if places == 0 {
            return self.nothing(None, "There is nothing to rename here");
        }
        let places = if places == 1 { "one place".into() } else { format!("{places} places") };
        self.say(match files.len() {
            1 => format!("Renamed to {name} in {places}"),
            count => format!("Renamed to {name} in {places} in {count} files, which aren't saved yet (:wa saves them)"),
        });
    }

    /// Make the changes to each file. Those that aren't open are opened; none is saved. If one
    /// can't be read, nothing is done.
    pub(super) fn apply_all(&mut self, changes: Vec<(PathBuf, Vec<Change>)>) -> Result<Made, String> {
        let mut files = Vec::new();
        for (path, changes) in changes {
            let read = match self.opened(&path) {
                Some(_) => None,
                None => match disk::read(&path) {
                    Ok(Some(read)) => Some(read),
                    Ok(None) => return Err(format!("{} isn't there", path.display())),
                    Err(why) => return Err(format!("{} can't be read: {why}", path.display())),
                },
            };
            files.push((path, read, changes));
        }
        let mut made = Made::default();
        for (path, read, changes) in files {
            let file = match read {
                Some((text, stamp)) => self.add(&path, &text, stamp),
                None => self.opened(&path),
            };
            let Some(file) = file else { continue };
            let count = changes.len();
            match self.try_change(file, changes) {
                Ok(()) if count == 0 => {}
                Ok(()) => {
                    made.places += count;
                    made.files.push(path);
                }
                Err(why) => made.wrong = Some(format!("{}: {why}", path.display())),
            }
        }
        Ok(made)
    }

    // What there is to show.

    pub(super) fn pop_up(&mut self, view: ViewId, at: Pos, about: About) {
        self.help.popup = Some(Popup { view, at, about });
    }

    /// Whether there was one.
    pub(super) fn close_popup(&mut self) -> bool {
        self.help.waiting.retain(|w| !matches!(w.wants, Wants::Hover(_)));
        self.help.popup.take().is_some()
    }

    /// `command` is something else than typing on, which ends what is shown at the cursor.
    pub(super) fn close_help(&mut self, command: &Command) {
        let goes_on = matches!(
            command,
            Command::Keys(_)
                | Command::Paste(_)
                | Command::Complete(_)
                | Command::PickerQuery { .. }
                | Command::ViewSize { .. }
                | Command::PathRenamed { .. }
                | Command::PathDeleted(_)
                | Command::Workspace(_)
                | Command::ListProblems(_)
                | Command::FollowSelection(_)
                | Command::FollowArrangement
                | Command::FollowTexts(_)
                | Command::Save(_)
                | Command::Servers(_)
                | Command::AskServer { .. }
                | Command::Configure { .. }
                | Command::LanguagesChanged
                | Command::CheckFiles
        );
        if !goes_on {
            self.close_popup();
            self.stop_helping();
        }
    }

    /// What the active file defines.
    fn show_names(&mut self) {
        let file = self.file();
        let Some(names) = self.help.names(file) else { return };
        let now = Some((file, names));
        if self.help.shown.names != now {
            let list = now.as_ref().expect("it was just made").1.clone().map(|_| self.help.outlines[&file].symbols.clone().into());
            self.help.shown.names = now;
            self.events.push(Event::Names(Names { file, list }));
        }
    }

    pub(super) fn show_help(&mut self) {
        self.show_names();
        let help = &mut self.help;
        if help.popup != help.shown.popup {
            help.shown.popup = help.popup.clone();
            self.events.push(Event::Popup(help.popup.clone()));
        }
        if help.signatures != help.shown.signatures {
            help.shown.signatures = help.signatures.clone();
            self.events.push(Event::Signatures(help.signatures.clone()));
        }
        let completion = help.menu.as_ref().and_then(Menu::event);
        if completion != help.shown.completion {
            help.shown.completion = completion.clone();
            self.events.push(Event::Completion(completion));
        }
    }

    // Problems and names.

    fn go_to_problem(&mut self, view: ViewId, file: FileId, at: Pos, back: bool) {
        let all = self.help.servers.diagnostics(file);
        // (After the last comes the first.)
        let next = if back { all.iter().rev().find(|d| d.start < at).or(all.last()) } else { all.iter().find(|d| d.start > at).or(all.first()) };
        let Some(start) = next.map(|d| d.start) else { return self.say("Nothing is wrong in this file") };
        self.jump(file, start);
        let at = self.cursor();
        // All that is wrong at that place.
        let here: Vec<Diagnostic> = all.into_iter().filter(|d| d.start == start).collect();
        self.pop_up(view, at, About::Diagnostics(here));
    }

    /// Go to a place in a file that is open.
    pub(super) fn jump(&mut self, file: FileId, at: Pos) {
        if let Some(path) = self.core.path(file).map(str::to_owned) {
            self.core.open(&path, "", None, Some(at));
        }
    }

    /// The texts of the files that aren't as on disk.
    pub(super) fn unsaved(&self) -> Vec<(PathBuf, String)> {
        let modified = self.core.files().into_iter().filter(|f| self.core.modified(*f));
        modified.filter_map(|f| Some((self.path(f)?, self.core.rope(f).to_string()))).collect()
    }

    pub(super) fn pick(&mut self, title: &str, items: Vec<PickerItem>, live: bool, selected: usize) {
        let unsaved = self.unsaved();
        self.events.push(Event::Pick(Picker { title: title.into(), items, live, selected, unsaved }));
    }

    fn pick_problem(&mut self, file: FileId, at: Pos) {
        let own = self.path(file);
        let mut items = Vec::new();
        let mut all = self.help.servers.all_diagnostics();
        // This file first, and there the next one from here on.
        all.sort_by_key(|(path, _)| Some(path) != own.as_ref());
        let next = all.first().filter(|(path, _)| Some(path) == own.as_ref()).and_then(|(_, found)| found.iter().position(|d| d.is.end >= at));
        for (path, found) in all {
            items.extend(found.into_iter().map(|d| d.is).filter(|d| d.severity <= Severity::Warning || Some(&path) == own.as_ref()).map(|d| PickerItem { path: path.clone(), pos: d.start, what: Listed::Diagnostic(d) }));
        }
        if items.is_empty() {
            return self.nothing(None, "Nothing is wrong");
        }
        self.pick("Problems", items, false, next.unwrap_or(0));
    }

    fn pick_symbol(&mut self, file: FileId, at: Pos, symbols: Vec<Symbol>) {
        let Some(path) = self.path(file) else { return };
        // The innermost that the cursor is in.
        let selected = symbols.iter().rposition(|s| s.start <= at && at <= s.end).unwrap_or(0);
        let items = symbols.into_iter().map(|s| PickerItem { path: path.clone(), pos: s.at, what: Listed::Symbol { name: s.name, kind: s.kind, depth: s.depth, of: s.detail } }).collect();
        self.pick("Symbols", items, false, selected);
    }
}

/// The order in which actions are offered.
fn rank(kind: &str) -> usize {
    ["quickfix", "refactor", "", "source"].iter().position(|k| kind.split('.').next() == Some(k)).unwrap_or(2)
}

/// What a kind of action is called.
fn called(kind: &str) -> &'static str {
    let mut parts = kind.split('.');
    match (parts.next(), parts.next()) {
        (Some("quickfix"), _) => "Quick Fix",
        (Some("refactor"), Some("extract")) => "Extract",
        (Some("refactor"), Some("inline")) => "Inline",
        (Some("refactor"), Some("rewrite")) => "Rewrite",
        (Some("refactor"), Some("move")) => "Move",
        (Some("refactor"), _) => "Refactor",
        (Some("source"), _) => "Source",
        _ => "",
    }
}
