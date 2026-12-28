//! Several windows of one app.

use super::*;

const FILES: &[(&str, &str)] = &[("work/a.txt", "a\n"), ("work/sub/b.txt", "b\n"), ("other/c.txt", "c\n"), ("more/d.txt", "d\n"), ("e.txt", "e\n")];

/// An app, without the event loop that opens what is asked for.
struct App<'a> {
    home: &'a Home,
    shared: Shared<Opening>,
}

impl<'a> App<'a> {
    fn new(home: &'a Home) -> Self {
        let shared = Shared::default();
        shared.set_spares(9);
        Self { home, shared }
    }

    fn window(&self, folder: Option<&str>, files: &[&str]) -> Win {
        let at = |p: &str| self.home.0.join(p);
        self.home.among(&self.shared, Opening { folder: folder.map(at), files: files.iter().map(|f| at(f)).collect(), ..Opening::default() })
    }

    /// The folders of the windows that were asked for.
    fn wanted(&self) -> Vec<PathBuf> {
        self.shared.take_wanted().into_iter().map(|o| o.folder.unwrap()).collect()
    }
}

impl Win {
    fn open_folder(&mut self, folder: PathBuf) {
        let ctx = self.h.ctx.clone();
        self.h.state_mut().as_mut().unwrap().open_folder(&ctx, folder);
        self.settle();
    }

    fn change(&mut self) {
        self.typed("x");
        self.until("it is changed", |w| w.tabs.iter().any(|t| t.modified));
        self.settle();
    }

    fn asks(&self) -> Option<&dialogs::Question> {
        self.w().questions.front()
    }
}

#[test]
fn a_folder_opens_where_it_is_or_in_a_window_of_its_own() {
    let home = Home::new(FILES);
    let at = |p: &str| home.0.join(p);
    let app = App::new(&home);
    let mut a = app.window(Some("work"), &[]);
    let mut b = app.window(Some("other"), &[]);
    // In another window, by whatever name.
    a.open_folder(at("work/../other"));
    assert_eq!((app.wanted(), a.w().folder.clone()), (vec![], Some(at("work"))));
    a.open_folder(at("more"));
    assert_eq!(app.wanted(), [at("more")]);
    // In this one, also if it was added; and then for the other window too.
    let ctx = a.h.ctx.clone();
    a.h.state_mut().as_mut().unwrap().add_folder(&ctx, &at("more"));
    a.h.state_mut().as_mut().unwrap().explorer.visible = false;
    a.settle();
    a.open_folder(at("more"));
    assert_eq!((a.w().explorer.visible, a.w().explorer.active()), (true, Some(at("more").as_path())));
    a.open_folder(at("work"));
    b.open_folder(at("more"));
    a.until("it shows it", |w| w.explorer.active() == Some(at("more").as_path()));
    assert_eq!(app.wanted(), Vec::<PathBuf>::new());
    b.open_folder(at("nowhere"));
    assert!(b.message().contains("Not a folder"), "{}", b.message());
    // One without a folder takes it.
    let mut c = app.window(None, &[]);
    assert_eq!(c.w().folder, None);
    c.open_folder(at("work/sub"));
    assert_eq!((app.wanted(), c.w().folder.clone()), (vec![], Some(at("work/sub"))));
    a.open_folder(at("work/sub"));
    assert_eq!(app.wanted(), Vec::<PathBuf>::new(), "it is known there");
    // A window for files isn't that of their folder.
    drop(b);
    let _files = app.window(Some("other"), &["other/c.txt"]);
    a.open_folder(at("other"));
    assert_eq!(app.wanted(), [at("other")]);
}

#[test]
fn files_from_the_finder_go_to_the_window_of_their_folder() {
    let home = Home::new(FILES);
    let app = App::new(&home);
    let mut a = app.window(Some("work"), &[]);
    let mut b = app.window(Some("other"), &[]);
    for file in ["work/sub/b.txt", "e.txt"] {
        assert!(app.shared.give(Task::OpenFile(home.0.join(file))));
    }
    let has = |name: &'static str| move |w: &Window| w.tabs.iter().any(|t| t.path.as_ref().is_some_and(|p| p.ends_with(name)));
    a.until("it is open", has("b.txt"));
    b.until("the front one has the other", has("e.txt"));
    a.settle();
    assert!(!has("e.txt")(a.w()) && !has("b.txt")(b.w()));
}

#[test]
fn quitting_asks_each_window_in_turn() {
    let home = Home::new(FILES);
    let app = App::new(&home);
    let mut a = app.window(Some("work"), &["work/a.txt"]);
    let mut b = app.window(Some("other"), &["other/c.txt"]);
    let mut c = app.window(Some("more"), &["more/d.txt"]);
    b.change();
    // The one with something to lose is first, and the others wait for its answer.
    a.act(Act::Quit);
    c.settle();
    b.until("it asks", |w| !w.questions.is_empty());
    assert!(matches!(b.asks(), Some(dialogs::Question::Unsaved { .. })) && !a.w().leaving && !c.w().leaving);
    b.key(Key::Escape, Modifiers::NONE);
    b.settle();
    a.settle();
    c.settle();
    assert!([&a, &b, &c].iter().all(|w| !w.w().leaving && w.asks().is_none()), "all stay");
    // Again, and it is saved.
    a.act(Act::Quit);
    b.until("it asks again", |w| !w.questions.is_empty());
    b.key(Key::Enter, Modifiers::NONE);
    b.until("it is through", |w| w.leaving);
    drop(b);
    assert_eq!(home.read("other/c.txt"), "\n");
    c.until("it is its turn", |w| w.leaving);
    a.settle();
    assert!(!a.w().leaving);
    drop(c);
    a.until("and the one that asked is the last", |w| w.leaving);
}

#[test]
fn closing_one_window_leaves_the_others() {
    let home = Home::new(FILES);
    let app = App::new(&home);
    let mut a = app.window(Some("work"), &["work/a.txt"]);
    let mut b = app.window(Some("other"), &["other/c.txt"]);
    a.act(Act::CloseWindow);
    a.until("it is through", |w| w.leaving);
    b.settle();
    assert!(!b.w().leaving);
    drop(a);
    // macOS's quit asks the one in front, if there is something to lose.
    b.settle();
    assert!(!app.shared.would_lose());
    b.change();
    assert!(app.shared.would_lose());
    app.shared.want_quit();
    b.until("it asks", |w| !w.questions.is_empty());
}

#[test]
fn settings_saved_in_one_window_are_for_all() {
    let home = Home::new(FILES);
    let app = App::new(&home);
    home.write(".config/eshvi/config.toml", "theme = \"night\"\n");
    let mut a = app.window(Some("work"), &[".config/eshvi/config.toml"]);
    let mut b = app.window(Some("other"), &[]);
    let before = b.w().theme.clone();
    a.command("%s/night/day/");
    a.command("w");
    a.until("it has the other theme", |w| w.config.theme == "day");
    b.until("and so does this one", |w| w.config.theme == "day");
    assert_ne!(*before, *b.w().theme);
}

#[test]
fn folders_that_were_open_can_be_chosen() {
    let home = Home::new(FILES);
    for folder in ["work", "other"] {
        let app = App::new(&home);
        let mut w = app.window(Some(folder), &[]);
        w.settle();
        w.act(Act::Quit);
        w.until("it is through", |w| w.leaving);
        // (Which was the last is told by the time.)
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let app = App::new(&home);
    let mut w = app.window(Some("more"), &[]);
    let names: Vec<String> = w.h.state_mut().as_mut().unwrap().recent_folders().into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["~/other", "~/work"]);
    w.command("PickFolders");
    w.until("the list is there", |w| w.picker.is_open());
    w.settle();
    w.typed("wor");
    w.settle();
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    assert_eq!(app.wanted(), [home.0.join("work")]);
}
