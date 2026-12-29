//! The `:` commands.

use std::ops::Range;

use ed_proto::{Design, Jump, Key, Lines, List, Pane, Pos, Signal};
use vimlet::{Register, Shape};

use crate::ex::{self, Address, Base};
use crate::file::Selected;
use crate::registers::Name;
use crate::scripts::Call;
use crate::substitute::{split, Replacement};
use crate::{search, Ask, Core, Grep, Languages, Macro, OnChange, Out, Panel};

/// Whether a command takes something after its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    Nothing,
    Maybe,
    /// It does nothing without.
    Something,
}

/// A `:` command, for a list of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct About {
    pub name: String,
    pub takes: Takes,
    /// It can be given lines, such as those selected.
    pub lines: bool,
    pub what: String,
}

/// How a command is done.
#[derive(Clone, Debug)]
pub enum Does {
    /// By `execute`.
    Own,
    /// By whoever is told this.
    Tell(Out),
    /// By a language server.
    Asks(Ask),
    /// To the change at the cursor.
    Change(OnChange),
}

use Does::{Asks, Change, Own, Tell};
use Takes::{Maybe, Nothing, Something};

/// The names, the shortest way to write each, what they take, what they do for a list of them,
/// and how.
pub const NAMES: &[(&str, &str, Takes, &str, Does)] = &[
    ("write", "w", Maybe, "Save the file", Own),
    ("wall", "wa", Nothing, "Save all files", Own),
    ("wq", "wq", Maybe, "Save the file and close it", Own),
    ("xit", "x", Maybe, "Save the file if it was changed, and close it", Own),
    ("quit", "q", Nothing, "Close the split, or the file if it is its last", Own),
    ("close", "clo", Nothing, "Close the split; its file stays open", Own),
    ("qall", "qa", Nothing, "Quit", Own),
    ("quitall", "quita", Nothing, "Quit", Own),
    ("edit", "e", Maybe, "Open a file, or read this one again", Own),
    ("bnext", "bn", Nothing, "The next tab", Own),
    ("bprevious", "bp", Nothing, "The previous tab", Own),
    ("bdelete", "bd", Nothing, "Close the file, in all splits", Own),
    ("split", "sp", Maybe, "A split below, with this file or another", Own),
    ("vsplit", "vs", Maybe, "A split beside this one, with this file or another", Own),
    ("only", "on", Nothing, "Close the other splits", Own),
    ("substitute", "s", Maybe, "Replace what a pattern matches: s/old/new/g", Own),
    ("global", "g", Something, "Do a command on each line that a pattern matches: g/old/d", Own),
    ("vglobal", "v", Something, "Do a command on each line that a pattern doesn't match: v/keep/d", Own),
    ("delete", "d", Maybe, "Delete lines", Own),
    ("move", "m", Something, "Move lines to after a line", Own),
    ("copy", "co", Something, "Copy lines to after a line", Own),
    ("t", "t", Something, "Copy lines to after a line", Own),
    ("sort", "sor", Maybe, "Sort lines", Own),
    ("normal", "norm", Something, "Type keys, on each of the lines given", Own),
    ("nohlsearch", "noh", Nothing, "Don't mark what was searched for any more", Own),
    ("set", "se", Something, "Change an option: set number", Own),
    ("PickFiles", "PickFiles", Nothing, "Go to a file", Tell(Out::PickFiles)),
    ("PickOpen", "PickOpen", Nothing, "Go to an open file", Tell(Out::List(List::OpenFiles))),
    ("PickRecent", "PickRecent", Nothing, "Go to a file that was open before", Tell(Out::List(List::RecentFiles))),
    ("PickFolders", "PickFolders", Nothing, "Open a folder that was open before", Tell(Out::List(List::RecentFolders))),
    ("PickGitFiles", "PickGitFiles", Nothing, "Go to a file that git knows", Tell(Out::List(List::GitFiles))),
    ("PickGrep", "PickGrep", Maybe, "Search in files", Own),
    ("PickGrepWord", "PickGrepWord", Nothing, "Search in files for the word or the selection", Own),
    ("PickGrepOpen", "PickGrepOpen", Nothing, "Search in the open files", Tell(Out::Grep(Grep::OpenFiles))),
    ("Replace", "Replace", Something, "Replace in all files, after a look at the changes: Replace/old/new/", Own),
    ("make", "mak", Maybe, "Run the build (:set makeprg=make), and list what is wrong", Own),
    ("MakeStop", "MakeStop", Nothing, "Stop the build", Tell(Out::StopMake)),
    ("BuildOutput", "BuildOutput", Nothing, "Show what the build said, or hide it", Tell(Out::Panel(Panel::BuildOutput(Pane::Toggle)))),
    ("Found", "Found", Nothing, "Show the places found, or hide them", Tell(Out::Panel(Panel::Found(Pane::Toggle)))),
    ("copen", "cope", Nothing, "Show the places found", Tell(Out::Panel(Panel::Found(Pane::Focus)))),
    ("cclose", "ccl", Nothing, "Hide the places found", Tell(Out::Panel(Panel::Found(Pane::Hide)))),
    ("cnext", "cn", Nothing, "The next place found", Tell(Out::GoToFound(Jump::Next(1)))),
    ("cprevious", "cp", Nothing, "The place found before", Tell(Out::GoToFound(Jump::Previous(1)))),
    ("cfirst", "cfir", Nothing, "The first place found", Tell(Out::GoToFound(Jump::First))),
    ("clast", "cla", Nothing, "The last place found", Tell(Out::GoToFound(Jump::Last))),
    ("cc", "cc", Maybe, "The place found with this number", Own),
    ("PickLines", "PickLines", Nothing, "Go to a line of the file", Tell(Out::List(List::Lines))),
    ("PickSymbols", "PickSymbols", Nothing, "Go to a name in the file", Asks(Ask::Symbols)),
    ("PickProjectSymbols", "PickProjectSymbols", Nothing, "Go to a name in the project", Asks(Ask::ProjectSymbols)),
    ("PickProblems", "PickProblems", Nothing, "Go to a problem", Asks(Ask::Problems)),
    ("PickMarks", "PickMarks", Nothing, "Go to a mark", Tell(Out::List(List::Marks))),
    ("PickJumps", "PickJumps", Nothing, "Go back to a place", Tell(Out::List(List::Jumps))),
    ("PickRegisters", "PickRegisters", Nothing, "Paste a register", Tell(Out::List(List::Registers))),
    ("PickKeymaps", "PickKeymaps", Nothing, "The keymaps, and what they do", Tell(Out::List(List::Keymaps))),
    ("PickUndo", "PickUndo", Nothing, "Go back to before a change, or after one again", Tell(Out::List(List::Undo))),
    ("PickCommands", "PickCommands", Nothing, "Everything that can be done", Tell(Out::List(List::Commands))),
    ("PickCommandHistory", "PickCommandHistory", Nothing, "Do a : command again", Tell(Out::List(List::CommandHistory))),
    ("PickSearchHistory", "PickSearchHistory", Nothing, "Search for something again", Tell(Out::List(List::SearchHistory))),
    ("PickFileHistory", "PickFileHistory", Nothing, "The commits that changed the file", Tell(Out::List(List::FileHistory))),
    ("PickLineHistory", "PickLineHistory", Nothing, "The commits that changed the line", Tell(Out::List(List::LineHistory))),
    ("PickThemes", "PickThemes", Nothing, "Choose the colors", Tell(Out::List(List::Themes))),
    ("PickAgain", "PickAgain", Nothing, "The last list again, as it was left", Tell(Out::List(List::Again))),
    ("Keys", "Keys", Nothing, "Show what can be typed", Tell(Out::NextKeys)),
    ("Explorer", "Explorer", Nothing, "Show the explorer, or hide it", Tell(Out::Panel(Panel::Explorer))),
    ("Outline", "Outline", Maybe, "Show what the file defines, or hide it", Own),
    ("Preview", "Preview", Maybe, "Show Markdown as a page, or as text", Own),
    ("SourceControl", "SourceControl", Nothing, "Show Source Control, or hide it", Tell(Out::Panel(Panel::SourceControl))),
    ("Panel", "Panel", Nothing, "Show the panel at the bottom, or hide it", Tell(Out::Panel(Panel::Bottom))),
    ("Terminal", "Terminal", Nothing, "Show the terminals, or hide them", Tell(Out::Panel(Panel::Terminal))),
    ("TerminalNew", "TerminalNew", Nothing, "Another terminal", Tell(Out::Panel(Panel::NewTerminal))),
    ("Problems", "Problems", Nothing, "Show the problems, or hide them", Tell(Out::Panel(Panel::Problems))),
    ("GitCancel", "GitCancel", Nothing, "Stop what git is doing (a commit, a push)", Tell(Out::Panel(Panel::CancelGit))),
    ("GitOutput", "GitOutput", Nothing, "Show what git said, or hide it", Tell(Out::Panel(Panel::GitOutput))),
    ("Agent", "Agent", Nothing, "Show the agent, or hide it", Tell(Out::Panel(Panel::Agent))),
    ("AgentNew", "AgentNew", Nothing, "Another agent", Tell(Out::Panel(Panel::NewAgent))),
    ("AgentMaximize", "AgentMaximize", Nothing, "Give the agent the splits' room, or take it back", Tell(Out::Panel(Panel::MaximizeAgent))),
    ("AgentSend", "AgentSend", Nothing, "Send the file or the selection to the agent", Own),
    ("AgentDiff", "AgentDiff", Nothing, "Show the edit that the agent waits for an answer about", Tell(Out::Panel(Panel::ProposedEdit))),
    ("NextChange", "NextChange", Nothing, "The next change since the last commit", Change(OnChange::Next)),
    ("PreviousChange", "PreviousChange", Nothing, "The previous change since the last commit", Change(OnChange::Previous)),
    ("StageChange", "StageChange", Nothing, "Stage the change at the cursor", Change(OnChange::Stage)),
    ("UndoChange", "UndoChange", Nothing, "Undo the change at the cursor", Change(OnChange::Undo)),
    ("Rename", "Rename", Something, "Rename what is at the cursor, wherever it is used", Own),
    ("Format", "Format", Nothing, "Format the file", Asks(Ask::Format)),
    ("CodeActions", "CodeActions", Nothing, "What can be done about the cursor's place", Own),
    ("LspInfo", "LspInfo", Nothing, "The language servers for this file", Asks(Ask::Info)),
    ("LspRestart", "LspRestart", Nothing, "Start this file's language servers again", Asks(Ask::Restart)),
    ("LspLog", "LspLog", Nothing, "Open what the language servers said", Asks(Ask::Log)),
    ("Log", "Log", Nothing, "Open what Eshvi itself wrote down, for when something goes wrong", Tell(Out::Panel(Panel::Log))),
    ("Hierarchy", "Hierarchy", Nothing, "Show the design's hierarchy, or hide it", Tell(Out::Design(Design::Hierarchy))),
    ("DesignSearch", "DesignSearch", Nothing, "Go to something in the design", Tell(Out::Design(Design::Search))),
    ("TraceDrivers", "TraceDrivers", Nothing, "What drives the signal at the cursor", Tell(Out::Design(Design::Trace(Signal::Drivers)))),
    ("TraceLoads", "TraceLoads", Nothing, "What the signal at the cursor drives", Tell(Out::Design(Design::Trace(Signal::Loads)))),
    ("DriverEndpoints", "DriverEndpoints", Nothing, "Where what drives the signal starts", Tell(Out::Design(Design::Endpoints(Signal::Drivers)))),
    ("LoadEndpoints", "LoadEndpoints", Nothing, "Where what the signal drives ends", Tell(Out::Design(Design::Endpoints(Signal::Loads)))),
    ("DesignUp", "DesignUp", Nothing, "Where this module is used", Tell(Out::Design(Design::Up))),
    ("DesignSelect", "DesignSelect", Nothing, "Choose which instance of this module is meant", Tell(Out::Design(Design::Select))),
    ("DesignTop", "DesignTop", Maybe, "Choose the design's top module", Own),
    ("DesignBuild", "DesignBuild", Something, "Read the design from a build file", Own),
    ("AddToWaves", "AddToWaves", Nothing, "Add the signal at the cursor to the waveforms", Own),
    ("OpenWaveform", "OpenWaveform", Something, "Open a file with waveforms", Own),
    ("TSInstall", "TSInstall", Something, "Get the colors of a language", Own),
    ("TSUpdate", "TSUpdate", Maybe, "Get newer colors for languages", Own),
    ("TSUninstall", "TSUninstall", Something, "Remove the colors of a language", Own),
    ("lua", "lua", Something, "Run Lua", Own),
    ("macro", "mac", Something, "save, run, edit or list macros", Own),
    ("Snippets", "Snippets", Nothing, "Open your snippets for this language", Tell(Out::Snippets)),
    ("ConfigReload", "ConfigReload", Nothing, "Read the settings and plugins again", Tell(Out::ConfigReload)),
];

/// Those that lines can be given to.
pub const OF_LINES: &[&str] = &["substitute", "delete", "move", "copy", "t", "sort", "normal", "global", "vglobal", "PickGrepWord", "AgentSend", "CodeActions"];

/// Those that only change the file's text, which is all that a plugin may do.
pub const OF_TEXT: &[&str] = &["substitute", "delete", "move", "copy", "t", "sort", "normal", "nohlsearch", "global", "vglobal"];

/// The command that `name` is, or is short for.
pub fn built_in(name: &str) -> Option<&'static str> {
    NAMES.iter().find(|(long, short, ..)| long.starts_with(name) && name.len() >= short.len()).map(|(long, ..)| *long)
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
        if lines.is_some() && !OF_LINES.contains(name) {
            return Err(format!(":{name} takes no lines"));
        }
        // (A closed fold is all of its lines, but `:g` finds each of them.)
        let within = match *name {
            "global" | "vglobal" if lines.is_none() => 0..self.file().text.lines(),
            _ if self.keys.global => within,
            "substitute" | "delete" | "move" | "copy" | "t" | "sort" => {
                let closed = &self.view().closed;
                closed.first(within.start)..closed.last(within.end - 1) + 1
            }
            _ => within,
        };
        let file = self.view().file;
        match NAMES.iter().find(|(long, ..)| long == name).map(|(.., does)| does) {
            Some(Tell(out)) => {
                self.out.push(out.clone());
                return Ok(());
            }
            Some(Asks(ask)) => {
                self.ask(ask.clone());
                return Ok(());
            }
            Some(Change(what)) => {
                self.on_change(*what);
                return Ok(());
            }
            Some(Own) | None => {}
        }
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
            "bdelete" => {
                if !command.bang {
                    self.keep_changes(file)?;
                }
                self.close_file(file);
            }
            "split" | "vsplit" => {
                let side = self.options.side(*name == "vsplit");
                match path() {
                    Some(path) => self.ask_for(Out::Open { path, split: Some(side), at: None }),
                    None => self.split(side),
                }
            }
            "only" => self.only(),
            "substitute" => return self.substitute(args, within),
            "global" | "vglobal" => return self.global(args, within, command.bang || *name == "vglobal"),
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
            "PickGrep" => self.out.push(Out::Grep(Grep::Pattern(words.to_owned()))),
            "PickGrepWord" => {
                let text = match lines {
                    Some(lines) => self.text_of_selection(lines)?,
                    None => search::word_under(&self.file().text, self.view().cursor).map(|(word, _)| word),
                };
                let text = text.filter(|t| !t.is_empty()).ok_or("There is no word here to look for")?;
                self.out.push(Out::Grep(Grep::Text(text)));
            }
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
            "AgentSend" => {
                let lines = lines.map(|_| (within.start as u32, within.end as u32 - 1));
                self.out.push(Out::Panel(Panel::SendToAgent(lines)));
            }
            "Replace" => {
                let ([old, new], flags) = split(args).ok_or("It needs what to replace (:Replace/old/new/)")?;
                if old.is_empty() {
                    return Err("It needs what to replace (:Replace/old/new/)".into());
                }
                if !matches!(flags.trim(), "" | "g") {
                    return Err(format!(":Replace has no flags, not {}", flags.trim()));
                }
                // (What is wrong with it is said before the files are looked through.)
                Replacement::new(&old, &new)?;
                self.out.push(Out::Replace { old, new });
            }
            "make" => self.out.push(Out::Make(words.to_owned())),
            "cc" => {
                let number = path().map(|n| n.parse::<usize>().ok().filter(|n| *n > 0).ok_or_else(|| format!("Not a number: {n}"))).transpose()?;
                self.out.push(Out::GoToFound(Jump::To(number.map(|n| n - 1))));
            }
            "Rename" if words.is_empty() => return Err("It needs the new name (:Rename name)".into()),
            "Rename" => drop(self.ask(Ask::Rename(words.to_owned()))),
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
            Base::Number(n) => i64::try_from(n).unwrap_or(i64::MAX),
            Base::Here => self.pos().line as i64 + 1,
            Base::Last => text.lines() as i64,
            Base::Mark(name) => self.mark(name).ok_or_else(|| format!("The mark {name} isn't set"))?.line as i64 + 1,
        };
        let line = base.saturating_add(address.offset);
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
            self.registers.delete(register, deleted, false);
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
        // (A program has its arguments with it.)
        let program = ["makeprg=", "mp="].iter().any(|name| args.starts_with(name));
        let all: Vec<&str> = if program { vec![args] } else { args.split_whitespace().collect() };
        for arg in all {
            // What it says about indentation and looks is this file's and this split's.
            let mut options = self.options.clone();
            (options.indent, options.look) = (self.file().indent, self.view().look);
            let before = options.clone();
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
            self.registers.shared = options.clipboard;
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
