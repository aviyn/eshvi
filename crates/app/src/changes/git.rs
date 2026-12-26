//! Git for the changes model. A `Snapshot` is a git tree of every file git would add (tracked
//! ones, and untracked ones not ignored, with the credited ignored ones), written through a
//! temporary index (a copy of the real one, so only changed files are hashed; the real index is
//! never touched). Each time an agent goes quiet (a turn ended), the working folder is recorded
//! again as a snap point. Rejecting a file undoes its latest turn: it goes back to the newest
//! snap point where it differs from now (again: one more turn back, down to the snapshot).
//! Accepting files puts their current versions into the snapshot and every snap point.
//!
//! Trees (and so git objects) are written only for the snapshot, at a turn's end and for an
//! accept. The list between those, read again whenever the disk changes, is a diff of the
//! snapshot against the working folder that writes nothing (`changed_now`).
//!
//! Git gets paths literally (`GIT_LITERAL_PATHSPECS`): a file name can hold `*`, `[` or a leading
//! `:` and still be that file.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

/// How many paths one `ls-tree` is asked about.
const CHUNK: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// The repository (or linked worktree).
    pub top: PathBuf,
    /// The tree compared against.
    pub base: String,
    /// The working folder after each agent turn since, oldest first.
    pub points: Vec<String>,
    /// When it was taken ("14:05").
    pub since: String,
    /// Ignored files that are followed too (an agent edited them), as paths in the repository.
    pub forced: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangedFile {
    /// Relative to the repository.
    pub path: String,
    /// 'A', 'M' or 'D'.
    pub status: char,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
}

/// A mode and an object name: what a tree holds for a path.
pub type Entry = (String, String);

fn command(dir: &Path, index: Option<&Path>, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).env("GIT_LITERAL_PATHSPECS", "1");
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    cmd
}

pub fn git_cmd(dir: &Path, index: Option<&Path>, args: &[&str]) -> Option<Vec<u8>> {
    let out = command(dir, index, args).output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// Like `git_cmd`, with `input` on stdin.
pub fn git_stdin(dir: &Path, index: Option<&Path>, args: &[&str], input: &[u8]) -> Option<Vec<u8>> {
    let mut child = command(dir, index, args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut stdin = child.stdin.take()?;
    // From another thread: git may write before it has read all of a long input.
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    out.status.success().then_some(out.stdout)
}

pub fn git(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    git_cmd(dir, None, args)
}

pub fn git_text(dir: &Path, args: &[&str]) -> Option<String> {
    git(dir, args).map(|o| String::from_utf8_lossy(&o).trim().to_owned())
}

fn nul_fields(out: &[u8]) -> Vec<String> {
    out.split(|&b| b == 0).filter(|f| !f.is_empty()).map(|f| String::from_utf8_lossy(f).into_owned()).collect()
}

/// A temporary index file, removed when dropped.
struct TempIndex(PathBuf);

impl TempIndex {
    /// A copy of the repository's index (its stat cache spares hashing
    /// unchanged files), or none to start from. In the repository's own git
    /// folder, where only its user writes: a name in the shared temp folder
    /// could be guessed and made a link by someone else. (The temp folder
    /// when git doesn't say where that is.)
    fn new(top: &Path, copy: bool) -> TempIndex {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("eshvi-index-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        let dir = git_text(top, &["rev-parse", "--path-format=absolute", "--git-dir"]).map(PathBuf::from).filter(|d| d.is_dir());
        let path = dir.unwrap_or_else(std::env::temp_dir).join(name);
        let _ = std::fs::remove_file(&path);
        if copy {
            if let Some(real) = git_text(top, &["rev-parse", "--path-format=absolute", "--git-path", "index"]) {
                let _ = std::fs::copy(real, &path);
            }
        }
        TempIndex(path)
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

/// A temporary index holding the working folder: what `git add -A` would take (`intent`: new
/// files only as "to be added", which hashes nothing), and the followed ignored files.
fn worktree_index(s: &Snapshot, intent: bool) -> Option<TempIndex> {
    let index = TempIndex::new(&s.top, true);
    git_cmd(&s.top, Some(&index.0), if intent { &["add", "-A", "-N"][..] } else { &["add", "-A"][..] })?;
    let mut present = Vec::new();
    for path in s.forced.iter().filter(|p| std::fs::symlink_metadata(s.top.join(p)).is_ok()) {
        present.extend_from_slice(path.as_bytes());
        present.push(0);
    }
    if !present.is_empty() {
        let mut args = vec!["add", "-f"];
        if intent {
            args.push("-N");
        }
        args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        git_stdin(&s.top, Some(&index.0), &args, &present)?;
    }
    Some(index)
}

/// The working folder as a tree.
fn worktree_tree(s: &Snapshot) -> Option<String> {
    let index = worktree_index(s, false)?;
    git_cmd(&s.top, Some(&index.0), &["write-tree"]).map(|o| String::from_utf8_lossy(&o).trim().to_owned())
}

/// Snapshot the repository containing `dir`; `Err`: why there is none
/// (not in one, or no working git).
pub fn snapshot(dir: &Path) -> std::result::Result<Snapshot, String> {
    let Some(top) = git_text(dir, &["rev-parse", "--show-toplevel"]) else {
        // (macOS's /usr/bin/git without the developer tools fails too.)
        return Err(match Command::new("git").arg("--version").output() {
            Ok(out) if out.status.success() => format!("{} isn't in a git repository", dir.display()),
            _ => format!("git doesn't run (PATH: {})", std::env::var("PATH").unwrap_or_default()),
        });
    };
    let top = PathBuf::from(top);
    let mut s = Snapshot { top, base: String::new(), points: Vec::new(), since: now_label(), forced: Vec::new() };
    s.base = worktree_tree(&s).ok_or_else(|| format!("git couldn't read {}", s.top.display()))?;
    Ok(s)
}

/// The time of day ("14:05").
pub fn now_label() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

/// The files that differ from the snapshot now, by path, and the tree of
/// the working folder they were found in. Writes that tree (every changed
/// file as an object): for a turn's end, which keeps it as a snap point.
/// `None`: git failed.
pub fn changed(s: &Snapshot) -> Option<(Vec<ChangedFile>, String)> {
    let now = worktree_tree(s)?;
    let diff = |kind: &str| git(&s.top, &["diff-tree", "-r", "--no-renames", kind, "-z", &s.base, &now]);
    Some((changed_files(&diff("--name-status")?, &diff("--numstat")?), now))
}

/// The files that differ from the snapshot now, writing no objects: the
/// snapshot's tree against the working folder, through a temporary index
/// where untracked files are entered as "to be added". The same list as
/// `changed`, for the refreshes between turns: those come with every change
/// on disk, and writing the tree each time stored a new copy of every
/// changing file (a log, a build output) until `git gc`. `None`: git failed.
pub fn changed_now(s: &Snapshot) -> Option<Vec<ChangedFile>> {
    let index = worktree_index(s, true)?;
    let diff = |kind: &str| git_cmd(&s.top, Some(&index.0), &["diff", "--no-renames", "--no-ext-diff", kind, "-z", &s.base, "--"]);
    Some(changed_files(&diff("--name-status")?, &diff("--numstat")?))
}

/// The list from git's `--name-status -z` and `--numstat -z` of one diff.
fn changed_files(names: &[u8], numstat: &[u8]) -> Vec<ChangedFile> {
    let names = nul_fields(names);
    let mut files: Vec<ChangedFile> = Vec::new();
    for item in nul_fields(numstat) {
        let mut parts = item.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let status = names.chunks(2).find(|c| c.len() == 2 && c[1] == path).and_then(|c| c[0].chars().next()).unwrap_or('M');
        files.push(ChangedFile { path: path.to_owned(), status, added: a.parse().unwrap_or(0), removed: d.parse().unwrap_or(0), binary: a == "-" });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// What `tree` holds for each of `paths` (those it has none for are left out).
pub fn entries_in(top: &Path, tree: &str, paths: &[String]) -> Option<HashMap<String, Entry>> {
    let mut found = HashMap::new();
    for chunk in paths.chunks(CHUNK) {
        let mut args = vec!["ls-tree", "-z", tree, "--"];
        args.extend(chunk.iter().map(String::as_str));
        let out = git(top, &args)?;
        for item in out.split(|&b| b == 0).filter(|f| !f.is_empty()) {
            // "<mode> <type> <id>\t<path>"
            let item = String::from_utf8_lossy(item);
            let (meta, path) = item.split_once('\t')?;
            let mut meta = meta.split(' ');
            let (mode, _, id) = (meta.next()?, meta.next()?, meta.next()?);
            found.insert(path.to_owned(), (mode.to_owned(), id.to_owned()));
        }
    }
    Some(found)
}

/// `tree` with each path as `entry` says (none: gone), through `update-index --index-info`.
fn tree_with(top: &Path, tree: &str, entries: &[(&str, Option<&Entry>)]) -> Option<String> {
    let index = TempIndex::new(top, false);
    git_cmd(top, Some(&index.0), &["read-tree", tree])?;
    let zeros = "0".repeat(tree.len());
    let mut input = Vec::new();
    for (path, entry) in entries {
        let line = match entry {
            Some((mode, id)) => format!("{mode} {id}\t{path}"),
            None => format!("0 {zeros}\t{path}"),
        };
        input.extend_from_slice(line.as_bytes());
        input.push(0);
    }
    git_stdin(top, Some(&index.0), &["update-index", "-z", "--index-info"], &input)?;
    git_cmd(top, Some(&index.0), &["write-tree"]).map(|o| String::from_utf8_lossy(&o).trim().to_owned())
}

/// The snapshot with each of `paths` as it is in tree `now`: into the snapshot and every snap
/// point, so undoing turns never goes back past it. One pass for all of them.
pub fn accept_paths(s: &Snapshot, now: &str, paths: &[String]) -> Option<Snapshot> {
    let want = entries_in(&s.top, now, paths)?;
    let entries: Vec<(&str, Option<&Entry>)> = paths.iter().map(|p| (p.as_str(), want.get(p))).collect();
    let base = tree_with(&s.top, &s.base, &entries)?;
    let points = s.points.iter().map(|p| tree_with(&s.top, p, &entries)).collect::<Option<Vec<_>>>()?;
    Some(Snapshot { base, points, ..s.clone() })
}

/// Accept `paths` as they are on disk now (the working folder as a tree first).
pub fn accept_now(s: &Snapshot, paths: &[String]) -> Option<Snapshot> {
    let now = worktree_tree(s)?;
    accept_paths(s, &now, paths)
}

/// What an agent's edit tool found before it ran: the file as it was is the snapshot's version
/// of it (and every snap point's), so that what the user did to it earlier doesn't count.
pub enum Was<'a> {
    /// These bytes, from this file.
    Copy(&'a Path),
    /// There was no file.
    Absent,
}

/// The snapshot with `path` as `was` says, in the snapshot and every snap point.
pub fn put_was(s: &Snapshot, path: &str, was: Was) -> Option<Snapshot> {
    let entry: Option<Entry> = match was {
        Was::Absent => None,
        Was::Copy(copy) => {
            let copy = copy.to_string_lossy();
            let id = git_text(&s.top, &["hash-object", "-w", &format!("--path={path}"), "--", &copy]).filter(|id| !id.is_empty())?;
            let mode = match entries_in(&s.top, &s.base, &[path.to_owned()])?.remove(path) {
                Some((mode, _)) => mode,
                None => {
                    use std::os::unix::fs::PermissionsExt;
                    let exec = std::fs::metadata(s.top.join(path)).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
                    if exec { "100755" } else { "100644" }.to_owned()
                }
            };
            Some((mode, id))
        }
    };
    let entries = [(path, entry.as_ref())];
    let base = tree_with(&s.top, &s.base, &entries)?;
    let points = s.points.iter().map(|p| tree_with(&s.top, p, &entries)).collect::<Option<Vec<_>>>()?;
    Some(Snapshot { base, points, ..s.clone() })
}

/// Accept every changed file whose working version is the one `head` (a commit) has (gone from
/// both counts), as `accept_paths` does: after a commit. A file committed while further changes
/// of it are unstaged differs from `head` and stays. `None`: none to accept (or git failed).
pub fn accept_committed(s: &Snapshot, head: &str) -> Option<(Snapshot, Vec<String>)> {
    let (files, now) = changed(s)?;
    let paths: Vec<String> = files.into_iter().map(|f| f.path).collect();
    let mine = entries_in(&s.top, &now, &paths)?;
    let theirs = entries_in(&s.top, head, &paths)?;
    let done: Vec<String> = paths.into_iter().filter(|p| mine.get(p) == theirs.get(p)).collect();
    if done.is_empty() {
        return None;
    }
    let next = accept_paths(s, &now, &done)?;
    Some((next, done))
}

/// The blob of `path` in `tree`, if it is there.
fn blob_in(top: &Path, tree: &str, path: &str) -> Option<String> {
    git_text(top, &["rev-parse", "--verify", "-q", &format!("{tree}:{path}")]).filter(|b| !b.is_empty())
}

/// A file put back by `reject_file`.
#[derive(Debug, PartialEq)]
pub struct PutBack {
    /// What was there, stored as this git blob first, when it was in no snap
    /// point (edits since the last turn, maybe the user's own): the only
    /// copy of it once the file is replaced.
    pub kept: Option<String>,
}

/// Undo `path`'s latest turn: find where it is now in its history (the
/// newest snap point it matches; none: changed since the last one), and
/// put it back as it was at the newest point before that where it differs:
/// its old contents, or no file if it wasn't there. `Ok(None)`: nothing to
/// undo. Contents that are in no snap point are kept as a blob before they
/// are replaced (`PutBack::kept`); if that fails the file is left alone.
pub fn reject_file(s: &Snapshot, path: &str) -> std::io::Result<Option<PutBack>> {
    let full = s.top.join(path);
    let current = full.is_file().then(|| git_text(&s.top, &["hash-object", "--", path])).flatten();
    let history: Vec<(&String, Option<String>)> = std::iter::once(&s.base).chain(&s.points).map(|tree| (tree, blob_in(&s.top, tree, path))).collect();
    let at = history.iter().rposition(|(_, blob)| *blob == current).unwrap_or(history.len());
    let target = history[..at].iter().rev().find(|(_, blob)| *blob != current);
    let Some((tree, blob)) = target else { return Ok(None) };
    let kept = match &current {
        Some(_) if at == history.len() => Some(
            git_text(&s.top, &["hash-object", "-w", "--", path])
                .filter(|id| !id.is_empty())
                .ok_or_else(|| std::io::Error::other("no copy of its contents now could be kept, so it is left as it is"))?,
        ),
        _ => None,
    };
    match blob {
        Some(_) => {
            let bytes = git(&s.top, &["cat-file", "blob", &format!("{tree}:{path}")]).ok_or_else(|| std::io::Error::other(format!("git cat-file {tree}:{path} failed")))?;
            if let Some(dir) = full.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&full, bytes)?;
        }
        None => match std::fs::remove_file(&full) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        },
    }
    Ok(Some(PutBack { kept }))
}

/// Whether git ignores `path` (an untracked file that a plain `add` would leave out).
pub fn is_ignored(top: &Path, path: &str) -> bool {
    // (The path on stdin: check-ignore doesn't take literal pathspecs from its arguments.)
    let mut input = path.as_bytes().to_vec();
    input.push(0);
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(top).args(["check-ignore", "-q", "--stdin", "-z"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return false };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&input);
    }
    child.wait().is_ok_and(|s| s.success())
}

/// Where a folder is: its repository's top, and whether that is a linked worktree.
#[derive(Clone, Debug, PartialEq)]
pub struct RepoInfo {
    pub top: PathBuf,
    /// A linked worktree (not the main one).
    pub linked: bool,
    /// The main worktree's top (none for a bare repository).
    pub main: Option<PathBuf>,
}

/// The repository `dir` is in.
pub fn repo_info(dir: &Path) -> Option<RepoInfo> {
    let out = git_text(dir, &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-dir", "--git-common-dir"])?;
    let mut lines = out.lines();
    let (top, git_dir, common) = (lines.next()?, lines.next()?, lines.next()?);
    let linked = git_dir != common;
    let main = if linked { main_worktree(Path::new(top)) } else { Some(PathBuf::from(top)) };
    Some(RepoInfo { top: PathBuf::from(top), linked, main })
}

/// The main worktree, the first of `git worktree list` (not a bare repository).
fn main_worktree(dir: &Path) -> Option<PathBuf> {
    let out = git(dir, &["worktree", "list", "--porcelain", "-z"])?;
    let mut fields = out.split(|&b| b == 0);
    let first = String::from_utf8_lossy(fields.next()?).into_owned();
    let path = first.strip_prefix("worktree ")?.to_owned();
    // Its record goes on up to an empty field.
    let bare = fields.take_while(|f| !f.is_empty()).any(|f| f == b"bare");
    (!bare).then(|| PathBuf::from(path))
}

/// The branch checked out in `top` (none: detached).
pub fn branch_of(top: &Path) -> Option<String> {
    git_text(top, &["symbolic-ref", "--short", "-q", "HEAD"]).filter(|b| !b.is_empty())
}

/// The commit `HEAD` is at in `dir` (none: no commit yet).
pub fn head_of(dir: &Path) -> Option<String> {
    git_text(dir, &["rev-parse", "--verify", "-q", "HEAD"]).filter(|h| !h.is_empty())
}

/// A snapshot of linked worktree `top` that starts at the tree of the merge base of its `HEAD`
/// and `main_head`: what the agent's commits there did counts. `None`: no merge base.
pub fn snapshot_at_merge_base(top: &Path, main_head: &str) -> Option<Snapshot> {
    let base = git_text(top, &["merge-base", "HEAD", main_head]).filter(|b| !b.is_empty())?;
    let tree = git_text(top, &["rev-parse", "--verify", &format!("{base}^{{tree}}")]).filter(|t| !t.is_empty())?;
    Some(Snapshot { top: top.to_path_buf(), base: tree, points: Vec::new(), since: now_label(), forced: Vec::new() })
}

/// Whether `path` in `top` is a linked worktree of its own (a `.git` file that points into a
/// repository's `worktrees` folder: not a submodule's, which points into `modules`).
pub fn is_nested_worktree(top: &Path, path: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(top.join(path).join(".git")) else { return false };
    text.trim().strip_prefix("gitdir:").is_some_and(|d| d.contains("/worktrees/"))
}

/// The modification time of `path` in milliseconds since the epoch (the link's own).
pub fn mtime_ms(path: &Path) -> Option<u64> {
    let time = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    time.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}
