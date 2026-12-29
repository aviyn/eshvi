//! The lists to choose from, beside those of files, names and problems.

use super::*;

/// Keys that come with those that open something are for that, not Vim's.
#[test]
fn keys_typed_ahead_are_for_what_opens() {
    let home = Home::new(&[("work/a.txt", "one\ntwo\nthree\n"), ("work/main.rs", "x\n")]);
    let mut w = home.open(&["a.txt"]);
    let at_once = |w: &mut Win, before: &str, enter: bool, then: &str| {
        w.event(Ev::Text(before.into()));
        if enter {
            w.event(Ev::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        }
        w.event(Ev::Text(then.into()));
        w.h.step();
    };
    at_once(&mut w, " ff", false, "main");
    w.until("the files are listed", |w| w.picker.is_open() && w.picker.state().query == "main");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is closed", |w| !w.picker.is_open());
    // The explorer has the keyboard: `j` and `Enter` are its.
    at_once(&mut w, ":Explorer", true, "j");
    w.until("the explorer has the keyboard", |w| w.focus == Focus::Side);
    w.settle();
    assert_eq!(w.w().active().unwrap().cursors[0].pos, Pos::new(0, 0));
    // What leaves the keyboard with the text does no harm to what is typed next.
    w.key(Key::Escape, Modifiers::NONE);
    w.until("the text has it", |w| w.focus == Focus::Editor);
    at_once(&mut w, ":GitCancel", true, "jx");
    w.until("the second line is changed", |w| w.tabs[0].modified);
    assert_eq!(w.text(0), "one\nwo\nthree");
}

#[test]
fn a_letter_shows_in_the_frame_that_it_is_typed_in() {
    let home = Home::new(&[("work/a.txt", "one\n")]);
    let mut w = home.open(&["a.txt"]);
    w.typed("i");
    w.settle();
    let at_once = (1..=20)
        .filter(|n| {
            w.event(Ev::Text("x".into()));
            w.h.step();
            let shows = w.text(0) == format!("{}one", "x".repeat(*n));
            w.settle();
            shows
        })
        .count();
    // (A busy machine may miss one.)
    assert!(at_once >= 12, "only {at_once} of 20");
}

fn row(w: &Window) -> String {
    w.picker.state().row.map(|r| r.text).unwrap_or_default()
}

impl Win {
    /// Type keys, and wait for the picker that they open.
    #[track_caller]
    fn opens(&mut self, keys: &str) {
        self.typed(keys);
        if keys.starts_with(':') {
            self.key(Key::Enter, Modifiers::NONE);
        }
        self.until("the picker is open", |w| w.picker.is_open());
        self.settle();
    }

    /// Narrow it down to the row with this text, and choose that.
    #[track_caller]
    fn chooses(&mut self, query: &str, text: &str) {
        self.typed(query);
        self.until(&format!("{text} is found"), |w| row(w) == text);
        self.key(Key::Enter, Modifiers::NONE);
        self.settle();
    }
}

#[test]
fn everything_that_can_be_done() {
    let home = Home::new(&[("work/a.txt", "b\na\n")]);
    let mut w = home.open(&["a.txt"]);
    w.cmd(Key::P, Modifiers::SHIFT);
    w.until("the picker is open", |w| w.picker.is_open());
    w.settle();
    w.typed("split");
    w.settle();
    w.h.snapshot("commands");
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    // A menu's item.
    w.opens(" sC");
    w.chooses("split ri", "Window: Split Right");
    assert_eq!(w.w().frame.as_ref().unwrap().views.len(), 2);
    // What was run last is the first there.
    w.opens(":PickCommands");
    assert_eq!(row(w.w()), "Window: Split Right");
    // A plugin's command.
    w.chooses("SortL", ":SortLines");
    w.until("it is sorted", |w| w.tabs[0].modified);
    assert_eq!(w.text(0), "a\nb");
    // One that needs more is typed only.
    w.opens(" sC");
    w.chooses(":Rename", ":Rename");
    assert_eq!(w.w().editor.cmdline.last().map(|l| l.content[0].text.as_str()), Some("Rename "));
}

#[test]
fn files_that_are_or_were_open() {
    let home = Home::new(&[("work/a.txt", "a\n"), ("work/b.txt", "b\n"), ("work/c.txt", "c\n"), ("other/d.txt", "d\n")]);
    let mut w = home.open(&["a.txt", "b.txt"]);
    let shows = |w: &Window, name: &str| w.active_tab().and_then(|t| t.path.as_deref()).is_some_and(|p| p.ends_with(name));
    w.opens(" ,");
    w.chooses("a.t", "a.txt");
    w.until("it shows", |w| shows(w, "a.txt"));
    w.typed(&format!(":e {}", home.0.join("other/d.txt").display()));
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it shows", |w| shows(w, "d.txt"));
    for _ in 0..2 {
        w.typed(":bd");
        w.key(Key::Enter, Modifiers::NONE);
        w.settle();
    }
    w.until("one is left", |w| w.tabs.len() == 1);
    w.opens(" fr");
    w.chooses("d.t", "~/other/d.txt");
    w.until("it shows", |w| shows(w, "d.txt"));
    // The last list, as it was left.
    w.opens(" sR");
    assert_eq!((w.w().picker.state().query.as_str(), row(w.w()).as_str()), ("d.t", ""));
}

#[test]
fn places_and_what_was_typed() {
    let lines: String = (1..=40).map(|n| format!("line {n}\n")).collect();
    let home = Home::new(&[("work/a.txt", &lines), ("work/b.txt", "b\n")]);
    let mut w = home.open(&["b.txt", "a.txt"]);
    w.typed("10Gma20GmB\"cyygg");
    w.opens(" sm");
    w.until("the preview is there", |w| row(w) == "'a");
    super::servers::quiet(&mut w);
    w.h.snapshot("marks");
    w.chooses("'B", "'B");
    let line = |w: &Window| w.active().unwrap().cursors[0].pos.line;
    w.until("it is there", |w| line(w) == 19);
    w.opens(" sb");
    assert_eq!(row(w.w()), "line 20");
    w.chooses("line 33", "line 33");
    w.until("it is there", |w| line(w) == 32);
    w.opens(" sj");
    w.chooses("a.txt:20", "a.txt:20");
    w.until("it is there", |w| line(w) == 19);
    w.typed("gg");
    w.opens(" s\"");
    w.chooses("\"c", "\"c");
    assert!(w.text(0).starts_with("line 1\nline 20\nline 2\n"), "{}", w.text(0));
    // Undone, and again.
    w.typed("x");
    w.opens(" su");
    w.chooses("opened", "The file as it was opened");
    w.until("nothing is changed", |w| w.tabs.iter().all(|t| !t.modified));
    w.opens(" su");
    w.chooses("+ line", "+ line 20");
    w.until("it is there", |w| w.tabs.iter().any(|t| t.modified));
    assert!(w.text(0).starts_with("line 1\nline 20\nline 2\n"), "{}", w.text(0));
    // Commands, searches and keymaps.
    w.typed(":3");
    w.key(Key::Enter, Modifiers::NONE);
    w.typed("G");
    w.opens(" :");
    w.chooses("3", "3");
    w.until("it is there", |w| line(w) == 2);
    w.typed("/33");
    w.key(Key::Enter, Modifiers::NONE);
    w.typed("gg");
    w.opens(" s/");
    w.chooses("33", "33");
    w.until("it is there", |w| line(w) == 33);
    w.opens(" sk");
    w.chooses("<Space>,", "<Space>,");
    w.until("that one is open", |w| w.picker.is_open() && row(w) == "b.txt");
}

#[test]
fn themes_are_tried_on() {
    let home = Home::new(&[("work/a.txt", "a\n"), (".config/eshvi/config.toml", "# mine\n[explorer]\nwidth = 200\n")]);
    let mut w = home.open(&["a.txt"]);
    let (night, day) = (Theme::load(Path::new("/none"), "night").unwrap(), Theme::load(Path::new("/none"), "day").unwrap());
    assert_eq!(*w.w().theme, night);
    for key in [Key::Escape, Key::Enter] {
        w.opens(" uC");
        assert_eq!(row(w.w()), "night");
        w.key(Key::ArrowDown, Modifiers::NONE);
        w.until("it is tried on", |w| *w.theme == day);
        w.key(key, Modifiers::NONE);
        w.settle();
        assert_eq!(*w.w().theme == day, key == Key::Enter);
    }
    assert_eq!(home.read(".config/eshvi/config.toml"), "theme = \"day\"\n# mine\n[explorer]\nwidth = 200\n");
}

#[test]
fn the_commits_of_a_file_and_a_line() {
    let home = Home::new(&[("work/a.txt", "one\ntwo\n")]);
    home.git(&["init", "-q", "-b", "main"]);
    for (text, about) in [("one\ntwo\n", "first"), ("one\n2\n", "second"), ("1\n2\n", "third")] {
        home.write("work/a.txt", text);
        home.git(&["add", "."]);
        home.git(&["commit", "-qm", about]);
    }
    let mut w = home.open(&["a.txt"]);
    w.typed("j");
    w.opens(" gL");
    assert_eq!(row(w.w()), "second");
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    w.opens(" gf");
    assert_eq!(row(w.w()), "third");
    w.chooses("second", "second");
    w.until("what it did is shown", |w| w.diff.as_ref().is_some_and(|d| d.view.sections.len() == 1 && d.view.sections[0].loaded.is_some()));
}
