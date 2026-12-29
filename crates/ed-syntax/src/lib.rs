//! Syntax highlighting: eshvi's only copy of tree-sitter and of every grammar. The engine and
//! the GUI share one `Languages`. It says what each stretch of text is (`keyword`,
//! `function.macro`); which color that gets is the GUI's.
//!
//! `highlight` reads a text once; `Live` keeps a file's tree while it is edited.
//!
//! A few languages are compiled in. The others are installed when the settings list them
//! (`Languages::want`): downloaded, checked, compiled with the system's C compiler once, and
//! kept for every later start. One that Eshvi doesn't know is added there too, with a grammar
//! from a git repository or a folder (`Languages::add`).

mod added;
mod builtin;
mod folds;
mod grammar;
mod install;
mod list;
mod live;
mod names;
mod spans;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard};

pub use added::{is_name, Added, Indent, Place, Source};
use builtin::Builtin;
use grammar::Grammar;
pub use grammar::crashed;
pub use install::State;
use list::Listed;
pub use live::Live;
pub use ropey::Rope;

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
    /// The user's own queries: `<name>/highlights.scm` (and `injections.scm`) here are used
    /// instead of the grammar's.
    own: PathBuf,
    list: Vec<Listed>,
    /// What the settings say.
    added: RwLock<Vec<Added>>,
    /// Where the listed grammars' archives are.
    from: String,
    loaded: RwLock<HashMap<String, Loaded>>,
    /// Held while the language of that name is made ready.
    making: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    generation: AtomicU64,
}

struct Loaded {
    /// As in its folder; empty for one that is compiled in.
    version: String,
    aliases: Vec<(String, String)>,
    grammar: Arc<Grammar>,
}

/// Where a language's grammar comes from.
enum Origin<'a> {
    Builtin(&'static Builtin),
    Listed(&'a Listed),
    Own(Source),
}

impl Origin<'_> {
    /// Whether a grammar of this version is from here. (A listed one is used whatever its
    /// version, so that a new Eshvi doesn't compile all of them again.)
    fn fits(&self, version: &str) -> bool {
        match self {
            Origin::Builtin(_) => version.is_empty(),
            Origin::Listed(_) => !version.is_empty() && !version.starts_with(added::OWN),
            Origin::Own(source) => version.split('.').next() == Some(&source.version()),
        }
    }
}

impl Languages {
    pub fn new(saved: PathBuf, own: PathBuf) -> Self {
        Self::with_list(saved, own, list::LANGUAGES, "https://static.crates.io/crates")
    }

    /// With another list (`languages.toml`'s form), and archives from elsewhere: for tests.
    #[doc(hidden)]
    pub fn with_list(saved: PathBuf, own: PathBuf, list: &str, from: &str) -> Self {
        Self {
            saved,
            own,
            list: list::parse(list),
            added: RwLock::default(),
            from: from.to_owned(),
            loaded: RwLock::default(),
            making: Mutex::default(),
            generation: AtomicU64::new(0),
        }
    }

    /// The names `want` knows, without the languages that are compiled in or added.
    pub fn installable(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|l| l.name.as_str())
    }

    /// Goes up whenever a file may be in another language than before, or have other colors.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::Release);
    }

    fn added(&self) -> RwLockReadGuard<'_, Vec<Added>> {
        self.added.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn loaded(&self) -> RwLockReadGuard<'_, HashMap<String, Loaded>> {
        self.loaded.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the settings say of languages, instead of what it said before. Their grammars are
    /// there once they are asked for (`want`).
    pub fn add(&self, languages: Vec<Added>) {
        let mut all: Vec<Added> = Vec::new();
        for mut new in languages.into_iter().filter(|l| is_name(&l.name)) {
            // (`sh` with another indent is still `bash`. With a grammar it is a new one.)
            if let Some(known) = self.known(&new.name).filter(|_| new.grammar.is_none()) {
                new.name = known.to_owned();
            }
            new.extensions.iter_mut().for_each(|e| *e = e.trim_start_matches('.').to_ascii_lowercase());
            match all.iter_mut().find(|l| l.name == new.name) {
                Some(l) => {
                    l.extensions.append(&mut new.extensions);
                    l.aliases.splice(..0, new.aliases);
                    (l.comment, l.indent, l.grammar) = (new.comment.or(l.comment.take()), new.indent.or(l.indent), new.grammar.or(l.grammar.take()));
                }
                None => all.push(new),
            }
        }
        if *self.added() == all {
            return;
        }
        *self.added.write().unwrap_or_else(PoisonError::into_inner) = all;
        let fits = |name: &String, l: &mut Loaded| self.origin(name).is_some_and(|o| o.fits(&l.version)) && self.aliases(name) == l.aliases;
        self.loaded.write().unwrap_or_else(PoisonError::into_inner).retain(fits);
        self.changed();
    }

    /// The name of the language that a code fence or a file extension calls `lang`, whether or
    /// not it is installed.
    pub fn name(&self, lang: &str) -> Option<String> {
        let lang = lang.to_ascii_lowercase();
        let added = self.added().iter().find(|a| a.name == lang || a.extensions.contains(&lang)).map(|a| a.name.clone());
        added.or_else(|| self.known(&lang).map(str::to_owned))
    }

    /// The same, without the added ones.
    fn known(&self, lang: &str) -> Option<&str> {
        builtin::find(lang).map(|b| b.name).or_else(|| self.list.iter().find(|l| l.is(lang)).map(|l| l.name.as_str()))
    }

    /// The language of a file, by its name or else by its first line (`#!/bin/sh`).
    pub fn of_file(&self, path: &str, first_line: &str) -> Option<String> {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
        let name = name.trim_start_matches('.');
        let of = |part: &str, whole: bool| {
            let added = self.added().iter().find(|a| a.extensions.iter().any(|e| e == part)).map(|a| a.name.clone());
            added.or_else(|| builtin::of(part, whole).map(|b| b.name.to_owned())).or_else(|| self.list.iter().find(|l| l.is_of(part, whole)).map(|l| l.name.clone()))
        };
        // All of it, then what comes after each dot: `Makefile`, and `html.erb` before `erb`.
        let ends = name.match_indices('.').map(|(dot, _)| (&name[dot + 1..], false));
        if let Some(found) = [(name, true)].into_iter().chain(ends).find_map(|(part, whole)| of(part, whole)) {
            return Some(found);
        }
        // `#!/usr/bin/env -S python3.12 -u`
        let mut words = first_line.strip_prefix("#!")?.split_whitespace().map(|w| w.rsplit('/').next().unwrap_or(w));
        let program = words.next().filter(|w| *w != "env").or_else(|| words.find(|w| !w.starts_with('-') && !w.contains('=')))?;
        self.name(program).or_else(|| self.name(program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')))
    }

    /// What starts a comment that goes to the end of the line, in the language called `name`.
    pub fn comment(&self, name: &str) -> Option<String> {
        let added = self.added().iter().find(|a| a.name == name).and_then(|a| a.comment.clone());
        added.or_else(|| builtin::find(name).and_then(|b| b.comment).map(str::to_owned)).or_else(|| self.list.iter().find(|l| l.name == name)?.comment.clone())
    }

    /// How the language called `name` is indented, if it says so.
    pub fn indent(&self, name: &str) -> Option<Indent> {
        let added = self.added().iter().find(|a| a.name == name).and_then(|a| a.indent);
        added.or_else(|| builtin::find(name).and_then(|b| b.indent)).or_else(|| self.list.iter().find(|l| l.name == name)?.indent)
    }

    fn aliases(&self, name: &str) -> Vec<(String, String)> {
        self.added().iter().find(|a| a.name == name).map(|a| a.aliases.clone()).unwrap_or_default()
    }

    /// Where the grammar of the language called `name` comes from; `None`: nobody gave one.
    fn origin(&self, name: &str) -> Option<Origin<'_>> {
        if let Some(source) = self.added().iter().find(|a| a.name == name).and_then(|a| a.grammar.clone()) {
            return Some(Origin::Own(source));
        }
        builtin::find(name).filter(|b| b.name == name).map(Origin::Builtin).or_else(|| self.list.iter().find(|l| l.name == name).map(Origin::Listed))
    }

    /// The spans of `text`, in order and not overlapping, in the language that a code fence or
    /// a file extension calls `lang`; `None` when there's no such language here (or not yet).
    /// What is in no span is plain text.
    pub fn highlight(&self, text: &str, lang: &str) -> Option<Vec<Span>> {
        Some(spans::highlight(self, &*self.grammar(lang)?, text))
    }

    /// The grammar for a language by any of its names: a compiled-in one, or one that `want` has made ready.
    fn grammar(&self, lang: &str) -> Option<Arc<Grammar>> {
        let name = self.name(lang)?;
        if let Some(l) = self.loaded().get(&name) {
            return Some(l.grammar.clone());
        }
        let Some(Origin::Builtin(builtin)) = self.origin(&name) else { return None };
        Some(self.load_builtin(builtin, &|why| log::warn!("{why}")))
    }

    fn load_builtin(&self, builtin: &Builtin, wrong: &dyn Fn(String)) -> Arc<Grammar> {
        let grammar = builtin.grammar(&self.aliases(builtin.name));
        self.keep(builtin.name, "", self.with_own_queries(builtin.name, grammar, wrong))
    }

    fn keep(&self, name: &str, version: &str, grammar: Grammar) -> Arc<Grammar> {
        let grammar = Arc::new(grammar);
        let loaded = Loaded { version: version.to_owned(), aliases: self.aliases(name), grammar: grammar.clone() };
        self.loaded.write().unwrap_or_else(PoisonError::into_inner).insert(name.to_owned(), loaded);
        grammar
    }

    /// `grammar` with the user's queries for it, if there are any that work.
    fn with_own_queries(&self, name: &str, mut grammar: Grammar, wrong: &dyn Fn(String)) -> Grammar {
        for file in ["highlights.scm", "injections.scm"] {
            let path = self.own.join(name).join(file);
            let Ok(query) = std::fs::read_to_string(&path) else { continue };
            let set = if file == "highlights.scm" { grammar.set_highlights(&query) } else { grammar.set_injections(&query) };
            if let Err(e) = set {
                wrong(format!("{}: {e:#}", path.display()));
            }
        }
        grammar
    }

    /// The user's queries for a language are others now: it is loaded again when it is asked
    /// for (`want`).
    pub fn forget(&self, name: &str) {
        self.loaded.write().unwrap_or_else(PoisonError::into_inner).remove(name);
        self.changed();
    }
}
