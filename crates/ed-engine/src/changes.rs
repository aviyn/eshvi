//! What is different from what git has: the lines added, modified and removed since the file was
//! last staged or committed. (The same as in Eshvi-n, and what `git diff` shows.)
//!
//! One thread asks git for the staged text and compares. Until its answer is there, what was
//! known moves along with what is typed.

use std::collections::HashMap;
use std::ffi::OsString;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use ed_core::Core;
use ed_proto::{Change, Edit, FileId};
use ed_syntax::Rope;
use similar::{capture_diff_slices_deadline, Algorithm, DiffTag};

use crate::colors::LARGEST;

/// A comparison that takes longer than this goes on roughly: it is still right, but may call
/// more lines different than need be.
const LONGEST: Duration = Duration::from_secs(1);

/// Lines, in order, and what was done to them.
type Marks = Vec<(Range<usize>, Change)>;

enum Job {
    Compare { file: FileId, path: PathBuf, version: u64, text: Rope },
    /// Something may have been staged or committed.
    Check,
    Forget(FileId),
}

struct Answer {
    file: FileId,
    version: u64,
    marks: Marks,
}

#[derive(Default)]
struct File {
    path: Option<PathBuf>,
    /// The version that was asked about last.
    asked: Option<u64>,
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

    /// Take the answers, and ask about what is on the screen and different from before.
    pub fn look(&mut self, core: &Core) {
        for answer in std::mem::take(&mut *self.answers.lock().unwrap_or_else(PoisonError::into_inner)) {
            // (To an older version there will be another answer.)
            if let Some(file) = self.files.get_mut(&answer.file).filter(|f| f.asked == Some(answer.version)) {
                file.marks = answer.marks;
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
            }
            (file.path, file.asked) = (path, Some(version));
            let text = core.rope(id);
            match &file.path {
                Some(path) if text.len_bytes() <= LARGEST => {
                    let _ = self.jobs.send(Job::Compare { file: id, path: path.clone(), version, text });
                }
                _ => file.marks.clear(),
            }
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
    staged: Option<String>,
    version: u64,
    text: Rope,
}

fn compare(inbox: Receiver<Job>, answer: impl Fn(Answer)) {
    let mut files: HashMap<FileId, Known> = HashMap::new();
    while let Ok(job) = inbox.recv() {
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
            let marks = known.staged.as_deref().map_or(Vec::new(), |old| marks(old, &known.text.to_string()));
            answer(Answer { file, version: known.version, marks });
        }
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

/// The text of `path` in the index.
fn staged(path: &Path) -> Option<String> {
    // (Of a link, git has only where it leads.)
    let path = path.canonicalize().ok()?;
    let mut object = OsString::from(":./");
    object.push(path.file_name()?);
    let mut git = Command::new("git");
    git.arg("-C").arg(path.parent()?).args(["cat-file", "blob"]).arg(object).stdin(Stdio::null());
    // (Eshvi can be started where these are of another repository.)
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        git.env_remove(name);
    }
    let out = git.output().ok().filter(|o| o.status.success() && o.stdout.len() <= LARGEST)?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn marks(old: &str, new: &str) -> Marks {
    if old == new {
        return Vec::new();
    }
    // (Which line breaks there are makes no difference.)
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let mut marks = Vec::new();
    for op in capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(Instant::now() + LONGEST)) {
        let (tag, was, is) = op.as_tag_tuple();
        match tag {
            DiffTag::Equal => {}
            DiffTag::Insert => marks.push((is, Change::Added)),
            DiffTag::Delete if is.start == 0 => marks.push((0..1, Change::RemovedAbove)),
            DiffTag::Delete => marks.push((is.start - 1..is.start, Change::RemovedBelow)),
            DiffTag::Replace => {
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
