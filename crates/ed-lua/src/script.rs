//! Plugins and macros: a file each, with a Lua of its own.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use ed_proto::{keys, Covered, Key, Lines, Pos, Step, Stopped};
use mlua::{Function, Lua, Value};
use serde_json::Value as Json;

use crate::ed::{Desk, Ed, Later};
use crate::sandbox::{wrong, Sandbox};
use crate::{desc, evaluate, fields, strings, text, INIT};

/// A file in `plugins`, and what it adds. Everything is known by its place in its list.
pub struct Plugin {
    /// The file's name.
    pub name: String,
    pub adds: Adds,
    sandbox: Sandbox,
    functions: Functions,
    /// What to do when the programs end that it runs.
    later: Later,
}

/// What a plugin adds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Adds {
    /// The name, the lines it is for when none are given, and what it does.
    pub commands: Vec<(String, Lines, String)>,
    /// The keys, and what it does.
    pub operators: Vec<(String, String)>,
    /// The same: `i` or `a`, and another key.
    pub objects: Vec<(String, String)>,
    /// The modes, the keys, and what it does.
    pub keymaps: Vec<(String, String, String)>,
    /// How many `before_save` there are.
    pub saves: usize,
}

/// The functions for those.
#[derive(Default)]
pub struct Functions {
    commands: Vec<Function>,
    operators: Vec<Function>,
    objects: Vec<Function>,
    keymaps: Vec<Function>,
    saves: Vec<Function>,
}

/// One of the things that a plugin adds, to be run.
#[derive(Clone, Debug)]
pub enum Run<'a> {
    /// The lines from 0, the last one with them.
    Command { index: usize, lines: Option<(usize, usize)>, bang: bool, text: &'a str },
    Operator { index: usize, on: Covered },
    Object { index: usize, count: usize },
    Keymap { index: usize, count: Option<usize> },
    Save { index: usize },
    /// A program, by its number. The status is `None` if a signal ended it.
    Ended { number: u64, status: Option<i32>, out: &'a [u8], err: &'a [u8] },
}

impl Plugin {
    /// Run a plugin's file. One with an error adds nothing.
    pub fn load(name: &str, code: &[u8], until: Instant) -> Result<Plugin, String> {
        let made: Made = Rc::new(RefCell::new(Some(Default::default())));
        let sandbox = Sandbox::new(name).map_err(|e| format!("{name}: {e}"))?;
        let loaded = sandbox.run(until, |lua| {
            register(lua, &made)?;
            sandbox.load(code)?.call::<()>(())
        });
        // (From now on they are refused.)
        let (adds, functions) = made.take().expect("it was there");
        loaded.map_err(|stopped| stopped.text)?;
        Ok(Plugin { name: name.to_owned(), adds, sandbox, functions, later: Later::default() })
    }

    /// `init.lua` again, for the functions that its keymaps run. (What else it says, and what is
    /// wrong with it, is known from the first time: `init`.)
    pub fn of_init(code: &[u8], config: &Json, is_program: fn(&str) -> bool, until: Instant) -> Result<Plugin, String> {
        let made: Made = Rc::new(RefCell::new(Some(Default::default())));
        let sandbox = Sandbox::new(INIT).map_err(|e| format!("{INIT}: {e}"))?;
        let _ = sandbox.run(until, |lua| evaluate(lua, sandbox.load(code), is_program, &Rc::default(), config, &mut Vec::new(), Some(made.clone())));
        let (adds, functions) = made.take().expect("it was there");
        Ok(Plugin { name: INIT.to_owned(), adds, sandbox, functions, later: Later::default() })
    }

    /// A program that it waits for won't say anything.
    pub fn forget(&self, number: u64) {
        self.later.borrow_mut().remove(&number);
    }

    /// The range is that of a text object.
    pub fn run(&self, ed: &mut dyn Ed, what: Run, until: Instant) -> Result<Option<Range<Pos>>, Stopped> {
        // (A file that is saved, or a text object, doesn't wait for a program.)
        let later = (!matches!(what, Run::Save { .. } | Run::Object { .. })).then_some(&self.later);
        let desk = Desk::new(ed, until, later);
        let all = &self.functions;
        self.sandbox.run(until, |lua| {
            desk.call(lua, |ed| match what {
                Run::Command { index, lines, bang, text } => {
                    let args = lua.create_table()?;
                    if let Some((first, last)) = lines {
                        args.set("first", first + 1)?;
                        args.set("last", last + 1)?;
                    }
                    args.set("bang", bang)?;
                    args.set("text", text)?;
                    for word in text.split_whitespace() {
                        args.push(word)?;
                    }
                    all.commands[index].call::<()>((ed, args)).map(|()| None)
                }
                Run::Operator { index, on } => all.operators[index].call::<()>((ed, desk.covered(lua, on)?)).map(|()| None),
                Run::Object { index, count } => {
                    let given: Value = all.objects[index].call((ed, count))?;
                    desk.given(lua, &given)
                }
                Run::Keymap { index, count } => all.keymaps[index].call::<()>((ed, count)).map(|()| None),
                Run::Save { index } => all.saves[index].call::<()>(ed).map(|()| None),
                Run::Ended { number, status, out, err } => {
                    let Some(function) = self.later.borrow_mut().remove(&number) else { return Ok(None) };
                    let result = lua.create_table()?;
                    result.set("ok", status == Some(0))?;
                    result.set("code", status)?;
                    result.set("out", lua.create_string(String::from_utf8_lossy(out).replace("\r\n", "\n"))?)?;
                    result.set("err", lua.create_string(String::from_utf8_lossy(err).as_bytes())?)?;
                    function.call::<()>((ed, result)).map(|()| None)
                }
            })
        })
    }
}

/// What a file adds while it runs, and nothing after that.
pub type Made = Rc<RefCell<Option<(Adds, Functions)>>>;

fn add(lua: &Lua, made: &Made, f: impl FnOnce(&mut Adds, &mut Functions)) -> mlua::Result<()> {
    match &mut *made.borrow_mut() {
        Some((adds, functions)) => {
            f(adds, functions);
            Ok(())
        }
        None => Err(wrong(lua, "a plugin adds things when it is loaded, not later")),
    }
}

/// Keys that run a function.
pub fn add_keymap(lua: &Lua, made: &Made, modes: &str, keys: &str, what: &str, function: &Function) -> mlua::Result<()> {
    add(lua, made, |adds, functions| {
        adds.keymaps.push((modes.replace('x', "v"), keys.to_owned(), what.to_owned()));
        functions.keymaps.push(function.clone());
    })
}

fn register(lua: &Lua, made: &Made) -> mlua::Result<()> {
    let globals = lua.globals();
    let to = made.clone();
    globals.set("command", lua.create_function(move |lua, (name, options, function): (Value, Value, Value)| {
        // (Without options, the function comes second.)
        let (options, function) = if options.is_function() && function.is_nil() { (Value::Nil, options) } else { (options, function) };
        let (Some(name), Some(function)) = (text(&name), function.as_function()) else {
            return Err(wrong(lua, "command takes a name, options, and a function, as in command(\"SortLines\", { range = \"whole file\" }, function(ed, args) … end)"));
        };
        let (mut lines, mut what) = (Lines::None, String::new());
        for (key, value) in if options.is_nil() { Vec::new() } else { fields(&options).ok_or_else(|| wrong(lua, "command: the options are a table, such as { range = \"line\" }"))? } {
            lines = match (key.as_str(), text(&value).as_deref()) {
                ("desc", Some(text)) => {
                    what = text.to_owned();
                    continue;
                }
                ("desc", _) => return Err(wrong(lua, "command: desc says what it does, in a few words")),
                ("range", Some("whole file")) => Lines::All,
                ("range", Some("line")) => Lines::Cursor,
                ("range", _) => return Err(wrong(lua, "command: range is \"whole file\" or \"line\", the lines it is for when none are given")),
                _ => return Err(wrong(lua, &format!("command: there is no option {key} (but range and desc)"))),
            };
        }
        add(lua, &to, |adds, functions| {
            adds.commands.push((name, lines, what));
            functions.commands.push(function.clone());
        })
    })?)?;
    let to = made.clone();
    globals.set("operator", lua.create_function(move |lua, (keys, function, options): (Value, Value, Value)| {
        let what = desc(&options).map_err(|what| wrong(lua, &format!("operator: {what}")))?;
        let (Some(keys), Some(function)) = (text(&keys), function.as_function()) else {
            return Err(wrong(lua, "operator takes its keys and a function, as in operator(\"gc\", function(ed, range) … end)"));
        };
        add(lua, &to, |adds, functions| {
            adds.operators.push((keys, what));
            functions.operators.push(function.clone());
        })
    })?)?;
    let to = made.clone();
    globals.set("textobject", lua.create_function(move |lua, (object, function, options): (Value, Value, Value)| {
        let what = desc(&options).map_err(|what| wrong(lua, &format!("textobject: {what}")))?;
        let object = text(&object).filter(|o| matches!(&keys(o)[..], [Key::Char('i' | 'a'), other] if !matches!(other, Key::Esc)));
        let (Some(object), Some(function)) = (object, function.as_function()) else {
            return Err(wrong(lua, "textobject takes i or a with another key, and a function, as in textobject(\"il\", function(ed) … return range end)"));
        };
        add(lua, &to, |adds, functions| {
            adds.objects.push((object, what));
            functions.objects.push(function.clone());
        })
    })?)?;
    let to = made.clone();
    globals.set("keymap", lua.create_function(move |lua, (modes, keys, function, options): (Value, Value, Value, Value)| {
        let what = desc(&options).map_err(|what| wrong(lua, &format!("keymap: {what}")))?;
        let modes = crate::modes(&modes);
        let (Some(modes), Some(keys), Some(function)) = (modes, text(&keys), function.as_function()) else {
            return Err(wrong(lua, "a plugin's keymap takes the modes (n, i, v), the keys, and a function (init.lua's can be for other keys and commands too)"));
        };
        add_keymap(lua, &to, &modes, &keys, &what, function)
    })?)?;
    let to = made.clone();
    globals.set("before_save", lua.create_function(move |lua, function: Value| {
        let function = function.as_function().ok_or_else(|| wrong(lua, "before_save takes a function, as in before_save(function(ed) … end)"))?;
        add(lua, &to, |adds, functions| {
            adds.saves += 1;
            functions.saves.push(function.clone());
        })
    })?)
}

/// A file in `macros`.
pub struct Macro {
    sandbox: Sandbox,
    function: Function,
}

impl Macro {
    pub fn load(name: &str, code: &[u8], until: Instant) -> Result<Macro, Stopped> {
        let sandbox = Sandbox::new(name).map_err(|e| Stopped::wrong(format!("{name}: {e}")))?;
        let function = sandbox.run(until, |lua| {
            lua.globals().set("macro", lua.create_function(|lua, function: Value| {
                let what = "macro takes a function, as in return macro(function(ed) … end)";
                function.as_function().cloned().ok_or_else(|| wrong(lua, what))
            })?)?;
            match sandbox.load(code)?.call(())? {
                Value::Function(function) => Ok(function),
                _ => Err(mlua::Error::runtime(format!("{name}: a macro's file ends as it starts: return macro(function(ed) … end)"))),
            }
        })?;
        Ok(Macro { sandbox, function })
    }

    /// Play it up to `times` times, and say how often that was: it is less if it ended with
    /// playing another macro, which has to come first.
    pub fn play(&self, ed: &mut dyn Ed, times: usize, until: Instant) -> Result<usize, Stopped> {
        let desk = Desk::new(ed, until, None);
        self.sandbox.run(until, |lua| {
            desk.call(lua, |ed| {
                for time in 1..=times {
                    self.function.call::<()>(ed)?;
                    if desk.plays_next() {
                        return Ok(time);
                    }
                }
                Ok(times)
            })
        })
    }
}

/// `:lua code`. `=` before it shows what it is.
pub fn run_code(code: &str, ed: &mut dyn Ed, until: Instant) -> Result<(), Stopped> {
    let code = match code.trim_start().strip_prefix('=') {
        Some(value) => format!("print({value})"),
        None => code.to_owned(),
    };
    let sandbox = Sandbox::new(":lua").map_err(|e| Stopped::wrong(e.to_string()))?;
    let desk = Desk::new(ed, until, None);
    sandbox.run(until, |lua| {
        let function = sandbox.load(code.as_bytes())?;
        desk.call(lua, |ed| {
            lua.globals().set("ed", ed)?;
            function.call(())
        })
    })
}

/// The file for a macro that was recorded.
pub fn source(steps: &[Step]) -> String {
    let mut out = String::from("-- Recorded by Eshvi. Each line is a whole command; patterns are Rust's regular expressions.\nreturn macro(function(ed)\n");
    for step in steps {
        let call = match step {
            Step::Normal { keys, text: None } => format!("normal({})", quoted(keys)),
            Step::Normal { keys, text: Some(text) } => format!("normal({}, {})", quoted(keys), quoted(text)),
            Step::Search(pattern) => format!("search({})", quoted(pattern)),
            Step::Cmd(text) => format!("cmd({})", quoted(text)),
            Step::Keys(keys) => format!("keys({})", quoted(keys)),
            Step::Paste(text) => format!("paste({})", quoted(text)),
            Step::Snippet(text) => format!("snippet({})", quoted(text)),
        };
        out.push_str(&format!("  ed.{call}\n"));
    }
    out + "end)\n"
}

/// Text as Lua writes it.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

/// The first steps of a macro's file, in short: `I f: s`.
pub fn summary(code: &str) -> String {
    let steps = code.lines().filter_map(|l| l.trim().strip_prefix("ed.")).map(|l| l.split_once('(').map_or(l, |(_, args)| args).trim_end_matches(')'));
    steps.take(6).collect::<Vec<_>>().join("  ")
}

/// Whether `values` are the names in a list.
pub(crate) fn names(value: &Value) -> Option<Vec<String>> {
    strings(value).filter(|names| names.iter().all(|n| !n.is_empty()))
}
