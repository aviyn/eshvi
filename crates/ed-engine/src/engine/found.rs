//! The list of places that `]q` goes through: from a search in files, `:g/pattern/` or `:make`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use ed_proto::{Edit, Event, FileId, Found, FoundPlace, Jump, Pane, Panel, Pos, Severity};
use guard::program::{self, Stop};

use super::State;
use crate::make;

/// A build that runs. It ends with the window.
pub struct Making {
    number: u64,
    /// As it was typed.
    what: String,
    stop: Stop,
}

impl Drop for Making {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

/// How a build ended.
pub struct Made {
    number: u64,
    output: std::io::Result<Output>,
}

#[derive(Default)]
pub struct Places {
    list: Found,
    /// The GUI doesn't have it yet.
    new: bool,
    making: Option<Making>,
    builds: u64,
}

impl Places {
    /// Places after a change move with their lines. (In the changed line itself they stay.)
    fn edited(&mut self, path: &Path, edits: &[Edit]) {
        let list = &mut self.list;
        for edit in edits.iter().filter(|e| e.new_end.line != e.old_end.line) {
            let there = |p: &FoundPlace| p.path == path && p.pos > edit.start;
            if !list.places.iter().any(there) {
                continue;
            }
            for place in Arc::make_mut(&mut list.places).iter_mut().filter(|p| there(p)) {
                let pos = &mut place.pos;
                *pos = match *pos >= edit.old_end {
                    true if pos.line == edit.old_end.line => Pos::new(edit.new_end.line, pos.byte - edit.old_end.byte + edit.new_end.byte),
                    true => Pos::new(pos.line - edit.old_end.line + edit.new_end.line, pos.byte),
                    false => edit.start,
                };
            }
            self.new = true;
        }
    }

    pub fn renamed(&mut self, from: &Path, to: &Path) {
        if self.list.places.iter().any(|p| p.path.starts_with(from)) {
            for place in Arc::make_mut(&mut self.list.places) {
                if let Ok(rest) = place.path.strip_prefix(from) {
                    place.path = if rest.as_os_str().is_empty() { to.to_owned() } else { to.join(rest) };
                }
            }
            self.new = true;
        }
    }
}

/// Those of one file together, where its first one is.
fn by_file(places: Vec<FoundPlace>) -> Vec<FoundPlace> {
    let mut files: Vec<(PathBuf, Vec<FoundPlace>)> = Vec::new();
    let mut known = std::collections::HashMap::new();
    for place in places {
        let at = *known.entry(place.path.clone()).or_insert_with(|| {
            files.push((place.path.clone(), Vec::new()));
            files.len() - 1
        });
        files[at].1.push(place);
    }
    files.into_iter().flat_map(|(_, places)| places).collect()
}

fn count(n: usize, one: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {one}s")),
    }
}

impl State {
    pub(super) fn show_found(&mut self) {
        if std::mem::take(&mut self.found.new) {
            self.events.push(Event::Found(self.found.list.clone()));
        }
    }

    pub(super) fn set_found(&mut self, title: String, places: Vec<FoundPlace>) {
        self.found.list = Found { title, places: by_file(places).into(), at: None };
        self.found.new = true;
    }

    /// `:g/pattern/`: the lines that have it.
    pub(super) fn found_lines(&mut self, title: String, file: FileId, at: Vec<Pos>) {
        let Some(path) = self.path(file) else { return self.complain("This file has no name yet, so there can't be a list of its lines (:w name)") };
        let text = self.core.text(file);
        let lines: Vec<&str> = text.split('\n').collect();
        let place = |pos: Pos| FoundPlace { path: path.clone(), pos, text: lines.get(pos.line as usize).map_or("", |l| l.trim()).to_owned(), severity: None };
        let places: Vec<FoundPlace> = at.into_iter().map(place).collect();
        self.say(format!("{} (]q goes to the next)", count(places.len(), "line").unwrap_or_default()));
        self.set_found(title, places);
        self.events.push(Event::Panel(Panel::Found(Pane::Show)));
    }

    pub(super) fn go_to_found(&mut self, jump: Jump) {
        let (count, at) = (self.found.list.places.len(), self.found.list.at);
        if count == 0 {
            return self.complain("Nothing was found yet: a search in files, :g/pattern/ or :make gives a list");
        }
        let last = count - 1;
        let to = match (jump, at) {
            (Jump::Next(_), Some(at)) if at == last => return self.events.push(Event::Place("This is the last place found".into())),
            (Jump::Previous(_), Some(0)) => return self.events.push(Event::Place("This is the first place found".into())),
            (Jump::Next(n), at) => at.map_or(n.max(1) - 1, |at| at.saturating_add(n)).min(last),
            (Jump::Previous(n), at) => at.unwrap_or(count).saturating_sub(n),
            (Jump::First, _) => 0,
            (Jump::Last, _) => last,
            (Jump::To(to), at) => to.or(at).unwrap_or(0).min(last),
        };
        let place = self.found.list.places[to].clone();
        self.found.list.at = Some(to);
        self.found.new = true;
        if self.opened(&place.path).is_none() && !place.path.is_file() {
            return self.complain(format!("{} isn't there any more", place.path.display()));
        }
        self.open(&place.path, None, Some(place.pos));
        self.events.push(Event::Place(format!("{} of {count}: {}", to + 1, place.text)));
    }

    pub(super) fn move_found(&mut self, file: FileId, edits: &[Edit]) {
        if let Some(path) = self.path(file).filter(|_| !self.found.list.places.is_empty()) {
            self.found.edited(&path, edits);
        }
    }

    // `:make`

    pub(super) fn make(&mut self, args: &str) {
        if let Some(making) = &self.found.making {
            return self.complain(format!("{} still runs (:MakeStop stops it)", making.what));
        }
        let what = format!("{} {args}", self.core.options().makeprg).trim().to_owned();
        let mut command = Command::new("sh");
        // (In one stream, so that everything is in its order.)
        command.arg("-c").arg(format!("(\n{what}\n) 2>&1")).current_dir(self.folder()).stdin(Stdio::null());
        self.found.builds += 1;
        let (number, stop, tell) = (self.found.builds, Stop::default(), self.itself.clone());
        let stops = stop.clone();
        let work = move || {
            let run = guard::job("a build", || program::output(&mut command, None, &stops, None));
            let output = run.unwrap_or_else(|| Err(std::io::Error::other("something went wrong in Eshvi itself")));
            drop(tell.send(crate::In::Made(Made { number, output })));
        };
        if let Err(why) = std::thread::Builder::new().name("make".into()).spawn(work) {
            return self.complain(format!("{what} can't be run: {why}"));
        }
        let unsaved = self.core.files().into_iter().filter(|f| self.core.modified(*f)).count();
        let without = count(unsaved, "file").map_or(String::new(), |n| format!(", without what isn't saved in {n}"));
        self.say(format!("{what} runs{without}"));
        self.found.making = Some(Making { number, what, stop });
    }

    pub(super) fn stop_make(&mut self) {
        match &self.found.making {
            // (It is said when it has ended.)
            Some(making) => making.stop.stop(),
            None => self.say("No build runs"),
        }
    }

    pub(super) fn made(&mut self, made: Made) {
        let Some(making) = self.found.making.take_if(|m| m.number == made.number) else { return };
        let what = making.what.clone();
        let output = match made.output {
            Ok(_) if making.stop.is_stopped() => return self.say(format!("{what} was stopped")),
            Ok(output) => output,
            Err(why) => return self.complain(format!("{what} can't be run: {why}")),
        };
        let said = String::from_utf8_lossy(&output.stdout);
        let places = make::places(&said, self.folder());
        if places.is_empty() {
            // (What was found before is about how it was before.)
            self.set_found(what.clone(), places);
            if output.status.success() {
                return self.say(format!("{what}: nothing is wrong"));
            }
            let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
            let end = lines[lines.len().saturating_sub(8)..].join("\n");
            return self.complain(format!("{what} failed\n{end}").trim_end().to_owned());
        }
        let of = |severity| places.iter().filter(|p| p.severity == Some(severity)).count();
        let (errors, warnings) = (of(Severity::Error), of(Severity::Warning));
        let counts: Vec<String> = [count(errors, "error"), count(warnings, "warning")].into_iter().flatten().collect();
        let counts = if counts.is_empty() { count(places.len(), "place").unwrap_or_default() } else { counts.join(", ") };
        self.message(!output.status.success(), format!("{what}: {counts} (]q goes to the next)"));
        self.set_found(what, places);
        self.events.push(Event::Panel(Panel::Found(Pane::Show)));
    }
}
