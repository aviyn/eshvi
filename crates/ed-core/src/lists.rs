//! What there is to choose from: marks, jumps, registers, what was typed, the changes and the
//! commands.

use std::time::Instant;

use ed_proto::{FileId, Pos};

use crate::commands::{About, NAMES, OF_LINES};
use crate::registers::Name;
use crate::Core;

/// A mark, in a file that is open or isn't.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Marked {
    pub name: char,
    pub file: Option<FileId>,
    pub path: Option<String>,
    pub pos: Pos,
}

/// A change to a file.
#[derive(Clone, Debug)]
pub struct Undoable {
    /// How often `u` goes to just after it; less than 0: how often `Ctrl-r` does.
    pub back: isize,
    /// The first of what it took out and put in, without the lines around it.
    pub removed: String,
    pub inserted: String,
    pub when: Instant,
}

impl Core {
    /// Eshvi's own commands.
    pub fn commands(&self) -> Vec<About> {
        let about = |(name, _, takes, what, _): &(&str, _, _, &str, _)| About { name: (*name).to_owned(), takes: *takes, lines: OF_LINES.contains(name), what: (*what).to_owned() };
        NAMES.iter().map(about).collect()
    }

    /// Those of the active file, where the last jump was from (`'`), and those of all files.
    pub fn marks(&self) -> Vec<Marked> {
        let file = self.file();
        let here = |(name, pos): (&char, &Pos)| Marked { name: *name, file: Some(file.id), path: file.path.clone(), pos: *pos };
        let previous = self.view().jumps.previous.filter(|p| p.file == file.id && p.pos != Pos::default());
        let everywhere = self.global_marks.iter().map(|(name, mark)| {
            // (An open file can have another name since.)
            let path = mark.file.and_then(|f| self.get(f)).map_or(mark.path.clone(), |f| f.path.clone());
            Marked { name: *name, file: mark.file, path, pos: mark.pos }
        });
        file.marks.iter().map(here).chain(previous.map(|p| here((&'\'', &p.pos)))).chain(everywhere).collect()
    }

    /// Where `Ctrl-o` goes to, the last place first.
    pub fn jumps(&self) -> Vec<(FileId, Pos)> {
        self.view().jumps.all().iter().rev().map(|p| (p.file, p.pos)).collect()
    }

    /// The registers with something in them, by name.
    pub fn registers(&mut self) -> Vec<(char, String)> {
        let names = ['"', '0', '+', '-'].into_iter().chain('1'..='9').chain('a'..='z');
        let text = |c: char| self.registers.get(Name::new(c)?).map(|r| (c, r.text().to_owned()));
        names.filter_map(text).filter(|(_, text)| !text.is_empty()).collect()
    }

    /// What was typed after `:`, or after `/` and `?`, the last first.
    pub fn typed_before(&self, sign: char) -> impl Iterator<Item = &str> {
        self.lines[usize::from(sign != ':')].iter().rev().map(String::as_str)
    }

    /// The changes to the active file that can be undone or redone, the last first.
    pub fn undoable(&self) -> Vec<Undoable> {
        self.file().history.all()
    }

    /// Go to a place in an open file, which is a jump.
    pub fn visit(&mut self, file: FileId, pos: Pos) {
        if self.get(file).is_none() {
            return;
        }
        self.end_typing();
        let from = self.place();
        self.show(file);
        self.jump_to(pos);
        if self.place() != from {
            self.view_mut().jumps.leave(from);
        }
        self.uncover();
        self.reveal(self.active);
        self.sync();
    }
}
