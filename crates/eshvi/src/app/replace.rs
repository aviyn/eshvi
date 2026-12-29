//! `:Replace`: the files that have something are looked for, what it changes in them is shown
//! as a diff, and the user leaves out what isn't wanted before it is done.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed_proto::{Command, Swap};
use ui::diff_view::{reverted, Edit, FileSpec, Files, Mode, Request, Side, Status};
use ui::picker::grep::{Grep, Msg, Scope, MAX_MATCHES};

use super::Window;

/// The search for the files.
pub struct Search {
    grep: Grep,
    old: String,
    new: String,
    folder: PathBuf,
    files: BTreeSet<PathBuf>,
}

/// What the file search takes for a pattern of the editor's.
fn pattern(old: &str) -> Result<String, &'static str> {
    let (mut out, mut flag) = (String::new(), "");
    let mut chars = old.chars();
    while let Some(c) = chars.next() {
        match (c, (c == '\\').then(|| chars.next()).flatten()) {
            (_, Some('c')) => flag = "(?i)",
            (_, Some('C')) if flag.is_empty() => flag = "(?-i)",
            (_, Some('C')) => {}
            (_, Some('/')) => out.push('/'),
            (_, Some('n')) => return Err("In all files it can only look for what is in one line, without \\n"),
            (c, next) => out.extend(std::iter::once(c).chain(next)),
        }
    }
    Ok(format!("{flag}{out}"))
}

/// `text` as a pattern that only it matches, with what `:Replace/` ends at escaped.
pub fn as_pattern(text: &str, literal: bool) -> String {
    let special = |c: char| c == '/' || (literal && r"\.+*?()|[]{}^$#&-~".contains(c));
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && !literal {
            out.extend(std::iter::once(c).chain(chars.next()));
            continue;
        }
        out.extend(special(c).then_some('\\').into_iter().chain([c]));
    }
    out
}

/// The folder that all these files are in.
fn above(files: &[Swap]) -> PathBuf {
    let mut top = files.first().and_then(|f| f.path.parent()).unwrap_or(Path::new("/")).to_owned();
    while !files.iter().all(|f| f.path.starts_with(&top)) && top.pop() {}
    top
}

impl Window {
    /// The command line, with this much of `:Replace` typed.
    pub(super) fn type_replace(&mut self, old: Option<String>) {
        self.go_to_text();
        let keys = old.map_or(String::new(), |old| format!("{}/", old.replace('<', "<lt>")));
        self.send(Command::Keys(format!("<Esc>:Replace/{keys}")));
    }

    pub(super) fn look_to_replace(&mut self, ctx: &egui::Context, old: String, new: String) {
        let Some(folder) = self.folder_to_search() else { return };
        let what = match pattern(&old) {
            Ok(what) => what,
            Err(why) => return self.complain(why),
        };
        let others = self.explorer.folders().into_iter().map(|(_, f)| f).filter(|f| *f != folder);
        let folders = std::iter::once(folder.clone()).chain(others).collect();
        // (Another one that still goes on ends.)
        self.to_replace = Grep::start(Scope::Tree(folders), &what, false, super::repaint(ctx)).map(|grep| Search { grep, old, new, folder, files: BTreeSet::new() });
    }

    pub(super) fn follow_replace(&mut self) {
        let Some(search) = &mut self.to_replace else { return };
        let mut done = None;
        while let Ok(said) = search.grep.found.try_recv() {
            match said {
                Msg::Hits(hits) => search.files.extend(hits.into_iter().map(|h| search.folder.join(h.path))),
                Msg::Done { capped } => done = Some(capped),
            }
        }
        let Some(capped) = done else { return };
        let Some(Search { old, new, files, .. }) = self.to_replace.take() else { return };
        if capped {
            self.editor.push_message("wmsg", &format!("More than {MAX_MATCHES} lines have it: these are only some of the files. The same again finds the others."));
        }
        self.send(Command::PlanReplace { old, new, files: files.into_iter().collect() });
    }

    /// What it would change, to look at.
    pub(super) fn show_replacing(&mut self, ctx: &egui::Context, old: &str, new: &str, swaps: Vec<Swap>, places: usize) {
        let top = self.folder.clone().filter(|f| swaps.iter().all(|s| s.path.starts_with(f))).unwrap_or_else(|| above(&swaps));
        let file = |s: &Swap| FileSpec {
            path: s.path.strip_prefix(&top).unwrap_or(&s.path).to_string_lossy().into_owned(),
            old_path: None,
            status: Status::Modified,
            left: Side::Text(s.old.clone()),
            right: Side::Text(s.new.clone()),
        };
        let files = Files::List(swaps.iter().map(file).collect());
        let compared = format!("Replace {old} with {} ({places} {})", if new.is_empty() { "nothing" } else { new }, if places == 1 { "place" } else { "places" });
        // (What is typed in the view that shows can't be written: that one stays.)
        if !self.typing_done() {
            return self.complain("Nothing is replaced: what is typed in the diff is to be finished first");
        }
        self.open_diff(ctx, Request { top, compared, files, focus: None, mode: Mode::Replace });
        if let Some(diff) = &mut self.diff {
            diff.swaps = Some(swaps);
        }
    }

    /// Some lines of what is to be there instead become others. Whether the view is of that.
    pub(super) fn change_replacing(&mut self, edit: &Edit) -> bool {
        let Some(diff) = &mut self.diff else { return false };
        let Some(swaps) = &mut diff.swaps else { return false };
        let Edit::Revert { path, start, expect, put } = edit else { return true };
        let full = diff.view.top.join(path);
        let swap = swaps.iter_mut().find(|s| s.path == full);
        match swap.and_then(|s| reverted(&s.new, *start, expect, put).map(|new| (s, new))) {
            Some((swap, new)) => {
                swap.new = Arc::from(new);
                diff.view.propose(path, swap.new.clone());
            }
            None => diff.view.cancel_edit(),
        }
        true
    }

    /// Do what is left of it.
    pub(super) fn replace_shown(&mut self) {
        if !self.typing_done() {
            return;
        }
        let Some(mut swaps) = self.diff.as_mut().and_then(|d| d.swaps.take()) else { return };
        self.close_diff();
        swaps.retain(|s| s.old != s.new);
        if swaps.is_empty() {
            return self.editor.push_message("echo", "Everything was left out, so nothing is replaced");
        }
        self.send(Command::Replace(swaps));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_of_the_editors_for_the_file_search() {
        assert_eq!(pattern(r"a\/b\.c").unwrap(), r"a/b\.c");
        assert_eq!(pattern(r"\cAb").unwrap(), "(?i)Ab");
        assert_eq!(pattern(r"ab\C\\n").unwrap(), r"(?-i)ab\\n");
        assert!(pattern(r"a\nb").is_err());
    }

    #[test]
    fn what_was_looked_for_as_a_pattern() {
        assert_eq!(as_pattern("a/b.c(x)", true), r"a\/b\.c\(x\)");
        assert_eq!(as_pattern(r"a/b.\d\/", false), r"a\/b.\d\/");
        for text in ["a.b", r"\d+", "x{1}[2]", "$a ^b & #c ~ - d"] {
            let found = ed_core::Replacement::new(&as_pattern(text, true), "!").unwrap().of(text);
            assert_eq!(found, Some(("!".into(), 1)), "{text}");
        }
    }

    #[test]
    fn the_folder_above_files() {
        let swap = |p: &str| Swap { path: p.into(), old: "".into(), new: "".into() };
        assert_eq!(above(&[swap("/a/b/c.x"), swap("/a/b/d/e.x")]), Path::new("/a/b"));
        assert_eq!(above(&[swap("/a/b/c.x"), swap("/a/e.x")]), Path::new("/a"));
        assert_eq!(above(&[swap("/a/b/c.x"), swap("/e.x")]), Path::new("/"));
    }
}
