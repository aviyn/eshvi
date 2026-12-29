//! Language servers: starting them, telling them what is typed, asking them things, and reading
//! what they say (`Servers`). Which ones there are is for the settings to say; nothing of any one
//! server is known here.
//!
//! All positions that go in and come out are Eshvi's (`Pos`), in the text as it is now: what a
//! server says of an older text is moved along with what was typed since.

mod client;
#[cfg(feature = "fake")]
pub mod fake;
mod position;
mod process;
mod read;
mod servers;
pub mod uri;
mod wire;

pub use position::moved;
pub use process::program;
pub use read::{Action, Change, Item, Location};
pub use servers::{language_id, Answer, Asker, News, Question, Servers};

/// One of `[servers]` in `config.toml`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub name: String,
    /// The program and its arguments.
    pub cmd: Vec<String>,
    /// The languages it is for.
    pub filetypes: Vec<String>,
    /// What a project's folder has in it, the one to look for first first.
    pub root_markers: Vec<String>,
    /// It isn't started for a file whose folders have none of those.
    pub needs_root: bool,
    pub settings: Option<serde_json::Value>,
    pub init_options: Option<serde_json::Value>,
    pub env: Vec<(String, String)>,
}
