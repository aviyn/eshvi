//! What is there when a window opens again.

use ui::agent_status::Conversation;
use ui::bottom_panel::View;
use ui::focus::Focus;

use super::*;

const SHELL: &str = "[terminal]\nshell = \"/bin/sh\"\nshell_args = []\n";
const FILES: &[(&str, &str)] = &[("work/a.txt", "one\ntwo\nthree\n"), ("work/b.txt", "b\n"), ("work/sub/c.txt", "c\n"), ("more/d.txt", "d\n"), (".config/eshvi/config.toml", SHELL)];

/// What the terminal that shows says.
fn says(w: &Window) -> String {
    let panel = &w.bottom.panel;
    let Some(view) = panel.tabs.current.and_then(|id| panel.views.get(&id)) else { return String::new() };
    let size = view.terminal().size();
    view.terminal().text_between((0, 0), (size.rows as usize - 1, size.cols as usize - 1))
}

impl Home {
    fn in_folder(&self, folder: Option<&str>) -> Win {
        self.start(Opening { folder: folder.map(|f| self.0.join(f)), files: Vec::new() })
    }

    fn kept(&self) -> Vec<String> {
        let dir = std::fs::read_dir(self.0.join(".local/state/eshvi/sessions"));
        let mut names: Vec<String> = dir.into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.ends_with(".json")).map(|n| n.split('-').next().unwrap().to_owned()).collect();
        names.sort();
        names
    }
}

impl Win {
    fn open_file(&mut self, path: PathBuf) {
        let n = self.w().tabs.iter().filter(|t| t.path.is_some()).count();
        self.h.state_mut().as_mut().unwrap().open_file(path, None);
        self.until("it is open", |w| w.tabs.iter().filter(|t| t.path.is_some()).count() == n + 1);
        self.settle();
    }

    fn quit(mut self) {
        self.act(Act::Quit);
        self.until("it is through", |w| w.leaving);
    }
}

#[test]
fn a_folder_opens_as_it_was_left() {
    let home = Home::new(FILES);
    let work = home.0.join("work");
    let mut w = home.in_folder(Some("work"));
    w.open_file(work.join("a.txt"));
    w.typed("jl");
    w.act(Act::SplitRight);
    w.open_file(work.join("sub/c.txt"));
    let ctx = w.h.ctx.clone();
    w.h.state_mut().as_mut().unwrap().add_folder(&ctx, &home.0.join("more"));
    w.act(Act::Terminal);
    w.until("a shell", |w| w.focus.in_terminal());
    w.typed("cd sub; echo a$((1 + 1))b");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it did that", |w| says(w).contains("a2b"));
    // The edges of the side bar and of the panel are elsewhere.
    // (What is tested has a margin of 8.)
    let edge = Pos2::new(w.w().side_width + 7.0, 200.0);
    w.drag(edge, edge + Vec2::new(60.0, 0.0));
    let edge = w.w().bottom.panel.rect.unwrap().center_top();
    w.drag(edge, edge - Vec2::new(0.0, 40.0));
    w.settle();
    let sizes = |w: &Window| (w.side_width.round(), w.bottom.panel.rect.unwrap().height().round());
    let before = sizes(w.w());
    assert!(before.0 > 280.0, "{before:?}");
    // While it is open, another window on the folder is a new one, and is not kept.
    w.until("it is written", |w| w.folders.sessions().read_dir().is_ok_and(|d| d.count() > 1));
    let mut other = home.in_folder(Some("work"));
    assert_eq!(other.names(), [NO_NAME]);
    other.open_file(work.join("b.txt"));
    other.quit();
    w.quit();

    let mut w = home.in_folder(Some("work"));
    w.until("the files are there", |w| w.tabs.len() == 2 && w.splits.placed.len() == 2);
    w.until("the shell is", |w| says(w).contains("restored"));
    w.settle();
    assert_eq!((w.names(), w.w().focus), (vec!["a.txt".into(), "c.txt".into()], Focus::Editor));
    assert_eq!((w.text(0), w.text(1)), ("one\ntwo\nthree".into(), "c".into()));
    let view = |w: &Win, i: usize| w.w().frame.as_ref().unwrap().views.iter().find(|v| v.view == w.placed()[i].view).unwrap().clone();
    assert_eq!((view(&w, 0).cursors[0].pos, w.split(true).view), (Pos::new(1, 1), w.placed()[1].view));
    assert_eq!((sizes(w.w()), w.w().bottom.panel.view, w.w().explorer.added()), (before, View::Terminals, &[home.0.join("more")][..]));
    assert!(says(w.w()).contains("a2b"), "{}", says(w.w()));
    w.act(Act::Terminal);
    w.typed("pwd");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is in that folder", |w| says(w).contains("/work/sub"));
    // Without its terminal, nothing of that stays.
    let texts = home.0.join(".local/state/eshvi/sessions/terminals");
    assert_eq!(texts.read_dir().unwrap().count(), 1);
    w.act(Act::CloseTerminal);
    w.quit();
    assert_eq!(texts.read_dir().unwrap().count(), 0);
}

#[test]
fn which_windows_are_kept() {
    let home = Home::new(FILES);
    // Not one that was started with files.
    let w = home.open(&["a.txt"]);
    w.quit();
    assert_eq!(home.kept(), [""; 0]);
    let mut w = home.in_folder(Some("work"));
    w.open_file(home.0.join("work/a.txt"));
    w.quit();
    let w = home.open(&["b.txt"]);
    assert_eq!(w.names(), ["b.txt"]);
    w.quit();
    let mut w = home.in_folder(Some("more"));
    w.open_file(home.0.join("more/d.txt"));
    assert_eq!(home.kept(), ["work"]);
    w.quit();
    assert_eq!(home.kept(), ["more", "work"]);
    // Without a folder it is the one that was open last. Another one that is opened in it has
    // what is open, and what it had itself is left alone.
    let mut w = home.in_folder(None);
    w.until("it is open", |w| w.tabs.iter().any(|t| t.path.is_some()));
    assert_eq!((w.names(), w.w().folder.clone()), (vec!["d.txt".into()], Some(home.0.join("more"))));
    let ctx = w.h.ctx.clone();
    w.h.state_mut().as_mut().unwrap().show_folder(&ctx, home.0.join("work"));
    w.settle();
    assert_eq!(w.names(), ["d.txt"]);
    w.quit();
    let mut w = home.in_folder(Some("work"));
    w.until("it is open", |w| w.tabs.iter().any(|t| t.path.is_some()));
    assert_eq!(w.names(), ["a.txt"]);
    // With nothing open, another folder brings what it had.
    w.act(Act::New);
    w.act(Act::PreviousTab);
    w.act(Act::Close);
    w.until("it is closed", |w| w.tabs.iter().all(|t| t.path.is_none()));
    w.h.state_mut().as_mut().unwrap().show_folder(&ctx, home.0.join("more"));
    w.until("it is open", |w| w.tabs.iter().any(|t| t.path.is_some()));
    assert_eq!(w.names(), ["d.txt"]);
    w.quit();
    // Turned off.
    home.write(".config/eshvi/config.toml", "[session]\nauto = false\n");
    let w = home.in_folder(Some("more"));
    assert_eq!(w.names(), [NO_NAME]);
    w.quit();
    assert_eq!(home.in_folder(None).w().folder, None);
}

#[test]
fn agents_go_on_in_their_conversations() {
    let home = super::agent::home(&[("work/a.txt", "one\n"), ("said.jsonl", "{}\n")]);
    // (It says what it was started with.)
    home.write("bin/claude", "#!/bin/sh\necho \"in $(basename \"$PWD\") with $*.\"\nread -r line\n");
    let args = |w: &Window, i: usize| {
        let panel = &w.agents.panel;
        let view = &panel.views[&panel.tabs.tabs[i].id];
        view.terminal().text_between((0, 0), (20, 39)).replace('\n', "").trim_end().to_owned()
    };
    let mut w = home.in_folder(Some("work"));
    for i in 0..2 {
        w.command("AgentNew");
        w.until("it runs", |w| w.agents.panel.tabs.tabs.len() == i + 1 && args(w, i).ends_with('.'));
        w.key(Key::H, Modifiers::CTRL);
        w.until("the text has the keys", |w| w.focus == Focus::Editor);
    }
    {
        let panel = &mut w.h.state_mut().as_mut().unwrap().agents.panel;
        let first = panel.tabs.tabs[0].id;
        panel.data.get_mut(&first).unwrap().conversation = Conversation::new("abc-1", &home.0.join("said.jsonl").to_string_lossy());
        panel.tabs.select(first);
    }
    w.settle();
    // (They would be asked about.)
    w.h.state_mut().as_mut().unwrap().send(Command::Quit(Unsaved::Ask));
    w.until("it is through", |w| w.leaving);
    drop(w);

    let mut w = home.in_folder(Some("work"));
    w.until("both run", |w| w.agents.panel.tabs.tabs.len() == 2 && (0..2).all(|i| args(w, i).ends_with('.')));
    let panel = &w.w().agents.panel;
    assert!(panel.shown && panel.tabs.current == Some(panel.tabs.tabs[0].id) && w.w().focus == Focus::Editor);
    assert!(args(w.w(), 0).contains("--resume abc-1") && !args(w.w(), 1).contains("--resume"), "{} {}", args(w.w(), 0), args(w.w(), 1));
    w.settle();
}

#[test]
fn files_and_folders_opened_from_the_finder() {
    let home = Home::new(&[("work/a.txt", "a\n"), ("other/b.txt", "b\n")]);
    let mut w = home.open(&["a.txt"]);
    w.w().outside.open(vec![home.0.join("other/b.txt")]);
    w.until("it is open too", |w| w.tabs.len() == 2 && w.active_path().is_some_and(|p| p.ends_with("b.txt")));
    w.w().outside.open(vec![home.0.join("other")]);
    w.until("the folder is another", |w| w.folder.as_ref().is_some_and(|f| f.ends_with("other")));
}
