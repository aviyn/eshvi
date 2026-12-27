//! The engine with language servers: the fake one (`ed-lsp/src/fake.rs`), which this program is
//! too.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{App, Folder};
use ed_lsp::fake;
use ed_proto::*;
use ed_syntax::Added;

#[test]
fn fake_server() {
    fake::serve_if_asked();
}

fn server(name: &str, env: &[(&str, &str)]) -> Server {
    Server { name: name.into(), cmd: fake::command(), filetypes: vec!["fake".into()], env: fake::env(env), ..Server::default() }
}

/// What the engine said last of what servers know.
fn last<T>(app: &App, of: impl Fn(&Event) -> Option<T>) -> Option<T> {
    app.news.iter().rev().find_map(of)
}

fn popup(app: &App) -> Option<Popup> {
    last(app, |e| if let Event::Popup(p) = e { Some(p.clone()) } else { None }).flatten()
}

fn hover(app: &App) -> Option<String> {
    popup(app).and_then(|p| if let About::Hover(text) = p.about { Some(text) } else { None })
}

fn menu(app: &App) -> Option<Completion> {
    last(app, |e| if let Event::Completion(c) = e { Some(c.clone()) } else { None }).flatten()
}

/// The items of the menu, the selected one with a `>`.
fn items(app: &App) -> String {
    let Some(menu) = menu(app) else { return String::new() };
    menu.items.iter().enumerate().map(|(i, item)| format!("{}{}", if i == menu.selected { ">" } else { "" }, item.label)).collect::<Vec<_>>().join(" ")
}

fn signature(app: &App) -> Option<(String, Option<usize>)> {
    let signatures = last(app, |e| if let Event::Signatures(s) = e { Some(s.clone()) } else { None }).flatten()?;
    let one = &signatures.list[signatures.active];
    Some((one.label.clone(), one.active))
}

fn picker(app: &App) -> Option<Picker> {
    last(app, |e| if let Event::Pick(p) = e { Some(p.clone()) } else { None })
}

fn message(app: &App, part: &str) -> bool {
    app.news.iter().any(|e| matches!(e, Event::Message { text, .. } if text.contains(part)))
}

fn cursor(app: &App) -> (u32, u32) {
    let pos = app.view().cursors[0].pos;
    (pos.line, pos.byte)
}

/// An engine with a file `a.fake`, and these servers for it, which run.
fn with(folder: &Folder, text: &str, servers: Vec<Server>) -> App {
    folder.file("a.fake", text);
    let mut app = App::new(folder);
    app.languages.add(vec![Added { name: "fake".into(), extensions: vec!["fake".into()], ..Added::default() }]);
    let count = servers.len();
    app.send(Command::LanguagesChanged);
    app.send(Command::Servers(servers));
    app.open(Path::new("a.fake"));
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        app.keys(":LspInfo<CR>");
        // (With none it says so at once.)
        if app.said().matches(": running").count() == count {
            break;
        }
        assert!(Instant::now() < end, "they don't run");
        std::thread::sleep(Duration::from_millis(5));
    }
    app.news.retain(|e| matches!(e, Event::Problems(_)));
    app
}

#[test]
fn hovers_until_the_next_key() {
    let folder = Folder::new();
    let mut app = with(&folder, "word nothing slow\n", vec![server("a", &[("FAKE_NAME", "a:")]), server("b", &[("FAKE_NAME", "b:")])]);
    app.keys("K");
    app.until("both answered", |a| hover(a).as_deref() == Some("a:**word**\n\n---\n\nb:**word**"));
    assert_eq!(popup(&app).unwrap().at, Pos::new(0, 0));
    app.keys("<Esc>");
    assert_eq!(popup(&app), None);
    app.keys("K");
    app.until("it is there again", |a| popup(a).is_some());
    app.send(Command::Scroll { view: app.view().view, lines: 1, columns: 0 });
    assert_eq!(popup(&app), None);
    app.keys("wK");
    app.until("it says so", |a| message(a, "Nothing is known about this"));
    // Who goes on doesn't get it any more.
    app.news.clear();
    app.keys("wK");
    app.keys("0");
    std::thread::sleep(Duration::from_millis(700));
    app.settle();
    assert_eq!((popup(&app), app.said()), (None, String::new()));
}

#[test]
fn without_a_server_it_is_said_why() {
    let folder = Folder::new();
    let mut app = with(&folder, "word\n", vec![]);
    app.keys("K");
    assert_eq!(app.said(), "There is no language server for fake (lsp.server in init.lua adds one)");
    app.keys(":LspLog<CR>:LspRestart<CR>:Rename<CR>");
    assert_eq!(app.said(), "No language server was started yet\nThere is no language server to restart for this file\nIt needs the new name (:Rename name)");
    app.send(Command::Servers(vec![Server { cmd: vec!["no-such-server".into()], ..server("none", &[]) }]));
    app.keys("K");
    assert_eq!(app.said(), "none isn't started: there is no program no-such-server\nnone isn't running: there is no program no-such-server");
}

#[test]
fn places_one_or_several() {
    let folder = Folder::new();
    folder.file("b.fake", "x\ndef one\ndef two\n");
    let mut app = with(&folder, "one two\n\ndef two\nnone\n", vec![server("a", &[]), server("b", &[])]);
    app.keys("gd");
    app.until("it goes there", |a| a.tabs.len() == 2 && a.text().starts_with("x\n"));
    assert_eq!(cursor(&app), (1, 4));
    app.keys("<C-o>");
    assert_eq!((app.text().as_str(), cursor(&app)), ("one two\n\ndef two\nnone", (0, 0)));
    app.keys("wgd");
    app.until("there is a choice", |a| picker(a).is_some());
    let choice = picker(&app).unwrap();
    assert_eq!((choice.title.as_str(), choice.live), ("Definitions", false));
    let path = |name: &str| folder.0.join("work").join(name);
    let place = |file: &str, line| PickerItem { path: path(file), pos: Pos::new(line, 4), what: Listed::Place { line: "def two".into(), start: 4, end: 7 } };
    assert_eq!(choice.items, [place("a.fake", 2), place("b.fake", 2)]);
    app.keys("Ggd");
    app.until("it says so", |a| message(a, "No definition found"));
    app.keys("gI");
    app.until("it says so", |a| message(a, "No implementation found"));
}

#[test]
fn problems() {
    let folder = Folder::new();
    folder.file("b.fake", "all is wrong\n");
    let mut app = with(&folder, "odd é wrong\nfine\nwrong\n", vec![server("a", &[])]);
    app.until("they are there", |a| a.view().lines[0].problem == Some(Severity::Error));
    assert_eq!(app.names(0), [("odd".into(), "diagnostic.warning".into()), ("wrong".into(), "diagnostic.error".into())]);
    assert_eq!((app.view().lines[1].problem, app.view().lines[2].problem), (None, Some(Severity::Error)));
    let of = |app: &App| last(app, |e| if let Event::Problems(p) = e { Some(p.iter().map(|p| (p.path.file_name().unwrap().to_str().unwrap().to_owned(), p.errors, p.warnings)).collect::<Vec<_>>()) } else { None });
    app.until("they are counted", |a| of(a) == Some(vec![("a.fake".into(), 2, 1)]));
    // All of them are only said to who wants to know, from when that is.
    let list = |app: &App| last(app, |e| if let Event::ProblemList(l) = e { Some(l.iter().flat_map(|(_, of)| of).map(|d| (d.start.line, d.message.clone())).collect::<Vec<_>>()) } else { None });
    assert_eq!(list(&app), None);
    app.send(Command::ListProblems(true));
    let (odd, wrong) = ("odd is odd".to_owned(), "wrong is wrong".to_owned());
    app.until("they are listed", |a| list(a) == Some(vec![(0, odd.clone()), (0, wrong.clone()), (2, wrong.clone())]));
    // They stay with their text.
    app.keys("Oabove<Esc>");
    app.until("they are listed there", |a| list(a) == Some(vec![(1, odd.clone()), (1, wrong.clone()), (3, wrong.clone())]));
    app.send(Command::ListProblems(false));
    assert_eq!(app.view().lines[1].problem, Some(Severity::Error));
    app.keys("]d");
    let found = |app: &App| popup(app).map(|p| match p.about {
        About::Diagnostics(all) => (p.at, all.iter().map(|d| d.message.clone()).collect::<Vec<_>>()),
        About::Hover(text) => panic!("{text}"),
    });
    assert_eq!((cursor(&app), found(&app)), ((1, 0), Some((Pos::new(1, 0), vec!["odd is odd".into()]))));
    app.keys("]d]d");
    assert_eq!((cursor(&app), found(&app).unwrap().1), ((3, 0), vec!["wrong is wrong".to_owned()]));
    app.keys("]d");
    assert_eq!(cursor(&app), (1, 0));
    app.keys("[d");
    assert_eq!(cursor(&app), (3, 0));
    app.keys("kgl");
    assert_eq!(app.said(), "Nothing is wrong in this line");
    app.keys("kgl");
    assert_eq!(found(&app).unwrap(), (Pos::new(1, 0), vec!["odd is odd".into(), "wrong is wrong".into()]));
    // In a picker with those of the other files, and the next one selected.
    app.keys(":e b.fake<CR>");
    app.until("it has one", |a| a.view().lines[0].problem.is_some());
    app.keys(":e a.fake<CR>G<Space>sd");
    let choice = picker(&app).unwrap();
    let list: Vec<_> = choice.items.iter().map(|i| (i.path.file_name().unwrap().to_str().unwrap(), i.pos.line)).collect();
    assert_eq!((list, choice.selected), (vec![("a.fake", 1), ("a.fake", 1), ("a.fake", 3), ("b.fake", 0)], 2));
}

#[test]
fn names_in_a_file_and_the_project() {
    let folder = Folder::new();
    let mut app = with(&folder, "x\ndef one\na\nb\ndef two\nc\n", vec![server("a", &[])]);
    app.keys("3G");
    app.until("the header has it", |a| a.view().within == ["one"]);
    app.keys("ggOabove<Esc>5G");
    assert_eq!(app.view().within, ["one"]);
    app.keys("G");
    assert_eq!(app.view().within, ["two"]);
    app.keys("<Space>ss");
    app.until("the picker", |a| picker(a).is_some());
    let choice = picker(&app).unwrap();
    let names = |items: &[PickerItem]| items.iter().map(|i| if let Listed::Symbol { name, kind, .. } = &i.what { (name.clone(), *kind, i.pos.line) } else { panic!() }).collect::<Vec<_>>();
    assert_eq!((names(&choice.items), choice.selected), (vec![("one".into(), "Function", 2), ("two".into(), "Function", 5)], 1));
    app.keys("<Space>sS");
    assert!(picker(&app).is_some_and(|p| p.live && p.items.is_empty()));
    app.send(Command::PickerQuery { id: 5, text: "tw".into() });
    app.until("the answer", |a| last(a, |e| if let Event::PickerItems { id: 5, items } = e { Some(names(items)) } else { None }) == Some(vec![("two".into(), "Function", 5)]));
}

#[test]
fn names_are_asked_again_of_a_server_that_was_started_again() {
    let folder = Folder::new();
    let mut app = with(&folder, "def one\nx\n", vec![server("a", &[("FAKE_SLOW", "200")])]);
    // (It has no time to answer the first question.)
    app.keys(":LspRestart<CR>");
    assert!(app.view().within.is_empty());
    app.until("the header has it", |a| a.view().within == ["one"]);
}

#[test]
fn names_are_asked_of_a_server_that_comes_later() {
    let folder = Folder::new();
    let cannot = server("a", &[("FAKE_CANNOT", "documentSymbolProvider")]);
    let mut app = with(&folder, "def one\nx\n", vec![cannot.clone()]);
    assert!(app.view().within.is_empty());
    app.send(Command::Servers(vec![cannot, server("b", &[])]));
    app.until("the header has it", |a| a.view().within == ["one"]);
}

#[test]
fn renaming_over_files_saves_none() {
    let folder = Folder::new();
    folder.file("b.fake", "old é old\r\nx\r\n");
    folder.file("c.fake", "other\n");
    let mut app = with(&folder, "an old one\n", vec![server("a", &[("FAKE_UTF16", "1")]), server("b", &[])]);
    app.keys("w:Rename new<CR>");
    app.until("it is done", |a| message(a, "Renamed to new in 3 places in 2 files"));
    assert_eq!((app.text().as_str(), app.tabs.len()), ("an new one", 2));
    assert!(app.tabs.iter().all(|t| t.modified));
    app.keys(":e b.fake<CR>");
    assert_eq!((app.text().as_str(), folder.read("b.fake").as_str()), ("new é new\nx", "old é old\r\nx\r\n"));
    app.keys("u");
    assert_eq!((app.text().as_str(), app.tabs[1].modified), ("old é old\nx", false));
    app.keys(":Rename bad<CR>");
    app.until("it says why", |a| message(a, "a: bad is no name"));
}

#[test]
fn formatting_is_one_change() {
    let folder = Folder::new();
    let mut app = with(&folder, "one  \n\ttwo\n  three\n", vec![server("a", &[])]);
    app.keys(":set sw=2 et<CR>jl:Format<CR>");
    app.until("it is done", |a| a.text() == "one\n  two\n  three");
    assert_eq!(cursor(&app).0, 1);
    app.keys("u");
    assert_eq!(app.text(), "one  \n\ttwo\n  three");
    // Not when the text is another by the time of the answer.
    app.send(Command::Servers(vec![server("slow", &[("FAKE_SLOW", "300")])]));
    let end = Instant::now() + Duration::from_secs(10);
    while !message(&app, "slow: running") {
        assert!(Instant::now() < end);
        app.keys(":LspInfo<CR>");
    }
    app.keys(":Format<CR>x");
    app.until("it isn't", |a| message(a, "The text was changed meanwhile"));
    assert_eq!(app.text(), "one  \n\two\n  three");
}

#[test]
fn nothing_to_format() {
    let folder = Folder::new();
    let mut app = with(&folder, "fine\n", vec![server("a", &[])]);
    app.keys(":Format<CR>");
    app.until("it says so", |a| message(a, "It is formatted already"));
    app.keys("ccwrong<Esc>");
    app.until("it is wrong", |a| a.view().lines[0].problem.is_some());
    app.keys(":Format<CR>");
    app.until("it says why", |a| message(a, "Nothing was formatted: there are errors in this file"));
}

#[test]
fn completion_while_typing() {
    let folder = Folder::new();
    let mut app = with(&folder, "formal words\n\n", vec![server("a", &[])]);
    app.keys("jifor");
    app.until("the menu", |a| items(a) == ">format formula formal");
    assert_eq!(menu(&app).unwrap().at, Pos::new(1, 0));
    assert_eq!((menu(&app).unwrap().items[0].kind, menu(&app).unwrap().items[2].kind), ("Function", ""));
    app.keys("mu");
    assert_eq!(items(&app), ">formula");
    app.keys("<BS>");
    assert_eq!(items(&app), ">format formula formal");
    app.keys("<Tab><Tab><Tab><S-Tab><Up><C-n>");
    assert_eq!(items(&app), "format formula >formal");
    app.keys("<C-p><CR>");
    assert_eq!((app.text().as_str(), menu(&app)), ("formal words\nformula", None));
    // What isn't a letter takes what was chosen with it; what was only the first, not.
    app.keys(" fo");
    app.until("the menu", |a| items(a).starts_with(">format"));
    app.keys("<Down>(fo");
    app.until("the menu", |a| items(a).starts_with(">format"));
    app.keys(")");
    assert_eq!(app.text(), "formal words\nformula formula(fo)");
    // `Esc` leaves insert mode at once.
    app.keys("fo");
    app.until("the menu", |a| items(a).starts_with(">format"));
    app.keys("<Esc>");
    assert_eq!((menu(&app), app.frame.as_ref().unwrap().mode), (None, Mode::Normal));
}

#[test]
fn enter_is_a_new_line_unless_an_item_is_meant() {
    let folder = Folder::new();
    let mut app = with(&folder, "\n", vec![server("a", &[])]);
    app.keys("ix.");
    app.until("the menu", |a| items(a) == ">len lend");
    app.keys("<CR>x.len");
    app.until("the menu", |a| items(a) == ">len lend");
    app.keys("<CR>x.le");
    app.until("the menu", |a| items(a) == ">len lend");
    app.keys("<CR>;");
    assert_eq!(app.text(), "x.\nx.len\nx.len;");
    app.keys("<CR>x.");
    app.until("the menu", |a| items(a) == ">len lend");
    app.keys("<C-e>");
    assert_eq!(menu(&app), None);
    app.keys("<C-Space>");
    app.until("the menu", |a| items(a) == ">len lend");
    app.send(Command::Complete(1));
    assert_eq!(app.text(), "x.\nx.len\nx.len;\nx.lend");
}

#[test]
fn an_accepted_item_is_text_to_macros_and_dot() {
    let folder = Folder::new();
    let mut app = with(&folder, "a\nb\nc\n", vec![server("a", &[])]);
    app.keys("qqA fo");
    app.until("the menu", |a| items(a).starts_with(">format"));
    app.keys("<Tab><CR>!<Esc>j0q");
    assert_eq!(app.text(), "a formula!\nb\nc");
    app.send(Command::Servers(vec![]));
    app.keys("@q");
    assert_eq!(app.text(), "a formula!\nb formula!\nc");
    app.keys(".");
    assert_eq!(app.text(), "a formula!\nb formula!\nc formula!");
}

#[test]
fn an_import_comes_with_its_word() {
    let folder = Folder::new();
    let mut app = with(&folder, "a\n\nb\n", vec![server("a", &[("FAKE_SLOW", "50")])]);
    app.keys("jiimp");
    app.until("the menu", |a| items(a) == ">imported");
    app.keys("<CR>()");
    app.until("the import", |a| a.text() == "import imported\na\nimported()\nb");
    assert_eq!(cursor(&app), (2, 10));
    app.keys("<Esc>u");
    assert_eq!(app.text(), "a\n\nb");
    // With its documentation read first, the server isn't asked again.
    app.keys("iimp");
    app.until("the menu", |a| items(a) == ">imported");
    app.keys("<C-Space>");
    assert!(menu(&app).unwrap().docs.is_some());
    app.until("the documentation", |a| menu(a).unwrap().docs.is_some_and(|d| d.ends_with("About **imported**")));
    app.keys("<CR>");
    assert_eq!(app.text(), "import imported\na\nimported\nb");
}

#[test]
fn words_without_a_server_and_with_a_slow_one() {
    let folder = Folder::new();
    let mut app = with(&folder, "formal words\n\n", vec![]);
    app.keys("jiwo");
    assert_eq!(items(&app), ">words");
    app.keys("<Esc>");
    app.send(Command::Servers(vec![server("slow", &[("FAKE_SLOW", "1000")])]));
    let end = Instant::now() + Duration::from_secs(10);
    while !message(&app, "slow: running") {
        assert!(Instant::now() < end);
        app.keys(":LspInfo<CR>");
    }
    app.keys("0Cfo");
    assert_eq!(menu(&app), None);
    app.until("the words", |a| items(a) == ">formal");
    app.until("the server's too", |a| items(a) == ">format formula Fold formal");
}

#[test]
fn the_signature_of_a_call() {
    let folder = Folder::new();
    let mut app = with(&folder, "\n", vec![server("a", &[])]);
    app.keys("icall(");
    app.until("it is there", |a| signature(a) == Some(("call(one, two)".into(), Some(0))));
    app.keys("1,");
    app.until("the next one", |a| signature(a) == Some(("call(one, two)".into(), Some(1))));
    app.keys(" 2");
    app.settle();
    assert!(signature(&app).is_some());
    app.keys(")");
    app.until("it is through", |a| signature(a).is_none());
    app.keys("(");
    app.until("it is there", |a| signature(a).is_some());
    app.keys("<Esc>");
    assert!(signature(&app).is_none());
}

#[test]
fn a_crash_doesnt_keep_anybody_from_typing() {
    let folder = Folder::new();
    let mut app = with(&folder, "crash wrong\n", vec![server("a", &[])]);
    app.until("it is wrong", |a| a.view().lines[0].problem.is_some());
    app.keys("KA!");
    app.until("it is said", |a| message(a, "a ended by itself, and is started again"));
    app.keys("!<Esc>");
    app.until("it is wrong again", |a| a.view().lines[0].problem.is_some());
    assert_eq!(app.text(), "crash wrong!!");
    app.news.clear();
    app.keys(":LspLog<CR>");
    assert!(app.text().contains("[eshvi] ended: exit status: 3"), "{}", app.text());
}
