//! Registers: the unnamed one, `"0` to `"9`, `"-`, `"a` to `"z` and the system clipboard. vimlet has its own
//! and uses only the unnamed one of those; the core puts there what a paste should use, and
//! takes from there what was yanked or deleted (`Core::feed`).

use std::collections::{BTreeMap, VecDeque};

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Name {
    Unnamed,
    /// `"0`: the last yank.
    Yank,
    /// `"a` to `"z`.
    Letter(char),
    /// `"A` to `"Z`: what is written is added to that of `"a` to `"z`.
    More(char),
    /// `"1` to `"9`: what was deleted, the last first. (Less than a line is only in `"-`.)
    Deleted(u8),
    /// `"-`
    Small,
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
            '1'..='9' => Name::Deleted(name as u8 - b'0'),
            '-' => Name::Small,
            'a'..='z' => Name::Letter(name),
            'A'..='Z' => Name::More(name.to_ascii_lowercase()),
            '+' | '*' => Name::Clipboard,
            '_' => Name::Nothing,
            _ => return None,
        })
    }
}

#[derive(Clone)]
pub struct Kept {
    /// The last text deleted without a register's name.
    deleted: Option<Register>,
    yanked: Option<Register>,
    letters: BTreeMap<char, Register>,
    /// `"1` to `"9`, and `"-`.
    before: VecDeque<Register>,
    small: Option<Register>,
    /// The register written last, which the unnamed one is.
    last: Name,
}

/// What one of several cursors has in the registers.
#[derive(Clone)]
pub struct Own {
    kept: Kept,
    copied: Option<Register>,
}

impl Own {
    /// What it put there itself.
    pub fn of(&self, name: Name) -> Option<Register> {
        match name {
            Name::Unnamed => self.kept.deleted.clone(),
            Name::Yank => self.kept.yanked.clone(),
            Name::Letter(c) | Name::More(c) => self.kept.letters.get(&c).cloned(),
            Name::Deleted(n) => self.kept.before.get(usize::from(n) - 1).cloned(),
            Name::Small => self.kept.small.clone(),
            Name::Clipboard => self.copied.clone(),
            Name::Nothing => None,
        }
    }
}

pub struct Registers {
    /// With what was put on the clipboard here, and its shape.
    now: Own,
    clipboard: Box<dyn Clipboard>,
    /// The unnamed one is the clipboard (`:set clipboard=unnamed`).
    pub shared: bool,
    /// How often one was written.
    pub writes: u64,
    /// There are several cursors, which are asked one after the other (`Own`): what they have
    /// put on the clipboard together, if they have.
    apart: Option<Option<String>>,
}

impl Registers {
    pub fn new(clipboard: Box<dyn Clipboard>) -> Registers {
        let kept = Kept { deleted: None, yanked: None, letters: BTreeMap::new(), before: VecDeque::new(), small: None, last: Name::Unnamed };
        Registers { now: Own { kept, copied: None }, clipboard, shared: false, writes: 0, apart: None }
    }

    // For several cursors.

    pub fn apart(&mut self) {
        self.apart = Some(None);
    }

    /// There is one cursor again, and `joined` is what all of them have written.
    pub fn together(&mut self, joined: BTreeMap<Name, Register>) {
        self.apart = None;
        for (name, text) in joined {
            self.put(name, text);
        }
    }

    pub fn swap(&mut self, with: &mut Own) {
        std::mem::swap(&mut self.now, with);
    }

    /// For another cursor.
    pub fn own_all(&self) -> Own {
        self.now.clone()
    }

    pub fn own(&self, name: Name) -> Option<Register> {
        self.now.of(name)
    }

    pub fn last(&self) -> Name {
        self.now.kept.last
    }

    /// Put what all of them have copied on the clipboard.
    pub fn copy_all(&mut self, text: &str) {
        self.clipboard.set(text);
        self.apart = Some(Some(text.to_owned()));
    }

    /// Whether `text` is that.
    pub fn copied_apart(&self, text: &str) -> bool {
        self.apart.as_ref().and_then(Option::as_deref) == Some(text)
    }

    pub fn own_copy(&self) -> Option<String> {
        self.now.copied.as_ref().map(|r| r.text().to_owned())
    }

    pub fn get(&mut self, name: Name) -> Option<Register> {
        match name {
            // (With nothing on it, or something that isn't text, there is still what was taken last.)
            Name::Unnamed if self.shared && self.last() != Name::Clipboard => self.get(Name::Clipboard).or_else(|| match self.last() {
                Name::Unnamed => self.now.of(Name::Unnamed),
                last => self.get(last),
            }),
            Name::Unnamed if self.last() != Name::Unnamed => self.get(self.last()),
            Name::Clipboard => {
                let text = self.clipboard.get()?;
                if let Some(copied) = self.now.copied.as_ref().filter(|c| c.text() == text || self.copied_apart(&text)) {
                    return Some(copied.clone());
                }
                // (As in Vim: whole lines, if it ends with a line break.)
                let text = text.replace("\r\n", "\n");
                let shape = if text.ends_with('\n') { Shape::Line } else { Shape::Character };
                Some(Register::from_text(text, shape))
            }
            name => self.now.of(name),
        }
    }

    /// What is in them, to put it back (`restore`). What went to the system's clipboard stays.
    pub fn kept(&self) -> Kept {
        self.now.kept.clone()
    }

    pub fn restore(&mut self, kept: Kept) {
        self.now.kept = kept;
    }

    pub fn yank(&mut self, name: Name, text: Register) {
        self.store(if name == Name::Unnamed { Name::Yank } else { name }, text);
    }

    /// What was deleted. `far`: by a motion such as `%` or `n`, so it is in `"1` even if it is short.
    pub fn delete(&mut self, name: Name, text: Register, far: bool) {
        if name != Name::Nothing {
            let kept = &mut self.now.kept;
            let lines = text.shape() == Shape::Line || text.text().contains('\n');
            if lines || far {
                kept.before.push_front(text.clone());
                kept.before.truncate(9);
            }
            if !lines && name == Name::Unnamed {
                kept.small = Some(text.clone());
            }
        }
        self.store(name, text);
    }

    /// Put `text` there, wherever it is from.
    pub fn set(&mut self, name: Name, text: Register) {
        self.store(name, text);
    }

    fn store(&mut self, name: Name, text: Register) {
        if name == Name::Nothing {
            return;
        }
        let (name, text) = match name {
            Name::More(letter) => (Name::Letter(letter), with_more(self.now.kept.letters.get(&letter), text)),
            name => (name, text),
        };
        let name = if self.shared && matches!(name, Name::Unnamed | Name::Yank) {
            // (`"0` has it as well, as always.)
            self.put(name, text.clone());
            Name::Clipboard
        } else {
            name
        };
        if name == Name::Clipboard && self.apart.is_none() {
            self.clipboard.set(text.text());
        }
        self.put(name, text);
        self.writes += 1;
        self.now.kept.last = name;
    }

    fn put(&mut self, name: Name, text: Register) {
        let kept = &mut self.now.kept;
        match name {
            Name::Nothing => {}
            Name::Unnamed => kept.deleted = Some(text),
            Name::Yank => kept.yanked = Some(text),
            Name::Letter(c) | Name::More(c) => drop(kept.letters.insert(c, text)),
            Name::Deleted(n) => match kept.before.get_mut(usize::from(n) - 1) {
                Some(there) => *there = text,
                None => kept.before.push_back(text),
            },
            Name::Small => kept.small = Some(text),
            Name::Clipboard => self.now.copied = Some(text),
        }
    }
}

/// A register with `text` added to what it `had`: in lines of its own, if one of them is lines.
fn with_more(had: Option<&Register>, text: Register) -> Register {
    let Some(had) = had else { return text };
    let shape = if text.shape() == Shape::Line { Shape::Line } else { had.shape() };
    let between = if shape == Shape::Character || had.text().ends_with('\n') { "" } else { "\n" };
    let end = if shape == Shape::Line && !text.text().ends_with('\n') { "\n" } else { "" };
    let shape = match (shape, text.shape()) {
        (Shape::Block { width }, Shape::Block { width: other }) => Shape::Block { width: width.max(other) },
        (Shape::Block { width }, _) => Shape::Block { width: width.max(text.text().chars().count()) },
        (shape, _) => shape,
    };
    Register::from_text(format!("{}{between}{}{end}", had.text(), text.text()), shape)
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

    #[test]
    fn the_unnamed_one_can_be_the_clipboard() {
        let mut registers = Registers::new(Box::new(Private::default()));
        let text = |r: Option<Register>| r.map(|r| r.text().to_owned());
        let some = |t: &str| Register::from_text(t, Shape::Character);
        registers.shared = true;
        registers.yank(Name::Unnamed, some("yanked"));
        assert_eq!((registers.clipboard.get(), text(registers.get(Name::Unnamed)), text(registers.get(Name::Yank))), (Some("yanked".into()), Some("yanked".into()), Some("yanked".into())));
        registers.delete(Name::Unnamed, some("deleted"), false);
        assert_eq!((registers.clipboard.get(), text(registers.get(Name::Yank))), (Some("deleted".into()), Some("yanked".into())));
        // What others copy is put, whatever was taken last here.
        registers.yank(Name::Letter('a'), some("a"));
        assert_eq!(text(registers.get(Name::Unnamed)), Some("deleted".into()));
        registers.clipboard.set("theirs");
        assert_eq!(text(registers.get(Name::Unnamed)), Some("theirs".into()));
        registers.shared = false;
        assert_eq!(text(registers.get(Name::Unnamed)), Some("a".into()));
    }
}
