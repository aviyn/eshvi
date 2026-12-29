//! Replacing in all files, with a look at it first.

use ui::diff_view::{Cursor, Mode as View};

use super::servers::quiet;
use super::*;

fn home() -> Home {
    let long: String = (1..=30).map(|n| if n == 5 || n == 25 { format!("the name is {n}\n") } else { format!("line {n}\n") }).collect();
    Home::new(&[("work/a.txt", "a name\nand none\n"), ("work/src/b.txt", &long), ("work/c.txt", "c\n")])
}

/// It shows this many files, with these numbers of lines added.
fn shows(w: &Window, added: &[usize]) -> bool {
    let of = |d: &super::super::diff::Diff| d.view.mode == View::Replace && d.view.sections.iter().map(|s| s.counts().map(|c| c.0)).eq(added.iter().map(|a| Some(*a)));
    w.diff.as_ref().is_some_and(of)
}

#[test]
fn what_is_replaced_is_looked_at_first() {
    let home = home();
    let mut w = home.open(&["c.txt"]);
    w.command("Replace/name/title/");
    w.until("it shows", |w| shows(w, &[1, 2]));
    assert_eq!(w.w().focus, Focus::Diff);
    quiet(&mut w);
    w.h.snapshot("replace");
    // The first in b.txt stays as it is.
    w.key(Key::N, Modifiers::NONE);
    w.key(Key::N, Modifiers::NONE);
    w.key(Key::R, Modifiers::NONE);
    w.until("it is left out", |w| shows(w, &[1, 1]));
    // Nothing is done before all is accepted.
    assert_eq!(home.read("work/a.txt"), "a name\nand none\n");
    assert_eq!(w.w().tabs.len(), 1);
    w.key(Key::A, Modifiers::NONE);
    w.until("it is done", |w| w.diff.is_none() && w.tabs.iter().filter(|t| t.modified).count() == 2);
    w.command("wa");
    w.until("all is saved", |w| w.tabs.iter().all(|t| !t.modified));
    assert_eq!(home.read("work/a.txt"), "a title\nand none\n");
    let b = home.read("work/src/b.txt");
    assert!(b.contains("the name is 5\n") && b.contains("the title is 25\n"), "{b}");
}

#[test]
fn a_file_is_left_out_and_nothing_is_done_when_it_is_closed() {
    let home = home();
    let mut w = home.open(&["c.txt"]);
    w.command(r"Replace/(name)/<\1>/");
    w.until("it shows", |w| shows(w, &[1, 2]));
    let diff = &mut w.h.state_mut().as_mut().unwrap().diff.as_mut().unwrap().view;
    let left = diff.do_action(ui::diff_view::Do::LeaveOutFile, Cursor { section: 1, row: None });
    let Some(ui::diff_view::Action::Edit(edit)) = left else { panic!() };
    assert!(w.h.state_mut().as_mut().unwrap().change_replacing(&edit));
    w.until("the file is left out", |w| shows(w, &[1, 0]));
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is closed", |w| w.diff.is_none());
    w.settle();
    assert!(w.w().tabs.len() == 1 && w.w().focus == Focus::Editor);
    // With nothing left of it nothing is done either.
    w.command("Replace/a name/x/");
    w.until("it shows", |w| shows(w, &[1]));
    w.key(Key::N, Modifiers::NONE);
    w.key(Key::R, Modifiers::NONE);
    w.until("it is left out", |w| shows(w, &[0]));
    w.key(Key::A, Modifiers::NONE);
    w.until("it is closed", |w| w.diff.is_none());
    w.settle();
    assert_eq!(w.w().tabs.len(), 1);
}

#[test]
fn what_is_looked_for_in_files_can_be_replaced() {
    let home = home();
    let mut w = home.open(&["c.txt"]);
    w.cmd(Key::F, Modifiers::SHIFT);
    w.until("the picker is open", |w| w.picker.is_open());
    w.settle();
    w.typed("a/b<c");
    w.settle();
    w.key(Key::R, Modifiers::CTRL);
    let line = |w: &Window| w.editor.cmdline.last().map(|l| l.content[0].text.clone()).unwrap_or_default();
    w.until("it is on the command line", |w| !w.picker.is_open() && line(w) == r"Replace/a\/b<c/");
}

/// A key that closes the view, or gives the keyboard away, isn't typed in the text too.
#[test]
fn a_key_of_the_view_is_not_the_texts() {
    let home = home();
    let mut w = home.open(&["c.txt"]);
    let normal = |w: &Window| w.frame.as_ref().is_some_and(|f| f.mode == Mode::Normal && f.recording.is_none());
    w.command("Replace/name/title/");
    w.until("it shows", |w| shows(w, &[1, 2]));
    w.press(Key::Q, "q");
    w.settle();
    assert!(w.w().diff.is_none() && normal(w.w()), "{:?}", w.w().frame.as_ref().map(|f| (f.mode, f.recording)));
    w.command("Replace/name/title/");
    w.until("it shows", |w| shows(w, &[1, 2]));
    w.press(Key::Colon, ":");
    w.settle();
    assert_eq!(w.w().editor.cmdline.last().map(|l| l.content[0].text.as_str()), Some(""));
    w.key(Key::Escape, Modifiers::NONE);
    w.until("the view has the keyboard again", |w| w.focus == Focus::Diff);
    w.press(Key::A, "a");
    w.until("it is done", |w| w.diff.is_none() && w.tabs.iter().filter(|t| t.modified).count() == 2);
    w.settle();
    assert!(normal(w.w()));
    // What is typed after it is.
    w.press(Key::X, "x");
    w.until("a letter is gone", |w| w.tabs[0].modified);
    assert_eq!(w.text(0), "");
}
