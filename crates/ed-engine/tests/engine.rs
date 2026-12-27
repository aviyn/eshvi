//! The engine without a window: files, recovery copies and what it tells.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_engine::{Cells, Engine, Private, Start};
use ed_proto::*;
use ed_syntax::{Added, Indent};

/// A folder that goes away with the test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("eshvi-engine-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("work")).unwrap();
        Folder(path.canonicalize().unwrap())
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join("work").join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join("work").join(name)).unwrap()
    }

    /// The recovery copies there are.
    fn copies(&self) -> usize {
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
struct App {
    engine: Engine,
    languages: Arc<ed_syntax::Languages>,
    frame: Option<Frame>,
    tabs: Vec<Tab>,
    line: Option<CommandLine>,
    /// Everything else, in order.
    news: Vec<Event>,
}

impl App {
    fn new(folder: &Folder) -> App {
        let languages = Arc::new(ed_syntax::Languages::new(folder.0.join("grammars"), folder.0.join("languages")));
        let engine = Engine::start(Start {
            folder: folder.0.join("work"),
            recovery: folder.0.join("recovery"),
            clipboard: Box::new(Private::default()),
            layout: Box::new(Cells),
            languages: languages.clone(),
            wake: Box::new(|| {}),
        });
        App { engine, languages, frame: None, tabs: Vec::new(), line: None, news: Vec::new() }
    }

    fn hear(&mut self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Frame(frame) => self.frame = Some(frame),
                Event::Tabs(tabs) => self.tabs = tabs,
                Event::CommandLine(line) => self.line = line,
                event => self.news.push(event),
            }
        }
    }

    fn until(&mut self, what: &str, mut done: impl FnMut(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < end, "never: {what}; {:?} {:?}", self.news, self.text());
            let events = self.engine.wait(Duration::from_millis(50));
            self.hear(events);
        }
    }

    /// Send a command, and wait until it is done.
    fn send(&mut self, command: Command) {
        self.engine.send(command);
        self.settle();
    }

    /// Everything sent so far is done: a `:` command that says something is through.
    fn settle(&mut self) {
        self.engine.send(Command::Configure { set: vec!["there".into()], keymaps: vec![] });
        let mark = Event::Message { error: true, text: "init.lua: There is no option there".into() };
        self.until("settled", |a| a.news.contains(&mark) || a.news.contains(&Event::Exited));
        self.news.retain(|e| *e != mark);
    }

    fn keys(&mut self, keys: &str) {
        self.send(Command::Keys(keys.into()));
    }

    fn open(&mut self, path: &Path) {
        self.send(Command::Open { path: path.into(), at: None, beside: None });
    }

    fn view(&self) -> &ViewFrame {
        let frame = self.frame.as_ref().unwrap();
        frame.views.iter().find(|v| v.view == frame.active).unwrap()
    }

    fn text(&self) -> String {
        if self.frame.is_none() {
            return String::new();
        }
        self.view().lines.iter().map(|l| &*l.text).collect::<Vec<_>>().join("\n")
    }

    /// The names on a line that aren't of the editor, with their text.
    fn names(&self, line: usize) -> Vec<(String, String)> {
        let Some(line) = self.frame.as_ref().and_then(|_| self.view().lines.iter().find(|l| l.number == line as u32)) else { return Vec::new() };
        let syntax = line.spans.iter().filter(|s| !["selection", "search"].contains(&s.name.split('.').next().unwrap()));
        syntax.map(|s| (line.text[s.start as usize..s.end as usize].to_owned(), s.name.to_string())).collect()
    }

    #[track_caller]
    fn colored(&mut self, line: usize, text: &str, name: &str) {
        self.until(&format!("{text} is {name}"), |a| a.names(line).contains(&(text.into(), name.into())));
    }

    fn said(&mut self) -> String {
        let texts = std::mem::take(&mut self.news).into_iter().filter_map(|e| if let Event::Message { text, .. } = e { Some(text) } else { None });
        texts.collect::<Vec<_>>().join("\n")
    }
}

#[test]
fn a_file_is_opened_edited_and_saved() {
    let folder = Folder::new();
    let path = folder.file("a.txt", "one\r\ntwo\r\n");
    #[cfg(unix)]
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o750)).unwrap();
    let mut app = App::new(&folder);
    app.open(Path::new("a.txt"));
    assert_eq!((app.text(), app.tabs.len(), app.tabs[0].path.clone()), ("one\ntwo".into(), 1, Some(path.clone())));
    app.keys("jcwthree<Esc>");
    assert!(app.tabs[0].modified && folder.read("a.txt") == "one\r\ntwo\r\n");
    app.send(Command::Do(Do::Save));
    assert_eq!(folder.read("a.txt"), "one\r\nthree\r\n");
    assert!(!app.tabs[0].modified && app.news.contains(&Event::Saved(path.clone())), "{:?}", app.news);
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&path.metadata().unwrap().permissions()) & 0o777, 0o750);
    // By another name it is the same file.
    app.open(&folder.0.join("work/../work/./a.txt"));
    assert_eq!(app.tabs.len(), 1);
}

#[test]
fn names_for_new_files() {
    let folder = Folder::new();
    folder.file("there", "x\n");
    let mut app = App::new(&folder);
    app.keys("ihello<Esc>:w<CR>");
    assert!(app.said().contains("no name yet"));
    app.keys(":w there<CR>");
    assert!(app.said().contains("there exists already"));
    app.keys(":w new<CR>");
    assert_eq!((folder.read("new"), app.tabs[0].modified), ("hello\n".into(), false));
    app.keys(":w copy<CR>");
    assert_eq!((app.said(), app.tabs[0].path.clone()), ("Written to copy".into(), Some(folder.0.join("work/new"))));
    app.send(Command::SaveAs("other".into()));
    assert_eq!((folder.read("other"), app.tabs[0].path.clone()), ("hello\n".into(), Some(folder.0.join("work/other"))));
    app.send(Command::SaveAs("no/such/folder".into()));
    assert_eq!((app.said(), app.tabs[0].path.clone()), ("no/such/folder wasn't saved: its folder doesn't exist".into(), Some(folder.0.join("work/other"))));
    // One that isn't there yet.
    app.keys(":e brand-new<CR>ix<Esc>:w<CR>");
    assert_eq!(folder.read("brand-new"), "x\n");
}

#[test]
fn what_cant_be_opened() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("work/binary"), [0xff, 0xfe, 0]).unwrap();
    let mut app = App::new(&folder);
    app.open(Path::new("binary"));
    assert!(app.said().contains("binary can't be opened: it isn't text in UTF-8"));
    app.open(Path::new("."));
    assert!(app.said().contains("it is a folder"));
    assert!(app.tabs[0].path.is_none());
}

#[test]
fn changes_by_others() {
    let folder = Folder::new();
    let path = folder.file("a", "one\n");
    let mut app = App::new(&folder);
    app.open(&path);
    folder.file("a", "one\nmore\n");
    app.send(Command::CheckFiles);
    assert_eq!((app.text(), app.tabs[0].modified), ("one\nmore".into(), false));
    app.keys("x");
    folder.file("a", "others\n");
    app.send(Command::CheckFiles);
    assert!(app.said().contains("a was changed on disk, and here too"));
    app.send(Command::CheckFiles);
    assert_eq!(app.said(), "");
    app.keys(":w<CR>");
    assert!(app.said().contains("a was changed on disk since it was read"));
    assert_eq!(folder.read("a"), "others\n");
    app.keys(":w!<CR>");
    assert_eq!(folder.read("a"), "ne\nmore\n");
    app.keys("x");
    folder.file("a", "again\n");
    app.keys(":e!<CR>");
    assert_eq!((app.text(), app.tabs[0].modified), ("again".into(), false));
    std::fs::remove_file(&path).unwrap();
    app.send(Command::CheckFiles);
    assert!(app.said().contains("a isn't on disk any more"));
    app.keys(":w<CR>");
    assert_eq!(folder.read("a"), "again\n");
}

#[test]
fn unsaved_text_comes_back_after_a_crash() {
    let folder = Folder::new();
    let path = folder.file("a", "one\n");
    let mut app = App::new(&folder);
    app.open(&path);
    app.keys("itwo <Esc>");
    app.send(Command::Do(Do::New));
    app.keys("inameless<Esc>");
    assert_eq!(folder.copies(), 0);
    app.until("the copies", |_| folder.copies() == 2);
    // (An engine that nobody told to quit leaves what a crash would.)
    drop(app);
    assert_eq!((folder.copies(), folder.read("a")), (2, "one\n".into()));

    let mut app = App::new(&folder);
    app.settle();
    let nameless = app.tabs[0].file;
    assert!(app.news.iter().any(|e| matches!(e, Event::RecoveryFound { file, name, .. } if *file == nameless && name == "A file without a name")), "{:?}", app.news);
    assert!(app.said().contains("unsaved text from before Eshvi ended. Open the file to restore it:\na"));
    app.send(Command::Recover { file: nameless, restore: true });
    assert_eq!((app.text(), app.tabs[0].modified), ("nameless".into(), true));
    app.open(&path);
    let file = app.view().file;
    assert!(app.news.iter().any(|e| matches!(e, Event::RecoveryFound { file: f, name, changed: false, .. } if *f == file && name == "a")));
    assert_eq!(app.text(), "one");
    app.send(Command::Recover { file, restore: true });
    assert_eq!(app.text(), "two one");
    // It is a change like others, and there is a copy of it.
    assert_eq!(folder.copies(), 2);
    app.keys("u");
    assert_eq!(app.text(), "one");
    app.keys("<C-r>:w<CR>");
    assert_eq!((folder.read("a"), folder.copies()), ("two one\n".into(), 1));
    app.send(Command::Quit(Unsaved::Discard));
    assert!(app.news.contains(&Event::Exited));
    drop(app);
    assert_eq!(std::fs::read_dir(folder.0.join("recovery")).unwrap().count(), 0);
}

#[test]
fn recovery_when_the_file_changed_since() {
    let folder = Folder::new();
    let path = folder.file("a", "one\n");
    let mut app = App::new(&folder);
    app.open(&path);
    app.keys("x");
    drop(app);
    folder.file("a", "one and more\n");
    let mut app = App::new(&folder);
    app.open(&path);
    let file = app.view().file;
    assert!(app.news.iter().any(|e| matches!(e, Event::RecoveryFound { changed: true, .. })), "{:?}", app.news);
    app.send(Command::Recover { file, restore: false });
    assert_eq!((app.text(), folder.copies()), ("one and more".into(), 0));
}

/// A copy of an Eshvi that still runs is not what a crash left.
#[test]
fn another_running_eshvis_copies_are_left_alone() {
    let folder = Folder::new();
    let path = folder.file("a", "one\n");
    let mut first = App::new(&folder);
    first.open(&path);
    first.keys("x");
    first.until("the copy", |_| folder.copies() == 1);
    let mut second = App::new(&folder);
    second.open(&path);
    assert_eq!((second.news.len(), folder.copies()), (0, 1), "{:?}", second.news);
    // Undone, there is nothing to copy any more.
    first.keys("u");
    first.until("no copy", |_| folder.copies() == 0);
}

#[test]
fn closing_asks_about_what_is_unsaved() {
    let folder = Folder::new();
    let (a, b) = (folder.file("a", "one\n"), folder.file("b", "two\n"));
    let mut app = App::new(&folder);
    app.open(&a);
    app.open(&b);
    app.keys("x");
    let [fa, fb] = [app.tabs[0].file, app.tabs[1].file];
    app.send(Command::CloseTab { file: fa, unsaved: Unsaved::Ask });
    assert_eq!((app.tabs.len(), app.news.len()), (1, 0));
    app.send(Command::CloseTab { file: fb, unsaved: Unsaved::Ask });
    assert!(matches!(&app.news[..], [Event::Unsaved { files, closing: Some(f) }] if files.len() == 1 && *f == fb), "{:?}", app.news);
    app.news.clear();
    app.send(Command::Quit(Unsaved::Ask));
    assert!(matches!(&app.news[..], [Event::Unsaved { closing: None, .. }]), "{:?}", app.news);
    app.send(Command::Quit(Unsaved::Save));
    assert_eq!((folder.read("b"), app.news.contains(&Event::Exited)), ("wo\n".into(), true));
}

#[test]
fn keys_from_init_lua() {
    let folder = Folder::new();
    folder.file("a", "one two\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a"));
    let map = |keys: &str, to: &str| Keymap { modes: "n".into(), keys: keys.into(), to: to.into() };
    app.engine.send(Command::Configure { set: vec!["nu".into(), "ts=3".into()], keymaps: vec![map("<Space>f", ":PickFiles"), map("<Space>", "x")] });
    app.engine.send(Command::Keys("<Space>f".into()));
    app.until("the picker", |a| a.news.contains(&Event::PickFiles));
    assert!(app.view().number && app.view().tab == 3);
    // `<Space>` alone waits a while for the `f`.
    app.engine.send(Command::Keys("<Space>".into()));
    app.until("the space", |a| a.text() == "ne two");
}

#[test]
fn a_frame_has_what_is_on_the_screen() {
    let folder = Folder::new();
    folder.file("a", &(0..100).map(|n| format!("line {n} is one\n")).collect::<String>());
    let mut app = App::new(&folder);
    app.open(Path::new("a"));
    let view = app.view().view;
    app.send(Command::ViewSize { view, rows: 5, columns: 40 });
    app.keys("50Gzt/on");
    let v = app.view();
    assert_eq!((v.top_line, v.line_count, v.lines.len(), v.lines[0].number), (49, 100, 6, 49));
    let names = |l: &StyledLine| l.spans.iter().map(|s| (&l.text[s.start as usize..s.end as usize], &*s.name)).map(|(t, n)| format!("{t} {n}")).collect::<Vec<_>>();
    assert_eq!(names(&v.lines[0]), ["on search.match", "on search.current"]);
    assert_eq!(names(&v.lines[1]), ["on search.match"]);
    assert_eq!(app.line, Some(CommandLine { sign: '/', text: "on".into(), cursor: 2 }));
    assert_eq!(app.frame.as_ref().unwrap().mode, Mode::Line);
    app.keys("<Esc>v2l");
    assert_eq!((app.line.clone(), app.view().cursors[0].selection.map(|s| s.anchor.line)), (None, Some(49)));
    // Two splits, of which one is moved.
    app.keys("<Esc><C-w>v");
    let frame = app.frame.clone().unwrap();
    assert_eq!((frame.views.len(), frame.dividers.len()), (2, 1));
    let (new, old) = (frame.active, view);
    app.send(Command::MoveSplit { view: new, target: old, to: Place::Beside(Side::Down) });
    let frame = app.frame.clone().unwrap();
    assert!(!frame.dividers[0].across && frame.views[1].view == new);
    folder.file("b", "bee\n");
    app.send(Command::Open { path: "b".into(), at: None, beside: Some((old, Side::Right)) });
    let frame = app.frame.clone().unwrap();
    assert_eq!((frame.views.len(), app.text()), (3, "bee".into()));
    // An open file in another split, and in a new one beside that.
    let bee = app.view().file;
    app.send(Command::ShowFile { file: bee, view: new, beside: None });
    let frame = app.frame.clone().unwrap();
    assert_eq!((frame.views.len(), frame.active, app.view().file), (3, new, bee));
    app.send(Command::ShowFile { file: bee, view: old, beside: Some(Side::Left) });
    let frame = app.frame.clone().unwrap();
    let area = |v: ViewId| frame.views.iter().find(|f| f.view == v).unwrap().area;
    assert_eq!((frame.views.len(), app.view().file, area(frame.active).x < area(old).x), (4, bee, true));
}

#[test]
fn text_is_colored_as_it_is_typed() {
    let folder = Folder::new();
    folder.file("a.rs", &format!("fn main() {{}}\n{}", "// more\n".repeat(200)));
    let mut app = App::new(&folder);
    app.open(Path::new("a.rs"));
    let view = app.view().view;
    app.send(Command::ViewSize { view, rows: 10, columns: 80 });
    app.colored(0, "fn", "keyword");
    assert_eq!(app.tabs[0].language.as_deref(), Some("rust"));
    app.keys("Oconst A: u8 = \"x\";<Esc>");
    app.colored(0, "const", "keyword");
    app.colored(0, "\"x\"", "string");
    app.colored(1, "fn", "keyword");
    // Undone, with a selection on top, and far below.
    app.keys("uv");
    app.colored(0, "fn", "keyword");
    assert_eq!(app.view().lines[0].spans.last().unwrap().name.as_ref(), SELECTION);
    app.keys("<Esc>G");
    app.colored(200, "// more", "comment");
    // The same file in two splits, at two places; and a file read again.
    app.keys("<C-w>vgg");
    app.colored(0, "fn", "keyword");
    let other = app.frame.as_ref().unwrap().views.iter().find(|v| v.view == view).unwrap();
    assert!(other.lines.iter().any(|l| l.number > 190 && l.spans.iter().any(|s| &*s.name == "comment")));
    folder.file("a.rs", "struct A;\n");
    app.send(Command::CheckFiles);
    app.colored(0, "struct", "keyword");
}

#[test]
fn a_files_language_goes_by_its_name() {
    let folder = Folder::new();
    folder.file("run", "#!/usr/bin/env python3\nreturn 1\n");
    folder.file("plain", "return 1\n");
    let mut app = App::new(&folder);
    app.open(Path::new("run"));
    app.colored(1, "return", "keyword");
    app.keys(":e plain<CR>i<Tab><Esc>");
    assert_eq!((app.view().lines[0].text.as_ref(), app.names(0)), ("\treturn 1", vec![]));
    // By its new name it is Python, which is indented by four spaces.
    app.send(Command::SaveAs("plain.py".into()));
    app.colored(0, "return", "keyword");
    app.keys("0C<Tab>");
    assert_eq!((app.text(), app.view().tab), ("    ".into(), 4));
    app.keys("<Esc>");
    // What `:set` says in it stays, and `init.lua` is for files whose language says nothing.
    app.keys(":set ts=2<CR>");
    assert_eq!(app.view().tab, 2);
    app.send(Command::Configure { set: vec!["ts=3".into()], keymaps: vec![] });
    assert_eq!(app.view().tab, 4);
    app.languages.add(vec![Added { name: "python".into(), indent: Some(Indent::Tab), ..Added::default() }]);
    app.send(Command::LanguagesChanged);
    assert_eq!(app.view().tab, 3);
    app.keys("0C<Tab>x<Esc>");
    assert_eq!(app.text(), "\tx");
    app.send(Command::SaveAs("plain.txt".into()));
    assert_eq!((app.view().tab, app.names(0)), (3, vec![]));
}

#[test]
fn a_file_is_colored_once_its_language_is_known() {
    let folder = Folder::new();
    folder.file("a.ml1", "return 1\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a.ml1"));
    assert_eq!((app.names(0), app.tabs[0].language.clone()), (vec![], None));
    app.languages.add(vec![Added { name: "python".into(), extensions: vec!["ml1".into()], ..Added::default() }]);
    app.send(Command::LanguagesChanged);
    app.colored(0, "return", "keyword");
    app.languages.add(vec![]);
    app.send(Command::LanguagesChanged);
    app.until("it is plain again", |a| a.names(0).is_empty());
}

#[test]
fn a_file_that_is_too_large_has_no_colors() {
    let folder = Folder::new();
    folder.file("a.json", &format!("[\n{}1]\n", "1,\n".repeat(4 << 20)));
    let mut app = App::new(&folder);
    app.open(Path::new("a.json"));
    assert_eq!(app.said(), "a.json has no colors: it is larger than 10 MB");
    assert_eq!(app.names(1), []);
    app.keys("ggx");
    assert_eq!(app.view().lines[0].text.as_ref(), "");
}
