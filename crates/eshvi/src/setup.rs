//! What goes on beside the window: languages are installed. That can take a while, so it is done
//! on threads, and the window hears of it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, PoisonError};

use ed_syntax::{Added, Indent, Languages, Place, Source, State};

use crate::settings::Settings;

#[derive(Debug, PartialEq)]
pub enum News {
    /// Files can be in other languages now, or have other colors.
    Languages,
    /// Something is wrong, and what.
    Wrong(String),
    /// Something to say.
    Note(String),
}

enum Heard {
    News(News),
    /// A language somebody asked for by a command (`asked`), or that the settings list.
    Language { name: String, state: State, asked: bool },
    /// The settings' languages are known. They want these grammars, and with `others` also those of
    /// the files that are opened.
    Known { grammars: Vec<String>, others: bool },
}

pub struct Setup {
    /// Where paths in the settings start.
    folder: PathBuf,
    home: PathBuf,
    languages: Arc<Languages>,
    say: mpsc::Sender<Heard>,
    heard: mpsc::Receiver<Heard>,
    changed: Arc<dyn Fn() + Send + Sync>,
    /// The languages under way and how far each is, in the order first heard of.
    busy: Vec<(String, State)>,
    /// Whether opened files get their grammars; not before the settings' are known.
    others: bool,
    /// The languages that were asked for already.
    wanted: HashSet<String>,
    /// How many settings there were so far, and which of them the languages are by. (Two saves in
    /// a row are on two threads, and the second can be faster.)
    settings: (u64, Arc<Mutex<u64>>),
    /// Threads that are still at it.
    #[cfg(test)]
    working: Arc<()>,
}

impl Setup {
    /// `folder` is that of the settings, and `home` is what `~` is; `changed` is called when there is news.
    pub fn new(folder: PathBuf, home: PathBuf, languages: Arc<Languages>, changed: impl Fn() + Send + Sync + 'static) -> Self {
        let (say, heard) = mpsc::channel();
        Self {
            folder,
            home,
            languages,
            say,
            heard,
            changed: Arc::new(changed),
            busy: Vec::new(),
            others: false,
            wanted: HashSet::new(),
            settings: Default::default(),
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
            guard::job("making languages ready", || work(&languages, &|heard| {
                // (Nobody listens any more: the window is closing.)
                let _ = say.send(heard);
                changed();
            }));
            #[cfg(test)]
            drop(working);
        });
    }

    /// Make the languages ready that the settings list or add.
    pub fn use_settings(&mut self, settings: &Settings) {
        let new = settings.languages.iter().map(|l| added(l.clone(), &self.folder, &self.home)).collect::<Vec<_>>();
        let mut names = settings.grammars.clone();
        names.extend(new.iter().filter(|l| l.grammar.is_some()).map(|l| l.name.clone()));
        let others = settings.auto_install;
        self.settings.0 += 1;
        let (this, used) = self.settings.clone();
        self.work(move |languages, say| {
            {
                let mut used = used.lock().unwrap_or_else(PoisonError::into_inner);
                if *used > this {
                    return;
                }
                *used = this;
                languages.add(new);
                say(Heard::Known { grammars: names.iter().filter_map(|n| languages.name(n)).collect(), others });
            }
            say(Heard::News(News::Languages));
            languages.want(&names, false, &|name, state| say(Heard::Language { name: name.to_owned(), state, asked: false }));
        });
    }

    /// Files in these languages are open: install the grammars that are to be had for them, each
    /// once.
    pub fn opened<'a>(&mut self, open: impl Iterator<Item = &'a str>) {
        if !self.others {
            return;
        }
        let languages = self.languages.clone();
        let new: Vec<String> = open.filter(|l| !self.wanted.contains(*l) && languages.installable().any(|i| i == *l)).map(str::to_owned).collect();
        for name in new {
            if self.wanted.insert(name.clone()) {
                self.want(name);
            }
        }
    }

    fn want(&self, name: String) {
        self.work(move |languages, say| {
            languages.want(&[name], false, &|name, state| say(Heard::Language { name: name.to_owned(), state, asked: false }));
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
                        say(Heard::News(News::Languages));
                        say(Heard::News(match languages.uninstall(&name) {
                            Ok(()) => News::Note(format!("{name} is uninstalled")),
                            Err(why) => News::Wrong(why),
                        }));
                    }
                }
            }
        });
    }

    /// The user's own queries for a language were changed.
    pub fn queries_changed(&self, name: &str) {
        let name = name.to_owned();
        self.work(move |languages, say| {
            languages.forget(&name);
            // (One that isn't installed has no use for them yet.)
            if languages.name(&name).is_some() {
                languages.want(&[name], false, &|name, state| say(Heard::Language { name: name.to_owned(), state, asked: false }));
            }
        });
    }

    /// The news since the last time.
    pub fn hear(&mut self) -> Vec<News> {
        let mut news = Vec::new();
        while let Ok(heard) = self.heard.try_recv() {
            match heard {
                Heard::News(n) => news.push(n),
                Heard::Known { grammars, others } => {
                    self.wanted.extend(grammars);
                    self.others = others;
                }
                Heard::Language { name, state, asked } => {
                    let at = self.busy.iter().position(|(n, _)| *n == name);
                    match state {
                        State::Downloading | State::Compiling => match at {
                            Some(i) => self.busy[i].1 = state,
                            None => self.busy.push((name, state)),
                        },
                        State::OwnQuery { why } => news.push(News::Wrong(format!("Your own query for {name} isn't used: {why}"))),
                        State::Ready | State::Failed { .. } => {
                            if state == State::Ready {
                                news.push(News::Languages);
                            }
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
        // (Many are ready at once at the start.)
        let last = news.iter().rposition(|n| *n == News::Languages);
        let mut at = 0..;
        news.retain(|n| at.next() == last || *n != News::Languages);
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

/// What the settings say of a language, with its folder found: from the home folder, or theirs.
fn added(language: ed_lua::Language, folder: &Path, home: &Path) -> Added {
    let ed_lua::Language { name, extensions, comment, indent, aliases, grammar } = language;
    let place = |place| match place {
        ed_lua::Place::Git { url, revision } => Place::Git { url, revision },
        ed_lua::Place::Path(path) => Place::Folder(match path.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => home.join(rest.trim_start_matches('/')),
            _ => folder.join(path),
        }),
    };
    let indent = indent.map(|i| match i {
        ed_lua::Indent::Spaces(n) => Indent::Spaces(n),
        ed_lua::Indent::Tab => Indent::Tab,
    });
    Added { name, extensions, comment, indent, aliases, grammar: grammar.map(|g| Source { place: place(g.place), dir: g.dir }) }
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
            Setup::new(self.0.clone(), self.0.clone(), Arc::new(Languages::new(self.0.join("grammars"), self.0.join("languages"))), || {})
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
    fn listed_grammars_are_installed() {
        let dir = Folder::new("listed");
        let mut setup = dir.setup();
        setup.use_settings(&Settings { grammars: vec!["rust".into(), "klingon".into()], ..Settings::default() });
        assert_eq!(all(&mut setup), [News::Languages, News::Wrong("klingon has no colors: Eshvi has no grammar of this name".into())]);
        assert!(!dir.0.join("grammars").exists(), "nothing was installed");
    }

    #[test]
    fn the_last_settings_count() {
        let dir = Folder::new("last");
        let mut setup = dir.setup();
        let with = |name: &str| Settings { languages: vec![ed_lua::Language { name: name.into(), extensions: vec!["x".into()], ..Default::default() }], ..Settings::default() };
        // The threads of both start, and which of them goes first is anyone's guess.
        for _ in 0..50 {
            let used = setup.settings.1.clone();
            let wait = used.lock().unwrap();
            setup.use_settings(&with("one"));
            setup.use_settings(&with("two"));
            drop(wait);
            all(&mut setup);
            assert_eq!(setup.languages.name("x").as_deref(), Some("two"));
        }
    }

    #[test]
    fn an_opened_file_gets_its_grammar() {
        let dir = Folder::new("opened");
        // (There is nothing at that place, so it can't be installed.)
        let list = "[[language]]\nname = \"notes\"\ncrate = \"notes\"\nversion = \"1.0.0\"\nsha256 = \"0\"\n";
        let setup = || {
            let from = format!("file://{}", dir.0.join("from").display());
            let languages = Languages::with_list(dir.0.join("grammars"), dir.0.join("languages"), list, &from);
            Setup::new(dir.0.clone(), dir.0.clone(), Arc::new(languages), || {})
        };
        let tried = |setup: &mut Setup| {
            setup.opened(["rust", "notes", "notes", "mine"].into_iter());
            all(setup).into_iter().filter(|n| matches!(n, News::Wrong(why) if why.starts_with("notes has no colors: "))).count()
        };
        let mut only_listed = setup();
        only_listed.use_settings(&Settings::default());
        all(&mut only_listed);
        assert_eq!(tried(&mut only_listed), 0);
        let mut s = setup();
        assert_eq!(tried(&mut s), 0, "the settings may still say no");
        s.use_settings(&Settings { auto_install: true, ..Settings::default() });
        all(&mut s);
        assert_eq!((tried(&mut s), tried(&mut s)), (1, 0), "once");
    }

    #[test]
    fn a_command_is_answered() {
        let dir = Folder::new("asked");
        let mut setup = dir.setup();
        setup.languages(ed_proto::Languages::Install, vec!["rust".into()]);
        assert_eq!(all(&mut setup), [News::Languages, News::Note("rust is ready".into())]);
        setup.languages(ed_proto::Languages::Uninstall, vec!["rust".into(), "zig".into()]);
        assert_eq!(all(&mut setup), [News::Wrong("rust is part of Eshvi".into()), News::Languages, News::Wrong("zig isn't installed".into())]);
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
        assert_eq!(setup.hear(), [News::Languages, News::Note("cpp is ready".into())]);
        assert_eq!(setup.busy().as_deref(), Some("zig: compiling its grammar"));
        tell(&setup, "zig", State::Failed { why: "no compiler\nhere".into(), before: false });
        assert_eq!(setup.hear(), [News::Wrong("zig has no colors: no compiler here".into())]);
        // One that was there already, or whose failure was said at an earlier start.
        tell(&setup, "rust", State::Ready);
        tell(&setup, "zig", State::Failed { why: "no compiler".into(), before: true });
        assert_eq!((setup.hear(), setup.busy()), (vec![News::Languages], None));
    }
}
