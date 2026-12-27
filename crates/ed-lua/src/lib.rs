//! Eshvi's Lua. For now that is `init.lua` with `set`, `keymap` and `treesitter.install`;
//! languages, plugins and macros are to come.
//!
//! Lua code gets no files, programs, network or clock. `init.lua` may name languages (and
//! later servers), which the app then installs or starts; it can't do either itself.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{HookTriggers, Lua, LuaOptions, StdLib, Value, VmState};

/// How long `init.lua` may take, and how much memory.
const TIME: Duration = Duration::from_secs(2);
const MEMORY: usize = 64 << 20;

/// What `init.lua` asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Init {
    /// `treesitter.install`: the languages to have colors for, in order, each once.
    pub grammars: Vec<String>,
    /// `set.shiftwidth = 4`: an argument of `:set` each (`shiftwidth=4`), in order.
    pub set: Vec<String>,
    /// `keymap("n", "<Space>ff", ":PickFiles")`: modes, keys, and what they stand for.
    pub keymaps: Vec<[String; 3]>,
}

/// Run `init.lua`. An error (its line, and what is wrong) leaves what was asked for before it;
/// there being no such file is none.
pub fn init(path: &Path) -> (Init, Option<String>) {
    match std::fs::read(path) {
        Ok(code) => run(&code, TIME),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Init::default(), None),
        Err(e) => (Init::default(), Some(format!("init.lua can't be read: {e}"))),
    }
}

fn run(code: &[u8], time: Duration) -> (Init, Option<String>) {
    let init = Rc::new(RefCell::new(Init::default()));
    let error = evaluate(code, time, &init).err().map(|e| message(&e));
    (init.take(), error)
}

fn evaluate(code: &[u8], time: Duration, init: &Rc<RefCell<Init>>) -> mlua::Result<()> {
    let lua = Lua::new_with(StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8, LuaOptions::default())?;
    lua.set_memory_limit(MEMORY)?;
    let globals = lua.globals();
    // (Lua's own ways to read files and run text.)
    for name in ["dofile", "loadfile", "load"] {
        globals.set(name, Value::Nil)?;
    }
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
    globals.set("treesitter", treesitter)?;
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
            _ => return Err(wrong(lua, &format!("set.{name} takes a number, true or false"))),
        };
        asked.borrow_mut().set.push(arg);
        Ok(())
    })?)?;
    look.set("__index", lua.create_function(|lua, _: (Value, Value)| Err::<(), _>(wrong(lua, "options can be set here, not read")))?)?;
    set.set_metatable(Some(look))?;
    globals.set("set", set)?;
    let asked = init.clone();
    globals.set("keymap", lua.create_function(move |lua, (modes, keys, to): (Value, Value, Value)| {
        let one = |v: &Value| Some(v.as_string()?.to_str().ok()?.to_owned()).filter(|s| !s.is_empty());
        // (Several modes: "nv", or { "n", "v" }.)
        let modes = strings(&modes).map(|m| m.concat()).filter(|m| !m.is_empty() && m.chars().all(|c| "nivx".contains(c)));
        let (Some(modes), Some(keys), Some(to)) = (modes, one(&keys), one(&to)) else {
            return Err(wrong(lua, "keymap takes the modes (n, i, v), the keys, and what they do, as in keymap(\"n\", \"<Space>ff\", \":PickFiles\")"));
        };
        asked.borrow_mut().keymaps.push([modes, keys, to]);
        Ok(())
    })?)?;
    let end = Instant::now() + time;
    lua.set_hook(HookTriggers::new().every_nth_instruction(10_000), move |lua, _| {
        if Instant::now() < end {
            return Ok(VmState::Continue);
        }
        // (At every instruction from now on: a `pcall` in a loop catches this one, and would
        // the next, but not one between two calls of it.)
        lua.set_hook(HookTriggers::new().every_nth_instruction(1), |lua, _| Err(late(lua)))?;
        Err(late(lua))
    })?;
    lua.load(code).set_name("@init.lua").set_mode(mlua::chunk::ChunkMode::Text).exec()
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

fn late(lua: &Lua) -> mlua::Error {
    wrong(lua, "it takes too long, and was stopped")
}

/// An error at the line that Lua is at.
fn wrong(lua: &Lua, what: &str) -> mlua::Error {
    let line = (0..).map_while(|level| lua.inspect_stack(level, |d| d.current_line())).flatten().next();
    mlua::Error::runtime(match line {
        Some(line) => format!("init.lua:{line}: {what}"),
        None => what.to_owned(),
    })
}

/// An error in one line, without Lua's stack.
fn message(error: &mlua::Error) -> String {
    let text = match error {
        mlua::Error::CallbackError { cause, .. } => return message(cause),
        mlua::Error::RuntimeError(text) => text.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(_) => "init.lua takes too much memory, and was stopped".into(),
        other => format!("init.lua: {other}"),
    };
    text.split("\nstack traceback:").next().unwrap_or(&text).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(code: &str) -> (Vec<String>, Option<String>) {
        let (init, error) = run(code.as_bytes(), Duration::from_millis(300));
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
        let (init, error) = run(b"set.shiftwidth = 4\nset.relativenumber = true\nset.wrap = false\nkeymap('n', '<Space>ff', ':PickFiles')\nkeymap({ 'n', 'v' }, 'H', '^')", TIME);
        assert_eq!(error, None);
        assert_eq!(init.set, ["shiftwidth=4", "relativenumber", "nowrap"]);
        let keymaps = [["n", "<Space>ff", ":PickFiles"], ["nv", "H", "^"]].map(|m| m.map(String::from));
        assert_eq!(init.keymaps, keymaps);
        for bad in ["set.wrap = 'no'", "set.wrap = nil", "set.shiftwidth = 1.5", "set['a b'] = 1", "local w = set.wrap", "keymap('z', 'a', 'b')", "keymap('n', 'a')", "keymap('n', '', 'b')", "keymap('n', 'a', function() end)"] {
            let (init, error) = run(format!("\n{bad}").as_bytes(), TIME);
            assert!(init == Init::default() && error.as_deref().is_some_and(|e| e.starts_with("init.lua:2: ")), "{bad}: {error:?}");
        }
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
    fn no_file_asks_for_nothing() {
        assert_eq!(init(Path::new("/no/such/init.lua")), (Init::default(), None));
        assert!(init(&std::env::temp_dir()).1.unwrap().contains("can't be read"));
    }
}
