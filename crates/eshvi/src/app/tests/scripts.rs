//! Plugins and macros in the window: the app's three plugins, the files in its folders, and what
//! is asked and listed.

use super::*;

impl Win {
    /// Type a `:` command.
    pub(super) fn command(&mut self, text: &str) {
        self.typed(&format!(":{text}"));
        self.key(Key::Enter, Modifiers::NONE);
        self.settle();
    }

    fn escape(&mut self) {
        self.key(Key::Escape, Modifiers::NONE);
        self.settle();
    }
}

#[test]
fn the_apps_plugins_work() {
    let home = Home::new(&[("work/a.rs", "let bb = 2;\nlet a = 1;\n")]);
    let mut w = home.open(&["a.rs"]);
    w.typed("gcc");
    w.until("the line is a comment", |w| w.active().unwrap().lines[0].text.starts_with("// let"));
    w.typed(".");
    w.settle();
    w.command("SortLines");
    assert_eq!(w.text(0), "let a = 1;\nlet bb = 2;");
    w.command("Align");
    assert_eq!(w.text(0), "let a  = 1;\nlet bb = 2;");
    assert!(!home.0.join(".config/eshvi/plugins").exists(), "nothing is written for that");
}

#[test]
fn a_macro_is_there_after_a_restart() {
    let home = Home::new(&[("work/a.txt", "a\nb\nc\n")]);
    let mut w = home.open(&["a.txt"]);
    w.typed("qaA");
    w.typed(";");
    w.escape();
    w.typed("jq");
    w.settle();
    w.command("w");
    drop(w);
    assert!(home.read(".config/eshvi/macros/a.lua").contains("ed.normal(\"A\", \";\")"));
    let mut w = home.open(&["a.txt"]);
    w.typed("gg0j@a");
    w.until("it was played", |w| w.active().unwrap().lines[1].text.ends_with(';'));
    w.typed("@@");
    w.settle();
    assert_eq!(w.text(0), "a;\nb;\nc;");
}

#[test]
fn a_named_macro_is_replaced_when_the_user_says_so() {
    let home = Home::new(&[("work/a.txt", "a\nb\nc\n"), (".config/eshvi/macros/semi.lua", "-- mine\nreturn macro(function(ed)\n  ed.normal(\"A\", \";\")\nend)\n")]);
    let mut w = home.open(&["a.txt"]);
    w.typed("qaxq");
    w.settle();
    for (key, stays) in [(Key::Escape, true), (Key::Enter, false)] {
        w.command("macro save semi");
        assert!(matches!(w.w().questions.front(), Some(dialogs::Question::Macro { from: 'a', to }) if to == "semi"));
        if stays {
            servers::quiet(&mut w);
            w.h.snapshot("replacing");
        }
        w.key(key, Modifiers::NONE);
        w.settle();
        assert!(w.w().questions.is_empty());
        assert_eq!(home.read(".config/eshvi/macros/semi.lua").contains("-- mine"), stays);
    }
    assert_eq!(w.message(), "The macro a is :semi now");
    // The list opens the file.
    w.command("macro list");
    w.until("the list is there", |w| w.picker.is_open());
    let texts = servers::drawn(&w);
    let row = texts.iter().position(|t| t == "semi").expect("it is listed");
    assert_eq!((texts[row - 1].as_str(), texts[row + 1].as_str()), ("@", "\"x\""), "{texts:?}");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("its file is open", |w| w.tabs.len() == 2);
    assert_eq!(w.names(), ["a.txt", "semi.lua"]);
}

#[test]
fn a_plugin_that_is_written_here_works_at_once() {
    let home = Home::new(&[("work/a.txt", "one\n"), (".config/eshvi/plugins/mine.lua", "command('Mine', function(ed) ed.set_line(1, 'old') end)\n")]);
    let mut w = home.open(&["a.txt"]);
    w.command("Mine");
    assert_eq!(w.text(0), "old");
    w.command(&format!("e {}", home.0.join(".config/eshvi/plugins/mine.lua").display()));
    w.command("s/old/new/");
    w.command("w");
    w.command("e a.txt");
    w.command("Mine");
    assert_eq!(w.text(0), "new");
    // Left out in init.lua, by another program; so it is only read when that is asked for.
    home.write(".config/eshvi/init.lua", "treesitter.auto_install = false\nplugin.disable('mine')\nplugin.disable('sort')");
    home.write(".config/eshvi/config.toml", "theme = \"day\"");
    assert_eq!(w.h.ctx.theme(), egui::Theme::Dark);
    w.command("ConfigReload");
    w.until("the theme is another, for egui too", |w| w.config.theme == "day" && w.egui_theme.is_some());
    w.h.run();
    assert_eq!(w.h.ctx.theme(), egui::Theme::Light);
    for name in ["Mine", "SortLines"] {
        w.command(name);
        assert_eq!(w.message(), format!("There is no command :{name}"));
    }
    // A plugin that goes wrong says where, and changes nothing.
    home.write(".config/eshvi/plugins/bad.lua", "command('Bad', function(ed)\n  ed.set_line(1, 'gone')\n  nonsense()\nend)");
    w.command("ConfigReload");
    w.command("Bad");
    assert_eq!((w.message().as_str(), w.text(0).as_str()), ("bad.lua:3: attempt to call a nil value (global 'nonsense')", "new"));
}
