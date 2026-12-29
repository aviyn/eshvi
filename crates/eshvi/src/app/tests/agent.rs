//! The agent panel, with a script for the agent: what it is told, it does.

use ui::agent_status::AgentState;
use ui::agent_strip::AgentButton;
use ui::focus::Focus;

use super::*;

const AGENT: &str = "#!/bin/sh\nprintf '\\033[2J\\033[H'\necho \"here: $(basename \"$PWD\")\"\nwhile IFS= read -r line; do\n  case \"$line\" in @*) echo \"told: $line\";; *) eval \"$line\";; esac\ndone\n";

/// A folder with that agent.
pub(super) fn home(files: &[(&str, &str)]) -> Home {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new(files);
    home.write("bin/claude", AGENT);
    let agent = home.0.join("bin/claude");
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = format!("[terminal]\nshell = \"/bin/sh\"\nshell_args = []\n[agent]\nenabled = true\ncommand = [{:?}]\nwidth = 40\n", agent.to_string_lossy());
    home.write(".config/eshvi/config.toml", &config);
    home
}

pub(super) const FILES: &[(&str, &str)] = &[("work/a.txt", "one\ntwo\nthree\n"), ("work/b c.txt", "b\n")];

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// What the agent that shows says.
pub(super) fn says(w: &Window) -> String {
    let panel = &w.agents.panel;
    let Some(view) = panel.tabs.current.and_then(|id| panel.views.get(&id)) else { return String::new() };
    let size = view.terminal().size();
    view.terminal().text_between((0, 0), (size.rows as usize - 1, size.cols as usize - 1))
}

fn agents(w: &Window) -> usize {
    w.agents.panel.tabs.tabs.len()
}

/// It fills the window, or it is a column.
fn fills(w: &Window) -> bool {
    w.agent_maximized()
}

impl Win {
    pub(super) fn agent(&mut self) {
        self.act(Act::Panel(Panel::Agent));
        self.until("the agent is there", |w| w.focus.in_agent() && says(w).contains("here: work"));
    }

    pub(super) fn tell(&mut self, text: &str) {
        self.typed(text);
        self.key(Key::Enter, Modifiers::NONE);
    }

    #[track_caller]
    fn strip(&mut self, button: AgentButton) {
        let at = self.w().agents.panel.buttons.iter().find(|(_, b)| *b == button).unwrap().0.center();
        self.click(at);
        self.settle();
    }

    fn drop_file(&mut self, path: PathBuf) {
        self.h.input_mut().dropped_files.push(std::sync::Arc::new(Dropped(path)));
        self.h.step();
    }

    /// Click what has this id in a popup.
    #[track_caller]
    fn click_id(&mut self, id: egui::Id) {
        let at = self.h.ctx.read_response(id).unwrap().rect.center();
        self.click(at);
        self.settle();
    }
}

#[test]
fn the_panel_is_off_until_it_is_turned_on() {
    let home = Home::new(FILES);
    let mut w = home.open(&["a.txt"]);
    w.command("Agent");
    assert!(w.message().contains("enabled = true below [agent]"), "{}", w.message());
    assert!(!w.w().agents.panel.shown && w.w().focus == Focus::Editor);
}

#[test]
fn an_agent_has_the_keys_and_stays_when_hidden() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    let before = w.w().room.width();
    w.command("Agent");
    w.until("the agent is there", |w| w.focus.in_agent() && says(w).contains("here: work"));
    assert!(w.w().room.width() < before - 100.0);
    w.tell("echo a$((1 + 1))b");
    w.until("it did that", |w| says(w).contains("a2b"));
    assert_eq!((w.text(0).as_str(), w.w().tabs[0].modified), ("one\ntwo\nthree", false));
    // To the text and back.
    w.key(Key::H, Modifiers::CTRL);
    w.until("the text has the keys", |w| w.focus == Focus::Editor);
    w.key(Key::L, Modifiers::CTRL);
    w.until("the agent has the keys", |w| w.focus.in_agent());
    // ⌘W hides it, and it runs on.
    w.cmd(Key::W, Modifiers::NONE);
    w.settle();
    assert_eq!((w.w().agents.panel.shown, w.w().focus, agents(w.w()), w.w().tabs.len()), (false, Focus::Editor, 1, 1));
    assert_eq!(w.w().room.width(), before);
    w.act(Act::Panel(Panel::Agent));
    assert!(says(w.w()).contains("a2b") && w.w().focus.in_agent());
    // Another one, and the first is ended by its tab.
    let first = w.w().agents.panel.tabs.current.unwrap();
    w.strip(AgentButton::New);
    w.until("there are two", |w| agents(w) == 2 && says(w).contains("here: work"));
    assert!(!says(w.w()).contains("a2b"));
    w.strip(AgentButton::Tab(first as i64));
    assert!(says(w.w()).contains("a2b"));
    w.strip(AgentButton::CloseTab(first as i64));
    assert!(agents(w.w()) == 1 && !says(w.w()).contains("a2b") && w.w().focus.in_agent());
    // The last one that ends takes the panel along.
    w.tell("exit 0");
    w.until("the panel is gone", |w| agents(w) == 0 && !w.agents.panel.shown);
    assert_eq!(w.w().focus, Focus::Editor);
}

#[test]
fn a_maximized_agent_gives_way_to_the_text() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    w.act(Act::Panel(Panel::Terminal));
    w.agent();
    let column = w.w().agents.panel.rect.unwrap();
    w.act(Act::Panel(Panel::MaximizeAgent));
    assert!(fills(w.w()) && w.w().agents.panel.rect.unwrap().width() > column.width() + 100.0);
    // What is under it doesn't get the mouse.
    let cursor = w.w().active().unwrap().cursors[0].pos;
    let at = w.w().agents.panel.rect.unwrap().center();
    w.click(at);
    w.settle();
    assert!(w.w().focus.in_agent() && w.w().active().unwrap().cursors[0].pos == cursor);
    w.act(Act::Panel(Panel::MaximizeAgent));
    assert!(!fills(w.w()));
    assert_eq!(w.w().agents.panel.rect.unwrap(), column);
    // ⌃h, and a file that opens.
    w.act(Act::Panel(Panel::MaximizeAgent));
    w.key(Key::H, Modifiers::CTRL);
    w.settle();
    assert!(!fills(w.w()) && w.w().focus == Focus::Editor);
    w.act(Act::Panel(Panel::MaximizeAgent));
    assert!(fills(w.w()));
    w.h.state_mut().as_mut().unwrap().open_file(home.0.join("work/b c.txt"), None);
    w.until("it is open", |w| w.tabs.len() == 2);
    w.settle();
    assert!(!fills(w.w()) && w.w().agents.panel.shown && w.w().focus == Focus::Editor);
}

#[test]
fn files_and_lines_are_named_to_the_agent() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt", "b c.txt"]);
    w.act(Act::Panel(Panel::SendToAgent(None)));
    assert!(w.message().contains(":Agent starts one"), "{}", w.message());
    w.agent();
    w.act(Act::Panel(Panel::SendToAgent(None)));
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it was told of the file", |w| says(w).contains("told: @\"b c.txt\""));
    w.key(Key::H, Modifiers::CTRL);
    w.until("the text has the keys", |w| w.focus == Focus::Editor);
    w.act(Act::Do(Do::PreviousTab));
    w.typed("Vj");
    w.until("two lines are selected", |w| w.mode() == Mode::VisualLine);
    w.settle();
    w.act(Act::Panel(Panel::SendToAgent(None)));
    assert!(w.w().focus.in_agent());
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it was told of the lines", |w| says(w).contains("told: @a.txt#L1-2"));
    w.key(Key::H, Modifiers::CTRL);
    w.until("the text has the keys", |w| w.focus == Focus::Editor);
    w.key(Key::Escape, Modifiers::NONE);
    w.command("3AgentSend");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it was told of the line", |w| says(w).contains("told: @a.txt#L3"));
}

#[test]
fn quitting_names_the_agent() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    w.agent();
    w.tell("printf waiting > \"$ESHVI_AGENT_STATUS\"");
    let state = |w: &Window| w.agents.panel.busy().first().map(|(_, s)| *s);
    w.until("it waits", |w| state(w) == Some(AgentState::Waiting));
    w.act(Act::Quit);
    let Some(dialogs::Question::Quit { ends: text, .. }) = w.w().questions.front() else { panic!("nothing was asked") };
    assert!(text.contains("Claude"), "{text}");
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.w().questions.is_empty() && agents(w.w()) == 1);
    w.act(Act::Quit);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is over", |w| w.leaving);
}

#[test]
fn what_the_agents_changed_is_looked_at_and_put_back() {
    let home = home(FILES);
    home.git(&["init", "-q", "-b", "main"]);
    home.git(&["add", "."]);
    home.git(&["commit", "-qm", "first"]);
    let mut w = home.open(&["a.txt"]);
    w.agent();
    w.until("the folder is followed", |w| w.agents.changes.following());
    w.tell("printf 'one\\n2\\nthree\\n' > a.txt; echo more >> 'b c.txt'; echo new > new.txt");
    let changed = |w: &Window, n: usize| w.agents.changes.totals().0 > 0 && w.agents.changes.sections(None).iter().map(|s| s.files.len()).sum::<usize>() == n;
    w.until("three files changed", |w| changed(w, 3));
    // The open file is what is on disk.
    w.until("the text is the new one", |w| w.editor.grids.keys().any(|g| w.editor.grid_text(*g).iter().any(|r| r.trim_end().ends_with(" 2"))));
    w.h.step();
    w.strip(AgentButton::Changes);
    assert!(w.w().agents.changes.popup);
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    assert!(!w.w().agents.changes.popup && w.w().agents.panel.shown);
    w.strip(AgentButton::Changes);
    w.click_id(egui::Id::unique("eshvi-changes-review-all"));
    let read = |w: &Window, n: usize| w.diff.as_ref().is_some_and(|d| d.view.sections.len() == n && d.view.sections.iter().all(|s| s.loaded.is_some()));
    w.until("they are shown", |w| read(w, 3));
    assert!(!w.w().agents.changes.popup);

    // One is put back, by the second click on Reject.
    w.strip(AgentButton::Changes);
    let top = w.w().agents.changes.sections(None)[0].top.clone();
    let ctx = w.h.ctx.clone();
    let window = w.h.state_mut().as_mut().unwrap();
    window.revert_in(&top, "a.txt", 1, (&["2".to_owned()], &["two".to_owned()]));
    assert_eq!(home.read("work/a.txt"), "one\ntwo\nthree\n");
    w.until("two are left", |w| changed(w, 2));
    // It changed meanwhile: nothing is written.
    home.write("work/b c.txt", "else\n");
    let window = w.h.state_mut().as_mut().unwrap();
    window.revert_in(&top, "b c.txt", 1, (&["more".to_owned()], &[]));
    assert_eq!(home.read("work/b c.txt"), "else\n");
    ctx.request_repaint();
    w.settle();
    assert!(w.message().contains("it changed meanwhile"), "{}", w.message());
    // (The text isn't drawn below the view.)
    w.act(Act::Close);
    assert!(w.w().diff.is_none() && w.w().tabs.len() == 1);
    w.until("the text is the old one", |w| w.editor.grids.keys().any(|g| w.editor.grid_text(*g).iter().any(|r| r.trim_end().ends_with(" two"))));
    // The rest is accepted: nothing is left to look at.
    if !w.w().agents.changes.popup {
        w.strip(AgentButton::Changes);
    }
    w.click_id(egui::Id::unique("eshvi-changes-accept-all"));
    w.until("nothing is left", |w| w.agents.changes.is_empty());
    assert_eq!((home.read("work/new.txt"), home.read("work/b c.txt")), ("new\n".into(), "else\n".into()));
}

#[test]
fn a_file_dropped_on_an_agent_is_typed_there() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    w.agent();
    let at = w.w().agents.panel.rect.unwrap().center();
    w.to(at);
    w.drop_file(home.0.join("work/b c.txt"));
    w.until("its name is typed", |w| says(w).contains("work/b c.txt") || says(w).contains("work/b\\ c.txt"));
    assert!(w.w().focus.in_agent() && w.w().tabs.len() == 1);
    // On the text it opens.
    let text = w.placed()[0].text.center();
    w.to(text);
    w.drop_file(home.0.join("work/b c.txt"));
    w.until("it is open", |w| w.tabs.len() == 2 && w.focus == Focus::Editor);
}

#[test]
fn a_picture_of_the_agent_panel() {
    let home = home(FILES);
    home.git(&["init", "-q", "-b", "main"]);
    home.git(&["add", "."]);
    home.git(&["commit", "-qm", "first"]);
    let mut w = home.open(&["a.txt"]);
    w.agent();
    w.until("the folder is followed", |w| w.agents.changes.following());
    // (With nothing to scroll back to there is no scroll bar, which would fade.)
    w.tell("printf '\\033[2J\\033[3J\\033[H'; printf idle > \"$ESHVI_AGENT_STATUS\"; echo four >> a.txt; echo Done. One file changed.");
    w.until("it says so", |w| says(w).starts_with("Done."));
    w.until("it is idle", |w| w.agents.panel.busy().iter().all(|(_, s)| *s == AgentState::Idle));
    w.until("the change is counted", |w| w.agents.changes.totals() == (1, 0));
    w.until("the text has it", |w| w.editor.grids.keys().any(|g| w.editor.grid_text(*g).iter().any(|r| r.trim_end().ends_with("four"))));
    w.until("git was asked", |w| w.scm.view.repo().is_some_and(|r| r.changes.len() == 1));
    w.settle();
    w.h.snapshot("agent");
}
