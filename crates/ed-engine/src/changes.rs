//! What is different from what git has: the lines added, modified and removed since the file was
//! last staged or committed. (The same as in Eshvi-n, and what `git diff` shows.)
//!
//! One thread asks git for the staged text and compares. Until its answer is there, what was
//! known moves along with what is typed.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ed_core::Core;
use ed_proto::{Change, Edit, FileId, Pos};
use ed_syntax::Rope;
use similar::{capture_diff_slices_deadline, Algorithm, DiffTag};

use crate::colors::LARGEST;

/// A comparison that takes longer than this goes on roughly: it is still right, but may call
/// more lines different than need be.
const LONGEST: Duration = Duration::from_secs(1);

/// Lines, in order, and what was done to them.
type Marks = Vec<(Range<usize>, Change)>;

/// A text as the core has it: without the line break that its last line can end with on disk.
struct Text {
    rope: Rope,
    ends: bool,
}

impl Text {
    fn of(core: &Core, file: FileId) -> Text {
        Text { rope: core.rope(file), ends: core.ends_with_break(file) }
    }

    /// (With that one, a blank last line is a line too.)
    fn whole(&self) -> String {
        let mut text = self.rope.to_string();
        if self.ends {
            text.push('\n');
        }
        text
    }
}

enum Job {
    Compare { file: FileId, path: PathBuf, version: u64, text: Text },
    /// Stage the change on this line of `text`, which is as it would be saved.
    Stage { path: PathBuf, text: String, line: usize },
    /// Something may have been staged or committed.
    Check,
    Forget(FileId),
}

enum Answer {
    Marks { file: FileId, version: u64, staged: Option<Arc<str>>, marks: Marks },
    /// It was staged, or why not.
    Staged(Result<PathBuf, String>),
}

/// Lines of git's text, and those that are there instead.
#[derive(Clone, Debug, PartialEq)]
struct Hunk {
    was: Range<usize>,
    is: Range<usize>,
}

impl Hunk {
    /// The lines it is marked at: where lines were removed, the one before.
    fn at(&self) -> Range<usize> {
        if self.is.is_empty() { self.is.start.saturating_sub(1)..self.is.start.max(1) } else { self.is.clone() }
    }
}

#[derive(Default)]
struct File {
    path: Option<PathBuf>,
    /// The version that was asked about last.
    asked: Option<u64>,
    staged: Option<Arc<str>>,
    marks: Marks,
}

pub struct Changes {
    /// Those on the screen.
    files: HashMap<FileId, File>,
    jobs: Sender<Job>,
    answers: Arc<Mutex<Vec<Answer>>>,
}

impl Changes {
    /// `wake` wakes the engine: there is an answer.
    pub fn new(wake: impl Fn() + Send + 'static) -> Changes {
        let (jobs, inbox) = channel();
        let answers = Arc::new(Mutex::new(Vec::new()));
        let out = answers.clone();
        let work = move || compare(inbox, |answer| {
            out.lock().unwrap_or_else(PoisonError::into_inner).push(answer);
            wake();
        });
        std::thread::Builder::new().name("changes".into()).spawn(work).expect("a thread");
        Changes { files: HashMap::new(), jobs, answers }
    }

    fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    /// Take the answers, and ask about what is on the screen and different from before. The
    /// files where something was staged, or why it wasn't.
    pub fn look(&mut self, core: &Core) -> Vec<Result<PathBuf, String>> {
        let mut said = Vec::new();
        for answer in std::mem::take(&mut *self.answers.lock().unwrap_or_else(PoisonError::into_inner)) {
            match answer {
                Answer::Marks { file, version, staged, marks } => {
                    let Some(file) = self.files.get_mut(&file) else { continue };
                    file.staged = staged;
                    // (To an older version there will be another answer.)
                    if file.asked == Some(version) {
                        file.marks = marks;
                    }
                }
                Answer::Staged(result) => said.push(result),
            }
        }
        let shown: Vec<FileId> = core.areas().iter().filter_map(|(view, _)| core.file_of(*view)).collect();
        let gone: Vec<FileId> = self.files.keys().filter(|f| !shown.contains(f)).copied().collect();
        gone.into_iter().for_each(|f| self.closed(f));
        for id in shown {
            let file = self.files.entry(id).or_default();
            let (path, version) = (core.path(id).map(PathBuf::from), core.version(id));
            if file.path == path && file.asked == Some(version) {
                continue;
            }
            if file.path != path {
                file.marks.clear();
                file.staged = None;
            }
            (file.path, file.asked) = (path, Some(version));
            let text = Text::of(core, id);
            match &file.path {
                Some(path) if text.rope.len_bytes() <= LARGEST => {
                    let _ = self.jobs.send(Job::Compare { file: id, path: path.clone(), version, text });
                }
                _ => file.marks.clear(),
            }
        }
        said
    }

    /// Where to go for the change after `line`, or the one before it. After the last comes the
    /// first.
    pub fn next(&self, core: &Core, id: FileId, line: usize, back: bool) -> Option<usize> {
        let old = self.files.get(&id)?.staged.as_deref()?;
        let starts: Vec<usize> = hunks(old, &Text::of(core, id).whole()).iter().map(|h| h.at().start).collect();
        let found = if back { starts.iter().rev().find(|s| **s < line).or(starts.last()) } else { starts.iter().find(|s| **s > line).or(starts.first()) };
        found.copied()
    }

    /// What to put instead of the whole text so that the change on `line` is undone.
    pub fn undone(&self, core: &Core, id: FileId, line: usize) -> Option<(Range<Pos>, String)> {
        let old = self.files.get(&id)?.staged.as_deref()?;
        let text = Text::of(core, id);
        let (ends, text) = (text.ends, text.whole());
        let hunk = hunk_on(old, &text, line)?;
        let (was, is): (Vec<&str>, Vec<&str>) = (old.lines().collect(), text.lines().collect());
        let mut new = [&is[..hunk.is.start], &was[hunk.was], &is[hunk.is.end..]].concat().join("\n");
        if !ends && text.ends_with('\n') {
            new.push('\n');
        }
        Some((Pos::new(0, 0)..Pos::new(u32::MAX, u32::MAX), new))
    }

    /// Stage the change on `line`. `look` gives the answer.
    pub fn stage(&self, core: &Core, id: FileId, line: usize) {
        if let Some(path) = core.path(id) {
            self.send(Job::Stage { path: path.into(), text: core.contents(id), line });
        }
    }

    pub fn edited(&mut self, file: FileId, edits: &[Edit]) {
        if let Some(file) = self.files.get_mut(&file) {
            edits.iter().for_each(|e| follow(&mut file.marks, e));
        }
    }

    pub fn closed(&mut self, file: FileId) {
        if self.files.remove(&file).is_some() {
            self.send(Job::Forget(file));
        }
    }

    /// See whether something was staged or committed.
    pub fn check(&self) {
        if self.files.values().any(|f| f.path.is_some()) {
            self.send(Job::Check);
        }
    }

    pub fn on(&self, file: FileId, line: usize) -> Option<Change> {
        self.files.get(&file)?.marks.iter().find(|(lines, _)| lines.contains(&line)).map(|(_, change)| *change)
    }
}

/// Move the marks along with a change.
fn follow(marks: &mut Marks, edit: &Edit) {
    let (first, last, new) = (edit.start.line as usize, edit.old_end.line as usize, edit.new_end.line as usize);
    if last == new {
        return;
    }
    let to = |line: usize| if line > last { line - last + new } else { line.min(new.max(first)) };
    for (lines, _) in marks.iter_mut() {
        *lines = to(lines.start)..to(lines.end - 1) + 1;
    }
}

/// What git has of a file, and the text to compare it with.
struct Known {
    path: PathBuf,
    /// The index (what is staged) when it was read; `None`: the file is in no repository.
    index: Option<Index>,
    /// `None`: git doesn't have the file.
    staged: Option<Arc<str>>,
    version: u64,
    text: Text,
}

fn compare(inbox: Receiver<Job>, answer: impl Fn(Answer)) {
    let mut files: HashMap<FileId, Known> = HashMap::new();
    while let Ok(job) = inbox.recv() {
        guard::job("looking for changes since the last commit", || {
            // Those to answer about. (Of several versions only the last still matters.)
            let mut todo: Vec<FileId> = Vec::new();
            let mut check = false;
            for job in std::iter::once(job).chain(inbox.try_iter()) {
                match job {
                    Job::Compare { file, path, version, text } => {
                        match files.get_mut(&file).filter(|k| k.path == path) {
                            Some(known) => (known.version, known.text) = (version, text),
                            None => {
                                let index = Index::of(&path);
                                let staged = index.as_ref().and_then(|_| staged(&path));
                                files.insert(file, Known { path, index, staged, version, text });
                            }
                        }
                        if !todo.contains(&file) {
                            todo.push(file);
                        }
                    }
                    Job::Stage { path, text, line } => {
                        answer(Answer::Staged(stage(&path, &text, line).map(|()| path)));
                        check = true;
                    }
                    Job::Check => check = true,
                    Job::Forget(file) => drop(files.remove(&file)),
                }
            }
            if check {
                for (file, known) in &mut files {
                    let index = Index::of(&known.path);
                    if index != known.index {
                        known.staged = index.as_ref().and_then(|_| staged(&known.path));
                        known.index = index;
                        if !todo.contains(file) {
                            todo.push(*file);
                        }
                    }
                }
            }
            for file in todo {
                let Some(known) = files.get(&file) else { continue };
                let marks = known.staged.as_deref().map_or(Vec::new(), |old| marks(old, &known.text.whole()));
                answer(Answer::Marks { file, version: known.version, staged: known.staged.clone(), marks });
            }
        });
    }
}

/// A repository's index, as it was at some time.
#[derive(PartialEq)]
struct Index {
    path: PathBuf,
    is: Option<(SystemTime, u64)>,
}

impl Index {
    /// Of the repository that `file` is in. This runs no git: on a Mac without Apple's command
    /// line tools, that would ask to install them, for files that have nothing to do with git.
    fn of(file: &Path) -> Option<Index> {
        let file = file.canonicalize().ok()?;
        let git = file.ancestors().skip(1).map(|f| f.join(".git")).find(|g| g.exists())?;
        // (In a worktree or a submodule it is a file that says where the folder is.)
        let folder = match std::fs::read_to_string(&git) {
            Ok(says) => git.parent()?.join(says.strip_prefix("gitdir:")?.trim()),
            Err(_) => git,
        };
        let path = folder.join("index");
        let is = path.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        Some(Index { path, is })
    }
}

/// Git, in the folder of `path`.
fn git(path: &Path) -> Option<Command> {
    let mut git = Command::new("git");
    // (Looking at a file takes no lock: a `git commit` of the user's at that moment would fail.)
    git.arg("-C").arg(path.parent()?).stdin(Stdio::null()).env("GIT_OPTIONAL_LOCKS", "0");
    // (Eshvi can be started where these are of another repository.)
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        git.env_remove(name);
    }
    Some(git)
}

/// What `path` has in the index.
fn blob(path: &Path) -> Option<Vec<u8>> {
    // (Of a link, git has only where it leads.)
    let path = path.canonicalize().ok()?;
    let mut object = OsString::from(":./");
    object.push(path.file_name()?);
    let out = git(&path)?.args(["cat-file", "blob"]).arg(object).output().ok()?;
    (out.status.success() && out.stdout.len() <= LARGEST).then_some(out.stdout)
}

fn staged(path: &Path) -> Option<Arc<str>> {
    blob(path).map(|b| String::from_utf8_lossy(&b).into())
}

/// Stage the change on this line of `text`, and nothing else that is different.
fn stage(path: &Path, text: &str, line: usize) -> Result<(), String> {
    const NONE: &str = "There is no change here to stage";
    // (Without a repository no git is run, as in `Index::of`.)
    Index::of(path).ok_or(NONE)?;
    let old = String::from_utf8(blob(path).ok_or(NONE)?).map_err(|_| "What git has of this file isn't UTF-8")?;
    let new = with_hunk(&old, text, &hunk_on(&old, text, line).ok_or(NONE)?);
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    let run = |args: &[&str], name: Option<&std::ffi::OsStr>, input: &str| -> Result<String, String> {
        let failed = |e: std::io::Error| format!("git can't be run: {e}");
        let mut git = git(&path).ok_or(NONE)?;
        let mut child = git.args(args).args(name).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
        // (It reads all of it before it says anything.)
        child.stdin.take().expect("a pipe").write_all(input.as_bytes()).map_err(failed)?;
        let out = child.wait_with_output().map_err(failed)?;
        if !out.status.success() {
            return Err(format!("It couldn't be staged: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        String::from_utf8(out.stdout).map_err(|_| "The file's name isn't UTF-8".into())
    };
    // `100644 <object> 0<Tab>name from the top`
    let entry = run(&["ls-files", "-s", "-z", "--full-name", "--"], path.file_name(), "")?;
    let (mode, name) = entry.trim_end_matches('\0').split_once('\t').and_then(|(is, name)| Some((is.split(' ').next()?, name))).ok_or(NONE)?;
    let object = run(&["hash-object", "-w", "--stdin"], None, &new)?;
    run(&["update-index", "-z", "--index-info"], None, &format!("{mode} {} 0\t{name}\0", object.trim())).map(drop)
}

/// `old` with this one of the changes that make it `new`.
fn with_hunk(old: &str, new: &str, hunk: &Hunk) -> String {
    let was: Vec<&str> = old.split_inclusive('\n').collect();
    // (Git's text keeps its line breaks, whichever the file has.)
    let end = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = was[..hunk.was.start].concat();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(end);
    }
    for line in new.lines().skip(hunk.is.start).take(hunk.is.len()) {
        out.push_str(line);
        out.push_str(end);
    }
    let rest = was[hunk.was.end..].concat();
    if rest.is_empty() && !new.ends_with('\n') && out.ends_with('\n') {
        out.truncate(out.len() - if out.ends_with("\r\n") { 2 } else { 1 });
    }
    out + &rest
}

/// The changes to `old`, a text whose last line has no end but in `old` and `new`, that make it
/// `new`.
pub fn between(old: &str, new: &str) -> Vec<(Range<Pos>, String)> {
    let (was, is): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let change = |hunk: Hunk| {
        let (start, lines) = (hunk.was.start as u32, &is[hunk.is]);
        if hunk.was.end < was.len() {
            return (Pos::new(start, 0)..Pos::new(hunk.was.end as u32, 0), lines.iter().flat_map(|l| [*l, "\n"]).collect());
        }
        // (The last lines go with the line break before them.)
        let end = Pos::new(u32::MAX, u32::MAX);
        match start.checked_sub(1) {
            Some(before) => (Pos::new(before, u32::MAX)..end, lines.iter().flat_map(|l| ["\n", *l]).collect()),
            None => (Pos::new(0, 0)..end, lines.join("\n")),
        }
    };
    hunks(old, new).into_iter().map(change).collect()
}

fn hunk_on(old: &str, new: &str, line: usize) -> Option<Hunk> {
    hunks(old, new).into_iter().find(|h| h.at().contains(&line))
}

fn hunks(old: &str, new: &str) -> Vec<Hunk> {
    if old == new {
        return Vec::new();
    }
    // (Which line breaks there are makes no difference.)
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(Instant::now() + LONGEST));
    ops.iter().filter(|op| op.tag() != DiffTag::Equal).map(|op| Hunk { was: op.old_range(), is: op.new_range() }).collect()
}

fn marks(old: &str, new: &str) -> Marks {
    let mut marks = Vec::new();
    for hunk in hunks(old, new) {
        let (at, Hunk { was, is }) = (hunk.at(), hunk);
        match (was.is_empty(), is.is_empty()) {
            (_, true) => marks.push((at, if is.start == 0 { Change::RemovedAbove } else { Change::RemovedBelow })),
            (true, _) => marks.push((is, Change::Added)),
            _ => {
                let same = is.start + was.len().min(is.len());
                marks.push((is.start..same, Change::Modified));
                if same < is.end {
                    marks.push((same..is.end, Change::Added));
                }
            }
        }
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed_proto::Pos;
    use Change::*;

    #[test]
    fn lines_that_are_different() {
        let old = "a\nb\nc\nd\n";
        assert_eq!(marks(old, old), []);
        assert_eq!(marks(old, "a\r\nb\r\nc\r\nd"), [], "only the line breaks");
        assert_eq!(marks(old, "a\nx\ny\nb\nc\nd\n"), [(1..3, Added)]);
        assert_eq!(marks(old, "a\nB\nc\nd\ne\n"), [(1..2, Modified), (4..5, Added)]);
        // One line instead of two, and two instead of one.
        assert_eq!(marks(old, "a\nX\nd\n"), [(1..2, Modified)]);
        assert_eq!(marks(old, "a\nX\nY\nc\nd\n"), [(1..2, Modified), (2..3, Added)]);
        assert_eq!(marks(old, "a\nd\n"), [(0..1, RemovedBelow)]);
        assert_eq!(marks(old, "c\nd\n"), [(0..1, RemovedAbove)]);
        assert_eq!(marks(old, "a\nb\n"), [(1..2, RemovedBelow)]);
        assert_eq!(marks(old, ""), [(0..1, RemovedAbove)]);
        assert_eq!(marks("", "a\nb\n"), [(0..2, Added)]);
        assert_eq!(marks(old, "a\nb\nc\nd\n\n\n"), [(4..6, Added)]);
    }

    #[test]
    fn one_change_of_several() {
        let with = |old: &str, new: &str, line: usize| hunk_on(old, new, line).map(|h| with_hunk(old, new, &h));
        let (old, new) = ("a\nb\nc\nd\n", "A\nb\nd\ne\nf\n");
        assert_eq!(with(old, new, 0).unwrap(), "A\nb\nc\nd\n");
        assert_eq!(with(old, new, 1).unwrap(), "a\nb\nd\n", "the line after which one is gone");
        assert_eq!(with(old, new, 2), None);
        assert_eq!(with(old, new, 4).unwrap(), "a\nb\nc\nd\ne\nf\n");
        // Git's line breaks stay.
        assert_eq!(with("a\r\nb\r\n", "a\nB\n", 1).unwrap(), "a\r\nB\r\n");
        assert_eq!(with("a\nb\n", "a\r\nB\r\n", 1).unwrap(), "a\nB\n");
        // The last line's is as in the file, once that line is staged.
        assert_eq!(with("a\nb", "a\nb\nc\n", 2).unwrap(), "a\nb\nc\n");
        assert_eq!(with("a\nb\n", "A\nB", 0).unwrap(), "A\nB");
        assert_eq!(with("a\nb\nc\n", "A\nb\nC", 0).unwrap(), "A\nb\nc\n");
        assert_eq!(with("a\nb\nc", "a\nb\n", 1).unwrap(), "a\nb\n");
        assert_eq!(with("a\n", "", 0).unwrap(), "");
        assert_eq!(with("", "a\n", 0).unwrap(), "a\n");
    }

    #[test]
    fn marks_move_along_with_changes() {
        let after = |start: u32, old_end: u32, new_end: u32| {
            let mut marks = vec![(2..4, Added), (6..7, RemovedBelow)];
            let pos = |line| Pos::new(line, 0);
            follow(&mut marks, &Edit { start: pos(start), old_end: pos(old_end), new_end: pos(new_end), at: 0, removed: String::new(), inserted: String::new() });
            marks
        };
        assert_eq!(after(0, 0, 2), [(4..6, Added), (8..9, RemovedBelow)]);
        assert_eq!(after(2, 2, 3), [(2..5, Added), (7..8, RemovedBelow)]);
        assert_eq!(after(0, 1, 0), [(1..3, Added), (5..6, RemovedBelow)]);
        assert_eq!(after(1, 5, 1), [(1..2, Added), (2..3, RemovedBelow)]);
        assert_eq!(after(9, 9, 10), after(3, 3, 3));
    }
}
