//! The bottom panel, with real shells and the fake server.

use ed_proto::Pos;
use ui::bottom_panel::View;
use ui::focus::Focus;

use super::servers::{home as with_server, open as open_with_server, quiet};
use super::*;

/// A plain shell, whatever this machine's is.
const SHELL: &str = "[terminal]\nshell = \"/bin/sh\"\nshell_args = []\n";

fn home(config: &str) -> Home {
    let home = Home::new(&[("work/a.txt", "one\ntwo\nthree\n"), ("work/b.txt", "b\n"), (".config/eshvi/config.toml", config)]);
    std::fs::create_dir_all(home.0.join("work/sub")).unwrap();
    home
}

fn ctrl(more: Modifiers) -> Modifiers {
    Modifiers { ctrl: true, ..more }
}

/// What the terminal that shows says.
fn says(w: &Window) -> String {
    let panel = &w.bottom.panel;
    let id = match panel.view {
        View::Git => panel.git,
        View::Build => panel.build,
        _ => panel.tabs.current,
    };
    let Some(view) = id.and_then(|id| panel.views.get(&id)) else { return String::new() };
    let size = view.terminal().size();
    view.terminal().text_between((0, 0), (size.rows as usize - 1, size.cols as usize - 1))
}

impl Win {
    fn line(&mut self, text: &str) {
        self.typed(text);
        self.key(Key::Enter, Modifiers::NONE);
    }

    fn panel_view(&self) -> Option<View> {
        let panel = &self.w().bottom.panel;
        panel.shown.then_some(panel.view)
    }

    fn click_on(&mut self, on: impl Fn(&ui::bottom_panel::StripHits) -> Option<Rect>) {
        let at = on(&self.w().bottom.panel.hits).unwrap().center();
        self.click(at);
        self.settle();
    }
}

#[test]
fn a_terminal_has_the_keys_until_it_ends() {
    let home = home(SHELL);
    let mut w = home.open(&["a.txt"]);
    w.key(Key::Backtick, ctrl(Modifiers::NONE));
    assert!(w.w().focus.in_terminal() && w.panel_view() == Some(View::Terminals));
    w.line("echo a$((1 + 1))b; pwd");
    w.until("it did that", |w| says(w).contains("a2b") && says(w).contains("/work"));
    assert!(!w.w().tabs[0].modified && w.text(0) == "one\ntwo\nthree", "{}", w.text(0));
    // The same key: the panel goes, and what is typed is the text's.
    w.key(Key::Backtick, ctrl(Modifiers::NONE));
    assert_eq!((w.panel_view(), w.w().focus), (None, Focus::Editor));
    w.typed("x");
    w.until("the text has it", |w| w.tabs[0].modified);
    // It is still there. Another one is beside it in the strip.
    w.line(":Terminal");
    w.until("it shows again", |w| w.focus.in_terminal());
    assert!(says(w.w()).contains("a2b"));
    w.key(Key::Backtick, ctrl(Modifiers::SHIFT));
    assert_eq!(w.w().bottom.panel.tabs.tabs.len(), 2);
    w.act(Act::PreviousTerminal);
    assert!(says(w.w()).contains("a2b"));
    // ⌘W is for the terminal then, not for the file.
    w.cmd(Key::W, Modifiers::NONE);
    w.settle();
    assert_eq!((w.w().bottom.panel.tabs.tabs.len(), w.w().tabs.len()), (1, 1));
    assert!(w.w().focus.in_terminal());
    // A shell that ends takes its tab along, and the last one the panel.
    w.line("exit");
    w.until("the panel is gone", |w| !w.bottom.panel.shown);
    assert_eq!(w.w().focus, Focus::Editor);
}

#[test]
fn the_keyboard_goes_to_what_is_beside() {
    let home = home(SHELL);
    let mut w = home.open(&["a.txt"]);
    w.act(Act::Do(Do::SplitDown));
    w.act(Act::Panel(Panel::Terminal));
    w.act(Act::Panel(Panel::Terminal));
    w.line(":Panel");
    w.until("the panel shows", |w| w.focus.in_terminal());
    let mut go = |key, what: &str, is: &dyn Fn(&Window) -> bool| {
        w.key(key, ctrl(Modifiers::NONE));
        w.until(what, is);
    };
    let split = |w: &Window, n: usize| w.focus == Focus::Editor && w.frame.as_ref().unwrap().active == w.splits.placed[n].view;
    // (The lower split is the one above the panel.)
    go(Key::K, "the split above", &|w| split(w, 1));
    go(Key::K, "the first split", &|w| split(w, 0));
    go(Key::H, "the side bar", &|w| w.focus == Focus::Side);
    go(Key::L, "the text", &|w| split(w, 0));
    go(Key::J, "the lower split", &|w| split(w, 1));
    go(Key::J, "the terminal", &|w| w.focus.in_terminal());
    go(Key::H, "the side bar from it", &|w| w.focus == Focus::Side);
}

#[test]
fn the_panel_is_as_high_as_it_is_dragged() {
    let home = home(SHELL);
    let mut w = home.open(&["a.txt"]);
    w.act(Act::Panel(Panel::Terminal));
    let height = |w: &Win| w.w().bottom.panel.rect.unwrap().height();
    let (before, top) = (height(&w), w.w().bottom.panel.rect.unwrap().center_top());
    w.drag(top + Vec2::new(0.0, 1.0), top + Vec2::new(0.0, 41.0));
    w.h.step();
    assert_eq!(height(&w), before - 40.0);
    // By the status bar too.
    let top = w.w().bottom.panel.rect.unwrap().center_top();
    w.drag(top - Vec2::new(0.0, 12.0), top - Vec2::new(0.0, 32.0));
    w.h.step();
    assert_eq!(height(&w), before - 20.0);
    assert!(w.w().focus.in_terminal());
    // The buttons of its strip.
    w.click_on(|h| h.split);
    let tabs = &w.w().bottom.panel.tabs;
    assert!(tabs.tabs.len() == 2 && tabs.split.is_some() && w.w().focus == Focus::Terminal(tabs.split.unwrap()));
    w.click_on(|h| h.git);
    assert!(says(w.w()).contains("What git says to Source Control"), "{:?} {}", w.panel_view(), says(w.w()));
    w.click_on(|h| h.git);
    assert_eq!(w.panel_view(), Some(View::Terminals));
    w.click_on(|h| h.close);
    assert_eq!((w.panel_view(), w.w().focus), (None, Focus::Editor));
}

/// egui would go to the next button with it.
#[test]
fn tab_is_for_the_terminals_program() {
    let home = home(SHELL);
    let mut w = home.open(&["a.txt"]);
    w.key(Key::Backtick, ctrl(Modifiers::NONE));
    w.line("cat -vet");
    w.typed("a");
    w.key(Key::Tab, Modifiers::NONE);
    w.typed("b");
    w.key(Key::Tab, Modifiers::SHIFT);
    w.typed("c");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it got them", |w| says(w).contains("a^Ib^[[Zc$"));
}

#[test]
fn a_file_named_in_a_terminal_opens_there() {
    let home = home(SHELL);
    let mut w = home.open(&["b.txt"]);
    w.act(Act::Panel(Panel::Terminal));
    w.line("clear; echo a.txt:3:2");
    w.until("it is named", |w| says(w).starts_with("a.txt:3:2"));
    let view = w.w().focused_terminal().unwrap();
    let at = view.rect().min + Vec2::splat(4.0) + view.cell_size() * Vec2::new(3.5, 0.5);
    let cmd = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
    w.to(at);
    for pressed in [true, false] {
        w.event(Ev::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: cmd });
        w.h.step();
    }
    w.until("it is open there", |w| w.active_path().is_some_and(|p| p.ends_with("a.txt")) && w.active().unwrap().cursors[0].pos == Pos::new(2, 1));
    assert_eq!(w.w().focus, Focus::Editor);
}

#[test]
fn quitting_asks_when_something_runs() {
    let home = home(&format!("{SHELL}confirm_quit = true\n"));
    let mut w = home.open(&["a.txt"]);
    w.act(Act::Panel(Panel::Terminal));
    w.line("cat");
    let busy = |w: &Window| w.focused_terminal().is_some_and(|v| v.foreground_process().as_deref() == Some("cat"));
    w.until("it runs", busy);
    w.act(Act::Quit);
    assert!(matches!(w.w().questions.front(), Some(dialogs::Question::Quit { ends: text, .. }) if text == "1 terminal is running `cat`."));
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.w().questions.is_empty() && busy(w.w()));
    w.act(Act::Quit);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is over", |w| w.leaving);
}

#[test]
fn a_question_is_as_high_as_its_own_text() {
    let home = home(SHELL);
    let mut w = home.open(&["a.txt"]);
    let mut high = |lines: usize| {
        w.h.state_mut().as_mut().unwrap().ask(dialogs::Question::Quit { ends: vec!["cat"; lines].join("\n"), all: true });
        w.settle();
        let high = w.h.ctx.memory(|m| m.top_modal_layer().and_then(|layer| m.area_rect(layer.id))).expect("it shows").height();
        w.key(Key::Escape, Modifiers::NONE);
        w.settle();
        high
    };
    let low = high(1);
    assert!(high(9) > low + 50.0);
    // (Not the one that was just seen, which has its place already.)
    assert!(high(2) < low + 50.0);
}

#[test]
fn problems_are_listed_and_gone_to() {
    let home = with_server("def one\nis wrong here\nis odd\nfine\n");
    let mut w = open_with_server(&home);
    w.until("they are counted", |w| w.decos.totals() == Problems { errors: 1, warnings: 1 });
    w.cmd(Key::M, CMD_SHIFT);
    w.until("they are listed", |w| w.focus == Focus::Problems && w.bottom.panel.problems.model.items().len() == 2);
    w.settle();
    // (The file, then its problems.)
    w.key(Key::J, Modifiers::NONE);
    w.key(Key::J, Modifiers::NONE);
    w.key(Key::J, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is gone to", |w| w.focus == Focus::Editor && w.active().unwrap().cursors[0].pos == Pos::new(2, 3));
    // A mended one goes from the list.
    w.typed("ccfine");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is one less", |w| w.bottom.panel.problems.model.items().len() == 1);
    // Typing in the filter is no key of the list, nor of the text.
    w.cmd(Key::M, CMD_SHIFT);
    w.cmd(Key::F, Modifiers::NONE);
    w.settle();
    w.typed("nosuch");
    w.settle();
    assert_eq!(w.w().bottom.panel.problems.model.filter, "nosuch");
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    assert_eq!((w.w().bottom.panel.problems.model.filter.as_str(), w.w().focus), ("", Focus::Problems));
    w.cmd(Key::M, CMD_SHIFT);
    assert_eq!((w.panel_view(), w.w().focus), (None, Focus::Editor));
}

#[test]
fn a_picture_of_a_terminal() {
    let shell = "[terminal]\nshell = \"/bin/sh\"\nshell_args = [\"-c\", \"printf 'plain \\\\033[31mred \\\\033[32mgreen \\\\033[1;34mblue\\\\033[0m\\\\n\\\\033[7m turned \\\\033[0m\\\\n'; exec cat\"]\n";
    let home = home(shell);
    let mut w = home.open(&["a.txt"]);
    w.act(Act::Panel(Panel::Terminal));
    w.until("it is all there", |w| says(w).contains("turned") && w.bottom.panel.tabs.tabs[0].title() == "Terminal 1");
    quiet(&mut w);
    w.h.snapshot("terminal");
}

#[test]
fn a_picture_of_problems() {
    let home = with_server("def one\nis wrong here\nis odd\nfine\n");
    let mut w = open_with_server(&home);
    w.act(Act::Panel(Panel::Problems));
    w.until("they are listed", |w| w.bottom.panel.problems.model.items().len() == 2);
    quiet(&mut w);
    w.h.snapshot("problems");
}

/// The list of places found: its texts, and the one that is selected.
fn found(w: &Window) -> Vec<String> {
    let file = |p: &std::path::Path| p.file_name().unwrap().to_string_lossy().into_owned();
    w.bottom.panel.found.model.items().iter().map(|i| format!("{}:{} {}", file(&i.file), i.lnum, i.message)).collect()
}

fn at(w: &Window) -> (String, Pos) {
    let name = w.active_path().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).unwrap_or_default();
    (name, w.active().unwrap().cursors[0].pos)
}

#[test]
fn what_a_search_found_is_gone_through() {
    let home = Home::new(&[("work/a.txt", "one\nword two\n  word three\n"), ("work/b.txt", "b\nthe word\n"), ("work/c.txt", "none\n")]);
    let mut w = home.open(&["c.txt"]);
    w.cmd(Key::F, Modifiers::SHIFT);
    w.until("the picker is open", |w| w.picker.is_open());
    w.settle();
    w.typed("word");
    // All of them become the list, once they are found, and the first is gone to.
    w.key(Key::Q, ctrl(Modifiers::NONE));
    w.until("the first shows", |w| at(w) == ("a.txt".into(), Pos::new(1, 0)));
    assert_eq!(found(w.w()), ["a.txt:2 word two", "a.txt:3 word three", "b.txt:2 the word"]);
    assert_eq!((w.w().bottom.panel.found_title.as_deref(), w.panel_view(), w.w().focus), (Some("Grep: word"), Some(View::Found), Focus::Editor));
    w.typed("]q");
    w.until("the second", |w| at(w) == ("a.txt".into(), Pos::new(2, 2)));
    w.act(Act::Do(Do::NextFound));
    w.until("the third", |w| at(w) == ("b.txt".into(), Pos::new(1, 4)));
    // The list itself. It is at the third.
    w.line(":copen");
    w.until("the list shows", |w| w.focus == Focus::Problems && w.bottom.panel.view == View::Found && w.bottom.panel.shown);
    w.settle();
    w.key(Key::K, Modifiers::NONE);
    w.key(Key::K, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the one that was chosen", |w| at(w) == ("a.txt".into(), Pos::new(2, 2)) && w.focus == Focus::Editor);
    w.typed("[q");
    w.until("the one before that", |w| at(w) == ("a.txt".into(), Pos::new(1, 0)));
    quiet(&mut w);
    w.h.snapshot("found");
    w.line(":cclose");
    w.until("it is gone", |w| !w.bottom.panel.shown);
}

#[test]
fn all_that_a_build_says_can_be_read() {
    let make = "all:\n\t@echo linking a.txt:3\n\t@printf 'ld: symbol not found: _main'; exit 3\n";
    let home = Home::new(&[("work/a.txt", "one\ntwo\nthree\n"), ("work/Makefile", make), (".config/eshvi/config.toml", SHELL)]);
    let mut w = home.open(&["a.txt"]);
    assert_eq!(w.w().bottom.panel.build, None);
    // (It has no place to go to: what it says comes up, and the keyboard stays.)
    w.line(":make -s");
    w.until("it has ended", |w| says(w).contains("exit 2"));
    w.settle();
    assert_eq!((w.panel_view(), w.w().focus), (Some(View::Build), Focus::Editor));
    let said = says(w.w());
    let lines: Vec<&str> = said.lines().map(str::trim_end).collect();
    assert!(lines[0].ends_with("] make -s") && lines[1] == "linking a.txt:3" && lines[2].starts_with("ld: symbol not found: _main"), "{said}");
    assert!(w.message().contains("make -s failed (:BuildOutput shows what it said)"), "{}", w.message());
    let id = w.w().bottom.panel.build.unwrap();
    assert_eq!(w.w().bottom.panel.views[&id].link_dir().unwrap(), home.0.join("work"));
    // Its button goes to the terminals and back, and `:BuildOutput` hides it.
    w.click_on(|h| h.build);
    w.until("a terminal", |w| w.focus.in_terminal() && w.bottom.panel.view == View::Terminals);
    w.click_on(|h| h.build);
    assert_eq!((w.panel_view(), w.w().focus), (Some(View::Build), Focus::Terminal(id)));
    w.act(Act::Panel(Panel::BuildOutput(Pane::Toggle)));
    assert_eq!((w.panel_view(), w.w().focus), (None, Focus::Editor));
    // The next one is below it.
    w.line(":make -s again=1");
    w.until("it is there again", |w| w.bottom.panel.shown && says(w).matches("exit 2").count() == 2);
}

#[test]
fn what_a_build_says_is_listed_beside_the_text() {
    let make = "all:\n\t@echo 'a.txt:2:3: error: this is wrong'\n\t@echo 'b.txt:1:1: warning: this is odd'\n\t@false\n";
    let home = Home::new(&[("work/a.txt", "one\ntwo\n"), ("work/b.txt", "b\n"), ("work/Makefile", make), (".config/eshvi/config.toml", SHELL)]);
    let mut w = home.open(&["b.txt"]);
    w.line(":make");
    w.until("it is listed", |w| found(w).len() == 2 && w.bottom.panel.shown);
    // (The keyboard is still the text's.)
    assert_eq!((w.panel_view(), w.w().focus, at(w.w()).0.as_str()), (Some(View::Found), Focus::Editor, "b.txt"));
    assert_eq!(w.w().bottom.panel.found.model.counts(), [1, 1, 0]);
    w.key(Key::F4, Modifiers::NONE);
    w.until("the error", |w| at(w) == ("a.txt".into(), Pos::new(1, 2)));
    // In a terminal nothing takes the place of that.
    w.line(":Terminal");
    w.until("the terminal", |w| w.focus.in_terminal());
    w.w().send(ed_proto::Command::Do(Do::NextFound));
    w.w().send(ed_proto::Command::Keys(":make<CR>".into()));
    w.until("it was made again", |w| w.bottom.panel.found.model.items().len() == 2);
    w.settle();
    assert!(w.w().focus.in_terminal() && w.panel_view() == Some(View::Terminals));
    w.click_on(|h| h.found);
    assert_eq!((w.panel_view(), w.w().focus), (Some(View::Found), Focus::Problems));
}
