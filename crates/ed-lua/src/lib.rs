//! Eshvi's Lua: `init.lua` (here), and the files of plugins and macros (`script.rs`), which work
//! on the text by `ed` (`ed.rs`). None of it knows the engine: that is behind the trait `Ed`.
//! What `init.lua` can say is what `config.toml` can, by the same names (`config.rs`), and with
//! conditions and functions.
//!
//! Lua code gets no files, network or clock, and no programs but those that `config.toml` allows a
//! plugin (`ed.run`), which the engine runs. `init.lua` may name languages and
//! servers, which the app then installs or starts; it can't do either itself. All it can ask of
//! the world outside is whether there is a program (`executable`).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Lua, Value};
use serde_json::Value as Json;

/// A table of settings.
pub type Fields = serde_json::Map<String, Json>;

mod config;
mod ed;
mod patterns;
mod sandbox;
mod script;

pub use config::{language, server};
pub use ed::{Ed, Program};
pub use script::{run_code, source, summary, Adds, Macro, Plugin, Run};

use sandbox::{wrong, Sandbox};

/// How long `init.lua` may take.
const TIME: Duration = Duration::from_secs(1);

/// What `init.lua` asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Init {
    /// `treesitter.install`: the languages to have colors for, in order, each once.
    pub grammars: Vec<String>,
    /// `treesitter.auto_install`: whether others are installed when a file needs them.
    pub auto_install: Option<bool>,
    /// What it changed in the table `config`: only that, by its names.
    pub config: Fields,
    /// `set.shiftwidth = 4`: an argument of `:set` each (`shiftwidth=4`), in order.
    pub set: Vec<String>,
    /// `keymap("n", "<Space>ff", ":PickFiles")`: modes, keys, what they stand for, and what that
    /// does. With neither of the last two the keys are nothing any more.
    pub keymaps: Vec<[String; 4]>,
    /// Some of them run functions (`Plugin::of_init`).
    pub functions: bool,
    /// `language.add`, in order.
    pub languages: Vec<Language>,
    /// `lsp.server`, in order.
    pub servers: Vec<Server>,
    /// `plugin.disable("align")`: the plugins that aren't to be loaded, by their files' names
    /// without `.lua`.
    pub disabled: Vec<String>,
}

/// `lsp.server("rust_analyzer", { cmd = { "rust-analyzer" }, filetypes = { "rust" }, … })`:
/// what isn't said is `None` or empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub cmd: Vec<String>,
    pub filetypes: Vec<String>,
    pub root_markers: Vec<String>,
    pub needs_root: bool,
    pub settings: Option<Json>,
    pub init_options: Option<Json>,
    pub env: Vec<(String, String)>,
}

/// `language.add("mylang", { extensions = { "ml1" }, comment = "#", indent = 2, grammar = … })`:
/// what isn't said is `None` or empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Language {
    pub name: String,
    pub extensions: Vec<String>,
    pub comment: Option<String>,
    pub indent: Option<Indent>,
    /// `aliases = { conditional = "keyword" }`: what the grammar's queries call something, and
    /// what it is called here.
    pub aliases: Vec<(String, String)>,
    pub grammar: Option<Grammar>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Indent {
    /// `indent = 2`
    Spaces(u32),
    /// `indent = "tab"`
    Tab,
}

/// Where a grammar is: `{ url = …, revision = … }` or `{ path = … }`, and with `dir` the folder
/// in there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grammar {
    pub place: Place,
    pub dir: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Git { url: String, revision: String },
    /// As it was written: it can start with `~`.
    Path(String),
}

/// Run `init.lua`, with the settings there are as its table `config`. Errors (the line, and what is
/// wrong) leave what was asked for before them. `is_program` says whether there is a program of a
/// name.
pub fn init(code: &[u8], config: &Json, is_program: fn(&str) -> bool) -> (Init, Vec<String>) {
    run(code, config, TIME, is_program)
}

fn run(code: &[u8], config: &Json, time: Duration, is_program: fn(&str) -> bool) -> (Init, Vec<String>) {
    let init = Rc::new(RefCell::new(Init::default()));
    let mut wrong = Vec::new();
    let result = Sandbox::new(INIT).map_err(|e| e.to_string()).and_then(|sandbox| {
        let run = |lua: &Lua| evaluate(lua, sandbox.load(code), is_program, &init, config, &mut wrong, None);
        sandbox.run(Instant::now() + time, run).map_err(|stopped| stopped.text)
    });
    wrong.splice(..0, result.err());
    (init.take(), wrong)
}

pub(crate) const INIT: &str = "init.lua";

/// Run the code of `init.lua`. `made` is where the functions of its keymaps go, if they are wanted.
fn evaluate(lua: &Lua, code: mlua::Result<mlua::Function>, is_program: fn(&str) -> bool, init: &Rc<RefCell<Init>>, config: &Json, wrongs: &mut Vec<String>, made: Option<script::Made>) -> mlua::Result<()> {
    let globals = lua.globals();
    let table = config::table(lua, config)?;
    globals.set("config", &table)?;
    let treesitter = lua.create_table()?;
    let asked = init.clone();
    treesitter.set("install", lua.create_function(move |lua, names: Value| {
        let names = strings(&names).ok_or_else(|| wrong(lua, "treesitter.install takes a list of names, such as { \"cpp\", \"bash\" }"))?;
        let grammars = &mut asked.borrow_mut().grammars;
        for name in names {
            if !grammars.contains(&name) {
                grammars.push(name);
            }
        }
        Ok(())
    })?)?;
    globals.set("treesitter", &treesitter)?;
    let set = lua.create_table()?;
    let look = lua.create_table()?;
    let asked = init.clone();
    // (The table stays empty, so this is called for every one.)
    look.set("__newindex", lua.create_function(move |lua, (_, name, value): (Value, Value, Value)| {
        let name = strings(&name).and_then(|mut n| n.pop()).filter(|n| n.chars().all(|c| c.is_ascii_alphabetic())).ok_or_else(|| wrong(lua, "set takes an option's name, as in set.shiftwidth = 4"))?;
        let arg = match value {
            Value::Boolean(true) => name,
            Value::Boolean(false) => format!("no{name}"),
            Value::Integer(n) => format!("{name}={n}"),
            // (6 / 2 is 3.0.)
            Value::Number(n) if n.fract() == 0.0 => format!("{name}={n}"),
            Value::String(_) => {
                let word = value.as_string().and_then(|s| s.to_str().ok()?.to_owned().into()).filter(|w: &String| w.chars().all(|c| c.is_ascii_alphanumeric() || c == ','));
                format!("{name}={}", word.ok_or_else(|| wrong(lua, &format!("set.{name} takes a number, true or false, or a word")))?)
            }
            _ => return Err(wrong(lua, &format!("set.{name} takes a number, true or false, or a word"))),
        };
        asked.borrow_mut().set.push(arg);
        Ok(())
    })?)?;
    look.set("__index", lua.create_function(|lua, _: (Value, Value)| Err::<(), _>(wrong(lua, "options can be set here, not read")))?)?;
    set.set_metatable(Some(look))?;
    globals.set("set", set)?;
    let asked = init.clone();
    globals.set("keymap", lua.create_function(move |lua, (modes, keys, to, options): (Value, Value, Value, Value)| {
        let desc = desc(&options).map_err(|what| wrong(lua, &format!("keymap: {what}")))?;
        if let (Some(modes), Some(keys), Some(function)) = (crate::modes(&modes), text(&keys), to.as_function()) {
            // (Otherwise what the keys stand for without it would come first.)
            asked.borrow_mut().keymaps.push([modes.clone(), keys.clone(), String::new(), String::new()]);
            asked.borrow_mut().functions = true;
            return made.iter().try_for_each(|made| script::add_keymap(lua, made, &modes, &keys, &desc, function));
        }
        // (Nothing, with a desc, is a name for what begins with these keys.)
        let named = !desc.is_empty() && to.as_string().is_some_and(|t| t.as_bytes().is_empty());
        let nothing = desc.is_empty() && matches!(to, Value::Boolean(false));
        let to = text(&to).or_else(|| (named || nothing).then(String::new));
        let (Some(modes), Some(keys), Some(to)) = (crate::modes(&modes), text(&keys), to) else {
            return Err(wrong(lua, "keymap takes the modes (n, i, v), the keys, and what they do: other keys, a command, a function, or false for nothing, as in keymap(\"n\", \"<Space>ff\", \":PickFiles\")"));
        };
        asked.borrow_mut().keymaps.push([modes, keys, to, desc]);
        Ok(())
    })?)?;
    let languages = lua.create_table()?;
    let asked = init.clone();
    languages.set("add", lua.create_function(move |lua, (name, says): (Value, Value)| {
        let new = config::given(&name, &says, language).map_err(|what| wrong(lua, &format!("language.add: {what}")))?;
        asked.borrow_mut().languages.push(new);
        Ok(())
    })?)?;
    globals.set("language", languages)?;
    let lsp = lua.create_table()?;
    let asked = init.clone();
    lsp.set("server", lua.create_function(move |lua, (name, says): (Value, Value)| {
        let new = config::given(&name, &says, server).map_err(|what| wrong(lua, &format!("lsp.server: {what}")))?;
        asked.borrow_mut().servers.push(new);
        Ok(())
    })?)?;
    globals.set("lsp", lsp)?;
    globals.set("executable", lua.create_function(move |lua, name: Value| {
        let name = text(&name).ok_or_else(|| wrong(lua, "executable takes a program's name, as in executable(\"clangd\")"))?;
        Ok(is_program(&name))
    })?)?;
    let plugin = lua.create_table()?;
    let asked = init.clone();
    plugin.set("disable", lua.create_function(move |lua, names: Value| {
        let names = script::names(&names).ok_or_else(|| wrong(lua, "plugin.disable takes the name of a file in plugins without its .lua, as in plugin.disable(\"align\")"))?;
        asked.borrow_mut().disabled.extend(names);
        Ok(())
    })?)?;
    globals.set("plugin", plugin)?;
    let result = code.and_then(|code| code.call::<()>(()));
    // (What was set before an error counts.)
    match treesitter.raw_get("auto_install")? {
        Value::Nil => {}
        Value::Boolean(all) => init.borrow_mut().auto_install = Some(all),
        _ => wrongs.push("init.lua: treesitter.auto_install is true or false".into()),
    }
    if globals.raw_get::<Value>("config")? != Value::Table(table.clone()) {
        wrongs.push("init.lua: config is changed by its parts, as in config.theme = \"day\"".into());
    }
    init.borrow_mut().config = config::changes(&table, config, wrongs);
    result
}

/// Text, if there is any.
fn text(value: &Value) -> Option<String> {
    Some(value.as_string()?.to_str().ok()?.to_owned()).filter(|s| !s.is_empty())
}

/// What `{ desc = "…" }` says, if it is there.
fn desc(options: &Value) -> Result<String, String> {
    if options.is_nil() {
        return Ok(String::new());
    }
    let all = fields(options).ok_or("the options are a table, such as { desc = \"What it does\" }")?;
    match &all[..] {
        [] => Ok(String::new()),
        [(name, value)] if name == "desc" => text(value).ok_or_else(|| "desc says what it does, in a few words".into()),
        _ => Err("there is no other option than desc".into()),
    }
}

/// A table's fields by their names, in the order of those; `None` when it has others, or isn't
/// one.
fn fields(value: &Value) -> Option<Vec<(String, Value)>> {
    let mut all = value.as_table()?.pairs::<Value, Value>().map(|p| p.ok().and_then(|(k, v)| Some((text(&k)?, v)))).collect::<Option<Vec<_>>>()?;
    all.sort_by(|a, b| a.0.cmp(&b.0));
    Some(all)
}

/// A name, or a list of them.
fn strings(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(s) => Some(vec![s.to_str().ok()?.to_owned()]),
        Value::Table(t) => {
            let names: Vec<String> = t.sequence_values::<Value>().map(|v| v.ok().and_then(|v| Some(v.as_string()?.to_str().ok()?.to_owned()))).collect::<Option<_>>()?;
            // (Nothing but the list: `{ cpp = true }` would do nothing, and not say so.)
            (t.pairs::<Value, Value>().count() == names.len()).then_some(names)
        }
        _ => None,
    }
}

/// The modes that keys are for: `"nv"`, or `{ "n", "v" }`.
fn modes(value: &Value) -> Option<String> {
    strings(value).map(|m| m.concat()).filter(|m| !m.is_empty() && m.chars().all(|c| "nivx".contains(c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> bool {
        false
    }

    fn run(code: &[u8], time: Duration, is_program: fn(&str) -> bool) -> (Init, Option<String>) {
        let (init, wrong) = super::run(code, &Json::Null, time, is_program);
        (init, wrong.into_iter().next())
    }

    fn ran(code: &str) -> (Vec<String>, Option<String>) {
        let (init, error) = run(code.as_bytes(), Duration::from_millis(300), none);
        (init.grammars, error)
    }

    #[test]
    fn the_languages_are_asked_for_once_each_in_order() {
        assert_eq!(ran("treesitter.install({ \"cpp\", 'bash' })\ntreesitter.install \"zig\"\ntreesitter.install { 'cpp', 'make' }"), (["cpp", "bash", "zig", "make"].map(String::from).to_vec(), None));
        assert_eq!(ran(""), (vec![], None));
        assert_eq!(ran("treesitter.install {}"), (vec![], None));
        // It is Lua, so a list can be made.
        assert_eq!(ran("local l = {}\nfor n in ('go css'):gmatch('%a+') do table.insert(l, n) end\ntreesitter.install(l)").0, ["go", "css"]);
    }

    #[test]
    fn options_and_keys() {
        let (init, error) = run(b"set.shiftwidth = 4\nset.relativenumber = true\nset.wrap = false\nset.clipboard = 'unnamed'\nkeymap('n', '<Space>ff', ':PickFiles')\nkeymap({ 'n', 'v' }, 'H', '^', { desc = 'To the text' })\nkeymap('n', '<Space>v', '', { desc = 'Verilog' })\nkeymap('n', '<C-h>', false)\nkeymap('n', 'X', function() end)", TIME, none);
        assert_eq!(error, None);
        assert_eq!(init.set, ["shiftwidth=4", "relativenumber", "nowrap", "clipboard=unnamed"]);
        let keymaps = [["n", "<Space>ff", ":PickFiles", ""], ["nv", "H", "^", "To the text"], ["n", "<Space>v", "", "Verilog"], ["n", "<C-h>", "", ""], ["n", "X", "", ""]].map(|m| m.map(String::from));
        assert_eq!((init.keymaps, init.functions), (keymaps.to_vec(), true));
        for bad in ["set.clipboard = 'a b'", "set.wrap = nil", "set.shiftwidth = 1.5", "set['a b'] = 1", "local w = set.wrap", "keymap('z', 'a', 'b')", "keymap('n', 'a')", "keymap('n', '', 'b')", "keymap('n', 'a', true)", "keymap('n', 'a', false, { desc = 'x' })", "keymap('n', '', function() end)", "keymap('n', 'a', '')", "keymap('n', 'a', 'b', 'c')", "keymap('n', 'a', 'b', { desc = 1 })", "keymap('n', 'a', 'b', { silent = true })"] {
            let (init, error) = run(format!("\n{bad}").as_bytes(), TIME, none);
            assert!(init == Init::default() && error.as_deref().is_some_and(|e| e.starts_with("init.lua:2: ")), "{bad}: {error:?}");
        }
    }

    #[test]
    fn plugins_are_disabled() {
        let (init, error) = run(b"plugin.disable('align')\nplugin.disable { 'a', 'b' }\nplugin.disable()", TIME, none);
        assert_eq!(init.disabled, ["align", "a", "b"]);
        assert!(error.unwrap().starts_with("init.lua:3: plugin.disable takes"));
    }

    #[test]
    fn languages_are_added() {
        let (init, error) = run(
            br##"language.add("mylang", { extensions = { "ml1" }, comment = "#", indent = 2, aliases = { ["my.If"] = "keyword", a = "b" },
                grammar = { url = "https://example.org/x", revision = "4f2a9c1", dir = "one" } })
                language.add("other", { indent = "tab", extensions = "o", grammar = { path = "~/src/x" } })
                language.add("rust", {})"##,
            TIME,
            none,
        );
        assert_eq!(error, None);
        let first = Language {
            name: "mylang".into(),
            extensions: vec!["ml1".into()],
            comment: Some("#".into()),
            indent: Some(Indent::Spaces(2)),
            aliases: vec![("a".into(), "b".into()), ("my.if".into(), "keyword".into())],
            grammar: Some(Grammar { place: Place::Git { url: "https://example.org/x".into(), revision: "4f2a9c1".into() }, dir: "one".into() }),
        };
        let second = Language {
            name: "other".into(),
            extensions: vec!["o".into()],
            indent: Some(Indent::Tab),
            grammar: Some(Grammar { place: Place::Path("~/src/x".into()), dir: String::new() }),
            ..Language::default()
        };
        assert_eq!(init.languages, [first, second, Language { name: "rust".into(), ..Language::default() }]);
        for (bad, says) in [
            ("'My Lang', {}", "small letters"),
            ("'../x', {}", "small letters"),
            ("'x'", "comes a table"),
            ("'x', { 'ml1' }", "comes a table"),
            ("'x', { extension = 'a' }", "there is no extension "),
            ("'x', { extensions = 1 }", "extensions is a list"),
            ("'x', { indent = 0 }", "indent is a number"),
            ("'x', { indent = '2' }", "indent is a number"),
            ("'x', { comment = true }", "comment is what"),
            ("'x', { aliases = { 'a' } }", "aliases says"),
            ("'x', { grammar = 'https://example.org' }", "grammar is {"),
            ("'x', { grammar = { url = 'https://example.org' } }", "needs its revision"),
            ("'x', { grammar = { url = 'u', revision = 'r', path = 'p' } }", "grammar is {"),
        ] {
            let (init, error) = run(format!("\nlanguage.add({bad})").as_bytes(), TIME, none);
            assert!(init.languages.is_empty() && error.as_deref().is_some_and(|e| e.starts_with("init.lua:2: language.add: ") && e.contains(says)), "{bad}: {error:?}");
        }
    }

    #[test]
    fn servers_are_added() {
        let (init, error) = run(
            br##"if executable("there") then
                    lsp.server("rust_analyzer", { cmd = { "ra", "-v" }, filetypes = { "rust" }, root_markers = { "Cargo.toml", ".git" }, needs_root = true,
                        settings = { ["rust-analyzer"] = { check = { command = "clippy" }, n = { 1, 2.5, true }, none = {} } },
                        init_options = {}, env = { B = "2", A = "" } })
                end
                if executable("gone") then lsp.server("gone", { cmd = "gone", filetypes = "c" }) end
                lsp.server("clangd", { cmd = "clangd", filetypes = { "c", "cpp" } })"##,
            TIME,
            |name| name == "there",
        );
        assert_eq!(error, None);
        let list = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let first = Server {
            name: "rust_analyzer".into(),
            cmd: list(&["ra", "-v"]),
            filetypes: list(&["rust"]),
            root_markers: list(&["Cargo.toml", ".git"]),
            needs_root: true,
            settings: Some(serde_json::json!({ "rust-analyzer": { "check": { "command": "clippy" }, "n": [1, 2.5, true], "none": [] } })),
            init_options: Some(serde_json::json!([])),
            env: vec![("A".into(), "".into()), ("B".into(), "2".into())],
        };
        assert_eq!(init.servers, [first, Server { name: "clangd".into(), cmd: list(&["clangd"]), filetypes: list(&["c", "cpp"]), ..Server::default() }]);
        for (bad, says) in [
            ("'../x', {}", "letters, digits"),
            ("'x'", "comes a table"),
            ("'x', { filetypes = 'c' }", "needs a cmd"),
            ("'x', { cmd = '', filetypes = 'c' }", "needs a cmd"),
            ("'x', { cmd = 'x' }", "needs filetypes"),
            ("'x', { cmd = { 1 } }", "cmd is a list"),
            ("'x', { root = 'x' }", "there is no root "),
            ("'x', { env = { A = 1 } }", "env is a table"),
            ("'x', { settings = { f = function() end } }", "settings has a function"),
            ("'x', { settings = { 1, a = 2 } }", "settings has a table that is neither"),
            ("'x', { settings = _G }", "settings has"),
            ("'x', { init_options = 1/0 }", "init_options has a number"),
        ] {
            let (init, error) = run(format!("\nlsp.server({bad})").as_bytes(), TIME, none);
            assert!(init.servers.is_empty() && error.as_deref().is_some_and(|e| e.starts_with("init.lua:2: lsp.server: ") && e.contains(says)), "{bad}: {error:?}");
        }
        assert!(run(b"executable()", TIME, none).1.unwrap().starts_with("init.lua:1: executable takes"));
    }

    #[test]
    fn grammars_of_opened_files_can_be_left_out() {
        let ran = |code: &str| run(code.as_bytes(), TIME, none);
        for (code, says) in [("", None), ("treesitter.auto_install = true", Some(true)), ("treesitter.auto_install = false", Some(false))] {
            assert_eq!(ran(code).0.auto_install, says);
        }
        let (init, error) = ran("treesitter.auto_install = false\nnonsense()");
        assert!(init.auto_install == Some(false) && error.unwrap().starts_with("init.lua:2: "));
        assert_eq!(ran("treesitter.auto_install = 1").1.unwrap(), "init.lua: treesitter.auto_install is true or false");
    }

    #[test]
    fn an_error_has_its_line_and_keeps_what_came_before() {
        let (grammars, error) = ran("treesitter.install { 'cpp' }\n\ntreesitter.instal { 'go' }");
        assert_eq!(grammars, ["cpp"]);
        assert_eq!(error.unwrap(), "init.lua:3: attempt to call a nil value (field 'instal')");
        assert!(ran("x = = 1").1.unwrap().starts_with("init.lua:1: "));
        for bad in ["treesitter.install(1)", "treesitter.install({ 'a', 2 })", "treesitter.install({ cpp = true })", "treesitter.install()"] {
            let (grammars, error) = ran(&format!("\n{bad}"));
            assert!(grammars.is_empty() && error.as_deref().is_some_and(|e| e.starts_with("init.lua:2: treesitter.install takes a list")), "{bad}: {error:?}");
        }
    }

    #[test]
    fn it_reaches_nothing_outside() {
        for name in ["io", "os", "require", "package", "debug", "load", "loadfile", "dofile", "coroutine"] {
            assert_eq!(ran(&format!("assert({name} == nil)")).1, None, "{name}");
        }
    }

    #[test]
    fn one_that_never_ends_is_stopped() {
        assert_eq!(ran("treesitter.install 'go'\nwhile true do end"), (vec!["go".into()], Some("init.lua:2: it takes too long, and was stopped".into())));
        // Not even by catching the error.
        assert!(ran("while true do pcall(function() while true do end end) end").1.is_some());
        assert!(ran("local s = 'x'\nwhile true do s = s .. s end").1.unwrap().contains("memory"));
    }

    #[test]
    fn settings_are_read_and_changed_by_their_names() {
        let there = serde_json::json!({ "theme": "night", "explorer": { "width": 240.0, "visible": true }, "font": null, "servers": { "clangd": { "cmd": ["clangd"] } }, "keys": { "normal": {} }, "plugins": { "disabled": [] } });
        let ran = |code: &str| super::run(code.as_bytes(), &there, TIME, none);
        let changed = |code: &str| {
            let (init, wrong) = ran(code);
            assert_eq!(wrong, [""; 0], "{code}");
            Json::Object(init.config)
        };
        assert_eq!(changed("config.explorer.width = 240 config.theme = 'night'"), serde_json::json!({}), "that is what they were");
        assert_eq!(changed("if config.explorer.width == 240 and config.font == nil then config.font = 'Menlo:h12' end"), serde_json::json!({ "font": "Menlo:h12" }));
        // A table says something of what it names, and nothing of the rest.
        assert_eq!(changed("config.explorer = { visible = false }"), serde_json::json!({ "explorer": { "visible": false } }));
        assert_eq!(changed("config.servers.clangd.settings = { a = { 1, 2 } }"), serde_json::json!({ "servers": { "clangd": { "settings": { "a": [1, 2] } } } }));
        assert_eq!(changed("config.keys.normal['<C-h>'] = false config.plugins.disabled = { 'sort' }"), serde_json::json!({ "keys": { "normal": { "<C-h>": false } }, "plugins": { "disabled": ["sort"] } }));
        // What is wrong doesn't keep the rest from counting.
        let (init, wrong) = ran("config.theme = function() end\nconfig.explorer.width = 200\nnonsense()");
        assert_eq!(Json::Object(init.config), serde_json::json!({ "explorer": { "width": 200 } }));
        assert_eq!(wrong, ["init.lua:3: attempt to call a nil value (global 'nonsense')", "init.lua: config.theme has a function, which is no setting"]);
        assert_eq!(ran("config = { theme = 'day' }").1, ["init.lua: config is changed by its parts, as in config.theme = \"day\""]);
        assert!(ran("config.config = config").1[0].contains("too many tables"));
    }
}
