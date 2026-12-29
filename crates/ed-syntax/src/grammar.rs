//! A language's parser with its queries.

use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use tree_sitter::{Language, Query};
use tree_sitter_language::LanguageFn;

use crate::names::{capture, Capture};

pub struct Grammar {
    /// For a crash in it.
    pub at: &'static &'static str,
    pub language: Language,
    pub highlights: Highlights,
    /// Where other languages are in this one, each a text of its own.
    pub injections: Option<Query>,
    /// The same, for those whose texts, all over the file, are read as one.
    pub combined: Option<Query>,
    aliases: Vec<(String, String)>,
}

/// The query that names things, and what each of its captures is.
pub struct Highlights {
    pub query: Query,
    pub names: Vec<Option<Arc<str>>>,
    /// Whether each capture is for color at all.
    pub used: Vec<bool>,
}

impl Highlights {
    fn new(language: &Language, query: &str, aliases: &[(String, String)]) -> Result<Self> {
        let query = Query::new(language, query).map_err(|e| anyhow!("the highlight query is wrong: {e}"))?;
        let captures: Vec<Capture> = query.capture_names().iter().map(|n| capture(n, aliases)).collect();
        let used = captures.iter().map(|c| *c != Capture::Not).collect();
        let names = captures.into_iter().map(|c| if let Capture::Is(name) = c { Some(name.into()) } else { None }).collect();
        Ok(Self { query, names, used })
    }
}

/// Whether a pattern has a test that isn't known here (Neovim's `#lua-match?`): it would match
/// all that the test is there to leave out.
pub fn untested(query: &Query, pattern: usize) -> bool {
    query.general_predicates(pattern).iter().any(|p| p.operator.ends_with('?'))
}

/// The injection query's patterns that are (or aren't) `combined`; `None` without any.
fn injections(language: &Language, text: &str, combined: bool) -> Result<Option<Query>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let mut query = Query::new(language, text).map_err(|e| anyhow!("the query for languages inside it is wrong: {e}"))?;
    let is = |q: &Query, i: usize| q.property_settings(i).iter().any(|p| &*p.key == "injection.combined");
    let (wanted, others): (Vec<usize>, Vec<usize>) = (0..query.pattern_count()).partition(|i| is(&query, *i) == combined && !untested(&query, *i));
    others.into_iter().for_each(|i| query.disable_pattern(i));
    Ok((!wanted.is_empty()).then_some(query))
}

/// What a crash in the grammar called `name` is noted as.
const AT: &str = "the grammar of ";

fn at(name: &str) -> &'static &'static str {
    guard::crash::name(&format!("{AT}{name}"))
}

/// The language whose grammar a crash was in, if it was in one.
pub fn crashed(at: &str) -> Option<&str> {
    at.strip_prefix(AT)
}

impl Grammar {
    pub fn new(name: &str, language: Language, highlights: &str, injections: &str, aliases: &[(String, String)]) -> Result<Self> {
        let highlights = Highlights::new(&language, highlights, aliases)?;
        let mut grammar = Self { at: at(name), language, highlights, injections: None, combined: None, aliases: aliases.to_vec() };
        grammar.set_injections(injections)?;
        Ok(grammar)
    }

    /// From a compiled library. It stays loaded for as long as the app runs.
    pub fn load(name: &str, library: &Path, symbol: &str, highlights: &str, injections: &str, aliases: &[(String, String)]) -> Result<Self> {
        let _at = guard::crash::at(at(name));
        // SAFETY: a grammar is native code, and nothing can check it: only what the app's list
        // names (with its checksum), or the user's settings, gets compiled into this folder.
        let language = unsafe {
            let library = libloading::Library::new(library).with_context(|| format!("{} can't be loaded", library.display()))?;
            let function = *library.get::<unsafe extern "C" fn() -> *const ()>(symbol.as_bytes()).with_context(|| format!("it has no {symbol}"))?;
            std::mem::forget(library);
            Language::new(LanguageFn::from_raw(function))
        };
        let version = language.abi_version();
        if !(tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION).contains(&version) {
            bail!("the grammar has format {version}, which this version of Eshvi doesn't read");
        }
        Self::new(name, language, highlights, injections, aliases)
    }

    pub fn set_highlights(&mut self, query: &str) -> Result<()> {
        self.highlights = Highlights::new(&self.language, query, &self.aliases)?;
        Ok(())
    }

    pub fn set_injections(&mut self, query: &str) -> Result<()> {
        (self.injections, self.combined) = (injections(&self.language, query, false)?, injections(&self.language, query, true)?);
        Ok(())
    }
}
