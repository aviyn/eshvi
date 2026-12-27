//! What the language servers are asked by a key or command, and what is done with the answers.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ed_core::Ask;
use ed_lsp::{Answer, Change, Config, Location, News, Question, Servers, Symbol};
use ed_proto::{About, Command, Completion, Diagnostic, Edit, Event, FileId, Listed, Picker, PickerItem, Popup, Pos, Problems, Progress, Server, Severity, Signatures, ViewId};

use super::State;
use crate::completion::Menu;
use crate::disk;

/// The names in a file are asked for this long after its last change.
const QUIET: Duration = Duration::from_millis(400);
/// What a server must have to be asked for them.
const NAMES: &str = "documentSymbolProvider";

/// By file.
type AllProblems = Vec<(PathBuf, Vec<Diagnostic>)>;

/// The language servers, what they were asked, and what of theirs is shown.
pub struct Help {
    pub servers: Servers,
    /// As `init.lua` has them.
    list: Vec<Server>,
    waiting: Vec<Waiting>,
    pub menu: Option<Menu>,
    pub signatures: Option<Signatures>,
    popup: Option<Popup>,
    outlines: HashMap<FileId, Outline>,
    /// The file that a picker for the project's names was opened from.
    picking: Option<FileId>,
    /// The GUI shows a list of all problems: what it was told last, if it was told yet.
    listed: Option<Option<AllProblems>>,
    shown: Shown,
}

/// What the GUI has.
#[derive(Default)]
struct Shown {
    popup: Option<Popup>,
    signatures: Option<Signatures>,
    completion: Option<Completion>,
    problems: Vec<Problems>,
    progress: Vec<Progress>,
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
            picking: None,
            listed: None,
            shown: Shown::default(),
        }
    }

    pub fn edited(&mut self, file: FileId, version: u64, edits: &[Edit]) {
        self.servers.edited(file, version, edits);
        let outline = self.outlines.entry(file).or_default();
        outline.changed = Some(Instant::now());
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
        self.waiting.retain(|w| w.file != file);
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

    fn is_waiting(&self, for_what: impl Fn(&Waiting) -> bool) -> bool {
        self.waiting.iter().any(for_what)
    }

    /// The names of `file` are to be asked for, and from when on.
    fn names_due(&self, file: FileId, version: u64) -> Option<Instant> {
        let outline = self.outlines.get(&file);
        let able = self.servers.able(file, NAMES);
        let old = outline.is_none_or(|o| o.version != Some(version) || o.of != able);
        let asked = self.is_waiting(|w| w.file == file && matches!(w.wants, Wants::Symbols { .. }));
        (old && !asked && !able.is_empty()).then(|| outline.and_then(|o| o.changed).map_or_else(Instant::now, |t| t + QUIET))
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
                if matches!(wants, Wants::Signatures | Wants::Completion | Wants::Symbols { .. } | Wants::ProjectSymbols { .. }) {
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
            Ask::Rename(name) => (Question::Rename(at, name.clone()), Wants::Rename(name)),
            Ask::Format => {
                let indent = self.core.indent_of(file);
                let columns = if indent.shiftwidth == 0 { indent.tabstop } else { indent.shiftwidth };
                (Question::Format { columns, spaces: indent.expandtab }, Wants::Format)
            }
            Ask::Diagnostic => {
                let found = self.help.servers.diagnostics_on(file, at.line..at.line + 1);
                return if found.is_empty() { self.say("Nothing is wrong in this line") } else { self.pop_up(view, at, About::Diagnostics(found)) };
            }
            Ask::NextDiagnostic | Ask::PreviousDiagnostic => return self.go_to_problem(view, file, at, what == Ask::PreviousDiagnostic),
            Ask::Problems => return self.pick_problem(file, at),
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

    /// Something else is typed in the picker for the project's names.
    pub(super) fn look_for_symbols(&mut self, id: u64, text: String) {
        let Some(file) = self.help.picking else { return };
        let wants = Wants::ProjectSymbols { id, found: Vec::new() };
        if self.question(&Question::ProjectSymbols(text), wants, self.core.active(), file, Pos::default(), true).is_none() {
            self.events.push(Event::PickerItems { id, items: Vec::new() });
        }
    }

    // What they say.

    /// When to do something without a command: ask for names, or show words.
    pub(super) fn next_help(&self) -> Option<Instant> {
        let names = self.visible().into_iter().filter_map(|f| self.help.names_due(f, self.core.version(f)));
        names.chain(self.help.servers.next()).chain(self.help.menu.as_ref().and_then(Menu::next)).min()
    }

    /// The files that splits show, each once.
    fn visible(&self) -> Vec<FileId> {
        let mut files: Vec<FileId> = self.core.areas().into_iter().filter_map(|(view, _)| self.core.file_of(view)).collect();
        files.sort();
        files.dedup();
        files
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
                News::Progress => {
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
                let of = self.help.servers.able(file, NAMES);
                let outline = self.help.outlines.entry(file).or_default();
                (outline.version, outline.of) = (Some(version), of);
                self.question(&Question::Symbols, Wants::Symbols { pick: false, found: None }, self.core.active(), file, Pos::default(), true);
            }
        }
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
            (Wants::Rename(_), Answer::Renamed(_)) | (Wants::Format, Answer::Formatted(_)) if stale => {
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
                let outline = self.help.outlines.entry(file).or_default();
                // (Without an answer, what was known before is still better.)
                if let Some(found) = &found {
                    outline.symbols = found.clone();
                }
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
        if changes.is_empty() {
            return;
        }
        if let Err(why) = self.core.apply(file, changes) {
            self.complain(why);
        }
        self.carry_out();
    }

    /// The changes to each file. Those that aren't open are opened; none is saved.
    fn rename(&mut self, name: &str, changes: Vec<(PathBuf, Vec<Change>)>) {
        let mut files = Vec::new();
        for (path, changes) in changes {
            let read = match self.opened(&path) {
                Some(_) => None,
                None => match disk::read(&path) {
                    Ok(Some(read)) => Some(read),
                    Ok(None) => return self.complain(format!("Nothing was renamed: {} isn't there", path.display())),
                    Err(why) => return self.complain(format!("Nothing was renamed: {} can't be read: {why}", path.display())),
                },
            };
            files.push((path, read, changes));
        }
        let places: usize = files.iter().map(|(_, _, changes)| changes.len()).sum();
        let count = files.len();
        for (path, read, changes) in files {
            let file = match read {
                Some((text, stamp)) => self.add(&path, &text, stamp),
                None => self.opened(&path),
            };
            if let Some(file) = file {
                self.change(file, changes);
            }
        }
        if places == 0 {
            return self.nothing(None, "There is nothing to rename here");
        }
        let places = if places == 1 { "one place".into() } else { format!("{places} places") };
        self.say(match count {
            1 => format!("Renamed to {name} in {places}"),
            _ => format!("Renamed to {name} in {places} in {count} files, which aren't saved yet (:wa saves them)"),
        });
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
                | Command::Servers(_)
                | Command::Configure { .. }
                | Command::LanguagesChanged
                | Command::CheckFiles
        );
        if !goes_on {
            self.close_popup();
            self.stop_helping();
        }
    }

    pub(super) fn show_help(&mut self) {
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

    pub(super) fn pick(&mut self, title: &str, items: Vec<PickerItem>, live: bool, selected: usize) {
        let modified = self.core.files().into_iter().filter(|f| self.core.modified(*f));
        let unsaved = modified.filter_map(|f| Some((self.path(f)?, self.core.rope(f).to_string()))).collect();
        self.events.push(Event::Pick(Picker { title: title.into(), items, live, selected, unsaved }));
    }

    fn pick_problem(&mut self, file: FileId, at: Pos) {
        let own = self.path(file);
        let mut items = Vec::new();
        let mut all = self.help.servers.all_diagnostics();
        // This file first, and there the next one from here on.
        all.sort_by_key(|(path, _)| Some(path) != own.as_ref());
        let next = all.first().filter(|(path, _)| Some(path) == own.as_ref()).and_then(|(_, found)| found.iter().position(|d| d.end >= at));
        for (path, found) in all {
            items.extend(found.into_iter().filter(|d| d.severity <= Severity::Warning || Some(&path) == own.as_ref()).map(|d| PickerItem { path: path.clone(), pos: d.start, what: Listed::Diagnostic(d) }));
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
