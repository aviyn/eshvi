//! The engine's thread: one command after the other, and what is to be done when none comes.
//! `engine/servers.rs` has what language servers are asked and answer, and `engine/typing.rs`
//! what they say while something is typed.

mod following;
mod found;
mod lists;
mod replace;
pub mod servers;
mod typing;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_core::{Ask, Core, Indent, Macro, OnChange, Options, Out};
use ed_proto::{keys, Arrangement, Command, CommandLine, Cursor, Do, Event, FileId, Frame, Grep, Jump, Key, Listed, Mode, OpenFile, Pane, Panel, PickerItem, Pos, Selected, Side, Tab, Unsaved};

use ed_syntax::Languages;

use crate::changes::Changes;
use crate::colors::{Colors, LARGEST};
use crate::disk::{self, Now, Stamp};
use crate::files::{self, Did};
use crate::frame;
use crate::keymaps::Keymaps;
use crate::memory::Memory;
use crate::recovery::{Found, Store};
use crate::scripts::{Ended, Lua};
use crate::snippets::{self, Snippets};
use crate::{Busy, In, Start};
pub use found::Made;
use servers::Help;

/// Unsaved text is copied this long after the last change...
const QUIET: Duration = Duration::from_secs(2);
/// ...but while changes go on, this long after the first that isn't in a copy.
const STEADY: Duration = Duration::from_secs(30);
/// How often it is looked whether files were changed on disk.
const LOOK: Duration = Duration::from_secs(2);
/// The text of a file is said this often at most.
const TEXTS: Duration = Duration::from_millis(120);
/// How long keys that could become others wait for the next.
const KEYS: Duration = Duration::from_secs(1);
/// After an error in Eshvi itself it waits this long, so that it doesn't do the same over and
/// over...
const PAUSE: Duration = Duration::from_secs(1);
/// ...and it says so again only if it went well for this long.
const WELL: Duration = Duration::from_secs(10);

/// What the engine knows of an open file, beside the core.
#[derive(Default)]
struct OnDisk {
    /// As it was read or written last; `None`: there was no such file.
    stamp: Option<Stamp>,
    /// It isn't there any more; that was said.
    gone: bool,
    /// What it was found changed to, while there are changes here too; that was said.
    other: Option<Stamp>,
    /// The first and the last change that isn't in a recovery copy.
    changed: Option<(Instant, Instant)>,
    /// What to restore or discard, once the user says.
    found: Option<Found>,
}

/// What an open file's name says of it.
struct Kind {
    /// Of what this is.
    path: Option<String>,
    generation: u64,
    language: Option<Arc<str>>,
    indent: Option<ed_syntax::Indent>,
}

/// Whether the GUI sends this without the user, and it isn't about the text.
fn comes_by_itself(command: &Command) -> bool {
    matches!(
        command,
        Command::ViewSize { .. }
            | Command::CheckFiles
            | Command::PathRenamed { .. }
            | Command::PathDeleted(_)
            | Command::ListProblems(_)
            | Command::FollowSelection(_)
            | Command::FollowArrangement
            | Command::FollowTexts(_)
            | Command::AskServer { .. }
            | Command::LanguagesChanged
    )
}

struct State {
    core: Core,
    languages: Arc<Languages>,
    kinds: HashMap<FileId, Kind>,
    colors: Colors,
    changes: Changes,
    help: Help,
    folders: Vec<PathBuf>,
    keymaps: Keymaps,
    /// When keys that wait for more are given up.
    keys_until: Option<Instant>,
    following: following::Following,
    /// Macros and plugins.
    lua: Rc<Lua>,
    snippets: Snippets,
    store: Rc<RefCell<Store>>,
    memory: Memory,
    disk: HashMap<FileId, OnDisk>,
    look_at: Instant,
    events: Vec<Event>,
    /// What the GUI has.
    frame: Option<Frame>,
    tabs: Vec<Tab>,
    line: Option<CommandLine>,
    /// The selection that the GUI was told of, if it wants to know: the file and its version, and
    /// the cursor.
    selected: Option<Option<(FileId, u64, Cursor)>>,
    /// The same of what is open and how the window is divided.
    arranged: Option<Arrangement>,
    /// The files whose texts it wants, with the version that it was told, and when.
    texts: HashMap<FileId, Option<(u64, Instant)>>,
    offered: lists::Offered,
    found: found::Places,
    /// For what ends later.
    itself: Sender<In>,
    /// When something went wrong in Eshvi itself.
    failed: Option<Instant>,
    /// How often the GUI was told of something that takes the keyboard, and hasn't heard it yet.
    away: usize,
    ended: bool,
}

pub fn run(start: Start, itself: Sender<In>, inbox: Receiver<In>, outbox: Sender<Vec<Event>>, busy: &Busy) {
    let mut core = Core::with(Options::default(), start.clipboard, start.layout);
    let store = Rc::new(RefCell::new(Store::new(start.recovery)));
    let programs = itself.clone();
    let ended = move || -> Box<dyn FnOnce(Ended) + Send> {
        let programs = programs.clone();
        Box::new(move |ended| drop(programs.send(In::Program(ended))))
    };
    let lua = Rc::new(Lua::new(start.shipped, start.plugins, start.macros, store.clone(), Rc::new(ended)));
    core.set_scripts(lua.clone());
    let (waker, changed, own) = (itself.clone(), itself.clone(), itself.clone());
    let mut state = State {
        core,
        languages: start.languages.clone(),
        kinds: HashMap::new(),
        colors: Colors::new(start.languages, move || drop(itself.send(In::Colors))),
        changes: Changes::new(move || drop(changed.send(In::Changes))),
        help: Help::new(start.logs, move || drop(waker.send(In::Servers))),
        folders: vec![start.folder],
        keymaps: Keymaps::default(),
        keys_until: None,
        following: Default::default(),
        lua,
        snippets: Snippets::new(start.snippets),
        store,
        memory: Memory::new(start.files),
        disk: HashMap::new(),
        look_at: Instant::now() + LOOK,
        events: Vec::new(),
        frame: None,
        tabs: Vec::new(),
        line: None,
        selected: None,
        arranged: None,
        texts: HashMap::new(),
        offered: lists::Offered::default(),
        found: Default::default(),
        itself: own,
        failed: None,
        away: 0,
        ended: false,
    };
    state.guarded(State::say_what_was_left);
    if caught(|| state.work(&inbox, &outbox, &start.wake, busy)).is_none() {
        state.leave();
    }
    // (The window sees then that nobody is here any more.)
    drop(outbox);
    caught(|| (start.wake)());
}

/// What `f` returns; `None` if it panicked.
fn caught<T>(f: impl FnOnce() -> T) -> Option<T> {
    guard::caught(f).inspect_err(|why| log::error!("the engine failed: {}", why.replace('\n', " at "))).ok()
}

impl State {
    fn work(&mut self, inbox: &Receiver<In>, outbox: &Sender<Vec<Event>>, wake: &dyn Fn(), busy: &Busy) {
        loop {
            busy.begin();
            self.caught(State::show);
            if !self.events.is_empty() {
                self.away += usize::from(self.keyboard_goes());
                if outbox.send(std::mem::take(&mut self.events)).is_err() {
                    break;
                }
                wake();
            }
            if self.ended {
                return;
            }
            let next = self.caught(|s| s.next()).unwrap_or_else(Instant::now);
            // (What there is to do then can be what went wrong.)
            let next = self.failed.map_or(next, |t| next.max(t + PAUSE));
            busy.end();
            let came = inbox.recv_timeout(next.saturating_duration_since(Instant::now()));
            busy.begin();
            match came {
                Ok(first) => {
                    // (Keys can come faster than frames are of use.)
                    for next in std::iter::once(first).chain(inbox.try_iter()) {
                        match next {
                            In::Command(command) => self.guarded(|s| s.command(command)),
                            In::Heard(times) => self.away = self.away.saturating_sub(times),
                            In::Program(ended) => self.guarded(|s| s.lua.clone().ended(&mut s.core, ended)),
                            In::Building => self.guarded(State::build_says),
                            In::Made(made) => self.guarded(|s| s.made(made)),
                            In::Colors | In::Servers | In::Changes => {}
                            // The window is gone, and nobody said what to do with what isn't saved.
                            In::Gone => return self.leave(),
                        }
                        if self.ended {
                            break;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.guarded(State::tick);
        }
        self.leave();
    }

    /// Do something, and what follows from it.
    fn guarded(&mut self, f: impl FnOnce(&mut State)) {
        self.caught(|s| {
            s.begin();
            f(s);
            s.carry_out();
            s.find_kinds();
        });
    }

    /// An error in Eshvi itself must not take the text along.
    fn caught<T>(&mut self, f: impl FnOnce(&mut State) -> T) -> Option<T> {
        let done = caught(|| f(self));
        if done.is_none() {
            caught(|| self.core.take());
            if self.failed.replace(Instant::now()).is_none_or(|t| t.elapsed() > WELL) {
                self.complain("Something went wrong in Eshvi itself. Save your files and start it again.");
            }
            self.copy_all();
        }
        done
    }

    /// Before something is typed or done: what macros and plugins have to know.
    fn begin(&mut self) {
        let stamps = self.disk.iter().filter_map(|(file, d)| Some((*file, d.stamp?))).collect();
        self.lua.begin(&self.folders[0], stamps);
    }

    /// When to do something without a command.
    fn next(&self) -> Instant {
        let copies = self.disk.values().filter_map(|d| d.changed).map(|(first, last)| (last + QUIET).min(first + STEADY));
        let texts = self.texts.iter().filter_map(|(file, told)| told.filter(|(version, _)| *version != self.core.version(*file)).map(|(_, at)| at + TEXTS));
        copies.chain(texts).chain(self.keys_until).chain(self.following.at).chain(self.next_help()).chain([self.look_at]).min().expect("one at least")
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if self.keys_until.is_some_and(|t| t <= now) {
            self.keys_until = None;
            let keys = self.keymaps.give_up(self.core.mode());
            keys.into_iter().for_each(|k| self.type_key(k));
            if self.core.holds_text() {
                self.core.give_up_keys();
            }
            self.follow_keys();
        }
        if self.following.at.is_some_and(|t| t <= now) {
            self.following.at = None;
            self.following.shows = true;
        }
        self.hear_servers();
        let due = |d: &OnDisk| d.changed.is_some_and(|(first, last)| (last + QUIET).min(first + STEADY) <= now);
        let files: Vec<FileId> = self.disk.iter().filter(|(_, d)| due(d)).map(|(f, _)| *f).collect();
        files.into_iter().for_each(|f| self.copy(f));
        if self.look_at <= now {
            self.check_files();
        }
    }

    // Showing.

    /// Tell the GUI what is different now.
    fn show(&mut self) {
        let tabs = self.all_tabs();
        if tabs != self.tabs {
            self.tabs = tabs.clone();
            self.events.push(Event::Tabs(tabs));
        }
        let line = frame::command_line(&self.core);
        if line != self.line {
            self.line = line.clone();
            self.events.push(Event::CommandLine(line));
        }
        self.show_help();
        self.show_found();
        self.say_following();
        self.colors.look(&mut self.core);
        for staged in self.changes.look(&self.core) {
            match staged {
                Ok(path) => self.events.push(Event::Staged(path)),
                Err(why) => self.message(true, why),
            }
        }
        let frame = frame::frame(&self.core, &self.colors, &self.changes, &self.help);
        if self.frame.as_ref() != Some(&frame) {
            self.frame = Some(frame.clone());
            self.events.push(Event::Frame(frame));
        }
        self.say_selected();
        self.say_texts();
        if self.arranged.is_some() {
            let now = self.core.arrangement();
            if self.arranged.as_ref() != Some(&now) {
                self.arranged = Some(now.clone());
                self.events.push(Event::Arranged(now));
            }
        }
    }

    fn say_texts(&mut self) {
        for (file, told) in &mut self.texts {
            let version = self.core.version(*file);
            if told.is_none_or(|(old, at)| old != version && at.elapsed() >= TEXTS) {
                *told = Some((version, Instant::now()));
                self.events.push(Event::Text { file: *file, text: self.core.rope(*file).to_string() });
            }
        }
    }

    /// What is selected, if the GUI wants to know and it is another thing.
    fn say_selected(&mut self) {
        let Some(said) = &self.selected else { return };
        let file = self.file();
        let Some(cursor) = self.core.cursors(self.core.active()).first().copied() else { return };
        let now = Some((file, self.core.version(file), cursor));
        if *said == now {
            return;
        }
        self.selected = Some(now);
        let Some(path) = self.path(file) else { return };
        let text = self.core.rope(file);
        let utf16 = |pos: Pos| {
            let start = text.line_to_byte(pos.line as usize);
            let units = |byte| text.char_to_utf16_cu(text.byte_to_char(byte));
            (pos.line, (units(start + pos.byte as usize) - units(start)) as u32)
        };
        let (mut start, mut end) = (cursor.pos, cursor.pos);
        let selected = cursor.selection.map(|_| {
            let mut lines = Vec::new();
            for (line, bytes) in self.core.selected_on(0..text.len_lines()) {
                // (Without its line break.)
                let of = self.core.text_of_line(file, line);
                let (from, to) = (bytes.start.min(of.len()), bytes.end.min(of.len()));
                if lines.is_empty() {
                    start = Pos::new(line as u32, from as u32);
                }
                end = Pos::new(line as u32, to as u32);
                lines.push(of[from..to].to_owned());
            }
            lines.join("\n")
        });
        self.events.push(Event::Selected(Selected { path, start: utf16(start), end: utf16(end), text: selected }));
    }

    /// The language of each file, and what that says of it, where it can be another one now.
    fn find_kinds(&mut self) {
        let generation = self.languages.generation();
        for file in self.core.files() {
            let path = self.core.path(file);
            let old = self.kinds.get(&file);
            if old.is_some_and(|k| k.generation == generation && k.path.as_deref() == path) {
                continue;
            }
            let path = path.map(str::to_owned);
            let text = self.core.rope(file);
            let text_len = text.len_bytes();
            let first_line: String = text.line(0).chars().take(200).collect();
            let language = path.as_deref().and_then(|p| self.languages.of_file(p, &first_line));
            let indent = language.as_deref().and_then(|l| self.languages.indent(l));
            if indent != old.and_then(|k| k.indent) {
                let all = self.core.options().indent;
                self.core.set_indent(file, match indent {
                    None => all,
                    Some(ed_syntax::Indent::Spaces(n)) => Indent { tabstop: n.max(1), shiftwidth: n.max(1), expandtab: true },
                    Some(ed_syntax::Indent::Tab) => Indent { shiftwidth: 0, expandtab: false, ..all },
                });
            }
            let new = old.is_none_or(|k| k.language.as_deref() != language.as_deref());
            if new && language.is_some() && text.len_bytes() > LARGEST {
                let name = path.as_deref().unwrap_or_default().to_owned();
                self.say(format!("{name} has no colors: it is larger than {} MB", LARGEST >> 20));
            }
            match (&path, &language) {
                (Some(path), Some(language)) if text.len_bytes() <= LARGEST => {
                    self.help.servers.open(file, Path::new(path), language, &self.folders[0], self.core.version(file), text);
                }
                _ => self.help.servers.close(file),
            }
            self.help.set_language(file, language.as_deref().filter(|_| text_len <= LARGEST));
            self.kinds.insert(file, Kind { path, generation, language: language.as_deref().map(Arc::from), indent });
            let comment = language.as_deref().and_then(|l| self.languages.comment(l));
            self.lua.set_language(file, language.as_deref().map(|l| (l.to_owned(), comment)));
            if new {
                self.core.set_folds(file, None);
            }
            self.colors.set_language(file, language);
        }
    }

    fn all_tabs(&self) -> Vec<Tab> {
        let language = |file| self.kinds.get(&file).and_then(|k| k.language.clone());
        self.core.files().into_iter().map(|file| Tab { file, path: self.path(file), modified: self.core.modified(file), language: language(file) }).collect()
    }

    fn message(&mut self, error: bool, text: impl Into<String>) {
        // (Paths are easier to read from the window's folder.)
        let text = match self.folders.first() {
            Some(folder) if folder.parent().is_some() => text.into().replace(&format!("{}/", folder.display()), ""),
            _ => text.into(),
        };
        self.events.push(Event::Message { error, text });
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message(false, text);
    }

    fn complain(&mut self, text: impl Into<String>) {
        self.message(true, text);
    }

    // Commands.

    fn command(&mut self, command: Command) {
        // Whatever isn't a key comes after the keys that still wait.
        let ends = !comes_by_itself(&command) && !matches!(command, Command::Keys(_) | Command::Do(Do::NextKeys));
        self.following.start &= !ends;
        if self.keymaps.is_waiting() && ends {
            if self.following.shows {
                self.keymaps.forget();
            }
            let keys = self.keymaps.give_up(self.core.mode());
            keys.into_iter().for_each(|k| self.type_key(k));
        }
        self.close_help(&command);
        match command {
            Command::Keys(notation) => self.keys(&notation),
            Command::Paste(text) => self.type_key(Key::Text(text)),
            Command::Do(what) => self.act(what),
            Command::Pointer { view, pos, press } => self.core.pointer(view, pos, press),
            Command::Scroll { view, lines, columns } => self.core.scroll(view, lines, columns),
            Command::ToggleFold { view, line } => self.core.toggle_fold(view, line as usize),
            Command::ScrollTo { view, line } => self.core.scroll_to(view, line as usize),
            Command::ViewSize { view, rows, columns } => self.core.resize(view, rows, columns),
            Command::Open { path, at, beside } => {
                let split = beside.and_then(|(view, side)| {
                    self.core.focus(view);
                    // (A window with nothing in it yet needs no split.)
                    (!self.is_blank()).then_some(side)
                });
                self.open(&path, split, at);
            }
            Command::SaveAs(path) => self.save_as(&path),
            Command::Save(file) if self.core.files().contains(&file) => self.core.save(file, None, false),
            Command::Save(_) => {}
            Command::SelectTab(file) => self.core.select(file),
            Command::ShowFile { file, view, beside } => self.core.show_in(file, view, beside),
            Command::CloseTab { file, unsaved } => {
                if self.may_close(vec![file], Some(file), unsaved) {
                    self.core.close_file(file);
                }
            }
            Command::FocusView(view) => self.core.focus(view),
            Command::CloseView(view) => self.core.close_view(view),
            Command::ResizeSplit { divider, at } => self.core.move_divider(divider, Some(at)),
            Command::BalanceSplits(Some(divider)) => self.core.move_divider(divider, None),
            Command::BalanceSplits(None) => self.core.balance(),
            Command::MoveSplit { view, target, to } => self.core.move_view(view, target, to),
            Command::PathRenamed { from, to } => self.renamed(&from, &to),
            Command::PathDeleted(_) | Command::CheckFiles => self.check_files(),
            Command::ListProblems(wanted) => self.want_problems(wanted),
            // (The empty one is what nothing was said of yet.)
            Command::FollowArrangement => self.arranged = Some(Arrangement::default()),
            Command::Arrange(kept) => self.arrange(&kept),
            Command::FollowSelection(wanted) => self.selected = wanted.then_some(None),
            Command::FollowTexts(files) => {
                self.texts.retain(|file, _| files.contains(file));
                for file in files {
                    self.texts.entry(file).or_default();
                }
            }
            Command::Recover { file, restore } => self.recover(file, restore),
            Command::Workspace(folders) if folders.is_empty() => {}
            Command::Workspace(folders) => self.folders = folders,
            // (The servers' languages can have other names now.)
            Command::LanguagesChanged => self.set_servers(None),
            Command::Servers(servers) => self.set_servers(Some(servers)),
            Command::Plugins { disabled, programs, init } => {
                let time = Duration::from_millis(self.core.options().plugintimeout.into());
                let (bound, wrong) = self.lua.load(&disabled, programs, init.as_ref(), time);
                self.core.bind(bound);
                wrong.into_iter().for_each(|w| self.complain(w));
            }
            Command::SaveMacro { from, to } => self.save_macro(from, &to),
            Command::Complete(item) => self.complete(item),
            Command::Found { title, places } => {
                self.set_found(title, places);
                self.events.push(Event::Panel(Panel::Found(Pane::Show)));
                self.go_to_found(Jump::First);
            }
            Command::GoToFound(jump) => self.go_to_found(jump),
            Command::PlanReplace { old, new, files } => self.plan_replace(old, new, files),
            Command::Replace(swaps) => self.replace(swaps),
            Command::AskServer { id, server, method, params, cursor } => self.ask_server(id, &server, &method, params, cursor),
            Command::PickerQuery { id, text } => self.look_for_symbols(id, text),
            Command::RunAction { id, index } => self.run_action(id, index),
            Command::Choose { id, index } => self.choose(id, index),
            Command::Configure { set, keymaps } => {
                let indent = self.core.options().indent;
                for arg in set {
                    if let Err(error) = self.core.configure(&arg) {
                        self.complain(error);
                    }
                }
                // (That was for every file, but a language has its own.)
                if self.core.options().indent != indent {
                    self.kinds.values_mut().for_each(|k| (k.generation, k.indent) = (u64::MAX, None));
                }
                self.keymaps.set(keymaps);
            }
            Command::Quit(unsaved) => {
                if self.may_close(self.core.files(), None, unsaved) {
                    self.end();
                }
            }
        }
    }

    /// Whether something was asked for that takes the keyboard from the text.
    fn keyboard_goes(&self) -> bool {
        self.events.iter().any(Event::takes_keyboard)
    }

    /// Keys that were typed. Those after one that opens something else are for that.
    fn keys(&mut self, notation: &str) {
        let mut keys = keys(notation).into_iter();
        while self.away == 0 && !self.keyboard_goes() {
            let Some(key) = keys.next() else { return };
            self.key(key);
            if keys.len() > 0 {
                self.carry_out();
            }
        }
        let ahead = ed_proto::notation(keys.as_slice());
        if !ahead.is_empty() {
            self.events.push(Event::TypedAhead(ahead));
        }
    }

    fn key(&mut self, key: Key) {
        if self.close_popup() && key == Key::Esc && self.core.mode() == Mode::Normal && !self.core.is_pending() {
            return;
        }
        let start = std::mem::take(&mut self.following.start);
        if !self.is_no_next_key(&key) && !(start && key == Key::Esc) {
            let mode = self.core.mode();
            let free = !self.core.is_pending();
            let keys = self.keymaps.key(key, mode, free);
            keys.into_iter().for_each(|k| self.type_key(k));
        }
        self.follow_keys();
        let waits = (self.keymaps.is_waiting() && !self.keys_can_wait()) || self.core.holds_text();
        self.keys_until = waits.then(|| Instant::now() + KEYS);
    }

    // Macros.

    fn macros(&mut self, what: Macro) {
        match what {
            Macro::Save { from, to, force } => {
                if !force && self.lua.path(&to).is_some_and(|p| p.symlink_metadata().is_ok()) {
                    return self.events.push(Event::MacroExists { from, to });
                }
                self.save_macro(from, &to);
            }
            Macro::Edit(name) => match self.lua.path(&name) {
                Some(path) => self.open(&path, None, None),
                None => self.complain(format!("There is no macro {name}")),
            },
            Macro::List => {
                let item = |(name, path, steps): (String, PathBuf, String)| PickerItem { path, pos: Pos::default(), what: Listed::Symbol { name, kind: "Macro", depth: 0, of: steps } };
                let items: Vec<PickerItem> = self.lua.all().into_iter().map(item).collect();
                if items.is_empty() {
                    return self.say("There are no macros yet: qa records one, and q ends it");
                }
                self.pick("Macros", items, false, 0);
            }
        }
    }

    /// The user's snippets for the language of the active file, with an example if there are none.
    fn open_snippets(&mut self) {
        let language = self.kinds.get(&self.file()).and_then(|k| k.language.clone());
        let path = self.snippets.file(language.as_deref());
        if let Err(e) = std::fs::create_dir_all(&self.snippets.folder) {
            return self.complain(format!("There is no folder for snippets: {}", disk::why(&e)));
        }
        self.open(&path, None, None);
        let file = self.file();
        let is_new = !path.exists() && self.core.path(file).is_some_and(|p| Path::new(p) == path);
        if is_new && self.core.contents(file).trim().is_empty() {
            self.change(file, vec![(Pos::default()..Pos::default(), snippets::EXAMPLE.trim_end().to_owned())]);
        }
    }

    fn save_macro(&mut self, from: char, to: &str) {
        match self.lua.save(from, to) {
            Ok(()) => self.say(format!("The macro {from} is :{to} now")),
            Err(why) => self.complain(why),
        }
    }

    fn act(&mut self, what: Do) {
        let view = self.core.active();
        let mode = self.core.mode();
        let selecting = matches!(mode, Mode::Visual | Mode::VisualLine | Mode::VisualBlock);
        let file = self.file();
        match what {
            Do::New => drop(self.core.new_file()),
            Do::Save => self.core.save(file, None, false),
            Do::SaveAll => {
                let unsaved: Vec<FileId> = self.core.files().into_iter().filter(|f| self.core.modified(*f)).collect();
                unsaved.into_iter().for_each(|f| self.core.save(f, None, false));
            }
            Do::Undo | Do::Redo => {
                self.back_to_normal();
                self.core.keys(if what == Do::Undo { "u" } else { "<C-r>" });
            }
            // (`gv` is for one selection.)
            Do::Copy if selecting && self.core.cursors(view).len() > 1 => self.core.keys("\"+y"),
            Do::Copy if selecting => self.core.keys("\"+ygv"),
            Do::Cut if selecting => self.core.keys("\"+d"),
            Do::Copy | Do::Cut => {}
            Do::SelectAll => {
                self.back_to_normal();
                self.core.keys("ggVG");
            }
            Do::Find | Do::FindNext | Do::FindPrevious => {
                self.back_to_normal();
                self.core.keys(match what {
                    Do::Find => "/",
                    Do::FindNext => "n",
                    _ => "N",
                });
            }
            Do::AddMatch => {
                if !selecting {
                    self.back_to_command();
                }
                self.core.keys("<C-n>");
            }
            Do::CursorAbove => self.core.keys("<C-Up>"),
            Do::CursorBelow => self.core.keys("<C-Down>"),
            Do::NextTab | Do::PreviousTab => {
                self.back_to_normal();
                self.core.keys(if what == Do::NextTab { "gt" } else { "gT" });
            }
            Do::SplitRight => self.core.split_view(view, Side::Right),
            Do::SplitDown => self.core.split_view(view, Side::Down),
            Do::Fold | Do::Unfold | Do::FoldAll | Do::UnfoldAll => {
                self.back_to_normal();
                self.core.keys(match what {
                    Do::Fold => "zc",
                    Do::Unfold => "zo",
                    Do::FoldAll => "zM",
                    _ => "zR",
                });
            }
            Do::Definition => self.asked(Ask::Definition, view, file, self.cursor()),
            Do::TypeDefinition => self.asked(Ask::TypeDefinition, view, file, self.cursor()),
            Do::Declaration => self.asked(Ask::Declaration, view, file, self.cursor()),
            Do::References => self.asked(Ask::References, view, file, self.cursor()),
            Do::Actions => {
                if !selecting {
                    self.back_to_normal();
                }
                self.core.keys("g.");
            }
            Do::NextKeys => self.toggle_next_keys(),
            Do::Hints => {
                self.back_to_command();
                self.core.keys(":set inlayhints!<CR>");
            }
            Do::NextProblem => self.asked(Ask::NextDiagnostic, view, file, self.cursor()),
            Do::PreviousProblem => self.asked(Ask::PreviousDiagnostic, view, file, self.cursor()),
            Do::NextFound => self.go_to_found(Jump::Next(1)),
            Do::PreviousFound => self.go_to_found(Jump::Previous(1)),
            Do::NextChange | Do::PreviousChange | Do::StageChange | Do::UndoChange => {
                let what = match what {
                    Do::NextChange => OnChange::Next,
                    Do::PreviousChange => OnChange::Previous,
                    Do::StageChange => OnChange::Stage,
                    _ => OnChange::Undo,
                };
                self.on_change(what, file, self.cursor().line as usize);
            }
            Do::Symbols => self.asked(Ask::Symbols, view, file, self.cursor()),
            Do::ProjectSymbols => self.asked(Ask::ProjectSymbols, view, file, self.cursor()),
            Do::Grep if selecting => self.core.keys(":PickGrepWord<CR>"),
            Do::Grep => self.events.push(Event::Grep(Grep::Pattern(String::new()))),
            Do::Problems => self.asked(Ask::Problems, view, file, self.cursor()),
            Do::Files => self.pick_files(String::new()),
            Do::List(what) => self.list(what),
        }
    }

    /// End whatever goes on, so that the next keys are commands.
    fn back_to_normal(&mut self) {
        if self.core.mode() != Mode::Normal || self.core.is_pending() {
            self.core.keys("<Esc><Esc>");
        }
    }

    /// The same with several cursors, which stay.
    fn back_to_command(&mut self) {
        if self.core.mode() != Mode::Normal || self.core.is_pending() {
            self.core.keys("<Esc>");
        }
    }

    fn cursor(&self) -> Pos {
        self.core.cursors(self.core.active()).first().map_or(Pos::default(), |c| c.pos)
    }

    fn file(&self) -> FileId {
        self.core.file_of(self.core.active()).expect("a split shows a file")
    }

    /// Do something with what is different from what git has.
    fn on_change(&mut self, what: OnChange, file: FileId, line: usize) {
        match what {
            OnChange::Next | OnChange::Previous => match self.changes.next(&self.core, file, line, what == OnChange::Previous) {
                Some(line) => self.jump(file, Pos::new(line as u32, 0)),
                None => self.message(false, "Nothing is different from what git has"),
            },
            OnChange::Stage => self.changes.stage(&self.core, file, line),
            OnChange::Undo => match self.changes.undone(&self.core, file, line) {
                Some(change) => self.change(file, vec![change]),
                None => self.message(false, "There is no change here to undo"),
            },
        }
    }

    /// Do what the core asks for.
    fn carry_out(&mut self) {
        loop {
            let asked = self.core.take();
            if asked.is_empty() {
                return;
            }
            for out in asked {
                match out {
                    Out::Edited { file, version, edits } => {
                        self.help.edited(file, version, &edits);
                        self.changes.edited(file, &edits);
                        self.move_found(file, &edits);
                        self.colors.edited(file, version, edits);
                        let now = Instant::now();
                        let disk = self.disk.entry(file).or_default();
                        disk.changed = Some((disk.changed.map_or(now, |(first, _)| first), now));
                    }
                    Out::Message { error, text } => self.message(error, text),
                    Out::Write { file, path, force } => {
                        let result = self.write(file, path.as_deref(), force);
                        if let Err(why) = &result {
                            self.not_saved(file, why.clone());
                        }
                        self.core.written(file, result.as_deref().map_err(Clone::clone));
                    }
                    Out::Open { path, split, at } => self.open(Path::new(&path), split, at),
                    Out::Read { file } => {
                        let did = files::read_again(&mut self.core, file);
                        self.note(did);
                    }
                    // (A macro's; it said why, where it couldn't be done.)
                    Out::Found { title, file, at } => self.found_lines(title, file, at),
                    Out::GoToFound(jump) => self.go_to_found(jump),
                    Out::Make(args) => self.make(&args),
                    Out::StopMake => self.stop_make(),
                    Out::Replace { old, new } => self.events.push(Event::Replace { old, new }),
                    Out::Did(number) => {
                        let did = self.lua.did(number);
                        self.note(Ok(did));
                    }
                    Out::Ask { what, view, file, pos } => self.asked(what, view, file, pos),
                    Out::Change { what, file, pos } => self.on_change(what, file, pos.line as usize),
                    Out::Languages { what, names } => self.events.push(Event::Languages { what, names }),
                    Out::PickFiles => self.pick_files(String::new()),
                    Out::GoToFile { name, line, split, from } => self.go_to_file(&name, line, split, from),
                    Out::OpenLink(link) => self.events.push(Event::OpenLink(link)),
                    Out::List(what) => self.list(what),
                    Out::NextKeys => self.toggle_next_keys(),
                    Out::Grep(what) => self.events.push(Event::Grep(what)),
                    Out::Panel(panel) => self.events.push(Event::Panel(panel)),
                    Out::Design(what) => self.events.push(Event::Design(what)),
                    Out::Leave(side) => self.events.push(Event::Leave(side)),
                    Out::Macro(what) => self.macros(what),
                    Out::Snippets => self.open_snippets(),
                    Out::ConfigReload => self.events.push(Event::ConfigReload),
                    Out::Closed { file, path, pos } => {
                        self.memory.note(path.map(|p| (PathBuf::from(p), Some(pos))));
                        self.store.borrow_mut().drop(file);
                        self.disk.remove(&file);
                        self.kinds.remove(&file);
                        self.texts.remove(&file);
                        self.lua.set_language(file, None);
                        self.colors.closed(file);
                        self.changes.closed(file);
                        self.help.closed(file);
                    }
                    Out::Quit => self.end(),
                }
            }
        }
    }

    /// Nothing that is unsaved is wanted any more.
    fn end(&mut self) {
        self.note_open();
        self.core.files().into_iter().for_each(|f| self.store.borrow_mut().drop(f));
        self.ended = true;
        self.events.push(Event::Exited);
    }

    /// Whether these files can be closed: nothing in them is unsaved any more, or needs to be.
    fn may_close(&mut self, files: Vec<FileId>, closing: Option<FileId>, unsaved: Unsaved) -> bool {
        let modified = |s: &State| -> Vec<Tab> { s.tabs_of(&files).into_iter().filter(|t| t.modified).collect() };
        match unsaved {
            Unsaved::Discard => true,
            Unsaved::Save => {
                for tab in modified(self) {
                    self.core.save(tab.file, None, false);
                    self.carry_out();
                }
                modified(self).is_empty()
            }
            Unsaved::Ask => {
                let files = modified(self);
                let none = files.is_empty();
                if !none {
                    self.events.push(Event::Unsaved { files, closing });
                }
                none
            }
        }
    }

    fn tabs_of(&self, files: &[FileId]) -> Vec<Tab> {
        self.all_tabs().into_iter().filter(|t| files.contains(&t.file)).collect()
    }

    // Files.

    fn folder(&self) -> &Path {
        &self.folders[0]
    }

    fn path(&self, file: FileId) -> Option<PathBuf> {
        self.core.path(file).map(PathBuf::from)
    }

    /// Whether the window has only the empty file that it starts with.
    fn is_blank(&self) -> bool {
        let files = self.core.files();
        files.len() == 1 && self.core.path(files[0]).is_none() && !self.core.modified(files[0]) && self.core.areas().len() == 1
    }

    fn opened(&self, path: &Path) -> Option<FileId> {
        files::opened(&self.core, path)
    }

    fn open(&mut self, path: &Path, split: Option<Side>, at: Option<Pos>) {
        let did = files::open(&mut self.core, &self.folders[0], path, split, at);
        let new = match &did {
            Ok(Some(Did::Opened { file, stamp: Some(_) })) => self.path(*file).map(|path| (*file, path)),
            _ => None,
        };
        self.note(did);
        if let Some((file, path)) = new {
            if let Some(pos) = self.memory.place(&path).filter(|_| at.is_none()) {
                self.core.go_back_to(file, pos);
            }
            self.memory.note([(path, None)]);
        }
    }

    fn pick_files(&mut self, query: String) {
        self.events.push(Event::PickFiles { recent: self.memory.files(), query });
    }

    /// `gf`: a file by the name that `from` has for it: beside that, or in one of the folders. If
    /// there is none, the picker has those that are like it.
    fn go_to_file(&mut self, name: &str, line: Option<u32>, split: Option<Side>, from: FileId) {
        let beside = self.path(from).and_then(|p| p.parent().map(Path::to_owned));
        // (As git writes them in a diff.)
        let short = name.strip_prefix("a/").or(name.strip_prefix("b/"));
        let places = || beside.iter().chain(&self.folders);
        let found = [Some(name), short].into_iter().flatten().find_map(|name| places().map(|f| disk::absolute(Path::new(name), f)).find(|p| p.is_file()));
        match found {
            Some(path) => self.open(&path, split, line.map(|l| Pos::new(l - 1, 0))),
            None => {
                self.message(false, format!("There is no {name} here. These are like it."));
                self.pick_files(short.unwrap_or(name).trim_start_matches(['.', '/']).to_owned());
            }
        }
    }

    /// Open what was open once, if nothing is. What is gone is left out.
    fn arrange(&mut self, kept: &Arrangement) {
        if !self.is_blank() {
            return;
        }
        let mut files = Vec::new();
        for OpenFile { path, .. } in &kept.files {
            files.push(match disk::read(path) {
                Ok(Some((text, stamp))) => self.add(path, &text, stamp),
                Ok(None) => None,
                Err(why) => {
                    self.complain(format!("{} can't be opened: {why}", path.display()));
                    None
                }
            });
        }
        self.core.arrange(kept, &files);
    }

    fn note(&mut self, did: Result<Option<Did>, String>) {
        match did {
            Ok(None) => {}
            Ok(Some(Did::Opened { file, stamp })) => self.is_new(file, stamp),
            Ok(Some(Did::ReadAgain { file, stamp })) => self.is_as_on_disk(file, Some(stamp)),
            Ok(Some(Did::Written { file, path, stamp })) => {
                let disk = self.disk.entry(file).or_default();
                (disk.stamp, disk.gone, disk.other, disk.changed) = (Some(stamp), false, None, None);
                self.store.borrow_mut().drop(file);
                self.help.servers.saved(file);
                self.events.push(Event::Saved(path));
            }
            Err(why) => self.complain(why),
        }
    }

    /// Open a file that was read, and show nothing of that but its tab.
    fn add(&mut self, path: &Path, text: &str, stamp: Stamp) -> Option<FileId> {
        let file = self.core.add_file(path.to_str()?, text);
        self.is_new(file, Some(stamp));
        Some(file)
    }

    fn is_new(&mut self, file: FileId, stamp: Option<Stamp>) {
        self.disk.insert(file, OnDisk { stamp, ..OnDisk::default() });
        self.find_kinds();
        self.look_for_copy(file);
    }

    fn is_as_on_disk(&mut self, file: FileId, stamp: Option<Stamp>) {
        self.take_edits();
        let disk = self.disk.entry(file).or_default();
        (disk.stamp, disk.gone, disk.other, disk.changed) = (stamp, false, None, None);
        self.store.borrow_mut().drop(file);
    }

    /// Tell the others what changed the text until now, which doesn't need a recovery copy.
    fn take_edits(&mut self) {
        for out in self.core.take_edits() {
            match out {
                Out::Edited { file, version, edits } => {
                    self.help.edited(file, version, &edits);
                    self.changes.edited(file, &edits);
                    self.move_found(file, &edits);
                    self.colors.edited(file, version, edits);
                }
                Out::Message { error, text } => self.message(error, text),
                _ => {}
            }
        }
    }

    /// Write a file to its own path, or a copy of it to `to`. The path it was written to.
    fn write(&mut self, file: FileId, to: Option<&str>, force: bool) -> Result<String, String> {
        let known = self.disk.get(&file).and_then(|d| d.stamp);
        let target = files::target(&self.core, &self.folders[0], known, file, to, force)?;
        self.lua.before_save(&mut self.core, file);
        self.take_edits();
        // If writing goes wrong halfway, this is what there is.
        if self.core.modified(file) {
            self.copy(file);
        }
        let (name, did) = target.write(&mut self.core)?;
        self.note(Ok(did));
        Ok(name)
    }

    fn not_saved(&mut self, file: FileId, why: String) {
        let path = self.path(file);
        self.events.push(Event::NotSaved { path, why });
    }

    /// From a dialog, which asked whether to write over a file.
    fn save_as(&mut self, path: &Path) {
        let file = self.file();
        let path = disk::absolute(path, self.folder());
        if self.opened(&path).is_some_and(|f| f != file) {
            let why = format!("{} is open in another tab", path.display());
            self.not_saved(file, why.clone());
            return self.complain(why);
        }
        let Some(name) = path.to_str() else {
            let why = "The name isn't text in UTF-8";
            self.not_saved(file, why.into());
            return self.complain(why);
        };
        let before = self.core.path(file).map(str::to_owned);
        self.core.rename(file, Some(name));
        self.core.save(file, None, true);
        self.carry_out();
        let written = self.disk.get(&file).and_then(|d| d.stamp).is_some_and(|s| matches!(disk::now(&path, s), Now::Same));
        if !written {
            self.core.rename(file, before.as_deref());
        }
    }

    fn renamed(&mut self, from: &Path, to: &Path) {
        self.found.renamed(from, to);
        for file in self.core.files() {
            let new = self.path(file).and_then(|p| p.strip_prefix(from).ok().map(|rest| if rest.as_os_str().is_empty() { to.to_owned() } else { to.join(rest) }));
            if let Some(new) = new.as_deref().and_then(Path::to_str) {
                self.core.rename(file, Some(new));
            }
        }
    }

    /// Take in what others wrote to the open files. Where there are changes here too, only say
    /// so, once.
    fn check_files(&mut self) {
        self.look_at = Instant::now() + LOOK;
        self.changes.check();
        for file in self.core.files() {
            let (Some(path), Some(disk)) = (self.path(file), self.disk.get(&file)) else { continue };
            let (Some(stamp), other, gone) = (disk.stamp, disk.other, disk.gone) else { continue };
            // (What it was found as is what it is compared with from then on.)
            let now = disk::now(&path, other.unwrap_or(stamp));
            let disk = self.disk.get_mut(&file).expect("it was there");
            disk.gone = matches!(now, Now::Gone);
            match now {
                Now::Same => {}
                Now::Touched(new) => {
                    if other.is_some() { disk.other = Some(new) } else { disk.stamp = Some(new) }
                }
                Now::Changed(new, Ok(text)) if !self.core.modified(file) => {
                    self.core.reload(file, &text);
                    self.is_as_on_disk(file, Some(new));
                }
                Now::Changed(new, Err(why)) if !self.core.modified(file) => {
                    disk.other = Some(new);
                    self.complain(format!("{} was changed on disk, and can't be read again: {why}", path.display()));
                }
                Now::Changed(new, _) => {
                    disk.other = Some(new);
                    self.complain(format!("{} was changed on disk, and here too. :e! takes what is on disk, :w! writes over it", path.display()));
                }
                Now::Gone if gone => {}
                // (It can come back, as when a branch is changed to and back.)
                Now::Gone => {
                    disk.other = None;
                    self.complain(format!("{} isn't on disk any more. :w writes it again", path.display()));
                }
            }
        }
    }

    /// Remember what is open.
    fn note_open(&mut self) {
        let kept = self.core.arrangement();
        self.memory.note(kept.files.into_iter().map(|f| (f.path, Some(f.cursor))));
    }

    /// Without `Quit`: what isn't saved is kept.
    fn leave(&mut self) {
        caught(|| self.note_open());
        self.copy_all();
    }

    // Recovery copies.

    /// (Also after an error: what can't be copied doesn't keep the others from it.)
    fn copy_all(&mut self) {
        for file in caught(|| self.core.files()).unwrap_or_default() {
            caught(|| self.copy(file));
        }
    }

    /// What `file` is like on disk, if it is there.
    fn stamp(&self, file: FileId) -> Option<Stamp> {
        self.disk.get(&file).filter(|d| !d.gone)?.stamp
    }

    /// Copy the unsaved text of `file`; with none any more, drop the copy.
    fn copy(&mut self, file: FileId) {
        let changed = self.disk.get_mut(&file).and_then(|d| d.changed.take());
        if !self.core.modified(file) {
            return self.store.borrow_mut().drop(file);
        }
        if changed.is_none() && self.store.borrow().has(file) {
            return;
        }
        let (stamp, path) = (self.stamp(file), self.path(file));
        if let Err(why) = self.store.borrow_mut().keep(file, path.as_deref(), stamp, &self.core.contents(file)) {
            log::warn!("no recovery copy of {path:?}: {why}");
        }
    }

    /// At the start: text that never had a name can only be offered now. The rest waits until
    /// its file is opened.
    fn say_what_was_left(&mut self) {
        let mut names = Vec::new();
        let left = self.store.borrow().found();
        for found in left {
            match &found.path {
                Some(path) => names.push(path.display().to_string()),
                None => {
                    let file = if self.is_blank() { self.file() } else { self.core.new_file() };
                    self.offer(file, found, "A file without a name".into(), false);
                }
            }
        }
        names.sort();
        names.dedup();
        if !names.is_empty() {
            self.say(format!("There is unsaved text from before Eshvi ended. Open the file to restore it:\n{}", names.join("\n")));
        }
    }

    fn look_for_copy(&mut self, file: FileId) {
        let Some(path) = self.path(file) else { return };
        let Some(found) = self.store.borrow().found().into_iter().find(|f| f.path.as_ref().is_some_and(|p| disk::same(p, &path))) else { return };
        // What is on disk already is nothing to ask about.
        if found.text().is_ok_and(|text| text == self.core.contents(file)) {
            self.store.borrow().forget(&found);
            return self.look_for_copy(file);
        }
        let changed = match (found.disk, self.stamp(file)) {
            (Some(then), Some(_)) => matches!(disk::now(&path, then), Now::Changed(..)),
            (then, now) => then.is_some() != now.is_some(),
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.offer(file, found, name, changed);
    }

    fn offer(&mut self, file: FileId, found: Found, name: String, changed: bool) {
        self.events.push(Event::RecoveryFound { file, name, time: found.time, changed });
        self.disk.entry(file).or_default().found = Some(found);
    }

    fn recover(&mut self, file: FileId, restore: bool) {
        let Some(found) = self.disk.get_mut(&file).and_then(|d| d.found.take()) else { return };
        if restore {
            match found.text() {
                Ok(text) => {
                    self.core.replace(file, &text);
                    self.carry_out();
                    // (There is a copy at any time.)
                    self.copy(file);
                    if self.core.modified(file) && !self.store.borrow().has(file) {
                        return;
                    }
                }
                Err(why) => return self.complain(format!("The unsaved text can't be read: {why}")),
            }
        }
        self.store.borrow().forget(&found);
        // There can be an older one.
        if !restore {
            self.look_for_copy(file);
        }
    }
}
