//! The `:` commands.

use std::ops::Range;

use ed_proto::{Design, Key, Lines, Pane, Pos, Signal};
use vimlet::{Register, Shape};

use crate::ex::{self, Address, Base};
use crate::file::Selected;
use crate::registers::Name;
use crate::scripts::Call;
use ed_proto::Side;
use crate::{search, Ask, Core, Grep, Languages, Macro, OnChange, Out, Panel};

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
    ("PickGrep", "PickGrep"),
    ("PickGrepWord", "PickGrepWord"),
    ("PickGrepOpen", "PickGrepOpen"),
    ("PickSymbols", "PickSymbols"),
    ("PickProjectSymbols", "PickProjectSymbols"),
    ("PickProblems", "PickProblems"),
    ("Explorer", "Explorer"),
    ("Outline", "Outline"),
    ("Preview", "Preview"),
    ("SourceControl", "SourceControl"),
    ("Panel", "Panel"),
    ("Terminal", "Terminal"),
    ("TerminalNew", "TerminalNew"),
    ("Problems", "Problems"),
    ("GitOutput", "GitOutput"),
    ("Agent", "Agent"),
    ("AgentNew", "AgentNew"),
    ("AgentMaximize", "AgentMaximize"),
    ("AgentSend", "AgentSend"),
    ("AgentDiff", "AgentDiff"),
    ("NextChange", "NextChange"),
    ("PreviousChange", "PreviousChange"),
    ("StageChange", "StageChange"),
    ("UndoChange", "UndoChange"),
    ("Rename", "Rename"),
    ("Format", "Format"),
    ("CodeActions", "CodeActions"),
    ("LspInfo", "LspInfo"),
    ("LspRestart", "LspRestart"),
    ("LspLog", "LspLog"),
    ("Hierarchy", "Hierarchy"),
    ("DesignSearch", "DesignSearch"),
    ("TraceDrivers", "TraceDrivers"),
    ("TraceLoads", "TraceLoads"),
    ("DriverEndpoints", "DriverEndpoints"),
    ("LoadEndpoints", "LoadEndpoints"),
    ("DesignUp", "DesignUp"),
    ("DesignSelect", "DesignSelect"),
    ("DesignTop", "DesignTop"),
    ("DesignBuild", "DesignBuild"),
    ("AddToWaves", "AddToWaves"),
    ("OpenWaveform", "OpenWaveform"),
    ("TSInstall", "TSInstall"),
    ("TSUpdate", "TSUpdate"),
    ("TSUninstall", "TSUninstall"),
    ("lua", "lua"),
    ("macro", "mac"),
    ("ConfigReload", "ConfigReload"),
];

/// Those that only change the file's text, which is all that a plugin may do.
const OF_TEXT: &[&str] = &["substitute", "delete", "move", "copy", "t", "sort", "normal", "nohlsearch"];

/// The command that `name` is, or is short for.
fn built_in(name: &str) -> Option<&'static str> {
    NAMES.iter().find(|(long, short)| long.starts_with(name) && name.len() >= short.len()).map(|(long, _)| *long)
}

/// Whether a plugin's command or a macro can have this name, or why not.
pub fn new_name(name: &str) -> Result<(), String> {
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("{name:?} can't be a command's name: that has letters, digits and _, and starts with a letter"));
    }
    // (`:d3` is the third line's.)
    if built_in(name.trim_end_matches(|c: char| c.is_ascii_digit())).is_some() {
        return Err(format!("Eshvi has a command :{name} itself"));
    }
    Ok(())
}

/// `:normal` in a macro in a `:normal`, and so on.
const NORMALS: usize = 50;

impl Core {
    /// Do what was typed after `:`.
    pub(crate) fn execute(&mut self, text: &str) -> Result<(), String> {
        let mut command = ex::parse(text)?;
        let known = |name: &str| self.scripts.command(name).is_some() || (name.len() > 1 && self.scripts.has_macro(name));
        if let Some((name, bang, args)) = command.long.filter(|(name, ..)| known(name)) {
            (command.name, command.bang, command.args) = (name, bang, args);
        }
        let lines = self.lines_of(&command)?;
        if command.name.is_empty() {
            // Only a line's number: go there.
            if let Some((_, to)) = lines {
                self.keys_jump();
                self.go_to_line(Some(to.saturating_sub(1)));
            }
            return Ok(());
        }
        let Some(name) = &built_in(command.name) else { return self.scripts_command(&command, lines) };
        if self.keys.confined && !OF_TEXT.contains(name) {
            return Err(format!("A plugin can't do :{name}, only what changes its file's text"));
        }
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
        if lines.is_some() && !matches!(*name, "substitute" | "delete" | "move" | "copy" | "t" | "sort" | "normal" | "PickGrepWord" | "AgentSend" | "CodeActions") {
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
                Some(path) => self.ask_for(Out::Open { path, split: None, at: None }),
                None => {
                    if !command.bang {
                        self.keep_changes(file)?;
                    }
                    if self.file().path.is_none() {
                        return Err("This file has no name yet".into());
                    }
                    self.ask_for(Out::Read { file });
                }
            },
            "bnext" => drop(self.go_to_tab(None, 1)),
            "bprevious" => drop(self.go_to_tab(None, -1)),
            "split" | "vsplit" => {
                let side = if *name == "split" { Side::Up } else { Side::Left };
                match path() {
                    Some(path) => self.ask_for(Out::Open { path, split: Some(side), at: None }),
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
            "PickGrep" => self.out.push(Out::Grep(Grep::Pattern(words.to_owned()))),
            "PickGrepWord" => {
                let text = match lines {
                    Some(lines) => self.text_of_selection(lines)?,
                    None => search::word_under(&self.file().text, self.view().cursor).map(|(word, _)| word),
                };
                let text = text.filter(|t| !t.is_empty()).ok_or("There is no word here to look for")?;
                self.out.push(Out::Grep(Grep::Text(text)));
            }
            "PickGrepOpen" => self.out.push(Out::Grep(Grep::OpenFiles)),
            "PickSymbols" => drop(self.ask(Ask::Symbols)),
            "PickProjectSymbols" => drop(self.ask(Ask::ProjectSymbols)),
            "PickProblems" => drop(self.ask(Ask::Problems)),
            "Explorer" => self.out.push(Out::Panel(Panel::Explorer)),
            "Outline" => {
                let what = match words {
                    "" | "toggle" => Pane::Toggle,
                    "show" => Pane::Show,
                    "hide" => Pane::Hide,
                    "focus" => Pane::Focus,
                    _ => return Err(format!(":Outline has toggle, show, hide and focus, not {words}")),
                };
                self.out.push(Out::Panel(Panel::Outline(what)));
            }
            "Preview" => match words {
                "" | "side" => self.out.push(Out::Panel(Panel::Preview { beside: !words.is_empty() })),
                _ => return Err(format!(":Preview is for this split, and :Preview side for one beside it, not {words}")),
            },
            "SourceControl" => self.out.push(Out::Panel(Panel::SourceControl)),
            "Panel" => self.out.push(Out::Panel(Panel::Bottom)),
            "Terminal" => self.out.push(Out::Panel(Panel::Terminal)),
            "TerminalNew" => self.out.push(Out::Panel(Panel::NewTerminal)),
            "Problems" => self.out.push(Out::Panel(Panel::Problems)),
            "GitOutput" => self.out.push(Out::Panel(Panel::GitOutput)),
            "Agent" => self.out.push(Out::Panel(Panel::Agent)),
            "AgentNew" => self.out.push(Out::Panel(Panel::NewAgent)),
            "AgentMaximize" => self.out.push(Out::Panel(Panel::MaximizeAgent)),
            "AgentDiff" => self.out.push(Out::Panel(Panel::ProposedEdit)),
            "AgentSend" => {
                let lines = lines.map(|_| (within.start as u32, within.end as u32 - 1));
                self.out.push(Out::Panel(Panel::SendToAgent(lines)));
            }
            "NextChange" => drop(self.on_change(OnChange::Next)),
            "PreviousChange" => drop(self.on_change(OnChange::Previous)),
            "StageChange" => drop(self.on_change(OnChange::Stage)),
            "UndoChange" => drop(self.on_change(OnChange::Undo)),
            "Rename" if words.is_empty() => return Err("It needs the new name (:Rename name)".into()),
            "Rename" => drop(self.ask(Ask::Rename(words.to_owned()))),
            "Format" => drop(self.ask(Ask::Format)),
            "CodeActions" => {
                let part = match lines {
                    // (What was selected, or else these lines.)
                    Some(lines) => self.selected_in(lines).map(|s| self.part_of(s)).unwrap_or_else(|| {
                        let text = &self.file().text;
                        Pos::new(within.start as u32, 0)..text.pos(text.end(within.end - 1))
                    }),
                    None => self.pos()..self.pos(),
                };
                self.ask(Ask::Actions(part));
            }
            "LspInfo" => drop(self.ask(Ask::Info)),
            "LspRestart" => drop(self.ask(Ask::Restart)),
            "LspLog" => drop(self.ask(Ask::Log)),
            "Hierarchy" => self.out.push(Out::Design(Design::Hierarchy)),
            "DesignSearch" => self.out.push(Out::Design(Design::Search)),
            "TraceDrivers" => self.out.push(Out::Design(Design::Trace(Signal::Drivers))),
            "TraceLoads" => self.out.push(Out::Design(Design::Trace(Signal::Loads))),
            "DriverEndpoints" => self.out.push(Out::Design(Design::Endpoints(Signal::Drivers))),
            "LoadEndpoints" => self.out.push(Out::Design(Design::Endpoints(Signal::Loads))),
            "DesignUp" => self.out.push(Out::Design(Design::Up)),
            "DesignSelect" => self.out.push(Out::Design(Design::Select)),
            "DesignTop" => self.out.push(Out::Design(Design::Top(path()))),
            "DesignBuild" => self.out.push(Out::Design(Design::Build(path().ok_or("It needs the build file (:DesignBuild file)")?))),
            "AddToWaves" => self.out.push(Out::Design(Design::AddToWaves { all: command.bang })),
            "OpenWaveform" => self.out.push(Out::Design(Design::OpenWaveform(path().ok_or("It needs the waveforms' file (:OpenWaveform file)")?))),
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
            "lua" if words.is_empty() => return Err(":lua needs code".into()),
            "lua" => return self.run_script(&Call::Code(words.to_owned())).map(drop).map_err(|stopped| stopped.text),
            "macro" => return self.macros(words, command.bang),
            "ConfigReload" => self.out.push(Out::ConfigReload),
            _ => unreachable!("a command in the list"),
        }
        Ok(())
    }

    /// A plugin's command, or a macro with a name.
    fn scripts_command(&mut self, command: &ex::Command, lines: Option<(usize, usize)>) -> Result<(), String> {
        let name = command.name;
        let last = self.file().text.last_line();
        if let Some(takes) = self.scripts.command(name) {
            let here = self.pos().line as usize;
            // (A closed fold is all of its lines.)
            let whole = |from: usize, to: usize| {
                let closed = &self.view().closed;
                Some((closed.first(from), closed.last(to)))
            };
            let lines = match (lines, takes) {
                (Some(_), Lines::None) => return Err(format!(":{name} takes no lines")),
                (Some((0, _)), _) => return Err("There is no line 0".into()),
                (Some((from, to)), _) => whole(from - 1, to - 1),
                (None, Lines::None) => None,
                (None, Lines::Cursor) => whole(here, here),
                (None, Lines::All) => Some((0, last)),
            };
            let call = Call::Command { name: name.to_owned(), lines, bang: command.bang, text: command.args.to_owned() };
            return self.run_script(&call).map(drop).map_err(|stopped| stopped.text);
        }
        if name.len() < 2 || !self.scripts.has_macro(name) {
            return Err(format!("There is no command :{name}"));
        }
        if lines.is_some() || !command.args.trim().is_empty() {
            return Err(format!(":{name} is a macro, and takes nothing"));
        }
        self.play_macro(name, 1)
    }

    /// `:macro save|run|edit|list`
    fn macros(&mut self, args: &str, bang: bool) -> Result<(), String> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let letter = |name: &str| name.len() == 1 && name.starts_with(|c: char| c.is_ascii_lowercase());
        let what = match &words[..] {
            ["list"] => Macro::List,
            ["run", name] => return self.play_macro(name, 1),
            ["edit", name] if self.scripts.has_macro(name) => Macro::Edit((*name).to_owned()),
            ["edit", name] => return Err(format!("There is no macro {name}")),
            [save @ ("save" | "save!"), from @ .., to] if from.len() < 2 && from.iter().all(|f| letter(f)) => {
                let from = from.first().and_then(|f| f.chars().next()).or_else(|| self.keys.letter());
                let from = from.ok_or("Which macro? (:macro save a name)")?;
                if to.len() < 2 {
                    return Err("The name needs two letters at least: one is for q".into());
                }
                new_name(to)?;
                if self.scripts.command(to).is_some() {
                    return Err(format!("A plugin has a command :{to}"));
                }
                if !self.scripts.has_macro(&from.to_string()) {
                    return Err(format!("There is no macro {from}"));
                }
                Macro::Save { from, to: (*to).to_owned(), force: bang || *save == "save!" }
            }
            _ => return Err("It is :macro save name (or save a name), run name, edit name, or list".into()),
        };
        self.out.push(Out::Macro(what));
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

    /// The last selection, if it is the one with these lines, counted from 1.
    fn selected_in(&self, lines: (usize, usize)) -> Option<Selected> {
        self.file().selected.filter(|s| {
            let (a, b) = (s.anchor.line.min(s.cursor.line), s.anchor.line.max(s.cursor.line));
            lines == (a as usize + 1, b as usize + 1)
        })
    }

    /// From the start of a selection to its end.
    pub(crate) fn part_of(&self, s: Selected) -> Range<Pos> {
        let text = &self.file().text;
        let (from, to) = (text.at(s.anchor.min(s.cursor)), text.at(s.anchor.max(s.cursor)));
        let end = text.end(text.line_of(to));
        if s.shape == Shape::Line {
            return text.pos(text.start(text.line_of(from)))..text.pos(end);
        }
        text.pos(from)..text.pos(vimlet::TextSource::next_grapheme(text, to).min(end))
    }

    /// The first line of what was selected last, which `lines` are the lines of (`:'<,'>`).
    fn text_of_selection(&self, lines: (usize, usize)) -> Result<Option<String>, String> {
        let Some(s) = self.selected_in(lines) else { return Err("It takes the lines of a selection only".into()) };
        let text = &self.file().text;
        let (from, to) = (text.at(s.anchor.min(s.cursor)), text.at(s.anchor.max(s.cursor)));
        let line = text.line_of(from);
        let (start, end) = (text.start(line), text.end(line));
        let past = |at: usize| vimlet::TextSource::next_grapheme(text, at).min(end);
        let range = match s.shape {
            vimlet::Shape::Line => return Ok(Some(text.line(line).trim().to_owned())),
            vimlet::Shape::Character => from..past(to.min(end)),
            // (The columns of its two corners.)
            vimlet::Shape::Block { .. } => {
                let column = |byte: u32| text.at(Pos::new(line as u32, byte)).min(end);
                let (a, b) = (column(s.anchor.byte), column(s.cursor.byte));
                a.min(b)..past(a.max(b))
            }
        };
        Ok(Some(text.line(line)[range.start - start..range.end - start].to_owned()))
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
        let keys: Vec<Key> = keys.chars().map(Key::typing).collect();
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
        self.ask_for(Out::Write { file, path, force });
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
