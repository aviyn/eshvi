//! The engine without a window: files, recovery copies and what it tells.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::{App, Folder};
use ed_proto::*;
use ed_syntax::{Added, Indent};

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
    // (Without changes here, that isn't said.)
    std::fs::write(&path, b"\xff\xfe").unwrap();
    app.send(Command::CheckFiles);
    assert_eq!(app.said(), "a was changed on disk, and can't be read again: it isn't text in UTF-8, the only kind Eshvi can edit yet");
    assert_eq!(app.text(), "again");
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
    let map = |keys: &str, to: &str| Keymap { modes: "n".into(), keys: keys.into(), to: to.into(), ..Keymap::default() };
    app.engine.send(Command::Configure { set: vec!["nu".into(), "ts=3".into()], keymaps: vec![map("<Space>f", ":PickFiles"), map("<Space>", "x")] });
    app.engine.send(Command::Keys("<Space>f".into()));
    app.until("the picker", |a| a.news.iter().any(|e| matches!(e, Event::PickFiles { .. })));
    assert!(app.view().number && app.view().tab == 3);
    // `<Space>` alone waits a while for the `f`.
    app.engine.send(Command::Keys("<Space>".into()));
    app.until("the space", |a| a.text() == "ne two");
}

#[test]
fn the_file_and_the_link_at_the_cursor() {
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("work/rtl")).unwrap();
    folder.file("rtl/top.sv", "`include \"defs.svh\"\nrtl/sub.sv:3: no\nsee https://a.org/x, gone.sv\n");
    let sub = folder.file("rtl/sub.sv", "1\n2\n3\n");
    let defs = folder.file("rtl/defs.svh", "x\n");
    let mut app = App::new(&folder);
    app.open(Path::new("rtl/top.sv"));
    let shown = |app: &App| app.tabs.iter().find(|t| t.file == app.view().file).unwrap().path.clone().unwrap();
    app.keys("2wgf");
    assert_eq!(shown(&app), defs, "beside the file");
    app.keys("gTjgF");
    assert_eq!((shown(&app), app.view().cursors[0].pos), (sub, Pos::new(2, 0)), "from the folder, and the line");
    app.keys("1gt0jgf");
    app.until("the picker", |a| a.news.iter().any(|e| matches!(e, Event::PickFiles { query, .. } if query == "see")));
    app.keys("gx");
    app.until("the link", |a| a.news.contains(&Event::OpenLink("https://a.org/x".into())));
}

#[test]
fn what_can_follow_the_keys_typed() {
    let folder = Folder::new();
    folder.file("a", "one two\n(three)\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a"));
    app.send(Command::Plugins { disabled: vec![], programs: vec![], init: None });
    let map = |keys: &str, to: &str| Keymap { modes: "n".into(), keys: keys.into(), to: to.into(), ..Keymap::default() };
    app.engine.send(Command::Configure { set: vec![], keymaps: vec![map("<Space>fx", "ddp"), map("<Space>x", ":wa"), map("gd", "x"), map("dz", "x"), Keymap { desc: "Twice".into(), ..map("<Space>vd", "yyp") }, Keymap { desc: "Verilog".into(), ..map("<Space>v", "") }] });
    let last = |a: &App| a.news.iter().rev().find_map(|e| if let Event::NextKeys(next) = e { Some(next.clone()) } else { None }).flatten();
    // What shows after these keys: `key what`, with `…` for a key that more can follow.
    let shows = |app: &mut App, keys: &str, typed: &str| {
        app.engine.send(Command::Keys(keys.into()));
        app.until(&format!("what follows {typed}"), |a| last(a).is_some_and(|n| n.typed == typed));
        last(app).unwrap().keys.into_iter().map(|k| format!("{} {}{}", k.key, k.what, if k.more { "…" } else { "" })).collect::<Vec<_>>()
    };
    let hidden = |app: &mut App| app.until("it is gone", |a| last(a).is_none());
    let has = |all: &[String], some: &[&str]| some.iter().for_each(|s| assert!(all.iter().any(|a| a == s), "{s} in {all:#?}"));

    let all = shows(&mut app, "<Space>", "<Space>");
    has(&all, &["<Space> Go to a file", "c Code…", "f Files…", "s Search…", "v Verilog…", "x Save all files"]);
    assert!(all.iter().position(|k| k.starts_with("/ ")) < all.iter().position(|k| k.starts_with("c ")), "{all:?}");
    // The next ones come at once, and Backspace goes back.
    has(&shows(&mut app, "f", "<Space>f"), &["f Go to a file", "r Go to a file that was open before", "x ddp"]);
    shows(&mut app, "<BS>", "<Space>");
    // Those with a `desc` say that, and a name alone isn't a keymap.
    assert_eq!(shows(&mut app, "v", "<Space>v"), ["d Twice"]);
    shows(&mut app, "<BS>", "<Space>");
    // It waits as long as it takes, and what isn't there does nothing.
    std::thread::sleep(std::time::Duration::from_millis(1200));
    app.engine.send(Command::Keys("j".into()));
    hidden(&mut app);
    shows(&mut app, "<Space>", "<Space>");
    app.engine.send(Command::Keys("<Esc>".into()));
    hidden(&mut app);
    assert_eq!(app.view().cursors[0].pos, Pos::default());

    // The core's own, plugins', and those of `init.lua` in their place.
    let all = shows(&mut app, "g", "g");
    has(&all, &["c Comment, or no longer", "d x", "g The first line", "s What is around…", "~ Switch the case"]);
    has(&shows(&mut app, "s", "gs"), &["a Put something around", "d Delete what is around"]);
    app.engine.send(Command::Keys("<Esc>".into()));
    hidden(&mut app);
    has(&shows(&mut app, "<C-w>", "<C-w>"), &["v Split, side by side", "<lt> Narrower"]);
    app.engine.send(Command::Keys("<Esc>".into()));
    has(&shows(&mut app, "yi", "i"), &["w Word", "( ( )"]);
    app.engine.send(Command::Keys("w".into()));
    hidden(&mut app);
    has(&shows(&mut app, "\"", "\""), &["0 one", "\" one"]);
    app.engine.send(Command::Keys("<Esc>".into()));
    hidden(&mut app);
    // With `dz` for something, `d` still is what it was.
    shows(&mut app, "d", "d");
    app.engine.send(Command::Keys("w".into()));
    app.until("the word is deleted", |a| a.text() == "two\n(three)\n" || a.text() == "two\n(three)");
    // A command that isn't a key ends it.
    shows(&mut app, "<Space>", "<Space>");
    app.engine.send(Command::Do(Do::Undo));
    hidden(&mut app);
    app.until("it is undone", |a| a.text().starts_with("one"));

    // When asked for it shows from the start, also without the option, and the next keys too.
    app.engine.send(Command::Keys(":set nokeyhints<CR>".into()));
    has(&shows(&mut app, ":Keys<CR>", ""), &["<Space> Files, search and more…", "g Go to, and more…", "K What this is", "<C-w> Splits…", "<C-h> Go left"]);
    shows(&mut app, "g", "g");
    app.engine.send(Command::Do(Do::NextKeys));
    hidden(&mut app);
    app.engine.send(Command::Keys("vg".into()));
    app.engine.send(Command::Do(Do::NextKeys));
    app.until("they are there at once", |a| last(a).is_some_and(|n| n.typed == "g"));
    app.engine.send(Command::Keys("<Esc><Esc>".into()));
    hidden(&mut app);
    app.engine.send(Command::Do(Do::NextKeys));
    app.until("it shows", |a| last(a).is_some_and(|n| n.typed.is_empty()));
    app.engine.send(Command::Keys("x".into()));
    hidden(&mut app);
    app.until("the key did what it does", |a| a.text().starts_with("ne two"));
    app.engine.send(Command::Keys("g".into()));
    app.news.clear();
    std::thread::sleep(std::time::Duration::from_millis(600));
    app.settle();
    assert!(!app.news.iter().any(|e| matches!(e, Event::NextKeys(_))), "{:?}", app.news);
}

#[test]
fn hidden_lines_are_not_in_a_frame() {
    let folder = Folder::new();
    // (What isn't indented is only known from the grammar.)
    let one = |n: usize| format!("fn f{n}() {{\nlet s = {n};\nlet t = s;\n}}\n\n");
    folder.file("a.rs", &(0..200).map(one).collect::<String>());
    let mut app = App::new(&folder);
    app.open(Path::new("a.rs"));
    let view = app.view().view;
    app.send(Command::ViewSize { view, rows: 4, columns: 40 });
    app.until("the folds", |a| a.view().lines[0].fold == Some(Folding::Open));
    assert_eq!(app.view().lines[1].fold, None);
    app.send(Command::Do(Do::FoldAll));
    let numbers = |app: &App| app.view().lines.iter().map(|l| l.number).collect::<Vec<_>>();
    assert_eq!(numbers(&app), [0, 4, 5, 9, 10]);
    assert_eq!(app.view().lines[2].fold, Some(Folding::Closed("}".into())));
    app.colored(10, "fn", "keyword");
    // Marks are on their lines, also after hidden ones.
    app.keys("/f[12]<CR>Vj");
    let named = |app: &App, name: &str| app.view().lines.iter().filter(|l| l.spans.iter().any(|s| &*s.name == name)).map(|l| l.number).collect::<Vec<_>>();
    assert_eq!((named(&app, "search.match"), named(&app, "selection")), (vec![5, 10], vec![5, 9]));
    // Typed before the grammar has read the last of it: the folds go along.
    app.keys("<Esc>ggO// x<CR>// y<CR>// z<Esc>");
    assert_eq!(numbers(&app), [0, 1, 2, 3, 7]);
    app.until("the comment can be folded", |a| a.view().lines[0].fold == Some(Folding::Open));
    app.send(Command::ToggleFold { view, line: 0 });
    assert_eq!(numbers(&app), [0, 3, 7, 8, 12]);
    app.send(Command::ToggleFold { view, line: 3 });
    assert_eq!(numbers(&app), [0, 3, 4, 5, 6]);
    app.send(Command::ToggleFold { view, line: 0 });
    app.send(Command::Do(Do::UnfoldAll));
    assert_eq!(numbers(&app), [0, 1, 2, 3, 4]);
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
fn what_is_selected_is_said_to_who_wants_to_know() {
    let folder = Folder::new();
    let path = folder.file("a.txt", "one\na\u{e9}\u{1f600}bc\nthree\n");
    let mut app = App::new(&folder);
    app.open(&path);
    let said = |a: &App| a.news.iter().rev().find_map(|e| if let Event::Selected(s) = e { Some((s.start, s.end, s.text.clone())) } else { None });
    app.keys("j");
    assert_eq!(said(&app), None);
    app.send(Command::FollowSelection(true));
    app.until("it is said", |a| said(a) == Some(((1, 0), (1, 0), None)));
    // (Counted in UTF-16.)
    app.keys("fbvl");
    app.until("it is selected", |a| said(a) == Some(((1, 4), (1, 6), Some("bc".into()))));
    app.keys("<Esc>0<C-v>jl");
    app.until("a block is", |a| said(a) == Some(((1, 0), (2, 2), Some("a\u{e9}\nth".into()))));
    app.send(Command::FollowSelection(false));
    app.news.clear();
    app.keys("<Esc>gg");
    assert_eq!(said(&app), None);
}

#[test]
fn what_was_open_opens_again_as_it_was() {
    let folder = Folder::new();
    let a = folder.file("a.rs", &format!("fn a() {{\n    1\n}}\n{}", "// more\n".repeat(200)));
    let (b, c) = (folder.file("b.txt", "one\ntwo\nthree\n"), folder.file("c.txt", "c\n"));
    let said = |a: &App| a.news.iter().rev().find_map(|e| if let Event::Arranged(now) = e { Some(now.clone()) } else { None });
    let mut app = App::new(&folder);
    app.send(Command::FollowArrangement);
    app.open(&b);
    app.keys("jl");
    app.open(&c);
    app.open(&a);
    app.until("it can be folded", |a| a.view().lines.iter().any(|l| l.fold.is_some()));
    app.keys("zc:vs<CR>");
    app.open(&b);
    app.keys("<C-w>s");
    app.send(Command::Do(Do::New));
    app.keys("<C-w>l100G");
    app.until("it is said", |a| said(a).is_some_and(|now| now.files.len() == 3 && now.files[0].cursor == Pos::new(1, 1)));
    let kept = said(&app).unwrap();
    let paths: Vec<_> = kept.files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(paths, [b.clone(), c.clone(), a.clone()]);

    let mut again = App::new(&folder);
    again.send(Command::FollowArrangement);
    again.send(Command::Arrange(kept.clone()));
    let now = said(&again).unwrap();
    // (The file without a name isn't there.)
    let views = |splits: &Option<Split>| {
        let mut views = Vec::new();
        let mut left = vec![splits.clone().unwrap()];
        while let Some(split) = left.pop() {
            match split {
                Split::View(view) => views.push((view.file, view.cursor, view.closed.len(), view.active)),
                Split::Group { parts, .. } => left.extend(parts.into_iter().rev().map(|(_, part)| part)),
            }
        }
        views
    };
    assert_eq!(views(&now.splits).len(), 2);
    assert_eq!(views(&now.splits), views(&kept.splits).into_iter().filter(|v| v.0.is_some()).collect::<Vec<_>>());
    assert_eq!((now.files, again.tabs.len()), (kept.files.clone(), 3));
    // Not over what is open, and without what is gone.
    again.send(Command::Arrange(Arrangement { files: vec![OpenFile { path: folder.file("d", "d"), cursor: Pos::default() }], splits: None }));
    assert_eq!(again.tabs.len(), 3);
    std::fs::remove_file(&a).unwrap();
    std::fs::write(&b, "o").unwrap();
    let mut third = App::new(&folder);
    third.send(Command::Arrange(kept));
    let frame = third.frame.as_ref().unwrap();
    assert_eq!((third.tabs.len(), frame.views.len(), third.text()), (2, 1, "o".into()));
    assert!(third.tabs[0].path == Some(b) && third.tabs[1].path == Some(c));
}

#[test]
fn a_file_opens_where_it_was_left() {
    let folder = Folder::new();
    let lines: String = (0..100).map(|n| format!("line {n}\n")).collect();
    let [a, b] = ["a", "b"].map(|name| folder.file(name, &lines));
    let at = |app: &App| app.view().cursors[0].pos;
    let mut app = App::new(&folder);
    app.open(&a);
    app.keys("50Gw");
    app.open(&b);
    app.keys("7G");
    app.send(Command::CloseTab { file: app.tabs[0].file, unsaved: Unsaved::Ask });
    app.open(&a);
    assert_eq!(at(&app), Pos::new(49, 5));
    // (That is where it starts, not a jump, and it is in the middle.)
    assert!((30..49).contains(&app.view().top_line), "{}", app.view().top_line);
    app.keys("3G");
    app.send(Command::Quit(Unsaved::Ask));
    drop(app);
    // In another window, even one that didn't quit; but a place that is asked for counts.
    let mut app = App::new(&folder);
    app.open(&a);
    assert_eq!(at(&app), Pos::new(2, 5));
    app.send(Command::Open { path: b.clone(), at: Some(Pos::default()), beside: None });
    assert_eq!(at(&app), Pos::default());
    app.keys("9G");
    drop(app);
    folder.file("b", "short\n");
    let mut app = App::new(&folder);
    app.open(&b);
    assert_eq!(at(&app), Pos::default());
}

#[test]
fn the_line_and_the_bracket_at_the_cursor() {
    let folder = Folder::new();
    folder.file("a.txt", "f(a,\n  b)\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a.txt"));
    let marked = |app: &App| -> Vec<(u32, u32, u32)> {
        let of = |l: &StyledLine| l.spans.iter().filter(|s| &*s.name == BRACKET).map(|s| (l.number, s.start, s.end)).collect::<Vec<_>>();
        app.view().lines.iter().flat_map(of).collect()
    };
    assert_eq!((marked(&app), app.view().cursor_line), (vec![], false));
    app.keys(":set cursorline<CR>l");
    assert_eq!((marked(&app), app.view().cursor_line), (vec![(0, 1, 2), (1, 3, 4)], true));
    app.keys("v");
    assert!(!app.view().cursor_line, "not while something is selected");
    app.keys("<Esc>");
    assert!(app.view().cursor_line);
    app.send(Command::Configure { set: vec!["nomatchparen".into(), "nocursorline".into()], keymaps: vec![] });
    assert_eq!((marked(&app), app.view().cursor_line), (vec![], false));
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
fn what_is_to_do_and_the_word_at_the_cursor() {
    let folder = Folder::new();
    folder.file("a.rs", "// TODO: one\nlet one = one;\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a.rs"));
    app.colored(0, "TODO", "comment.todo");
    app.keys("jw");
    app.colored(0, "one", WORD);
    assert_eq!(app.view().lines[1].spans.iter().filter(|s| &*s.name == WORD).count(), 2);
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

fn git(folder: &Folder, args: &[&str]) {
    let mut git = std::process::Command::new("git");
    git.arg("-C").arg(folder.0.join("work")).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args);
    let out = git.output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn changes(app: &App) -> Vec<Option<Change>> {
    app.view().lines.iter().map(|l| l.change).collect()
}

#[test]
fn what_git_has_otherwise_is_marked() {
    use Change::*;
    let folder = Folder::new();
    let path = folder.file("a.txt", "one\ntwo\nthree\nfour\n");
    let other = folder.file("new.txt", "new\n");
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "a.txt"]);
    git(&folder, &["commit", "-qm", "first"]);
    let mut app = App::new(&folder);
    app.engine.send(Command::ViewSize { view: ViewId(1), rows: 20, columns: 40 });
    app.open(&path);
    app.keys("jxOnew<Esc>Gdd");
    app.until("what was typed is marked", |a| changes(a) == [None, Some(Modified), Some(Added), Some(RemovedBelow)]);
    app.keys("uuu");
    app.until("undone, there is nothing", |a| changes(a) == [None; 4]);
    // A blank line at the end is one more too.
    app.keys("Go<Esc>");
    app.until("one", |a| changes(a) == [None, None, None, None, Some(Added)]);
    app.keys("o<Esc>");
    app.until("two", |a| changes(a) == [None, None, None, None, Some(Added), Some(Added)]);
    app.keys(":UndoChange<CR>");
    app.until("they are gone", |a| changes(a) == [None; 4]);
    app.keys("ggyG:%d<CR>");
    app.until("all is gone, but for an empty line", |a| changes(a) == [Some(Modified)]);
    app.keys("uu");
    app.until("it is back", |a| changes(a).len() == 6);
    app.keys(":UndoChange<CR>");
    app.until("they are gone again", |a| changes(a) == [None; 4]);
    // Saved, it is different still, until it is staged.
    app.keys("ggx:w<CR>");
    app.until("the first line", |a| changes(a)[0] == Some(Modified));
    git(&folder, &["add", "a.txt"]);
    app.send(Command::CheckFiles);
    app.until("it is staged", |a| changes(a) == [None; 4]);
    // What git doesn't have is all new, which needs no marks.
    app.open(&other);
    app.keys("x");
    app.settle();
    assert_eq!(changes(&app), [None]);
}

#[test]
fn changes_are_staged_and_undone_one_by_one() {
    use Change::*;
    let folder = Folder::new();
    // (In a folder of the repository's, and with a name git would quote.)
    std::fs::create_dir(folder.0.join("work/sub")).unwrap();
    let path = folder.file("sub/a \"ä\".txt", "one\ntwo\nthree\nfour\nfive\n");
    let out = folder.file("b.txt", "b\n");
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-qm", "first"]);
    let mut app = App::new(&folder);
    app.engine.send(Command::ViewSize { view: ViewId(1), rows: 20, columns: 40 });
    app.open(&path);
    app.keys("xjjdGoend<Esc>gg");
    app.until("the changes are marked", |a| changes(a) == [Some(Modified), None, Some(Modified)]);
    let line = |app: &App| app.view().cursors[0].pos.line;
    app.keys("]c");
    assert_eq!(line(&app), 2);
    app.keys("]c");
    assert_eq!(line(&app), 0, "after the last comes the first");
    app.keys("[c");
    assert_eq!(line(&app), 2);
    // Staged without being saved, and the other one isn't.
    app.keys("<Space>hs");
    app.until("it is staged", |a| changes(a) == [Some(Modified), None, None]);
    let staged = |folder: &Folder| {
        let show = std::process::Command::new("git").arg("-C").arg(folder.0.join("work/sub")).args(["cat-file", "blob", ":./a \"ä\".txt"]).output().unwrap();
        String::from_utf8(show.stdout).unwrap()
    };
    assert_eq!(staged(&folder), "one\ntwo\nend\n");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthree\nfour\nfive\n");
    // Nothing is left of the other, and that can be undone.
    app.keys("gg<Space>hr");
    app.until("nothing is different", |a| changes(a) == [None; 3]);
    assert_eq!(app.view().lines[0].text.as_ref(), "one");
    app.keys("u");
    app.until("it is different again", |a| changes(a)[0] == Some(Modified));
    app.keys("jx:UndoChange<CR>");
    app.until("the second line is as it was", |a| changes(a) == [Some(Modified), None, None]);
    // Without a change there is nothing to do.
    app.keys(":StageChange<CR>");
    app.until("that is said", |a| a.news.iter().any(|e| matches!(e, Event::Message { text, .. } if text.contains("no change here"))));
    app.open(&out);
    app.keys("]c");
    app.settle();
    assert_eq!(line(&app), 0);
}

#[test]
fn the_headings_of_markdown_and_its_text() {
    let folder = Folder::new();
    let path = folder.file("a.md", "# One\ntext\n## Two\n");
    let mut app = App::new(&folder);
    app.open(&path);
    let names = |a: &App| a.names.iter().filter_map(|n| n.list.as_ref().ok()).flat_map(|l| l.iter().map(|s| (s.name.clone(), s.kind, s.start.line))).collect::<Vec<_>>();
    app.until("the headings", |a| names(a) == [("One".into(), "H1", 0), ("Two".into(), "H2", 2)]);
    let file = app.view().file;
    let texts = |a: &App| a.news.iter().filter_map(|e| if let Event::Text { file: f, text } = e { Some((*f, text.clone())) } else { None }).collect::<Vec<_>>();
    app.keys("x");
    assert_eq!(texts(&app), []);
    app.send(Command::FollowTexts(vec![file]));
    assert_eq!(texts(&app), [(file, " One\ntext\n## Two".into())]);
    app.keys("ggdd");
    app.until("the new text", |a| texts(a).last().is_some_and(|(_, t)| t == "text\n## Two"));
    app.until("and names", |a| names(a) == [("Two".into(), "H2", 1)]);
    app.send(Command::FollowTexts(Vec::new()));
    let count = texts(&app).len();
    app.keys("dd");
    std::thread::sleep(std::time::Duration::from_millis(200));
    app.keys("j");
    assert_eq!(texts(&app).len(), count);
}

#[test]
fn what_there_is_to_choose_from() {
    let folder = Folder::new();
    folder.file("a", "one\n  two\nthree\n");
    let mut app = App::new(&folder);
    // In a file without a name, the engine goes there itself.
    app.keys("ix<CR>y<Esc>gg:PickLines<CR>");
    let choices = |app: &App| app.news.iter().rev().find_map(|e| if let Event::Choose(c) = e { Some(c.clone()) } else { None });
    let texts = |c: &Choices| c.rows.iter().map(|r| r.text.clone()).collect::<Vec<_>>();
    let lines = choices(&app).unwrap();
    assert_eq!((texts(&lines), lines.rows[1].place.clone()), (vec!["x".into(), "y".into()], None));
    app.send(Command::Choose { id: lines.id, index: 1 });
    assert_eq!(app.view().cursors[0].pos, Pos::new(1, 0));
    // A mark of a file that is closed again.
    app.send(Command::Open { path: "a".into(), at: Some(Pos::new(1, 2)), beside: None });
    app.keys("mA:bd<CR>");
    app.send(Command::Do(Do::List(List::Marks)));
    let marks = choices(&app).unwrap();
    assert_eq!((marks.rows.last().unwrap().name.as_str(), &marks.rows.last().unwrap().place), ("A", &Some((folder.0.join("work/a"), Pos::new(1, 2)))));
    // An answer to what was offered before is too late.
    app.send(Command::Choose { id: lines.id, index: 0 });
    assert_eq!(app.view().cursors[0].pos, Pos::new(1, 0));
    app.send(Command::Choose { id: marks.id, index: marks.rows.len() - 1 });
    assert_eq!((app.text().as_str(), app.view().cursors[0].pos), ("one\n  two\nthree", Pos::new(1, 2)));
    // A register while something is typed; a command for what is selected.
    app.keys("yiwA ");
    app.send(Command::Do(Do::List(List::Registers)));
    let registers = choices(&app).unwrap();
    app.send(Command::Choose { id: registers.id, index: 0 });
    app.keys("<Esc>ggVj");
    assert_eq!(app.text(), "one\n  two two\nthree");
    app.send(Command::Do(Do::List(List::Commands)));
    let commands = choices(&app).unwrap();
    let delete = commands.rows.iter().position(|c| c.text == ":delete").unwrap();
    app.send(Command::Choose { id: commands.id, index: delete });
    assert_eq!(app.text(), "three");
    // With nothing to choose from, that is said.
    app.keys(":PickSearchHistory<CR>");
    assert!(matches!(app.news.last(), Some(Event::Message { text, .. }) if text == "Nothing was searched for yet"), "{:?}", app.news);
}

/// Lines of cells, but one with BOOM in it can't be laid out.
struct Fragile;

impl Layout for Fragile {
    fn rows(&self, line: Line, room: Room) -> u32 {
        assert!(!line.text.contains("BOOM"));
        ed_engine::Cells.rows(line, room)
    }

    fn x_of(&self, line: Line, byte: u32, room: Room) -> (u32, f32) {
        assert!(!line.text.contains("BOOM"));
        ed_engine::Cells.x_of(line, byte, room)
    }

    fn byte_at(&self, line: Line, row: u32, x: f32, room: Room) -> u32 {
        assert!(!line.text.contains("BOOM"));
        ed_engine::Cells.byte_at(line, row, x, room)
    }
}

#[test]
fn what_cant_be_shown_takes_nothing_along() {
    let folder = Folder::new();
    let (path, other) = (folder.file("a", "one\n"), folder.file("b", "BOOM\n"));
    let mut app = App::with(&folder, Box::new(Fragile), Box::new(|| {}));
    app.open(&path);
    app.keys("itwo <Esc>");
    app.open(&other);
    assert!(app.said().contains("Something went wrong in Eshvi itself"), "{:?}", app.news);
    // What isn't saved is copied at once, and it is said once.
    assert_eq!(folder.copies(), 1);
    app.keys("j");
    assert_eq!(app.said(), "");
    // The file can still be closed, and then it goes on.
    let file = app.tabs.iter().find(|t| t.path.as_deref() == Some(&*other)).unwrap().file;
    app.send(Command::CloseTab { file, unsaved: Unsaved::Discard });
    app.keys("ithree <Esc>");
    assert_eq!(app.text(), "twothree  one");
    app.keys(":w<CR>");
    assert_eq!(folder.read("a"), "twothree  one\n");
    app.send(Command::Quit(Unsaved::Discard));
    assert!(app.news.contains(&Event::Exited));
}

#[test]
fn an_engine_that_ends_by_itself_leaves_copies_and_says_that_it_is_gone() {
    let folder = Folder::new();
    let path = folder.file("a", "one\n");
    let fails = Arc::new(AtomicBool::new(false));
    let wake = { let fails = fails.clone(); move || assert!(!fails.load(Ordering::Relaxed)) };
    let mut app = App::with(&folder, Box::new(ed_engine::Cells), Box::new(wake));
    app.open(&path);
    app.keys("itwo <Esc>");
    assert!(!app.engine.is_gone());
    fails.store(true, Ordering::Relaxed);
    app.engine.send(Command::Keys("x".into()));
    app.until("it is gone", |a| a.engine.is_gone());
    assert_eq!((folder.copies(), folder.read("a")), (1, "one\n".into()));
}

#[test]
fn a_file_that_went_away_and_is_back() {
    let folder = Folder::new();
    let path = folder.file("a", "one\n");
    let mut app = App::new(&folder);
    app.open(&path);
    let check = |app: &mut App| {
        app.send(Command::CheckFiles);
        app.said()
    };
    std::fs::remove_file(&path).unwrap();
    assert!(check(&mut app).contains("a isn't on disk any more"));
    assert_eq!(check(&mut app), "");
    // With another text (as when a branch is changed to and back)...
    folder.file("a", "two\n");
    assert_eq!((check(&mut app), app.text(), app.tabs[0].modified), (String::new(), "two".into(), false));
    app.keys("ix<Esc>:w<CR>");
    assert_eq!((folder.read("a"), app.said()), ("xtwo\n".into(), String::new()));
    // ...with the same one...
    std::fs::remove_file(&path).unwrap();
    assert!(check(&mut app).contains("isn't on disk"));
    folder.file("a", "xtwo\n");
    assert_eq!(check(&mut app), "");
    std::fs::remove_file(&path).unwrap();
    assert!(check(&mut app).contains("isn't on disk"));
    // ...and with another while there are changes here.
    app.keys("x");
    folder.file("a", "three\n");
    assert!(check(&mut app).contains("a was changed on disk, and here too"));
    assert_eq!(app.text(), "two");
    app.keys(":w<CR>");
    assert!(app.said().contains("was changed on disk since it was read"));
    app.keys(":w!<CR>");
    assert_eq!(folder.read("a"), "two\n");
}

#[test]
fn line_breaks_that_others_changed_are_kept() {
    for (old, new) in [("a\nb", "a\nb\nc\n"), ("a\r\nb\r\n", "a\nb\nc\n"), ("a\nb\n", "a\r\nb\r\nc\r\n"), ("a\nb\n", "a\nb"), ("a\n", "a\nb")] {
        let folder = Folder::new();
        let path = folder.file("a", old);
        let mut app = App::new(&folder);
        app.open(&path);
        folder.file("a", new);
        app.send(Command::CheckFiles);
        app.keys("ix<Esc>:w<CR>");
        assert_eq!(folder.read("a"), format!("x{new}"), "{old:?}");
    }
}

/// Until the window heard that something takes the keyboard, keys come back.
#[test]
fn keys_after_something_that_opens_are_given_back() {
    let folder = Folder::new();
    folder.file("a.txt", "one\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a.txt"));
    // (All before the window hears anything.)
    for keys in [":Terminal<CR>dd<lt>", "x<Esc>", "<C-w>l"] {
        app.engine.send(Command::Keys(keys.into()));
    }
    app.settle();
    let ahead: String = app.news.iter().filter_map(|e| if let Event::TypedAhead(keys) = e { Some(keys.as_str()) } else { None }).collect();
    assert_eq!((app.text().as_str(), ahead.as_str()), ("one", "dd<lt>x<Esc><C-w>l"));
    // It has heard of it now.
    app.keys("x");
    assert_eq!(app.text(), "ne");
    // `Leave` too, and what is played by a macro or a keymap is one thing.
    app.send(Command::Configure { set: vec![], keymaps: vec![Keymap { modes: "n".into(), keys: "Q".into(), to: ":Explorer<CR>x".into(), desc: String::new() }] });
    app.keys("Qx");
    assert_eq!(app.text(), "e");
}

#[test]
fn what_could_not_be_written_is_said_as_such() {
    let folder = Folder::new();
    let path = folder.file("a.txt", "one\n");
    let mut app = App::new(&folder);
    app.open(Path::new("a.txt"));
    app.keys("x");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    app.send(Command::Do(Do::Save));
    assert!(app.news.iter().any(|e| matches!(e, Event::NotSaved { path: Some(p), why } if *p == path && !why.is_empty())), "{:?}", app.news);
}
