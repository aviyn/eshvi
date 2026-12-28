//! The lists to choose from that the core and the engine know: `:PickMarks` and its like.

use std::path::PathBuf;
use std::time::Duration;

use ed_core::{About, Takes};
use ed_proto::{keys, notation, Choice, Choices, Command, Event, FileId, Key, List, Mode, Pos};

use super::State;

/// Longer texts are cut in the lists.
const LINE: usize = 160;

/// What was offered last.
#[derive(Default)]
pub struct Offered {
    id: u64,
    does: Vec<Does>,
}

/// What a row does when it is chosen.
#[derive(Clone, Debug)]
enum Does {
    Go(Place, Pos),
    /// Paste the register.
    Put(char, String),
    Keys(Vec<Key>),
    Command(About),
    Say(String),
    /// Undo so many changes, or redo them.
    Back(isize),
}

#[derive(Clone, Debug)]
enum Place {
    Open(FileId),
    Closed(PathBuf),
}

/// In one row: line breaks and tabs are signs.
pub(super) fn one_line(text: &str) -> String {
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i == LINE {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push('↵'),
            '\t' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Keys as they are written in the settings.
pub(super) fn shown(keys: &[Key]) -> String {
    if let [Key::Char(':'), command @ .., Key::Enter] = keys {
        return format!(":{}", notation(command));
    }
    keys.iter().map(|k| if *k == Key::Char(' ') { "<Space>".to_owned() } else { notation(std::slice::from_ref(k)) }).collect()
}

fn ago(time: Duration) -> String {
    match time.as_secs() {
        0..5 => "just now".into(),
        s @ 5..60 => format!("{s} sec ago"),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s @ 3600..86400 => format!("{} hr ago", s / 3600),
        s if s < 2 * 86400 => "1 day ago".into(),
        s => format!("{} days ago", s / 86400),
    }
}

impl State {
    pub(super) fn list(&mut self, what: List) {
        let file = self.file();
        let mut selected = 0;
        let (rows, none): (Vec<(Choice, Does)>, _) = match what {
            List::RecentFiles => return self.events.push(Event::PickRecent(self.memory.files())),
            List::OpenFiles | List::RecentFolders | List::GitFiles | List::FileHistory | List::LineHistory | List::Themes | List::Again => return self.events.push(Event::List(what)),
            List::Commands => {
                let macros = self.lua.all().into_iter().filter(|(name, ..)| name.len() > 1);
                let macros = macros.map(|(name, _, steps)| About { name, takes: Takes::Nothing, lines: false, what: format!("A macro: {steps}") });
                let all = self.core.commands().into_iter().chain(self.lua.commands()).chain(macros);
                (all.map(|c| (Choice { text: format!(":{}", c.name), about: c.what.clone(), ..Choice::default() }, Does::Command(c))).collect(), "")
            }
            List::Lines => {
                selected = self.cursor().line as usize;
                let text = self.core.rope(file);
                let lines = text.lines().enumerate().map(|(i, line)| {
                    let line: String = line.chars().take(LINE + 1).collect();
                    self.place_row(String::new(), one_line(line.trim()), Place::Open(file), Pos::new(i as u32, 0))
                });
                (lines.collect(), "")
            }
            List::Marks => {
                let rows = self.core.marks().into_iter().filter_map(|m| {
                    let place = m.file.map(Place::Open).or_else(|| m.path.map(|p| Place::Closed(p.into())))?;
                    Some(self.place_row(m.name.to_string(), String::new(), place, m.pos))
                });
                (rows.collect(), "There are no marks yet: ma makes one, for a to z, and A to Z for all files")
            }
            List::Jumps => {
                let rows = self.core.jumps().into_iter().map(|(file, pos)| self.place_row(String::new(), String::new(), Place::Open(file), pos));
                (rows.collect(), "There are no places to go back to yet")
            }
            List::Registers => {
                let rows = self.core.registers().into_iter().map(|(name, text)| (Choice { name: name.to_string(), text: one_line(&text), ..Choice::default() }, Does::Put(name, text)));
                (rows.collect(), "The registers are empty")
            }
            List::Keymaps => (self.keymap_rows(), "There are no keymaps"),
            List::Undo => {
                let mut rows: Vec<(Choice, Does)> = self.core.undoable().into_iter().map(|u| {
                    let text = match (u.removed.is_empty(), u.inserted.is_empty()) {
                        (true, true) => "Blank lines or spaces".into(),
                        (true, false) => format!("+ {}", one_line(&u.inserted)),
                        (false, true) => format!("− {}", one_line(&u.removed)),
                        (false, false) => format!("{} → {}", one_line(&u.removed), one_line(&u.inserted)),
                    };
                    let undone = if u.back < 0 { "undone, " } else { "" };
                    (Choice { text, about: format!("{undone}{}", ago(u.when.elapsed())), ..Choice::default() }, Does::Back(u.back))
                }).collect();
                selected = rows.iter().position(|(_, d)| matches!(d, Does::Back(0))).unwrap_or(rows.len());
                if !rows.is_empty() {
                    let all = rows.len() - rows.iter().filter(|(_, d)| matches!(d, Does::Back(n) if *n < 0)).count();
                    rows.push((Choice { text: "The file as it was opened".into(), ..Choice::default() }, Does::Back(all as isize)));
                }
                (rows, "Nothing was changed yet")
            }
            List::CommandHistory | List::SearchHistory => {
                let sign = if what == List::CommandHistory { ':' } else { '/' };
                let row = |text: &str| {
                    let typed = [Key::Char(sign), Key::Text(text.to_owned()), Key::Enter];
                    (Choice { text: text.to_owned(), ..Choice::default() }, Does::Keys(typed.into()))
                };
                (self.core.typed_before(sign).map(row).collect(), if sign == ':' { "No command was typed yet" } else { "Nothing was searched for yet" })
            }
        };
        if rows.is_empty() {
            return self.say(none);
        }
        let (rows, does) = rows.into_iter().unzip();
        self.offered = Offered { id: self.offered.id + 1, does };
        let unsaved = self.unsaved();
        self.events.push(Event::Choose(Choices { id: self.offered.id, list: what, rows, selected, unsaved }));
    }

    fn place_row(&self, name: String, text: String, place: Place, pos: Pos) -> (Choice, Does) {
        let text = match &place {
            Place::Open(file) if text.is_empty() => {
                let last = self.core.rope(*file).len_lines() - 1;
                one_line(self.core.text_of_line(*file, (pos.line as usize).min(last)).trim())
            }
            _ => text,
        };
        let path = match &place {
            Place::Open(file) => self.path(*file),
            Place::Closed(path) => Some(path.clone()),
        };
        (Choice { name, text, place: path.map(|p| (p, pos)), ..Choice::default() }, Does::Go(place, pos))
    }

    fn keymap_rows(&self) -> Vec<(Choice, Does)> {
        let row = |modes: String, keys: String, about: String, does: Vec<Key>| {
            let does = if modes.contains('n') { Does::Keys(does) } else { Does::Say(format!("{keys} is for another mode, so it can't be used from here")) };
            (Choice { name: modes, text: keys, about, place: None }, does)
        };
        let own = self.keymaps.all().map(|(modes, keys, to, desc)| {
            let about = if desc.is_empty() { shown(to) } else { format!("{desc} ({})", shown(to)) };
            row(modes.to_owned(), shown(keys), about, to.to_vec())
        });
        let plugins = self.lua.keys().into_iter().map(|(modes, notation, whose)| {
            let does = keys(&notation);
            row(modes, notation, whose, does)
        });
        own.chain(plugins).collect()
    }

    /// Do what was chosen.
    pub(super) fn choose(&mut self, id: u64, index: usize) {
        if self.offered.id != id {
            return;
        }
        let Some(does) = self.offered.does.get(index).cloned() else { return };
        match does {
            Does::Go(Place::Open(file), pos) => self.core.visit(file, pos),
            Does::Go(Place::Closed(path), pos) => self.open(&path, None, Some(pos)),
            Does::Put(_, text) if matches!(self.core.mode(), Mode::Insert | Mode::Replace) => self.type_key(Key::Text(text)),
            Does::Put(name, _) => self.command(Command::Keys(format!("\"{name}p"))),
            Does::Keys(keys) => {
                self.back_to_normal();
                keys.into_iter().for_each(|k| self.type_key(k));
            }
            Does::Command(command) => {
                // (`:` in a selection is for its lines.)
                if !command.lines {
                    self.back_to_normal();
                } else {
                    self.back_to_command_line();
                }
                let end = if command.takes == Takes::Something { Key::Char(' ') } else { Key::Enter };
                let typed = [Key::Char(':'), Key::Text(command.name), end];
                typed.into_iter().for_each(|k| self.type_key(k));
            }
            Does::Say(what) => self.say(what),
            Does::Back(times) => {
                self.back_to_normal();
                for _ in 0..times.unsigned_abs() {
                    self.core.keys(if times > 0 { "u" } else { "<C-r>" });
                }
            }
        }
    }

    /// As `back_to_normal`, but what is selected stays.
    pub(super) fn back_to_command_line(&mut self) {
        let selecting = matches!(self.core.mode(), Mode::Visual | Mode::VisualLine | Mode::VisualBlock);
        if !selecting || self.core.is_pending() {
            self.back_to_normal();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_one_row() {
        assert_eq!(one_line("a\n\tb"), "a↵ b");
        assert_eq!(one_line(&"é".repeat(LINE + 1)).chars().count(), LINE + 1);
        assert_eq!([" ,", ":a b<CR>", "<C-w>h"].map(|k| shown(&keys(k))), ["<Space>,", ":a b", "<C-w>h"]);
        let times = [1, 59, 61, 7200, 90000, 200000].map(|s| ago(Duration::from_secs(s)));
        assert_eq!(times, ["just now", "59 sec ago", "1 min ago", "2 hr ago", "1 day ago", "2 days ago"]);
    }
}
