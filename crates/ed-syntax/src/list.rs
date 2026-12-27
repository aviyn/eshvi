//! The languages that can be installed (`languages.toml`, which says what each key is).

use serde::Deserialize;

use crate::added::Indent;

pub const LANGUAGES: &str = include_str!("languages.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    pub name: String,
    #[serde(default)]
    also: Vec<String>,
    #[serde(rename = "crate")]
    pub package: String,
    pub version: String,
    pub sha256: String,
    #[serde(default)]
    pub dir: String,
    symbol: Option<String>,
    #[serde(default = "highlights")]
    pub highlights: Vec<String>,
    #[serde(default)]
    pub extra: String,
    #[serde(default)]
    pub injections: Vec<String>,
    #[serde(default)]
    pub with: Vec<String>,
    pub comment: Option<String>,
    pub indent: Option<Indent>,
}

fn highlights() -> Vec<String> {
    vec!["queries/highlights.scm".into()]
}

impl Listed {
    /// Whether `lang` (in small letters) is one of its names.
    pub fn is(&self, lang: &str) -> bool {
        self.name == lang || self.also.iter().any(|a| a == lang)
    }

    /// Whether `part`, of a file's name, is one that its files have.
    pub fn is_of(&self, part: &str, whole: bool) -> bool {
        (!whole && self.name == part) || self.also.iter().any(|a| a == part)
    }

    /// The function in its library that gives the grammar.
    pub fn symbol(&self) -> String {
        self.symbol.clone().unwrap_or_else(|| format!("tree_sitter_{}", self.name))
    }
}

pub fn parse(list: &str) -> Vec<Listed> {
    #[derive(Deserialize)]
    struct File {
        language: Vec<Listed>,
    }
    toml::from_str::<File>(list).expect("the app's own list is right (`the_list_is_in_order`)").language
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_in_order() {
        let list = parse(LANGUAGES);
        let mut seen = std::collections::HashSet::new();
        for l in &list {
            for name in std::iter::once(&l.name).chain(&l.also) {
                assert!(seen.insert(name.clone()), "two languages are called {name}");
                assert_eq!(*name, name.to_ascii_lowercase());
                assert!(crate::builtin::find(name).is_none(), "{name} is compiled in");
            }
            assert!(l.sha256.len() == 64 && !l.version.is_empty(), "{}", l.name);
            assert!(l.with.iter().all(|w| list.iter().any(|o| o.name == *w)), "{}", l.name);
            for q in l.highlights.iter().filter_map(|q| q.strip_prefix('@')) {
                assert!(crate::builtin::query(q).is_some(), "{}: @{q}", l.name);
            }
        }
        assert!(list.is_sorted_by(|a, b| a.name < b.name));
    }
}
