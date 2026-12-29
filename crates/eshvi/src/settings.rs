//! The settings: `config.toml`, and `init.lua` after it, which has the same ones by the same
//! names and changes them with conditions and functions. Each is looked at by itself, so that one
//! that is wrong is said, with its line, and all others count.

use std::collections::HashMap;

use ed_engine::{Options, Setting};
use ed_lua::{Fields, Init};
use ed_proto::{Keymap, Server};
use serde_json::{json, Value as Json};
use toml::de::{DeTable, DeValue};

use crate::config::{with_theme, Config, Editor};
use crate::folders::Folders;

/// The language servers there are without a word about them.
const SERVERS: &str = include_str!("../servers.toml");

/// The parts of `config.toml` that aren't the window's (`Config`).
const OTHERS: [&str; 5] = ["keys", "languages", "grammars", "servers", "plugins"];

const MODES: [(&str, &str); 3] = [("normal", "n"), ("visual", "v"), ("insert", "i")];

/// Those of `[editor]` that were at the top of the file once. They are still read there.
const MOVED: [&str; 4] = ["cursor_blink", "smooth_scroll", "scrollbar", "split_bar"];

/// What is in the files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    toml: String,
    init: String,
    /// Those that can't be read, and why.
    unread: Vec<String>,
}

impl Files {
    pub fn read(folders: &Folders) -> Files {
        let mut unread = Vec::new();
        let mut read = |path: std::path::PathBuf| match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                unread.push(format!("{} can't be read: {e}", path.display()));
                String::new()
            }
        };
        let (toml, init) = (read(folders.config_toml()), read(folders.init_lua()));
        Files { toml, init, unread }
    }

    /// The theme that `init.lua` has instead, if this one is in `config.toml`.
    pub fn theme_instead(&self, of: &str) -> Option<String> {
        if self.init.is_empty() {
            return None;
        }
        let read = Settings::of(&Files { toml: with_theme(&self.toml, of), ..self.clone() });
        Some(read.settings.config.theme).filter(|theme| theme != of && !read.broken)
    }
}

/// What they say, with all that there is without a word.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// The window's.
    pub config: Config,
    /// The arguments of `:set`, one for each option.
    pub set: Vec<String>,
    pub keymaps: Vec<Keymap>,
    pub servers: Vec<Server>,
    /// The languages that are the user's own, or are said something about.
    pub languages: Vec<ed_lua::Language>,
    /// The languages to have a grammar for at once.
    pub grammars: Vec<String>,
    /// The others get theirs when a file needs it.
    pub auto_install: bool,
    /// The plugins that aren't used.
    pub disabled: Vec<String>,
    /// What plugins may run.
    pub programs: Vec<String>,
    /// `init.lua` with the settings it was given, if keys run functions in it.
    pub init: Option<(String, Json)>,
}

/// Settings, and what is wrong with the files.
pub struct Read {
    pub settings: Settings,
    pub wrong: Vec<String>,
    /// `config.toml` isn't TOML, or a file can't be read: there can be anything missing.
    pub broken: bool,
}

impl Settings {
    pub fn of(files: &Files) -> Read {
        // (The tests don't run the servers of this machine.)
        read(files, |name| ed_engine::program(name).is_some(), |name| !cfg!(test) && ed_engine::program(name).is_some())
    }
}

/// `is_program` is for what `init.lua` asks, `has` for the servers that Eshvi knows.
fn read(files: &Files, is_program: fn(&str) -> bool, has: fn(&str) -> bool) -> Read {
    let Toml { mut tree, mut lines, wrong } = parse(&files.toml);
    let broken = !wrong.is_empty() || !files.unread.is_empty();
    // (All that is wrong after the first can come from that.)
    let no_toml = wrong.into_iter().next().map(|w| format!("config.toml:{w}"));
    let mut wrong = Vec::new();
    let mut all = defaults();
    for name in MOVED {
        if let Some(value) = tree.remove(name) {
            if let Json::Object(editor) = tree.entry("editor").or_insert_with(|| json!({})) {
                if !editor.contains_key(name) {
                    editor.insert(name.into(), value);
                    lines.insert(vec!["editor".into(), name.into()], lines[&vec![name.to_owned()]]);
                }
            }
        }
    }
    let line = |at: &[String]| match (1..=at.len()).rev().find_map(|n| lines.get(&at[..n])) {
        Some(line) => format!("config.toml:{line}"),
        None => "config.toml".into(),
    };
    take(tree, &mut all, |at, why| wrong.push(format!("{}: {}: {why}", line(at), at.join("."))));
    if no_toml.is_some() {
        wrong = no_toml.into_iter().collect();
    }
    wrong.splice(..0, files.unread.iter().cloned());

    let given = Json::Object(all.clone());
    let (init, more) = if files.init.is_empty() { (Init::default(), Vec::new()) } else { ed_lua::init(files.init.as_bytes(), &given, is_program) };
    wrong.extend(more);
    let part = |all: &Fields, name: &str| all.get(name).and_then(Json::as_object).cloned().unwrap_or_default();
    let changed = init.config.clone();
    // What is wrong with one as a whole, and whose mistake that is.
    let whole = |table: &str, name: &str, why: String| match part(&changed, table).contains_key(name) {
        true => format!("init.lua: config.{table}.{name}: {why}"),
        false => format!("{}: {table}.{name}: {why}", line(&[table.into(), name.into()])),
    };
    take(init.config, &mut all, |at, why| wrong.push(format!("init.lua: config.{}: {why}", at.join("."))));

    let mut options = Options::default();
    for (name, is) in Options::default().all() {
        // (They were looked at already.)
        let _ = option(&is, &all["editor"][name]).and_then(|is| options.set(&is.arg(name)));
    }
    for arg in init.set {
        if let Err(why) = options.set(&arg) {
            wrong.push(format!("init.lua: {why}"));
        }
    }
    let set = options.all().into_iter().map(|(name, is)| is.arg(name)).collect();
    let mut keymaps = Vec::new();
    let keys = part(&all, "keys");
    for (mode, letter) in MODES {
        keymaps.extend(part(&keys, mode).iter().filter_map(|(k, v)| keymap(letter, k, v).ok()));
    }
    keymaps.extend(init.keymaps.into_iter().map(|[modes, keys, to, desc]| Keymap { modes, keys, to, desc }));

    let mut languages: Vec<ed_lua::Language> = Vec::new();
    for (name, says) in part(&all, "languages") {
        match ed_lua::language(&name, &says) {
            Ok(language) => languages.push(language),
            Err(why) => wrong.push(whole("languages", &name, why)),
        }
    }
    languages.extend(init.languages);

    let known = known_servers();
    let mut servers: Vec<ed_lua::Server> = Vec::new();
    for (name, mut says) in part(&all, "servers") {
        let own = known.get(&name).is_some_and(|k| k["cmd"] == says["cmd"]);
        if let Json::Object(says) = &mut says {
            if says.remove("enabled") == Some(false.into()) {
                continue;
            }
        }
        if own && !says["cmd"][0].as_str().is_some_and(has) {
            continue;
        }
        match ed_lua::server(&name, &says) {
            Ok(server) => servers.push(server),
            Err(why) => wrong.push(whole("servers", &name, why)),
        }
    }
    for server in init.servers {
        servers.retain(|s| s.name != server.name);
        servers.push(server);
    }

    let names = |value: &Json| texts(value).unwrap_or_default();
    let mut grammars = names(&all["grammars"]["install"]);
    grammars.extend(init.grammars);
    let mut disabled = names(&all["plugins"]["disabled"]);
    disabled.extend(init.disabled);
    let settings = Settings {
        config: window(&all).unwrap_or_default(),
        set,
        keymaps,
        servers: servers.into_iter().map(server).collect(),
        languages,
        grammars,
        auto_install: init.auto_install.unwrap_or(all["grammars"]["auto_install"] == true),
        disabled,
        programs: names(&all["plugins"]["programs"]),
        init: init.functions.then(|| (files.init.clone(), given)),
    };
    Read { settings, wrong, broken }
}

fn server(server: ed_lua::Server) -> Server {
    let ed_lua::Server { name, cmd, filetypes, root_markers, needs_root, settings, init_options, env } = server;
    let json = |value: Option<_>| value.map_or(String::new(), |v| format!("{v}"));
    Server { name, cmd, filetypes, root_markers, needs_root, settings: json(settings), init_options: json(init_options), env }
}

fn known_servers() -> Fields {
    parse(SERVERS).tree
}

/// All settings as they are without a word.
fn defaults() -> Fields {
    let Ok(Json::Object(mut all)) = serde_json::to_value(Config::default()) else { unreachable!("a table of settings") };
    if let Some(Json::Object(editor)) = all.get_mut("editor") {
        for (name, is) in Options::default().all() {
            let value = match is {
                Setting::Flag(on) => on.into(),
                Setting::Number(n) => n.into(),
                Setting::Word(word) => word.into(),
            };
            editor.insert(name.into(), value);
        }
    }
    let modes: Fields = MODES.iter().map(|(mode, _)| ((*mode).to_owned(), json!({}))).collect();
    for (name, value) in [("keys", modes.into()), ("languages", json!({})), ("grammars", json!({ "install": [], "auto_install": true })), ("servers", known_servers().into()), ("plugins", json!({ "disabled": [], "programs": [] }))] {
        all.insert(name.into(), value);
    }
    all
}

/// The window's part of all settings, or of some.
fn window(all: &Fields) -> Result<Config, serde_json::Error> {
    let mut all = all.clone();
    OTHERS.iter().for_each(|other| drop(all.remove(*other)));
    if let Some(Json::Object(editor)) = all.get_mut("editor") {
        editor.retain(|name, _| Editor::has(name));
    }
    serde_json::from_value(all.into())
}

/// Put what is right of `new` into `all`, and say what isn't: where, and why.
fn take(new: Fields, all: &mut Fields, mut wrong: impl FnMut(&[String], String)) {
    /// How many names a setting has. What is below that is one with it.
    fn names(at: &[String]) -> usize {
        match at.first().map(String::as_str) {
            Some("keys" | "languages" | "servers") => 3,
            Some("agent") if at.get(1).is_some_and(|a| a == "commands") => 3,
            _ => 2,
        }
    }
    let mut left: Vec<(Vec<String>, Json)> = new.into_iter().map(|(name, value)| (vec![name], value)).collect();
    left.reverse();
    while let Some((at, value)) = left.pop() {
        match value {
            Json::Object(parts) if at.len() < names(&at) => {
                left.extend(parts.into_iter().map(|(name, value)| ([&at[..], &[name]].concat(), value)).collect::<Vec<_>>().into_iter().rev());
            }
            value => match check(&at, &value) {
                Ok(()) => put(all, &at, value),
                Err(why) => wrong(&at, why),
            },
        }
    }
}

const UNKNOWN: &str = "there is no such setting";

fn check(at: &[String], value: &Json) -> Result<(), String> {
    let names: Vec<&str> = at.iter().map(String::as_str).collect();
    let one = |name: &str| json!({ name: value });
    match names[..] {
        ["keys" | "languages" | "servers" | "grammars" | "plugins" | "editor"] | ["languages" | "servers", _] => Err("it is a table of settings".into()),
        ["keys", mode] | ["keys", mode, _] if !MODES.iter().any(|(m, _)| *m == mode) => Err("there are keys.normal, keys.visual and keys.insert".into()),
        ["keys", _] => Err("it is a table of keys".into()),
        ["keys", _, keys] => keymap("n", keys, value).map(drop),
        ["languages", name, field] => ed_lua::language(name, &one(field)).map(drop),
        ["servers", _, "enabled"] | ["grammars", "auto_install"] => value.as_bool().map(drop).ok_or("it is true or false".into()),
        ["servers", name, field] => {
            let mut says = json!({ "cmd": ["x"], "filetypes": ["x"] });
            says[field] = value.clone();
            ed_lua::server(name, &says).map(drop)
        }
        ["grammars", "install"] | ["plugins", "disabled" | "programs"] => texts(value).map(drop).ok_or("it is a list of names".into()),
        ["grammars" | "plugins", _] => Err(UNKNOWN.into()),
        ["editor", name] if !Editor::has(name) => {
            let all = Options::default().all();
            let (_, is) = all.iter().find(|(n, _)| *n == name).ok_or(UNKNOWN)?;
            Options::default().set(&option(is, value)?.arg(name)).map(drop)
        }
        _ => {
            let mut alone = Fields::new();
            put(&mut alone, at, value.clone());
            window(&alone).map(drop).map_err(|e| said(&e.to_string()))
        }
    }
}

/// What serde says, in words that are fit for a user.
fn said(error: &str) -> String {
    if error.starts_with("unknown field") {
        return UNKNOWN.into();
    }
    let kinds = [("a boolean", "true or false"), ("f32", "a number"), ("u32", "a whole number"), ("usize", "a whole number"), ("a sequence", "a list")];
    let (is, expected) = error.split_once(", expected ").unwrap_or((error, ""));
    match kinds.iter().find(|(kind, _)| *kind == expected) {
        Some((_, kind)) => format!("it is {kind}"),
        None if expected.starts_with("struct ") || expected == "a map" => "it is a table of settings".into(),
        None if is.starts_with("unknown variant") => format!("it is {}", expected.replace('`', "\"")),
        None if expected.is_empty() => is.into(),
        None => format!("it is {expected}"),
    }
}

/// An option with this value.
fn option(is: &Setting, value: &Json) -> Result<Setting, String> {
    match is {
        Setting::Flag(_) => value.as_bool().map(Setting::Flag).ok_or("it is true or false".into()),
        Setting::Number(_) => value.as_u64().and_then(|n| u32::try_from(n).ok()).map(Setting::Number).ok_or("it is a whole number".into()),
        Setting::Word(_) => value.as_str().map(|w| Setting::Word(w.into())).ok_or("it is a word".into()),
    }
}

/// What keys stand for: `":PickFiles"`, `{ keys = "yyp", desc = "Double the line" }`, a name for
/// those that begin so (`{ desc = "Design" }`), or `false` for nothing.
fn keymap(modes: &str, keys: &str, value: &Json) -> Result<Keymap, String> {
    let wrong = || String::from("it is what the keys do, such as \":PickFiles\", { keys = \"yyp\", desc = \"Double the line\" }, or false for nothing");
    let text = |value: &Json| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let mut new = Keymap { modes: modes.into(), keys: keys.into(), ..Keymap::default() };
    match value {
        Json::Bool(false) => {}
        Json::Object(parts) if !parts.is_empty() => {
            for (name, value) in parts {
                let part = match name.as_str() {
                    "keys" => &mut new.to,
                    "desc" => &mut new.desc,
                    _ => return Err(wrong()),
                };
                *part = text(value).ok_or_else(wrong)?;
            }
        }
        value => new.to = text(value).ok_or_else(wrong)?,
    }
    if keys.is_empty() { Err("there are no keys".into()) } else { Ok(new) }
}

/// A list of names, or one.
fn texts(value: &Json) -> Option<Vec<String>> {
    match value {
        Json::String(one) => Some(vec![one.clone()]),
        Json::Array(all) => all.iter().map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => None,
    }
}

fn put(all: &mut Fields, at: &[String], value: Json) {
    fn merge(old: &mut Json, new: Json) {
        match (old, new) {
            (Json::Object(old), Json::Object(new)) => new.into_iter().for_each(|(name, value)| merge(old.entry(name).or_insert(Json::Null), value)),
            (old, new) => *old = new,
        }
    }
    let Some((last, tables)) = at.split_last() else { return };
    let mut all = all;
    for name in tables {
        let old = all.entry(name.clone()).or_insert(Json::Null);
        if !old.is_object() {
            *old = json!({});
        }
        let Json::Object(old) = old else { return };
        all = old;
    }
    let old = all.entry(last.clone()).or_insert(Json::Null);
    // (What isn't said of a server's own settings is as it was. Anything else is one thing.)
    if tables.first().is_some_and(|t| t == "servers") { merge(old, value) } else { *old = value }
}

/// A file in TOML, as far as it is that.
struct Toml {
    tree: Fields,
    /// The lines that its names are in.
    lines: HashMap<Vec<String>, usize>,
    /// `3: what is wrong there`
    wrong: Vec<String>,
}

fn parse(text: &str) -> Toml {
    fn value(is: &DeValue, at: &mut Vec<String>, names: &mut Vec<(Vec<String>, usize)>) -> Json {
        match is {
            DeValue::String(s) => (**s).into(),
            DeValue::Integer(n) => i64::from_str_radix(&n.as_str().replace('_', ""), n.radix()).map_or(Json::Null, Json::from),
            DeValue::Float(n) => n.as_str().replace('_', "").parse::<f64>().map_or(Json::Null, Json::from),
            DeValue::Boolean(b) => (*b).into(),
            DeValue::Datetime(d) => d.to_string().into(),
            DeValue::Array(all) => all.iter().map(|v| value(v.get_ref(), at, &mut Vec::new())).collect(),
            DeValue::Table(all) => table(all, at, names).into(),
        }
    }
    fn table(all: &DeTable, at: &mut Vec<String>, names: &mut Vec<(Vec<String>, usize)>) -> Fields {
        let mut new = Fields::new();
        for (name, is) in all.iter() {
            at.push(name.get_ref().to_string());
            names.push((at.clone(), name.span().start));
            let value = value(is.get_ref(), at, names);
            new.insert(at.pop().expect("it was put there"), value);
        }
        new
    }
    let line = |at: usize| text.as_bytes()[..at.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1;
    let (all, errors) = DeTable::parse_recoverable(text);
    let mut names = Vec::new();
    let tree = table(all.get_ref(), &mut Vec::new(), &mut names);
    let wrong = errors.iter().map(|e| format!("{}: {}", e.span().map_or(1, |s| line(s.start)), e.message().replace('\n', " "))).collect();
    Toml { tree, lines: names.into_iter().map(|(name, at)| (name, line(at))).collect(), wrong }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NEW;

    fn all(toml: &str, init: &str) -> Read {
        read(&Files { toml: toml.into(), init: init.into(), ..Files::default() }, |name| name == "fish", |name| ["clangd", "pylsp"].contains(&name))
    }

    /// Settings with nothing wrong.
    #[track_caller]
    fn right(toml: &str, init: &str) -> Settings {
        let read = all(toml, init);
        assert_eq!(read.wrong, [""; 0]);
        read.settings
    }

    fn wrong(toml: &str, init: &str) -> Vec<String> {
        all(toml, init).wrong
    }

    fn names(settings: &Settings) -> Vec<&str> {
        settings.servers.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn a_new_file_says_what_there_is_without_it() {
        let without = right("", "");
        assert_eq!(right(NEW, ""), without);
        assert_eq!((without.config.clone(), without.auto_install), (Config::default(), true));
        assert_eq!(names(&without), ["clangd", "pylsp"]);
        // Also what is commented out is right, and either what there is or an example.
        let is = |line: &str| line.starts_with('[') || line.split_once(" = ").is_some_and(|(name, _)| name.starts_with('"') || !name.contains(' '));
        let in_use: String = NEW.lines().map(|l| l.strip_prefix("# ").filter(|l| is(l)).unwrap_or(l)).flat_map(|l| [l, "\n"]).collect();
        right(&in_use, "");
        let examples = ["font", "ui_font", "explorer.font_size", "preview.font_size", "terminal.font", "terminal.shell", "agent.font", "agent.commands", "plugins.disabled", "plugins.programs", "grammars.install"];
        let there = defaults();
        let mut said = std::collections::HashSet::new();
        for (table, value) in parse(&in_use).tree {
            let parts = match value {
                Json::Object(parts) => parts.into_iter().map(|(name, value)| (format!("{table}.{name}"), there[&table][&name].clone(), value)).collect(),
                value => vec![(table.clone(), there[&table].clone(), value)],
            };
            for (name, is, value) in parts {
                said.insert(name.clone());
                if !examples.contains(&&*name) && !["keys", "languages", "servers"].contains(&&*table) {
                    let same = is == value || is.as_f64().is_some_and(|n| Some(n) == value.as_f64());
                    assert!(same, "{name} is {is}, not {value}");
                }
            }
        }
        // And nothing is left out.
        for (table, value) in there {
            let parts = match value {
                Json::Object(parts) => parts.into_iter().map(|(name, _)| format!("{table}.{name}")).collect(),
                _ => vec![table.clone()],
            };
            for name in parts {
                assert!(said.contains(&name) || ["keys", "servers"].contains(&&*table), "{name} isn't in the file");
            }
        }
    }

    #[test]
    fn options_and_keys_are_in_the_file() {
        let s = right("[editor]\nnumber = false\ntabstop = 3\nscrollbar = \"never\"\n[keys.normal]\nQ = \":PickFiles\"\ngd = false\n\"<Space>d\" = { desc = \"Design\" }\n[keys.visual]\nY = { keys = \"\\\"+y\", desc = \"Copy\" }", "");
        assert!(s.set.contains(&"nonumber".to_owned()) && s.set.contains(&"tabstop=3".to_owned()) && s.set.contains(&"wrap".to_owned()), "{:?}", s.set);
        assert_eq!(s.config.editor.scrollbar, ui::scrollbar::Mode::Never);
        let key = |modes: &str, keys: &str, to: &str, desc: &str| Keymap { modes: modes.into(), keys: keys.into(), to: to.into(), desc: desc.into() };
        let mut keys = s.keymaps;
        keys.sort_by(|a, b| a.keys.cmp(&b.keys));
        assert_eq!(keys, [key("n", "<Space>d", "", "Design"), key("n", "Q", ":PickFiles", ""), key("v", "Y", "\"+y", "Copy"), key("n", "gd", "", "")]);
    }

    #[test]
    fn names_that_moved_are_still_read() {
        let s = right("cursor_blink = false\nscrollbar = \"always\"\n[editor]\nscrollbar = \"never\"", "");
        assert_eq!((s.config.editor.cursor_blink, s.config.editor.scrollbar), (false, ui::scrollbar::Mode::Never));
        assert_eq!(wrong("\nsmooth_scroll = 1", ""), ["config.toml:2: editor.smooth_scroll: it is true or false"]);
    }

    #[test]
    fn a_mistake_is_said_with_its_line_and_the_rest_counts() {
        let toml = "theme = \"day\"\nthem = 1\nfont = 3\n[editor]\ntabstop = \"x\"\nnowrap = true\nwrap = false\n[explorer]\nwidth = \"wide\"\nnesting = false\n[outline]\nsort = \"size\"\n[keys.normal]\nQ = 1\nX = \":q\"\n[keys.command]\nX = \":q\"\n[servers.zls]\ncmd = [\"zls\"]\n[languages.c]\nindent = 2\ncolour = 1\n[grammars]\ninstall = 1\nauto = 1\n";
        let read = all(toml, "");
        let lines: Vec<&str> = read.wrong.iter().map(|w| w.split(": ").take(2).last().unwrap()).collect();
        for (line, name) in [(2, "them"), (3, "font"), (5, "editor.tabstop"), (6, "editor.nowrap"), (9, "explorer.width"), (12, "outline.sort"), (14, "keys.normal.Q"), (17, "keys.command.X"), (18, "servers.zls"), (22, "languages.c.colour"), (24, "grammars.install"), (25, "grammars.auto")] {
            assert!(read.wrong.iter().any(|w| w.starts_with(&format!("config.toml:{line}: {name}: "))), "{line} {name}: {:#?}", read.wrong);
        }
        assert_eq!(lines.len(), 12, "{:#?}", read.wrong);
        let s = read.settings;
        assert!(!read.broken && s.config.theme == "day" && !s.config.explorer.nesting && s.set.contains(&"nowrap".to_owned()));
        assert_eq!((s.keymaps.len(), s.languages.len(), s.config.outline.sort), (1, 1, ui::tree_view::Sort::Position));
        // What isn't TOML says so.
        let read = all("theme = \"day\"\nfont = = 1\n", "");
        assert!(read.broken && read.wrong[0].starts_with("config.toml:2: "), "{:?}", read.wrong);
    }

    #[test]
    fn init_lua_comes_after_the_file_and_has_its_settings() {
        let toml = "theme = \"day\"\n[terminal]\nscrollback = 5\n[editor]\ntabstop = 3\n[grammars]\nauto_install = false\ninstall = [\"cpp\"]\n[keys.normal]\nQ = \":q\"\n[plugins]\ndisabled = \"sort\"";
        let s = right(toml, "if config.theme == 'day' and executable('fish') then config.terminal.shell = 'fish' end\nconfig.editor.tabstop = config.editor.tabstop + 1\nset.wrap = false\nkeymap('n', 'Q', ':vs')\ntreesitter.install { 'bash' }\nplugin.disable('align')");
        assert_eq!((s.config.theme.as_str(), s.config.terminal.shell.as_deref(), s.config.terminal.scrollback), ("day", Some("fish"), 5));
        let at = |arg: &str| s.set.iter().rposition(|a| a == arg);
        assert!(at("tabstop=4").is_some() && at("nowrap") > at("wrap"), "{:?}", s.set);
        assert_eq!(s.keymaps.iter().map(|k| k.to.as_str()).collect::<Vec<_>>(), [":q", ":vs"]);
        assert_eq!((s.grammars, s.auto_install, s.disabled, s.init), (vec!["cpp".to_owned(), "bash".into()], false, vec!["sort".to_owned(), "align".into()], None));
        // Its code goes to the engine only for the functions in it.
        let s = right(toml, "keymap('n', 'Q', function(ed) ed.message('x') end)");
        assert!(s.init.is_some_and(|(code, given)| code.contains("function") && given["theme"] == "day"));
        // Its mistakes are said too, and aren't the file's.
        assert_eq!(wrong("", "config.theme = 3\nconfig.explorer.wide = 1\nset.nonsense = 1").len(), 3);
        assert!(!all("", "x = = 1").broken);
    }

    #[test]
    fn what_both_files_say_of_one_thing() {
        // Each option is set once.
        let s = right("[editor]\ntabstop = 3", "set.tabstop = 5\nset.nowrap = true");
        assert_eq!(s.set.iter().filter(|a| a.starts_with("tabstop") || a.ends_with("wrap")).collect::<Vec<_>>(), ["nowrap", "tabstop=5"]);
        // Another grammar is instead of the one there was.
        let toml = "[languages.mylang]\ncomment = \"#\"\ngrammar = { url = \"https://x/y\", revision = \"4f2a9c1\" }";
        let s = right(toml, "config.languages.mylang.grammar = { path = '~/dev/mylang' }");
        assert_eq!((s.languages[0].comment.as_deref(), &s.languages[0].grammar.as_ref().unwrap().place), (Some("#"), &ed_lua::Place::Path("~/dev/mylang".into())));
        let s = right(toml, "config.languages.mylang.grammar.url = 'https://x/z'");
        assert_eq!(s.languages[0].grammar.as_ref().unwrap().place, ed_lua::Place::Git { url: "https://x/z".into(), revision: "4f2a9c1".into() });
        // Lua's `/` makes 4.0 of 8 and 2.
        let s = right("", "config.editor.shiftwidth = config.editor.tabstop / 2\nset.tabstop = 6 / 2\nconfig.terminal.scrollback = config.terminal.scrollback / 2");
        assert!(s.set.contains(&"shiftwidth=4".into()) && s.set.contains(&"tabstop=3".into()) && s.config.terminal.scrollback == 5000, "{:?}", s.set);
        assert_eq!(wrong("", "config.editor.shiftwidth = 1.5"), ["init.lua: config.editor.shiftwidth: it is a whole number"]);
        // Whose mistake it is.
        assert!(wrong("", "config.servers.zls = { cmd = 'zls' }")[0].starts_with("init.lua: config.servers.zls: it needs filetypes"));
        assert!(wrong("[servers.zls]\ncmd = \"zls\"", "")[0].starts_with("config.toml:1: servers.zls: it needs filetypes"));
        // One is said while it isn't TOML: the others may come from that.
        assert_eq!(wrong("theme = \"day\"\nfont = = 1\nnonsense = 1", "").len(), 1);
    }

    #[test]
    fn known_servers_run_if_they_are_there() {
        let s = right("[servers.clangd]\nsettings = { a = { b = 1 } }\n[servers.pylsp]\nenabled = false\n[servers.zls]\ncmd = [\"zls\"]\nfiletypes = [\"zig\"]", "");
        assert_eq!(names(&s), ["clangd", "zls"]);
        assert_eq!((s.servers[0].cmd.join(" ").as_str(), s.servers[0].settings.as_str()), ("clangd", r#"{"a":{"b":1}}"#));
        // One whose command is the user's is theirs to have.
        assert_eq!(names(&right("[servers.rust_analyzer]\ncmd = [\"/opt/ra\"]", "")), ["clangd", "pylsp", "rust_analyzer"]);
        // init.lua's are used instead of those of the same name.
        let s = right("", "lsp.server('clangd', { cmd = { 'mine' }, filetypes = 'c' })");
        assert_eq!((names(&s), s.servers[1].cmd.join(" ").as_str()), (vec!["pylsp", "clangd"], "mine"));
    }
}
