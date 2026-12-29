//! What `]q` goes through, `:make`, and replacing in many files.

mod common;

use std::sync::Arc;

use common::{App, Folder};
use ed_proto::*;

/// The list as the engine said it last: its title, `file:line text` of each, and where it is.
fn list(app: &App) -> (String, Vec<String>, Option<usize>) {
    let found = app.news.iter().rev().find_map(|e| if let Event::Found(found) = e { Some(found) } else { None }).expect("a list");
    let of = |p: &FoundPlace| format!("{}:{} {}", p.path.file_name().unwrap().to_string_lossy(), p.pos.line + 1, p.text);
    (found.title.clone(), found.places.iter().map(of).collect(), found.at)
}

fn at(app: &App) -> (String, u32, u32) {
    let frame = app.frame.as_ref().unwrap();
    let view = frame.views.iter().find(|v| v.view == frame.active).unwrap();
    let path = app.tabs.iter().find(|t| t.file == view.file).unwrap().path.clone().unwrap();
    (path.file_name().unwrap().to_string_lossy().into_owned(), view.cursors[0].pos.line + 1, view.cursors[0].pos.byte + 1)
}

/// What was said last.
fn said(app: &mut App) -> String {
    app.said().lines().last().unwrap_or_default().to_owned()
}

fn place(folder: &Folder, name: &str, line: u32, byte: u32) -> FoundPlace {
    FoundPlace { path: folder.0.join("work").join(name), pos: Pos::new(line - 1, byte - 1), text: format!("{name} {line}"), severity: None }
}

#[test]
fn from_place_to_place() {
    let folder = Folder::new();
    folder.file("a.txt", "1\n2\n3 x\n4\n");
    folder.file("b.txt", "1\n2\n3\n");
    let mut app = App::new(&folder);
    app.keys("]q");
    assert_eq!(said(&mut app), "Nothing was found yet: a search in files, :g/pattern/ or :make gives a list");
    // Those of one file are together.
    let places = vec![place(&folder, "a.txt", 2, 1), place(&folder, "b.txt", 3, 1), place(&folder, "a.txt", 3, 3)];
    app.send(Command::Found { title: "x".into(), places });
    assert_eq!(list(&app), ("x".into(), vec!["a.txt:2 a.txt 2".into(), "a.txt:3 a.txt 3".into(), "b.txt:3 b.txt 3".into()], Some(0)));
    assert_eq!((at(&app), said(&mut app)), (("a.txt".into(), 2, 1), "1 of 3: a.txt 2".into()));
    app.keys("]q");
    assert_eq!(at(&app), ("a.txt".into(), 3, 3));
    app.keys("]q");
    assert_eq!(at(&app), ("b.txt".into(), 3, 1));
    app.keys("]q");
    assert_eq!((at(&app), said(&mut app)), (("b.txt".into(), 3, 1), "This is the last place found".into()));
    app.keys("2[q");
    assert_eq!((at(&app), said(&mut app)), (("a.txt".into(), 2, 1), "1 of 3: a.txt 2".into()));
    // They move with their lines.
    app.keys("ggOnew<CR>lines<Esc>:cn<CR>");
    assert_eq!((at(&app), list(&app).1[1].clone()), (("a.txt".into(), 5, 3), "a.txt:5 a.txt 3".into()));
    for (keys, line) in [("[Q", 4), (":clast<CR>", 3), (":cfirst<CR>", 4), (":cc 2<CR>", 5), ("gg:cc<CR>", 5), (":cprevious<CR>", 4)] {
        app.keys(keys);
        assert_eq!(at(&app).1, line, "{keys}");
    }
    app.keys(":cc x<CR>");
    assert_eq!(said(&mut app), "Not a number: x");
    app.send(Command::Do(Do::NextFound));
    assert_eq!(at(&app).1, 5);
    // What is gone is said, and passed.
    app.keys("]Q:bd<CR>");
    std::fs::remove_file(folder.0.join("work/b.txt")).unwrap();
    app.send(Command::GoToFound(Jump::Last));
    assert_eq!(said(&mut app), "b.txt isn't there any more");
    app.keys("[q");
    assert_eq!(at(&app).1, 5);
}

#[test]
fn the_lines_of_a_pattern() {
    let folder = Folder::new();
    let path = folder.file("a.txt", "one\n  two\nthree\nfour\n");
    let mut app = App::new(&folder);
    app.keys("iwas<Esc>:g/a/<CR>");
    assert!(said(&mut app).contains("no name yet"), "{}", said(&mut app));
    app.open(&path);
    app.keys(":g/o/<CR>");
    assert_eq!(list(&app), ("o".into(), vec!["a.txt:1 one".into(), "a.txt:2 two".into(), "a.txt:4 four".into()], None));
    assert!(app.news.contains(&Event::Panel(Panel::Found(Pane::Show))));
    app.keys("]q]q");
    assert_eq!(at(&app), ("a.txt".into(), 2, 5));
}

/// The builds, with what each said, and how those that did ended.
fn output(app: &App) -> (Vec<(String, String)>, Vec<(bool, String)>) {
    let (mut builds, mut ends) = (Vec::<(String, String)>::new(), Vec::new());
    for event in &app.news {
        match event {
            Event::Build(Build::Began { what, .. }) => builds.push((what.clone(), String::new())),
            Event::Build(Build::Said(said)) => builds.last_mut().unwrap().1 += std::str::from_utf8(said).unwrap(),
            Event::Build(Build::Ended { ok, how }) => ends.push((*ok, how.clone())),
            _ => {}
        }
    }
    (builds, ends)
}

#[test]
fn a_build() {
    let folder = Folder::new();
    folder.file("a.c", "é = 1;\nint x\n");
    let mut app = App::new(&folder);
    app.keys(":set makeprg=echo 'a.c:2:5: error: no ;';echo 'a.c:1:3: warning: odd' >&2;false<CR>:make<CR>");
    app.until("it has ended", |a| a.news.iter().any(|e| matches!(e, Event::Found(_))));
    assert_eq!(list(&app).1, ["a.c:2 error: no ;", "a.c:1 warning: odd"]);
    assert!(said(&mut app).ends_with(": 1 error, 1 warning (]q goes to the next)"), "{}", said(&mut app));
    assert!(app.news.contains(&Event::Panel(Panel::Found(Pane::Show))));
    app.keys("]q");
    assert_eq!(at(&app), ("a.c".into(), 2, 5));
    // (A column in the middle of a letter is that letter's.)
    app.keys("]q");
    assert_eq!(at(&app).1, 1);
    let ends = |app: &mut App, says: &str| {
        app.until(says, |a| a.news.iter().any(|e| matches!(e, Event::Message { text, .. } if text == says)));
    };
    app.keys("ix<Esc>:set makeprg=echo<CR>:make all<CR>");
    ends(&mut app, "echo all runs, without what isn't saved in 1 file");
    ends(&mut app, "echo all: nothing is wrong");
    assert_eq!(list(&app).1, [""; 0]);
    app.keys(":set makeprg=sh\\ -c<CR>:make 'echo why; exit 2'<CR>");
    ends(&mut app, "sh -c 'echo why; exit 2' failed (:BuildOutput shows what it said)");
    assert!(app.news.contains(&Event::Panel(Panel::BuildOutput(Pane::Show))));
    let (began, how) = output(&app);
    assert_eq!(began.last().unwrap(), &("sh -c 'echo why; exit 2'".to_owned(), "why\n".to_owned()));
    assert_eq!((how.as_slice(), began.len()), ([(false, "exit 1".to_owned()), (true, "exit 0".to_owned()), (false, "exit 2".to_owned())].as_slice(), 3));
    // It is heard while it runs, and however much it is.
    app.keys(":make 'echo first; sleep 60'<CR>");
    app.until("it says something", |a| output(a).0.last().unwrap().1 == "first\n");
    app.keys(":MakeStop<CR>");
    ends(&mut app, "sh -c 'echo first; sleep 60' was stopped");
    app.until("its end is told", |a| output(a).1.last().unwrap().1.starts_with("stopped"));
    app.keys(":make 'seq 1 400000; printf end'<CR>");
    app.until("all is said", |a| output(a).1.len() == 5);
    assert!(output(&app).0.last().unwrap().1.ends_with("\n399999\n400000\nend"));
    app.keys(":make 'sleep 60'<CR>:make<CR>");
    ends(&mut app, "sh -c 'sleep 60' still runs (:MakeStop stops it)");
    app.keys(":MakeStop<CR>");
    ends(&mut app, "sh -c 'sleep 60' was stopped");
    app.keys(":MakeStop<CR>");
    ends(&mut app, "No build runs");
}

#[test]
fn replacing_in_files() {
    let folder = Folder::new();
    let crlf = folder.file("a.txt", "old Old\r\nkeep\r\nold\r\n");
    let open = folder.file("b.txt", "nothing\n");
    let other = folder.file("c.txt", "an old one\nand\nbolder");
    let without = folder.file("d.txt", "nothing\n");
    let mut app = App::new(&folder);
    app.keys(":Replace/old/\\u&er/<CR>");
    assert!(app.news.contains(&Event::Replace { old: "old".into(), new: "\\u&er".into() }));
    for (keys, says) in [(":Replace/(/x/<CR>", "Not a pattern"), (":Replace//x/<CR>", "It needs what to replace"), (":Replace/a/b/c<CR>", ":Replace has no flags, not c")] {
        app.keys(keys);
        assert!(said(&mut app).contains(says), "{}", said(&mut app));
    }
    // What isn't saved counts too.
    app.open(&open);
    app.keys("ccan old thing<Esc>");
    let plan = Command::PlanReplace { old: "old".into(), new: "\\u&er".into(), files: vec![crlf.clone(), other.clone(), without] };
    app.send(plan.clone());
    let planned = |app: &App| app.news.iter().rev().find_map(|e| if let Event::Replacing { files, places, .. } = e { Some((files.clone(), *places)) } else { None }).unwrap();
    let (files, places) = planned(&app);
    let new: Vec<(&std::path::Path, &str)> = files.iter().map(|f| (f.path.as_path(), &*f.new)).collect();
    assert_eq!(new, [(&*crlf, "Older Older\nkeep\nOlder\n"), (&*open, "an Older thing\n"), (&*other, "an Older one\nand\nbOlderer\n")]);
    assert_eq!((places, folder.read("a.txt").as_str()), (6, "old Old\r\nkeep\r\nold\r\n"));
    // One line is left out, and one file was changed since.
    let mut some = files.clone();
    some[0].new = "Older Older\nkeep\nold\n".into();
    app.keys("x");
    app.send(Command::Replace(some));
    assert!(app.news.iter().any(|e| matches!(e, Event::Message { error: true, text } if text.contains("b.txt was changed meanwhile"))), "{:?}", app.news);
    assert_eq!(app.text(), "an old thin");
    assert_eq!(folder.read("a.txt"), "old Old\r\nkeep\r\nold\r\n", "it isn't saved");
    app.keys(":wa<CR>");
    assert_eq!((folder.read("a.txt"), folder.read("c.txt")), ("Older Older\r\nkeep\r\nold\r\n".into(), "an Older one\nand\nbOlderer".into()));
    // It is one step to undo in each.
    app.open(&other);
    app.keys("u");
    assert_eq!(app.text(), "an old one\nand\nbolder");
    app.send(Command::PlanReplace { old: "nowhere".into(), new: Default::default(), files: vec![crlf.clone()] });
    assert_eq!(said(&mut app), "Not found: nowhere");
    // Lines come and go, at the end too.
    let swap = |old: &str, new: &str| Command::Replace(vec![Swap { path: crlf.clone(), old: Arc::from(old), new: Arc::from(new) }]);
    app.open(&crlf);
    let mut now = "Older Older\nkeep\nold\n";
    for new in ["Older Older\nkeep\n", "Older Older\nkeep\nx\ny\n", "a\nb\nkeep\n", "\n", "one\ntwo\n"] {
        app.send(swap(now, new));
        assert_eq!(format!("{}\n", app.text()), new);
        now = new;
    }
}
