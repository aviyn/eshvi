//! The commits that changed a file, or a line of it. Choosing one shows what it did there.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lists::{PickerItem, PickerOpen};
use ui::diff_view::Request;
use ui::git_process::{self, Stop};
use ui::{git, scm_view};

use super::pickers::Chosen;
use super::Window;

/// Between the commits, and between what is said of one.
const RECORD: char = '\x1e';
const FIELD: char = '\x1f';

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    id: String,
    parent: Option<String>,
    author: String,
    /// In seconds since 1970.
    time: u64,
    subject: String,
    /// The file's path then, and before it if that was another.
    path: String,
    old_path: Option<String>,
    deleted: bool,
}

impl Commit {
    pub fn request(&self, top: &Path) -> Request {
        scm_view::file_at_commit(top, &self.id, self.parent.as_deref(), &self.path, self.old_path.as_deref(), self.deleted).request()
    }
}

pub struct Found {
    title: String,
    top: PathBuf,
    commits: Vec<Commit>,
}

/// What git is asked, until it answers. Asked for something else, it stops.
pub struct Asked {
    answer: Receiver<Result<Found, String>>,
    stop: Stop,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

fn run(top: &Path, args: &[&str], stop: &Stop) -> Result<String, String> {
    let mut cmd = git_process::looking(top);
    cmd.args(["-c", "core.quotepath=off"]).args(args);
    let out = git_process::output(&mut cmd, None, stop, Some(git_process::LOOK)).map_err(|e| format!("git can't be run: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    if said.contains("does not have any commits yet") {
        return Err("There are no commits yet".into());
    }
    Err(format!("git log: {}", said.lines().next().unwrap_or("it failed")))
}

/// `line`: counted from 1, and only its commits.
fn find(file: &Path, line: Option<u32>, stop: &Stop) -> Result<Found, String> {
    let file = file.canonicalize().map_err(|e| format!("{} can't be read: {e}", file.display()))?;
    let top = git::repo_top_of(&file).ok_or("The file isn't in a git repository")?;
    let path = file.strip_prefix(&top).unwrap_or(&file).to_string_lossy().into_owned();
    // (A path is no pattern.)
    let literal = format!(":(top,literal){path}");
    if run(&top, &["ls-files", "--error-unmatch", "--", &literal], stop).is_err() {
        return Err(format!("git doesn't know {path}"));
    }
    let format = format!("--format={RECORD}%H{FIELD}%P{FIELD}%an{FIELD}%at{FIELD}%s");
    let (title, out) = match line {
        None => (format!("History of {path}"), run(&top, &["log", "--follow", "--name-status", "--no-color", "--no-ext-diff", &format, "--", &path], stop)?),
        Some(line) => {
            let range = format!("-L{line},{line}:{path}");
            (format!("History of {path}:{line}"), run(&top, &["log", &range, "-U0", "--no-color", "--no-ext-diff", &format], stop)?)
        }
    };
    let commits = commits(&out, &path, line.is_none());
    if commits.is_empty() {
        return Err(format!("No commit has {path} yet"));
    }
    Ok(Found { title, top, commits })
}

/// What `git log` says, the last commit first. `names`: with `--name-status`, else with patches.
fn commits(out: &str, path: &str, names: bool) -> Vec<Commit> {
    let mut path = path.to_owned();
    let mut found = Vec::new();
    for record in out.split(RECORD).skip(1) {
        let (head, rest) = record.split_once('\n').unwrap_or((record, ""));
        let mut fields = head.split(FIELD).map(str::to_owned);
        let mut next = || fields.next().unwrap_or_default();
        let (id, parents, author, time, subject) = (next(), next(), next(), next(), next());
        let parent = parents.split(' ').next().filter(|p| !p.is_empty()).map(str::to_owned);
        let mut commit = Commit { id, parent, author, time: time.parse().unwrap_or(0), subject, path: path.clone(), old_path: None, deleted: false };
        if names {
            // `R100<tab>old<tab>new`, or `M<tab>path`.
            if let Some((status, rest)) = rest.lines().find_map(|l| l.split_once('\t')) {
                match rest.split_once('\t') {
                    Some((old, new)) => {
                        (commit.path, commit.old_path) = (new.to_owned(), Some(old.to_owned()));
                        // (It had that name in those before.)
                        path = old.to_owned();
                    }
                    None => (commit.path, commit.deleted) = (rest.to_owned(), status == "D"),
                }
            }
        } else {
            let header = |sign: &str| rest.lines().take_while(|l| !l.starts_with("@@")).filter_map(|l| l.strip_prefix(sign)).last().map(str::to_owned);
            if let Some(new) = header("+++ b/") {
                commit.path = new;
            }
            commit.old_path = header("--- a/").filter(|old| *old != commit.path);
        }
        found.push(commit);
    }
    found
}

fn ago(time: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs();
    let (days, hours) = (now.saturating_sub(time) / 86400, now.saturating_sub(time) / 3600);
    match (days, hours) {
        (0, 0) => "in the last hour".into(),
        (0, 1) => "1 hour ago".into(),
        (0, hours) => format!("{hours} hours ago"),
        (1, _) => "yesterday".into(),
        (2..60, _) => format!("{days} days ago"),
        (60..730, _) => format!("{} months ago", days / 30),
        _ => format!("{} years ago", days / 365),
    }
}

impl Window {
    /// Ask git for the commits of the active file, or of a line of it (from 1).
    pub(super) fn ask_history(&mut self, ctx: &egui::Context, line: Option<u32>) {
        let Some(path) = self.active_path() else { return self.editor.push_message("wmsg", "This file has no name yet") };
        let (tell, answer) = channel();
        let (ctx, stop) = (ctx.clone(), Stop::default());
        self.history = Some(Asked { answer, stop: stop.clone() });
        std::thread::spawn(move || {
            let found = guard::job("the history of a file", || find(&path, line, &stop));
            let _ = tell.send(found.unwrap_or_else(|| Err("The history can't be read".into())));
            ctx.request_repaint();
        });
    }

    /// Show what it answered.
    pub(super) fn follow_history(&mut self, ctx: &egui::Context) {
        let Some(answer) = self.history.as_ref().and_then(|a| a.answer.try_recv().ok()) else { return };
        self.history = None;
        let Found { title, top, commits } = match answer {
            Ok(found) => found,
            Err(why) => return self.editor.push_message("wmsg", &why),
        };
        let row = |c: &Commit| {
            let short: String = c.id.chars().take(7).collect();
            PickerItem {
                search: Some(format!("{} {short} {}", c.subject, c.author)),
                text: c.subject.clone(),
                desc: format!("{}, {}", c.author, ago(c.time)),
                prefix: short,
                ..PickerItem::default()
            }
        };
        let open = PickerOpen { title, source: "items".into(), cwd: top.to_string_lossy().into_owned(), items: commits.iter().map(row).collect(), ..PickerOpen::default() };
        self.offered.clear();
        self.open_picker(ctx, open, Some(Chosen::Commits { top, commits }), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(id: &str, parent: &str, rest: &str) -> String {
        format!("{RECORD}{id}{FIELD}{parent}{FIELD}Ann{FIELD}100{FIELD}About {id}\n\n{rest}\n")
    }

    #[test]
    fn a_files_name_goes_back_with_it() {
        let out = [said("c", "b", "M\tnew.rs"), said("b", "a x", "R090\told.rs\tnew.rs"), said("a", "", "A\told.rs")].concat();
        let found = commits(&out, "new.rs", true);
        let paths: Vec<_> = found.iter().map(|c| (c.id.as_str(), c.parent.as_deref(), c.path.as_str(), c.old_path.as_deref())).collect();
        assert_eq!(paths, [("c", Some("b"), "new.rs", None), ("b", Some("a"), "new.rs", Some("old.rs")), ("a", None, "old.rs", None)]);
        assert_eq!((found[0].author.as_str(), found[0].time, found[0].subject.as_str()), ("Ann", 100, "About c"));
    }

    #[test]
    fn a_lines_commits_have_patches() {
        let out = [said("b", "a", "diff --git a/old.rs b/new.rs\n--- a/old.rs\n+++ b/new.rs\n@@ -1 +1 @@\n-x\n+y"), said("a", "", "--- /dev/null\n+++ b/old.rs\n@@ -0,0 +1 @@\n++++ b/no")].concat();
        let found = commits(&out, "new.rs", false);
        assert_eq!((found[0].path.as_str(), found[0].old_path.as_deref()), ("new.rs", Some("old.rs")));
        assert_eq!((found[1].path.as_str(), found[1].old_path.as_deref()), ("old.rs", None));
    }
}
