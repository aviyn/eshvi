//! What `config.toml` says of the window: fonts, the theme and the panels. (`settings.rs` reads
//! it, with the options, keys, languages and servers.) The names are those of Eshvi-n's settings
//! where they mean the same.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use ui::diff_view::Layout;
use ui::fonts::FontSpec;
use ui::picker::PreviewPlacement;
use ui::scrollbar;
use ui::tree_view::Sort;

use crate::theme;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// A file in `themes`, or one of Eshvi's own.
    pub theme: String,
    /// The text's, as in `"JetBrains Mono:h14"`.
    pub font: Option<String>,
    /// That of tabs, panels and popups.
    pub ui_font: Option<String>,
    pub alt_is_meta: bool,
    pub editor: Editor,
    pub session: Session,
    pub explorer: Explorer,
    pub outline: Outline,
    pub preview: Preview,
    pub picker: Picker,
    pub diff: Diff,
    pub terminal: Terminal,
    pub agent: Agent,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: theme::DEFAULT.to_owned(),
            font: None,
            ui_font: None,
            alt_is_meta: true,
            editor: Editor::default(),
            session: Session::default(),
            explorer: Explorer::default(),
            outline: Outline::default(),
            preview: Preview::default(),
            picker: Picker::default(),
            diff: Diff::default(),
            terminal: Terminal::default(),
            agent: Agent::default(),
        }
    }
}

/// What the window has to do with the text. (The other names in `[editor]` are the options of
/// `:set`, which are the engine's.)
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Editor {
    pub cursor_blink: bool,
    pub smooth_scroll: bool,
    pub scrollbar: scrollbar::Mode,
    /// A line on top of the active split, where there are several.
    pub split_bar: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self { cursor_blink: true, smooth_scroll: true, scrollbar: scrollbar::Mode::Auto, split_bar: false }
    }
}

impl Editor {
    /// Whether this is one of them.
    pub fn has(name: &str) -> bool {
        ["cursor_blink", "smooth_scroll", "scrollbar", "split_bar"].contains(&name)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Session {
    /// A folder opens as it was left, with its files, splits and panels.
    pub auto: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self { auto: true }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Explorer {
    /// Whether it shows when a window opens on a folder.
    pub visible: bool,
    pub width: f32,
    pub font_size: Option<f32>,
    pub show_ignored: bool,
    pub nesting: bool,
}

impl Default for Explorer {
    fn default() -> Self {
        Self { visible: true, width: 240.0, font_size: None, show_ignored: false, nesting: true }
    }
}

/// The names of the active file, below the explorer.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Outline {
    pub enabled: bool,
    /// The one that the cursor is in is selected.
    pub follow_cursor: bool,
    pub sort: Sort,
}

impl Default for Outline {
    fn default() -> Self {
        Self { enabled: true, follow_cursor: true, sort: Sort::Position }
    }
}

/// The preview of Markdown.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preview {
    /// The text's if there is none.
    pub font_size: Option<f32>,
    /// Fetch `https://` images.
    pub web_images: bool,
}

impl Default for Preview {
    fn default() -> Self {
        Self { font_size: None, web_images: true }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Picker {
    pub preview: PreviewPlacement,
}

/// The view of what was changed.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Diff {
    pub layout: Layout,
    /// How many lines show around a change that are the same.
    pub context: usize,
}

impl Default for Diff {
    fn default() -> Self {
        Self { layout: Layout::Unified, context: 3 }
    }
}

/// The terminals, and the panel that they are in.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terminal {
    /// The panel's, in rows of text, until it is dragged.
    pub height: u32,
    /// The text's if there is none.
    pub font: Option<String>,
    /// What runs in them, `$SHELL` if there is none, and its arguments.
    pub shell: Option<String>,
    pub shell_args: Vec<String>,
    /// How many lines are kept above the screen.
    pub scrollback: usize,
    /// How many of them are kept on disk for when the window opens again. 0: none.
    pub restore_scrollback: usize,
    /// ⌥ with a key is for the program (`Esc` before it), not a character of the keyboard's.
    pub option_as_meta: bool,
    pub copy_on_select: bool,
    pub middle_click_paste: bool,
    /// The programs that get ⌃h/j/k/l, which go to the panel beside it otherwise.
    pub keep_ctrl_hjkl: Vec<String>,
    /// Ask before quitting while a program runs in one.
    pub confirm_quit: bool,
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            height: 12,
            font: None,
            shell: None,
            shell_args: vec!["-l".into()],
            scrollback: 10_000,
            restore_scrollback: 200,
            option_as_meta: true,
            copy_on_select: true,
            middle_click_paste: true,
            keep_ctrl_hjkl: ["nvim", "vim", "fzf", "lazygit"].map(String::from).to_vec(),
            confirm_quit: false,
        }
    }
}

/// The panel with Claude Code or another coding agent.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Agent {
    /// Whether there is one.
    pub enabled: bool,
    /// What runs in it, with its arguments.
    pub command: Vec<String>,
    /// More of them, by name, for "+" to choose from.
    pub commands: BTreeMap<String, Vec<String>>,
    /// In columns, until it is dragged; never more than 40% of the window at first.
    pub width: u32,
    /// The terminals' if there is none.
    pub font: Option<String>,
    /// Ask before quitting while one works or waits for an answer.
    pub confirm_quit: bool,
}

impl Default for Agent {
    fn default() -> Self {
        Self { enabled: false, command: vec!["claude".into()], commands: BTreeMap::new(), width: 80, font: None, confirm_quit: true }
    }
}

/// What a new `config.toml` says.
pub const NEW: &str = r##"# Eshvi's settings. What is commented out is the default, or an example.
#
# For conditions and functions there can be a file init.lua beside this one.
# It has the same settings by the same names, and comes after this file:
#
#   if executable("fish") then config.terminal.shell = "fish" end
#   keymap("n", "<Space>x", function(ed) ed.message("Hello") end)

# "night", "day", "nordfox", or a file of your own: themes/mine.toml here is "mine".
# theme = "night"

# font = "JetBrains Mono:h14"
# ui_font = "Inter:h13"

# alt_is_meta = true

[editor]
# number = true
# relativenumber = false
# cursorline = false            # a background for the line you are in
# wrap = true
# scrolloff = 0                 # rows kept above and below the cursor
# textwidth = 0                 # how wide gq and gw make lines; 0 is 79
# tabstop = 8                   # these three: for languages that say nothing of it
# shiftwidth = 8
# expandtab = false
# ignorecase = false
# smartcase = false
# hlsearch = true
# matchparen = true
# cursorword = true             # the word at the cursor is marked where else it is
# autopairs = true              # typing a bracket puts the closing one too
# jumplabels = true             # s and S jump by letters
# keyhints = true               # what can be typed next, shown after a pause
# inlayhints = true             # what language servers say between the words
# semantictokens = true         # colors by what they know of a name: a type, a parameter
# splitright = false
# splitbelow = false
# clipboard = ""                # "unnamed": yank to the system's clipboard
# plugintimeout = 1000          # milliseconds
# makeprg = "make"              # what :make runs, such as "cargo build"
# cursor_blink = true
# smooth_scroll = true
# scrollbar = "auto"            # or "always", "never"
# split_bar = false             # a line on top of the split you are in

[keys.normal]                   # and [keys.visual], [keys.insert]
# "<Space>d" = { keys = "yyp", desc = "Double the line" }  # desc: what the key hints say
# "<Space>v" = { desc = "Design" }                         # a name for the keys that begin so
# "<Space>vh" = ":Hierarchy"
# "<Space>vd" = ":TraceDrivers"
# "<Space>vl" = ":TraceLoads"
# "<C-h>" = false                                          # no longer what it is without this

[plugins]                       # Lua files in the folder plugins beside this file
# disabled = ["align"]         # Eshvi has align (:Align, gA), comment (gc), sort (:SortLines)
# programs = ["verible-verilog-format"]                    # what plugins may run (ed.run)

# Snippets are in the folder snippets beside this file, as VS Code has them: rust.json for a
# language, all.json for all. :Snippets opens the one for the file you are in.

[session]
# auto = true                   # a folder opens as you left it: files, splits, panels

[explorer]
# visible = true
# width = 240
# font_size = 13
# show_ignored = false
# nesting = true

[outline]                       # the names in the file you are in, below the explorer
# enabled = true
# follow_cursor = true          # select the one that the cursor is in
# sort = "position"             # or "name", "kind"

[preview]                       # of Markdown
# font_size = 15                # without it, the text's
# web_images = true             # fetch images from https:// addresses

[picker]
# preview = "auto"              # or "beside", "under"

[diff]
# layout = "unified"            # or "split"
# context = 3                   # lines around a change

[terminal]
# height = 12                   # rows, until you drag the panel's edge
# font = "JetBrains Mono:h12"
# shell = "/bin/zsh"            # without it, your login shell
# shell_args = ["-l"]
# scrollback = 10000
# restore_scrollback = 200      # lines kept on disk for the next time; 0: none
# option_as_meta = true
# copy_on_select = true
# middle_click_paste = true
# keep_ctrl_hjkl = ["nvim", "vim", "fzf", "lazygit"]  # they get these keys themselves
# confirm_quit = false          # ask before quitting while a program runs

[agent]
# enabled = false               # true: a panel for Claude Code or another agent (⌥⌘B)
# command = ["claude"]
# width = 80                    # columns, until you drag the panel's edge
# font = "JetBrains Mono:h12"   # without it, the terminals'
# confirm_quit = true           # ask before quitting while an agent works

[agent.commands]                # more agents for "+" to choose from
# codex = ["codex"]

# What a language needs to have colors (its grammar) comes with Eshvi, or is downloaded and
# compiled when you first open a file in it.
[grammars]
# auto_install = true           # false: only those below
# install = ["cpp", "bash"]    # have these at once, for code in Markdown and popups too

# Something else for a language, or one of your own.
# [languages.rust]
# indent = 2                    # or "tab"
# [languages.mylang]
# extensions = ["ml1"]
# comment = "#"
# grammar = { url = "https://github.com/me/tree-sitter-mylang", revision = "4f2a9c1" }

# Language servers. Eshvi knows rust_analyzer, clangd, pylsp, lua_ls and slang_server, and uses
# those whose programs you have. Of these say only what is to be different. One starts with the
# first file that it is for, in the nearest folder above that has the first of its root_markers,
# or the second if none has that, and so on. There are init_options and env too, and needs_root,
# to start only where there is such a folder.
# [servers.rust_analyzer.settings]
# rust-analyzer.check.command = "clippy"
# [servers.clangd]
# enabled = false
# [servers.zls]
# cmd = ["zls"]
# filetypes = ["zig"]
# root_markers = ["build.zig", ".git"]
"##;

/// Make `theme` the one in the file at `path`, and leave the rest of that as it is.
pub fn keep_theme(path: &Path, theme: &str) -> std::io::Result<()> {
    let old = std::fs::read_to_string(path)?;
    ui::state_file::write_atomic(path, &with_theme(&old, theme))
}

pub fn with_theme(old: &str, theme: &str) -> String {
    let new = format!("theme = {}", toml::Value::from(theme));
    let is = |line: &str| line.trim_start().strip_prefix("theme").is_some_and(|rest| rest.trim_start().starts_with('='));
    // (A table's own could have the same name.)
    let top = || old.split_inclusive('\n').take_while(|l| !l.trim_start().starts_with('['));
    let at = top().position(is).or_else(|| top().position(|l| l.trim_start().strip_prefix('#').is_some_and(is)));
    let Some(at) = at else { return format!("{new}\n{old}") };
    let mut lines: Vec<&str> = old.split_inclusive('\n').collect();
    let line = lines[at];
    let comment = line.trim_end().split_once("  #").filter(|_| is(line)).map_or(String::new(), |(_, c)| format!("  #{c}"));
    let line = format!("{new}{comment}{}", if line.ends_with('\n') { "\n" } else { "" });
    lines[at] = &line;
    lines.concat()
}

/// The plugins that come with Eshvi: the files' names, and what is in them.
pub const PLUGINS: &[(&str, &str)] = &[
    ("align.lua", include_str!("../plugins/align.lua")),
    ("comment.lua", include_str!("../plugins/comment.lua")),
    ("sort.lua", include_str!("../plugins/sort.lua")),
];

impl Config {
    pub fn font(&self) -> FontSpec {
        self.font.as_deref().and_then(|f| FontSpec::parse_guifont(f, SIZE)).unwrap_or_else(|| FontSpec::default_with_size(SIZE))
    }

    pub fn terminal_font(&self) -> Option<FontSpec> {
        self.terminal.font.as_deref().and_then(|f| FontSpec::parse_guifont(f, SIZE))
    }

    pub fn agent_font(&self) -> Option<FontSpec> {
        self.agent.font.as_deref().and_then(|f| FontSpec::parse_guifont(f, SIZE))
    }

    pub fn ui_font(&self) -> Option<FontSpec> {
        self.ui_font.as_deref().and_then(|f| FontSpec::parse_guifont(f, 13.0))
    }
}

/// The text's size, in points.
const SIZE: f32 = 14.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_theme_is_kept() {
        assert_eq!(with_theme(NEW, "day"), NEW.replace("# theme = \"night\"", "theme = \"day\""));
        assert_eq!(with_theme("font = 1\n  theme='x'  # mine\n[a]\ntheme = 1", "day"), "font = 1\ntheme = \"day\"  # mine\n[a]\ntheme = 1");
        assert_eq!(with_theme("[a]\ntheme = 1\n", "day"), "theme = \"day\"\n[a]\ntheme = 1\n");
    }
}
