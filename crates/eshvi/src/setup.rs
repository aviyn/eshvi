//! What goes on beside the window: `init.lua` is run, and languages are installed. That can
//! take a while, so it is done on threads, and the window hears of it.

use std::path::PathBuf;
use std::sync::{mpsc, Arc};

use ed_proto::Keymap;
use ed_syntax::{Languages, State};

#[derive(Debug, PartialEq)]
pub enum News {
    /// What `init.lua` sets.
    Init { set: Vec<String>, keymaps: Vec<Keymap> },
    /// Something is wrong, and what.
    Wrong(String),
    /// Something to say.
    Note(String),
}

enum Heard {
    News(News),
    /// A language somebody asked for by a command (`asked`), or that `init.lua` lists.
    Language { name: String, state: State, asked: bool },
}

pub struct Setup {
    init: PathBuf,
    languages: Arc<Languages>,
    say: mpsc::Sender<Heard>,
    heard: mpsc::Receiver<Heard>,
    changed: Arc<dyn Fn() + Send + Sync>,
    /// The languages under way and how far each is, in the order first heard of.
    busy: Vec<(String, State)>,
    /// Threads that are still at it.
    #[cfg(test)]
    working: Arc<()>,
}

impl Setup {
    /// `changed` is called when there is news.
    pub fn new(init: PathBuf, languages: Arc<Languages>, changed: impl Fn() + Send + Sync + 'static) -> Self {
        let (say, heard) = mpsc::channel();
        Self {
            init,
            languages,
            say,
            heard,
            changed: Arc::new(changed),
            busy: Vec::new(),
            #[cfg(test)]
            working: Arc::new(()),
        }
    }

    /// Do `work` on a thread; it says what it has to say with its second argument.
    fn work(&self, work: impl FnOnce(&Languages, &(dyn Fn(Heard) + Sync)) + Send + 'static) {
        let (say, changed, languages) = (self.say.clone(), self.changed.clone(), self.languages.clone());
        #[cfg(test)]
        let working = self.working.clone();
        std::thread::spawn(move || {
            work(&languages, &|heard| {
                // (Nobody listens any more: the window is closing.)
                let _ = say.send(heard);
                changed();
            });
            #[cfg(test)]
            drop(working);
        });
    }

    /// Run `init.lua`, and make the languages it lists ready.
    pub fn run(&self) {
        let path = self.init.clone();
        self.work(move |languages, say| {
            let (init, error) = ed_lua::init(&path);
            if let Some(error) = error {
                say(Heard::News(News::Wrong(error)));
            }
            let keymaps = init.keymaps.into_iter().map(|[modes, keys, to]| Keymap { modes, keys, to }).collect();
            say(Heard::News(News::Init { set: init.set, keymaps }));
            languages.want(&init.grammars, false, &|name, state| say(Heard::Language { name: name.to_owned(), state, asked: false }));
        });
    }

    /// `:TSInstall`, `:TSUpdate` and `:TSUninstall`.
    pub fn languages(&self, what: ed_proto::Languages, names: Vec<String>) {
        self.work(move |languages, say| {
            let report = |name: &str, state| say(Heard::Language { name: name.to_owned(), state, asked: true });
            match what {
                ed_proto::Languages::Install => languages.want(&names, true, &report),
                ed_proto::Languages::Update => languages.update(&names, &report),
                ed_proto::Languages::Uninstall => {
                    for name in names {
                        say(Heard::News(match languages.uninstall(&name) {
                            Ok(()) => News::Note(format!("{name} is uninstalled")),
                            Err(why) => News::Wrong(why),
                        }));
                    }
                }
            }
        });
    }

    /// The news since the last time.
    pub fn hear(&mut self) -> Vec<News> {
        let mut news = Vec::new();
        while let Ok(heard) = self.heard.try_recv() {
            match heard {
                Heard::News(n) => news.push(n),
                Heard::Language { name, state, asked } => {
                    let at = self.busy.iter().position(|(n, _)| *n == name);
                    match state {
                        State::Downloading | State::Compiling => match at {
                            Some(i) => self.busy[i].1 = state,
                            None => self.busy.push((name, state)),
                        },
                        State::OwnQuery { why } => news.push(News::Wrong(format!("Your own query for {name} isn't used: {why}"))),
                        State::Ready | State::Failed { .. } => {
                            let made = at.map(|i| self.busy.remove(i)).is_some();
                            match state {
                                State::Failed { before: true, .. } => {}
                                State::Failed { why, .. } => news.push(News::Wrong(format!("{name} has no colors: {}", why.trim().replace('\n', " ")))),
                                _ if asked || made => news.push(News::Note(format!("{name} is ready"))),
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        news
    }

    /// What is under way.
    pub fn busy(&self) -> Option<String> {
        let (name, state) = self.busy.first()?;
        let more = match self.busy.len() - 1 {
            0 => String::new(),
            n => format!(" (and {n} more)"),
        };
        let what = if *state == State::Downloading { "downloading" } else { "compiling" };
        Some(format!("{name}: {what} its grammar{more}"))
    }

    /// Nothing is under way any more, and all of it was heard.
    #[cfg(test)]
    pub fn is_done(&self) -> bool {
        Arc::strong_count(&self.working) == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("eshvi-setup-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn setup(&self) -> Setup {
            Setup::new(self.0.join("init.lua"), Arc::new(Languages::new(self.0.join("grammars"), self.0.join("languages"))), || {})
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn all(setup: &mut Setup) -> Vec<News> {
        while !setup.is_done() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        setup.hear()
    }

    #[test]
    fn what_init_lua_sets_and_what_is_wrong_with_it() {
        let dir = Folder::new("init");
        let mut setup = dir.setup();
        setup.run();
        assert_eq!(all(&mut setup), [News::Init { set: vec![], keymaps: vec![] }]);
        std::fs::write(dir.0.join("init.lua"), "set.shiftwidth = 2\nkeymap('n', 'Q', ':q')\ntreesitter.install { 'rust', 'klingon' }\nnonsense()").unwrap();
        setup.run();
        let keymaps = vec![Keymap { modes: "n".into(), keys: "Q".into(), to: ":q".into() }];
        assert_eq!(
            all(&mut setup),
            [
                News::Wrong("init.lua:4: attempt to call a nil value (global 'nonsense')".into()),
                News::Init { set: vec!["shiftwidth=2".into()], keymaps },
                News::Wrong("klingon has no colors: Eshvi has no grammar of this name".into()),
            ]
        );
        assert!(!dir.0.join("grammars").exists(), "nothing was installed");
    }

    #[test]
    fn a_command_is_answered() {
        let dir = Folder::new("asked");
        let mut setup = dir.setup();
        setup.languages(ed_proto::Languages::Install, vec!["rust".into()]);
        assert_eq!(all(&mut setup), [News::Note("rust is ready".into())]);
        setup.languages(ed_proto::Languages::Uninstall, vec!["rust".into(), "zig".into()]);
        assert_eq!(all(&mut setup), [News::Wrong("rust is part of Eshvi".into()), News::Wrong("zig isn't installed".into())]);
    }

    #[test]
    fn what_is_under_way_is_said_until_it_is_there() {
        let dir = Folder::new("busy");
        let mut setup = dir.setup();
        let tell = |s: &Setup, name: &str, state| s.say.send(Heard::Language { name: name.into(), state, asked: false }).unwrap();
        assert_eq!(setup.busy(), None);
        tell(&setup, "zig", State::Downloading);
        tell(&setup, "cpp", State::Compiling);
        assert_eq!(setup.hear(), []);
        assert_eq!(setup.busy().as_deref(), Some("zig: downloading its grammar (and 1 more)"));
        tell(&setup, "zig", State::Compiling);
        tell(&setup, "cpp", State::Ready);
        assert_eq!(setup.hear(), [News::Note("cpp is ready".into())]);
        assert_eq!(setup.busy().as_deref(), Some("zig: compiling its grammar"));
        tell(&setup, "zig", State::Failed { why: "no compiler\nhere".into(), before: false });
        assert_eq!(setup.hear(), [News::Wrong("zig has no colors: no compiler here".into())]);
        // One that was there already, or whose failure was said at an earlier start.
        tell(&setup, "rust", State::Ready);
        tell(&setup, "zig", State::Failed { why: "no compiler".into(), before: true });
        assert_eq!((setup.hear(), setup.busy()), (vec![], None));
    }
}
