//! A language's parser with its queries.

use std::path::Path;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use tree_sitter::{Language, Query};
use tree_sitter_language::LanguageFn;

use crate::names::{capture, Capture};

pub struct Grammar {
    pub language: Language,
    pub highlights: Highlights,
    /// Where other languages are in this one.
    pub injections: Option<Query>,
}

/// The query that names things, and what each of its captures is.
pub struct Highlights {
    pub query: Query,
    pub names: Vec<Option<Arc<str>>>,
    /// Whether each capture is for color at all.
    pub used: Vec<bool>,
}

impl Highlights {
    fn new(language: &Language, query: &str) -> Result<Self> {
        let query = Query::new(language, query).map_err(|e| anyhow!("the highlight query is wrong: {e}"))?;
        let captures: Vec<Capture> = query.capture_names().iter().map(|n| capture(n)).collect();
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

impl Grammar {
    pub fn new(language: Language, highlights: &str, injections: &str) -> Result<Self> {
        let highlights = Highlights::new(&language, highlights)?;
        let injections = match injections.trim() {
            "" => None,
            query => Some(Query::new(&language, query).map_err(|e| anyhow!("the query for languages inside it is wrong: {e}"))?),
        };
        Ok(Self { language, highlights, injections })
    }

    /// From a compiled library. It stays loaded for as long as the app runs.
    pub fn load(library: &Path, symbol: &str, highlights: &str, injections: &str) -> Result<Self> {
        // SAFETY: a grammar is native code, and nothing can check it: only what the app's list
        // names (with its checksum) gets compiled into this folder, and only as the user asked.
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
        Self::new(language, highlights, injections)
    }

    pub fn set_highlights(&mut self, query: &str) -> Result<()> {
        self.highlights = Highlights::new(&self.language, query)?;
        Ok(())
    }
}
