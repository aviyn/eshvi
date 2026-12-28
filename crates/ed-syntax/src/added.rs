//! Languages that the user adds, or says something else about: `[languages]` in `config.toml`.

use std::path::PathBuf;

use serde::Deserialize;
use sha2::{Digest, Sha256};

/// What `language.add` says. What it doesn't say is as it would be without it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// In small letters, digits, `_` and `-`: it is a folder's name too (`is_name`).
    pub name: String,
    /// Of its files' names; for one without a dot (`Justfile`), all of it.
    pub extensions: Vec<String>,
    pub comment: Option<String>,
    pub indent: Option<Indent>,
    /// What its queries call things, and what that is here (`names.rs`).
    pub aliases: Vec<(String, String)>,
    pub grammar: Option<Source>,
}

/// How one level of indentation is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(from = "Written")]
pub enum Indent {
    Spaces(u32),
    Tab,
}

/// In `languages.toml`: `indent = 4` or `indent = "tab"`.
#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Spaces(u32),
    Tab(Tab),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Tab {
    Tab,
}

impl From<Written> for Indent {
    fn from(written: Written) -> Indent {
        match written {
            Written::Spaces(n) => Indent::Spaces(n),
            Written::Tab(Tab::Tab) => Indent::Tab,
        }
    }
}

/// Where a grammar's source is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub place: Place,
    /// The folder in it that has the grammar's `src`; empty when that is at the top.
    pub dir: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// A git repository, and the commit (or tag) to take.
    Git { url: String, revision: String },
    /// A folder on this computer.
    Folder(PathBuf),
}

pub fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)) && !name.starts_with('-')
}

/// What the versions of grammars from here start with; a listed one's is a number.
pub const OWN: &str = "own-";

impl Source {
    /// The first part of the version that a grammar from here is kept as. (After it comes what
    /// the source was like: a folder's changes.)
    pub fn version(&self) -> String {
        let place = match &self.place {
            Place::Git { url, revision } => format!("{url}\n{revision}"),
            Place::Folder(path) => path.display().to_string(),
        };
        format!("{OWN}{}", &hash(format!("{place}\n{}", self.dir).as_bytes())[..12])
    }

    /// Whether there can be something else at the same place later.
    pub fn moves(&self) -> bool {
        match &self.place {
            Place::Git { revision, .. } => !(revision.len() >= 7 && revision.chars().all(|c| c.is_ascii_hexdigit())),
            Place::Folder(_) => true,
        }
    }
}

pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
