//! Plugins and macros on a text without an editor, which writes down what it is told to do.

use std::ops::Range;
use std::time::{Duration, Instant};

use ed_lua::{run_code, source, summary, Ed, Macro, Plugin, Run};
use ed_proto::{Covered, Lines, Pos, Shape, Step, Stopped};

#[derive(Default)]
struct Page {
    text: String,
    cursor: Pos,
    selection: Option<Covered>,
    /// The steps, and what else was done.
    steps: Vec<Step>,
    said: Vec<String>,
    /// Whether the next step is to play a macro, which `settle` ends.
    plays: bool,
}

impl Page {
    fn new(text: &str) -> Page {
        Page { text: text.into(), ..Page::default() }
    }

    fn at(&self, pos: Pos) -> usize {
        self.text.split_inclusive('\n').take(pos.line as usize).map(str::len).sum::<usize>() + pos.byte as usize
    }

    fn pos(&self, at: usize) -> Pos {
        let line = self.text[..at].matches('\n').count();
        Pos::new(line as u32, (at - self.text[..at].rfind('\n').map_or(0, |i| i + 1)) as u32)
    }
}

impl Ed for Page {
    fn settle(&mut self) -> Result<(), Stopped> {
        if std::mem::take(&mut self.plays) { Err(Stopped { text: "it failed".into(), expected: true }) } else { Ok(()) }
    }

    fn plays_next(&self) -> bool {
        self.plays
    }

    fn line_count(&mut self) -> usize {
        self.text.split('\n').count()
    }

    fn line(&mut self, line: usize) -> String {
        self.text.split('\n').nth(line).unwrap().to_owned()
    }

    fn text(&mut self, range: Option<Range<Pos>>) -> String {
        range.map_or(self.text.clone(), |r| self.text[self.at(r.start)..self.at(r.end)].to_owned())
    }

    fn put(&mut self, range: Range<Pos>, text: &str) -> Result<(), Stopped> {
        let range = self.at(range.start)..self.at(range.end);
        self.text.replace_range(range, text);
        Ok(())
    }

    fn cursor(&mut self) -> Pos {
        self.cursor
    }

    fn set_cursor(&mut self, pos: Pos) -> Result<(), Stopped> {
        self.cursor = pos;
        Ok(())
    }

    fn selection(&mut self) -> Option<Covered> {
        self.selection
    }

    fn select(&mut self, range: Range<Pos>) -> Result<(), Stopped> {
        self.selection = Some(Covered { from: range.start, to: range.end, last: range.end.line, shape: Shape::Chars });
        Ok(())
    }

    fn find(&mut self, pattern: &str, from: Pos) -> Result<Option<Range<Pos>>, Stopped> {
        let from = self.at(from);
        Ok(self.text[from..].find(pattern).map(|i| self.pos(from + i)..self.pos(from + i + pattern.len())))
    }

    fn register(&mut self, name: char) -> Option<String> {
        (name == 'a').then(|| "in a".into())
    }

    fn set_register(&mut self, name: char, text: &str) -> Result<(), Stopped> {
        self.said.push(format!("{name} = {text}"));
        Ok(())
    }

    fn step(&mut self, step: &Step) -> Result<(), Stopped> {
        self.steps.push(step.clone());
        self.plays = matches!(step, Step::Normal { keys, .. } if keys.starts_with('@'));
        match step {
            Step::Normal { keys, .. } if keys == "bad" => Err(Stopped { text: "bad couldn't be done".into(), expected: true }),
            _ => Ok(()),
        }
    }

    fn filetype(&mut self) -> Option<String> {
        Some("lua".into())
    }

    fn comment(&mut self) -> Option<String> {
        None
    }

    fn indent(&mut self) -> String {
        "  ".into()
    }

    fn message(&mut self, text: &str) {
        self.said.push(text.to_owned());
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_millis(500)
}

fn load(code: &str) -> Result<Plugin, String> {
    Plugin::load("mine.lua", code.as_bytes(), soon())
}

/// Run `code` as a plugin's function with `ed`, and what it said.
fn on(page: &mut Page, code: &str) -> Result<Vec<String>, Stopped> {
    let plugin = load(&format!("keymap('n', 'x', function(ed, count) {code} end)")).unwrap();
    plugin.run(page, Run::Keymap { index: 0, count: None }, soon())?;
    Ok(std::mem::take(&mut page.said))
}

#[test]
fn what_a_plugin_adds() {
    let f = "function() end";
    let plugin = load(&format!(
        "command('One', {{ range = 'whole file' }}, {f}) command('Two', {f}) command('Three', {{ range = 'line', desc = 'It does' }}, {f}) command('Four', {{}}, {f})
         operator('gc', {f}, {{ desc = 'Comment' }}) textobject('il', {f}) keymap({{ 'n', 'x' }}, '<Space>a', {f}) keymap('i', ';d', {f}, {{ desc = 'Marks' }}) before_save({f}) before_save({f})"
    ))
    .unwrap();
    let adds = plugin.adds;
    assert_eq!(adds.commands, [("One".into(), Lines::All, "".into()), ("Two".into(), Lines::None, "".into()), ("Three".into(), Lines::Cursor, "It does".into()), ("Four".into(), Lines::None, "".into())]);
    assert_eq!((adds.operators, adds.objects, adds.saves), (vec![("gc".to_owned(), "Comment".to_owned())], vec![("il".to_owned(), String::new())], 2));
    assert_eq!(adds.keymaps, [("nv".into(), "<Space>a".into(), "".into()), ("i".into(), ";d".into(), "Marks".into())]);
}

#[test]
fn a_file_with_an_error_is_no_plugin() {
    for (code, says) in [
        ("x = = 1", "unexpected symbol"),
        ("nonsense()", "attempt to call a nil value (global 'nonsense')"),
        ("error('no')", "no"),
        ("command('A')", "command takes a name"),
        ("command('A', { range = 'all' }, print)", "range is \"whole file\" or \"line\""),
        ("command('A', { lines = 1 }, print)", "there is no option lines"),
        ("operator('gc')", "operator takes its keys"),
        ("textobject('l', print)", "textobject takes i or a"),
        ("textobject('ilx', print)", "textobject takes i or a"),
        ("keymap('n', 'x', ':w')", "a plugin's keymap takes"),
        ("keymap('q', 'x', print)", "a plugin's keymap takes"),
        ("before_save()", "before_save takes a function"),
        ("ed.line(1)", "attempt to index a nil value (global 'ed')"),
    ] {
        let error = load(&format!("operator('gc', print)\n{code}")).err().unwrap_or_else(|| panic!("{code}"));
        assert!(error.starts_with("mine.lua:2: ") && error.contains(says) && !error.contains('\n'), "{code}: {error}");
    }
    // Later is too late.
    let mut page = Page::new("x");
    assert_eq!(on(&mut page, "command('B', print)").unwrap_err(), Stopped::wrong("mine.lua:1: a plugin adds things when it is loaded, not later"));
}

#[test]
fn reading_the_text() {
    let mut page = Page::new("häß ok\n\tzwei 👍🏽!\n");
    let mut said = |code: &str| on(&mut page, &format!("ed.message({code})")).unwrap().join("|");
    assert_eq!(said("ed.line_count(), ed.line(1), ed.line(2.0)"), "3 häß ok \tzwei 👍🏽!");
    assert_eq!(said("table.concat(ed.lines(), '/')"), "häß ok/\tzwei 👍🏽!/");
    assert_eq!(said("#ed.lines(2, 3), ed.lines(2)[1], #ed.lines(3, 2)"), "2 \tzwei 👍🏽! 0");
    assert_eq!(said("ed.text() == table.concat(ed.lines(), '\\n')"), "true");
    // Columns count characters, whatever bytes they have.
    assert_eq!(said("ed.text({ from = { 1, 2 }, to = { 1, 4 } })"), "äß");
    assert_eq!(said("ed.text({ from = { 1, 5 }, to = { 2, 6 } })"), "ok\n\tzwei");
    assert_eq!(said("ed.text({ from = { 2, 7 }, to = { 2, 9 } })"), "👍🏽", "a skin color is a character of its own");
    assert_eq!(said("ed.text({ from = { 1, 5 }, to = { 1, 99 } })"), "ok");
    assert_eq!(said("#ed.text({ from = { 1, 1 }, to = { 4, 1 } }) == #ed.text()"), "true");
    assert_eq!(said("ed.filetype(), ed.comment(), '<' .. ed.indent() .. '>'"), "lua nil <  >");
    assert_eq!(said("ed.register('a'), ed.register('b'), ed.selection()"), "in a nil nil");
    let find = |code: &str| format!("(function() local r = ed.find({code}) return r and table.concat(r.from, ',') .. ' ' .. table.concat(r.to, ',') end)()");
    assert_eq!(said(&find("'ok'")), "1,5 1,7");
    assert_eq!(said(&find("'!', { 1, 6 }")), "2,9 2,10");
    assert_eq!(said(&find("'ok', { 2, 1 }")), "nil");
}

#[test]
fn changing_the_text() {
    for (code, text) in [
        ("ed.set_line(2, 'x')", "äb\nx\nef"),
        ("ed.set_lines(1, 2, { 'x', 7, 'z' })", "x\n7\nz\nef"),
        ("ed.set_lines(2, 3, {})", "äb"),
        ("ed.set_lines(1, 1, {})", "cd\nef"),
        ("ed.set_lines(1, 3, {})", ""),
        ("ed.set_lines(2, 1, { 'x' })", "äb\nx\ncd\nef"),
        ("ed.set_lines(4, 3, { 'x', 'y' })", "äb\ncd\nef\nx\ny"),
        ("ed.replace({ from = { 1, 2 }, to = { 2, 2 } }, '-\\n-')", "ä-\n-d\nef"),
        ("ed.insert({ 1, 2 }, 'xx')", "äxxb\ncd\nef"),
        ("ed.insert({ 4, 1 }, 'xx')", "äb\ncd\nefxx"),
        ("ed.delete({ from = { 1, 1 }, to = { 1, 2 } })", "b\ncd\nef"),
        ("ed.delete({ from = { 1, 1 }, to = { 2, 1 } })", "cd\nef"),
    ] {
        let mut page = Page::new("äb\ncd\nef");
        on(&mut page, code).unwrap();
        assert_eq!(page.text, text, "{code}");
    }
    let mut page = Page::new("äb\ncd");
    on(&mut page, "ed.set_cursor({ 1, 2 })").unwrap();
    assert_eq!(page.cursor, Pos::new(0, 2));
    assert_eq!(on(&mut page, "ed.message(table.concat(ed.cursor(), ',')) ed.set_register('a', 5)").unwrap(), ["1,2", "a = 5"]);
    assert_eq!(on(&mut page, "ed.select({ from = { 1, 1 }, to = { 2, 2 } }) local s = ed.selection() print(s.kind, s.first, s.last, s.to[2])").unwrap(), ["chars 1 2 2"]);
}

#[test]
fn what_makes_no_sense_is_said_with_its_line() {
    for (code, says) in [
        ("ed.line()", "ed.line takes a line's number"),
        ("ed.line(0)", "there is no line 0 (they go from 1 to 2)"),
        ("ed.line(3)", "there is no line 3 (they go from 1 to 2)"),
        ("ed.line(1.5)", "ed.line takes a line's number"),
        ("ed.set_line(1, 'a\\nb')", "a line has no line break in it"),
        ("ed.set_line(1, nil)", "ed.set_line takes text, not nil"),
        ("ed.set_line(1, '\\xff')", "the text isn't UTF-8"),
        ("ed.set_lines(1, 5, {})", "there are no lines 1 to 5"),
        ("ed.set_lines(1, 2, 'x')", "ed.set_lines takes the first line"),
        ("ed.set_lines(1, 2, { a = 'x' })", "ed.set_lines takes the first line"),
        ("ed.text({ { 1, 1 }, { 1, 2 } })", "ed.text takes a place such as { 3, 5 }"),
        ("ed.text(1)", "ed.text takes a range such as"),
        ("ed.delete({ from = { 2, 1 }, to = { 1, 1 } })", "the range ends before it starts"),
        ("ed.insert({ 1, 0 }, 'x')", "ed.insert takes a place"),
        ("ed.insert({ 9, 1 }, 'x')", "there is no line 9"),
        ("ed.register('ab')", "ed.register takes a register's name"),
        ("ed.cmd('d\\nd')", "a line has no line break"),
        ("ed.normal('bad')", "bad couldn't be done"),
        ("error('mine')", "mine"),
        ("local x = nil + 1", "attempt to perform arithmetic on a nil value"),
    ] {
        let mut page = Page::new("one\ntwo");
        let stopped = on(&mut page, &format!("\n\n{code}")).unwrap_err();
        assert!(stopped.text.starts_with("mine.lua:3: ") && stopped.text.contains(says) && !stopped.text.contains('\n'), "{code}: {stopped:?}");
        assert_eq!((stopped.expected, page.text.as_str()), (code.contains("bad"), "one\ntwo"), "{code}");
    }
    // What went wrong can be seen to.
    let mut page = Page::new("one");
    assert_eq!(on(&mut page, "print(pcall(ed.normal, 'bad'))").unwrap(), ["false mine.lua:1: bad couldn't be done"]);
}

#[test]
fn it_reaches_nothing_outside() {
    let names = ["io", "os", "require", "package", "debug", "load", "loadfile", "dofile", "coroutine", "set", "lsp", "treesitter", "language", "plugin"];
    for name in names {
        load(&format!("assert({name} == nil)")).map(drop).unwrap();
        on(&mut Page::new("x"), &format!("assert({name} == nil)")).unwrap();
        run_code(&format!("assert({name} == nil)"), &mut Page::new("x"), soon()).unwrap();
        Macro::load("a.lua", format!("assert({name} == nil) return macro(function() end)").as_bytes(), soon()).map(drop).unwrap();
    }
    // Neither by what Lua was compiled to, nor by another plugin.
    assert!(load("\x1bLua").is_err());
    load("shared = 1 string.mine = 1").unwrap();
    load("assert(shared == nil and string.mine == nil)").unwrap();
    // `ed` is of use only while the function runs.
    let plugin = load("local kept keymap('n', 'x', function(ed) if kept then kept.line(1) end kept = ed end)").unwrap();
    let run = Run::Keymap { index: 0, count: None };
    plugin.run(&mut Page::new("x"), run.clone(), soon()).unwrap();
    assert!(plugin.run(&mut Page::new("x"), run, soon()).is_err());
}

#[test]
fn time_and_memory_have_an_end() {
    let mut page = Page::new("x");
    for code in ["while true do end", "while true do pcall(function() while true do end end) end", "while true do pcall(ed.line, 1) end", "for i = 1, math.huge do ed.set_line(1, 'x' .. i) end"] {
        let start = Instant::now();
        let plugin = load(&format!("keymap('n', 'x', function(ed)\n{code} end)")).unwrap();
        let stopped = plugin.run(&mut page, Run::Keymap { index: 0, count: None }, Instant::now() + Duration::from_millis(50)).unwrap_err();
        assert!(!stopped.expected && stopped.text.ends_with("it takes too long, and was stopped"), "{code}: {stopped:?}");
        assert!(start.elapsed() < Duration::from_millis(400), "{code}: {:?}", start.elapsed());
    }
    assert!(Plugin::load("mine.lua", b"while true do end", Instant::now() + Duration::from_millis(20)).is_err());
    let plugin = load("keymap('n', 'x', function(ed) local s = 'x' while true do s = s .. s end end) keymap('n', 'y', function(ed) ed.message('still here') end)").unwrap();
    let stopped = plugin.run(&mut page, Run::Keymap { index: 0, count: None }, soon()).unwrap_err();
    assert_eq!(stopped.text, "mine.lua takes too much memory, and was stopped");
    plugin.run(&mut page, Run::Keymap { index: 1, count: None }, soon()).unwrap();
    assert_eq!(page.said, ["still here"]);
}

#[test]
fn what_the_functions_are_given() {
    let plugin = load(
        "command('A', { range = 'line' }, function(ed, args) print(args.first, args.last, args.bang, args.text, #args, args[2]) end)
         operator('gc', function(ed, r) print(r.from[1], r.from[2], r.to[1], r.to[2], r.first, r.last, r.kind) end)
         textobject('il', function(ed, count) if count > 1 then return { from = { 1, 2 }, to = { 1, 3 } } end end)
         keymap('n', 'x', function(ed, count) print(count) end)
         before_save(function(ed) print('saving') end)
         textobject('iw', function(ed) return 5 end)",
    )
    .unwrap();
    let mut page = Page::new("äöü\nx");
    let mut run = |what| plugin.run(&mut page, what, soon());
    run(Run::Command { index: 0, lines: Some((0, 1)), bang: true, text: "a  b" }).unwrap();
    run(Run::Command { index: 0, lines: None, bang: false, text: "" }).unwrap();
    run(Run::Operator { index: 0, on: Covered { from: Pos::new(0, 2), to: Pos::new(1, 0), last: 0, shape: Shape::Lines } }).unwrap();
    assert_eq!(run(Run::Object { index: 0, count: 2 }), Ok(Some(Pos::new(0, 2)..Pos::new(0, 4))));
    assert_eq!(run(Run::Object { index: 0, count: 1 }), Ok(None));
    assert!(run(Run::Object { index: 1, count: 1 }).unwrap_err().text.contains("a text object takes a range"));
    run(Run::Keymap { index: 0, count: Some(3) }).unwrap();
    run(Run::Save { index: 0 }).unwrap();
    assert_eq!(page.said, ["1 2 true a  b 2 b", "nil nil false  0 nil", "1 2 2 1 1 1 lines", "3", "saving"]);
}

// Macros.

#[test]
fn a_recorded_macro_is_read_as_it_was() {
    let normal = |keys: &str, text: Option<&str>| Step::Normal { keys: keys.into(), text: text.map(str::to_owned) };
    let steps = vec![
        normal("I", Some("let ")),
        normal("s", Some("\"q\" \\n 'x'\n\tüß\u{1}2\u{7f}]]")),
        normal("f\"", None),
        normal("<Space>x<lt>", None),
        Step::Search(r"\bfoo\d+".into()),
        Step::Cmd(r#"s/"a"/\\/g"#.into()),
        Step::Keys("ia<Left><C-r>\"<Esc>".into()),
        Step::Paste("a\nb".into()),
    ];
    let code = source(&steps);
    assert!(code.contains("\n  ed.normal(\"I\", \"let \")\n") && code.contains("Rust's regular expressions"), "{code}");
    let read = Macro::load("a.lua", code.as_bytes(), soon()).unwrap();
    let mut page = Page::new("x");
    assert_eq!(read.play(&mut page, 2, soon()), Ok(2));
    assert_eq!(page.steps, [steps.clone(), steps].concat());
    assert_eq!(summary(&source(&page.steps[2..5])), r#""f\""  "<Space>x<lt>"  "\\bfoo\\d+""#);
}

#[test]
fn a_macros_file_can_be_wrong() {
    let error = |code: &str| Macro::load("a.lua", code.as_bytes(), soon()).err().unwrap();
    assert_eq!(error(""), Stopped::wrong("a.lua: a macro's file ends as it starts: return macro(function(ed) … end)"));
    assert!(error("return macro(5)").text.starts_with("a.lua:1: macro takes a function"));
    assert!(error("return macro(function(ed)\ned.normal(").text.starts_with("a.lua:2: "));
}

#[test]
fn a_macro_says_where_it_stopped() {
    let play = |code: &str| Macro::load("a.lua", format!("return macro(function(ed)\n{code}\nend)").as_bytes(), soon()).unwrap().play(&mut Page::new("x"), 3, soon());
    assert_eq!(play("ed.normal('x')\ned.normal('bad')\ned.normal('y')"), Err(Stopped { text: "a.lua:3: bad couldn't be done".into(), expected: true }));
    // One that ends with playing another is through with that; the other can fail inside.
    assert_eq!(play("ed.normal('x')\ned.normal('@b')"), Ok(1));
    assert_eq!(play("ed.normal('@b')\ned.normal('x')"), Err(Stopped { text: "a.lua:2: it failed".into(), expected: true }));
}

#[test]
fn a_line_of_lua() {
    let mut page = Page::new("one\ntwo");
    run_code("ed.set_line(1, ed.line(1):upper())", &mut page, soon()).unwrap();
    run_code("= 1 + 1, ed.line_count()", &mut page, soon()).unwrap();
    assert_eq!((page.text.as_str(), page.said.as_slice()), ("ONE\ntwo", ["2 2".to_owned()].as_slice()));
    assert!(run_code("x(", &mut page, soon()).unwrap_err().text.starts_with(":lua:1: "));
}
