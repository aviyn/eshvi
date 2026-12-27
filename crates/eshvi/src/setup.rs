//! What a start does beside the window: `init.lua` is run, and the languages it lists are made
//! ready. That can take a while the first time, so it has a thread, and the page says how far
//! it is.

use std::path::PathBuf;
use std::sync::{mpsc, Arc};

use ed_syntax::{Languages, State};

use crate::page::Look;

enum News {
    Language(String, State),
    /// `init.lua` has an error.
    Wrong(String),
    /// Everything `init.lua` asked for was looked at.
    Done,
}

pub struct Setup {
    init: PathBuf,
    languages: Arc<Languages>,
    news: mpsc::Receiver<News>,
    /// The listed languages and how far each is, in the order first heard of.
    states: Vec<(String, State)>,
    wrong: Vec<String>,
    done: bool,
}

impl Setup {
    /// Start it. `changed` is called when there is news.
    pub fn start(init: PathBuf, languages: Arc<Languages>, again: bool, changed: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, news) = mpsc::channel();
        let (path, langs) = (init.clone(), languages.clone());
        std::thread::spawn(move || {
            // (Nobody listens any more: the window is closing.)
            let say = |n: News| {
                let _ = tx.send(n);
                changed();
            };
            let (asked, error) = ed_lua::init(&path);
            if let Some(error) = error {
                say(News::Wrong(error));
            }
            langs.want(&asked.grammars, again, &|name, state| say(News::Language(name.to_owned(), state)));
            say(News::Done);
        });
        Self { init, languages, news, states: Vec::new(), wrong: Vec::new(), done: false }
    }

    /// Take in the news; whether there was any.
    pub fn hear(&mut self) -> bool {
        let mut any = false;
        while let Ok(news) = self.news.try_recv() {
            any = true;
            match news {
                News::Language(name, State::OwnQuery { why }) => self.wrong.push(format!("{name}: {why}")),
                News::Language(name, state) => match self.states.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, s)) => *s = state,
                    None => self.states.push((name, state)),
                },
                News::Wrong(what) => self.wrong.push(what),
                News::Done => self.done = true,
            }
        }
        any
    }

    /// Whether there is something to try again, and nothing under way.
    pub fn can_retry(&self) -> bool {
        self.done && (!self.wrong.is_empty() || self.states.iter().any(|(_, s)| matches!(s, State::Failed { .. })))
    }

    pub fn retry(&mut self, changed: impl Fn() + Send + Sync + 'static) {
        *self = Self::start(self.init.clone(), self.languages.clone(), true, changed);
    }

    /// Everything `init.lua` asked for was looked at.
    #[cfg(test)]
    pub fn done(&self) -> bool {
        self.done
    }

    /// `init.lua` was run, and asks for nothing.
    pub fn asks_for_nothing(&self) -> bool {
        self.done && self.states.is_empty() && self.wrong.is_empty()
    }

    /// What the page says of it.
    pub fn lines(&self) -> Vec<(Look, String)> {
        let mut lines: Vec<(Look, String)> = self.wrong.iter().map(|w| (Look::Wrong, w.clone())).collect();
        let mut ready = Vec::new();
        for (name, state) in &self.states {
            match state {
                State::Downloading => lines.push((Look::Plain, format!("{name}: downloading its grammar"))),
                State::Compiling => lines.push((Look::Plain, format!("{name}: compiling its grammar"))),
                State::Failed { why, .. } => lines.push((Look::Wrong, format!("{name} has no colors: {}", why.replace('\n', " ")))),
                State::Ready | State::OwnQuery { .. } => ready.push(name.as_str()),
            }
        }
        if !ready.is_empty() {
            lines.push((Look::Plain, format!("Ready: {}", ready.join(", "))));
        }
        if self.can_retry() {
            lines.push((Look::Plain, String::new()));
            lines.push((Look::Faint, "R tries again.".into()));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setup that has heard all there is, with this `init.lua`.
    fn heard(name: &str, init: Option<&str>) -> Setup {
        let dir = std::env::temp_dir().join(format!("eshvi-setup-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(init) = init {
            std::fs::write(dir.join("init.lua"), init).unwrap();
        }
        let languages = Arc::new(Languages::new(dir.join("grammars"), dir.join("languages")));
        let (tx, rx) = mpsc::channel();
        let mut s = Setup::start(dir.join("init.lua"), languages, false, move || {
            let _ = tx.send(());
        });
        while !s.done {
            rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
            s.hear();
        }
        assert!(!dir.join("grammars").exists(), "nothing was installed");
        let _ = std::fs::remove_dir_all(dir);
        s
    }

    #[test]
    fn without_an_init_lua_nothing_is_asked_for() {
        for init in [None, Some("-- nothing yet")] {
            let s = heard("none", init);
            assert!(s.asks_for_nothing() && !s.can_retry() && s.lines().is_empty());
        }
    }

    #[test]
    fn the_page_says_what_is_ready_and_what_went_wrong() {
        let s = heard("some", Some("treesitter.install { 'rust', 'klingon', 'lua' }\nnonsense()"));
        assert_eq!(
            s.lines(),
            [
                (Look::Wrong, "init.lua:2: attempt to call a nil value (global 'nonsense')".into()),
                (Look::Wrong, "klingon has no colors: Eshvi has no grammar of this name".into()),
                (Look::Plain, "Ready: rust, lua".into()),
                (Look::Plain, "".into()),
                (Look::Faint, "R tries again.".into()),
            ]
        );
        assert!(!s.asks_for_nothing());
    }
}
