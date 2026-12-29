//! `ed`: what Lua code does with the text. Lines and columns count from 1 here, and columns
//! count characters; whoever is behind it (`Ed`) has them from 0, and bytes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use ed_proto::{Covered, Pos, Shape, Step, Stopped};
use mlua::{Function, Lua, MultiValue, Table, Value};

use crate::{fields, strings};
use crate::sandbox::{halt, late, place, stopped, wrong, PRINT};

/// The editor, for a script. All of it is about one file.
pub trait Ed {
    /// Before anything else: what the last step left to do, such as another macro to play.
    fn settle(&mut self) -> Result<(), Stopped>;
    /// Whether there is any.
    fn plays_next(&self) -> bool;
    fn line_count(&mut self) -> usize;
    /// Without its line break.
    fn line(&mut self, line: usize) -> String;
    /// Of `range`, or all of it.
    fn text(&mut self, range: Option<Range<Pos>>) -> String;
    fn put(&mut self, range: Range<Pos>, text: &str) -> Result<(), Stopped>;
    fn cursor(&mut self) -> Pos;
    fn set_cursor(&mut self, pos: Pos) -> Result<(), Stopped>;
    fn selection(&mut self) -> Option<Covered>;
    fn select(&mut self, range: Range<Pos>) -> Result<(), Stopped>;
    fn find(&mut self, pattern: &str, from: Pos) -> Result<Option<Range<Pos>>, Stopped>;
    fn register(&mut self, name: char) -> Option<String>;
    fn set_register(&mut self, name: char, text: &str) -> Result<(), Stopped>;
    fn step(&mut self, step: &Step) -> Result<(), Stopped>;
    fn filetype(&mut self) -> Option<String>;
    /// What a comment starts with in the file's language.
    fn comment(&mut self) -> Option<String>;
    /// What a line is indented by.
    fn indent(&mut self) -> String;
    fn message(&mut self, text: &str);
    /// The file's, if it has one.
    fn path(&mut self) -> Option<String> {
        None
    }
    /// Start a program for the file. What it said comes later, with the number that this gives
    /// (`Run::Ended`).
    fn run(&mut self, _program: Program) -> Result<u64, Stopped> {
        Err(Stopped::wrong("Programs can't be run here"))
    }
}

/// A program that a plugin runs (`ed.run`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Its name, and what it is given.
    pub argv: Vec<String>,
    pub input: String,
    /// It is stopped after this.
    pub time: Duration,
    /// What to do with what it says is also done if the file was changed meanwhile.
    pub if_changed: bool,
}

/// How long a program may take that doesn't say.
const PROGRAM: Duration = Duration::from_secs(60);

/// The functions for the programs that run, by their numbers.
pub type Later = RefCell<HashMap<u64, Function>>;

/// The editor while a script has it.
pub struct Desk<'a> {
    ed: RefCell<&'a mut dyn Ed>,
    until: Instant,
    /// The line that said to play a macro, if that hasn't begun.
    plays_from: RefCell<Option<String>>,
    /// `None`: it isn't there any more when a program ends, or nobody waits for that.
    later: Option<&'a Later>,
}

type Result<T, E = mlua::Error> = std::result::Result<T, E>;

impl<'a> Desk<'a> {
    pub fn new(ed: &'a mut dyn Ed, until: Instant, later: Option<&'a Later>) -> Desk<'a> {
        Desk { ed: RefCell::new(ed), until, plays_from: RefCell::new(None), later }
    }

    pub fn plays_next(&self) -> bool {
        self.ed.try_borrow().is_ok_and(|ed| ed.plays_next())
    }

    fn with<T>(&self, lua: &Lua, f: impl FnOnce(&mut dyn Ed) -> Result<T, Stopped>) -> Result<T> {
        // (A plugin's command that runs this same plugin has an `ed` of its own.)
        let mut ed = self.ed.try_borrow_mut().map_err(|_| wrong(lua, "this ed is busy: use the one that the function was given"))?;
        if Instant::now() >= self.until {
            return Err(late(lua));
        }
        if ed.plays_next() {
            let from = self.plays_from.take();
            ed.settle().map_err(|stopped| halt(from, stopped))?;
        }
        f(&mut **ed).map_err(|stopped| halt(place(lua), stopped))
    }

    fn step(&self, lua: &Lua, step: Step) -> Result<()> {
        self.with(lua, |ed| {
            ed.step(&step)?;
            if ed.plays_next() {
                *self.plays_from.borrow_mut() = place(lua);
            }
            Ok(())
        })
    }

    fn say(&self, lua: &Lua, values: MultiValue) -> Result<()> {
        let text = |value: &Value| match value {
            // (One that `pcall` caught.)
            Value::Error(error) => Ok(stopped("Lua", error).text),
            value => value.to_string(),
        };
        let texts = values.iter().map(text).collect::<Result<Vec<_>>>()?;
        self.with(lua, |ed| {
            ed.message(&texts.join(" "));
            Ok(())
        })
    }

    /// A line's number from Lua, as it is here.
    fn line(&self, lua: &Lua, value: &Value, what: &str) -> Result<usize> {
        let count = self.with(lua, |ed| Ok(ed.line_count()))?;
        match value {
            Value::Integer(n) if (1..=count as i64).contains(n) => Ok(*n as usize - 1),
            Value::Integer(n) => Err(wrong(lua, &format!("there is no line {n} (they go from 1 to {count})"))),
            Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => self.line(lua, &Value::Integer(*n as i64), what),
            _ => Err(wrong(lua, &format!("{what} takes a line's number"))),
        }
    }

    /// `{ line, column }`
    fn pos(&self, lua: &Lua, value: &Value, what: &str) -> Result<Pos> {
        let no = || wrong(lua, &format!("{what} takes a place such as {{ 3, 5 }}: a line and a column, from 1"));
        let table = value.as_table().ok_or_else(no)?;
        let (line, column): (Value, Value) = (table.raw_get(1)?, table.raw_get(2)?);
        let column = column.as_integer().filter(|c| *c >= 1).ok_or_else(no)? as usize;
        let line = match line.as_integer() {
            // (Where the lines before it end.)
            Some(n) if column == 1 && n > 1 && n as usize == self.with(lua, |ed| Ok(ed.line_count()))? + 1 => {
                return self.with(lua, |ed| Ok(end(ed)));
            }
            Some(_) => self.line(lua, &line, what)?,
            None => return Err(no()),
        };
        let text = self.with(lua, |ed| Ok(ed.line(line)))?;
        // (One past the end is the end.)
        let byte = text.char_indices().nth(column - 1).map_or(text.len(), |(i, _)| i);
        Ok(Pos::new(line as u32, byte as u32))
    }

    /// `{ from = { line, column }, to = { line, column } }`
    fn range(&self, lua: &Lua, value: &Value, what: &str) -> Result<Range<Pos>> {
        let table = value.as_table().ok_or_else(|| wrong(lua, &format!("{what} takes a range such as {{ from = {{ 3, 5 }}, to = {{ 3, 9 }} }}")))?;
        let (from, to) = (self.pos(lua, &table.raw_get("from")?, what)?, self.pos(lua, &table.raw_get("to")?, what)?);
        if to < from {
            return Err(wrong(lua, &format!("{what}: the range ends before it starts")));
        }
        Ok(from..to)
    }

    fn lua_pos(&self, lua: &Lua, pos: Pos) -> Result<Table> {
        let line = self.with(lua, |ed| Ok(ed.line(pos.line as usize)))?;
        let column = line.get(..pos.byte as usize).unwrap_or(&line).chars().count() + 1;
        lua.create_sequence_from([pos.line as usize + 1, column])
    }

    fn lua_range(&self, lua: &Lua, range: Range<Pos>) -> Result<Table> {
        let table = lua.create_table()?;
        table.set("from", self.lua_pos(lua, range.start)?)?;
        table.set("to", self.lua_pos(lua, range.end)?)?;
        Ok(table)
    }

    /// A range, with the `first` and `last` line that something of it is in, and its `kind`.
    pub fn covered(&self, lua: &Lua, on: Covered) -> Result<Table> {
        let table = self.lua_range(lua, on.from..on.to)?;
        table.set("first", on.from.line + 1)?;
        table.set("last", on.last + 1)?;
        table.set("kind", match on.shape { Shape::Chars => "chars", Shape::Lines => "lines", Shape::Block => "block" })?;
        Ok(table)
    }

    /// The range that a text object gave.
    pub fn given(&self, lua: &Lua, value: &Value) -> Result<Option<Range<Pos>>> {
        if value.is_nil() { Ok(None) } else { self.range(lua, value, "a text object").map(Some) }
    }

    fn text(&self, lua: &Lua, value: &Value, what: &str) -> Result<String> {
        match value {
            Value::String(s) => Ok(s.to_str().map_err(|_| wrong(lua, &format!("{what}: the text isn't UTF-8")))?.to_owned()),
            Value::Integer(_) | Value::Number(_) => value.to_string(),
            _ => Err(wrong(lua, &format!("{what} takes text, not {}", value.type_name()))),
        }
    }

    fn one_line(&self, lua: &Lua, value: &Value, what: &str) -> Result<String> {
        let text = self.text(lua, value, what)?;
        if text.contains('\n') {
            return Err(wrong(lua, &format!("{what}: a line has no line break in it (ed.replace takes any text)")));
        }
        Ok(text)
    }

    fn register(&self, lua: &Lua, name: &Value, what: &str) -> Result<char> {
        let name = name.as_string().and_then(|s| s.to_str().ok()).and_then(|s| Some(s.chars().next()?).filter(|c| c.len_utf8() == s.len()));
        name.ok_or_else(|| wrong(lua, &format!("{what} takes a register's name, such as \"a\"")))
    }

    /// `ed.run({ "program", … }, { input = …, time = …, if_changed = … }, function(ed, result) … end)`
    fn run(&self, lua: &Lua, argv: &Value, options: Value, function: Value) -> Result<()> {
        // (Without options, the function comes second.)
        let (options, function) = if options.is_function() && function.is_nil() { (Value::Nil, options) } else { (options, function) };
        let argv = strings(argv).filter(|argv| argv.first().is_some_and(|name| !name.is_empty()));
        let (Some(argv), Some(function)) = (argv, function.as_function()) else {
            return Err(wrong(lua, "ed.run takes a program with its arguments, options, and a function, as in ed.run({ \"fmt\", \"-\" }, { input = ed.text() }, function(ed, result) … end)"));
        };
        let mut program = Program { argv, input: String::new(), time: PROGRAM, if_changed: false };
        for (key, value) in if options.is_nil() { Vec::new() } else { fields(&options).ok_or_else(|| wrong(lua, "ed.run: the options are a table, such as { input = ed.text() }"))? } {
            match (key.as_str(), &value) {
                ("input", value) => program.input = self.text(lua, value, "ed.run: input")?,
                ("if_changed", Value::Boolean(yes)) => program.if_changed = *yes,
                ("time", value) => {
                    let seconds = value.as_f64().or(value.as_integer().map(|n| n as f64)).filter(|s| *s > 0.0 && *s <= 3600.0);
                    program.time = Duration::from_secs_f64(seconds.ok_or_else(|| wrong(lua, "ed.run: time is in seconds, up to 3600"))?);
                }
                _ => return Err(wrong(lua, "ed.run has the options input, time (in seconds) and if_changed (true or false)")),
            }
        }
        let later = self.later.ok_or_else(|| wrong(lua, "only a plugin's commands, keymaps and operators can run programs"))?;
        let number = self.with(lua, |ed| ed.run(program))?;
        later.borrow_mut().insert(number, function.clone());
        Ok(())
    }

    fn set_lines(&self, lua: &Lua, first: &Value, last: &Value, lines: &Value) -> Result<()> {
        let what = "ed.set_lines";
        let count = self.with(lua, |ed| Ok(ed.line_count()))?;
        let no = || wrong(lua, "ed.set_lines takes the first line, the last one, and a list of what to put there");
        let table = lines.as_table().ok_or_else(no)?;
        let lines = table.sequence_values::<Value>().map(|v| self.one_line(lua, &v?, what)).collect::<Result<Vec<_>>>()?;
        if table.pairs::<Value, Value>().count() != lines.len() {
            return Err(no());
        }
        let (Some(from), Some(to)) = (first.as_integer(), last.as_integer()) else { return Err(no()) };
        // (`from, from - 1` is none: the lines go before that one.)
        if from < 1 || to < from - 1 || to > count as i64 {
            return Err(wrong(lua, &format!("there are no lines {from} to {to} (they go from 1 to {count})")));
        }
        let (from, to) = (from as usize - 1, to as usize);
        let text = lines.join("\n");
        let start = |line: usize| Pos::new(line as u32, 0);
        self.with(lua, |ed| {
            if from == to {
                return match (lines.is_empty(), from < count) {
                    (true, _) => Ok(()),
                    (false, true) => ed.put(start(from)..start(from), &(text + "\n")),
                    (false, false) => {
                        let end = end(ed);
                        ed.put(end..end, &format!("\n{text}"))
                    }
                };
            }
            let end = Pos::new(to as u32 - 1, ed.line(to - 1).len() as u32);
            match (lines.is_empty(), to < count) {
                (false, _) => ed.put(start(from)..end, &text),
                (true, true) => ed.put(start(from)..start(to), ""),
                // The last ones go with the line break before them.
                (true, false) if from > 0 => {
                    let before = Pos::new(from as u32 - 1, ed.line(from - 1).len() as u32);
                    ed.put(before..end, "")
                }
                (true, false) => ed.put(start(0)..end, ""),
            }
        })
    }

    /// Call `f` with `ed` and what `args` makes. (Scoped: `ed` is of no use after that.)
    pub fn call<T>(&self, lua: &Lua, f: impl FnOnce(&Table) -> Result<T>) -> Result<T> {
        lua.scope(|scope| {
            let ed = lua.create_table()?;
            let set = |name: &str, function: Function| ed.raw_set(name, function);
            set("line_count", scope.create_function(|lua, ()| self.with(lua, |ed| Ok(ed.line_count())))?)?;
            set("line", scope.create_function(|lua, line: Value| {
                let line = self.line(lua, &line, "ed.line")?;
                self.with(lua, |ed| Ok(ed.line(line)))
            })?)?;
            set("lines", scope.create_function(|lua, (first, last): (Value, Value)| {
                let count = self.with(lua, |ed| Ok(ed.line_count()))?;
                let first = if first.is_nil() { 0 } else { self.line(lua, &first, "ed.lines")? };
                let last = if last.is_nil() { count - 1 } else { self.line(lua, &last, "ed.lines")? };
                let all = self.with(lua, |ed| Ok((first..=last).map(|l| ed.line(l)).collect::<Vec<_>>()))?;
                lua.create_sequence_from(all)
            })?)?;
            set("text", scope.create_function(|lua, range: Value| {
                let range = if range.is_nil() { None } else { Some(self.range(lua, &range, "ed.text")?) };
                self.with(lua, |ed| Ok(ed.text(range)))
            })?)?;
            set("set_line", scope.create_function(|lua, (line, text): (Value, Value)| {
                let (line, text) = (self.line(lua, &line, "ed.set_line")?, self.one_line(lua, &text, "ed.set_line")?);
                self.with(lua, |ed| {
                    let old = ed.line(line);
                    if old == text { Ok(()) } else { ed.put(Pos::new(line as u32, 0)..Pos::new(line as u32, old.len() as u32), &text) }
                })
            })?)?;
            set("set_lines", scope.create_function(|lua, (first, last, lines): (Value, Value, Value)| self.set_lines(lua, &first, &last, &lines))?)?;
            set("replace", scope.create_function(|lua, (range, text): (Value, Value)| {
                let (range, text) = (self.range(lua, &range, "ed.replace")?, self.text(lua, &text, "ed.replace")?);
                self.with(lua, |ed| ed.put(range, &text))
            })?)?;
            set("insert", scope.create_function(|lua, (pos, text): (Value, Value)| {
                let (pos, text) = (self.pos(lua, &pos, "ed.insert")?, self.text(lua, &text, "ed.insert")?);
                self.with(lua, |ed| ed.put(pos..pos, &text))
            })?)?;
            set("delete", scope.create_function(|lua, range: Value| {
                let range = self.range(lua, &range, "ed.delete")?;
                self.with(lua, |ed| ed.put(range, ""))
            })?)?;
            set("cursor", scope.create_function(|lua, ()| {
                let pos = self.with(lua, |ed| Ok(ed.cursor()))?;
                self.lua_pos(lua, pos)
            })?)?;
            set("set_cursor", scope.create_function(|lua, pos: Value| {
                let pos = self.pos(lua, &pos, "ed.set_cursor")?;
                self.with(lua, |ed| ed.set_cursor(pos))
            })?)?;
            set("selection", scope.create_function(|lua, ()| {
                let selection = self.with(lua, |ed| Ok(ed.selection()))?;
                selection.map(|s| self.covered(lua, s)).transpose()
            })?)?;
            set("select", scope.create_function(|lua, range: Value| {
                let range = self.range(lua, &range, "ed.select")?;
                self.with(lua, |ed| ed.select(range))
            })?)?;
            set("find", scope.create_function(|lua, (pattern, from): (Value, Value)| {
                let pattern = self.text(lua, &pattern, "ed.find")?;
                let from = if from.is_nil() { Pos::default() } else { self.pos(lua, &from, "ed.find")? };
                let found = self.with(lua, |ed| ed.find(&pattern, from))?;
                found.map(|range| self.lua_range(lua, range)).transpose()
            })?)?;
            set("register", scope.create_function(|lua, name: Value| {
                let name = self.register(lua, &name, "ed.register")?;
                self.with(lua, |ed| Ok(ed.register(name)))
            })?)?;
            set("set_register", scope.create_function(|lua, (name, text): (Value, Value)| {
                let (name, text) = (self.register(lua, &name, "ed.set_register")?, self.text(lua, &text, "ed.set_register")?);
                self.with(lua, |ed| ed.set_register(name, &text))
            })?)?;
            set("normal", scope.create_function(|lua, (keys, text): (Value, Value)| {
                let keys = self.text(lua, &keys, "ed.normal")?;
                let text = if text.is_nil() { None } else { Some(self.text(lua, &text, "ed.normal")?) };
                self.step(lua, Step::Normal { keys, text })
            })?)?;
            set("search", scope.create_function(|lua, pattern: Value| self.step(lua, Step::Search(self.one_line(lua, &pattern, "ed.search")?)))?)?;
            set("cmd", scope.create_function(|lua, text: Value| self.step(lua, Step::Cmd(self.one_line(lua, &text, "ed.cmd")?)))?)?;
            set("keys", scope.create_function(|lua, keys: Value| self.step(lua, Step::Keys(self.text(lua, &keys, "ed.keys")?)))?)?;
            set("paste", scope.create_function(|lua, text: Value| self.step(lua, Step::Paste(self.text(lua, &text, "ed.paste")?)))?)?;
            set("snippet", scope.create_function(|lua, text: Value| self.step(lua, Step::Snippet(self.text(lua, &text, "ed.snippet")?)))?)?;
            set("filetype", scope.create_function(|lua, ()| self.with(lua, |ed| Ok(ed.filetype())))?)?;
            set("comment", scope.create_function(|lua, ()| self.with(lua, |ed| Ok(ed.comment())))?)?;
            set("indent", scope.create_function(|lua, ()| self.with(lua, |ed| Ok(ed.indent())))?)?;
            set("path", scope.create_function(|lua, ()| self.with(lua, |ed| Ok(ed.path())))?)?;
            set("run", scope.create_function(|lua, (argv, options, function): (Value, Value, Value)| self.run(lua, &argv, options, function))?)?;
            set("message", scope.create_function(|lua, values: MultiValue| self.say(lua, values))?)?;
            let before = lua.named_registry_value::<Value>(PRINT)?;
            lua.set_named_registry_value(PRINT, scope.create_function(|lua, values: MultiValue| self.say(lua, values))?)?;
            let result = f(&ed);
            lua.set_named_registry_value(PRINT, before)?;
            result
        })
    }
}

/// Where the text ends.
fn end(ed: &mut dyn Ed) -> Pos {
    let last = ed.line_count() - 1;
    Pos::new(last as u32, ed.line(last).len() as u32)
}
