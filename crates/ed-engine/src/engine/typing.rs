//! What language servers say while something is typed: the completion menu, and the signature of
//! the call that is being typed.

use std::time::Instant;

use ed_lsp::Question;
use ed_proto::{Key, Mode, Pos};

use super::servers::Wants;
use super::State;
use crate::completion::{self, is_word, word_start, Menu};

impl State {
    /// A key that no keymap has. The completion menu takes some, which so aren't in a macro: what
    /// is accepted is typed, as text.
    pub(super) fn type_key(&mut self, key: Key) {
        let free = self.core.mode() == Mode::Insert && !self.core.is_pending();
        if free && self.menu_key(&key) {
            return;
        }
        self.begin();
        self.core.key(key.clone());
        self.carry_out();
        if self.core.mode() != Mode::Insert {
            self.stop_helping();
        } else if free && !self.core.is_pending() {
            // (Not the key that began the insertion.)
            self.typed(&key);
        }
    }

    /// Nothing is typed any more.
    pub(super) fn stop_helping(&mut self) {
        self.help.stop();
    }

    /// The line of the cursor, and its byte there.
    fn line(&self) -> (String, usize) {
        let at = self.cursor();
        let line = self.core.text_of_line(self.file(), at.line as usize);
        let byte = (at.byte as usize).min(line.len());
        (line, byte)
    }

    /// The menu is there: whether this key was for it. Without it, some keys open it.
    fn menu_key(&mut self, key: &Key) -> bool {
        let Some(menu) = self.help.menu.as_mut().filter(|m| m.is_shown()) else {
            let opens = matches!(key, Key::Ctrl(' ' | '@' | 'n' | 'p'));
            if opens {
                self.open_menu(None);
            }
            return opens;
        };
        match key {
            Key::Tab | Key::Down | Key::Ctrl('n') => menu.go(1),
            Key::ShiftTab | Key::Up | Key::Ctrl('p') => menu.go(-1),
            Key::Ctrl('e') => self.help.menu = None,
            Key::Ctrl(' ' | '@') => menu.docs = !menu.docs,
            Key::Ctrl('y') => self.accept(),
            Key::Enter => {
                // The first item is selected by itself. It isn't meant when nothing was typed for
                // it, or all of it.
                let (moved, start) = (menu.moved(), menu.start.byte as usize);
                let text = menu.chosen().map(|c| c.item.text);
                let (line, at) = self.line();
                let typed = line.get(start..at).unwrap_or_default();
                if !moved && (typed.is_empty() || text.as_deref() == Some(typed)) {
                    self.help.menu = None;
                    return false;
                }
                self.accept();
            }
            // What follows a chosen word goes after it.
            Key::Char(c) if menu.moved() && !is_word(*c) => {
                self.accept();
                return false;
            }
            _ => return false,
        }
        self.ask_for_docs();
        true
    }

    /// `key` was typed into the text.
    fn typed(&mut self, key: &Key) {
        self.sign(key);
        let at = self.cursor();
        let (line, byte) = self.line();
        let start = word_start(&line, byte);
        let file = self.file();
        let opens = matches!(key, Key::Char(c) if !is_word(*c) && self.help.servers.triggers(file, "completionProvider").contains(*c));
        let menu = self.help.menu.as_mut().filter(|m| m.file == file && m.start == Pos::new(at.line, start as u32));
        match (key, menu) {
            (Key::Char(c), Some(menu)) if is_word(*c) => {
                menu.typed_on();
                if menu.more {
                    self.ask_for_items(None);
                }
                self.narrow_menu();
            }
            // (No name starts with a digit.)
            (Key::Char(c), None) if is_word(*c) && !line[start..].starts_with(|c: char| c.is_ascii_digit()) => self.open_menu(None),
            (Key::Char(c), _) if opens => self.open_menu(Some(*c)),
            (Key::Backspace | Key::Text(_), Some(menu)) if start < byte => {
                menu.typed_on();
                self.narrow_menu();
            }
            _ => self.help.menu = None,
        }
    }

    // The menu.

    /// `typed`: the character that brought it up, unless that is part of a word.
    fn open_menu(&mut self, typed: Option<char>) {
        let (line, byte) = self.line();
        let start = Pos::new(self.cursor().line, word_start(&line, byte) as u32);
        let mut menu = Menu::new(self.core.active(), self.file(), start);
        menu.with_words = typed.is_none();
        self.help.menu = Some(menu);
        self.ask_for_items(typed);
        self.narrow_menu();
    }

    fn ask_for_items(&mut self, typed: Option<char>) {
        let at = self.cursor();
        let ask = self.question(&Question::Complete { at, typed }, Wants::Completion, self.core.active(), self.file(), at, true);
        if let Some(menu) = &mut self.help.menu {
            // (The words wait as long as they would have for the first question.)
            let since = menu.ask.map_or_else(Instant::now, |(_, since)| since);
            menu.ask = ask.map(|ask| (ask, since));
            menu.more = false;
        }
    }

    /// Show what fits the word as it is now, with the files' words once it is time for them.
    pub(super) fn narrow_menu(&mut self) {
        let (line, byte) = self.line();
        let (file, at) = (self.file(), self.cursor());
        let Some(menu) = &mut self.help.menu else { return };
        if menu.needs_words() && menu.next().is_none_or(|t| t <= Instant::now()) {
            menu.add_words(completion::words(&self.core, file, at));
        }
        menu.narrow(&line, byte);
        self.ask_for_docs();
    }

    /// The servers take their time: then the words are shown without them.
    pub(super) fn look_for_words(&mut self) {
        if self.help.menu.as_ref().and_then(Menu::next).is_some_and(|t| t <= Instant::now()) {
            self.narrow_menu();
        }
    }

    fn ask_for_docs(&mut self) {
        let Some(menu) = &mut self.help.menu else { return };
        let (view, file) = (menu.view, menu.file);
        if let Some((server, index, item)) = menu.unknown() {
            let at = self.cursor();
            self.ask_of_item(server, &item, Wants::Item { server, index }, view, file, at);
        }
    }

    /// An item was clicked.
    pub(super) fn complete(&mut self, item: usize) {
        if self.help.menu.as_mut().is_some_and(|m| m.select(item)) {
            self.accept();
        }
    }

    /// Type the selected item instead of the word.
    fn accept(&mut self) {
        let Some(menu) = self.help.menu.take() else { return };
        let Some(chosen) = menu.chosen() else { return };
        let (view, file, at, item) = (menu.view, menu.file, self.cursor(), chosen.item);
        let (line, byte) = self.line();
        let start = item.start.map_or(menu.start.byte, |s| s.byte) as usize;
        let Some(typed) = line.get(start..byte) else { return };
        // The changes that go with it can be known only now. (Asked before the text is another.)
        if let Some(server) = chosen.server.filter(|_| item.more.is_empty() && !chosen.whole) {
            self.ask_of_item(server, &item, Wants::Import, view, file, at);
        }
        let blanks = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
        let text = if item.indented { item.text.clone() } else { item.text.replace('\n', &format!("\n{blanks}")) };
        let rest = match text.strip_prefix(typed) {
            Some(rest) => rest,
            None => {
                while self.cursor().line == at.line && self.cursor().byte as usize > start {
                    let before = self.cursor();
                    self.core.key(Key::Backspace);
                    if self.cursor() == before {
                        break;
                    }
                }
                &text
            }
        };
        // What it replaces after the cursor.
        let after = line.get(byte..byte + item.after).unwrap_or_default();
        after.chars().for_each(|_| self.core.key(Key::Delete));
        if !rest.is_empty() {
            self.core.key(Key::Text(rest.to_owned()));
        }
        // Into the brackets that a server puts in with a name, for one.
        let behind = item.text.get(item.cursor..).unwrap_or_default();
        if !behind.contains('\n') {
            behind.chars().for_each(|_| self.core.key(Key::Left));
        }
        self.carry_out();
        let more = item.more.into_iter().map(|(range, new)| (self.help.servers.now(file, chosen.version, range), new)).collect();
        self.change(file, more);
    }

    // The signature.

    /// After `key`, the call can be another, or at its next parameter.
    fn sign(&mut self, key: &Key) {
        let file = self.file();
        let typed = match key {
            Key::Char(c) => Some(*c).filter(|c| self.help.servers.triggers(file, "signatureHelpProvider").contains(*c)),
            _ => None,
        };
        let again = self.help.signatures.is_some();
        if typed.is_some() || again {
            let at = self.cursor();
            self.question(&Question::Signature { at, typed, again }, Wants::Signatures, self.core.active(), file, at, true);
        }
    }
}
