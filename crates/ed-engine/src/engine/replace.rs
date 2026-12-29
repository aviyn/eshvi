//! `:Replace`: in all files that a search found, once the user has seen what that changes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed_core::Replacement;
use ed_proto::{Event, Swap};

use super::State;
use crate::{changes, disk};

impl State {
    /// What is in the file now: here, where it is open, or on disk. (Its last line has an end, so
    /// that nothing is made of that where the texts are shown.)
    fn text_now(&self, path: &Path) -> Result<Arc<str>, String> {
        match self.opened(path) {
            Some(file) => Ok(format!("{}\n", self.core.text(file)).into()),
            None => match disk::read(path)? {
                Some((text, _)) => Ok(format!("{}\n", Replacement::text(&text)).into()),
                None => Err("it isn't there any more".into()),
            },
        }
    }

    pub(super) fn plan_replace(&mut self, old: String, new: String, mut files: Vec<PathBuf>) {
        let replacement = match Replacement::new(&old, &new) {
            Ok(replacement) => replacement,
            Err(why) => return self.complain(why),
        };
        // (What isn't saved in them the search didn't see.)
        let open = self.core.files().into_iter().filter(|f| self.core.modified(*f)).filter_map(|f| self.path(f));
        let open: Vec<PathBuf> = open.filter(|p| self.folders.iter().any(|f| p.starts_with(f)) && !files.contains(p)).collect();
        files.extend(open);
        files.sort();
        files.dedup();
        let (mut swaps, mut places, mut unread) = (Vec::new(), 0, Vec::new());
        for path in files {
            match self.text_now(&path) {
                Ok(text) => {
                    let body = text.strip_suffix('\n').unwrap_or(&text);
                    let Some((new, count)) = replacement.of(body) else { continue };
                    if new != body {
                        places += count;
                        swaps.push(Swap { path, new: format!("{new}\n").into(), old: text });
                    }
                }
                Err(why) => unread.push(format!("{} is left out: {why}", path.display())),
            }
        }
        if !unread.is_empty() {
            self.complain(unread.join("\n"));
        }
        if swaps.is_empty() {
            return self.complain(format!("Not found: {old}"));
        }
        self.events.push(Event::Replacing { old, new, files: swaps, places });
    }

    /// Do it, but for files that were changed since it was looked at.
    pub(super) fn replace(&mut self, swaps: Vec<Swap>) {
        let (mut all, mut other) = (Vec::new(), Vec::new());
        for Swap { path, old, new } in swaps {
            match self.text_now(&path) {
                Ok(now) if now == old => all.push((path, changes::between(&old, &new))),
                Ok(_) => other.push(format!("{} was changed meanwhile, and nothing is replaced in it", path.display())),
                Err(why) => other.push(format!("Nothing is replaced in {}: {why}", path.display())),
            }
        }
        match self.apply_all(all) {
            Ok(made) => {
                other.extend(made.wrong);
                if other.is_empty() || !made.files.is_empty() {
                    self.say(match made.files.len() {
                        1 => "Replaced in 1 file, which isn't saved yet (:wa saves it)".to_owned(),
                        n => format!("Replaced in {n} files, which aren't saved yet (:wa saves them)"),
                    });
                }
            }
            Err(why) => other.push(format!("Nothing was replaced: {why}")),
        }
        if !other.is_empty() {
            self.complain(other.join("\n"));
        }
    }
}
