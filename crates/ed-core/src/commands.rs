//! The `:` commands.

use std::ops::Range;
use std::rc::Rc;

use ed_proto::{Key, Pos};
use vimlet::{Register, Shape};

use crate::ex::{self, Address, Base};
use crate::registers::Name;
use ed_proto::Side;
use crate::{Ask, Core, Languages, Out};

/// The names, and the shortest way to write each.
const NAMES: &[(&str, &str)] = &[
    ("write", "w"),
    ("wall", "wa"),
    ("wq", "wq"),
    ("xit", "x"),
    ("quit", "q"),
    ("close", "clo"),
    ("qall", "qa"),
    ("quitall", "quita"),
    ("edit", "e"),
    ("bnext", "bn"),
    ("bprevious", "bp"),
    ("split", "sp"),
    ("vsplit", "vs"),
    ("only", "on"),
    ("substitute", "s"),
    ("delete", "d"),
    ("move", "m"),
    ("copy", "co"),
    ("t", "t"),
    ("sort", "sor"),
    ("normal", "norm"),
    ("nohlsearch", "noh"),
    ("set", "se"),
    ("PickFiles", "PickFiles"),
    ("PickSymbols", "PickSymbols"),
    ("PickProjectSymbols", "PickProjectSymbols"),
    ("PickProblems", "PickProblems"),
    ("Rename", "Rename"),
    ("Format", "Format"),
    ("LspInfo", "LspInfo"),
    ("LspRestart", "LspRestart"),
    ("LspLog", "LspLog"),
    ("TSInstall", "TSInstall"),
    ("TSUpdate", "TSUpdate"),
    ("TSUninstall", "TSUninstall"),
];

/// `:normal` in a macro in a `:normal`, and so on.
const NORMALS: usize = 50;

impl Core {
    /// Do what was typed after `:`.
    pub(crate) fn execute(&mut self, text: &str) -> Result<(), String> {
        let command = ex::parse(text)?;
        let lines = self.lines_of(&command)?;
        if command.name.is_empty() {
            // Only a line's number: go there.
            if let Some((_, to)) = lines {
                self.keys_jump();
                self.go_to_line(Some(to.saturating_sub(1)));
            }
            return Ok(());
        }
        let found = NAMES.iter().find(|(long, short)| long.starts_with(command.name) && command.name.len() >= short.len());
        let Some((name, _)) = found else { return Err(format!("There is no command :{}", command.name)) };
        let args = command.args;
        let words = args.trim();
        let path = || Some(words.to_owned()).filter(|p| !p.is_empty());
        // The lines, counted from 0 and the last one with them, or the cursor's.
        let here = self.pos().line as usize;
        let within = match lines {
            Some((0, _)) if !matches!(*name, "move" | "copy" | "t") => return Err("There is no line 0".into()),
            Some((from, to)) => from.saturating_sub(1)..to.max(1),
            None => here..here + 1,
        };
        if lines.is_some() && !matches!(*name, "substitute" | "delete" | "move" | "copy" | "t" | "sort" | "normal") {
            return Err(format!(":{name} takes no lines"));
        }
        // (A closed fold is all of its lines.)
        let within = match *name {
            "substitute" | "delete" | "move" | "copy" | "t" | "sort" => {
                let closed = &self.view().closed;
                closed.first(within.start)..closed.last(within.end - 1) + 1
            }
            _ => within,
        };
        let file = self.view().file;
        match *name {
            "write" => return self.write(file, path(), command.bang),
            "wall" => return self.write_all(command.bang),
            "wq" => return self.write_and_close(path(), command.bang),
            "xit" if self.modified(file) || path().is_some() => return self.write_and_close(path(), command.bang),
            "quit" | "xit" => return self.close(self.active, command.bang),
            "close" => return self.close_split(),
            "qall" | "quitall" => {
                if !command.bang {
                    self.files().into_iter().try_for_each(|f| self.keep_changes(f))?;
                }
                self.out.push(Out::Quit);
            }
            "edit" => match path() {
                Some(path) => self.out.push(Out::Open { path, split: None, at: None }),
                None => {
                    if !command.bang {
                        self.keep_changes(file)?;
                    }
                    if self.file().path.is_none() {
                        return Err("This file has no name yet".into());
                    }
                    self.out.push(Out::Read { file });
                }
            },
            "bnext" => drop(self.go_to_tab(None, 1)),
            "bprevious" => drop(self.go_to_tab(None, -1)),
            "split" | "vsplit" => {
                let side = if *name == "split" { Side::Up } else { Side::Left };
                match path() {
                    Some(path) => self.out.push(Out::Open { path, split: Some(side), at: None }),
                    None => self.split(side),
                }
            }
            "only" => self.only(),
            "substitute" => return self.substitute(args, within),
            "delete" => {
                let register = match words.chars().next() {
                    None => Name::Unnamed,
                    Some(c) if words.len() == 1 => Name::new(c).ok_or_else(|| format!("There is no register \"{c}"))?,
                    Some(_) => return Err(format!("Not a register: {words}")),
                };
                self.keys_jump();
                self.delete_lines(within, register);
            }
            "move" => return self.move_lines(within, args),
            "copy" | "t" => {
                let to = self.destination(args)?;
                let text = &self.file().text;
                let lines = text.slice(text.start(within.start)..text.end(within.end - 1)).into_owned();
                self.put_lines(to, &lines);
                self.go_to_line(Some(to + within.len() - 1));
            }
            "sort" => return self.sort(if lines.is_some() { within } else { 0..self.file().text.lines() }, words, command.bang),
            "normal" => return self.normal(lines.is_some().then_some(within), args),
            "nohlsearch" => self.unlit = true,
            "set" => return self.set(words),
            "PickFiles" => self.out.push(Out::PickFiles),
            "PickSymbols" => drop(self.ask(Ask::Symbols)),
            "PickProjectSymbols" => drop(self.ask(Ask::ProjectSymbols)),
            "PickProblems" => drop(self.ask(Ask::Problems)),
            "Rename" if words.is_empty() => return Err("It needs the new name (:Rename name)".into()),
            "Rename" => drop(self.ask(Ask::Rename(words.to_owned()))),
            "Format" => drop(self.ask(Ask::Format)),
            "LspInfo" => drop(self.ask(Ask::Info)),
            "LspRestart" => drop(self.ask(Ask::Restart)),
            "LspLog" => drop(self.ask(Ask::Log)),
            "TSInstall" | "TSUpdate" | "TSUninstall" => {
                let names: Vec<String> = words.split_whitespace().map(str::to_owned).collect();
                let what = match *name {
                    "TSInstall" => Languages::Install,
                    "TSUpdate" => Languages::Update,
                    _ => Languages::Uninstall,
                };
                if names.is_empty() && what != Languages::Update {
                    return Err(format!(":{name} needs a language's name"));
                }
                self.out.push(Out::Languages { what, names });
            }
            _ => unreachable!("a command in the list"),
        }
        Ok(())
    }

    // Lines.

    /// The line that `address` is, counted from 1. 0 is before the first.
    fn line_at(&self, address: Address) -> Result<usize, String> {
        let text = &self.file().text;
        let base = match address.base {
            Base::Number(n) => n as i64,
            Base::Here => self.pos().line as i64 + 1,
            Base::Last => text.lines() as i64,
            Base::Mark(name) => self.mark(name).ok_or_else(|| format!("The mark {name} isn't set"))?.line as i64 + 1,
        };
        let line = base + address.offset;
        match usize::try_from(line) {
            Ok(line) if line <= text.lines() => Ok(line),
            _ => Err(format!("There is no line {line}")),
        }
    }

    /// The first and last line given, counted from 1.
    fn lines_of(&self, command: &ex::Command) -> Result<Option<(usize, usize)>, String> {
        let Some(to) = command.to else { return Ok(None) };
        // (Vim goes to the last line for a number that is too big, if that is all there is.)
        let to = match to.base {
            Base::Number(n) if command.name.is_empty() && command.from.is_none() && to.offset == 0 => n.min(self.file().text.lines()),
            _ => self.line_at(to)?,
        };
        let from = command.from.map_or(Ok(to), |from| self.line_at(from))?;
        if from > to {
            return Err("The first line is after the last".into());
        }
        Ok(Some((from, to)))
    }

    /// The line that `:m` and `:t` put lines after: how many are before that place.
    fn destination(&self, args: &str) -> Result<usize, String> {
        match ex::address(args)? {
            (Some(address), rest) if rest.trim().is_empty() => self.line_at(address),
            _ => Err("It needs the line to put them after".into()),
        }
    }

    fn go_to_first_character(&mut self, line: usize) {
        let text = &self.file().text;
        let at = text.first_non_blank(line.min(text.last_line()));
        self.move_to(self.on_character(at));
    }

    fn delete_lines(&mut self, lines: Range<usize>, register: Name) {
        let text = &self.file().text;
        let whole = text.start(lines.start)..text.end(lines.end - 1);
        let deleted = Register::from_text(format!("{}\n", text.slice(whole.clone())), Shape::Line);
        let range = if lines.end < text.lines() {
            whole.start..text.start(lines.end)
        } else {
            // The last lines go with the line break before them.
            whole.start.saturating_sub(1)..whole.end
        };
        let id = self.view().file;
        // (An empty text has nothing to delete.)
        if text.len() > 0 {
            self.registers.delete(register, deleted);
        }
        self.view_mut().cursor = whole.start;
        self.change(id, vec![(range, String::new())]);
        self.go_to_first_character(lines.start);
    }

    /// Put `text`, which has no line break at its end, after the first `after` lines.
    fn put_lines(&mut self, after: usize, text: &str) {
        let file = self.file();
        let (at, new) = if after < file.text.lines() { (file.text.start(after), format!("{text}\n")) } else { (file.text.len(), format!("\n{text}")) };
        let id = file.id;
        self.change(id, vec![(at..at, new)]);
    }

    fn move_lines(&mut self, lines: Range<usize>, args: &str) -> Result<(), String> {
        let to = self.destination(args)?;
        if to > lines.start && to < lines.end {
            return Err("Lines can't be moved into themselves".into());
        }
        let count = lines.len();
        let text = &self.file().text;
        // The lines that change places: the moved ones, and those they go past.
        let (first, second) = if to <= lines.start { (to..lines.start, lines.clone()) } else { (lines.clone(), lines.end..to) };
        let last = if to >= lines.end { to - 1 } else { to + count - 1 };
        if !first.is_empty() && !second.is_empty() {
            let part = |l: &Range<usize>| text.slice(text.start(l.start)..text.end(l.end - 1)).into_owned();
            let new = format!("{}\n{}", part(&second), part(&first));
            let range = text.start(first.start)..text.end(second.end - 1);
            let id = self.view().file;
            // Marks and jumps go with their lines.
            let (up, down) = (first.len() as u32, second.len() as u32);
            let to = |pos: &mut Pos| {
                let line = pos.line as usize;
                if first.contains(&line) {
                    pos.line += down;
                } else if second.contains(&line) {
                    pos.line -= up;
                }
            };
            let mut places: Vec<Pos> = self.places().map(|p| *p).collect();
            places.iter_mut().for_each(to);
            // (The change itself would lose those in the lines that it takes away. A mark that
            // it takes out comes back.)
            let marks: Vec<char> = self.file().marks.keys().copied().collect();
            self.change(id, vec![(range, new)]);
            for name in marks {
                self.file_mut().marks.entry(name).or_default();
            }
            self.places().zip(places).for_each(|(place, moved)| *place = moved);
        }
        self.go_to_line(Some(last));
        Ok(())
    }

    fn sort(&mut self, lines: Range<usize>, flags: &str, reverse: bool) -> Result<(), String> {
        if let Some(c) = flags.chars().find(|c| !"niu ".contains(*c)) {
            return Err(format!(":sort has no flag {c}"));
        }
        if lines.len() < 2 {
            return Ok(());
        }
        let [numbers, ignore, unique] = ['n', 'i', 'u'].map(|f| flags.contains(f));
        let text = &self.file().text;
        let range = text.start(lines.start)..text.end(lines.end - 1);
        let old = text.slice(range.clone()).into_owned();
        // By number: the first in the line. Lines without one come first.
        let number = |line: &str| {
            let at = line.find(|c: char| c.is_ascii_digit())?;
            let digits = &line[at..];
            let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            let value = digits[..end].parse::<i128>().unwrap_or(i128::MAX);
            Some(if line[..at].ends_with('-') { -value } else { value })
        };
        let key = |line: &str| match (numbers, ignore) {
            (true, _) => (number(line), String::new()),
            (false, true) => (None, line.to_lowercase()),
            (false, false) => (None, line.to_owned()),
        };
        let mut sorted: Vec<_> = old.split('\n').map(|line| (key(line), line)).collect();
        if reverse {
            sorted.sort_by(|a, b| b.0.cmp(&a.0));
        } else {
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
        }
        if unique {
            sorted.dedup_by(|a, b| a.0 == b.0);
        }
        let new = sorted.iter().map(|(_, line)| *line).collect::<Vec<_>>().join("\n");
        let id = self.view().file;
        self.change(id, vec![(range, new)]);
        self.go_to_first_character(lines.start);
        Ok(())
    }

    fn normal(&mut self, lines: Option<Range<usize>>, keys: &str) -> Result<(), String> {
        if keys.is_empty() {
            return Err(":normal needs keys".into());
        }
        if self.keys.normals >= NORMALS {
            return Err(":normal calls itself without an end".into());
        }
        let keys: Rc<[Key]> = keys.chars().map(Key::typing).collect();
        self.keys.normals += 1;
        match lines {
            None => self.play_normal(&keys),
            Some(lines) => {
                for line in lines {
                    // (For lines that are gone by now it is the last one, as in Vim.)
                    let text = &self.file().text;
                    let at = text.start(line.min(text.last_line()));
                    self.move_to(at);
                    self.play_normal(&keys);
                }
            }
        }
        self.keys.normals -= 1;
        Ok(())
    }

    fn set(&mut self, args: &str) -> Result<(), String> {
        if args.is_empty() {
            return Err(":set needs an option".into());
        }
        for arg in args.split_whitespace() {
            // What it says about indentation and looks is this file's and this split's.
            let mut options = self.options;
            (options.indent, options.look) = (self.file().indent, self.view().look);
            let before = options;
            let message = options.set(arg)?;
            if options.indent != before.indent {
                self.options.indent = options.indent;
                self.file_mut().indent = options.indent;
            }
            if options.look != before.look {
                self.options.look = options.look;
                self.view_mut().look = options.look;
            }
            (options.indent, options.look) = (self.options.indent, self.options.look);
            self.options = options;
            message.into_iter().for_each(|m| self.say(m));
        }
        Ok(())
    }

    // Files.

    pub(crate) fn write(&mut self, file: ed_proto::FileId, path: Option<String>, force: bool) -> Result<(), String> {
        let of = self.files.iter_mut().find(|f| f.id == file).ok_or("The file isn't open")?;
        if path.is_none() && of.path.is_none() {
            return Err("This file has no name yet (:w name)".into());
        }
        of.history.close();
        of.writing = Some(of.history.state());
        self.out.push(Out::Write { file, path, force });
        Ok(())
    }

    fn write_all(&mut self, force: bool) -> Result<(), String> {
        let modified: Vec<_> = self.files.iter().filter(|f| f.history.modified()).map(|f| f.id).collect();
        // (One that can't be written doesn't keep the rest from it.)
        let mut result = Ok(());
        for file in modified {
            result = result.and(self.write(file, None, force));
        }
        result
    }

    fn write_and_close(&mut self, path: Option<String>, force: bool) -> Result<(), String> {
        let file = self.view().file;
        self.write(file, path, force)?;
        self.closing.insert(file, self.active);
        Ok(())
    }
}
