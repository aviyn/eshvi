//! `config.toml`: fonts, the theme and the panels. (Editing, keys and languages are
//! `init.lua`'s.) The names are those of Eshvi-n's settings where they mean the same.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use ui::diff_view::Layout;
use ui::fonts::FontSpec;
use ui::picker::PreviewPlacement;
use ui::scrollbar;
use ui::tree_view::Sort;

use crate::theme;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// A file in `themes`, or one of Eshvi's own.
    pub theme: String,
    /// The text's, as in `"JetBrains Mono:h14"`.
    pub font: Option<String>,
    /// That of tabs, panels and popups.
    pub ui_font: Option<String>,
    pub alt_is_meta: bool,
    pub cursor_blink: bool,
    pub smooth_scroll: bool,
    pub scrollbar: scrollbar::Mode,
    /// A line on top of the active split, where there are several.
    pub split_bar: bool,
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
            cursor_blink: true,
            smooth_scroll: true,
            scrollbar: scrollbar::Mode::Auto,
            split_bar: false,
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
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

#[derive(Clone, Debug, Deserialize, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, PartialEq)]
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

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Picker {
    pub preview: PreviewPlacement,
}

/// The view of what was changed.
#[derive(Clone, Debug, Deserialize, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, PartialEq)]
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
#[derive(Clone, Debug, Deserialize, PartialEq)]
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
pub const NEW: &str = r##"# Eshvi's looks. What is commented out is what there is without it.
# (How it edits, its keys and languages are in init.lua beside this file.)

# "night", "day", or a file of your own: themes/mine.toml here is "mine".
# theme = "night"

# font = "JetBrains Mono:h14"
# ui_font = "Inter:h13"

# alt_is_meta = true
# cursor_blink = true
# smooth_scroll = true
# scrollbar = "auto"            # or "always", "never"
# split_bar = false             # a line on top of the split you are in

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
"##;

/// Make `theme` the one in the file at `path`, and leave the rest of that as it is.
pub fn keep_theme(path: &Path, theme: &str) -> std::io::Result<()> {
    let old = std::fs::read_to_string(path)?;
    std::fs::write(path, with_theme(&old, theme))
}

fn with_theme(old: &str, theme: &str) -> String {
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

/// What a new `init.lua` says.
pub const NEW_INIT: &str = r##"-- How Eshvi edits. (Its looks are in config.toml beside this file.)

-- set.shiftwidth = 4
-- set.number = false
-- set.relativenumber = true
-- set.inlayhints = false       -- what language servers say between the words
-- set.keyhints = false         -- what can be typed next, shown after a pause

-- keymap("n", "<Space>ff", ":PickFiles")
-- keymap("n", "<Space>d", "yyp", { desc = "Double the line" })   -- what the key hints say

-- Plugins are Lua files in the folder plugins beside this one. Three come with Eshvi: sort,
-- for :SortLines; comment, for gc and a motion; align, for :Align and for gA and a motion.
-- plugin.disable("align")

-- What a language needs to have colors (its grammar) comes with Eshvi, or is downloaded and
-- compiled when you first open a file in it. List those to have at once, for code in Markdown
-- and popups too; or turn that off, and only have those you list.
-- treesitter.install({ "cpp", "bash", "markdown" })
-- treesitter.auto_install = false

-- A language of your own, or something else for one there is.
-- language.add("mylang", {
--   extensions = { "ml1" },
--   comment = "#",
--   indent = 2,                 -- or "tab"
--   grammar = { url = "https://github.com/me/tree-sitter-mylang", revision = "4f2a9c1" },
-- })
-- language.add("rust", { indent = 2 })

-- Language servers. One starts with the first file that it is for, in the nearest folder
-- above that has the first of its root_markers, or the second if none has that, and so on.
-- These are used as soon as you have their programs. A server can have settings,
-- init_options and env too, and needs_root, to start only where there is such a folder.

if executable("rust-analyzer") then
  lsp.server("rust_analyzer", {
    cmd = { "rust-analyzer" },
    filetypes = { "rust" },
    -- (A workspace has one Cargo.lock, and many a Cargo.toml.)
    root_markers = { "Cargo.lock", "Cargo.toml", ".git" },
    -- settings = { ["rust-analyzer"] = { check = { command = "clippy" } } },
  })
end

if executable("clangd") then
  lsp.server("clangd", {
    cmd = { "clangd" },
    filetypes = { "c", "cpp" },
    root_markers = { "compile_commands.json", "compile_flags.txt", ".clangd", ".git" },
  })
end

if executable("pylsp") then
  lsp.server("pylsp", {
    cmd = { "pylsp" },
    filetypes = { "python" },
    root_markers = { "pyproject.toml", "setup.py", "requirements.txt", ".git" },
  })
end

if executable("lua-language-server") then
  lsp.server("lua_ls", {
    cmd = { "lua-language-server" },
    filetypes = { "lua" },
    root_markers = { ".luarc.json", ".luarc.jsonc", ".git" },
  })
end

if executable("slang-server") then
  lsp.server("slang_server", {
    cmd = { "slang-server" },
    filetypes = { "systemverilog" },
    root_markers = { ".slang", ".git" },
  })
end

-- A design in SystemVerilog needs none of that: it is read if the project has a folder .slang,
-- whose server.json names the list of its files as "build". :Hierarchy shows it, and
-- :TraceDrivers and :TraceLoads follow the signal at the cursor.
-- keymap("n", "<Space>v", "", { desc = "Design" })    -- a name for the keys that begin so
-- keymap("n", "<Space>vh", ":Hierarchy")
-- keymap("n", "<Space>vd", ":TraceDrivers")
-- keymap("n", "<Space>vl", ":TraceLoads")
-- keymap("n", "<Space>vu", ":DesignUp")
"##;

impl Config {
    /// The settings in the file; without one, those there are without it. An error comes with
    /// those too.
    pub fn load(path: &Path) -> (Config, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(config) => (config, None),
                Err(e) => (Config::default(), Some(format!("{} has an error, so none of it is used. {}", path.display(), e.to_string().trim_end()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
            Err(e) => (Config::default(), Some(format!("{} can't be read: {e}", path.display()))),
        }
    }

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
    fn a_new_file_says_what_there_is_without_it() {
        assert_eq!(toml::from_str::<Config>(NEW).unwrap(), Config::default());
        // Also with the lines in use, but for the fonts, which have no name of their own then.
        let used: String = NEW.lines().map(|l| l.strip_prefix("# ").filter(|l| l.contains(" = ") && !l.contains("font =") && !l.contains("font_size") && !l.contains("shell =") && !l.contains("codex")).unwrap_or(l)).collect::<Vec<_>>().join("\n");
        assert!(used.contains("\nwidth = 240\n"));
        assert_eq!(toml::from_str::<Config>(&used).unwrap(), Config::default());
    }

    #[test]
    fn a_new_init_lua_has_servers_for_the_programs_there_are() {
        let nowhere = Path::new("/no/such/init.lua");
        let names = |init: &ed_lua::Init| init.servers.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        let (all, error) = ed_lua::init(nowhere, NEW_INIT, |_| true);
        assert_eq!((names(&all).join(" ").as_str(), error), ("rust_analyzer clangd pylsp lua_ls slang_server", None));
        let (none, error) = ed_lua::init(nowhere, NEW_INIT, |_| false);
        assert_eq!((none, error), (ed_lua::Init::default(), None));
        // Also with the lines in use.
        let used: Vec<&str> = NEW_INIT.lines().map(|l| l.strip_prefix("-- ").filter(|l| l.contains(['(', '{', '=']) || l.starts_with([' ', '}'])).unwrap_or(l)).filter(|l| !l.starts_with(|c: char| c.is_uppercase())).collect();
        let (init, error) = ed_lua::init(nowhere, &used.join("\n"), |_| false);
        assert_eq!((error, init.set.len(), init.keymaps.len(), init.languages.len()), (None, 5, 7, 2));
        assert_eq!(init.disabled, ["align"]);
    }

    #[test]
    fn a_theme_is_kept() {
        assert_eq!(with_theme(NEW, "day"), NEW.replace("# theme = \"night\"", "theme = \"day\""));
        assert_eq!(with_theme("font = 1\n  theme='x'  # mine\n[a]\ntheme = 1", "day"), "font = 1\ntheme = \"day\"  # mine\n[a]\ntheme = 1");
        assert_eq!(with_theme("[a]\ntheme = 1\n", "day"), "theme = \"day\"\n[a]\ntheme = 1\n");
    }

    #[test]
    fn an_error_is_said_and_nothing_of_the_file_used() {
        let dir = std::env::temp_dir().join(format!("eshvi-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        assert_eq!(Config::load(&path), (Config::default(), None));
        std::fs::write(&path, "theme = \"day\"\nfont = \"Menlo:h12\"\n[explorer]\nvisible = false").unwrap();
        let (config, none) = Config::load(&path);
        assert_eq!((config.theme.as_str(), config.explorer.visible, config.font().size, none), ("day", false, 12.0, None));
        std::fs::write(&path, "theme = \"day\"\nfnt = 1").unwrap();
        let (config, error) = Config::load(&path);
        assert!(config == Config::default() && error.is_some_and(|e| e.contains("config.toml") && e.contains("fnt")));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
