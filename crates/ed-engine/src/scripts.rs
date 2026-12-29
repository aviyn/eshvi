//! Macros and plugins: their files, and who runs them for the core. A macro is read again when
//! its file is another, so that what is recorded or written in one window is there in all.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::rc::Rc;
use std::time::{Duration, Instant};

use ed_core::{About, Bound, Call, Core, Covered, Kind, Lines, Out, Scripts, Step, Stopped, Takes};
use ed_lua::{Ed, Macro, Plugin, Program, Run};
use ed_proto::{keys, FileId, Pos};
use guard::program::Stop;

use crate::disk::{self, Now, Stamp};
use crate::files::{self, Did};
use crate::recovery::Store;
use crate::snippets;

/// How long the macros that one key plays may take. (A long file and a large count do.)
const MACROS: Duration = Duration::from_secs(10);

/// What a file's language is called, and what a comment in it starts with.
pub type Language = (String, Option<String>);

pub struct Lua {
    shipped: &'static [(&'static str, &'static str)],
    plugins: PathBuf,
    macros: PathBuf,
    loaded: RefCell<Loaded>,
    /// The next number for something of a plugin's.
    next: Cell<u64>,
    /// The macros that were played, as their files were then.
    read: RefCell<HashMap<String, (Stamp, Rc<Macro>)>>,
    /// Those that couldn't be written: they are only here.
    unwritten: RefCell<BTreeMap<String, String>>,
    languages: RefCell<HashMap<FileId, Language>>,
    /// When what the last key started has to be through.
    until: Cell<Option<Instant>>,
    /// Where relative paths start, and what the open files were on disk when they were read or
    /// written last.
    folder: RefCell<PathBuf>,
    store: Rc<RefCell<Store>>,
    stamps: RefCell<HashMap<FileId, Stamp>>,
    /// What plugins may run (`[plugins] programs`), and what runs.
    programs: RefCell<Vec<String>>,
    running: RefCell<HashMap<u64, Running>>,
    /// Tells the engine that one has ended.
    ended: Rc<dyn Fn() -> Tell>,
    /// What macros did to files, for the engine to note: by `Out::Did`'s number.
    did: RefCell<HashMap<u64, Did>>,
}

type Tell = Box<dyn FnOnce(Ended) + Send>;

/// A program that a plugin runs.
struct Running {
    plugin: Rc<Plugin>,
    name: String,
    file: FileId,
    /// The text's, when it started; `None`: that doesn't matter.
    version: Option<u64>,
    stop: Stop,
    /// How it ended, once it has.
    output: Option<Output>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// So many run at once, at most.
const PROGRAMS: usize = 8;

/// How a plugin's program ended.
pub struct Ended {
    number: u64,
    output: std::io::Result<Output>,
}

#[derive(Default)]
struct Loaded {
    commands: BTreeMap<String, (Rc<Plugin>, usize, Lines)>,
    /// Operators, text objects and keymaps, by their numbers.
    bound: HashMap<u64, (Rc<Plugin>, usize)>,
    /// `before_save`, in order.
    saves: Vec<(u64, Rc<Plugin>, usize)>,
}

/// A plugin's name, without what its file's name ends with.
fn of_plugin(name: &str) -> &str {
    name.strip_suffix(".lua").unwrap_or(name)
}

impl Lua {
    pub fn new(shipped: &'static [(&'static str, &'static str)], plugins: PathBuf, macros: PathBuf, store: Rc<RefCell<Store>>, ended: Rc<dyn Fn() -> Tell>) -> Lua {
        Lua {
            programs: RefCell::default(),
            running: RefCell::default(),
            ended,
            store,
            shipped,
            plugins,
            macros,
            loaded: RefCell::default(),
            next: Cell::new(1),
            read: RefCell::default(),
            unwritten: RefCell::default(),
            languages: RefCell::default(),
            until: Cell::new(None),
            folder: RefCell::default(),
            stamps: RefCell::default(),
            did: RefCell::default(),
        }
    }

    // Plugins.

    /// Load the plugins, but for `disabled`, in the order of their files' names.
    /// They may run `programs`. The keys they have, and what was wrong. `init` is `init.lua` with the settings, whose
    /// keymaps run functions as a plugin's do.
    pub fn load(&self, disabled: &[String], programs: Vec<String>, init: Option<&(String, serde_json::Value)>, time: Duration) -> (Vec<Bound>, Vec<String>) {
        self.programs.replace(programs);
        // (Nobody is there any more for what they say.)
        self.running.borrow_mut().clear();
        let (mut bound, mut wrong) = (Vec::new(), Vec::new());
        let mut loaded = Loaded::default();
        // The app's have their code here, the user's their path.
        let mut files: BTreeMap<String, Result<String, PathBuf>> = self.shipped.iter().map(|(name, code)| ((*name).to_owned(), Ok((*code).to_owned()))).collect();
        match std::fs::read_dir(&self.plugins) {
            Ok(entries) => files.extend(entries.flatten().filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                (name.ends_with(".lua") && !name.starts_with('.')).then(|| (name, Err(e.path())))
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => wrong.push(format!("The plugins can't be read: {}", disk::why(&e))),
        }
        let known: Vec<&str> = files.keys().map(|name| name.trim_end_matches(".lua")).collect();
        // (Misspelled, it would go on being there.)
        let gone = disabled.iter().filter(|d| !known.contains(&d.as_str()));
        wrong.extend(gone.map(|d| format!("There is no plugin {d} to disable")));
        for (name, code) in files {
            if disabled.iter().any(|d| *d == name.trim_end_matches(".lua")) {
                continue;
            }
            let code = match code.or_else(|path| disk::read(&path).map(|read| read.map_or(String::new(), |(code, _)| code))) {
                Ok(code) => code,
                Err(why) => {
                    wrong.push(format!("{name} can't be read: {why}"));
                    continue;
                }
            };
            match Plugin::load(&name, code.as_bytes(), Instant::now() + time) {
                Ok(plugin) => self.add(Rc::new(plugin), &mut loaded, &mut bound, &mut wrong),
                Err(why) => wrong.push(why),
            }
        }
        // (Of two for the same keys the last one counts.)
        let init = init.map(|(code, config)| Plugin::of_init(code.as_bytes(), config, |name| ed_lsp::program(name).is_some(), Instant::now() + time));
        match init {
            Some(Ok(plugin)) => self.add(Rc::new(plugin), &mut loaded, &mut bound, &mut wrong),
            Some(Err(why)) => wrong.push(why),
            None => {}
        }
        self.loaded.replace(loaded);
        (bound, wrong)
    }

    fn add(&self, plugin: Rc<Plugin>, loaded: &mut Loaded, bound: &mut Vec<Bound>, wrong: &mut Vec<String>) {
        let file = &plugin.name;
        for (index, (name, lines, _)) in plugin.adds.commands.iter().enumerate() {
            if let Err(why) = ed_core::new_name(name) {
                wrong.push(format!("{file}: {why}"));
            } else if let Some((other, ..)) = loaded.commands.get(name) {
                wrong.push(format!("{file}: {} has a command :{name} already", other.name));
            } else {
                loaded.commands.insert(name.clone(), (plugin.clone(), index, *lines));
            }
        }
        let mut bind = |what, modes: &str, notation: &str, index| {
            let id = self.number();
            bound.push(Bound { what, modes: modes.to_owned(), keys: keys(notation), id });
            loaded.bound.insert(id, (plugin.clone(), index));
        };
        plugin.adds.operators.iter().enumerate().for_each(|(i, (keys, _))| bind(Kind::Operator, "nv", keys, i));
        plugin.adds.objects.iter().enumerate().for_each(|(i, (keys, _))| bind(Kind::Object, "", keys, i));
        plugin.adds.keymaps.iter().enumerate().for_each(|(i, (modes, keys, _))| bind(Kind::Function, modes, keys, i));
        loaded.saves.extend((0..plugin.adds.saves).map(|i| (self.number(), plugin.clone(), i)));
    }

    /// The plugins' commands.
    pub fn commands(&self) -> Vec<About> {
        let about = |(name, (plugin, index, lines)): (&String, &(Rc<Plugin>, usize, Lines))| {
            let said = &plugin.adds.commands[*index].2;
            let what = if said.is_empty() { format!("From {}", plugin.name) } else { said.clone() };
            About { name: name.clone(), takes: Takes::Maybe, lines: *lines != Lines::None, what }
        };
        self.loaded.borrow().commands.iter().map(about).collect()
    }

    /// The keys that plugins add: the modes, the keys, and whose they are.
    pub fn keys(&self) -> Vec<(String, String, String)> {
        let loaded = self.loaded.borrow();
        let mut plugins: Vec<&Rc<Plugin>> = Vec::new();
        for (plugin, _) in loaded.bound.values() {
            if !plugins.iter().any(|p| Rc::ptr_eq(p, plugin)) {
                plugins.push(plugin);
            }
        }
        plugins.sort_by_key(|p| &p.name);
        let said = |what: &String, or: String| if what.is_empty() { or } else { what.clone() };
        let of = |p: &&Rc<Plugin>| {
            let operators = p.adds.operators.iter().map(|(k, what)| ("nv".to_owned(), k.clone(), said(what, format!("{}: an operator", of_plugin(&p.name)))));
            let objects = p.adds.objects.iter().map(|(k, what)| ("ov".to_owned(), k.clone(), said(what, format!("{}: a text object", of_plugin(&p.name)))));
            let keymaps = p.adds.keymaps.iter().map(|(modes, k, what)| (modes.clone(), k.clone(), said(what, format!("From {}", of_plugin(&p.name)))));
            operators.chain(objects).chain(keymaps).collect::<Vec<_>>()
        };
        plugins.iter().flat_map(of).collect()
    }

    fn number(&self) -> u64 {
        let number = self.next.get();
        self.next.set(number + 1);
        number
    }

    /// Run the `before_save` functions. (One that goes wrong doesn't keep the file from being
    /// saved.)
    pub fn before_save(&self, core: &mut Core, file: FileId) {
        let saves: Vec<u64> = self.loaded.borrow().saves.iter().map(|(id, ..)| *id).collect();
        let wrong = core.run_before_save(file, &saves);
        wrong.into_iter().for_each(|w| core.tell(true, &w.text));
    }

    /// A program has ended: whoever ran it goes on.
    pub fn ended(&self, core: &mut Core, ended: Ended) {
        let Ended { number, output } = ended;
        let mut running = self.running.borrow_mut();
        let Some(run) = running.get_mut(&number) else { return };
        let (name, file, plugin) = (run.name.clone(), run.file, run.plugin.clone());
        let changed = run.version.is_some_and(|v| v != core.version(file));
        let failed = match output {
            _ if !core.files().contains(&file) => Some(None),
            _ if changed => Some(Some(format!("The text was changed while {name} ran, so nothing was done with what it says"))),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Some(Some(format!("{name} took too long, and was stopped"))),
            Err(e) => Some(Some(format!("{name} can't be run: {}", disk::why(&e)))),
            Ok(output) => {
                run.output = Some(output);
                None
            }
        };
        drop(running);
        match failed {
            Some(why) => {
                plugin.forget(number);
                why.into_iter().for_each(|why| core.tell(true, &why));
            }
            None => core.run_aside(file, &[Call::Ended { id: number }]).into_iter().for_each(|w| core.tell(true, &w.text)),
        }
        self.running.borrow_mut().remove(&number);
    }

    pub fn set_language(&self, file: FileId, language: Option<Language>) {
        match language {
            Some(language) => self.languages.borrow_mut().insert(file, language),
            None => self.languages.borrow_mut().remove(&file),
        };
    }

    /// Another key was typed.
    pub fn begin(&self, folder: &Path, stamps: HashMap<FileId, Stamp>) {
        self.until.set(None);
        if *self.folder.borrow() != folder {
            self.folder.replace(folder.to_owned());
        }
        self.stamps.replace(stamps);
    }

    /// What was done to a file; once.
    pub fn did(&self, number: u64) -> Option<Did> {
        self.did.borrow_mut().remove(&number)
    }

    fn write_file(&self, core: &mut Core, file: FileId, to: Option<&str>, force: bool) -> Result<(String, Option<Did>), String> {
        let known = self.stamps.borrow().get(&file).copied();
        let target = files::target(core, &self.folder.borrow(), known, file, to, force)?;
        self.before_save(core, file);
        // If writing goes wrong halfway, this is what there is.
        if core.modified(file) {
            let path = core.path(file).map(PathBuf::from);
            if let Err(why) = self.store.borrow_mut().keep(file, path.as_deref(), known, &core.contents(file)) {
                log::warn!("no recovery copy of {path:?}: {why}");
            }
        }
        target.write(core)
    }

    /// Remember what was done, until the engine comes to it.
    fn has_done(&self, core: &mut Core, did: Option<Did>) {
        let Some(did) = did else { return };
        let (file, stamp) = match &did {
            Did::Opened { file, stamp } => (*file, *stamp),
            Did::ReadAgain { file, stamp } | Did::Written { file, stamp, .. } => (*file, Some(*stamp)),
        };
        stamp.map(|stamp| self.stamps.borrow_mut().insert(file, stamp));
        let number = self.number();
        self.did.borrow_mut().insert(number, did);
        core.did(number);
    }

    // Time.

    /// Run something for so long at most, or as long as what it is in has left.
    fn within<T>(&self, time: Duration, f: impl FnOnce(Instant) -> T) -> T {
        let before = self.until.get();
        let until = Instant::now() + time;
        let until = before.map_or(until, |b| b.min(until));
        self.until.set(Some(until));
        let result = f(until);
        self.until.set(before);
        result
    }

    // Macros.

    /// `None`: it is no name for one.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let fits = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        fits.then(|| self.macros.join(format!("{name}.lua")))
    }

    fn macro_of(&self, name: &str, until: Instant) -> Result<Rc<Macro>, Stopped> {
        let file = format!("{name}.lua");
        if let Some(code) = self.unwritten.borrow().get(name) {
            return Macro::load(&file, code.as_bytes(), until).map(Rc::new);
        }
        let path = self.path(name).ok_or_else(|| Stopped::wrong(format!("There is no macro {name}")))?;
        if let Some((stamp, read)) = self.read.borrow().get(name) {
            if matches!(disk::now(&path, *stamp), Now::Same) {
                return Ok(read.clone());
            }
        }
        match disk::read(&path) {
            Ok(Some((code, stamp))) => {
                let read = Rc::new(Macro::load(&file, code.as_bytes(), until)?);
                self.read.borrow_mut().insert(name.to_owned(), (stamp, read.clone()));
                Ok(read)
            }
            Ok(None) => Err(Stopped::wrong(format!("There is no macro {name}"))),
            Err(why) => Err(Stopped::wrong(format!("{file} can't be read: {why}"))),
        }
    }

    fn code(&self, name: &str) -> Option<String> {
        self.unwritten.borrow().get(name).cloned().or_else(|| disk::read(&self.path(name)?).ok()?.map(|(code, _)| code))
    }

    fn write(&self, name: &str, code: &str) -> Result<(), String> {
        let path = self.path(name).ok_or("it is no name for a macro")?;
        std::fs::create_dir_all(&self.macros).map_err(|e| disk::why(&e))?;
        disk::write(&path, code)?;
        self.unwritten.borrow_mut().remove(name);
        Ok(())
    }

    /// Give the macro of a letter a name too.
    pub fn save(&self, from: char, to: &str) -> Result<(), String> {
        let code = self.code(&from.to_string()).ok_or_else(|| format!("There is no macro {from}"))?;
        self.write(to, &code).map_err(|why| format!("The macro {to} wasn't saved: {why}"))
    }

    /// The macros there are: their names and files, and what they start with. Those with a name
    /// come first.
    pub fn all(&self) -> Vec<(String, PathBuf, String)> {
        let files = std::fs::read_dir(&self.macros).into_iter().flatten().flatten().map(|e| e.path());
        let mut all: Vec<(String, PathBuf, String)> = files
            .filter(|p| p.extension().is_some_and(|e| e == "lua"))
            .filter_map(|path| {
                let name = path.file_stem()?.to_str()?.to_owned();
                self.path(&name)?;
                let code = self.code(&name)?;
                Some((name, path, ed_lua::summary(&code)))
            })
            .collect();
        all.sort_by_key(|(name, ..)| (name.len() == 1, name.clone()));
        all
    }
}

impl Scripts for Lua {
    fn record(&self, name: char, steps: Vec<Step>) -> Result<(), String> {
        let name = name.to_string();
        self.unwritten.borrow_mut().remove(&name);
        if steps.is_empty() {
            let path = self.path(&name).filter(|p| p.symlink_metadata().is_ok());
            return path.map_or(Ok(()), |p| std::fs::remove_file(p).map_err(|e| format!("The macro {name} is still there: {}", disk::why(&e))));
        }
        let code = ed_lua::source(&steps);
        self.write(&name, &code).map_err(|why| {
            self.unwritten.borrow_mut().insert(name.clone(), code.clone());
            format!("The macro {name} is lost when Eshvi ends, as it can't be stored: {why}")
        })
    }

    fn has_macro(&self, name: &str) -> bool {
        self.unwritten.borrow().contains_key(name) || self.path(name).is_some_and(|p| p.is_file())
    }

    fn do_now(&self, core: &mut Core, what: Out) -> bool {
        let folder = self.folder.borrow().clone();
        let did = match what {
            Out::Open { path, split, at } => files::open(core, &folder, Path::new(&path), split, at),
            Out::Read { file } => files::read_again(core, file),
            Out::Write { file, path, force } => {
                let result = self.write_file(core, file, path.as_deref(), force).map(|(name, did)| {
                    self.has_done(core, did);
                    name
                });
                core.written(file, result.as_deref().map_err(Clone::clone));
                return result.is_ok();
            }
            _ => Ok(None),
        };
        match did {
            Ok(did) => self.has_done(core, did),
            Err(why) => {
                core.tell(true, &why);
                return false;
            }
        }
        true
    }

    fn play(&self, core: &mut Core, name: &str, times: usize) -> Result<usize, Stopped> {
        // (Those that follow each other have the time together.)
        let until = self.until.get().unwrap_or_else(|| Instant::now() + MACROS);
        self.until.set(Some(until));
        let read = self.macro_of(name, until)?;
        read.play(&mut OnCore { core, lua: self, plugin: None }, times, until)
    }

    fn variable(&self, core: &Core, file: FileId, name: &str) -> Option<String> {
        snippets::variable(name, core.path(file), &self.folder.borrow(), self.languages.borrow().get(&file))
    }

    fn command(&self, name: &str) -> Option<Lines> {
        self.loaded.borrow().commands.get(name).map(|(.., lines)| *lines)
    }

    fn run(&self, core: &mut Core, call: &Call) -> Result<Option<Range<Pos>>, Stopped> {
        let time = Duration::from_millis(core.options().plugintimeout.into());
        self.within(time, |until| {
            let bound = |id: &u64| self.loaded.borrow().bound.get(id).cloned().ok_or_else(|| Stopped::wrong("The plugin for this isn't loaded any more"));
            let (plugin, run) = match call {
                Call::Command { name, lines, bang, text } => {
                    let (plugin, index, _) = self.loaded.borrow().commands.get(name).cloned().ok_or_else(|| Stopped::wrong(format!("There is no command :{name}")))?;
                    (plugin, Run::Command { index, lines: *lines, bang: *bang, text })
                }
                Call::Operator { id, on } => bound(id).map(|(p, index)| (p, Run::Operator { index, on: *on }))?,
                Call::Object { id, count } => bound(id).map(|(p, index)| (p, Run::Object { index, count: *count }))?,
                Call::Function { id, count } => bound(id).map(|(p, index)| (p, Run::Keymap { index, count: *count }))?,
                Call::Save { id } => {
                    let found = self.loaded.borrow().saves.iter().find(|(i, ..)| i == id).cloned();
                    let (_, plugin, index) = found.ok_or_else(|| Stopped::wrong("The plugin for this isn't loaded any more"))?;
                    (plugin, Run::Save { index })
                }
                Call::Code(code) => return ed_lua::run_code(code, &mut OnCore { core, lua: self, plugin: None }, until).map(|()| None),
                Call::Ended { id } => {
                    let ended = self.running.borrow_mut().get_mut(id).and_then(|run| Some((run.plugin.clone(), run.output.take()?)));
                    let Some((plugin, output)) = ended else { return Ok(None) };
                    let run = Run::Ended { number: *id, status: output.status.code(), out: &output.stdout, err: &output.stderr };
                    return plugin.run(&mut OnCore { core, lua: self, plugin: Some(plugin.clone()) }, run, until);
                }
            };
            plugin.run(&mut OnCore { core, lua: self, plugin: Some(plugin.clone()) }, run, until)
        })
    }
}

/// `ed`, for the core's active file.
struct OnCore<'a> {
    core: &'a mut Core,
    lua: &'a Lua,
    /// Whose code it is.
    plugin: Option<Rc<Plugin>>,
}

impl OnCore<'_> {
    fn language(&self) -> Option<Language> {
        self.lua.languages.borrow().get(&self.core.here()).cloned()
    }
}

impl Ed for OnCore<'_> {
    fn settle(&mut self) -> Result<(), Stopped> {
        self.core.settle()
    }

    fn plays_next(&self) -> bool {
        self.core.plays_next()
    }

    fn line_count(&mut self) -> usize {
        self.core.line_count(self.core.here())
    }

    fn line(&mut self, line: usize) -> String {
        self.core.text_of_line(self.core.here(), line)
    }

    fn text(&mut self, range: Option<Range<Pos>>) -> String {
        self.core.text_in(range)
    }

    fn put(&mut self, range: Range<Pos>, text: &str) -> Result<(), Stopped> {
        self.core.settle()?;
        self.core.put(range, text);
        Ok(())
    }

    fn cursor(&mut self) -> Pos {
        self.core.cursors(self.core.active()).first().map_or(Pos::default(), |c| c.pos)
    }

    fn set_cursor(&mut self, pos: Pos) -> Result<(), Stopped> {
        self.core.settle()?;
        self.core.place_cursor(pos);
        Ok(())
    }

    fn selection(&mut self) -> Option<Covered> {
        self.core.selected_range()
    }

    fn select(&mut self, range: Range<Pos>) -> Result<(), Stopped> {
        self.core.settle()?;
        self.core.select_range(range);
        Ok(())
    }

    fn find(&mut self, pattern: &str, from: Pos) -> Result<Option<Range<Pos>>, Stopped> {
        self.core.find_from(pattern, from).map_err(Stopped::wrong)
    }

    fn register(&mut self, name: char) -> Option<String> {
        self.core.register(name).map(|(text, _)| text)
    }

    fn set_register(&mut self, name: char, text: &str) -> Result<(), Stopped> {
        self.core.settle()?;
        self.core.set_register(name, text).map_err(Stopped::wrong)
    }

    fn step(&mut self, step: &Step) -> Result<(), Stopped> {
        self.core.do_step(step)
    }

    fn filetype(&mut self) -> Option<String> {
        self.language().map(|(name, _)| name)
    }

    fn comment(&mut self) -> Option<String> {
        self.language().and_then(|(_, comment)| comment)
    }

    fn indent(&mut self) -> String {
        let indent = self.core.indent_of(self.core.here());
        if indent.expandtab { " ".repeat(indent.width()) } else { indent.blanks(indent.width()) }
    }

    fn message(&mut self, text: &str) {
        self.core.tell(false, text);
    }

    fn path(&mut self) -> Option<String> {
        Some(self.lua.folder.borrow().join(self.core.path(self.core.here())?).to_string_lossy().into_owned())
    }

    fn run(&mut self, program: Program) -> Result<u64, Stopped> {
        let plugin = self.plugin.clone().ok_or_else(|| Stopped::wrong("Only a plugin can run a program"))?;
        let name = program.argv[0].clone();
        if !self.lua.programs.borrow().contains(&name) {
            return Err(Stopped::wrong(format!("Plugins may not run {name}. To allow it, put it into config.toml: [plugins] programs = [\"{name}\"]")));
        }
        if self.lua.running.borrow().len() >= PROGRAMS {
            return Err(Stopped::wrong("Too many programs of plugins run already"));
        }
        let path = ed_lsp::program(&name).ok_or_else(|| Stopped::wrong(format!("There is no program {name}")))?;
        let mut command = std::process::Command::new(path);
        command.args(&program.argv[1..]);
        let folder = self.path().and_then(|p| Some(Path::new(&p).parent()?.to_owned())).filter(|f| f.is_dir());
        command.current_dir(folder.unwrap_or_else(|| self.lua.folder.borrow().clone()));
        let (number, stop, tell) = (self.lua.number(), Stop::default(), (self.lua.ended)());
        let stops = stop.clone();
        let work = move || {
            let run = guard::job("running a plugin's program", || guard::program::output(&mut command, Some(program.input.into_bytes()), &stops, Some(program.time)));
            tell(Ended { number, output: run.unwrap_or_else(|| Err(std::io::Error::other("something went wrong in Eshvi itself"))) });
        };
        std::thread::Builder::new().name("program".into()).spawn(work).map_err(|e| Stopped::wrong(format!("{name} can't be run: {e}")))?;
        let file = self.core.here();
        let version = (!program.if_changed).then(|| self.core.version(file));
        self.lua.running.borrow_mut().insert(number, Running { plugin, name, file, version, stop, output: None });
        Ok(number)
    }
}

