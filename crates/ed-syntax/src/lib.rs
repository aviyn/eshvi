//! Syntax highlighting: eshvi's only copy of tree-sitter and of every grammar. The engine and
//! the GUI share one `Languages`. It says what each stretch of text is (`keyword`,
//! `function.macro`); which color that gets is the GUI's.
//!
//! A few languages are compiled in. The others are installed when `init.lua` lists them
//! (`Languages::want`): downloaded, checked, compiled with the system's C compiler once, and
//! kept for every later start.

mod builtin;
mod grammar;
mod install;
mod list;
mod names;
mod spans;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use grammar::Grammar;
pub use install::State;
use list::Listed;

/// A stretch of text and what it is. A name has parts, from general to particular
/// (`function.macro`): who has no color for the whole uses the one for what is before the
/// last dot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub name: Arc<str>,
}

/// Every language the app can color.
pub struct Languages {
    /// Where compiled grammars are kept, each in a folder of its name.
    saved: PathBuf,
    /// The user's own queries: `<name>/highlights.scm` here is used instead of the grammar's.
    own: PathBuf,
    list: Vec<Listed>,
    /// Where the grammars' archives are.
    from: String,
    loaded: RwLock<HashMap<String, Arc<Grammar>>>,
}

impl Languages {
    pub fn new(saved: PathBuf, own: PathBuf) -> Self {
        Self::with_list(saved, own, list::LANGUAGES, "https://static.crates.io/crates")
    }

    /// With another list (`languages.toml`'s form), and archives from elsewhere: for tests.
    #[doc(hidden)]
    pub fn with_list(saved: PathBuf, own: PathBuf, list: &str, from: &str) -> Self {
        Self { saved, own, list: list::parse(list), from: from.to_owned(), loaded: RwLock::default() }
    }

    /// The names `want` knows, without the languages that are compiled in.
    pub fn installable(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|l| l.name.as_str())
    }

    /// The name of the language that a code fence or a file extension calls `lang`, whether or
    /// not it is installed.
    pub fn name(&self, lang: &str) -> Option<&str> {
        let lang = lang.to_ascii_lowercase();
        builtin::find(&lang).map(|b| b.name).or_else(|| self.list.iter().find(|l| l.is(&lang)).map(|l| l.name.as_str()))
    }

    /// The spans of `text`, in order and not overlapping, in the language that a code fence or
    /// a file extension calls `lang`; `None` when there's no such language here (or not yet).
    /// What is in no span is plain text.
    pub fn highlight(&self, text: &str, lang: &str) -> Option<Vec<Span>> {
        Some(spans::highlight(self, &*self.grammar(lang)?, text))
    }

    /// The grammar for a language by any of its names: a compiled-in one, or one that `want` has made ready.
    fn grammar(&self, lang: &str) -> Option<Arc<Grammar>> {
        let lang = lang.to_ascii_lowercase();
        let builtin = builtin::find(&lang);
        let name = match builtin {
            Some(b) => b.name,
            None => self.list.iter().find(|l| l.is(&lang))?.name.as_str(),
        };
        if let Some(g) = self.loaded.read().unwrap_or_else(PoisonError::into_inner).get(name) {
            return Some(g.clone());
        }
        let grammar = Arc::new(self.with_own_query(name, builtin?.grammar(), &|why| log::warn!("{why}")));
        self.keep(name, grammar.clone());
        Some(grammar)
    }

    fn keep(&self, name: &str, grammar: Arc<Grammar>) {
        self.loaded.write().unwrap_or_else(PoisonError::into_inner).insert(name.to_owned(), grammar);
    }

    /// `grammar` with the user's query for it, if there is one that works.
    fn with_own_query(&self, name: &str, mut grammar: Grammar, wrong: &dyn Fn(String)) -> Grammar {
        let path = self.own.join(name).join("highlights.scm");
        if let Ok(query) = std::fs::read_to_string(&path) {
            if let Err(e) = grammar.set_highlights(&query) {
                wrong(format!("{}: {e:#}", path.display()));
            }
        }
        grammar
    }
}
