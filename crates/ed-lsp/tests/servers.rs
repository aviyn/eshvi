//! `Servers` with the fake server (`src/fake.rs`): slow answers, crashes, and what is said of
//! older texts.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ed_lsp::{fake, Answer, Config, News, Question, Servers};
use ed_proto::{Edit, FileId, Hint, Pos, Running, Span};
use ropey::Rope;
use serde_json::json;

#[test]
fn fake_server() {
    fake::serve_if_asked();
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("eshvi-lsp-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("work/src")).unwrap();
        Folder(path.canonicalize().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The servers, with files whose text is kept beside them.
struct Editor {
    folder: Folder,
    servers: Servers,
    files: Vec<(String, u64)>,
    news: Vec<News>,
}

fn server(name: &str, env: &[(&str, &str)]) -> Config {
    Config { name: name.into(), cmd: fake::command(), filetypes: vec!["fake".into()], root_markers: vec![".root".into()], env: fake::env(env), ..Config::default() }
}

impl Editor {
    fn new(configs: Vec<Config>, texts: &[&str]) -> Editor {
        let folder = Folder::new();
        let mut servers = Servers::new(folder.0.join("logs"), || {});
        servers.configure(configs);
        let mut editor = Editor { folder, servers, files: Vec::new(), news: Vec::new() };
        texts.iter().for_each(|t| editor.open(t));
        editor
    }

    /// With one server, which is running.
    fn one(env: &[(&str, &str)], text: &str) -> Editor {
        let mut editor = Editor::new(vec![server("fake", env)], &[text]);
        editor.until("it runs", |e| e.servers.can(FileId(0), "hoverProvider"));
        editor
    }

    fn path(&self, file: usize) -> PathBuf {
        self.folder.0.join(format!("work/src/{file}.fake"))
    }

    fn open(&mut self, text: &str) {
        let file = self.files.len();
        std::fs::write(self.path(file), format!("{text}\n")).unwrap();
        self.files.push((text.to_owned(), 0));
        self.servers.open(FileId(file as u32), &self.path(file), "fake", &self.folder.0.join("work"), 0, Rope::from_str(text));
    }

    /// Replace the first `old` in a file.
    fn change(&mut self, file: usize, old: &str, new: &str) {
        let (text, version) = &mut self.files[file];
        let at = text.find(old).unwrap();
        let place = |text: &str, at: usize| {
            let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
            Pos::new(text[..at].matches('\n').count() as u32, (at - start) as u32)
        };
        let (start, old_end) = (place(text, at), place(text, at + old.len()));
        text.replace_range(at..at + old.len(), new);
        *version += 1;
        let edit = Edit { start, old_end, new_end: place(text, at + new.len()), at, removed: old.into(), inserted: new.into() };
        self.servers.edited(FileId(file as u32), *version, &[edit]);
    }

    #[track_caller]
    fn until(&mut self, what: &str, done: impl Fn(&Editor) -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < end, "never: {what}; {:?}\n{}", self.news, self.servers.info(FileId(0)));
            self.servers.flush();
            let news = self.servers.hear();
            self.news.extend(news);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// All answers to a question, and whether the last one is stale.
    #[track_caller]
    fn answers(&mut self, ask: u64) -> (Vec<Answer>, bool) {
        let of = |n: &News| matches!(n, News::Answer { ask: a, .. } if *a == ask);
        self.until("an answer", |e| e.news.iter().any(|n| of(n) && matches!(n, News::Answer { last: true, .. })));
        let mut out = (Vec::new(), false);
        for news in &self.news {
            if let News::Answer { ask: a, answer, stale, .. } = news {
                if *a == ask {
                    out.0.push(answer.clone());
                    out.1 = *stale;
                }
            }
        }
        out
    }

    #[track_caller]
    fn ask(&mut self, question: Question) -> Answer {
        let ask = self.servers.ask(FileId(0), &question).unwrap();
        self.answers(ask).0.pop().unwrap()
    }

    /// The hover for the first `word` in the first file.
    #[track_caller]
    fn hover(&mut self, word: &str) -> String {
        let at = self.at(word);
        match self.ask(Question::Hover(at)) {
            Answer::Hover { text, .. } => text,
            other => format!("{other:?}"),
        }
    }

    fn at(&self, word: &str) -> Pos {
        let text = &self.files[0].0;
        let at = text.find(word).unwrap();
        Pos::new(text[..at].matches('\n').count() as u32, (at - text[..at].rfind('\n').map_or(0, |n| n + 1)) as u32)
    }

    fn wrong(&self, file: usize) -> Vec<(u32, u32, u32)> {
        self.servers.diagnostics(FileId(file as u32)).iter().map(|d| (d.start.line, d.start.byte, d.end.byte)).collect()
    }

    fn messages(&self) -> Vec<&str> {
        self.news.iter().filter_map(|n| if let News::Message { text, .. } = n { Some(&**text) } else { None }).collect()
    }
}

#[test]
fn it_has_the_text_as_it_is_typed() {
    for env in [&[][..], &[("FAKE_UTF16", "1")], &[("FAKE_FULL", "1")]] {
        let mut e = Editor::one(env, "é😀 text\nlast");
        for (old, new) in [("é😀", "😀é\nü😀"), (" text", "x\n\n text"), ("last", ""), ("ü😀x\n", "😀"), ("é", "")] {
            e.change(0, old, new);
        }
        let is = format!("{:?}", e.files[0].0.clone() + "\n");
        assert_eq!(e.hover("text"), is, "{env:?}");
        // Many at once.
        for n in 0..700 {
            e.change(0, " text", &format!("{n}é text"));
        }
        let is = format!("{:?}", e.files[0].0.clone() + "\n");
        assert_eq!(e.hover("text"), is, "{env:?}");
    }
}

#[test]
fn what_is_wrong_stays_with_its_text() {
    let mut e = Editor::one(&[("FAKE_UTF16", "1")], "é wrong\nodd late\n");
    // It only says so after a change, of the text before that.
    e.change(0, "é", "é😀 ");
    e.until("it says what was wrong", |e| !e.wrong(0).is_empty());
    assert_eq!(e.wrong(0), [(0, 8, 13), (1, 0, 3)]);
    // And without it saying anything.
    e.change(0, "é", "\n");
    e.change(0, "wrong", "wro ng");
    assert_eq!(e.wrong(0), [(1, 6, 12), (2, 0, 3)]);
    e.change(0, "wro ng", "");
    assert_eq!(e.wrong(0)[0], (1, 6, 6));
    let problems = e.servers.problems();
    assert_eq!((problems[0].path.clone(), problems[0].errors, problems[0].warnings), (e.path(0), 1, 1));
    e.change(0, "late", "");
    e.change(0, "odd", "even");
    e.until("nothing is", |e| e.servers.problems().is_empty());
    assert_eq!(e.wrong(0), []);
}

#[test]
fn an_answer_about_an_older_text_is_moved_along() {
    let mut e = Editor::one(&[("FAKE_SLOW", "100")], "one\ndef two\nx");
    let ask = e.servers.ask(FileId(0), &Question::Symbols).unwrap();
    e.change(0, "one", "a\nb");
    let (answers, stale) = e.answers(ask);
    let [Answer::Symbols(symbols)] = &answers[..] else { panic!("{answers:?}") };
    assert!(stale);
    assert_eq!((&*symbols[0].name, symbols[0].at, symbols[0].start), ("two", Pos::new(2, 4), Pos::new(2, 0)));
    // Only the last of several is answered.
    let first = e.servers.ask(FileId(0), &Question::Symbols).unwrap();
    let ask = e.servers.ask(FileId(0), &Question::Symbols).unwrap();
    assert!(!e.answers(ask).1);
    assert!(!e.news.iter().any(|n| matches!(n, News::Answer { ask, .. } if *ask == first)));
}

#[test]
fn a_server_that_ends_is_started_again_three_times() {
    let mut e = Editor::one(&[], "crash wrong text");
    for times in 1..=3 {
        e.until("it says what is wrong", |e| !e.wrong(0).is_empty());
        assert_eq!(e.hover("crash"), "Nothing(None)");
        assert_eq!(e.wrong(0), []);
        assert_eq!(e.messages(), vec!["fake ended by itself, and is started again"; times]);
        e.change(0, "text", "x text");
        e.until("it runs again", |e| e.servers.can(FileId(0), "hoverProvider"));
        // (With the text as it is now.)
        let is = format!("{:?}", e.files[0].0.clone() + "\n");
        assert_eq!(e.hover("text"), is);
    }
    e.hover("crash");
    assert!(e.messages().last().unwrap().starts_with("fake stays off: it ended 4 times"));
    assert_eq!(e.servers.next(), None);
    let why = e.servers.ask(FileId(0), &Question::Hover(Pos::default())).unwrap_err();
    assert!(why.starts_with("fake isn't running: it ended 4 times"), "{why}");
    let log = std::fs::read_to_string(e.servers.log_path(FileId(0)).unwrap()).unwrap();
    assert!(log.contains("[eshvi] ended: exit status: 3"), "{log}");
    assert_eq!(e.servers.restart(Some(FileId(0))), 1);
    e.until("it runs again", |e| e.servers.can(FileId(0), "hoverProvider"));
}

#[test]
fn crashes_of_long_ago_dont_count() {
    let mut e = Editor::one(&[], "crash text");
    e.servers.well = Duration::ZERO;
    for _ in 0..5 {
        e.hover("crash");
        e.until("it runs again", |e| e.servers.can(FileId(0), "hoverProvider"));
    }
    assert!(!e.messages().iter().any(|m| m.contains("stays off")));
}

#[test]
fn several_servers_and_one_that_never_answers() {
    let mut e = Editor::new(vec![server("a", &[("FAKE_NAME", "a:")]), server("b", &[("FAKE_NAME", "b:"), ("FAKE_CANNOT", "hoverProvider")]), server("c", &[("FAKE_NAME", "c:"), ("FAKE_DEAF", "1")])], &["wrong"]);
    e.until("all run", |e| e.servers.info(FileId(0)).matches(": running").count() == 3);
    let ask = e.servers.ask(FileId(0), &Question::Hover(Pos::default())).unwrap();
    let started = Instant::now();
    let a = e.servers.able(FileId(0), "hoverProvider")[0].0;
    assert_eq!(e.answers(ask).0, [Answer::Hover { server: a, text: "a:**wrong**".into() }, Answer::Nothing(None)]);
    assert!(started.elapsed() < Duration::from_secs(5));
    // In the order of the settings, whichever said it first.
    e.until("all said it", |e| e.wrong(0).len() == 3);
    let said: Vec<_> = e.servers.diagnostics(FileId(0)).into_iter().map(|d| d.message).collect();
    assert_eq!(said, ["a:wrong is wrong", "b:wrong is wrong", "c:wrong is wrong"]);
    // Only one of them changes the text.
    let ask = e.servers.ask(FileId(0), &Question::Format { columns: 4, spaces: true }).unwrap();
    assert_eq!(e.answers(ask).0.len(), 1);
}

#[test]
fn servers_come_and_go_with_the_settings() {
    let mut e = Editor::new(vec![], &["heard settings text"]);
    let why = e.servers.ask(FileId(0), &Question::Symbols).unwrap_err();
    assert!(why.starts_with("There is no language server for fake"), "{why}");
    let with = Config { settings: Some(json!({ "fake": { "greeting": "hello" } })), ..server("fake", &[]) };
    e.servers.configure(vec![with.clone()]);
    assert!(e.servers.ask(FileId(0), &Question::Symbols).unwrap_err().contains("still starting"));
    e.until("it runs", |e| e.servers.can(FileId(0), "hoverProvider"));
    // (It asks for them once it runs.)
    let end = Instant::now() + Duration::from_secs(10);
    while e.hover("settings") != "\"hello\"" {
        assert!(Instant::now() < end, "it never got them");
    }
    e.servers.saved(FileId(0));
    assert_eq!(e.hover("heard"), "initialized workspace/didChangeConfiguration textDocument/didOpen textDocument/didSave");
    // The same settings leave it alone.
    e.servers.configure(vec![with]);
    assert!(e.servers.can(FileId(0), "hoverProvider"));
    e.servers.configure(vec![Config { cmd: vec!["no-such-program".into()], ..server("other", &[]) }]);
    e.until("it is said", |e| e.messages() == ["other isn't started: there is no program no-such-program"]);
    e.servers.configure(vec![server("fake", &[("FAKE_REFUSES", "not today")])]);
    e.until("it is said", |e| e.messages().last() == Some(&"fake isn't running: not today"));
}

#[test]
fn one_server_for_each_project() {
    let mut e = Editor::new(vec![server("fake", &[])], &["text"]);
    let folders = ["work/src", "work"].map(|f| e.folder.0.join(f));
    assert!(e.servers.info(FileId(0)).contains(&format!("in {} with 1 open file", folders[1].display())), "without a marker it is the window's folder");
    std::fs::write(folders[0].join(".root"), "").unwrap();
    e.open("text");
    assert!(e.servers.info(FileId(1)).contains(&format!("in {} with 1 open file, this one too", folders[0].display())), "{}", e.servers.info(FileId(1)));
    e.open("text");
    assert!(e.servers.info(FileId(1)).contains(&format!("in {} with 2 open files", folders[0].display())));
    e.servers.close(FileId(2));
    assert!(e.servers.info(FileId(1)).contains(&format!("in {} with 1 open file, this one too", folders[0].display())));
}

#[test]
fn places_names_and_changes() {
    let mut e = Editor::one(&[("FAKE_UTF16", "1")], "😀 def two\nuse two");
    std::fs::write(e.folder.0.join("work/src/x.fake"), "é two\n").unwrap();
    let at = e.at("two");
    let Answer::Places(places) = e.ask(Question::References(at)) else { panic!() };
    let places: Vec<_> = places.iter().map(|p| (p.path.file_name().unwrap().to_str().unwrap(), p.start, p.end.byte, &*p.line)).collect();
    assert_eq!(places, [("0.fake", Pos::new(0, 9), 12, "😀 def two"), ("0.fake", Pos::new(1, 4), 7, "use two"), ("x.fake", Pos::new(0, 3), 6, "é two")]);
    let Answer::Places(places) = e.ask(Question::Definition(Pos::new(1, 5))) else { panic!() };
    assert_eq!(places.iter().map(|p| p.start).collect::<Vec<_>>(), [Pos::new(0, 9)]);
    let Answer::Renamed(changes) = e.ask(Question::Rename(at, "2".into())) else { panic!() };
    assert_eq!(changes.iter().map(|(p, c)| (p.file_name().unwrap().to_str().unwrap(), c.len())).collect::<Vec<_>>(), [("0.fake", 2), ("x.fake", 1)]);
    assert_eq!(e.ask(Question::Rename(at, "bad".into())), Answer::Nothing(Some("fake: bad is no name".into())));
    let Answer::ProjectSymbols(found) = e.ask(Question::ProjectSymbols("tw".into())) else { panic!() };
    assert_eq!((&*found[0].1, found[0].2, &*found[0].3, found[0].0.start), ("two", "Function", "fake", Pos::new(0, 9)));
}

#[test]
fn completions_and_the_rest_of_them() {
    let mut e = Editor::one(&[("FAKE_SLOW", "60")], "a fo.x");
    let ask = e.servers.ask(FileId(0), &Question::Complete { at: Pos::new(0, 4), typed: None }).unwrap();
    e.change(0, "fo", "for");
    let Answer::Completion { server, items, more: false } = e.answers(ask).0.pop().unwrap() else { panic!() };
    assert_eq!(items.iter().map(|i| (&*i.label, i.start, i.after)).take(2).collect::<Vec<_>>(), [("format", Some(Pos::new(0, 2)), 0), ("formula", Some(Pos::new(0, 2)), 0)]);
    let ask = e.servers.resolve(server, FileId(0), Pos::new(0, 5), &items[2]).unwrap();
    let Answer::Item(item) = e.answers(ask).0.pop().unwrap() else { panic!() };
    assert!(item.docs.ends_with("About **imported**"), "{}", item.docs);
    assert_eq!(item.more, [(Pos::default()..Pos::default(), "import imported\n".to_owned())]);
    assert_eq!(e.servers.triggers(FileId(0), "signatureHelpProvider"), "(,");
}

#[test]
fn what_they_work_on_and_say() {
    let mut e = Editor::one(&[], "work done tell");
    e.hover("work");
    let now = e.servers.progress();
    assert_eq!((now.len(), &*now[0].server, &*now[0].task, now[0].percent), (1, "fake", "Working", Some(40)));
    assert!(e.servers.info(FileId(0)).contains("fake: running, Working 40%"));
    e.hover("done");
    assert_eq!(e.servers.progress(), []);
    e.hover("tell");
    assert_eq!(e.messages(), ["fake: told you"]);
}

#[test]
fn no_process_is_left() {
    let e = Editor::one(&[], "text");
    let id = std::process::id().to_string();
    let children = || String::from_utf8(std::process::Command::new("pgrep").args(["-P", &id, "-f", "fake_server"]).output().unwrap().stdout).unwrap().lines().count();
    let before = children();
    assert!(before > 0);
    drop(e);
    // (Other tests start and end theirs meanwhile.)
    let end = Instant::now() + Duration::from_secs(20);
    while children() >= before && children() > 0 {
        assert!(Instant::now() < end, "{before} and still {}", children());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_server_is_asked_for_what_is_not_known_here() {
    let mut e = Editor::one(&[("FAKE_UTF16", "1")], "one\n😀two");
    let commands = ["echo", "show", "fail", "stamp"].map(String::from).to_vec();
    assert_eq!(e.servers.running(), [Running { name: "fake one".into(), root: e.folder.0.join("work"), commands, utf8: false }]);
    let uri = ed_lsp::uri::of(&e.path(0));
    let ask = |e: &mut Editor, command: &str, arguments, at| {
        let ask = e.servers.ask_server("fake one", "workspace/executeCommand", json!({ "command": command, "arguments": arguments }), FileId(0), at).unwrap();
        e.answers(ask).0.pop().unwrap()
    };
    // With the place as the server counts.
    let answer = ask(&mut e, "echo", json!([{ "more": 1 }]), Some(Pos::new(1, 4)));
    assert_eq!(answer, Answer::Other(Ok(json!([{ "more": 1, "textDocument": { "uri": uri }, "position": { "line": 1, "character": 2 } }]))));
    assert_eq!(ask(&mut e, "nothing", json!([]), None), Answer::Other(Err("no command nothing".into())));
    assert_eq!(e.servers.ask_server("fake", "x", json!({}), FileId(0), None), Err("fake isn't running".into()));
    // What it says and wants by itself.
    ask(&mut e, "show", json!([uri]), None);
    let shown = |n: &News| matches!(n, News::Show(at) if at.start == Pos::new(1, 4) && at.line == "😀two");
    let said = News::Said { server: "fake one".into(), method: "fake/shown".into(), params: json!({ "what": uri }) };
    e.until("it says so", |e| e.news.iter().any(shown) && e.news.contains(&said));
}

#[test]
fn actions_edits_and_commands() {
    let mut e = Editor::one(&[("FAKE_UTF16", "1")], "one\n😀 wrong two");
    e.until("it is wrong", |e| !e.wrong(0).is_empty());
    // (What is wrong is where it is by now.)
    e.change(0, "one", "one more");
    e.change(0, "😀", "😀😀");
    let part = e.at("wrong")..e.at("two");
    let Answer::Actions(all) = e.ask(Question::Actions(part.start..Pos::new(1, 17))) else { panic!() };
    assert_eq!(all.iter().map(|a| (&*a.title, &*a.kind, a.preferred)).collect::<Vec<_>>(), [
        ("Swap", "refactor.rewrite", false),
        ("Put it right", "quickfix", true),
        ("Stamp all files", "", false),
        ("Fail", "source", false),
    ]);
    let path = e.path(0);
    let choose = |e: &mut Editor, n: usize| {
        let ask = e.servers.choose(FileId(0), &all[n]).unwrap();
        e.answers(ask).0.pop().unwrap()
    };
    let change = |to: Pos, new: &str| vec![(path.clone(), vec![(part.start..to, new.to_owned())])];
    assert_eq!(choose(&mut e, 0), Answer::Action { changes: change(Pos::new(1, 17), "tw wrong"), command: None });
    assert_eq!(choose(&mut e, 1), Answer::Action { changes: change(Pos::new(1, 14), "right"), command: None });
    let Answer::Action { changes, command: Some(fail) } = choose(&mut e, 3) else { panic!() };
    assert!(changes.is_empty());
    let ask = e.servers.run_command(&all[3], &fail).unwrap();
    assert_eq!(e.answers(ask).0, [Answer::Other(Err("no command fail".into()))]);
    // One that wants the changes itself, and hears of it.
    let Answer::Action { command: Some(stamp), .. } = choose(&mut e, 2) else { panic!() };
    e.servers.run_command(&all[2], &stamp).unwrap();
    e.until("it wants them", |e| e.news.iter().any(|n| matches!(n, News::Change { .. })));
    let (by, changes) = e.news.iter().find_map(|n| if let News::Change { by, changes } = n { Some((by.clone(), changes.clone())) } else { None }).unwrap();
    assert_eq!(changes, [(path.clone(), vec![(Pos::default()..Pos::default(), "stamp\n".to_owned())])]);
    e.servers.changed(&by, Err("no".into()));
    e.change(0, "one more", "heard");
    assert!(e.hover("heard").contains(r#"{"applied":false,"failureReason":"no"}"#));
    // Those of a server that was started again are of no use.
    e.servers.restart(None);
    assert_eq!(e.servers.choose(FileId(0), &all[0]), Err("The language server was started again meanwhile".into()));
}

#[test]
fn hints_are_moved_along() {
    let mut e = Editor::one(&[("FAKE_UTF16", "1")], "😀 let a = f(1)\nlet b = 2");
    let ask = e.servers.ask(FileId(0), &Question::Hints(Pos::default()..Pos::new(0, 3))).unwrap();
    e.change(0, "😀", "😀😀");
    let (answers, stale) = e.answers(ask);
    let hint = |byte, text: &str, of_next| Hint { at: Pos::new(0, byte), text: text.into(), of_next };
    assert_eq!((answers, stale), (vec![Answer::Hints(vec![hint(14, ": fake", false), hint(19, "it: ", true)])], true));
}

#[test]
fn words_of_a_part_or_of_all() {
    for (env, both) in [(&[][..], true), (&[("FAKE_PART", "1")][..], false)] {
        let mut e = Editor::one(env, "class\nmethod\nx class");
        let span = |line: u32, start, end, name: &str| (line, Span { start, end, name: name.into() });
        let ask = e.servers.ask(FileId(0), &Question::Tokens(None)).unwrap();
        e.change(0, "method", "a method");
        let (answers, stale) = e.answers(ask);
        let [Answer::Tokens { lines, words, since, .. }] = &answers[..] else { panic!("{answers:?}") };
        assert_eq!((lines.clone(), since.len(), stale), (0..3, 1, true));
        assert_eq!(*words, [span(0, 0, 5, "type"), span(1, 0, 6, "function.method"), span(2, 2, 7, "type")], "{both}");
        let Answer::Tokens { lines, words, since, .. } = e.ask(Question::Tokens(Some(Pos::new(1, 0)..Pos::new(1, 8)))) else { panic!() };
        assert_eq!((lines, words, since.len()), (1..2, vec![span(1, 2, 8, "function.method")], 0));
    }
}

#[test]
fn a_server_that_needs_a_project_starts_only_in_one() {
    let config = || Config { needs_root: true, ..server("fake", &[]) };
    let mut e = Editor::new(vec![config()], &["one"]);
    assert!(e.servers.info(FileId(0)).contains("not needed yet"), "{}", e.servers.info(FileId(0)));
    std::fs::write(e.folder.0.join("work/.root"), "").unwrap();
    e.open("two");
    e.until("it runs", |e| e.servers.can(FileId(1), "hoverProvider"));
}
