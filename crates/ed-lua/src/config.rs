//! The table `config` of `init.lua`: the settings there are, by the names that they have in
//! `config.toml`, to be read and changed. And what is said there and in `config.toml` of
//! languages and servers.

use mlua::{Lua, Table, Value};
use serde_json::Value as Json;

use crate::{fields, text, Fields, Grammar, Indent, Language, Place, Server};

/// More tables in each other are a mistake, or a table in itself.
const DEEPEST: usize = 50;

pub fn table(lua: &Lua, config: &Json) -> mlua::Result<Table> {
    match value(lua, config)? {
        Value::Table(table) => Ok(table),
        _ => lua.create_table(),
    }
}

fn value(lua: &Lua, json: &Json) -> mlua::Result<Value> {
    Ok(match json {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(*b),
        Json::Number(n) => n.as_i64().map_or_else(|| Value::Number(n.as_f64().unwrap_or_default()), Value::Integer),
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Array(all) => Value::Table(lua.create_sequence_from(all.iter().map(|v| value(lua, v)).collect::<mlua::Result<Vec<_>>>()?)?),
        Json::Object(all) => {
            let table = lua.create_table()?;
            for (name, v) in all {
                table.raw_set(name.as_str(), value(lua, v)?)?;
            }
            Value::Table(table)
        }
    })
}

/// What is another in `table` than it was. (What isn't there any more is as it was: that is what
/// `config.editor = { wrap = false }` means of the other options.)
pub fn changes(table: &Table, was: &Json, wrong: &mut Vec<String>) -> Fields {
    differs(&Value::Table(table.clone()), Some(was), &mut Vec::new(), wrong).and_then(|new| if let Json::Object(all) = new { Some(all) } else { None }).unwrap_or_default()
}

fn differs(now: &Value, was: Option<&Json>, at: &mut Vec<String>, wrong: &mut Vec<String>) -> Option<Json> {
    let is_empty = |t: &Table| t.pairs::<Value, Value>().next().is_none();
    let new = match (now, was) {
        (Value::Table(t), Some(Json::Object(_))) if is_empty(t) => return None,
        (Value::Table(t), was) if !is_one(at) && t.raw_len() == 0 && !is_empty(t) && at.len() < DEEPEST => {
            let Some(all) = fields(now) else {
                wrong.push(format!("init.lua: config.{} has something without a name", at.join(".")));
                return None;
            };
            let mut new = Fields::new();
            for (name, v) in all {
                at.push(name);
                let found = differs(&v, was.and_then(|w| w.get(&at[at.len() - 1])), at, wrong);
                let name = at.pop().expect("it was put there");
                new.extend(found.map(|f| (name, f)));
            }
            return (!new.is_empty()).then_some(Json::Object(new));
        }
        _ => json(now, at.len()),
    };
    match new {
        Ok(new) => (!was.is_some_and(|w| same(w, &new))).then_some(new),
        Err(why) => {
            wrong.push(format!("init.lua: config.{} {why}", at.join(".")));
            None
        }
    }
}

/// Whether a setting by these names is one thing, also when it is a table: what keys do, where a
/// grammar is.
fn is_one(at: &[String]) -> bool {
    at.len() == 3 && ["keys", "languages"].contains(&at[0].as_str())
}

/// (240 is 240.0.)
fn same(a: &Json, b: &Json) -> bool {
    a == b || matches!((a, b), (Json::Number(a), Json::Number(b)) if a.as_f64() == b.as_f64())
}

/// Give `of` a name and a table, as Lua has them.
pub fn given<T>(name: &Value, says: &Value, of: fn(&str, &Json) -> Result<T, String>) -> Result<T, String> {
    // (Not all of it is JSON: what it is in is said.)
    let says = match fields(says) {
        Some(all) => Json::Object(all.into_iter().map(|(k, v)| json(&v, 0).map(|v| (k.clone(), v)).map_err(|e| format!("{k} {e}"))).collect::<Result<_, _>>()?),
        None => Json::Null,
    };
    of(&text(name).unwrap_or_default(), &says)
}

/// What is said of a language, or what is wrong with that.
pub fn language(name: &str, says: &Json) -> Result<Language, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') {
        return Err("a language's name has small letters, digits and _, such as mylang".into());
    }
    let mut new = Language { name: name.to_owned(), ..Language::default() };
    for (key, value) in parts(says).ok_or("after the name comes a table, with its extensions, comment and more")? {
        match key.as_str() {
            "extensions" => new.extensions = strings(value).ok_or("extensions is a list of what its files' names end with, such as \"ml1\"")?,
            "comment" => new.comment = Some(word(value).ok_or("comment is what a comment starts with, such as \"#\"")?),
            "indent" => {
                new.indent = Some(match (value.as_u64(), value.as_str()) {
                    (Some(n @ 1..=16), _) => Indent::Spaces(n as u32),
                    (_, Some("tab")) => Indent::Tab,
                    _ => return Err("indent is a number of spaces from 1 to 16, or \"tab\"".into()),
                });
            }
            "aliases" => {
                let wrong = "aliases says what the grammar's names are here, such as conditional = \"keyword\"";
                let all: Option<Vec<_>> = parts(value).ok_or(wrong)?.into_iter().map(|(theirs, ours)| Some((theirs.to_ascii_lowercase(), word(ours)?))).collect();
                new.aliases = all.ok_or(wrong)?;
            }
            "grammar" => new.grammar = Some(grammar(value)?),
            _ => return Err(format!("there is no {key} (but extensions, comment, indent, aliases and grammar)")),
        }
    }
    Ok(new)
}

fn grammar(value: &Json) -> Result<Grammar, String> {
    let wrong = "grammar is { url = \"https://…\", revision = \"4f2a9c1\" } or { path = \"~/…\" }, and can have a dir";
    let (mut url, mut revision, mut path, mut dir) = (None, None, None, String::new());
    for (key, value) in parts(value).ok_or(wrong)? {
        let value = word(value).ok_or(wrong)?;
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

/// What is said of a server, or what is wrong with that.
pub fn server(name: &str, says: &Json) -> Result<Server, String> {
    // (Its log is a file of this name.)
    if name.is_empty() || name.starts_with('.') || !name.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)) {
        return Err("a server's name has letters, digits, _, - and ., such as clangd".into());
    }
    let mut new = Server { name: name.to_owned(), ..Server::default() };
    for (key, value) in parts(says).ok_or("after the name comes a table, with its cmd, filetypes and more")? {
        match key.as_str() {
            "cmd" => new.cmd = strings(value).ok_or("cmd is a list of the program and its arguments, such as \"clangd\", \"--log=error\"")?,
            "filetypes" => new.filetypes = strings(value).ok_or("filetypes is a list of languages, such as \"c\", \"cpp\"")?,
            "root_markers" => new.root_markers = strings(value).ok_or("root_markers is a list of files that a project's folder has, such as \"Cargo.toml\", \".git\"")?,
            "needs_root" => new.needs_root = value.as_bool().ok_or("needs_root is true or false")?,
            "settings" => new.settings = Some(value.clone()),
            "init_options" => new.init_options = Some(value.clone()),
            "env" => {
                let wrong = "env is a table of names and texts, such as RUST_LOG = \"error\"";
                new.env = parts(value).ok_or(wrong)?.into_iter().map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect::<Option<_>>().ok_or(wrong)?;
            }
            _ => return Err(format!("there is no {key} (but cmd, filetypes, root_markers, needs_root, settings, init_options and env)")),
        }
    }
    if new.cmd.first().is_none_or(|c| c.is_empty()) {
        return Err("it needs a cmd: the program to run, such as \"clangd\"".into());
    }
    if new.filetypes.is_empty() {
        return Err("it needs filetypes: the languages it is for, such as \"c\", \"cpp\"".into());
    }
    Ok(new)
}

/// A value in JSON. (An empty table is an empty list, as it is in Neovim.)
fn json(value: &Value, depth: usize) -> Result<Json, String> {
    if depth > DEEPEST {
        return Err("has too many tables in each other".into());
    }
    match value {
        Value::Boolean(b) => Ok((*b).into()),
        Value::Integer(n) => Ok((*n).into()),
        // (8 / 2 is 4.0 in Lua.)
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => Ok((*n as i64).into()),
        Value::Number(n) => serde_json::Number::from_f64(*n).map(Json::Number).ok_or_else(|| "has a number that isn't one".into()),
        Value::String(s) => s.to_str().map(|s| s.to_owned().into()).map_err(|_| "has text that isn't UTF-8".into()),
        Value::Table(t) if t.pairs::<Value, Value>().count() == t.raw_len() => {
            t.sequence_values::<Value>().map(|v| json(&v.map_err(|e| e.to_string())?, depth + 1)).collect::<Result<_, _>>().map(Json::Array)
        }
        Value::Table(_) => {
            let all = fields(value).ok_or("has a table that is neither a list nor all names")?;
            all.into_iter().map(|(k, v)| Ok((k, json(&v, depth + 1)?))).collect::<Result<_, String>>().map(Json::Object)
        }
        other => Err(format!("has a {}, which is no setting", other.type_name())),
    }
}

/// A table's parts by their names, in the order of those.
fn parts(value: &Json) -> Option<Vec<(&String, &Json)>> {
    match value {
        Json::Object(all) => {
            let mut all: Vec<_> = all.iter().collect();
            all.sort_by_key(|(name, _)| *name);
            Some(all)
        }
        // (An empty one, from Lua.)
        Json::Array(all) if all.is_empty() => Some(Vec::new()),
        _ => None,
    }
}

fn word(value: &Json) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

/// A name, or a list of them.
fn strings(value: &Json) -> Option<Vec<String>> {
    match value {
        Json::String(one) => Some(vec![one.clone()]),
        Json::Array(all) => all.iter().map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => None,
    }
}
