//! What plain Vim can't answer: files, splits, scrolling, messages, and what the core tells
//! its user. (`vim.rs` has the editing.)

use std::sync::{Arc, Mutex};

use ed_core::{Ask, Cells, Clipboard, Core, Languages, Options, Out, Side};
use ed_proto::{FileId, Mode, Place, Pos, Press, Shape};

fn with(text: &str) -> (Core, FileId) {
    let mut core = Core::new();
    let file = core.open("/a", text, None, None);
    core.take();
    (core, file)
}

fn at(core: &Core) -> (u32, u32) {
    let pos = core.cursors(core.active())[0].pos;
    (pos.line, pos.byte)
}

/// The messages since the last time.
fn said(core: &mut Core) -> Vec<String> {
    core.take().into_iter().filter_map(|o| if let Out::Message { text, .. } = o { Some(text) } else { None }).collect()
}

fn numbered(lines: usize) -> String {
    (1..=lines).map(|n| format!("  line {n}\n")).collect()
}

// What it tells.

#[test]
fn edits_lead_from_one_text_to_the_next() {
    let read = |name: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vim").join(name)).unwrap();
    let (texts, keys) = (read("random_texts.txt"), read("random_keys.txt"));
    let (texts, keys): (Vec<&str>, Vec<&str>) = (texts.lines().collect(), keys.lines().filter(|k| !k.is_empty()).collect());
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 11) as usize % n
    };
    for _ in 0..3000 {
        let text = texts[below(texts.len())].replace("\\n", "\n").replace("\\t", "\t");
        let (mut core, file) = with(&text);
        let start = core.text(file);
        let (mut copy, mut version, mut typed) = (start.clone(), core.version(file), String::new());
        for step in 0..8 {
            let next = if step == 7 { "<Esc><Esc><Esc>999u" } else { keys[below(keys.len())] };
            typed.push_str(next);
            core.keys(next);
            for out in core.take() {
                let Out::Edited { file: of, version: new, edits } = out else { continue };
                assert_eq!(of, file);
                assert!(new > version, "{text:?} {typed}");
                version = new;
                for edit in edits {
                    let place = |pos: Pos, text: &str| text.split_inclusive('\n').take(pos.line as usize).map(str::len).sum::<usize>() + pos.byte as usize;
                    let old = edit.at..edit.at + edit.removed.len();
                    assert_eq!(copy.get(old.clone()), Some(edit.removed.as_str()), "{text:?} {typed}");
                    assert_eq!((place(edit.start, &copy), place(edit.old_end, &copy)), (old.start, old.end), "{text:?} {typed}");
                    copy.replace_range(old, &edit.inserted);
                    assert_eq!(place(edit.new_end, &copy), edit.at + edit.inserted.len(), "{text:?} {typed}");
                }
            }
            assert_eq!(copy, core.text(file), "{text:?} {typed}");
            assert_eq!(version, core.version(file), "{text:?} {typed}");
            let pos = core.cursors(core.active())[0].pos;
            let line = core.text_of_line(file, pos.line as usize);
            assert!((pos.line as usize) < core.line_count(file) && line.is_char_boundary(pos.byte as usize), "{text:?} {typed}: {pos:?}");
        }
        assert_eq!(copy, start, "{text:?} {typed}");
        assert!(!core.modified(file), "{text:?} {typed}");
    }
}

#[test]
fn typing_is_told_as_it_happens() {
    let (mut core, file) = with("one\n");
    core.keys("ax");
    let Some(Out::Edited { version: 1, edits, .. }) = core.take().pop() else { panic!() };
    assert_eq!((edits.len(), edits[0].start, edits[0].inserted.as_str()), (1, Pos::new(0, 1), "x"));
    core.keys("y<Esc>");
    assert_eq!((core.version(file), core.text(file).as_str()), (2, "oxyne"));
    core.keys("u");
    assert_eq!((core.version(file), core.text(file).as_str()), (3, "one"));
}

#[test]
fn asking_for_what_git_has() {
    use ed_core::OnChange::*;
    let (mut core, file) = with("one\ntwo\n");
    core.keys("jl]c[c:StageChange<CR>:UndoChange<CR>:NextChange<CR>:PreviousChange<CR>");
    let asked: Vec<_> = core.take().into_iter().filter_map(|o| if let Out::Change { what, file, pos } = o { Some((what, file, pos)) } else { None }).collect();
    assert_eq!(asked, [Next, Previous, Stage, Undo, Next, Previous].map(|what| (what, file, Pos::new(1, 1))));
}

#[test]
fn asking_for_what_a_language_server_knows() {
    let (mut core, file) = with("one two\n");
    let view = core.active();
    core.keys("wgdgrgIgygDKgl]d[d");
    core.keys(":PickSymbols<CR>:PickProjectSymbols<CR>:PickProblems<CR>:Rename new<CR>:Format<CR>:LspInfo<CR>:LspRestart<CR>:LspLog<CR>");
    let asked: Vec<Ask> = core
        .take()
        .into_iter()
        .filter_map(|o| match o {
            Out::Ask { what, view: v, file: f, pos } => {
                assert_eq!((v, f, pos), (view, file, Pos::new(0, 4)));
                Some(what)
            }
            _ => None,
        })
        .collect();
    use Ask::*;
    assert_eq!(asked, [Definition, References, Implementation, TypeDefinition, Declaration, Hover, Diagnostic, NextDiagnostic, PreviousDiagnostic, Symbols, ProjectSymbols, Problems, Rename("new".into()), Format, Info, Restart, Log]);
    core.keys(":Rename<CR>");
    assert!(matches!(&core.take()[..], [Out::Message { error: true, .. }]));
    // What a completion menu would take does nothing without one.
    core.keys("i<C-Space><C-n><C-p><Esc>");
    assert_eq!((core.take(), core.text(file).as_str()), (vec![], "one two"));
}

#[test]
fn searching_in_files() {
    use ed_core::Grep::*;
    let asked = |keys: &str| {
        let (mut core, _) = with("  let föö = a.b(\"x\");\nfoo(bar)\n)) one\n");
        core.keys(keys);
        core.take()
    };
    let grep = |what| vec![Out::Grep(what)];
    assert_eq!(asked(":PickGrep<CR>"), grep(Pattern("".into())));
    assert_eq!(asked(":PickGrep fn \\w+<CR>"), grep(Pattern("fn \\w+".into())));
    assert_eq!(asked(":PickGrepOpen<CR>"), grep(OpenFiles));
    assert_eq!(asked(":Explorer<CR>:SourceControl<CR>"), [Out::Panel(ed_core::Panel::Explorer), Out::Panel(ed_core::Panel::SourceControl)]);
    use ed_core::Panel::{Agent, MaximizeAgent, NewAgent, SendToAgent};
    assert_eq!(asked(":Agent<CR>:AgentNew<CR>:AgentMaximize<CR>"), [Agent, NewAgent, MaximizeAgent].map(Out::Panel));
    assert_eq!(asked(":AgentSend<CR>:2AgentSend<CR>:1,2AgentSend<CR>"), [None, Some((1, 1)), Some((0, 1))].map(|l| Out::Panel(SendToAgent(l))));
    // Out of the text, where there is no split that way.
    assert_eq!(asked("<C-w>h<C-w>j"), [Out::Leave(ed_proto::Side::Left), Out::Leave(ed_proto::Side::Down)]);
    assert_eq!(asked("<C-w>v<C-w>l"), []);
    assert_eq!(asked("<C-w>v<C-w>l<C-w>l"), [Out::Leave(ed_proto::Side::Right)]);
    // The word that the cursor is on, or the next one.
    assert_eq!(asked("fö:PickGrepWord<CR>"), grep(Text("föö".into())));
    assert_eq!(asked("G:PickGrepWord<CR>"), grep(Text("one".into())));
    assert_eq!(asked("Go<Esc>:PickGrepWord<CR>").len(), 2, "the edit, and that there is none");
    // What is selected, of its first line.
    assert_eq!(asked("fafav4l:PickGrepWord<CR>"), grep(Text("a.b(\"".into())), "just the text");
    assert_eq!(asked("j$vhh:PickGrepWord<CR>"), grep(Text("ar)".into())));
    assert_eq!(asked("jfbvj:PickGrepWord<CR>"), grep(Text("bar)".into())));
    assert_eq!(asked("Vj:PickGrepWord<CR>"), grep(Text("let föö = a.b(\"x\");".into())));
    assert_eq!(asked("jl<C-v>jl:PickGrepWord<CR>"), grep(Text("oo".into())));
    // Not for other lines.
    assert!(matches!(&asked("Vj<Esc>:3PickGrepWord<CR>")[..], [Out::Message { error: true, .. }]));
}

fn on(line: u32, from: u32, to: u32) -> std::ops::Range<Pos> {
    Pos::new(line, from)..Pos::new(line, to)
}

#[test]
fn changes_that_a_language_server_makes() {
    let (mut core, file) = with("one two\none\n");
    let view = core.active();
    core.keys("wma");
    core.apply(file, vec![(on(1, 0, 3), "three".into()), (on(0, 0, 3), "1\n2".into()), (on(0, 0, 0), "a".into())]).unwrap();
    assert_eq!(core.text(file), "a1\n2 two\nthree");
    assert_eq!(core.cursors(view)[0].pos, Pos::new(1, 2));
    core.keys("u");
    assert_eq!(core.text(file), "one two\none");
    // None of those that don't fit.
    assert!(core.apply(file, vec![(on(0, 0, 3), "".into()), (on(0, 2, 4), "".into())]).is_err());
    assert_eq!(core.text(file), "one two\none");
    // The whole text again, as formatters do: the cursor stays in its line.
    core.keys("jl");
    core.apply(file, vec![(Pos::new(0, 0)..Pos::new(1, 3), "1 two\n\n one!".into())]).unwrap();
    assert_eq!(core.text(file), "1 two\n\n one!");
    assert_eq!(core.cursors(view)[0].pos.line, 1);
}

#[test]
fn an_import_is_added_while_typing() {
    let (mut core, file) = with("x\ny\n");
    let view = core.active();
    core.keys("jAfo");
    core.apply(file, vec![(on(0, 0, 0), "import é\n".into())]).unwrap();
    assert_eq!((core.text(file).as_str(), core.cursors(view)[0].pos), ("import é\nx\nyfo", Pos::new(2, 3)));
    core.keys("o<C-w>z");
    assert_eq!(core.text(file), "import é\nx\nyz", "Ctrl-w goes back to where the insertion started");
    core.keys("<Esc>k.");
    assert_eq!(core.text(file), "import é\nxz\nyz");
    core.keys("uu");
    assert_eq!(core.text(file), "x\ny");
    // What is typed into several lines at once isn't disturbed.
    core.keys("gg<C-v>jIa");
    assert!(core.apply(file, vec![(on(0, 0, 0), "import é\n".into())]).is_err());
    core.keys("<Esc>");
    assert_eq!(core.text(file), "ax\nay");
}

#[test]
fn a_place_in_a_file_is_a_jump() {
    let (mut core, a) = with(&"x\n".repeat(200));
    let view = core.active();
    core.resize(view, 20, 80);
    core.keys("5Gi");
    core.open("/a", "", None, Some(Pos::new(150, 1)));
    assert_eq!((core.mode(), core.cursors(view)[0].pos), (Mode::Normal, Pos::new(150, 0)));
    assert!((131..=150).contains(&core.top(view)));
    let b = core.add_file("/b", "b\n");
    assert_eq!((core.file_of(view), core.files()), (Some(a), vec![a, b]));
    core.open("/b", "", None, Some(Pos::new(0, 0)));
    core.keys("<C-o>");
    assert_eq!((core.file_of(view), core.cursors(view)[0].pos.line), (Some(a), 150));
    core.keys("<C-o>");
    assert_eq!(core.cursors(view)[0].pos.line, 4);
}

#[test]
fn languages() {
    let (mut core, _) = with("");
    core.keys(":TSInstall zig ada<CR>:TSUpdate<CR>:TSUninstall<CR>");
    let out = core.take();
    assert!(out.contains(&Out::Languages { what: Languages::Install, names: vec!["zig".into(), "ada".into()] }));
    assert!(out.contains(&Out::Languages { what: Languages::Update, names: vec![] }));
    assert!(matches!(out.last(), Some(Out::Message { error: true, .. })));
}

// Files.

#[test]
fn writing() {
    let (mut core, file) = with("one\r\ntwo\r\n");
    core.keys("x:w<CR>");
    assert_eq!(core.take().last(), Some(&Out::Write { file, path: None, force: false }));
    assert_eq!(core.contents(file), "ne\r\ntwo\r\n");
    // What is typed while it is being written isn't in the file.
    core.keys("x");
    core.written(file, Ok("/a"));
    assert!(core.modified(file));
    core.keys("u");
    assert!(!core.modified(file));
    core.keys("x:w! /b<CR>");
    assert_eq!(core.take().last(), Some(&Out::Write { file, path: Some("/b".into()), force: true }));
    // A copy: this file is still `/a`, and not written.
    core.written(file, Ok("/b"));
    assert!(core.modified(file) && core.path(file) == Some("/a"));
    core.keys(":w<CR>");
    core.take();
    core.written(file, Err("The disk is full".into()));
    assert_eq!(said(&mut core), ["The disk is full"]);
    assert!(core.modified(file));
}

#[test]
fn a_file_without_a_name() {
    let mut core = Core::new();
    let file = core.files()[0];
    core.keys("ihello<Esc>:w<CR>");
    assert!(said(&mut core)[0].contains("no name"));
    core.keys(":w /new<CR>");
    assert_eq!(core.take(), [Out::Write { file, path: Some("/new".into()), force: false }]);
    core.written(file, Ok("/new"));
    assert_eq!((core.path(file), core.modified(file)), (Some("/new"), false));
    assert_eq!(core.contents(file), "hello\n");
}

#[test]
fn closing() {
    let (mut core, a) = with("one\n");
    let b = core.open("/b", "two\n", None, None);
    core.keys("x:q<CR>");
    assert!(said(&mut core)[0].contains("/b has changes"));
    assert_eq!(core.files(), [a, b]);
    core.keys(":q!<CR>");
    assert_eq!((core.files(), core.file_of(core.active())), (vec![a], Some(a)));
    assert!(core.take().contains(&Out::Closed { file: b, path: Some("/b".into()), pos: Pos::default() }));
    // `:bd` closes the file in every split, and says where the cursor was.
    let b = core.open("/b", "two\n", None, None);
    core.keys("<C-w>vlx:bd<CR>");
    assert!(said(&mut core)[0].contains("/b has changes"));
    core.keys(":bd!<CR>");
    assert_eq!((core.files(), core.areas().len()), (vec![a], 2));
    assert!(core.take().contains(&Out::Closed { file: b, path: Some("/b".into()), pos: Pos::new(0, 1) }));
    core.keys("<C-w>o");
    core.take();
    // `:wq` closes it once it is written.
    core.keys("x:wq<CR>");
    assert_eq!(core.take().last(), Some(&Out::Write { file: a, path: None, force: false }));
    core.written(a, Ok("/a"));
    assert_eq!(core.take(), [Out::Quit]);
}

#[test]
fn a_split_that_is_gone_before_its_file_is_written_closes_no_other() {
    let (mut core, a) = with("one\n");
    let b = core.open("/b", "two\n", None, None);
    // Gone, and the only one left shows the other file...
    core.keys("<C-w>vgtx:wq<CR>");
    let first = core.active();
    core.keys("<C-w>c");
    assert!(core.active() != first && core.file_of(core.active()) == Some(b));
    core.take();
    core.written(a, Ok("/a"));
    assert_eq!((core.files(), core.take()), (vec![a, b], vec![]));
    // ...or there still, but with another file.
    core.keys("x:wq<CR>gt");
    assert_eq!(core.file_of(core.active()), Some(a));
    core.take();
    core.written(b, Ok("/b"));
    assert_eq!((core.files(), core.take()), (vec![a, b], vec![]));
}

#[test]
fn the_places_to_jump_to_are_those_of_the_text_as_it_is() {
    let (mut core, a) = with("one two\nthree\ntwelve\n");
    core.keys("st");
    let places = |core: &Core| core.leaping(core.active()).map(|l| l.places.iter().map(|(r, _)| (r.start.line, r.start.byte)).collect::<Vec<_>>());
    assert_eq!(places(&core), Some(vec![(0, 4), (1, 0), (2, 0)]));
    core.apply(a, vec![(Pos::new(0, 0)..Pos::new(1, 0), "x\ny\n".into())]).unwrap();
    assert_eq!(places(&core), Some(vec![(2, 0), (3, 0)]));
    core.reload(a, "a t\n");
    assert_eq!(places(&core), Some(vec![(0, 2)]));
    // With none left it goes on being typed.
    core.reload(a, "x\n");
    assert_eq!((places(&core), said(&mut core)), (Some(vec![]), vec![]));
    core.keys("<Esc>x");
    assert_eq!(core.text(a), "");
}

#[test]
fn a_command_that_isnt_complete_stays_in_its_split() {
    for typed in ["d", "2", "\"a", "z", "g", "r", "s", "so", "S", "<C-w>", "m", "q", "gs", "gsd", "i<C-r>", "gsaiw", "c", "gu"] {
        let (mut core, a) = with("one two\nthree\n");
        let b = core.open("/b", "x\n  y\nz\nz\n", Some(Side::Right), None);
        let (right, left) = (core.active(), core.areas()[0].0);
        core.toggle_fold(right, 0);
        core.focus(left);
        core.keys(typed);
        core.focus(right);
        assert!(core.leaping(right).is_none() && !core.is_pending() && core.begun().is_none(), "{typed}");
        core.keys("jx");
        assert_eq!((core.text(a).as_str(), core.text(b).as_str()), ("one two\nthree", "x\n  y\n\nz"), "{typed}");
    }
}

#[test]
fn lines_far_after_the_end() {
    let (mut core, a) = with("one\ntwo\n");
    let much = "9".repeat(19);
    for line in [format!("{much}+{much}"), format!("+{much}+{much}"), format!("$-{much}-{much}-{much}"), format!("{much}{much},{much}{much}+{much}d"), format!(".,+{much}m0"), format!("1,2t{much}"), format!("1,2t-{much}-{much}")] {
        core.keys(&format!(":{line}<CR>"));
        assert_eq!(core.text(a), "one\ntwo", "{line}");
        core.take();
    }
}

#[test]
fn closing_that_cannot_be_written_stays_open() {
    let (mut core, a) = with("one\n");
    core.keys("x:x<CR>");
    core.take();
    core.written(a, Err("No".into()));
    assert_eq!((said(&mut core), core.files()), (vec!["No".to_owned()], vec![a]));
    // (Written later, it doesn't close.)
    core.keys(":w<CR>");
    core.take();
    core.written(a, Ok("/a"));
    assert_eq!((core.take(), core.files()), (vec![], vec![a]));
}

#[test]
fn all_files_at_once() {
    let (mut core, a) = with("one\n");
    core.keys("x");
    let b = core.open("/b", "two\n", None, None);
    core.keys("x:qa<CR>");
    assert!(said(&mut core)[0].contains("changes"));
    core.keys(":wa<CR>");
    let written: Vec<_> = core.take().into_iter().filter_map(|o| if let Out::Write { file, .. } = o { Some(file) } else { None }).collect();
    assert_eq!(written, [a, b]);
    core.keys(":qa!<CR>");
    assert_eq!(core.take(), [Out::Quit]);
}

#[test]
fn opening_and_tabs() {
    let (mut core, a) = with("one\n");
    core.keys(":e /b<CR>:sp /c<CR>");
    assert_eq!(
        core.take(),
        [Out::Open { path: "/b".into(), split: None, at: None }, Out::Open { path: "/c".into(), split: Some(Side::Up), at: None }]
    );
    let b = core.open("/b", "1\n2\n3\n", None, Some(Pos::new(2, 0)));
    let c = core.open("/c", "", None, None);
    assert_eq!(core.files(), [a, b, c]);
    let shown = |core: &Core| core.file_of(core.active()).unwrap();
    for (keys, file) in [("gt", a), ("gT", c), ("2gt", b), ("gT", a), (":bn<CR>", b), (":bp<CR>", a), ("9gt", a)] {
        core.keys(keys);
        assert_eq!(shown(&core), file, "{keys}");
    }
    // Each has its cursor where it was; one that is open already is only shown.
    core.keys("gt");
    assert_eq!(at(&core), (2, 0));
    assert_eq!(core.open("/a", "other\n", None, None), a);
    assert_eq!((shown(&core), core.text(a).as_str()), (a, "one"));
}

#[test]
fn reading_again() {
    let (mut core, a) = with("one\ntwo\nthree\n");
    core.keys("Gmax:e<CR>");
    assert!(said(&mut core)[0].contains("changes"));
    core.keys(":e!<CR>");
    assert_eq!(core.take(), [Out::Read { file: a }]);
    core.reload(a, "zero\none\ntwo\nthree\n");
    assert_eq!((core.text(a).as_str(), core.modified(a)), ("zero\none\ntwo\nthree", false));
    core.keys("gg'a");
    assert_eq!(at(&core), (3, 0));
    core.keys("u");
    assert_eq!((core.text(a).as_str(), core.modified(a)), ("one\ntwo\nhree", true));
}

#[test]
fn marks_across_files() {
    let (mut core, a) = with("one\ntwo\n");
    core.keys("jlmA");
    let b = core.open("/b", "x\n", None, None);
    core.keys("`A");
    assert_eq!((core.file_of(core.active()), at(&core)), (Some(a), (1, 1)));
    core.keys("<C-o>");
    assert_eq!(core.file_of(core.active()), Some(b));
    // A closed file has to be opened first.
    core.close_file(a);
    core.take();
    core.keys("'A");
    assert_eq!(core.take(), [Out::Open { path: "/a".into(), split: None, at: Some(Pos::new(1, 0)) }]);
}

// Splits.

#[test]
fn splits_have_their_own_cursors() {
    let (mut core, file) = with("one\ntwo\nthree\n");
    let first = core.active();
    core.keys("G<C-w>v");
    let second = core.active();
    assert_ne!(first, second);
    let x = |core: &Core, view| core.areas().iter().find(|(v, _)| *v == view).unwrap().1.x;
    assert!(x(&core, second) < x(&core, first));
    core.keys("ggOzero<Esc>");
    // The other one's cursor stays on its text.
    assert_eq!(core.cursors(first)[0].pos, Pos::new(3, 0));
    assert_eq!(core.text(file), "zero\none\ntwo\nthree");
    core.keys("<C-w>lx<C-w>hu");
    assert_eq!((core.active(), core.text(file).as_str()), (second, "zero\none\ntwo\nthree"));
    core.keys(":q<CR>");
    assert_eq!((core.active(), core.areas().len(), core.files().len()), (first, 1, 1));
    core.keys("<C-w>s<C-w>v:only<CR>");
    assert_eq!((core.areas().len(), core.take().contains(&Out::Quit)), (1, false));
    // Only the split, and never the last one.
    for close in ["<C-w>c", ":close<CR>", ":clo<CR>"] {
        core.keys("<C-w>v");
        core.keys(close);
        assert_eq!((core.areas().len(), core.files().len()), (1, 1), "{close}");
        core.take();
        core.keys(close);
        assert_eq!((core.areas().len(), core.files().len()), (1, 1), "{close}");
        assert!(core.take().iter().any(|o| matches!(o, Out::Message { error: true, text } if text == "This is the only split")), "{close}");
    }
}

#[test]
fn splits_resize_and_zoom() {
    let (mut core, _) = with("one\n");
    core.keys("<C-w>v");
    let (view, width) = (core.active(), |core: &Core, view| core.areas().iter().find(|(v, _)| *v == view).map(|(_, a)| a.width));
    core.resize(view, 20, 40);
    core.keys("10<C-w>>");
    assert!((width(&core, view).unwrap() - 0.625).abs() < 0.001);
    core.keys("<C-w>=");
    assert_eq!(width(&core, view), Some(0.5));
    core.keys("<C-w>z");
    assert_eq!((core.areas().len(), width(&core, view)), (1, Some(1.0)));
    core.keys("<C-w>z<C-w>J");
    assert_eq!((core.areas().len(), width(&core, view)), (2, Some(1.0)));
}

#[test]
fn a_mode_is_a_splits_own() {
    let (mut core, _) = with("one two\n");
    let first = core.active();
    core.keys("<C-w>vvw");
    assert_eq!(core.cursors(core.active())[0].selection.unwrap().shape, Shape::Chars);
    let selecting = core.active();
    core.focus(first);
    assert_eq!((core.mode(), core.cursors(selecting)[0].selection), (Mode::Normal, None));
    core.keys("<C-v>");
    assert_eq!((core.mode(), core.cursors(first)[0].selection.unwrap().shape), (Mode::VisualBlock, Shape::Block));
}

// Scrolling and rows.

#[test]
fn scrolling() {
    let (mut core, _) = with(&numbered(100));
    let view = core.active();
    core.resize(view, 10, 80);
    for (keys, line, top) in [
        ("<C-d>", 5, 5),
        ("<C-u>", 0, 0),
        ("<C-f>", 8, 8),
        ("<C-b>", 8, 0),
        ("50G", 49, 45),
        ("zt", 49, 49),
        ("zb", 49, 40),
        ("H", 40, 40),
        ("L", 49, 40),
        ("M", 44, 40),
        ("3H", 42, 40),
        ("2L", 48, 40),
        ("G", 99, 90),
        ("<C-d>", 99, 90),
        ("gg", 0, 0),
        ("12j", 12, 3),
        ("3<C-d>", 15, 6),
        ("<C-d>", 18, 9),
    ] {
        core.keys(keys);
        assert_eq!((at(&core).0, core.top(view)), (line, top), "{keys}");
    }
}

/// As in Vim with `scrolloff`.
#[test]
fn rows_around_the_cursor() {
    let (mut core, _) = with(&numbered(100));
    let view = core.active();
    core.resize(view, 11, 80);
    core.keys(":set so=3<CR>");
    for (keys, line, top) in [
        ("7j", 7, 0),
        ("j", 8, 1),
        ("j", 9, 2),
        ("4k", 5, 2),
        ("k", 4, 1),
        ("gg", 0, 0),
        ("50G", 49, 44),
        ("zt", 49, 46),
        ("zb", 49, 42),
        ("H", 45, 42),
        ("L", 49, 42),
        ("G", 99, 89),
        ("4k", 95, 89),
        ("L", 99, 89),
        ("8k", 91, 88),
        ("<C-b>", 86, 79),
    ] {
        core.keys(keys);
        assert_eq!((at(&core).0, core.top(view)), (line, top), "{keys}");
    }
    // The wheel takes the cursor along by them, and a click moves nothing.
    core.keys("gg");
    core.scroll(view, 2, 0);
    assert_eq!((at(&core).0, core.top(view)), (5, 2));
    core.pointer(view, Pos::new(12, 0), Press::Down(1));
    assert_eq!((at(&core).0, core.top(view)), (12, 2));
    core.keys("l");
    assert_eq!((at(&core).0, core.top(view)), (12, 5));
    // More than there are: the cursor is in the middle.
    core.keys(":set so=99<CR>50Gj");
    assert_eq!((at(&core).0, core.top(view)), (50, 45));
    core.keys("5k");
    assert_eq!((at(&core).0, core.top(view)), (45, 40));
    // A line with more rows than the split still shows.
    let mut core = with(&format!("a\n{}\nb\n", "abcdefghij".repeat(20))).0;
    let view = core.active();
    core.resize(view, 5, 10);
    core.keys(":set so=2<CR>j");
    assert_eq!((at(&core).0, core.top(view)), (1, 1));
}

#[test]
fn the_bracket_that_goes_with_one() {
    let (mut core, file) = with("f(a[1], {\n  b()\n})\n");
    let view = core.active();
    core.keys(":set noautopairs<CR>");
    let mut pair = |keys: &str| {
        core.keys(keys);
        core.brackets(view).map(|p| p.map(|p| (p.line, p.byte)))
    };
    assert_eq!(pair(""), None);
    assert_eq!(pair("l"), Some([(0, 1), (2, 1)]));
    assert_eq!(pair("%"), Some([(2, 1), (0, 1)]));
    assert_eq!(pair("h"), Some([(2, 0), (0, 8)]));
    assert_eq!(pair("gg0f]"), Some([(0, 5), (0, 3)]));
    // While typing it is the one before the cursor too; and only one that has another.
    assert_eq!(pair("a"), Some([(0, 5), (0, 3)]));
    assert_eq!(pair("("), Some([(0, 6), (2, 1)]));
    assert_eq!(pair("<Esc>ugg0i("), None);
    assert_eq!(pair("<Esc>ul:"), None);
    assert_eq!(pair("<Esc>:set nomatchparen<CR>"), None);
    // One that doesn't show isn't looked for.
    core.keys(":set matchparen<CR>gg0l");
    core.resize(view, 1, 80);
    assert_eq!(core.brackets(view), None);
    assert_eq!(core.text(file).lines().count(), 3);
}

#[test]
fn closing_brackets_come_as_one_types() {
    let after = |text: &str, keys: &str| {
        let (mut core, file) = with(text);
        core.keys(keys);
        core.text(file) + "\n"
    };
    for (text, keys, then) in [
        ("\n", "if(a[1]<Esc>", "f(a[1])\n"),
        ("\n", "if(a[1])x<Esc>", "f(a[1])x\n"),
        ("\n", "i\"a\"b<Esc>", "\"a\"b\n"),
        ("\n", "i`a<Esc>", "`a`\n"),
        ("\n", "idon't<Esc>", "don't\n"),
        ("word\n", "i(<Esc>", "()word\n"),
        // Not after a backslash, where a string ends, or for the third of three.
        ("\n", "i\\(<Esc>", "\\(\n"),
        ("\"abc\n", "A\"<Esc>", "\"abc\"\n"),
        ("\n", "i```sh<Esc>", "```sh\n"),
        ("x)\n", "a)y<Esc>", "x)y\n"),
        ("\n", "i(<BS>x<Esc>", "x\n"),
        ("\n", "i([<BS><BS>x<Esc>", "x\n"),
        ("(a)\n", "a<BS>x<Esc>", "xa)\n"),
        // Enter between brackets.
        ("  \n", ":set sw=2 et<CR>Af {<CR>x<CR>y<Esc>", "  f {\n    x\n    y\n  }\n"),
        ("\n", ":set sw=4<CR>i{<CR><Esc>", "{\n\n}\n"),
        ("\n", "i\"<CR>x<Esc>", "\"\nx\"\n"),
        // `.` does the same, and it is one step to undo.
        ("a\nb\n", "A(x)y<Esc>j.", "a(x)y\nb(x)y\n"),
        ("a\nb\n", ":set sw=2 et<CR>A{<CR>x<Esc>jj.", "a{\n  x\n}\nb{\n  x\n}\n"),
        ("a\nb\n", "A(<BS>x<Esc>j.", "ax\nbx\n"),
        ("a\n", "A(x[<CR>y<Esc>u", "a\n"),
        ("a\n", "A(x)y<Esc>u<C-r>", "a(x)y\n"),
        // What goes to several places is only what is typed.
        ("\n", "3i(x)<Esc>", "(x)(x)(x)\n"),
        ("a\nb\n", "<C-v>jI(<Esc>", "(a\n(b\n"),
        ("abc\n", "R(<Esc>", "(bc\n"),
        ("\n", ":set noautopairs<CR>i(<Esc>", "(\n"),
        // Each of several cursors has its own.
        ("a\nb\n", "A<C-Down>(x)y<Esc>", "a(x)y\nb(x)y\n"),
        // A macro does what the keys did.
        ("a\nb\n", "qqA(x<Esc>jq@q", "a(x)\nb(x)\n"),
        ("a\nb\n", "qqA(x)<Esc>jq@q", "a(x)\nb(x)\n"),
    ] {
        assert_eq!(after(text, keys), then, "{text:?} {keys}");
    }
    let (mut core, _) = with("\n");
    core.keys("i{<CR>");
    assert_eq!(at(&core), (1, 1));
    core.keys("<Esc>");
    // What is pasted is as it was.
    let (mut core, file) = with("\n");
    core.keys("i");
    core.key(ed_proto::Key::Text("(".into()));
    assert_eq!(core.text(file), "(");
}

#[test]
fn what_goes_around_a_text() {
    for (text, keys, then) in [
        ("one two", "gsaiw)", "(one) two"),
        ("one two", "gsaw(", "( one ) two"),
        ("one two", "wgsaw\"x", "one \"wo\""),
        ("one two", "vegsa]", "[one] two"),
        ("  one\n  two\nx", "Vjgsa}", "  {one\n  two}\nx"),
        ("ab\nab", "l<C-v>jgsa*", "a*b*\na*b*"),
        ("f(a, b)", "f(gsa%[", "f[ (a, b) ]"),
        ("f(a b)", "fbgsd)", "fa b"),
        ("f( a b )", "fbgsd(", "fa b"),
        ("f(a b)", "fbgsdf", "a b"),
        ("(a (b))", "fb2gsd)", "a (b)"),
        ("say \"a b\"", "fbgsr\"'", "say 'a b'"),
        ("(a [b])", "fbgsrb}", "(a {b})"),
        ("<i>a</i>", "fagsdt", "a"),
        // `.` does each again, and each is a step to undo.
        ("one two", "gsaiw)f.fw.", "(one) (two)"),
        ("(a) (b)", "gsd)f(.", "a b"),
        ("'a' 'b'", "gsr'\"$.", "\"a\" \"b\""),
        ("one two", "gsaiw)wgsaiw]u", "(one) two"),
        ("(a)", "gsd)u", "(a)"),
        // Nothing to do.
        ("one", "gsaiwx", "one"),
        ("one", "gsd)", "one"),
        ("one", "gsaiw<Esc>x", "ne"),
        ("one two", "gsx", "one two"),
        // At each of several cursors.
        ("one\ntwo", "<C-Down>gsaiw)", "(one)\n(two)"),
        ("one\ntwo", "qqgsaiw)jq@q", "(one)\n(two)"),
    ] {
        let (mut core, file) = with(text);
        core.keys(keys);
        assert_eq!(core.text(file), then, "{text:?} {keys}");
        assert_eq!(core.mode(), Mode::Normal, "{keys}");
    }
    let (mut core, _) = with("one two");
    core.keys("wgsaiw)");
    assert_eq!(at(&core), (0, 5));
    core.keys("gsr){");
    assert_eq!(at(&core), (0, 6));
    core.keys("gsd{");
    assert_eq!(at(&core), (0, 4));
}

#[test]
fn going_to_what_is_around_a_text() {
    let (mut core, _) = with("<b>(one two)</b>");
    let mut to = |keys: &str| {
        core.keys(keys);
        at(&core).1
    };
    assert_eq!((to("ft"), to("gsf)"), to("gsf)"), to("gsf)")), (8, 11, 3, 11));
    assert_eq!((to("hgsF)"), to("gsF)"), to("0ft2gsf)")), (3, 11, 3));
    // Both ends of a longer one.
    assert_eq!((to("ftgsft"), to("gsft"), to("gsft"), to("gsft")), (12, 15, 0, 2));
    assert_eq!(to("ftgsf]"), 8, "there is none");
    // It is marked until the next key.
    core.keys("gsh)");
    let marked = |core: &Core| core.shown_around().iter().map(|r| r.start.byte..r.end.byte).collect::<Vec<_>>();
    assert_eq!(marked(&core), [3..4, 11..12]);
    core.keys("l");
    assert_eq!(marked(&core), []);
    assert_eq!(core.text(core.file_of(core.active()).unwrap()), "<b>(one two)</b>");
}

#[test]
fn the_word_at_the_cursor() {
    let (mut core, _) = with("one two\none_two one\n+ one\n\n\none\n");
    let view = core.active();
    core.resize(view, 3, 80);
    let mut marked = |keys: &str| {
        core.keys(keys);
        core.cursor_words(view).iter().map(|r| (r.start.line, r.start.byte, r.end.byte)).collect::<Vec<_>>()
    };
    assert_eq!(marked("l"), [(0, 0, 3), (1, 8, 11), (2, 2, 5)]);
    // Only one is none, and so are blanks and signs.
    assert_eq!((marked("w"), marked("h"), marked("jj0")), (vec![], vec![], vec![]));
    assert_eq!((marked("wv"), marked("<Esc>i")), (vec![], vec![]));
    assert_eq!(marked("<Esc>:set nocursorword<CR>"), []);
}

#[test]
fn jumping_by_letters() {
    let text = "foo bar\nfob baz\nfoo end\nx";
    let (mut core, file) = with(text);
    let view = core.active();
    let letters = |core: &Core| core.leaping(view).map(|l| l.places.iter().map(|(r, c)| (r.start.line, r.start.byte, c.unwrap_or(' '))).collect::<Vec<_>>());
    core.keys("s");
    assert_eq!(letters(&core), Some(vec![]));
    core.keys("ba");
    // (After `b`, `a` could have been more of what is typed, and `d` was for the end of `fob`.)
    assert_eq!(letters(&core), Some(vec![(0, 4, 's'), (1, 4, 'f')]));
    core.keys("f");
    assert_eq!((letters(&core), at(&core)), (None, (1, 4)));
    core.keys("<C-o>");
    assert_eq!(at(&core), (0, 0));
    // Back, only as far as what is before; a letter stays with its place.
    core.keys("GSf");
    assert_eq!(letters(&core), Some(vec![(2, 0, 'a'), (1, 0, 's'), (0, 0, 'd')]));
    core.keys("ob");
    assert_eq!(letters(&core), Some(vec![(1, 0, 's')]));
    core.keys("<BS><BS><BS>");
    assert_eq!(letters(&core), Some(vec![]));
    core.keys("fo<CR>");
    assert_eq!(at(&core), (2, 0));
    core.keys("sx<Esc>");
    assert_eq!((letters(&core), at(&core)), (None, (2, 0)));
    core.keys("sq");
    assert_eq!((letters(&core), at(&core)), (None, (2, 0)));
    assert!(said(&mut core).iter().any(|s| s.contains("There is no q after")));
    // For an operator and a selection.
    core.keys("ggdsend<CR>");
    assert_eq!(core.text(file), "end\nx");
    for (keys, then) in [
        ("dsbas", "bar\nfob baz\nfoo end\nx"),
        ("dsfo<CR>.", "foo end\nx"),
        ("d2sfo<CR>", "foo end\nx"),
        ("dsq", text),
        ("dsf<Esc>x", "oo bar\nfob baz\nfoo end\nx"),
        ("vsbar<CR>d", "ar\nfob baz\nfoo end\nx"),
        ("$dSo<CR>", "for\nfob baz\nfoo end\nx"),
        // A macro doesn't depend on the letters.
        ("qqsfosxq0@q", "foo bar\nfob baz\noo end\nx"),
        (":set nojumplabels<CR>sX<Esc>", "Xoo bar\nfob baz\nfoo end\nx"),
        ("<C-Down>sba<CR>x", "foo bar\nfob az\nfoo end\nx"),
    ] {
        let (mut core, file) = with(text);
        core.keys(keys);
        assert_eq!(core.text(file), then, "{keys}");
    }
}

#[test]
fn where_new_splits_go() {
    for (keys, there) in [("<C-w>v", (false, false)), (":sp<CR>", (false, false)), (":set spr<CR><C-w>v", (true, false)), (":set spr<CR>:vs<CR>", (true, false)), (":set sb<CR><C-w>s", (false, true)), (":set sb<CR>:sp<CR>", (false, true))] {
        let (mut core, _) = with("a\n");
        let old = core.active();
        core.keys(keys);
        let areas = core.areas();
        let of = |v| areas.iter().find(|(id, _)| *id == v).unwrap().1;
        let (new, old) = (of(core.active()), of(old));
        assert_eq!((new.x > old.x, new.y > old.y), there, "{keys}");
    }
}

#[test]
fn rows_of_a_long_line() {
    let (mut core, _) = with("abcdefghijklmnopqrstuvwxy\nsecond\n");
    let view = core.active();
    core.resize(view, 10, 10);
    for (keys, place) in [("3lgj", (0, 13)), ("gj", (0, 23)), ("gj", (1, 3)), ("2gk", (0, 13)), ("j", (1, 5)), ("k", (0, 13)), (":set nowrap<CR>gj", (1, 5)), ("gk", (0, 13))] {
        core.keys(keys);
        assert_eq!(at(&core), place, "{keys}");
    }
    core.keys(":set wrap<CR>0dgj");
    assert_eq!(core.text_of_line(core.file_of(view).unwrap(), 0), "klmnopqrstuvwxy");
}

#[test]
fn the_column_stays() {
    let (mut core, _) = with("abcdef\nab\n\nabcdef\n\tx\nabcdefghijkl\n");
    for (keys, place) in [("4ljjj", (3, 4)), ("$kkk", (0, 5)), ("jj", (2, 0)), ("jj", (4, 1)), ("j", (5, 11)), ("03lk", (4, 0)), ("j", (5, 3)), ("G", (5, 3)), ("gg", (0, 3))] {
        core.keys(keys);
        assert_eq!(at(&core), place, "{keys}");
    }
}

// Searching, messages and options.

#[test]
fn searching_shows_matches() {
    let (mut core, _) = with("foo bar\nFoo (x)\n");
    let view = core.active();
    let matches = |core: &Core| core.matches(view, 0..9).iter().map(|m| (m.start.line, m.start.byte)).collect::<Vec<_>>();
    core.keys("/fo");
    assert_eq!((core.mode(), core.line(), matches(&core)), (Mode::Line, Some(('/', "fo", 2)), vec![(0, 0)]));
    core.keys(r"o\c");
    assert_eq!(matches(&core), [(0, 0), (1, 0)]);
    core.keys("<CR>");
    assert_eq!((at(&core), matches(&core).len()), ((1, 0), 2));
    core.keys(":noh<CR>");
    assert!(matches(&core).is_empty());
    core.keys("n");
    assert_eq!((at(&core), matches(&core).len()), ((0, 0), 2));
    core.keys(":set ic scs<CR>/Foo<CR>");
    assert_eq!((at(&core), matches(&core)), ((1, 0), vec![(1, 0)]));
    core.take();
    core.keys(r"/\(foo\|x\)<CR>");
    assert!(said(&mut core)[0].contains("(foo|x)"));
    core.keys("/<Up><Up><CR>");
    assert_eq!(matches(&core), [(1, 0)]);
}

#[test]
fn asking_at_each_match() {
    let (mut core, file) = with("a b a\na\n");
    core.keys(":%s/a/X/gc<CR>");
    assert_eq!((core.mode(), core.asked()), (Mode::Confirm, Some(Pos::new(0, 0)..Pos::new(0, 1))));
    core.keys("n");
    assert_eq!(core.asked(), Some(Pos::new(0, 4)..Pos::new(0, 5)));
    core.keys("yy");
    assert_eq!((core.mode(), core.asked(), core.text(file).as_str()), (Mode::Normal, None, "a b X\nX"));
    core.keys("u");
    assert_eq!(core.text(file), "a b a\na");
}

#[test]
fn commands_that_make_no_sense() {
    let (mut core, file) = with("one\ntwo\n");
    for keys in [":nothing<CR>", ":9d<CR>", ":2,1d<CR>", ":'zd<CR>", ":set spell<CR>", ":%s/[/x/<CR>", ":%s/zzz/x/<CR>", ":m<CR>", ":sort x<CR>", ":3w<CR>", "/zzz<CR>", "@z", "\"&"] {
        core.keys(keys);
        assert_eq!(said(&mut core).len(), 1, "{keys}");
        assert_eq!((core.mode(), core.text(file).as_str(), core.modified(file)), (Mode::Normal, "one\ntwo", false), "{keys}");
    }
}

#[test]
fn options_are_for_the_file_and_split() {
    let (mut core, a) = with("one\n");
    let first = core.active();
    core.keys(":set nu sw=2 et<CR>>>");
    assert_eq!((core.text(a).as_str(), core.look(first).number), ("  one", true));
    core.keys("<C-w>v:set nonu<CR>");
    assert_eq!((core.look(first).number, core.look(core.active()).number), (true, false));
    core.take();
    core.keys(":set sw?<CR>");
    assert_eq!(said(&mut core), ["shiftwidth=2"]);
    core.set_indent(a, ed_core::Indent { tabstop: 4, shiftwidth: 4, expandtab: false });
    core.keys(">>");
    assert_eq!(core.text(a), "\t  one");
}

// The clipboard and macros.

#[derive(Clone, Default)]
struct System(Arc<Mutex<Option<String>>>);

impl Clipboard for System {
    fn get(&mut self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }

    fn set(&mut self, text: &str) {
        *self.0.lock().unwrap() = Some(text.to_owned());
    }
}

#[test]
fn the_systems_clipboard() {
    let system = System::default();
    let mut core = Core::with(Options::default(), Box::new(system.clone()), Box::new(Cells));
    let file = core.open("/a", "one two\nthree\n", None, None);
    core.keys("yiw");
    assert_eq!(*system.0.lock().unwrap(), None);
    core.keys("\"+yy");
    assert_eq!(system.0.lock().unwrap().as_deref(), Some("one two\n"));
    core.keys("j\"*p");
    assert_eq!(core.text(file), "one two\nthree\none two");
    *system.0.lock().unwrap() = Some("a\r\nb".into());
    core.keys("gg\"+P");
    assert_eq!(core.text(file), "a\nbone two\nthree\none two");
    assert_eq!(core.register('0'), Some(("one".into(), false)));
    // It can be what is used without a name.
    core.keys(":set clipboard=unnamed<CR>ggyy");
    assert_eq!(system.0.lock().unwrap().as_deref(), Some("a\n"));
    *system.0.lock().unwrap() = Some("theirs".into());
    core.keys("P");
    assert!(core.text(file).starts_with("theirsa\n"));
    core.keys("dd");
    assert_eq!((system.0.lock().unwrap().as_deref(), core.register('0')), (Some("theirsa\n"), Some(("a\n".into(), true))));
    core.keys("p");
    assert!(core.text(file).contains("\ntheirsa\n"));
    // Several cursors have each their own.
    let mut core = Core::with(Options::default(), Box::new(system.clone()), Box::new(Cells));
    let file = core.open("/a", "a 1\nb 2\n", None, None);
    core.keys(":set cb=unnamed<CR><C-Down>yiw$p");
    assert_eq!((core.text(file).as_str(), system.0.lock().unwrap().as_deref()), ("a 1a\nb 2b", Some("a\nb")));
}

#[test]
fn pasting_from_the_menu() {
    let (mut core, file) = with("one\n");
    core.key(ed_proto::Key::Text("a\nb".into()));
    assert_eq!(core.text(file), "a\nbone");
    core.keys("Go");
    core.key(ed_proto::Key::Text("x<Esc>".into()));
    core.keys("<Esc>u");
    assert_eq!(core.text(file), "a\nbone");
    core.keys("gg:");
    core.key(ed_proto::Key::Text("s/a/z/".into()));
    core.keys("<CR>");
    assert_eq!(core.text(file), "z\nbone");
}

#[test]
fn macros() {
    let (mut core, file) = with(&"a b\n".repeat(5));
    core.keys("qx");
    assert_eq!(core.recording(), Some('x'));
    core.keys("wiz<Esc>0jq");
    assert_eq!(core.recording(), None);
    // It ends at the last line, where `j` fails, and is one step to undo.
    core.keys("99@x");
    assert_eq!(core.text(file), ["a zb"; 5].join("\n"));
    core.keys("u");
    assert_eq!(core.text(file), "a zb\na b\na b\na b\na b");
    // One that plays itself ends too.
    core.keys("ggqyq qyA!<Esc>j@yq@y");
    assert!(core.text(file).ends_with("a b!"));
}

// Speed.

#[test]
fn a_large_file() {
    let text = "    let value = compute(first, second) + 1;\n".repeat(200_000);
    let (mut core, file) = with(&text);
    let start = std::time::Instant::now();
    core.keys("100000Goanother line<Esc>k.jddup/zzz<CR>ggG50%");
    assert_eq!(core.line_count(file), 200_003);
    // (In a debug build. Released it is some 20 times faster.)
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

/// Only this crate may see vimlet, so that it can be replaced.
#[test]
fn nothing_else_uses_vimlet() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for entry in std::fs::read_dir(crates).unwrap() {
        let path = entry.unwrap().path();
        let manifest = std::fs::read_to_string(path.join("Cargo.toml")).unwrap_or_default();
        assert!(path.ends_with("ed-core") || !manifest.contains("vimlet"), "{}", path.display());
    }
}

// The mouse.

fn cursor(core: &Core) -> (Pos, Option<Pos>) {
    let c = core.cursors(core.active())[0];
    (c.pos, c.selection.map(|s| s.anchor))
}

#[test]
fn clicks_put_the_cursor_and_select() {
    let mut core = with("one two\nthree four\nfive").0;
    let view = core.active();
    core.pointer(view, Pos::new(1, 6), Press::Down(1));
    assert_eq!((core.mode(), cursor(&core)), (Mode::Normal, (Pos::new(1, 6), None)));
    // Past the line's end is its last character.
    core.pointer(view, Pos::new(0, 7), Press::Down(1));
    assert_eq!(cursor(&core).0, Pos::new(0, 6));
    core.pointer(view, Pos::new(1, 2), Press::Down(2));
    assert_eq!((core.mode(), cursor(&core)), (Mode::Visual, (Pos::new(1, 4), Some(Pos::new(1, 0)))));
    core.pointer(view, Pos::new(1, 2), Press::Down(3));
    assert_eq!((core.mode(), cursor(&core).0.line), (Mode::VisualLine, 1));
    core.keys("d");
    assert_eq!(core.text(core.file_of(view).unwrap()), "one two\nfive");
    // A click ends what was begun.
    core.keys("d");
    core.pointer(view, Pos::new(0, 4), Press::Down(1));
    core.keys("w");
    assert_eq!(core.text(core.file_of(view).unwrap()), "one two\nfive");
    core.keys("/tw");
    core.pointer(view, Pos::new(0, 1), Press::Down(1));
    assert_eq!((core.mode(), core.line()), (Mode::Normal, None));
}

#[test]
fn dragging_selects_and_goes_back() {
    let mut core = with("one two\nthree four\nfive").0;
    let view = core.active();
    core.pointer(view, Pos::new(0, 4), Press::Down(1));
    core.pointer(view, Pos::new(0, 4), Press::Drag);
    assert_eq!(core.mode(), Mode::Normal);
    core.pointer(view, Pos::new(1, 2), Press::Drag);
    assert_eq!((core.mode(), cursor(&core)), (Mode::Visual, (Pos::new(1, 2), Some(Pos::new(0, 4)))));
    core.pointer(view, Pos::new(0, 1), Press::Drag);
    assert_eq!(cursor(&core), (Pos::new(0, 1), Some(Pos::new(0, 4))));
    core.keys("y");
    assert_eq!(core.register('"'), Some(("ne t".into(), false)));
    core.pointer(view, Pos::new(0, 0), Press::Down(1));
    core.pointer(view, Pos::new(0, 2), Press::Extend);
    core.keys("d");
    assert_eq!(core.text_of_line(core.file_of(view).unwrap(), 0), " two");
}

#[test]
fn a_click_while_inserting_goes_on_there() {
    let mut core = with("one\ntwo").0;
    let view = core.active();
    core.keys("ix");
    core.pointer(view, Pos::new(1, 3), Press::Down(1));
    assert_eq!((core.mode(), cursor(&core).0), (Mode::Insert, Pos::new(1, 3)));
    core.keys("yz<C-w>");
    assert_eq!(core.text(core.file_of(view).unwrap()), "xone\ntwo");
    core.pointer(view, Pos::new(0, 1), Press::Down(1));
    core.pointer(view, Pos::new(0, 3), Press::Drag);
    assert_eq!((core.mode(), cursor(&core)), (Mode::Visual, (Pos::new(0, 3), Some(Pos::new(0, 1)))));
}

#[test]
fn scrolling_takes_the_cursor_along() {
    let lines: Vec<String> = (0..100).map(|n| format!("line {n}")).collect();
    let mut core = with(&lines.join("\n")).0;
    let view = core.active();
    core.resize(view, 10, 20);
    core.keys("w");
    core.scroll(view, 3, 0);
    assert_eq!((core.top(view), cursor(&core).0), (3, Pos::new(3, 5)));
    core.scroll(view, 3, 0);
    core.scroll(view, -6, 0);
    assert_eq!((core.top(view), cursor(&core).0), (0, Pos::new(6, 5)));
    core.scroll(view, 1000, 0);
    assert_eq!((core.top(view), cursor(&core).0.line), (99, 99));
    core.scroll_to(view, 50);
    assert_eq!((core.top(view), cursor(&core).0.line), (50, 59));
    // A split that isn't the active one.
    core.keys("<C-w>v");
    let other = core.active();
    core.scroll_to(view, 0);
    assert_eq!((core.active(), core.top(view), core.cursors(view)[0].pos), (other, 0, Pos::new(9, 5)));
    // With a selection.
    core.focus(view);
    core.keys("gg0v");
    core.scroll(view, 2, 0);
    assert_eq!((core.mode(), cursor(&core)), (Mode::Visual, (Pos::new(2, 0), Some(Pos::new(0, 0)))));
}

#[test]
fn lines_longer_than_the_split() {
    let mut core = with(&format!("{}\nend", "abcdefghij".repeat(10))).0;
    let view = core.active();
    core.resize(view, 4, 10);
    core.keys("$");
    assert_eq!((core.top(view), core.skipped(view)), (0, (6, 0)));
    core.keys("0");
    assert_eq!(core.skipped(view), (0, 0));
    core.keys(":set nowrap<CR>$");
    assert_eq!(core.skipped(view), (0, 90));
    core.scroll(view, 0, -30);
    assert_eq!((core.skipped(view), cursor(&core).0.byte), ((0, 60), 69));
    core.scroll(view, 0, 1000);
    assert_eq!((core.skipped(view), cursor(&core).0.byte), ((0, 99), 99));
    core.keys("j");
    assert_eq!(core.skipped(view), (0, 2));
}

#[test]
fn a_register_while_typing() {
    let mut core = with("one two\nthree").0;
    let file = core.file_of(core.active()).unwrap();
    core.keys("yiwjA <C-r>0!<C-r>~?<Esc>");
    assert_eq!(core.text(file), "one two\nthree one!?");
    core.keys("yyggP:s/<C-r>+x/y/<Esc>:<C-r>0");
    assert_eq!(core.line().map(|l| l.1.to_owned()), Some("three one!?".into()));
}

#[test]
fn splits_by_mouse() {
    let mut core = with("text").0;
    let first = core.active();
    core.split_view(first, Side::Right);
    let second = core.active();
    core.move_divider(0, Some(0.25));
    assert_eq!(core.areas()[0].1.width, 0.25);
    core.move_view(first, second, Place::Beside(Side::Down));
    assert_eq!((core.active(), core.areas()[1].0, core.areas()[1].1.y), (first, first, 0.5));
    core.move_view(first, second, Place::Swap);
    assert_eq!(core.areas()[0].0, first);
    core.close_view(first);
    assert_eq!((core.active(), core.areas().len()), (second, 1));
}

#[test]
fn options_for_all_files() {
    let mut core = with("\tone").0;
    let first = core.file_of(core.active()).unwrap();
    let second = core.open("/b", "\ttwo", Some(Side::Right), None);
    assert_eq!(core.configure("ts=4"), Ok(()));
    assert_eq!(core.configure("number"), Ok(()));
    assert!(core.configure("spell").is_err());
    assert_eq!([first, second].map(|f| core.indent_of(f).tabstop), [4, 4]);
    assert!(core.areas().iter().all(|(v, _)| core.look(*v).number));
    // Unsaved text that comes back.
    core.replace(second, "\tthree");
    assert!(core.modified(second));
    core.keys("u");
    assert!(!core.modified(second) && core.text(second) == "\ttwo");
}

#[test]
fn what_is_selected_on_each_line() {
    let mut core = with("one two\nsée\n\nlast line").0;
    let of = |core: &Core| core.selected_on(0..9).into_iter().map(|(line, r)| (line, r.start, r.end)).collect::<Vec<_>>();
    assert_eq!(of(&core), []);
    // (The next line is shorter, so the cursor is on its line break, as in Vim.)
    core.keys("wvj");
    assert_eq!(of(&core), [(0, 4, 8), (1, 0, 5)]);
    core.keys("h");
    assert_eq!(of(&core), [(0, 4, 8), (1, 0, 4)]);
    core.keys("$");
    assert_eq!(of(&core), [(0, 4, 8), (1, 0, 5)]);
    core.keys("V");
    assert_eq!(of(&core), [(0, 0, 8), (1, 0, 5)]);
    assert_eq!(core.selected_on(1..9).len(), 1);
    // A block, over a line that is too short for it.
    core.keys("<Esc>gg0l<C-v>jjjl");
    assert_eq!(of(&core), [(0, 1, 3), (1, 1, 4), (2, 0, 0), (3, 1, 3)]);
    core.keys("$");
    assert_eq!(of(&core), [(0, 1, 7), (1, 1, 4), (2, 0, 0), (3, 1, 9)]);
}

#[test]
fn keys_that_mean_nothing_do_nothing() {
    let mut core = Core::new();
    let file = core.open("/a", "one\n    two\n", None, None);
    core.keys("<M-[><F5><D-x><C-Left>j<M-d>d<F1>d");
    assert_eq!(core.text(file), "one");
    core.keys("A<S-CR>x<M-e>Y<S-BS><C-Up><Esc>");
    assert_eq!(core.text(file), "one\nx");
}

// What isn't typed: other programs, servers and the mouse.

#[test]
fn a_text_read_again_brings_its_line_breaks() {
    for (old, new) in [("a\nb", "a\nb\nc\n"), ("a\r\nb\r\n", "a\nb\nc\n"), ("a\nb\n", "a\r\nb\r\nc\r\n"), ("a\nb\n", "a\nb"), ("a\nb\n", "a\r\nb\r\n"), ("a\n", ""), ("", "a"), ("a\r\nb\r\n", "a\r\nb\n")] {
        let (mut core, file) = with(old);
        core.reload(file, new);
        assert_eq!((core.contents(file).as_str(), core.modified(file)), (new, false), "{old:?}");
        core.keys("ix<Esc>");
        assert_eq!(core.contents(file).trim_end(), format!("x{new}").trim_end(), "{old:?}");
        // What isn't saved, such as a recovery copy.
        let (mut core, file) = with(old);
        core.replace(file, new);
        assert_eq!((core.contents(file).as_str(), core.modified(file)), (new, true), "{old:?}");
    }
}

#[test]
fn a_question_ends_when_the_text_is_changed_otherwise() {
    let text: String = (1..=9).map(|n| format!("line {n} abc\n")).collect();
    let on_line = |line, new: &str| vec![(Pos::new(line, 0)..Pos::new(line, 0), new.to_owned())];
    type Way<'a> = &'a dyn Fn(&mut Core, FileId);
    let ways: [(&str, Way); 3] = [
        ("read again", &|core, file| core.reload(file, "one\n")),
        ("a server", &|core, file| core.apply(file, on_line(0, "new\n")).unwrap()),
        ("another split", &|core, _| {
            let other = core.areas().into_iter().map(|(view, _)| view).find(|v| *v != core.active()).unwrap();
            core.focus(other);
        }),
    ];
    for (what, change) in ways {
        let (mut core, file) = with(&text);
        core.open("/b", "one\n", Some(Side::Left), None);
        core.keys("<C-w>l:%s/abc/x/gc<CR>y");
        assert_eq!(core.mode(), Mode::Confirm);
        change(&mut core, file);
        assert_eq!((core.mode(), core.asked()), (Mode::Normal, None), "{what}");
        let now = core.text(file);
        core.keys("y<Esc>");
        assert_eq!(core.text(file), now, "{what}");
    }
    // In another file it goes on.
    let (mut core, file) = with(&text);
    let other = core.add_file("/b", "abc\n");
    core.keys(":%s/abc/x/gc<CR>y");
    core.apply(other, on_line(0, "new\n")).unwrap();
    core.keys("a");
    assert_eq!(core.text(file), text.replace("abc", "x").trim_end());
    // What was replaced before is one step to undo.
    let (mut core, file) = with(&text);
    core.keys(":%s/abc/x/gc<CR>yy");
    core.apply(file, on_line(0, "new\n")).unwrap();
    assert_eq!(said(&mut core), ["The text was changed, so :s doesn't ask any further"]);
    core.keys("u");
    assert_eq!(core.text(file), text.trim_end());
}

#[test]
fn typing_in_front_of_a_mark_that_joins() {
    // (A vowel sign, half a flag, an accent, a skin color.)
    for (text, keys) in [("\u{93e}\u{92e}", "i\u{915}"), ("\u{1f1f8}b", "i\u{1f1fa}"), ("\u{301}b", "iw"), ("\u{1f3fd}b", "i\u{1f44d}"), ("\u{301}b", "3iw"), ("\u{1f1f8}b", "R\u{1f1fa}\u{1f1fa}")] {
        let (mut core, file) = with(&format!("{text}\n"));
        core.keys(keys);
        core.keys("x");
        assert!(core.text(file).contains('x'), "{text:?} {keys}: {:?}", core.text(file));
        core.keys("<Esc>");
        assert_eq!(core.mode(), Mode::Normal, "{text:?} {keys}");
        core.keys("u");
        assert_eq!(core.text(file), text, "{text:?} {keys}");
    }
    // What is taken away can join what is around it.
    let (mut core, _) = with("\u{1f1f8}x\u{1f1fa}b\n");
    core.keys("a<Right><BS>y<Esc>");
    assert_eq!(core.mode(), Mode::Normal);
    // The cursor of another split, and one that a server's edit is in front of.
    let (mut core, file) = with("a\u{301}b\n");
    core.keys("<C-w>v");
    core.apply(file, vec![(Pos::new(0, 0)..Pos::new(0, 1), String::new())]).unwrap();
    for _ in 0..2 {
        core.keys("ix<Esc><C-w>h");
        assert_eq!(core.mode(), Mode::Normal);
    }
    assert_eq!(core.text(file).matches('x').count(), 2);
}

#[test]
fn scrolling_ends_a_command_that_isnt_complete() {
    let text: String = (1..=60).map(|n| format!("{}\n", "word ".repeat(1 + n % 2 * 5).trim_end())).collect();
    for begun in ["r", "d", "c", "2d", "f", "\"a", "g", "z", "<C-w>", "ds", "m", "vi"] {
        let (mut core, file) = with(&text);
        core.resize(core.active(), 10, 40);
        core.keys("$");
        core.keys(begun);
        core.scroll(core.active(), 21, 0);
        assert!(!core.is_pending(), "{begun}");
        core.keys("w<Esc>");
        assert_eq!((core.text(file).as_str(), core.mode()), (text.trim_end(), Mode::Normal), "{begun}");
    }
    // Where the cursor needn't move, it goes on.
    let (mut core, file) = with(&text);
    core.resize(core.active(), 10, 40);
    core.keys("5Gd");
    core.scroll(core.active(), 1, 0);
    core.keys("d");
    assert_eq!(core.line_count(file), 59);
    // What `:s` asks about stays that.
    core.keys("gg:%s/word/x/c<CR>");
    core.scroll(core.active(), 30, 0);
    core.keys("yq");
    assert!(core.text(file).starts_with('x'));
}

#[test]
fn the_cursor_stays_in_its_line_when_a_server_changes_it() {
    let text: String = (1..=30).map(|n| format!("line {n} abc\n")).collect();
    let part = |a: (u32, u32), b: (u32, u32), new: &str| (Pos::new(a.0, a.1)..Pos::new(b.0, b.1), new.to_owned());
    let own = part((9, 0), (9, 8), "LINE ten");
    let ways = [
        (vec![own.clone()], (9, 5)),
        (vec![part((0, 0), (0, 0), "x\ny\n"), own.clone()], (11, 5)),
        (vec![part((0, 0), (3, 0), ""), own.clone()], (6, 5)),
        // The whole of it is one change, as some servers say it.
        (vec![part((7, 0), (10, 0), "a\nb\nLINE ten\n")], (9, 5)),
        // Its line is gone.
        (vec![part((0, 0), (0, 0), "x\n"), part((7, 0), (11, 0), "line 8 abc\n")], (9, 0)),
    ];
    for typing in [false, true] {
        for (changes, to) in &ways {
            let (mut core, file) = with(&text);
            core.keys(if typing { "10Gfni" } else { "10Gfn" });
            assert_eq!(at(&core), (9, 2));
            core.keys(if typing { "<Right><Right><Right>" } else { "lll" });
            core.apply(file, changes.clone()).unwrap();
            assert_eq!(at(&core), *to, "{typing} {changes:?}: {:?}", core.text(file).lines().nth(to.0 as usize));
        }
    }
}

#[test]
fn a_server_changes_the_place_where_typing_began() {
    for new in ["", "日本語", "a\nb"] {
        let (mut core, file) = with("one two three\n");
        core.keys("wianb");
        core.apply(file, vec![(Pos::new(0, 1)..Pos::new(0, 9), new.to_owned())]).unwrap();
        core.keys("<C-w>x<C-u><Esc>");
        assert_eq!(core.mode(), Mode::Normal);
    }
    // The same for a text read again.
    for keys in ["$ianb", "$Rab", "l<C-v>$Aab"] {
        let (mut core, file) = with("one two three\nmore\n");
        core.keys(keys);
        core.reload(file, "日\n");
        assert_eq!(core.contents(file), "日\n", "{keys}");
        core.keys("<C-w>x<C-u><Esc>");
        assert_eq!(core.mode(), Mode::Normal, "{keys}");
    }
}

// Keys that plain Vim does in another way, or not without more.

#[test]
fn lines_are_indented_by_what_is_around_them() {
    let mut core = Core::new();
    let file = core.open("/a.sv", "module m;\nalways_comb begin\na = 1;\nif (b)\nc = 2;\nend\nendmodule\n", None, None);
    core.configure("sw=2").unwrap();
    core.configure("et").unwrap();
    core.keys("jj==");
    assert_eq!((core.text_of_line(file, 2), at(&core)), ("  a = 1;".into(), (2, 2)));
    core.keys("ugg=G");
    let right = "module m;\n  always_comb begin\n    a = 1;\n    if (b)\n      c = 2;\n  end\nendmodule";
    assert_eq!(core.text(file), right);
    // One step to undo; `.` and a selection.
    core.keys("ujj==j.");
    assert_eq!(core.text(file), "module m;\nalways_comb begin\n  a = 1;\n  if (b)\nc = 2;\nend\nendmodule");
    core.keys("uuggVG=");
    assert_eq!(core.text(file), right);
}

#[test]
fn filling_lines_keeps_the_cursor_or_goes_to_the_last() {
    let (mut core, file) = with("one two three\nfour five six\n\nseven\n");
    core.keys(":set tw=9<CR>jwgwip");
    assert_eq!((core.text(file), at(&core)), ("one two\nthree\nfour five\nsix\n\nseven".into(), (2, 5)));
    core.keys("ugqip");
    assert_eq!(at(&core), (3, 0));
}

#[test]
fn closing_with_and_without_saving() {
    let (mut core, _) = with("one\n");
    core.keys("ZZ");
    let out = core.take();
    assert!(out.iter().any(|o| matches!(o, Out::Quit)) && !out.iter().any(|o| matches!(o, Out::Write { .. })), "{out:?}");
    let (mut core, file) = with("one\n");
    core.keys("xZZ");
    assert!(core.take().iter().any(|o| matches!(o, Out::Write { file: f, .. } if *f == file)));
    let (mut core, _) = with("one\n");
    core.keys("xZQ");
    let out = core.take();
    assert!(out.iter().any(|o| matches!(o, Out::Quit)) && !out.iter().any(|o| matches!(o, Out::Write { .. })), "{out:?}");
}

#[test]
fn a_registers_name_in_capitals_adds_to_it() {
    let (mut core, _) = with("one\ntwo\n");
    core.keys("\"ayyj\"Ayy\"add");
    assert_eq!(core.register('a').unwrap().0, "two\n");
    core.keys("u\"Ayw");
    assert_eq!(core.register('A').unwrap().0, "two\ntwo\n");
    assert_eq!(core.register('1').unwrap().0, "two\n");
    let names: Vec<char> = core.registers().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ['"', '1', 'a']);
}

#[test]
fn a_command_for_many_lines() {
    let (mut core, file) = with("a 1\nb 2\na 3\n");
    // Without a command the lines are only told.
    core.keys(":g/a/<CR>:v/a/<CR>");
    let found: Vec<(String, Vec<u32>)> = core.take().into_iter().filter_map(|o| if let Out::Found { title, at, .. } = o { Some((title, at.iter().map(|p| p.line).collect())) } else { None }).collect();
    assert_eq!(found, [("a".into(), vec![0, 2]), ("a".into(), vec![1])]);
    for (keys, says) in [
        (":g<CR>", "needs a pattern"),
        (":g/z/d<CR>", "Not found: z"),
        (":v/\\d/d<CR>", "Every line has a match: \\d"),
        (":g/a/w<CR>", ":g does only what changes the text, not :write"),
        (":g/a/g/1/d<CR>", ":g does only what changes the text, not :global"),
        (":g/a/s/1/2/c<CR>", ":s can't ask in a :g"),
        (":g/a/nothing<CR>", "There is no command :nothing"),
        (":g/(/d<CR>", "Not a pattern"),
    ] {
        core.keys(keys);
        let said: Vec<String> = core.take().into_iter().filter_map(|o| if let Out::Message { text, .. } = o { Some(text) } else { None }).collect();
        assert!(said.iter().any(|s| s.contains(says)), "{keys}: {said:?}");
        assert_eq!(core.text(file), "a 1\nb 2\na 3");
    }
    // A closed fold is no more than its lines here.
    core.set_folds(file, Some(vec![ed_proto::Fold { first: 0, last: 2, closes: false }]));
    core.keys("ggzc:g/b/d<CR>");
    assert_eq!(core.text(file), "a 1\na 3");
}

#[test]
fn many_lines_dont_take_long() {
    let text: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
    let (mut core, file) = with(&text);
    let start = std::time::Instant::now();
    core.keys(":g/[13579]$/d<CR>");
    assert_eq!(core.text(file).lines().count(), 10_000);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
