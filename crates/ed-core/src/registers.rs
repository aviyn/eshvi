//! Registers: the unnamed one, `"0`, `"a` to `"z` and the system clipboard. vimlet has its own
//! and uses only the unnamed one of those; the core puts there what a paste should use, and
//! takes from there what was yanked or deleted (`Core::feed`).

use std::collections::BTreeMap;

use vimlet::{Register, Shape};

/// The system's clipboard.
pub trait Clipboard: Send {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: &str);
}

/// One that only this window knows.
#[derive(Debug, Default)]
pub struct Private(Option<String>);

impl Clipboard for Private {
    fn get(&mut self) -> Option<String> {
        self.0.clone()
    }

    fn set(&mut self, text: &str) {
        self.0 = Some(text.to_owned());
    }
}

/// What a register's name means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    Unnamed,
    /// `"0`: the last yank.
    Yank,
    /// `"a` to `"z`.
    Letter(char),
    /// `"+` and `"*`.
    Clipboard,
    /// `"_`, which keeps nothing.
    Nothing,
}

impl Name {
    pub fn new(name: char) -> Option<Name> {
        Some(match name {
            '"' => Name::Unnamed,
            '0' => Name::Yank,
            'a'..='z' => Name::Letter(name),
            '+' | '*' => Name::Clipboard,
            '_' => Name::Nothing,
            _ => return None,
        })
    }
}

pub struct Kept {
    deleted: Option<Register>,
    yanked: Option<Register>,
    letters: BTreeMap<char, Register>,
    last: Name,
}

pub struct Registers {
    /// The last text deleted without a register's name.
    deleted: Option<Register>,
    yanked: Option<Register>,
    letters: BTreeMap<char, Register>,
    /// The register written last, which the unnamed one is.
    last: Name,
    clipboard: Box<dyn Clipboard>,
    /// What was put on the clipboard here, with its shape.
    copied: Option<Register>,
}

impl Registers {
    pub fn new(clipboard: Box<dyn Clipboard>) -> Registers {
        Registers { deleted: None, yanked: None, letters: BTreeMap::new(), last: Name::Unnamed, clipboard, copied: None }
    }

    pub fn get(&mut self, name: Name) -> Option<Register> {
        match name {
            Name::Unnamed if self.last != Name::Unnamed => self.get(self.last),
            Name::Unnamed => self.deleted.clone(),
            Name::Yank => self.yanked.clone(),
            Name::Letter(c) => self.letters.get(&c).cloned(),
            Name::Nothing => None,
            Name::Clipboard => {
                let text = self.clipboard.get()?;
                if let Some(copied) = self.copied.as_ref().filter(|c| c.text() == text) {
                    return Some(copied.clone());
                }
                // (As in Vim: whole lines, if it ends with a line break.)
                let text = text.replace("\r\n", "\n");
                let shape = if text.ends_with('\n') { Shape::Line } else { Shape::Character };
                Some(Register::from_text(text, shape))
            }
        }
    }

    /// What is in them, to put it back (`restore`). What went to the system's clipboard stays.
    pub fn kept(&self) -> Kept {
        Kept { deleted: self.deleted.clone(), yanked: self.yanked.clone(), letters: self.letters.clone(), last: self.last }
    }

    pub fn restore(&mut self, kept: Kept) {
        (self.deleted, self.yanked, self.letters, self.last) = (kept.deleted, kept.yanked, kept.letters, kept.last);
    }

    pub fn yank(&mut self, name: Name, text: Register) {
        self.store(if name == Name::Unnamed { Name::Yank } else { name }, text);
    }

    pub fn delete(&mut self, name: Name, text: Register) {
        self.store(name, text);
    }

    fn store(&mut self, name: Name, text: Register) {
        match name {
            Name::Nothing => return,
            Name::Unnamed => self.deleted = Some(text),
            Name::Yank => self.yanked = Some(text),
            Name::Letter(c) => {
                self.letters.insert(c, text);
            }
            Name::Clipboard => {
                self.clipboard.set(text.text());
                self.copied = Some(text);
            }
        }
        self.last = name;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_keeps_a_shape_only_for_its_own_text() {
        let mut registers = Registers::new(Box::new(Private::default()));
        registers.yank(Name::Clipboard, Register::from_text("a\nb", Shape::Block { width: 1 }));
        assert!(matches!(registers.get(Name::Unnamed).unwrap().shape(), Shape::Block { .. }));
        registers.clipboard.set("line\r\n");
        let other = registers.get(Name::Clipboard).unwrap();
        assert_eq!((other.text(), other.shape()), ("line\n", Shape::Line));
    }
}
