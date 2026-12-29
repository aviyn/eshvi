//! `:g` and `:v`: a command for each line that has a match, or that has none.

use std::collections::VecDeque;
use std::ops::Range;

use ed_proto::{Edit, Pos};

use crate::commands::{built_in, OF_TEXT};
use crate::marks::moved;
use crate::substitute::split;
use crate::{ex, Core, Out, Search};

/// The lines that are still to come, as the changes to the text move them.
#[derive(Default)]
pub struct Marked {
    lines: VecDeque<u32>,
    /// How far they all are from what `lines` says. (Most changes are above all of them, and
    /// with this they cost nothing.)
    by: i64,
}

impl Marked {
    fn next(&mut self) -> Option<u32> {
        self.lines.pop_front().map(|line| (i64::from(line) + self.by) as u32)
    }

    pub fn edited(&mut self, edit: &Edit) {
        let Some(first) = self.lines.front() else { return };
        if i64::from(*first) + self.by > i64::from(edit.old_end.line) {
            self.by += i64::from(edit.new_end.line) - i64::from(edit.old_end.line);
            return;
        }
        let by = std::mem::take(&mut self.by);
        // (One that was joined to the line above it isn't a line any more.)
        let there = |line: &u32| moved(Pos::new((i64::from(*line) + by) as u32, 0), edit).filter(|pos| pos.byte == 0).map(|pos| pos.line);
        self.lines = self.lines.iter().filter_map(there).collect();
    }
}

impl Core {
    /// `:g/pattern/command`. `without`: for the lines that have no match.
    pub(crate) fn global(&mut self, args: &str, lines: Range<usize>, without: bool) -> Result<(), String> {
        if self.keys.global {
            return Err(":g can't be in another :g".into());
        }
        let ([source], command) = split(args).ok_or(":g needs a pattern (:g/old/d)")?;
        let command = command.trim_start_matches([' ', ':']);
        // (Its name alone, to say what is wrong before anything is done.)
        let read = ex::parse(command)?;
        match built_in(read.name) {
            Some(name) if !OF_TEXT.contains(&name) || name == "global" || name == "vglobal" => return Err(format!(":g does only what changes the text, not :{name}")),
            _ => {}
        }
        if !source.is_empty() {
            self.search = Some(Search { source, backward: false, typed: true });
        }
        let (search, pattern) = self.last_pattern()?;
        self.unlit = false;
        let text = &self.file().text;
        let mut found: Vec<Pos> = pattern.matches(text, lines.clone()).map(|m| text.pos(m.start)).collect();
        found.dedup_by_key(|pos| pos.line);
        if without {
            let mut with = found.iter().map(|pos| pos.line as usize).peekable();
            found = lines.filter(|line| with.next_if_eq(line).is_none()).map(|line| Pos::new(line as u32, 0)).collect();
        }
        if found.is_empty() {
            let what = if without { "Every line has a match" } else { "Not found" };
            return Err(crate::search::with_hint(format!("{what}: {}", search.source), &search.source));
        }
        let file = self.view().file;
        if command.is_empty() {
            self.out.push(Out::Found { title: search.source, file, at: found });
            return Ok(());
        }
        let from = self.place();
        self.file_mut().marked = Marked { lines: found.iter().map(|pos| pos.line).collect(), by: 0 };
        self.keys.global = true;
        let done = self.each_marked(file, command);
        self.keys.global = false;
        if let Some(file) = self.files.iter_mut().find(|f| f.id == file) {
            file.marked = Marked::default();
        }
        self.keys.jump = Some(from);
        done
    }

    fn each_marked(&mut self, file: ed_proto::FileId, command: &str) -> Result<(), String> {
        // (Keys can have closed the file, or gone to another.)
        while self.view().file == file {
            let Some(line) = self.file_mut().marked.next() else { break };
            let at = self.file().text.start(line as usize);
            self.move_to(at);
            self.execute(command)?;
        }
        Ok(())
    }
}
