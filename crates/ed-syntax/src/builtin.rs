//! The languages compiled into the app: they need no compiler and no network.

use tree_sitter_language::LanguageFn;

use crate::added::Indent;
use crate::grammar::Grammar;

pub struct Builtin {
    pub name: &'static str,
    /// Other names: code fences' and file extensions.
    also: &'static [&'static str],
    language: LanguageFn,
    highlights: &'static [&'static str],
    injections: &'static str,
    pub comment: Option<&'static str>,
    /// Only where nearly everybody does the same.
    pub indent: Option<Indent>,
}

static BUILTIN: [Builtin; 6] = [
    Builtin { name: "c", also: &["h"], language: tree_sitter_c::LANGUAGE, highlights: &[tree_sitter_c::HIGHLIGHT_QUERY], injections: "", comment: Some("//"), indent: None },
    Builtin {
        name: "javascript",
        also: &["js", "jsx", "mjs", "cjs", "node"],
        language: tree_sitter_javascript::LANGUAGE,
        highlights: &[tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY],
        injections: tree_sitter_javascript::INJECTIONS_QUERY,
        comment: Some("//"),
        indent: None,
    },
    Builtin { name: "json", also: &["jsonc"], language: tree_sitter_json::LANGUAGE, highlights: &[tree_sitter_json::HIGHLIGHTS_QUERY], injections: "", comment: None, indent: None },
    Builtin {
        name: "lua",
        also: &[],
        language: tree_sitter_lua::LANGUAGE,
        highlights: &[tree_sitter_lua::HIGHLIGHTS_QUERY],
        injections: tree_sitter_lua::INJECTIONS_QUERY,
        comment: Some("--"),
        indent: None,
    },
    Builtin {
        name: "python",
        also: &["py", "pyi", "pyw", "python3"],
        language: tree_sitter_python::LANGUAGE,
        highlights: &[tree_sitter_python::HIGHLIGHTS_QUERY],
        injections: "",
        comment: Some("#"),
        indent: Some(Indent::Spaces(4)),
    },
    Builtin {
        name: "rust",
        also: &["rs"],
        language: tree_sitter_rust::LANGUAGE,
        highlights: &[tree_sitter_rust::HIGHLIGHTS_QUERY],
        injections: tree_sitter_rust::INJECTIONS_QUERY,
        comment: Some("//"),
        indent: Some(Indent::Spaces(4)),
    },
];

/// The language called `lang` (in small letters).
pub fn find(lang: &str) -> Option<&'static Builtin> {
    BUILTIN.iter().find(|b| b.name == lang || b.also.contains(&lang))
}

/// The language whose files have `part` in their names (`Listed::is_of`).
pub fn of(part: &str, whole: bool) -> Option<&'static Builtin> {
    BUILTIN.iter().find(|b| (!whole && b.name == part) || b.also.contains(&part))
}

/// The query that `languages.toml` calls `@<name>`, for a grammar that builds on another.
pub fn query(name: &str) -> Option<&'static str> {
    match name {
        "jsx" => Some(concat_jsx()),
        "javascript" => Some(tree_sitter_javascript::HIGHLIGHT_QUERY),
        "c" => Some(tree_sitter_c::HIGHLIGHT_QUERY),
        _ => None,
    }
}

fn concat_jsx() -> &'static str {
    static JSX: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    JSX.get_or_init(|| [tree_sitter_javascript::HIGHLIGHT_QUERY, tree_sitter_javascript::JSX_HIGHLIGHT_QUERY].join("\n"))
}

impl Builtin {
    pub fn grammar(&self, aliases: &[(String, String)]) -> Grammar {
        Grammar::new(self.name, self.language.into(), &self.highlights.join("\n"), self.injections, aliases).expect("a compiled-in grammar's queries are its own (`every_language_colors_something`)")
    }
}
