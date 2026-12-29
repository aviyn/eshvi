//! Source Control and the view of what was changed.

use super::*;

impl Home {
    pub(super) fn git(&self, args: &[&str]) -> String {
        let mut git = std::process::Command::new("git");
        git.arg("-C").arg(self.0.join("work")).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args);
        let out = git.env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
    }

    /// A repository with two files that were changed since the commit, and a new one.
    fn repository() -> Home {
        let lines: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let home = Home::new(&[("work/a.rs", "fn main() {\n    one();\n}\n"), ("work/b.txt", &lines)]);
        home.git(&["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
            home.git(&["config", key, value]);
        }
        home.git(&["add", "."]);
        home.git(&["commit", "-qm", "first"]);
        home.write("work/a.rs", "fn main() {\n    two();\n}\n");
        home.write("work/b.txt", &lines.replace("line 5\n", "five\n").replace("line 25\n", "line 25\nand more\n"));
        home.write("work/new.txt", "new\n");
        home
    }
}

const CTRL_SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::CTRL };

fn changed(w: &Window, staged: usize, changes: usize) -> bool {
    w.scm.view.repo().is_some_and(|r| (r.staged.len(), r.changes.len()) == (staged, changes))
}

/// The view has read all its files, and shows this many.
fn read(w: &Window, files: usize) -> bool {
    w.diff.as_ref().is_some_and(|d| d.view.sections.len() == files && d.view.sections.iter().all(|s| s.loaded.is_some()))
}

#[test]
fn changes_are_staged_and_committed() {
    let home = Home::repository();
    let mut w = home.open(&["a.rs"]);
    w.until("git was asked", |w| changed(w, 0, 3));
    w.key(Key::G, CTRL_SHIFT);
    w.settle();
    assert_eq!((w.w().side, w.w().focus), (SideView::Git, Focus::Side));
    // The message has the keyboard; Tab goes to the list.
    w.typed("second");
    w.key(Key::Tab, Modifiers::NONE);
    w.settle();
    w.typed("s");
    w.key(Key::S, Modifiers::NONE);
    w.until("it is staged", |w| changed(w, 1, 2));
    assert_eq!(home.git(&["diff", "--cached", "--name-only"]), "a.rs");
    // The keys went nowhere else.
    assert_eq!(w.text(0), "fn main() {\n    two();\n}");
    w.key(Key::C, Modifiers::NONE);
    w.settle();
    w.cmd(Key::Enter, Modifiers::NONE);
    w.until("it is committed", |w| changed(w, 0, 2));
    assert_eq!(home.git(&["log", "--format=%s"]), "second\nfirst");
    // Again: it goes, and the text has the keyboard.
    w.key(Key::Tab, Modifiers::NONE);
    w.key(Key::G, CTRL_SHIFT);
    w.settle();
    assert_eq!((w.w().explorer.visible, w.w().focus), (false, Focus::Editor));
    w.typed("x");
    w.until("the text is changed", |w| w.tabs[0].modified);
}

#[test]
fn a_file_s_changes_are_looked_at_staged_and_discarded() {
    let home = Home::repository();
    let mut w = home.open(&["a.rs"]);
    w.typed(":SourceControl");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("git was asked", |w| w.side == SideView::Git && changed(w, 0, 3));
    w.key(Key::Tab, Modifiers::NONE);
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the changes show", |w| read(w, 1) && w.scm.view.commit_count() == 1);
    assert_eq!((w.w().focus, w.w().diff.as_ref().unwrap().view.sections[0].spec.path.as_str()), (Focus::Diff, "b.txt"));
    w.h.run_steps(4);
    w.h.snapshot("diff");
    // The first change is staged, and the other one discarded, which is asked for twice.
    let next = |w: &mut Win| {
        w.key(Key::CloseBracket, Modifiers::NONE);
        w.key(Key::C, Modifiers::NONE);
    };
    next(&mut w);
    w.key(Key::Minus, Modifiers::NONE);
    w.until("a part is staged", |w| changed(w, 1, 3));
    assert!(home.git(&["diff", "--cached"]).contains("+five"));
    w.until("it is read again", |w| w.diff.as_ref().is_some_and(|d| d.view.sections[0].counts() == Some((1, 0))));
    w.key(Key::X, Modifiers::SHIFT);
    w.key(Key::X, Modifiers::SHIFT);
    w.until("the other is gone", |w| changed(w, 1, 2));
    assert!(!home.read("work/b.txt").contains("and more") && home.read("work/b.txt").contains("five"));
    // `:` is the editor's, and then the view has the keyboard again.
    w.typed(":");
    w.key(Key::Colon, Modifiers::SHIFT);
    w.until("the command line shows", |w| !w.editor.cmdline.is_empty());
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is gone", |w| w.editor.cmdline.is_empty() && w.focus == Focus::Diff);
    w.key(Key::Q, Modifiers::NONE);
    w.settle();
    assert!(w.w().diff.is_none() && w.w().focus == Focus::Editor);
    assert_eq!(w.text(0), "fn main() {\n    two();\n}");
}

/// A commit hook that doesn't end: quitting asks, and `:GitCancel` stops it.
#[test]
fn a_commit_that_hangs_is_cancelled() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::repository();
    home.write("work/.git/hooks/pre-commit", "#!/bin/sh\nsleep 60\n");
    std::fs::set_permissions(home.0.join("work/.git/hooks/pre-commit"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut w = home.open(&["a.rs"]);
    w.until("git was asked", |w| changed(w, 0, 3));
    w.h.state_mut().as_mut().unwrap().run_git(ui::git::Op::Commit { message: "never".into(), amend: false, stage_all: true, then: Default::default() });
    w.until("it takes long", |w| w.scm.ops.long() == Some("Committing"));
    w.act(Act::Quit);
    assert!(matches!(w.w().questions.front(), Some(dialogs::Question::Quit { ends, .. }) if ends == "git isn't done yet (Committing)."));
    w.key(Key::Escape, Modifiers::NONE);
    w.typed(":GitCancel");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is over", |w| w.scm.ops.running.is_empty());
    assert!(w.message().contains("Commit was cancelled."), "{}", w.message());
    assert_eq!(home.git(&["log", "--format=%s"]), "first");
    w.act(Act::Quit);
    w.until("nothing is asked", |w| w.leaving);
}

#[test]
fn what_is_not_saved_is_not_discarded() {
    let home = Home::repository();
    let mut w = home.open(&["a.rs"]);
    w.typed("x");
    w.until("there is a change", |w| w.tabs[0].modified);
    w.act(Act::SourceControl);
    w.until("git was asked", |w| changed(w, 0, 3));
    let discard = ui::git::Op::Discard { tracked: vec!["a.rs".into()], untracked: Vec::new() };
    w.h.state_mut().as_mut().unwrap().run_git(discard.clone());
    assert_eq!(w.message(), "a.rs has changes that aren't saved: save or undo them first");
    w.settle();
    assert!(home.read("work/a.rs").contains("two"));
    // Undone, it can be, and shows what git has.
    w.act(Act::Do(Do::Undo));
    w.until("there is none", |w| !w.tabs[0].modified);
    w.h.state_mut().as_mut().unwrap().run_git(discard);
    w.until("it is discarded", |w| changed(w, 0, 2));
    w.settle();
    assert_eq!(w.text(0), "fn main() {\n    one();\n}");
}

#[test]
fn the_side_bar_shows_source_control() {
    let home = Home::repository();
    home.write(".config/eshvi/config.toml", "scrollbar = \"always\"");
    let mut w = home.open(&["b.txt"]);
    w.act(Act::SourceControl);
    w.until("git was asked", |w| changed(w, 0, 3) && w.scm.view.commit_count() == 1);
    w.settle();
    w.h.snapshot("source_control");
}

#[test]
fn a_change_in_the_text_is_staged_and_undone() {
    let home = Home::repository();
    let mut w = home.open(&["b.txt"]);
    w.until("git was asked", |w| changed(w, 0, 3));
    let line = |w: &Win| w.w().active().unwrap().cursors[0].pos.line;
    w.until("the changes are marked", |w| w.active().unwrap().lines[4].change.is_some());
    w.key(Key::F5, Modifiers::ALT);
    w.settle();
    assert_eq!(line(&w), 4);
    w.typed("]c");
    w.settle();
    assert_eq!(line(&w), 25);
    w.act(Act::Do(Do::StageChange));
    w.until("Source Control knows", |w| changed(w, 1, 3));
    assert_eq!(home.git(&["diff", "--cached", "--numstat"]), "1\t0\tb.txt");
    w.key(Key::F5, Modifiers::ALT | Modifiers::SHIFT);
    w.settle();
    w.act(Act::Do(Do::UndoChange));
    w.until("the line is as it was", |w| w.tabs[0].modified);
    w.typed("gg");
    w.settle();
    assert_eq!(w.text(0).lines().nth(4), Some("line 5"));
}

fn typing(w: &Window) -> bool {
    w.typing_in_diff()
}

#[test]
fn the_new_side_of_a_diff_is_typed_in() {
    let home = Home::repository();
    let mut w = home.open(&["a.rs"]);
    w.act(Act::SourceControl);
    w.until("git was asked", |w| changed(w, 0, 3));
    let view_of = |w: &mut Win, path: &str| {
        let top = home.0.join("work").canonicalize().unwrap();
        let file = ui::diff_view::FileSpec { path: path.into(), old_path: None, status: ui::diff_view::Status::Modified, left: ui::diff_view::Side::Index, right: ui::diff_view::Side::Disk };
        let request = ui::diff_view::Request { top, compared: String::new(), files: ui::diff_view::Files::List(vec![file]), focus: None, mode: ui::diff_view::Mode::Stage };
        let ctx = w.h.ctx.clone();
        w.h.state_mut().as_mut().unwrap().open_diff(&ctx, request);
        w.until("it is read", |w| read(w, 1));
        w.h.run_steps(3);
    };
    view_of(&mut w, "a.rs");
    // Two clicks after "two" in "+    two();", which is the fourth row.
    let at = {
        let (room, d) = (w.w().room, &w.w().diff.as_ref().unwrap().view);
        let g = d.geom;
        // (Two numbers of 4 characters, the sign of 2.)
        room.min + Vec2::new((8.0 + 2.0 + 7.0) * g.char_w, w.w().strip_height() + g.header_h + 2.5 * g.row_h)
    };
    // (A step of the test takes a quarter of a second.)
    w.h.ctx.options_mut(|o| o.input_options.max_double_click_delay = 5.0);
    w.click(at);
    w.click(at);
    w.until("one types", typing);
    w.typed("_more");
    w.key(Key::Q, Modifiers::NONE);
    w.typed("q");
    w.act(Act::Do(Do::Undo));
    w.typed("_a");
    assert_eq!(home.read("work/a.rs"), "fn main() {\n    two();\n}\n", "not written yet");
    w.key(Key::Escape, Modifiers::NONE);
    assert_eq!(home.read("work/a.rs"), "fn main() {\n    two_a();\n}\n");
    w.until("it is read again", |w| !typing(w) && w.diff.as_ref().unwrap().view.sections[0].diff().is_some_and(|d| d.new[1] == "    two_a();"));
    // What is typed is written when the view closes, and when another file shows.
    w.key(Key::I, Modifiers::NONE);
    w.typed("i");
    w.typed("// ");
    w.act(Act::Close);
    assert!(w.w().diff.is_none());
    assert!(home.read("work/a.rs").contains("// "), "{}", home.read("work/a.rs"));
    // The open text has both.
    w.until("the text is the new one", |w| w.editor.grids.keys().any(|g| w.editor.grid_text(*g).iter().any(|r| r.contains("// ") && r.contains("two_a"))));
}

#[test]
fn a_file_that_is_not_saved_is_not_typed_in_the_diff() {
    let home = Home::repository();
    let mut w = home.open(&["a.rs"]);
    w.typed("x");
    w.until("there is a change", |w| w.tabs[0].modified);
    w.act(Act::SourceControl);
    w.until("git was asked", |w| changed(w, 0, 3));
    w.key(Key::Tab, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the changes show", |w| read(w, 1));
    w.key(Key::CloseBracket, Modifiers::NONE);
    w.key(Key::C, Modifiers::NONE);
    w.key(Key::I, Modifiers::NONE);
    assert!(!typing(w.w()) && w.message().contains("aren't saved"), "{}", w.message());
    w.act(Act::Do(Do::Undo));
}
