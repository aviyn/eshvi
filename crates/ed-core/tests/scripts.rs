//! Macros and plugins, with functions of this file where the engine has Lua.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use ed_core::{Bound, Call, Core, Covered, Kind, Lines, Macro, Out, Scripts, Step, Stopped};
use ed_proto::{keys, FileId, Mode, Pos, Shape};

type Function = Box<dyn Fn(&mut Core, &Call) -> Result<Option<Range<Pos>>, Stopped>>;

/// The scripts, and what was asked of them.
#[derive(Default)]
struct Mine {
    macros: RefCell<BTreeMap<String, Vec<Step>>>,
    commands: Vec<(&'static str, Lines, Function)>,
    functions: Vec<Function>,
    calls: RefCell<Vec<Call>>,
}

impl Scripts for Mine {
    fn record(&self, name: char, steps: Vec<Step>) -> Result<(), String> {
        self.macros.borrow_mut().insert(name.to_string(), steps);
        Ok(())
    }

    fn has_macro(&self, name: &str) -> bool {
        self.macros.borrow().get(name).is_some_and(|m| !m.is_empty())
    }

    fn play(&self, core: &mut Core, name: &str, times: usize) -> Result<usize, Stopped> {
        let steps = self.macros.borrow()[name].clone();
        for time in 1..=times {
            steps.iter().try_for_each(|step| core.do_step(step))?;
            if core.plays_next() {
                return Ok(time);
            }
        }
        Ok(times)
    }

    fn command(&self, name: &str) -> Option<Lines> {
        self.commands.iter().find(|(n, ..)| *n == name).map(|(_, lines, _)| *lines)
    }

    fn run(&self, core: &mut Core, call: &Call) -> Result<Option<Range<Pos>>, Stopped> {
        self.calls.borrow_mut().push(call.clone());
        let function = match call {
            Call::Command { name, .. } => &self.commands.iter().find(|(n, ..)| n == name).unwrap().2,
            Call::Operator { id, .. } | Call::Function { id, .. } | Call::Object { id, .. } | Call::Save { id } | Call::Ended { id } => &self.functions[*id as usize],
            Call::Code(_) => panic!("no Lua here"),
        };
        function(core, call)
    }
}

fn pos(line: u32, byte: u32) -> Pos {
    Pos::new(line, byte)
}

fn wrong() -> Result<Option<Range<Pos>>, Stopped> {
    Err(Stopped::wrong("mine.lua:3: it went wrong"))
}

/// Text in capitals, or in brackets.
fn upper(core: &mut Core, on: Covered) {
    let text = core.text_in(Some(on.from..on.to)).to_uppercase();
    core.put(on.from..on.to, &text);
}

/// What the tests have: `gz` and `g.x` are operators, `gs`, `,,` and (while inserting) `;d`
/// functions, `iz` and `aq` text objects.
fn mine() -> (Rc<Mine>, Vec<Bound>) {
    let functions: Vec<Function> = vec![
        // 0: gz makes capitals.
        Box::new(|core, call| {
            let Call::Operator { on, .. } = call else { panic!() };
            upper(core, *on);
            Ok(None)
        }),
        // 1: gs puts [count] at the line's start.
        Box::new(|core, call| {
            let Call::Function { count, .. } = call else { panic!() };
            let line = core.cursors(core.active())[0].pos.line;
            core.put(pos(line, 0)..pos(line, 0), &format!("[{count:?}]"));
            Ok(None)
        }),
        // 2: ,, changes much, and then goes wrong.
        Box::new(|core, _| {
            core.put(pos(0, 0)..pos(1, 0), "");
            core.do_normal("o", Some("new\nlines"))?;
            core.do_normal("yy", None)?;
            core.do_normal("ma", None)?;
            core.do_search("new")?;
            wrong()
        }),
        // 3: ;d is typed as the text it stands for.
        Box::new(|core, _| {
            let at = core.cursors(core.active())[0].pos;
            core.put(at..at, "2026");
            core.place_cursor(pos(at.line, at.byte + 4));
            Ok(None)
        }),
        // 4: iz is what is between the "|" around the cursor.
        Box::new(|core, _| {
            let at = core.cursors(core.active())[0].pos;
            let line = core.text_of_line(core.here(), at.line as usize);
            let from = line[..at.byte as usize].rfind('|').map(|i| i + 1);
            let to = line[at.byte as usize..].find('|').map(|i| i + at.byte as usize);
            Ok(from.zip(to).map(|(from, to)| pos(at.line, from as u32)..pos(at.line, to as u32)))
        }),
        // 5: aq tries to change something.
        Box::new(|core, _| {
            core.do_normal("x", None)?;
            Ok(None)
        }),
        // 6: gl would leave the file.
        Box::new(|core, _| {
            for keys in ["gt", "<C-w>v", "gd", "<C-o>", ":w<CR>", ":q!<CR>", ":e /b<CR>", ":lua x()<CR>"] {
                assert!(core.do_normal(keys, None).is_err(), "{keys}");
            }
            core.do_normal("u", None).map(|()| None)
        }),
        // 7, 8, 9: before_save.
        Box::new(|core, _| {
            for line in 0..core.line_count(core.here()) {
                let text = core.text_of_line(core.here(), line);
                let kept = text.trim_end().len() as u32;
                core.put(pos(line as u32, kept)..pos(line as u32, text.len() as u32), "");
            }
            Ok(None)
        }),
        Box::new(|core, _| {
            core.put(pos(0, 0)..pos(0, 1), "");
            wrong()
        }),
        Box::new(|core, _| {
            core.put(pos(0, 0)..pos(0, 0), "# saved\n");
            Ok(None)
        }),
        // 10: a key with Option goes to the second line.
        Box::new(|core, _| {
            core.place_cursor(pos(1, 4));
            Ok(None)
        }),
    ];
    let bind = |what, modes: &str, notation: &str, id| Bound { what, modes: modes.into(), keys: keys(notation), id };
    let bound = vec![
        bind(Kind::Operator, "nv", "gz", 0),
        bind(Kind::Operator, "nv", "g.x", 0),
        bind(Kind::Function, "n", "gs", 1),
        bind(Kind::Function, "nv", ",,", 2),
        bind(Kind::Function, "i", ";d", 3),
        bind(Kind::Object, "", "iz", 4),
        bind(Kind::Object, "", "aq", 5),
        bind(Kind::Function, "n", "gl", 6),
        bind(Kind::Function, "n", "<M-p>", 10),
    ];
    let commands: Vec<(&'static str, Lines, Function)> = vec![
        ("Upper", Lines::All, Box::new(|core, call| {
            let Call::Command { lines: Some((first, last)), .. } = call else { panic!() };
            let to = pos(*last as u32, core.text_of_line(core.here(), *last).len() as u32);
            upper(core, Covered { from: pos(*first as u32, 0), to, last: *last as u32, shape: Shape::Lines });
            Ok(None)
        })),
        ("Here", Lines::Cursor, Box::new(|_, _| Ok(None))),
        ("Plain", Lines::None, Box::new(|_, _| Ok(None))),
        ("Wrong", Lines::None, Box::new(|core, _| {
            core.do_cmd("%s/o/0/")?;
            core.do_normal("j", None).map(|()| None)
        })),
        ("Again", Lines::None, Box::new(|core, _| core.do_cmd("Again").map(|()| None))),
    ];
    (Rc::new(Mine { functions, commands, ..Mine::default() }), bound)
}

fn with(text: &str) -> (Core, FileId, Rc<Mine>) {
    let (mine, bound) = mine();
    let mut core = Core::new();
    core.set_scripts(mine.clone());
    core.bind(bound);
    let file = core.open("/a", text, None, None);
    core.take();
    (core, file, mine)
}

/// All of it, with the last line's break.
fn text(core: &Core, file: FileId) -> String {
    core.text(file) + "\n"
}

fn said(core: &mut Core) -> Vec<String> {
    core.take().into_iter().filter_map(|o| if let Out::Message { text, .. } = o { Some(text) } else { None }).collect()
}

fn at(core: &Core) -> (u32, u32) {
    let pos = core.cursors(core.active())[0].pos;
    (pos.line, pos.byte)
}

/// The text after typing `keys`, and the cursor.
fn typed(text: &str, keys: &str) -> (String, (u32, u32)) {
    let (mut core, file, _) = with(text);
    core.keys(keys);
    let result = (core.text(file).trim_end_matches('\n').to_owned(), at(&core));
    assert_eq!(said(&mut core), [""; 0], "{keys}");
    result
}

// Operators.

#[test]
fn hidden_lines_are_a_plugins_too() {
    // (The first three lines are a fold, and the fifth and sixth.)
    let lines = "a:\n    b\n    c\nd\ne:\n    f\ng\n";
    for (keys, upper) in [
        ("zMgzz", "ABC"),
        ("zM2gzz", "ABCD"),
        ("zMgzj", "ABCD"),
        ("zMjgzk", "ABCD"),
        ("zMVgz", "ABC"),
        ("zMVjgz", "ABCD"),
        // As many that show.
        ("zMgzzjj.", "ABCEF"),
        ("zMgzzu", ""),
        ("zM:1Upper<CR>", "ABC"),
        ("zMjgzw", "D"),
        // An operator of Eshvi's own after one of those.
        ("zMgzzjjg~~.", "ABC"),
    ] {
        let expected: String = lines.chars().map(|c| if upper.contains(c.to_ascii_uppercase()) { c.to_ascii_uppercase() } else { c }).collect();
        assert_eq!(typed(lines, keys).0, expected.trim_end(), "{keys}");
    }
    // Where one puts the cursor is shown, and its key can be any.
    let (mut core, ..) = with(lines);
    core.keys("zMG<M-p>");
    assert_eq!((at(&core), core.shown(core.active())[0].clone()), ((1, 4), 0..5));
    core.keys("d<M-p>d<M-q><F5>");
    assert_eq!(said(&mut core), [""; 0]);
    assert_eq!(core.text(core.here()), "a:\n    c\nd\ne:\n    f\ng");
}

#[test]
fn an_operator_takes_any_motion() {
    for (keys, text) in [
        ("gzw", "ONE two\nthree four\nfive"),
        ("wgziw", "one TWO\nthree four\nfive"),
        ("gz2w", "ONE TWO\nthree four\nfive"),
        ("2gzw", "ONE TWO\nthree four\nfive"),
        ("gzz", "ONE TWO\nthree four\nfive"),
        ("2gzz", "ONE TWO\nTHREE FOUR\nfive"),
        ("gzj", "ONE TWO\nTHREE FOUR\nfive"),
        ("jgzG", "one two\nTHREE FOUR\nFIVE"),
        ("gz/fo<CR>", "ONE TWO\nTHREE four\nfive"),
        ("wvjgz", "one TWO\nTHREE four\nfive"),
        ("jVgz", "one two\nTHREE FOUR\nfive"),
        ("g.xw", "ONE two\nthree four\nfive"),
        ("g.xx", "ONE TWO\nthree four\nfive"),
        // Again with "."
        ("gzwj.", "ONE two\nTHREE four\nfive"),
        ("gzzj.j.", "ONE TWO\nTHREE FOUR\nFIVE"),
        ("gzww.", "ONE TWO\nthree four\nfive"),
        ("vegzj.", "ONE two\nTHRee four\nfive"),
        ("gzwu", "one two\nthree four\nfive"),
        ("gzwu<C-r>", "ONE two\nthree four\nfive"),
        ("gzwwgzwuu", "one two\nthree four\nfive"),
        // What is none.
        ("gz<Esc>x", "ne two\nthree four\nfive"),
        ("gzqx", "ne two\nthree four\nfive"),
        ("guw", "one two\nthree four\nfive"),
        ("g~w", "ONE two\nthree four\nfive"),
        ("gzwguu", "one two\nthree four\nfive"),
    ] {
        assert_eq!(typed("one two\nthree four\nfive\n", keys).0, text, "{keys}");
    }
}

#[test]
fn what_an_operator_is_told() {
    let on = |keys: &str| {
        let (mut core, _, mine) = with("one two\nthree four\nfive\n");
        core.keys(keys);
        let calls = mine.calls.borrow();
        let [Call::Operator { on, .. }] = calls[..] else { panic!("{calls:?}") };
        (on.from, on.to, on.last, on.shape)
    };
    assert_eq!(on("wgzw"), (pos(0, 4), pos(0, 7), 0, Shape::Chars));
    assert_eq!(on("gzj"), (pos(0, 0), pos(2, 0), 1, Shape::Lines));
    assert_eq!(on("gzG"), (pos(0, 0), pos(2, 4), 2, Shape::Lines));
    assert_eq!(on("wvjgz"), (pos(0, 4), pos(1, 5), 1, Shape::Chars));
    assert_eq!(on("l<C-v>jlgz").3, Shape::Block);
}

// Text objects.

#[test]
fn a_text_object_is_for_operators_and_selections() {
    for (keys, text) in [
        ("fbdiz", "a ||\nx"),
        ("fbciznew<Esc>", "a |new|\nx"),
        ("fbvizd", "a ||\nx"),
        ("fbgziz", "a |B C|\nx"),
        ("fbyiz$p", "a |b c|b c\nx"),
        // There is none here.
        ("jdiz", "a |b c|\nx"),
    ] {
        assert_eq!(typed("a |b c|\nx\n", keys).0, text, "{keys}");
    }
    // The built-in ones stay.
    assert_eq!(typed("a (b) c\n", "fbdibx").0, "a ( c");
    let (mut core, file, _) = with("a |b| |c|\n");
    core.keys("fbciznew<Esc>fc.");
    assert_eq!(text(&core, file), "a |new| |new|\n");
}

#[test]
fn a_text_object_changes_nothing() {
    let (mut core, file, _) = with("one two\n");
    core.keys("daq");
    assert_eq!((text(&core, file), said(&mut core)), ("one two\n".into(), vec!["A text object can only read the text".into()]));
    core.keys("x");
    assert_eq!(text(&core, file), "ne two\n");
}

// Functions on keys.

#[test]
fn keys_of_a_function() {
    assert_eq!(typed("a\nb\n", "jgs"), ("a\n[None]b".into(), (1, 0)));
    assert_eq!(typed("a\nb\n", "3gs").0, "[Some(3)]a\nb");
    // It is no change that "." repeats.
    assert_eq!(typed("abc\nb\n", "xgs.").0, "[None]c\nb".replace("[None]c", "None]bc"));
    // While inserting: only all of its keys.
    assert_eq!(typed("\n", "ion ;d; ok;<Esc>"), ("on 2026; ok;".into(), (0, 11)));
    assert_eq!(typed("\n", "ia;d<Esc>u").0, "a");
    let (mut core, file, _) = with("\n");
    core.keys("i;");
    assert!(core.holds_text());
    core.give_up_keys();
    assert!(!core.holds_text());
    core.keys("d<Esc>");
    assert_eq!(text(&core, file), ";d\n");
    // Pasted text is only text.
    core.keys("cc");
    core.key(ed_proto::Key::Text(";d".into()));
    core.keys("<Esc>");
    assert_eq!(text(&core, file), ";d\n");
}

// What goes wrong.

#[test]
fn an_error_undoes_everything() {
    for before in ["", "x", "A!<Esc>", "yiwma"] {
        let (mut core, file, _) = with("one\ntwo\nthree\n");
        core.keys("jl");
        core.keys(before);
        let is = |core: &mut Core| (text(core, file), at(core), core.register('"'), core.register('0'), core.modified(file), core.mode());
        let was = is(&mut core);
        core.keys(",,");
        assert_eq!(said(&mut core).last().unwrap(), "mine.lua:3: it went wrong");
        assert_eq!(is(&mut core), was, "{before}");
        core.keys("n");
        assert_eq!(is(&mut core).0, was.0, "no search of a plugin's stays");
        said(&mut core);
        core.keys("`a");
        assert_eq!(at(&core), if before == "yiwma" { (1, 0) } else { was.1 }, "nor a mark: {before}");
        core.keys("999u");
        assert_eq!((text(&core, file).as_str(), core.modified(file)), ("one\ntwo\nthree\n", false));
        core.keys("999<C-r>");
        assert_eq!(text(&core, file), was.0);
    }
    // A command that fails in it does that too.
    let (mut core, file, _) = with("one\ntwo\n");
    core.keys("G:Wrong<CR>");
    assert_eq!((text(&core, file).as_str(), at(&core), said(&mut core)), ("one\ntwo\n", (1, 0), vec!["j couldn't be done".into()]));
    core.keys(":Again<CR>x");
    assert_eq!((text(&core, file).as_str(), said(&mut core)), ("one\nwo\n", vec!["The plugin was stopped: it runs itself without an end".into()]));
}

#[test]
fn edits_that_were_undone_are_told() {
    let (mut core, file, _) = with("one\ntwo\nthree\n");
    let mut copy = core.text(file);
    core.keys(",,");
    let mut version = 0;
    for out in core.take() {
        let Out::Edited { version: new, edits, .. } = out else { continue };
        assert!(new > version);
        version = new;
        for edit in edits {
            copy.replace_range(edit.at..edit.at + edit.removed.len(), &edit.inserted);
        }
    }
    assert!(version > 0);
    assert_eq!((copy, version), (core.text(file), core.version(file)));
}

#[test]
fn a_plugin_stays_in_its_file() {
    let (mut core, file, _) = with("one\n");
    core.open("/b", "b\n", None, None);
    core.keys("gT");
    assert_eq!(core.here(), file);
    core.keys("x");
    core.take();
    core.keys("gl");
    let out = core.take();
    assert!(out.iter().all(|o| matches!(o, Out::Message { .. })), "{out:?}");
    assert_eq!((core.here(), text(&core, file).as_str()), (file, "ne\n"), "and undoes nothing but its own");
}

// Commands.

#[test]
fn a_command_gets_its_lines() {
    let (mut core, file, mine) = with("one\ntwo\nthree\n");
    core.keys("j:Upper<CR>");
    assert_eq!((text(&core, file).as_str(), at(&core)), ("ONE\nTWO\nTHREE\n", (1, 0)));
    core.keys("u:2,3Upper<CR>u:Here<CR>:$Here! a  b <CR>Vk:Here<CR>:Plain x<CR>:0Here<CR>:Plain!<CR>:1Plain<CR>:Plai<CR>");
    let call = |name: &str, lines, bang, text: &str| Call::Command { name: name.into(), lines, bang, text: text.into() };
    let calls = mine.calls.take();
    assert_eq!(
        calls[1..],
        [
            call("Upper", Some((1, 2)), false, ""),
            call("Here", Some((1, 1)), false, ""),
            call("Here", Some((2, 2)), true, "a  b "),
            call("Here", Some((0, 1)), false, ""),
            call("Plain", None, false, "x"),
            call("Plain", None, true, ""),
        ]
    );
    assert_eq!(said(&mut core), ["There is no line 0", ":Plain takes no lines", "There is no command :Plai"]);
}

// Saving.

#[test]
fn before_saving() {
    let (mut core, file, _) = with("one  \ntwo\t\n");
    core.keys("Axy  <Esc>j");
    assert_eq!(core.run_before_save(file, &[7, 8, 9]), [Stopped::wrong("mine.lua:3: it went wrong")]);
    assert_eq!((text(&core, file).as_str(), at(&core)), ("# saved\none  xy\ntwo\n", (2, 2)));
    core.keys("u");
    assert_eq!(text(&core, file), "one  xy\ntwo\n");
    core.keys("u");
    assert_eq!(text(&core, file), "one  xy  \ntwo\t\n");
    // In a file that no split shows.
    core.open("/b", "b\n", None, None);
    core.run_before_save(file, &[7]);
    assert_eq!((text(&core, file).as_str(), text(&core, core.here()).as_str()), ("one  xy\ntwo\n", "b\n"));
    // It is text to be typed into still.
    let (mut core, file, _) = with("one\n");
    core.keys("Atwo ");
    core.run_before_save(file, &[7, 9]);
    assert_eq!((text(&core, file).as_str(), core.mode()), ("# saved\nonetwo\n", Mode::Insert));
    core.keys("x<BS>y<Esc>");
    assert_eq!(text(&core, file), "# saved\nonetwoy\n");
    core.keys("uuuu");
    assert_eq!((text(&core, file).as_str(), core.modified(file)), ("one\n", false));
}

// Macros.

fn recorded(text: &str, keys: &str) -> Vec<Step> {
    let (mut core, _, mine) = with(text);
    core.keys("qa");
    core.keys(keys);
    core.keys("q");
    let steps = mine.macros.borrow().get("a").cloned();
    steps.unwrap_or_else(|| panic!("nothing was recorded: {keys}"))
}

#[test]
fn whole_commands_are_recorded() {
    let normal = |keys: &str, text: Option<&str>| Step::Normal { keys: keys.into(), text: text.map(str::to_owned) };
    let cmd = |text: &str| Step::Cmd(text.into());
    let exactly = |keys: &str| Step::Keys(keys.into());
    for (keys, steps) in [
        ("Ilet <Esc>f:cl = <Esc>j", vec![normal("I", Some("let ")), normal("f:", None), normal("cl", Some(" = ")), normal("j", None)]),
        // Closing brackets that were typed are text; those that weren't come by themselves.
        ("A(\"x\")<Esc>", vec![normal("A", Some("(\"x\")"))]),
        ("A(x<Esc>", vec![exactly("A(x<Esc>")]),
        // Which place it was, not its letter.
        ("sea", vec![normal("se<CR>", None)]),
        ("sesx", vec![normal("2se<CR>", None), normal("x", None)]),
        ("djseax", vec![normal("dj", None), normal("se<CR>", None), normal("x", None)]),
        ("Ilte<BS><BS>et <Esc>", vec![normal("I", Some("let "))]),
        ("2dwd2w\"byy", vec![normal("2dw", None), normal("d2w", None), normal("\"byy", None)]),
        ("ciwnew<CR>line<Esc>.", vec![normal("ciw", Some("new\nline")), normal(".", None)]),
        ("A<Esc>x", vec![normal("A", None), normal("x", None)]),
        ("/fo<BS>our<CR>n", vec![Step::Search("four".into()), normal("n", None)]),
        ("d/four<CR>", vec![normal("d/four<CR>", None)]),
        ("?one<CR>", vec![normal("?one<CR>", None)]),
        (":s/o/0/<CR>", vec![cmd("s/o/0/")]),
        (":s/x<Esc>:2<CR>", vec![cmd("2")]),
        // What was given up isn't there.
        ("2<Esc>d<Esc>x", vec![normal("x", None)]),
        ("vjd", vec![normal("vjd", None)]),
        ("Vj:s/o/0/<CR>", vec![normal("Vj:s/o/0/<CR>", None)]),
        ("viwcnew<Esc>", vec![normal("viwc", Some("new"))]),
        // Only the keys say what these do.
        ("ione<Left>x<Esc>", vec![exactly("ione<Left>x<Esc>")]),
        ("i<C-r>\"<Esc>", vec![exactly("i<C-r>\"<Esc>")]),
        ("vj", vec![exactly("vj")]),
        // A plugin's.
        ("gzwgs", vec![normal("gzw", None), normal("gs", None)]),
        ("ia;db<Esc>", vec![exactly("ia;db<Esc>")]),
        (":Upper<CR>", vec![cmd("Upper")]),
    ] {
        assert_eq!(recorded("one two\nthree four\nfive\n", keys), steps, "{keys}");
    }
}

#[test]
fn a_macro_does_what_was_typed() {
    for keys in [
        "Ilet <Esc>f cl = <Esc>j", "A(x)<Esc>j", "A(x<Esc>j", "A{<CR>x<Esc>j", "seaxj", "dsoaj", "ciwnew<CR>line<Esc>.", "wdwj0", "/o<CR>x", "vjd", "Vjyp", ":s/o/0/<CR>j", "ione<Left>x<Esc>", "yiwA<C-r>\"<Esc>j", "3xu", "gzwj", "ia;db<Esc>",
        "Vj:s/e/E/<CR>", "wgziwj", "o  in<CR>x<Esc>", "cwa<Tab>b<Esc>",
    ] {
        let lines = "one two three\nthree four one\nfive one two\nsix o\n";
        let (mut core, file, _) = with(lines);
        core.keys(&format!("qa{keys}qgg0"));
        let (mut by_hand, same, _) = with(lines);
        by_hand.keys(&format!("{keys}<Esc>gg0"));
        assert_eq!(text(&core, file), text(&by_hand, same), "{keys}");
        core.keys("@a<Esc>");
        by_hand.keys(keys);
        by_hand.keys("<Esc>");
        assert_eq!((text(&core, file), at(&core)), (text(&by_hand, same), at(&by_hand)), "{keys}");
    }
}

#[test]
fn a_run_is_one_step_and_ends_at_what_fails() {
    let (mut core, file, _) = with("a\nb\nc\nd\ne\n");
    core.keys("qaA;<Esc>jq3@a");
    assert_eq!(text(&core, file), "a;\nb;\nc;\nd;\ne\n");
    core.keys("u");
    assert_eq!(text(&core, file), "a;\nb\nc\nd\ne\n");
    said(&mut core);
    core.keys("9@a");
    assert_eq!((text(&core, file).as_str(), said(&mut core)), ("a;\nb;\nc;\nd;\ne;\n", vec!["j couldn't be done".into()]));
    core.keys("u@@");
    assert_eq!(text(&core, file), "a;\nb;\nc\nd\ne\n");
}

#[test]
fn a_macro_that_plays_itself_ends() {
    let (mut core, file, _) = with(&"x\n".repeat(5000));
    // (Its first time, there is none yet.)
    core.keys("qaqqaA;<Esc>j@aqu");
    said(&mut core);
    core.keys("gg0@a");
    assert_eq!(text(&core, file), "x;\n".repeat(5000));
    let (mut core, _, mine) = with("a\n");
    let again = Step::Normal { keys: "@a".into(), text: None };
    mine.macros.borrow_mut().insert("a".into(), vec![again.clone()]);
    core.keys("@a");
    assert_eq!(said(&mut core), ["The macro was stopped: it was played a million times"]);
    // Not at its end, it is inside itself.
    mine.macros.borrow_mut().insert("a".into(), vec![again, Step::Normal { keys: "x".into(), text: None }]);
    core.keys("@a");
    assert_eq!(said(&mut core), ["The macro was stopped: it plays itself without an end"]);
}

#[test]
fn macros_by_command() {
    let (mut core, file, mine) = with("a\nb\nc\n");
    core.keys(":macro save x1<CR>:macro run no<CR>:macro edit no<CR>:macro<CR>:macro save a b<CR>");
    assert_eq!(
        said(&mut core),
        ["Which macro? (:macro save a name)", "There is no macro no", "There is no macro no", "It is :macro save name (or save a name), run name, edit name, or list", "The name needs two letters at least: one is for q"]
    );
    core.keys("qaA;<Esc>jq");
    core.take();
    core.keys(":macro save semi<CR>:macro save! a semi<CR>:macro edit a<CR>:macro list<CR>:macro save write<CR>:macro save Upper<CR>:macro save b semi<CR>");
    let save = |force| Macro::Save { from: 'a', to: "semi".into(), force };
    let out = core.take();
    let macros: Vec<&Macro> = out.iter().filter_map(|o| if let Out::Macro(m) = o { Some(m) } else { None }).collect();
    assert_eq!(macros, [&save(false), &save(true), &Macro::Edit("a".into()), &Macro::List]);
    let texts: Vec<&str> = out.iter().filter_map(|o| if let Out::Message { text, .. } = o { Some(&**text) } else { None }).collect();
    assert_eq!(texts, ["Eshvi has a command :write itself", "A plugin has a command :Upper", "There is no macro b"]);
    let steps = mine.macros.borrow()["a"].clone();
    mine.macros.borrow_mut().insert("semi".into(), steps);
    core.keys(":semi<CR>:macro run semi<CR>");
    assert_eq!(text(&core, file), "a;\nb;\nc;\n");
    said(&mut core);
    core.keys("ggu@@");
    assert_eq!(text(&core, file), "a;\nb;\nc;\n", ":semi is what @@ plays");
    core.keys(":2semi<CR>:semi x<CR>");
    assert_eq!(said(&mut core).last().unwrap(), ":semi is a macro, and takes nothing");
}
