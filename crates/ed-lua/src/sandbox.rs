//! Where all Lua code runs: with `string`, `table`, `math` and `utf8`, and with nothing that
//! reaches a file, a program, the network or a clock. It has so much time and memory.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use ed_proto::Stopped;
use mlua::{Function, HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Value, VmState};

const MEMORY: usize = 64 << 20;
/// How many instructions it takes until the time is looked at.
const STEPS: u32 = 10_000;

/// What `print` calls while there is an `ed`.
pub const PRINT: &str = "eshvi.print";

pub struct Sandbox {
    lua: Lua,
    /// The file that errors are in.
    name: String,
    /// When what runs is to be stopped.
    until: Rc<Cell<Option<Instant>>>,
}

impl Sandbox {
    pub fn new(name: &str) -> mlua::Result<Sandbox> {
        let lua = Lua::new_with(StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8, LuaOptions::default())?;
        lua.set_memory_limit(MEMORY)?;
        // (Lua's own ways to read files and run text.)
        for name in ["dofile", "loadfile", "load"] {
            lua.globals().set(name, Value::Nil)?;
        }
        // (Its own `print` writes where nobody reads.)
        lua.globals().set("print", lua.create_function(|lua, values: MultiValue| match lua.named_registry_value::<Value>(PRINT)? {
            Value::Function(say) => say.call(values),
            _ => Ok(()),
        })?)?;
        Ok(Sandbox { lua, name: name.to_owned(), until: Rc::default() })
    }

    /// The code, to be called.
    pub fn load(&self, code: &[u8]) -> mlua::Result<Function> {
        self.lua.load(code).set_name(format!("@{}", self.name)).set_mode(mlua::chunk::ChunkMode::Text).into_function()
    }

    /// Run something in here, no longer than `until`. (It can be something that runs already
    /// and comes back here.)
    pub fn run<T>(&self, until: Instant, f: impl FnOnce(&Lua) -> mlua::Result<T>) -> Result<T, Stopped> {
        let before = self.until.get();
        self.until.set(Some(before.map_or(until, |b| b.min(until))));
        let result = self.watch().and_then(|()| f(&self.lua));
        self.until.set(before);
        if matches!(result, Err(mlua::Error::MemoryError(_))) {
            // (What filled it is garbage now.)
            let _ = self.lua.gc_collect();
        }
        result.map_err(|e| stopped(&self.name, &e))
    }

    fn watch(&self) -> mlua::Result<()> {
        let until = self.until.clone();
        self.lua.set_hook(HookTriggers::new().every_nth_instruction(STEPS), move |lua, _| {
            if until.get().is_none_or(|t| Instant::now() < t) {
                return Ok(VmState::Continue);
            }
            // (At every instruction from now on: a `pcall` in a loop catches this one, and
            // would the next, but not one between two calls of it.)
            lua.set_hook(HookTriggers::new().every_nth_instruction(1), |lua, _| Err(late(lua)))?;
            Err(late(lua))
        })
    }
}

/// Why something in `name` ended, in one line, without Lua's stack.
pub fn stopped(name: &str, error: &mlua::Error) -> Stopped {
    let text = match error {
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => return stopped(name, cause),
        mlua::Error::ExternalError(e) => match e.downcast_ref::<Halt>() {
            Some(halt) => return halt.0.clone(),
            None => format!("{name}: {e}"),
        },
        mlua::Error::RuntimeError(text) => text.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(_) => format!("{name} takes too much memory, and was stopped"),
        other => format!("{name}: {other}"),
    };
    Stopped::wrong(text.split("\nstack traceback:").next().unwrap_or(&text).trim())
}

/// What a command said when it couldn't be done, on its way through Lua.
#[derive(Debug)]
struct Halt(Stopped);

impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0.text)
    }
}

impl std::error::Error for Halt {}

/// `stopped` as an error at `place` (`place(lua)`).
pub fn halt(place: Option<String>, stopped: Stopped) -> mlua::Error {
    let text = match place {
        Some(place) => format!("{place}: {}", stopped.text),
        None => stopped.text,
    };
    mlua::Error::external(Halt(Stopped { text, ..stopped }))
}

/// The file and line that Lua is at.
pub fn place(lua: &Lua) -> Option<String> {
    let at = |level| {
        lua.inspect_stack(level, |d| {
            let line = d.current_line()?;
            Some(format!("{}:{line}", d.source().short_src?))
        })
    };
    (0..).map_while(at).flatten().next()
}

/// An error at the line that Lua is at.
pub fn wrong(lua: &Lua, what: &str) -> mlua::Error {
    mlua::Error::runtime(match place(lua) {
        Some(place) => format!("{place}: {what}"),
        None => what.to_owned(),
    })
}

pub fn late(lua: &Lua) -> mlua::Error {
    wrong(lua, "it takes too long, and was stopped")
}
