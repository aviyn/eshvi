//! Macros and plugins: Lua files that run in a real engine.

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{App, Folder};
use ed_proto::*;

/// A folder with these plugins.
fn with_plugins(plugins: &[(&str, &str)]) -> Folder {
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("plugins")).unwrap();
    for (name, code) in plugins {
        std::fs::write(folder.0.join("plugins").join(name), code).unwrap();
    }
    folder
}

/// An engine that has read the plugins, with a file open.
fn on(folder: &Folder, name: &str, text: &str) -> App {
    let path = folder.file(name, text);
    let mut app = App::new(folder);
    app.send(Command::Plugins { disabled: vec![], programs: vec![], init: None });
    app.open(&path);
    app
}

fn cursor(app: &App) -> Pos {
    app.view().cursors[0].pos
}

fn macro_file(folder: &Folder, name: &str) -> String {
    std::fs::read_to_string(folder.0.join("macros").join(name)).unwrap()
}

// Macros.

#[test]
fn a_macro_survives_a_restart() {
    let folder = Folder::new();
    let path = folder.file("a.txt", "häß one\nb two\nc three\nd four\n");
    let mut app = App::new(&folder);
    app.open(&path);
    app.keys("qaIlet <Esc>f cl = <Esc>/[eo]<CR>:s/$/;/<CR>j0q");
    assert_eq!(app.text(), "let häß = one;\nb two\nc three\nd four");
    assert_eq!(
        macro_file(&folder, "a.lua").lines().skip(1).collect::<Vec<_>>(),
        ["return macro(function(ed)", "  ed.normal(\"I\", \"let \")", "  ed.normal(\"f \")", "  ed.normal(\"cl\", \" = \")", "  ed.search(\"[eo]\")", "  ed.cmd(\"s/$/;/\")", "  ed.normal(\"j\")", "  ed.normal(\"0\")", "end)"]
    );
    drop(app);
    let mut app = App::new(&folder);
    app.open(&path);
    app.said();
    app.keys("gg0j2@a");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("häß one\nlet b = two;\nlet c = three;\nd four", ""));
    app.keys("@@");
    assert_eq!(app.text(), "häß one\nlet b = two;\nlet c = three;\nlet d = four;");
    assert_eq!(app.said(), "a.lua:8: j couldn't be done");
    app.keys("uu");
    assert_eq!(app.text(), "häß one\nb two\nc three\nd four");
}

/// `ed-core`'s own tests have its macros without Lua.
#[test]
fn macros_by_lua_are_as_vims() {
    let read = |name: &str| std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../ed-core/tests/vim").join(name)).unwrap();
    let (cases, answers) = (read("cases.txt"), read("answers.txt"));
    let mut played = 0;
    let folder = Folder::new();
    for (n, (case, answer)) in cases.lines().zip(answers.lines()).enumerate().filter(|(_, (case, _))| case.contains('@')) {
        let (text, keys) = case.split_once('|').unwrap();
        let _ = std::fs::remove_dir_all(folder.0.join("macros"));
        let path = folder.file(&n.to_string(), &(text.replace("\\n", "\n").replace("\\t", "\t") + "\n"));
        let mut app = App::new(&folder);
        app.open(&path);
        app.keys("i<Esc>\"ayy\"byyyy");
        app.keys(keys);
        app.keys("<Esc><Esc>");
        let shown = app.text().replace('\n', "\\n").replace('\t', "\\t");
        let at = cursor(&app);
        assert!(answer.starts_with(&format!("{shown}|{},{}|", at.line + 1, at.byte + 1)), "{case}\n    Vim:   {answer}\n    Eshvi: {shown} {at:?}");
        played += 1;
    }
    assert!(played >= 25, "{played}");
}

#[test]
fn macros_with_names() {
    let folder = Folder::new();
    let mut app = on(&folder, "a.txt", "a\nb\nc\nd\n");
    app.keys(":macro list<CR>");
    assert_eq!(app.said(), "There are no macros yet: qa records one, and q ends it");
    app.keys("qaA;<Esc>jq:macro save semi<CR>");
    assert_eq!(app.said(), "The macro a is :semi now");
    app.keys(":semi<CR>:macro run semi<CR>");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("a;\nb;\nc;\nd", ""));
    // Another recording doesn't change it, and doesn't replace it either.
    app.keys("ggqaxjq:macro save semi<CR>");
    assert!(app.news.contains(&Event::MacroExists { from: 'a', to: "semi".into() }), "{:?}", app.news);
    assert!(macro_file(&folder, "semi.lua").contains("\"A\", \";\"") && app.said().is_empty());
    app.send(Command::SaveMacro { from: 'a', to: "semi".into() });
    assert!(macro_file(&folder, "semi.lua").contains("ed.normal(\"x\")"));
    app.keys("qbA!<Esc>q:macro save! b semi<CR>");
    assert!(macro_file(&folder, "semi.lua").contains("\"A\", \"!\""));
    app.news.clear();
    app.keys(":macro list<CR>");
    let Some(Event::Pick(picker)) = app.news.iter().find(|e| matches!(e, Event::Pick(_))) else { panic!("{:?}", app.news) };
    let names: Vec<String> = picker.items.iter().map(|i| if let Listed::Symbol { name, of, .. } = &i.what { format!("{name}: {of}") } else { panic!() }).collect();
    assert_eq!(names, ["semi: \"A\", \"!\"", "a: \"x\"  \"j\"", "b: \"A\", \"!\""]);
    // An empty one is none.
    app.keys("qbq@b");
    assert_eq!(app.said().lines().last(), Some("There is no macro b"));
    assert!(!folder.0.join("macros/b.lua").exists());
}

#[test]
fn a_macros_file_can_be_changed() {
    let folder = Folder::new();
    let mut app = on(&folder, "a.txt", "a\nb\n");
    app.keys("qaA;<Esc>q:macro edit a<CR>");
    assert!(app.text().contains("ed.normal(\"A\", \";\")"));
    app.keys(":%s/;\"/,\"/<CR>:w<CR>:q<CR>");
    app.said();
    app.keys("@a");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("a;,\nb", ""));
    // By another window, or program.
    std::fs::write(folder.0.join("macros/a.lua"), "return macro(function(ed)\n  for i = 1, 3 do ed.normal('A', tostring(i)) end\n  if ed.line_count() > 1 then ed.cmd('2d') end\nend)").unwrap();
    app.keys("@a");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("a;,123", ""));
    app.keys("u");
    assert_eq!(app.text(), "a;,\nb");
    std::fs::write(folder.0.join("macros/a.lua"), "return macro(function(ed)\n  ed.normal('x')\n  ed.nrmal('x')\nend)\n\n").unwrap();
    app.keys("@a");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("a;\nb", "a.lua:3: attempt to call a nil value (field 'nrmal')"));
    // A macro can write its file, and open another.
    std::fs::write(folder.0.join("macros/ab.lua"), "return macro(function(ed)\n  ed.normal('gg')\n  ed.cmd('w')\n  ed.cmd('e other.txt')\n  ed.normal('i', 'new')\nend)").unwrap();
    app.keys(":ab<CR>");
    assert_eq!((folder.read("a.txt").as_str(), app.text().as_str(), app.tabs.len()), ("a;\nb\n", "new", 2));
}

#[test]
fn a_macro_that_cant_be_stored_is_kept_until_the_end() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("macros"), "a file is in the way").unwrap();
    let mut app = on(&folder, "a.txt", "a\nb\n");
    app.keys("qaA;<Esc>jq");
    assert!(app.said().starts_with("The macro a is lost when Eshvi ends, as it can't be stored: "));
    app.keys("@a");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("a;\nb;", "a.lua:4: j couldn't be done"));
}

#[test]
fn files_in_a_macro() {
    let folder = Folder::new();
    for name in ["b.txt", "c.txt"] {
        folder.file(name, "text\n");
    }
    let mut app = on(&folder, "a.txt", "text\n");
    // Each command is for the file that the one before opened, and what is written is the text then.
    app.keys("qaA;<Esc>:w<CR>A!<Esc>q");
    app.keys(":e b.txt<CR>@a:e c.txt<CR>");
    assert_eq!((folder.read("a.txt").as_str(), folder.read("b.txt").as_str()), ("text;\n", "text;\n"));
    app.keys("qb:e b.txt<CR>ob<Esc>:w<CR>:sp c.txt<CR>oc<Esc>:wq<CR>ob<Esc>q");
    assert_eq!((folder.read("b.txt").as_str(), folder.read("c.txt").as_str()), ("text;!\nb\n", "text\nc\n"));
    app.keys(":e c.txt<CR>:w!<CR>@b");
    assert_eq!((folder.read("b.txt").as_str(), folder.read("c.txt").as_str()), ("text;!\nb\nb\nb\n", "text\nc\nc\n"));
    assert_eq!((app.text().as_str(), app.tabs.iter().map(|t| t.modified).collect::<Vec<_>>()), ("text;!\nb\nb\nb\nb", vec![true, true, false]));
    // What was written is a step to undo by itself.
    app.keys("ggVGd@au");
    assert_eq!((app.text().as_str(), app.tabs[1].modified), (";", false));
    app.keys("uu:w<CR>");
    assert_eq!(app.text(), "text;!\nb\nb\nb\nb");
    // One that can't be written or opened ends it.
    app.said();
    folder.file("b.txt", "by somebody else\n");
    app.keys("qc:w<CR>oz<Esc>q");
    assert!(app.said().contains("was changed on disk"));
    app.keys("u@c");
    assert!(app.said().contains("was changed on disk since it was read") && !app.text().contains('z'), "{}", app.text());
    assert_eq!(folder.read("b.txt"), "by somebody else\n");
    std::fs::write(folder.0.join("work/binary"), [0xff, 0xfe, 0]).unwrap();
    std::fs::write(folder.0.join("macros/binary.lua"), "return macro(function(ed)\n  ed.cmd('e binary')\n  ed.normal('dd')\nend)").unwrap();
    let was = app.text();
    app.keys(":binary<CR>");
    let said = app.said();
    assert!(app.text() == was && said.starts_with("binary.lua:2: ") && said.contains("it isn't text in UTF-8") && !said.contains('\n'), "{said}");
}

// The app's plugins.

#[test]
fn lines_are_sorted() {
    let folder = Folder::new();
    let mut app = on(&folder, "a.txt", "pear\nApple\nzoo\napple\nÄ\n");
    app.keys(":SortLines<CR>");
    assert_eq!(app.text(), "Apple\napple\npear\nzoo\nÄ");
    app.keys("u:SortLines!<CR>");
    assert_eq!(app.text(), "Ä\nzoo\npear\nApple\napple");
    app.keys("uggVjj:SortLines<CR>");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("Apple\npear\nzoo\napple\nÄ", ""));
    app.send(Command::Do(Do::Save));
    assert_eq!(folder.read("a.txt"), "Apple\npear\nzoo\napple\nÄ\n");
}

#[test]
fn lines_become_comments() {
    let folder = Folder::new();
    let code = "fn a() {\n    one();\n\n      two();\n}";
    let mut app = on(&folder, "a.rs", code);
    app.keys("gcc");
    assert_eq!(app.text(), code.replace("fn a", "// fn a"));
    app.keys("gcc");
    assert_eq!(app.text(), code);
    app.keys("jgcj.");
    assert_eq!(app.text(), code, "and back by \".\"");
    app.keys("gc3j");
    assert_eq!(app.text(), "fn a() {\n//     one();\n\n//       two();\n// }");
    app.keys("ujVjjgc");
    assert_eq!(app.text(), "fn a() {\n    one();\n\n//       two();\n// }");
    // One line that is none makes them all.
    app.keys("ggjgcG");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("fn a() {\n//     one();\n\n// //       two();\n// // }", ""));
    app.keys("999ujgcip");
    assert_eq!((app.text(), cursor(&app).line), (code.replace("fn a", "// fn a").replace("    one", "//     one"), 0));
    let mut app = on(&folder, "a.unknown", "x\n");
    app.keys("gcc");
    assert_eq!((app.text().as_str(), app.said().contains("there is no sign for comments")), ("x", true));
}

#[test]
fn text_is_aligned() {
    let folder = Folder::new();
    let text = "x = 1\nläng = 2\n  y == 3 = 4\nnone\n\nz=5";
    let mut app = on(&folder, "a.txt", text);
    app.keys(":Align<CR>");
    assert_eq!(app.text(), "x        = 1\nläng     = 2\n  y == 3 = 4\nnone\n\nz=5");
    app.keys("ugAipG.");
    assert_eq!(app.text(), "x        = 1\nläng     = 2\n  y == 3 = 4\nnone\n\nz =5");
    app.keys("uu:%s/=/:/<CR>:1,2Align :<CR>");
    assert_eq!((app.text().lines().take(3).collect::<Vec<_>>(), app.said().as_str()), (vec!["x    : 1", "läng : 2", "  y := 3 = 4"], "4 replaced"));
}

// Any plugin.

#[test]
fn an_error_undoes_what_a_plugin_did() {
    let folder = with_plugins(&[(
        "bad.lua",
        "command('Bad', function(ed)\n  ed.set_line(1, 'gone')\n  ed.normal('yy')\n  ed.normal('Go', 'more')\n  local x = nil .. 'x'\nend)
         command('Slow', function(ed)\n  ed.set_line(1, 'gone')\n  while true do pcall(ed.set_line, 2, 'gone') end\nend)
         command('Big', function(ed)\n  ed.set_line(1, 'gone')\n  local t = {} for i = 1, 1e9 do t[i] = ('x'):rep(1000) .. i end\nend)
         command('Outside', function(ed) ed.set_line(1, 'gone') ed.cmd('w') end)
         command('Shell', function(ed) ed.set_line(1, 'gone') io.open('/tmp/x') end)
         operator('gb', function(ed, r) ed.replace(r, 'gone') error('no') end)
         command('Set', function(ed) ed.normal('x') ed.normal('A', '!') ed.set_lines(2, 2, { 'a', 'b' }) end)",
    )]);
    let mut app = on(&folder, "a.txt", "one\ntwo\nthree\n");
    app.keys("jx\"zyiwma");
    let was = (app.text(), cursor(&app));
    for (keys, says) in [
        (":Bad<CR>", "bad.lua:5: attempt to concatenate a nil value"),
        (":Outside<CR>", "A plugin can't do :write"),
        (":Shell<CR>", "attempt to index a nil value (global 'io')"),
        ("gbiw", "bad.lua:17: no"),
        (":Slow<CR>", "it takes too long, and was stopped"),
        (":set plugintimeout=20000<CR>:Big<CR>", "bad.lua takes too much memory, and was stopped"),
    ] {
        app.keys(keys);
        let said = app.said();
        assert!(said.contains(says) && !said.contains('\n'), "{keys}: {said}");
        assert_eq!((app.text(), cursor(&app)), was, "{keys}");
    }
    app.keys("P");
    assert_eq!(app.text(), "one\nwowo\nthree", "the register is as it was");
    app.keys("uu");
    assert_eq!(app.text(), "one\ntwo\nthree", "none of it is a step to undo");
    // One that goes well is one step.
    app.keys("gg:Set<CR>");
    assert_eq!(app.text(), "ne!\na\nb\nthree");
    app.keys("u");
    assert_eq!((app.text().as_str(), folder.read("a.txt").as_str()), ("one\ntwo\nthree", "one\ntwo\nthree\n"));
    app.keys("<C-r>");
    assert_eq!(app.text(), "ne!\na\nb\nthree");
}

#[test]
fn a_plugin_has_so_much_time() {
    let folder = with_plugins(&[("slow.lua", "command('Slow', function(ed) ed.set_line(1, 'x') while true do end end)")]);
    let mut app = on(&folder, "a.txt", "one\n");
    for (set, at_least, at_most) in [("", 1000, 3000), (":set pto=30<CR>", 30, 900), (":set plugintimeout=600<CR>", 600, 2500)] {
        app.keys(set);
        let start = Instant::now();
        app.keys(":Slow<CR>");
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(at_least) && took < Duration::from_millis(at_most), "{set}: {took:?}");
        assert_eq!((app.text().as_str(), app.said().as_str()), ("one", "slow.lua:1: it takes too long, and was stopped"));
    }
}

#[test]
fn keys_and_objects_of_a_plugin() {
    let folder = with_plugins(&[(
        "keys.lua",
        "keymap('n', '<Space>d', function(ed, count) ed.insert(ed.cursor(), ('ä'):rep(count or 1)) end)
         keymap('i', ';d', function(ed) local c = ed.cursor() ed.insert(c, '«»') ed.set_cursor({ c[1], c[2] + 1 }) end)
         keymap('v', '<Space>u', function(ed) local s = ed.selection() ed.replace(s, ed.text(s):upper()) end)
         textobject('il', function(ed)
           local line = ed.cursor()[1]
           return { from = { line, 1 }, to = { line, utf8.len(ed.line(line)) + 1 } }
         end)
         operator('gs', function(ed, r) ed.replace(r, '(' .. ed.text(r) .. ')') end)",
    )]);
    let mut app = on(&folder, "a.txt", "one twö\nthree\n");
    app.keys("<Space>d3<Space>d");
    assert_eq!(app.text(), "ääääone twö\nthree");
    app.keys("uu$i;dx;<Esc>");
    assert_eq!(app.text(), "one tw«x;»ö\nthree");
    app.keys("999ugg0vee<Space>u");
    assert_eq!(app.text(), "ONE TWö\nthree", "(Lua's own upper knows ASCII only)");
    app.keys("<Esc>999ugsil");
    assert_eq!(app.text(), "(one twö)\nthree");
    app.keys("j.");
    assert_eq!(app.text(), "(one twö)\n(three)");
    app.keys("dil");
    assert_eq!((app.text().as_str(), app.said().contains("couldn't")), ("(one twö)\n", false));
    // Keys that nothing follows are text after a while.
    app.keys("i;");
    assert!(!app.text().ends_with(';'));
    app.until("; is there", |a| a.text().ends_with(';'));
    // Those of init.lua come first.
    app.keys("<Esc>999u");
    app.engine.send(Command::Configure { set: vec![], keymaps: vec![Keymap { modes: "n".into(), keys: "<Space>d".into(), to: "dd".into(), ..Keymap::default() }] });
    app.keys("<Space>d");
    assert_eq!(app.text(), "three");
}

#[test]
fn a_plugin_before_saving() {
    let folder = with_plugins(&[
        ("trim.lua", "before_save(function(ed)\n  for i = 1, ed.line_count() do\n    local line = ed.line(i)\n    local trimmed = line:gsub('%s+$', '')\n    if trimmed ~= line then ed.set_line(i, trimmed) end\n  end\nend)"),
        ("wrong.lua", "before_save(function(ed) ed.set_line(1, 'gone') if ed.filetype() == 'rust' then error('not this') end ed.set_line(1, 'text') end)"),
    ]);
    let mut app = on(&folder, "a.rs", "one  \ntwö\t\n");
    app.keys("jAx  ");
    app.send(Command::Do(Do::Save));
    assert_eq!((folder.read("a.rs").as_str(), app.said().as_str()), ("one\ntwö\tx\n", "wrong.lua:1: not this"));
    assert!(!app.tabs[0].modified && app.news.contains(&Event::Saved(folder.0.join("work/a.rs"))));
    assert_eq!(app.frame.as_ref().unwrap().mode, Mode::Insert);
    app.keys("y<Esc>");
    assert_eq!(app.text(), "one\ntwö\txy");
    app.keys("999u");
    assert_eq!(app.text(), "one  \ntwö\t");
    // It can be saved without changes too, and by ":w".
    app.keys(":w<CR>");
    assert_eq!((folder.read("a.rs").as_str(), app.tabs[0].modified), ("one\ntwö\n", false));
    app.keys("G0x:wq<CR>");
    assert_eq!(folder.read("a.rs"), "one\nwö\n");
}

#[test]
fn which_plugins_there_are() {
    let folder = with_plugins(&[
        ("sort.lua", "command('SortLines', function(ed) ed.set_line(1, 'mine') end)"),
        ("broken.lua", "command('Broken', function() end)\nnonsense()"),
        ("names.lua", "command('write', print) command('Align', print) command('Fine', print)"),
        ("notes.txt", "this is no plugin"),
    ]);
    let mut app = on(&folder, "a.txt", "b\na\n");
    assert_eq!(
        app.said().lines().collect::<Vec<_>>(),
        ["broken.lua:2: attempt to call a nil value (global 'nonsense')", "names.lua: Eshvi has a command :write itself", "names.lua: align.lua has a command :Align already"]
    );
    app.keys(":SortLines<CR>:Fine<CR>");
    assert_eq!(app.text(), "mine\na");
    assert!(app.said().starts_with("table: "), "print is ed.message, however it is called");
    app.keys(":Broken<CR>");
    assert_eq!(app.said(), "There is no command :Broken");
    // Read again.
    std::fs::remove_file(folder.0.join("plugins/broken.lua")).unwrap();
    std::fs::remove_file(folder.0.join("plugins/sort.lua")).unwrap();
    app.send(Command::Plugins { disabled: vec!["names".into(), "comment".into(), "algin".into()], programs: vec![], init: None });
    assert_eq!(app.said(), "There is no plugin algin to disable");
    app.keys("ugc:Fine<CR>");
    assert_eq!((app.text().as_str(), app.said().contains("There is no command :Fine")), ("b\na", true));
    app.keys("<Esc>:SortLines<CR>");
    assert_eq!(app.text(), "a\nb");
    app.keys(":ConfigReload<CR>");
    assert!(app.news.contains(&Event::ConfigReload));
}

#[test]
fn keys_of_init_lua_run_functions() {
    let folder = with_plugins(&[("mine.lua", "keymap('n', 'X', function(ed) ed.set_line(1, 'of a plugin') end)")]);
    let mut app = on(&folder, "a.txt", "one\ntwo\n");
    let init = "local n = config.editor.shiftwidth
        keymap('n', 'X', function(ed, count) ed.set_line(1, n .. ' ' .. (count or 'none')) end)
        keymap('n', '<Space>ff', function(ed) ed.message('files') end, { desc = 'My files' })
        keymap('n', '<Space>x', function(ed) nonsense() end)
        if executable('no-such-program') then set.wrap = false end
        language.add('x', {}) lsp.server('x', { cmd = 'x', filetypes = 'x' }) plugin.disable('mine') treesitter.install('go')
        config.theme = 'day'
        wrong()
        keymap('n', 'Y', function(ed) ed.message('no') end)";
    app.send(Command::Plugins { disabled: vec![], programs: vec![], init: Some((init.into(), serde_json::json!({ "editor": { "shiftwidth": 3 } }))) });
    assert_eq!(app.said(), "", "what is wrong was said before");
    app.keys("2X");
    assert_eq!(app.text(), "3 2\ntwo", "it comes before a plugin's");
    // (Its keys are nothing else any more, as the window has it from the first run.)
    app.engine.send(Command::Configure { set: vec![], keymaps: vec![Keymap { modes: "n".into(), keys: "<Space>ff".into(), ..Keymap::default() }] });
    app.keys("<Space>ff");
    assert_eq!(app.said(), "files");
    app.keys("<Space>x");
    assert_eq!(app.said(), "init.lua:4: attempt to call a nil value (global 'nonsense')");
    app.keys("Y");
    assert_ne!(app.said(), "no");
}

#[test]
fn a_line_of_lua() {
    let folder = Folder::new();
    let mut app = on(&folder, "a.rs", "one\ntwo\n");
    app.keys(":lua ed.set_line(2, ed.filetype() .. ed.comment() .. ed.indent() .. '.')<CR>");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("one\nrust//    .", ""));
    app.keys(":lua = ed.line_count(), 6 * 7<CR>");
    assert_eq!(app.said(), "2 42");
    app.keys(":lua ed.set_line(1, 'x') ed.nothing()<CR>");
    assert_eq!((app.text().as_str(), app.said().as_str()), ("one\nrust//    .", ":lua:1: attempt to call a nil value (field 'nothing')"));
}

/// `cargo test --release -p ed-engine --test scripts -- --ignored --nocapture how_long`
#[test]
#[ignore = "only measures"]
fn how_long_it_takes() {
    let trim = "before_save(function(ed)\n  for i = 1, ed.line_count() do\n    local line = ed.line(i)\n    local trimmed = line:gsub('%s+$', '')\n    if trimmed ~= line then ed.set_line(i, trimmed) end\n  end\nend)";
    let folder = with_plugins(&[("trim.lua", trim), ("none.lua", "command('Nothing', print) operator('gn', function() end)")]);
    for lines in [1_000, 10_000, 100_000] {
        let mut app = on(&folder, "a.rs", &"    let value = compute(first, second) + 1;  \n".repeat(lines));
        app.keys(":set plugintimeout=60000<CR>qaA;<Esc>jq");
        let mut time = |keys: &str| {
            let start = Instant::now();
            app.keys(keys);
            let said = app.said();
            println!("{lines} lines, {keys}: {:?} {said}", start.elapsed());
        };
        for keys in [":Nothing<CR>", "gnn", "gcc", ":w<CR>", ":w<CR>", ":SortLines<CR>", "gcG", "gg:Align<CR>", &format!("gg{}@a", lines / 2), "u"] {
            time(keys);
        }
    }
}

#[test]
fn plugins_run_programs_that_the_settings_allow() {
    let code = r#"
        command("Upper", { range = "whole file" }, function(ed, args)
          ed.run({ "tr", "a-z", "A-Z" }, { input = ed.text() }, function(ed, result)
            assert(result.ok and result.code == 0 and result.err == "")
            ed.set_lines(1, ed.line_count(), { (result.out:gsub("\n$", "")) })
          end)
        end)
        command("Where", {}, function(ed)
          ed.run({ "sh", "-c", "pwd; echo wrong >&2; exit 3" }, function(ed, result)
            ed.message(result.code, tostring(result.ok), result.out, result.err, ed.path())
          end)
        end)
        command("Slow", {}, function(ed, args)
          ed.run({ "sh", "-c", "sleep 0.3; echo done" }, { if_changed = args.bang }, function(ed, result) ed.set_line(1, result.out:sub(1, 4)) end)
        end)
        command("Long", {}, function(ed) ed.run({ "sleep", "60" }, { time = 0.1 }, function(ed) ed.message("no") end) end)
        command("Other", {}, function(ed) ed.run({ "cat" }, function(ed) end) end)
        command("None", {}, function(ed) ed.run({ "no-such-program" }, function(ed) end) end)
        command("Fails", {}, function(ed) ed.run({ "sh", "-c", "" }, function(ed) ed.set_line(1, "half") nonsense() end) end)
        before_save(function(ed) ed.run({ "sh" }, function(ed) end) end)
    "#;
    let folder = with_plugins(&[("run.lua", code)]);
    let mut app = on(&folder, "a.txt", "one\n");
    let allow = |app: &mut App, names: &[&str]| app.send(Command::Plugins { disabled: vec![], programs: names.iter().map(|n| n.to_string()).collect(), init: None });
    app.keys(":Upper<CR>");
    assert_eq!(app.said(), "run.lua:3: Plugins may not run tr. To allow it, put it into config.toml: [plugins] programs = [\"tr\"]");
    allow(&mut app, &["tr", "sh", "sleep", "no-such-program"]);
    app.keys(":Upper<CR>");
    app.until("it is done", |a| a.text() == "ONE");
    app.keys("u");
    assert_eq!(app.text(), "one", "it is a step");
    // In the file's folder, with all that it says.
    app.keys(":Where<CR>");
    let there = folder.0.join("work").canonicalize().unwrap();
    app.until("it is said", |a| a.news.iter().any(|e| matches!(e, Event::Message { text, .. } if text.starts_with(&format!("3 false {}\n wrong\n", there.display())) && text.ends_with("a.txt"))));
    // What was typed meanwhile isn't lost; a plugin can say that it doesn't matter.
    app.keys(":Slow<CR>x");
    app.until("it says so", |a| a.news.iter().any(|e| matches!(e, Event::Message { error: true, text } if text.starts_with("The text was changed while sh ran"))));
    assert_eq!(app.text(), "ne");
    app.keys(":Slow!<CR>ix");
    app.until("it is done, also while something is typed", |a| a.text() == "done");
    app.keys("<Esc>");
    // In its file, which another one can be in the place of; and not once that is closed.
    let other = folder.file("b.txt", "two\n");
    app.keys(":Slow<CR>");
    app.open(&other);
    app.settle();
    std::thread::sleep(Duration::from_millis(500));
    app.settle();
    assert_eq!(app.text(), "two");
    app.keys(":Slow<CR>:bd<CR>");
    std::thread::sleep(Duration::from_millis(500));
    app.settle();
    assert_eq!(app.text(), "done");
    for (command, says) in [
        ("Long", "sleep took too long, and was stopped"),
        ("Other", "Plugins may not run cat"),
        ("None", "There is no program no-such-program"),
        ("Fails", "attempt to call a nil value (global 'nonsense')"),
        ("w", "only a plugin's commands, keymaps and operators can run programs"),
        ("lua ed.run({ 'sh' }, function() end)", "only a plugin's commands, keymaps and operators can run programs"),
        ("lua ed.run('sh')", "ed.run takes a program with its arguments"),
    ] {
        app.news.clear();
        app.keys(&format!(":{command}<CR>"));
        app.until(says, |a| a.news.iter().any(|e| matches!(e, Event::Message { error: true, text } if text.contains(says))));
        assert_eq!(app.text(), "done");
    }
}
