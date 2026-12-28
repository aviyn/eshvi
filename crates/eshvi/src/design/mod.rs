//! A chip's design in SystemVerilog: the views HIERARCHY and TRACE in the side bar, and the
//! commands that go with them (`:Hierarchy`, `:TraceDrivers` and so on).
//!
//! Two language servers know the design: svtrace, which comes with Eshvi and is started by itself
//! for a project with a `.slang` folder, and slang-server, if the user has it. Either will do for
//! the hierarchy, only svtrace has the trace, and only slang-server knows waveforms.
//!
//! Nothing here draws or waits. What there is to do is in a list (`Do`) for the window
//! (`app/design.rs`); what a server answered goes on where the question was asked (`Then`).

mod hierarchy;
#[cfg(test)]
mod tests;
mod trace;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ed_lsp::uri;
use ed_proto::{Running, Server, Signal};
use lists::{TreeButton, TreeFilter, TreeSet, TreeSide};
use serde_json::{json, Value};

/// The views, as the side bar's trees are called.
pub const HIERARCHY: &str = "hierarchy";
pub const TRACE: &str = "trace";

const SVTRACE: &str = "svtrace";
const SLANG: &str = "slang-server";
const EXECUTE: &str = "workspace/executeCommand";

type Answer = Result<Value, String>;
/// What goes on with a server's answer.
type Then = Box<dyn FnOnce(&mut Design, Answer)>;

/// A place in a file as a server says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    /// Lines and what is before the place in them, from 0.
    pub start: (u32, u32),
    pub end: (u32, u32),
    /// The places in the lines are in bytes, not in UTF-16.
    pub utf8: bool,
}

/// What there is to do for the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// Ask a server (`Design::answered`). `cursor`: also say where that is.
    Ask { id: u64, server: &'static str, method: &'static str, params: Value, cursor: bool },
    /// The views are there now, or not any more.
    Views(bool),
    /// Show a view, with the keyboard.
    Show(&'static str),
    Tree(TreeSet),
    /// Select a row, which is under those in `path`.
    Select { view: &'static str, id: String, path: Vec<String> },
    /// The menu of a row.
    Menu { view: &'static str, id: String, items: Vec<String> },
    /// `stay`: the keyboard stays where it is.
    Open { place: Place, stay: bool },
    /// Choose one of these places to go to.
    Places { title: String, places: Vec<Place> },
    /// Choose one of these, each with more about it (`Design::chosen`). With `live` what is typed
    /// is asked for (`Design::query`), and it says so.
    Choose { title: String, items: Vec<(String, String)>, live: Option<&'static str> },
    /// What there is for a query.
    Found { gen: i64, items: Vec<(String, String)> },
    Copy(String),
    Say(String),
    Complain(String),
}

/// What an item of a row's menu does.
#[derive(Clone, Debug, PartialEq)]
enum Op {
    Copy(String),
    Open(Place),
    Trace { path: String, signal: String, of: Signal, place: Option<Place> },
    Endpoints(Vec<String>),
    /// Show it in the hierarchy.
    Reveal(String),
}

struct Asked {
    server: &'static str,
    then: Then,
}

/// Which files the design is made of, if that was said here.
#[derive(Clone, Debug, PartialEq)]
enum Build {
    File(String),
    /// Only slang-server has it: it was given the file of the design's top.
    Elsewhere,
}

#[derive(Default)]
pub struct Design {
    running: Vec<Running>,
    /// The views are there.
    shown: bool,
    hierarchy: hierarchy::Hierarchy,
    trace: trace::Trace,
    /// The instance that slang-server shows the values of, and whose module is looked at.
    active: Option<String>,
    build: Option<Build>,
    last_id: u64,
    asked: HashMap<u64, Asked>,
    /// What is to be done later.
    later: Vec<(Instant, Box<dyn FnOnce(&mut Design)>)>,
    /// What the items of the menu that is open do.
    menu: Vec<Op>,
    choose: Option<Box<dyn FnOnce(&mut Design, usize)>>,
    /// What the rows of a live list are, and of which query.
    found: (i64, Vec<String>),
    /// The answer that is being read is from a server that counts in bytes.
    utf8: bool,
    did: Vec<Do>,
}

/// What a server's question needs beside the command.
fn command(name: &str, arguments: Value) -> Value {
    json!({ "command": name, "arguments": arguments })
}

fn name_of(signal: Signal) -> &'static str {
    match signal {
        Signal::Drivers => "drivers",
        Signal::Loads => "loads",
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().filter(|t| !t.is_empty()).map(str::to_owned)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// svtrace and the slang that it runs, if they are in the program's folder.
pub fn shipped(folder: &Path) -> Option<Server> {
    let [svtrace, slang] = ["svtrace", "slang"].map(|n| folder.join(n));
    if !svtrace.is_file() || !slang.is_file() {
        return None;
    }
    Some(Server {
        name: SVTRACE.into(),
        cmd: vec![svtrace.to_string_lossy().into(), "--slang".into(), slang.to_string_lossy().into()],
        filetypes: vec!["systemverilog".into()],
        root_markers: vec![".slang".into()],
        // (Without that folder it has no design to read, and ends.)
        needs_root: true,
        ..Server::default()
    })
}

/// The views' titles, buttons and filters, in the order of the side bar.
pub fn views() -> [(&'static str, Vec<String>, TreeSide); 2] {
    let button = |icon: &str, tooltip: &str| TreeButton { icon: icon.into(), tooltip: tooltip.into() };
    let filter = |(id, label, hidden): (&str, &str, bool)| TreeFilter { id: id.into(), label: label.into(), hidden };
    let keys = |keys: &[&str]| keys.iter().map(|k| (*k).to_owned()).collect();
    let hierarchy = TreeSide {
        title: "HIERARCHY".into(),
        icon: "type-hierarchy".into(),
        tooltip: "Hierarchy".into(),
        buttons: vec![button("refresh", "Refresh")],
        filters: hierarchy::FILTERS.map(|(id, label)| filter((id, label, false))).into(),
    };
    let trace = TreeSide {
        title: "TRACE".into(),
        icon: "references".into(),
        tooltip: "Signal Trace".into(),
        buttons: vec![button("arrow-swap", "Switch Drivers / Loads"), button("refresh", "Refresh")],
        filters: trace::FILTERS.map(filter).into(),
    };
    [(HIERARCHY, keys(&["/", "y"]), hierarchy), (TRACE, keys(&["s", "y"]), trace)]
}

impl Design {
    /// What there is to do now.
    pub fn take(&mut self) -> Vec<Do> {
        std::mem::take(&mut self.did)
    }

    /// These servers run now.
    pub fn servers(&mut self, running: Vec<Running>) {
        let before = std::mem::replace(&mut self.running, running);
        let started = |d: &Design, name| d.runs(name) && !before.iter().any(|r| r.name == name);
        let new = started(self, SVTRACE);
        let shown = self.runs(SVTRACE) || self.runs(SLANG);
        if shown != self.shown {
            self.shown = shown;
            self.did.push(Do::Views(shown));
            (self.hierarchy, self.trace) = Default::default();
            if shown {
                self.no_trace();
                self.load(5);
            } else {
                (self.active, self.menu) = (None, Vec::new());
                self.later.clear();
            }
        } else if new && self.hierarchy.is_empty() {
            self.load(5);
        }
        // (One that starts later than the choice was made hears of it.)
        if new && self.build.is_some() {
            self.tell_build();
        }
    }

    fn runs(&self, name: &str) -> bool {
        self.running.iter().any(|r| r.name == name)
    }

    /// `server` runs and can be asked for `command`.
    fn has(&self, server: &str, command: &str) -> bool {
        self.running.iter().any(|r| r.name == server && r.commands.iter().any(|c| c == command))
    }

    fn complain(&mut self, what: impl Into<String>) {
        self.did.push(Do::Complain(what.into()));
    }

    fn say(&mut self, what: impl Into<String>) {
        self.did.push(Do::Say(what.into()));
    }

    fn copy(&mut self, what: String) {
        self.say(format!("Copied {what}"));
        self.did.push(Do::Copy(what));
    }

    // Asking.

    fn send(&mut self, server: &'static str, method: &'static str, params: Value, cursor: bool, then: Then) {
        self.last_id += 1;
        self.asked.insert(self.last_id, Asked { server, then });
        self.did.push(Do::Ask { id: self.last_id, server, method, params, cursor });
    }

    fn ask(&mut self, server: &'static str, name: &str, arguments: Value, then: impl FnOnce(&mut Design, Answer) + 'static) {
        self.send(server, EXECUTE, command(name, arguments), false, Box::new(then));
    }

    /// Ask about what is at the cursor. What goes wrong is said.
    fn ask_here(&mut self, server: &'static str, name: &str, then: impl FnOnce(&mut Design, Value) + 'static) {
        self.send(server, EXECUTE, command(name, json!([{}])), true, or_say(then));
    }

    /// Ask slang-server for what only that can do, or say that it isn't there.
    fn ask_slang(&mut self, name: &str, arguments: Value, then: impl FnOnce(&mut Design, Value) + 'static) {
        if self.needs_slang(name) {
            self.send(SLANG, EXECUTE, command(name, arguments), false, or_say(then));
        }
    }

    fn needs_slang(&mut self, name: &str) -> bool {
        if !self.runs(SLANG) {
            self.complain("This needs slang-server, which isn't running ([servers] in config.toml adds it)");
        } else if !self.has(SLANG, name) {
            self.complain(format!("This slang-server has no {name}: a newer one is needed"));
        }
        self.has(SLANG, name)
    }

    /// Ask for a part of the hierarchy, whoever knows it.
    fn ask_scope(&mut self, name: &'static str, path: &str, then: impl FnOnce(&mut Design, Answer) + 'static) {
        let path = json!([path]);
        if !self.has(SVTRACE, name) {
            return self.ask(SLANG, name, path, then);
        }
        self.ask(SVTRACE, name, path.clone(), move |d, answer| match answer {
            // (It can't read each list of files that slang-server can.)
            Err(why) if why.contains("svtrace: no design") && d.has(SLANG, name) => d.ask(SLANG, name, path, then),
            answer => then(d, answer),
        });
    }

    /// The answer to a question (`Do::Ask`).
    pub fn answered(&mut self, id: u64, answer: Answer) {
        let Some(Asked { server, then }) = self.asked.remove(&id) else { return };
        self.utf8 = self.running.iter().any(|r| r.name == server && r.utf8);
        then(self, answer);
    }

    /// A server said something without being asked.
    pub fn said(&mut self, method: &str, params: &Value) {
        if let ("slang/activeInstanceChanged", Some(path)) = (method, text(&params["hierPath"])) {
            self.active = Some(path.clone());
            if self.shown {
                self.reveal(&path, false);
            }
        }
    }

    fn after(&mut self, wait: Duration, then: impl FnOnce(&mut Design) + 'static) {
        self.later.push((Instant::now() + wait, Box::new(then)));
    }

    /// When there is something to do.
    pub fn next(&self) -> Option<Instant> {
        self.later.iter().map(|(at, _)| *at).min()
    }

    pub fn tick(&mut self, now: Instant) {
        let (due, later) = std::mem::take(&mut self.later).into_iter().partition(|(at, _)| *at <= now);
        self.later = later;
        for (_, then) in due {
            then(self);
        }
    }

    /// Where a location of the answer that is being read is.
    fn place(&self, location: &Value) -> Option<Place> {
        let path = uri::path(location["uri"].as_str()?)?;
        let at = |v: &Value| Some((v["line"].as_u64()? as u32, v["character"].as_u64()? as u32));
        let start = at(&location["range"]["start"]).unwrap_or_default();
        Some(Place { path, start, end: at(&location["range"]["end"]).unwrap_or(start), utf8: self.utf8 })
    }

    /// Go to the only one of these places, or choose one.
    fn go_to(&mut self, title: String, mut places: Vec<Place>, stay: bool) {
        // (Who stays in the list only looks at the first.)
        if places.len() > 1 && !stay {
            return self.did.push(Do::Places { title, places });
        }
        if !places.is_empty() {
            self.did.push(Do::Open { place: places.swap_remove(0), stay });
        }
    }

    // Choosing.

    fn choose(&mut self, title: &str, items: Vec<(String, String)>, live: Option<&'static str>, then: impl FnOnce(&mut Design, usize) + 'static) {
        self.found = (-1, Vec::new());
        self.choose = Some(Box::new(then));
        self.did.push(Do::Choose { title: title.into(), items, live });
    }

    /// The item with this place in the list was chosen, or none.
    pub fn chosen(&mut self, item: Option<usize>) {
        if let (Some(then), Some(item)) = (self.choose.take(), item) {
            then(self, item);
        }
    }

    // The trees.

    pub fn expand(&mut self, view: &str, id: &str, gen: i64) {
        if view == HIERARCHY { self.load_children(id, gen) } else { self.trace_on(id, gen) }
    }

    /// `stay`: the keyboard stays in the tree.
    pub fn accept(&mut self, view: &str, id: &str, stay: bool) {
        if view == HIERARCHY { self.accept_part(id, stay) } else { self.accept_step(id, stay) }
    }

    pub fn open_menu(&mut self, view: &'static str, id: &str) {
        let items = if view == HIERARCHY { self.menu_of_part(id) } else { self.menu_of_step(id) };
        let (names, ops) = items.into_iter().map(|(name, op)| (name.to_owned(), op)).unzip();
        self.menu = ops;
        self.did.push(Do::Menu { view, id: id.to_owned(), items: names });
    }

    /// The item with this place in the menu, from 0.
    pub fn run(&mut self, item: usize) {
        let Some(op) = self.menu.get(item).cloned() else { return };
        match op {
            Op::Copy(text) => self.copy(text),
            Op::Open(place) => self.did.push(Do::Open { place, stay: false }),
            Op::Trace { path, signal, of, place } => self.start_trace(trace::Start { paths: vec![path], signal: Some(signal), of, place, prefer: None }),
            Op::Endpoints(paths) => self.endpoints_of(paths, self.trace.direction(), self.trace.prefer()),
            Op::Reveal(path) => {
                self.did.push(Do::Show(HIERARCHY));
                self.reveal(&path, true);
            }
        }
    }

    /// A button of the view's header, from 0. `open` are the rows that are open.
    pub fn button(&mut self, view: &str, button: usize, open: &[String]) {
        match (view, button) {
            (HIERARCHY, _) => self.refresh_all(open.to_vec()),
            (_, 0) => self.switch(),
            _ => self.refresh_trace(),
        }
    }

    pub fn key(&mut self, view: &str, id: Option<&str>, key: &str) {
        match (view, key, id) {
            (HIERARCHY, "/", _) => self.search(),
            (TRACE, "s", _) => self.switch(),
            (_, "y", Some(id)) => {
                let path = if view == HIERARCHY { self.hierarchy.path(id) } else { self.trace.path(id) };
                path.into_iter().for_each(|p| self.copy(p));
            }
            _ => {}
        }
    }

    // The commands.

    /// `here`: the file and place that the cursor is at.
    pub fn command(&mut self, what: ed_proto::Design, here: Option<Place>, home: &Path) {
        use ed_proto::Design::*;
        if !self.shown {
            return self.complain("There is no design here: a .slang folder in the project says what it is made of, and this shows once a file of it is open");
        }
        match what {
            Hierarchy => {
                self.did.push(Do::Show(HIERARCHY));
                if let Some(path) = self.active.clone() {
                    self.reveal(&path, true);
                }
            }
            Search => self.search(),
            Trace(of) => self.trace_here(of, here),
            Endpoints(of) => self.endpoints_here(of),
            Up => self.up(here),
            Select => self.select_lens(here),
            Top(file) => {
                let Some(file) = file.or(here.map(|h| h.path.to_string_lossy().into_owned())) else { return self.complain("This file has no name yet") };
                if let Some(file) = self.file(&file, home) {
                    self.set_top(file);
                }
            }
            Build(file) => {
                if let Some(file) = self.file(&file, home) {
                    self.set_build(file);
                }
            }
            AddToWaves { all } => self.add_to_waves(all),
            OpenWaveform(file) => {
                if let Some(file) = self.file(&file, home) {
                    self.ask_slang("slang.openWaveform", json!([file]), |_, _| {});
                }
            }
        }
    }

    /// The file that a command names: from the project's folder, and it is there.
    fn file(&mut self, name: &str, home: &Path) -> Option<String> {
        let root = self.running.iter().find(|r| r.name == SLANG).or(self.running.iter().find(|r| r.name == SVTRACE)).map(|r| r.root.clone());
        let path = match name.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => root.unwrap_or_default().join(name),
        };
        if path.is_file() {
            return Some(path.to_string_lossy().into_owned());
        }
        // (slang-server says nothing when it isn't, and then has no design.)
        self.complain(format!("There is no file {}", path.display()));
        None
    }

    fn set_top(&mut self, file: String) {
        self.run_on_slang("slang.setTopLevel".into(), json!(file));
    }

    fn set_build(&mut self, file: String) {
        if self.runs(SLANG) {
            return self.run_on_slang("slang.setBuildFile".into(), json!(file));
        }
        self.build = Some(Build::File(file));
        self.tell_build();
    }

    /// A command that may make the design another one, which svtrace is told of.
    fn run_on_slang(&mut self, name: String, argument: Value) {
        let given = argument.clone();
        self.ask_slang(&name.clone(), json!([argument]), move |d, _| {
            d.build = match (name.as_str(), text(&given)) {
                ("slang.setBuildFile", Some(file)) => Some(Build::File(file)),
                ("slang.setBuildFile" | "slang.setTopLevel", _) => Some(Build::Elsewhere),
                _ => return,
            };
            d.tell_build();
        });
    }

    fn tell_build(&mut self) {
        let Some(build) = self.build.clone().filter(|_| self.shown) else { return };
        if !self.has(SVTRACE, "svtrace.useBuild") {
            return self.refresh(Vec::new());
        }
        let file = match build {
            Build::File(file) => json!(file),
            Build::Elsewhere => Value::Null,
        };
        self.ask(SVTRACE, "svtrace.useBuild", json!([{ "file": file }]), |d, answer| {
            match answer {
                Err(why) => return d.complain(format!("svtrace: {why}")),
                Ok(status) => {
                    if let Some(why) = text(&status["error"]).filter(|_| !status["design"].as_bool().unwrap_or(true) && d.build != Some(Build::Elsewhere)) {
                        d.complain(format!("svtrace: {why}"));
                    }
                }
            }
            d.refresh(Vec::new());
        });
    }

    fn add_to_waves(&mut self, all: bool) {
        if !self.needs_slang("slang.addToWaveform") {
            return;
        }
        self.ask_here(SLANG, "slang.getInstances", move |d, answer| {
            let path = |v: &Value| text(v).or_else(|| text(&v["path"])).or_else(|| text(&v["hierPath"]));
            let paths: Vec<String> = list(&answer).filter_map(path).collect();
            let add = move |d: &mut Design, path: String| d.ask_slang("slang.addToWaveform", json!([{ "path": path, "recursive": all }]), |_, _| {});
            match &paths[..] {
                [] => d.say("There is no signal here"),
                [one] => add(d, one.clone()),
                _ => d.choose("Add to the waveforms", paths.iter().map(|p| (p.clone(), String::new())).collect(), None, move |d, i| add(d, paths[i].clone())),
            }
        });
    }

    // Which instance the module at the cursor is looked at as.

    /// What slang-server offers above the module's first line.
    fn select_lens(&mut self, here: Option<Place>) {
        let Some(here) = here else { return self.complain("This file has no name yet") };
        if !self.needs_slang("slang.activateInstance") {
            return;
        }
        self.send(SLANG, "textDocument/codeLens", json!({}), true, or_say(move |d, lenses| {
            let choices = |lens: &Value| Some(lens["command"]["arguments"][0].clone()).filter(|c| lens["command"]["command"] == "slang.quickPick" && c["onSelectCommand"] == "slang.activateInstance");
            let on_line = |lens: &&Value| lens["range"]["start"]["line"].as_u64() == Some(u64::from(here.start.0));
            let Some(choices) = list(&lenses).filter(on_line).find_map(choices) else {
                return d.say("This is about the first line of a module, or of a generate block");
            };
            let items: Vec<Value> = list(&choices["items"]).cloned().collect();
            let rows = items.iter().map(|i| (text(&i["label"]).unwrap_or_default(), text(&i["description"]).unwrap_or_default())).collect();
            let title = text(&choices["placeholder"]).unwrap_or_else(|| "Which instance?".into());
            d.choose(&title, rows, None, move |d, i| d.run_on_slang("slang.activateInstance".into(), items[i]["value"].clone()));
        }));
    }
}

/// Go on with an answer, but say what is wrong.
fn or_say(then: impl FnOnce(&mut Design, Value) + 'static) -> Then {
    Box::new(move |d, answer| match answer {
        Ok(answer) => then(d, answer),
        Err(why) => d.complain(why),
    })
}
