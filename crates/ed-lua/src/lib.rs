//! Eshvi's Lua: `init.lua` (here), and the files of plugins and macros (`script.rs`), which work
//! on the text by `ed` (`ed.rs`). None of it knows the engine: that is behind the trait `Ed`.
//!
//! Lua code gets no files, programs, network or clock. `init.lua` may name languages and
//! servers, which the app then installs or starts; it can't do either itself. All it can ask of
//! the world outside is whether there is a program (`executable`).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{Lua, Value};
use serde_json::Value as Json;

mod ed;
mod sandbox;
mod script;

pub use ed::Ed;
pub use script::{run_code, source, summary, Adds, Macro, Plugin, Run};

use sandbox::{wrong, Sandbox};

/// How long `init.lua` may take.
const TIME: Duration = Duration::from_secs(2);

/// What `init.lua` asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Init {
    /// `treesitter.install`: the languages to have colors for, in order, each once.
    pub grammars: Vec<String>,
    /// `treesitter.auto_install = false`: no others, whatever is opened.
    pub only_listed: bool,
    /// `set.shiftwidth = 4`: an argument of `:set` each (`shiftwidth=4`), in order.
    pub set: Vec<String>,
    /// `keymap("n", "<Space>ff", ":PickFiles")`: modes, keys, and what they stand for.
    pub keymaps: Vec<[String; 4]>,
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

/// Run `init.lua`, or `without` when there is no such file. An error (its line, and what is
/// wrong) leaves what was asked for before it. `is_program` says whether there is a program of a
/// name.
pub fn init(path: &Path, without: &str, is_program: fn(&str) -> bool) -> (Init, Option<String>) {
    match std::fs::read(path) {
        Ok(code) => run(&code, TIME, is_program),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => run(without.as_bytes(), TIME, is_program),
        Err(e) => (Init::default(), Some(format!("init.lua can't be read: {e}"))),
    }
}

fn run(code: &[u8], time: Duration, is_program: fn(&str) -> bool) -> (Init, Option<String>) {
    let init = Rc::new(RefCell::new(Init::default()));
    let result = Sandbox::new("init.lua").map_err(|e| e.to_string()).and_then(|sandbox| {
        let run = |lua: &Lua| evaluate(lua, sandbox.load(code), is_program, &init);
        sandbox.run(Instant::now() + time, run).map_err(|stopped| stopped.text)
    });
    (init.take(), result.err())
}

fn evaluate(lua: &Lua, code: mlua::Result<mlua::Function>, is_program: fn(&str) -> bool, init: &Rc<RefCell<Init>>) -> mlua::Result<()> {
    let globals = lua.globals();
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
        // (Nothing, with a desc, is a name for what begins with these keys.)
        let to = text(&to).or_else(|| (!desc.is_empty() && to.as_string().is_some_and(|t| t.as_bytes().is_empty())).then(String::new));
        let (Some(modes), Some(keys), Some(to)) = (crate::modes(&modes), text(&keys), to) else {
            return Err(wrong(lua, "keymap takes the modes (n, i, v), the keys, and what they do, as in keymap(\"n\", \"<Space>ff\", \":PickFiles\")"));
        };
        asked.borrow_mut().keymaps.push([modes, keys, to, desc]);
        Ok(())
    })?)?;
    let language = lua.create_table()?;
    let asked = init.clone();
    language.set("add", lua.create_function(move |lua, (name, says): (Value, Value)| {
        let new = added(&name, &says).map_err(|what| wrong(lua, &format!("language.add: {what}")))?;
        asked.borrow_mut().languages.push(new);
        Ok(())
    })?)?;
    globals.set("language", language)?;
    let lsp = lua.create_table()?;
    let asked = init.clone();
    lsp.set("server", lua.create_function(move |lua, (name, says): (Value, Value)| {
        let new = server(&name, &says).map_err(|what| wrong(lua, &format!("lsp.server: {what}")))?;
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
        Value::Boolean(all) => init.borrow_mut().only_listed = !all,
        _ => return result.and(Err(mlua::Error::runtime("init.lua: treesitter.auto_install is true or false"))),
    }
    result
}

/// What `language.add` was given, or what is wrong with it.
fn added(name: &Value, says: &Value) -> Result<Language, String> {
    let name = text(name).filter(|n| n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')).ok_or("a language's name has small letters, digits and _, as in language.add(\"mylang\", { extensions = { \"ml1\" } })")?;
    let mut new = Language { name, ..Language::default() };
    for (key, value) in fields(says).ok_or("after the name comes a table, such as { extensions = { \"ml1\" }, comment = \"#\" }")? {
        match key.as_str() {
            "extensions" => new.extensions = strings(&value).ok_or("extensions is a list, such as { \"ml1\" }")?,
            "comment" => new.comment = Some(text(&value).ok_or("comment is what a comment starts with, such as \"#\"")?),
            "indent" => {
                new.indent = Some(match &value {
                    Value::Integer(n @ 1..=16) => Indent::Spaces(*n as u32),
                    v if text(v).as_deref() == Some("tab") => Indent::Tab,
                    _ => return Err("indent is a number of spaces from 1 to 16, or \"tab\"".into()),
                });
            }
            "aliases" => {
                let wrong = "aliases says what the grammar's names are here, such as { conditional = \"keyword\" }";
                let all: Option<Vec<_>> = fields(&value).ok_or(wrong)?.into_iter().map(|(theirs, ours)| Some((theirs.to_ascii_lowercase(), text(&ours)?))).collect();
                new.aliases = all.ok_or(wrong)?;
            }
            "grammar" => new.grammar = Some(grammar(&value)?),
            _ => return Err(format!("there is no {key} (but extensions, comment, indent, aliases and grammar)")),
        }
    }
    Ok(new)
}

fn grammar(value: &Value) -> Result<Grammar, String> {
    let wrong = "grammar is { url = \"https://…\", revision = \"4f2a9c1\" } or { path = \"~/…\" }, and can have a dir";
    let (mut url, mut revision, mut path, mut dir) = (None, None, None, String::new());
    for (key, value) in fields(value).ok_or(wrong)? {
        let value = text(&value).ok_or(wrong)?;
        match key.as_str() {
            "url" => url = Some(value),
            "revision" => revision = Some(value),
            "path" => path = Some(value),
            "dir" => dir = value,
            _ => return Err(wrong.into()),
        }
    }
    let place = match (url, revision, path) {
        (Some(url), Some(revision), None) => Place::Git { url, revision },
        (Some(_), None, None) => return Err("a grammar with a url needs its revision, such as \"4f2a9c1\": the commit to take".into()),
        (None, None, Some(path)) => Place::Path(path),
        _ => return Err(wrong.into()),
    };
    Ok(Grammar { place, dir })
}

/// What `lsp.server` was given, or what is wrong with it.
fn server(name: &Value, says: &Value) -> Result<Server, String> {
    // (Its log is a file of this name.)
    let name = text(name).filter(|n| !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)));
    let name = name.ok_or("a server's name has letters, digits, _, - and ., as in lsp.server(\"clangd\", { cmd = { \"clangd\" }, filetypes = { \"c\" } })")?;
    let mut new = Server { name, ..Server::default() };
    for (key, value) in fields(says).ok_or("after the name comes a table, such as { cmd = { \"clangd\" }, filetypes = { \"c\" } }")? {
        match key.as_str() {
            "cmd" => new.cmd = strings(&value).ok_or("cmd is a list of the program and its arguments, such as { \"clangd\", \"--log=error\" }")?,
            "filetypes" => new.filetypes = strings(&value).ok_or("filetypes is a list of languages, such as { \"c\", \"cpp\" }")?,
            "root_markers" => new.root_markers = strings(&value).ok_or("root_markers is a list of files that a project's folder has, such as { \"Cargo.toml\", \".git\" }")?,
            "needs_root" => new.needs_root = value.as_boolean().ok_or("needs_root is true or false")?,
            "settings" => new.settings = Some(json(&value, 0).map_err(|e| format!("settings {e}"))?),
            "init_options" => new.init_options = Some(json(&value, 0).map_err(|e| format!("init_options {e}"))?),
            "env" => {
                let wrong = "env is a table of names and texts, such as { RUST_LOG = \"error\" }";
                new.env = fields(&value).ok_or(wrong)?.into_iter().map(|(k, v)| Some((k, v.as_string()?.to_str().ok()?.to_owned()))).collect::<Option<_>>().ok_or(wrong)?;
            }
            _ => return Err(format!("there is no {key} (but cmd, filetypes, root_markers, needs_root, settings, init_options and env)")),
        }
    }
    if new.cmd.first().is_none_or(|c| c.is_empty()) {
        return Err("it needs a cmd: the program to run, such as { \"clangd\" }".into());
    }
    if new.filetypes.is_empty() {
        return Err("it needs filetypes: the languages it is for, such as { \"c\", \"cpp\" }".into());
    }
    Ok(new)
}

/// A value in JSON. (An empty table is an empty list, as it is in Neovim.)
fn json(value: &Value, depth: usize) -> Result<Json, String> {
    if depth > 50 {
        return Err("has too many tables in each other".into());
    }
    match value {
        Value::Boolean(b) => Ok((*b).into()),
        Value::Integer(n) => Ok((*n).into()),
        Value::Number(n) => serde_json::Number::from_f64(*n).map(Json::Number).ok_or_else(|| "has a number that isn't one".into()),
        Value::String(s) => s.to_str().map(|s| s.to_owned().into()).map_err(|_| "has text that isn't UTF-8".into()),
        Value::Table(t) if t.pairs::<Value, Value>().count() == t.raw_len() => {
            t.sequence_values::<Value>().map(|v| json(&v.map_err(|e| e.to_string())?, depth + 1)).collect::<Result<_, _>>().map(Json::Array)
        }
        Value::Table(_) => {
            let all = fields(value).ok_or("has a table that is neither a list nor all names")?;
            all.into_iter().map(|(k, v)| Ok((k, json(&v, depth + 1)?))).collect::<Result<_, String>>().map(Json::Object)
        }
        other => Err(format!("has a {}, which a server can't be sent", other.type_name())),
    }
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
        let (init, error) = run(b"set.shiftwidth = 4\nset.relativenumber = true\nset.wrap = false\nset.clipboard = 'unnamed'\nkeymap('n', '<Space>ff', ':PickFiles')\nkeymap({ 'n', 'v' }, 'H', '^', { desc = 'To the text' })\nkeymap('n', '<Space>v', '', { desc = 'Verilog' })", TIME, none);
        assert_eq!(error, None);
        assert_eq!(init.set, ["shiftwidth=4", "relativenumber", "nowrap", "clipboard=unnamed"]);
        let keymaps = [["n", "<Space>ff", ":PickFiles", ""], ["nv", "H", "^", "To the text"], ["n", "<Space>v", "", "Verilog"]].map(|m| m.map(String::from));
        assert_eq!(init.keymaps, keymaps);
        for bad in ["set.clipboard = 'a b'", "set.wrap = nil", "set.shiftwidth = 1.5", "set['a b'] = 1", "local w = set.wrap", "keymap('z', 'a', 'b')", "keymap('n', 'a')", "keymap('n', '', 'b')", "keymap('n', 'a', function() end)", "keymap('n', 'a', '')", "keymap('n', 'a', 'b', 'c')", "keymap('n', 'a', 'b', { desc = 1 })", "keymap('n', 'a', 'b', { silent = true })"] {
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
        assert!(!ran("").0.only_listed && !ran("treesitter.auto_install = true").0.only_listed);
        assert!(ran("treesitter.auto_install = false").0.only_listed);
        let (init, error) = ran("treesitter.auto_install = false\nnonsense()");
        assert!(init.only_listed && error.unwrap().starts_with("init.lua:2: "));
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
    fn there_need_be_no_file() {
        let gone = Path::new("/no/such/init.lua");
        assert_eq!(init(gone, "", none), (Init::default(), None));
        assert_eq!(init(gone, "treesitter.install 'go'", none).0.grammars, ["go"], "what is said without one");
        assert!(init(&std::env::temp_dir(), "", none).1.unwrap().contains("can't be read"));
    }
}
