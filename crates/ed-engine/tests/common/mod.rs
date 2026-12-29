//! An engine without a window, for the tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_engine::{Cells, Engine, Private, Start};
use ed_proto::*;

/// The app's plugins.
pub const SHIPPED: [(&str, &str); 3] = [
    ("align.lua", include_str!("../../../eshvi/plugins/align.lua")),
    ("comment.lua", include_str!("../../../eshvi/plugins/comment.lua")),
    ("sort.lua", include_str!("../../../eshvi/plugins/sort.lua")),
];

/// A folder that goes away with the test.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("eshvi-engine-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("work")).unwrap();
        Folder(path.canonicalize().unwrap())
    }

    pub fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join("work").join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("work").join(name)).unwrap()
    }

    /// The recovery copies there are.
    pub fn copies(&self) -> usize {
        let folders = std::fs::read_dir(self.0.join("recovery")).into_iter().flatten().flatten().filter(|e| e.path().is_dir());
        folders.map(|f| std::fs::read_dir(f.path()).unwrap().count()).sum()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An engine, with what it said last of each kind.
pub struct App {
    pub engine: Engine,
    pub languages: Arc<ed_syntax::Languages>,
    pub frame: Option<Frame>,
    pub tabs: Vec<Tab>,
    pub line: Option<CommandLine>,
    pub names: Option<Names>,
    /// Everything else, in order.
    pub news: Vec<Event>,
}

impl App {
    pub fn new(folder: &Folder) -> App {
        App::with(folder, Box::new(Cells), Box::new(|| {}))
    }

    pub fn with(folder: &Folder, layout: Box<dyn Layout>, wake: Box<dyn Fn() + Send>) -> App {
        let languages = Arc::new(ed_syntax::Languages::new(folder.0.join("grammars"), folder.0.join("languages")));
        let engine = Engine::start(Start {
            folder: folder.0.join("work"),
            recovery: folder.0.join("recovery"),
            files: folder.0.join("files.json"),
            logs: folder.0.join("logs"),
            shipped: &SHIPPED,
            plugins: folder.0.join("plugins"),
            macros: folder.0.join("macros"),
            snippets: folder.0.join("snippets"),
            clipboard: Box::new(Private::default()),
            layout,
            languages: languages.clone(),
            wake,
        });
        App { engine, languages, frame: None, tabs: Vec::new(), line: None, names: None, news: Vec::new() }
    }

    pub fn hear(&mut self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Frame(frame) => self.frame = Some(frame),
                Event::Tabs(tabs) => self.tabs = tabs,
                Event::CommandLine(line) => self.line = line,
                Event::Names(names) => self.names = Some(names),
                event => self.news.push(event),
            }
        }
    }

    pub fn until(&mut self, what: &str, mut done: impl FnMut(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < end, "never: {what}; {:?} {:?}", self.news, self.text());
            let events = self.engine.wait(Duration::from_millis(50));
            self.hear(events);
        }
    }

    /// Send a command, and wait until it is done.
    pub fn send(&mut self, command: Command) {
        self.engine.send(command);
        self.settle();
    }

    /// Everything sent so far is done: a `:` command that says something is through.
    pub fn settle(&mut self) {
        self.engine.send(Command::Configure { set: vec!["there".into()], keymaps: vec![] });
        let mark = Event::Message { error: true, text: "There is no option there".into() };
        self.until("settled", |a| a.news.contains(&mark) || a.news.contains(&Event::Exited));
        self.news.retain(|e| *e != mark);
    }

    pub fn keys(&mut self, keys: &str) {
        self.send(Command::Keys(keys.into()));
    }

    pub fn open(&mut self, path: &Path) {
        self.send(Command::Open { path: path.into(), at: None, beside: None });
    }

    pub fn view(&self) -> &ViewFrame {
        let frame = self.frame.as_ref().unwrap();
        frame.views.iter().find(|v| v.view == frame.active).unwrap()
    }

    pub fn text(&self) -> String {
        if self.frame.is_none() {
            return String::new();
        }
        self.view().lines.iter().map(|l| &*l.text).collect::<Vec<_>>().join("\n")
    }

    /// The names on a line that aren't of the editor, with their text.
    pub fn names(&self, line: usize) -> Vec<(String, String)> {
        let Some(line) = self.frame.as_ref().and_then(|_| self.view().lines.iter().find(|l| l.number == line as u32)) else { return Vec::new() };
        let syntax = line.spans.iter().filter(|s| !["selection", "search"].contains(&s.name.split('.').next().unwrap()));
        syntax.map(|s| (line.text[s.start as usize..s.end as usize].to_owned(), s.name.to_string())).collect()
    }

    #[track_caller]
    pub fn colored(&mut self, line: usize, text: &str, name: &str) {
        self.until(&format!("{text} is {name}"), |a| a.names(line).contains(&(text.into(), name.into())));
    }

    /// The messages since the last time.
    pub fn said(&mut self) -> String {
        let (messages, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.news).into_iter().partition(|e| matches!(e, Event::Message { .. } | Event::Place(_)));
        self.news = rest;
        let texts = messages.into_iter().filter_map(|e| if let Event::Message { text, .. } | Event::Place(text) = e { Some(text) } else { None });
        texts.collect::<Vec<_>>().join("\n")
    }
}
