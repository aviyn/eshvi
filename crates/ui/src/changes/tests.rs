//! Tests with real git repositories in temporary folders. The model is driven by calls, without
//! its thread; the hooks' side is the real one (`agent_edits::record` writes the logs).

use super::git::*;
use super::model::{AgentSpec, Model, View};
use super::*;
use crate::agent_edits::{self, Before, EditEvent, Phase, Tool};

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

/// Let the clock move past a modification time (file times are in milliseconds here).
fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(8));
}

/// A new empty folder (its real path: on macOS the temp folder is behind a link).
fn tmp(name: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("eshvi-changes-{name}-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// Git as a test user, with no configuration of the machine's.
fn sh(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "protocol.file.allow=always"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok()
}

/// A repository with a.txt, b.txt and gone.txt committed.
fn repo(name: &str) -> PathBuf {
    let repo = tmp(name);
    sh(&repo, &["init", "-q", "-b", "main"]);
    write(&repo, "a.txt", "one\n");
    write(&repo, "b.txt", "keep\n");
    write(&repo, "gone.txt", "x\ny\n");
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-qm", "init"]);
    repo
}

fn summary(files: &[ChangedFile]) -> Vec<(&str, char, usize, usize)> {
    files.iter().map(|f| (f.path.as_str(), f.status, f.added, f.removed)).collect()
}

/// Loose objects in the repository (`git count-objects`).
fn objects(repo: &Path) -> String {
    git_text(repo, &["count-objects"]).unwrap().split(' ').next().unwrap().to_owned()
}

// The comparison with git.

#[test]
fn the_list_between_turns_is_the_same_and_writes_no_objects() {
    let repo = repo("nowrite");
    write(&repo, "notes.txt", "mine\n");
    let index = std::fs::read(repo.join(".git/index")).unwrap();
    let s = snapshot(&repo).unwrap();
    assert_eq!(changed_now(&s), Some(Vec::new()));
    // An edit, a new file (untracked), a binary one, a deletion, and a
    // file that was untracked at the snapshot changed and another gone.
    write(&repo, "a.txt", "one\ntwo\n");
    write(&repo, "c.txt", "new\nfile\n");
    std::fs::write(repo.join("bin.dat"), [0u8, 1, 2, 0]).unwrap();
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    write(&repo, "notes.txt", "mine\nmore\n");
    let first = changed_now(&s).unwrap();
    // (`add -N` stores git's empty blob once; nothing after that.)
    let before = objects(&repo);
    write(&repo, "build.log", &"line\n".repeat(100));
    write(&repo, "a.txt", "one\ntwo\nthree\n");
    let files = changed_now(&s).unwrap();
    write(&repo, "build.log", &"line\n".repeat(200));
    assert_eq!(changed_now(&s).unwrap().len(), files.len());
    assert_eq!(objects(&repo), before, "a refresh wrote objects");
    assert_eq!(summary(&first)[0], ("a.txt", 'M', 1, 0));
    assert_eq!(
        summary(&files),
        [("a.txt", 'M', 2, 0), ("bin.dat", 'A', 0, 0), ("build.log", 'A', 100, 0), ("c.txt", 'A', 2, 0), ("gone.txt", 'D', 0, 2), ("notes.txt", 'M', 1, 0)]
    );
    assert!(files[1].binary);
    // The user's index is untouched, and no temporary one is left.
    assert_eq!(std::fs::read(repo.join(".git/index")).unwrap(), index);
    let left: Vec<_> = std::fs::read_dir(repo.join(".git")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("eshvi-index")).collect();
    assert!(left.is_empty(), "{left:?}");
    // The same list as the one that writes the tree (a turn's end).
    write(&repo, "build.log", &"line\n".repeat(100));
    assert_eq!(changed(&s).unwrap().0, files);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn rejecting_keeps_a_copy_of_what_is_in_no_snap_point() {
    let repo = repo("kept");
    let mut s = snapshot(&repo).unwrap();
    // The agent's turn, then the user's own fix on top of it.
    write(&repo, "a.txt", "one\nagent\n");
    s.points.push(changed(&s).unwrap().1);
    write(&repo, "a.txt", "one\nagent\nmine, by hand\n");
    // Reject goes back past the hand edit: it is kept as a blob first.
    let put = reject_file(&s, "a.txt").unwrap().unwrap();
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\nagent\n"));
    let id = put.kept.expect("a copy of the hand edit");
    assert_eq!(git(&repo, &["cat-file", "-p", &id]).map(|b| String::from_utf8_lossy(&b).into_owned()).as_deref(), Some("one\nagent\nmine, by hand\n"));
    assert!(kept_note("a.txt", &id).contains(&id[..12]));
    // Now it is as the turn left it, which the snap point has: nothing more to keep.
    assert_eq!(reject_file(&s, "a.txt").unwrap(), Some(PutBack { kept: None }));
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\n"));
    // A new file edited since the turn that made it: kept, then gone.
    write(&repo, "c.txt", "new\n");
    s.points.push(changed(&s).unwrap().1);
    write(&repo, "c.txt", "new\nmine\n");
    assert!(reject_file(&s, "c.txt").unwrap().unwrap().kept.is_some());
    assert_eq!(read(&repo, "c.txt").as_deref(), Some("new\n"));
    assert_eq!(reject_file(&s, "c.txt").unwrap(), Some(PutBack { kept: None }));
    assert!(!repo.join("c.txt").exists());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn counts_what_changed_since_the_snapshot_only() {
    let repo = repo("count");
    // Before the snapshot: the user's own change, an untracked file and
    // the index as the user left it.
    write(&repo, "b.txt", "keep\nmine\n");
    write(&repo, "notes.txt", "mine\n");
    let index = std::fs::read(repo.join(".git/index")).unwrap();

    let s = snapshot(&repo).unwrap();
    assert!(changed(&s).unwrap().0.is_empty());

    // After: an edit, a new file, a deletion, and the untracked file
    // changed (followed too).
    write(&repo, "a.txt", "one\ntwo\n");
    write(&repo, "c.txt", "new\nfile\n");
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    write(&repo, "notes.txt", "mine\nmore\n");
    let (files, _) = changed(&s).unwrap();
    assert_eq!(summary(&files), [("a.txt", 'M', 1, 0), ("c.txt", 'A', 2, 0), ("gone.txt", 'D', 0, 2), ("notes.txt", 'M', 1, 0)]);
    // The user's index is untouched.
    assert_eq!(std::fs::read(repo.join(".git/index")).unwrap(), index);

    // Not a repository.
    let plain = tmp("plain");
    assert!(snapshot(&plain).unwrap_err().contains("isn't in a git repository"));
    let _ = std::fs::remove_dir_all(plain);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn rejecting_undoes_one_turn_at_a_time() {
    let repo = repo("turns");
    let mut s = snapshot(&repo).unwrap();
    let end_turn = |s: &mut Snapshot| {
        let (_, now) = changed(s).unwrap();
        s.points.push(now);
    };
    // Turn 1 edits a.txt; turn 2 edits it again and adds c.txt.
    write(&repo, "a.txt", "one\nturn 1\n");
    end_turn(&mut s);
    write(&repo, "a.txt", "one\nturn 1\nturn 2\n");
    write(&repo, "c.txt", "new\n");
    end_turn(&mut s);

    // Rejecting a.txt undoes turn 2, then turn 1, then nothing is left.
    assert_eq!(reject_file(&s, "a.txt").unwrap(), Some(PutBack { kept: None }));
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\nturn 1\n"));
    assert!(reject_file(&s, "a.txt").unwrap().is_some());
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\n"));
    assert!(reject_file(&s, "a.txt").unwrap().is_none());
    // c.txt came in turn 2: gone.
    assert!(reject_file(&s, "c.txt").unwrap().is_some());
    assert_eq!(read(&repo, "c.txt"), None);

    // Accepted, a file's turns before it can't be undone.
    write(&repo, "b.txt", "keep\nturn 3\n");
    end_turn(&mut s);
    let s = accept_now(&s, &["b.txt".to_owned()]).unwrap();
    assert!(reject_file(&s, "b.txt").unwrap().is_none());
    assert_eq!(read(&repo, "b.txt").as_deref(), Some("keep\nturn 3\n"));
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn accepting_keeps_a_file_and_rejecting_puts_it_back() {
    let repo = repo("decide");
    let s = snapshot(&repo).unwrap();
    write(&repo, "a.txt", "one\ntwo\n");
    write(&repo, "b.txt", "changed\n");
    write(&repo, "c.txt", "new\n");
    std::fs::remove_file(repo.join("gone.txt")).unwrap();

    // Accepted: a.txt and the deletion stop counting; until changed again.
    let s = accept_now(&s, &["a.txt".to_owned(), "gone.txt".to_owned()]).unwrap();
    assert_eq!(summary(&changed(&s).unwrap().0), [("b.txt", 'M', 1, 1), ("c.txt", 'A', 1, 0)]);
    write(&repo, "a.txt", "one\ntwo\nthree\n");
    assert_eq!(summary(&changed(&s).unwrap().0)[0], ("a.txt", 'M', 1, 0));
    write(&repo, "a.txt", "one\ntwo\n");

    // Rejected: b.txt as it was, c.txt gone.
    reject_file(&s, "b.txt").unwrap();
    reject_file(&s, "c.txt").unwrap();
    assert_eq!(read(&repo, "b.txt").as_deref(), Some("keep\n"));
    assert!(!repo.join("c.txt").exists());
    assert!(changed(&s).unwrap().0.is_empty());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_commit_accepts_the_files_that_now_equal_head_and_keeps_the_rest() {
    let repo = repo("commit");
    let s = snapshot(&repo).unwrap();
    write(&repo, "a.txt", "one\ntwo\n");
    write(&repo, "b.txt", "changed\n");
    write(&repo, "c.txt", "new\n");
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    // Nothing committed: nothing equals HEAD.
    assert!(accept_committed(&s, &head_of(&repo).unwrap()).is_none());
    // Commit a.txt, c.txt and the deletion; b.txt gets a further change
    // after it was staged, so its working version isn't what went in.
    sh(&repo, &["add", "a.txt", "c.txt", "gone.txt", "b.txt"]);
    write(&repo, "b.txt", "changed\nand more\n");
    sh(&repo, &["commit", "-qm", "agents"]);
    let (next, done) = accept_committed(&s, &head_of(&repo).unwrap()).unwrap();
    assert_eq!(done, ["a.txt", "c.txt", "gone.txt"]);
    assert_eq!(summary(&changed(&next).unwrap().0), [("b.txt", 'M', 2, 1)]);
    let _ = std::fs::remove_dir_all(repo);
}

// What the UI's side does with them.

/// Waits for the worker to answer until `done` holds.
fn settle(c: &mut Changes, done: impl Fn(&Changes) -> bool) -> Vec<Done> {
    let mut all = Vec::new();
    for _ in 0..1000 {
        all.extend(c.poll());
        if done(c) {
            return all;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the worker didn't get there");
}

fn info(id: u64, dir: &Path) -> AgentInfo {
    AgentInfo { id, cwd: dir.display().to_string(), active: false, title: format!("Claude {id}"), status: None }
}

fn listed(c: &Changes) -> Vec<String> {
    c.sections(None).iter().flat_map(|s| s.files.iter().map(|f| f.path.clone())).collect()
}

#[test]
fn a_file_saved_with_its_diff_open_is_accepted_as_the_popup_does_and_only_a_listed_one() {
    let repo = repo("saved");
    let mut c = Changes::new(|| {});
    write(&repo, "a.txt", "one\ntwo\nthree\n");
    write(&repo, "b.txt", "changed\n");
    // (The agent starts after the changes: its snapshot has them. Change again.)
    c.on_agents(&[info(1, &repo)]);
    settle(&mut c, |c| c.following());
    write(&repo, "a.txt", "one\ntwo\nthree\nfour\n");
    write(&repo, "b.txt", "changed\nmore\n");
    c.refresh();
    settle(&mut c, |c| listed(c).len() == 2);
    // Partial undo, then :w: a.txt as it is on disk is what counts as
    // saved; the other file keeps its changes.
    write(&repo, "a.txt", "one\ntwo\nthree\n");
    assert!(!c.accept_saved(&repo.join("c.txt")), "not listed");
    assert!(!c.accept_saved(&std::env::temp_dir().join("elsewhere.txt")), "outside the repository");
    assert!(c.accept_saved(&repo.join("a.txt")));
    // The worker's own answer, a moment later: still only b.txt.
    settle(&mut c, |c| listed(c) == ["b.txt"]);
    c.refresh();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    c.poll();
    assert_eq!(listed(&c), ["b.txt"]);
    // Changed again after the save: listed again.
    write(&repo, "a.txt", "one\ntwo\nmore\n");
    c.refresh();
    settle(&mut c, |c| listed(c) == ["a.txt", "b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_new_file_emptied_and_saved_goes() {
    let repo = repo("emptied");
    let mut c = Changes::new(|| {});
    c.on_agents(&[info(1, &repo)]);
    settle(&mut c, |c| c.following());
    write(&repo, "new.rs", "fn t() {}\n");
    write(&repo, "a.txt", "");
    c.refresh();
    settle(&mut c, |c| listed(c).len() == 2);
    // Not emptied yet; and a file that was there before stays, empty.
    assert_eq!(c.remove_if_emptied(&repo.join("new.rs")), None);
    assert_eq!(c.remove_if_emptied(&repo.join("a.txt")), None);
    assert!(repo.join("a.txt").exists());
    write(&repo, "new.rs", "");
    assert_eq!(c.remove_if_emptied(&repo.join("new.rs")).as_deref(), Some("new.rs"));
    assert!(!repo.join("new.rs").exists());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn an_agent_outside_a_repository_says_so_and_the_next_one_is_followed() {
    let repo = repo("later");
    let plain = tmp("plain2");
    let mut c = Changes::new(|| {});
    let mut agents = vec![info(1, &plain)];
    c.on_agents(&agents);
    let mut notes: Vec<String> = Vec::new();
    for _ in 0..500 {
        notes.extend(c.poll().into_iter().filter_map(|d| if let Done::Note(n) = d { Some(n) } else { None }));
        if !notes.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("isn't in a git repository"), "{notes:?}");
    assert!(!c.following());
    // The same agent reported again: not asked again.
    c.on_agents(&agents);
    // A new agent in a repository: followed from now on.
    agents.push(info(2, &repo));
    c.on_agents(&agents);
    settle(&mut c, |c| c.following());
    assert_eq!(c.place(&repo).map(|p| p.top.clone()), Some(repo.clone()));
    let _ = std::fs::remove_dir_all(plain);
    let _ = std::fs::remove_dir_all(repo);
}

// The model.

/// A model, agents with status files and hooks that write their logs.
struct Rig {
    model: Model,
    state: PathBuf,
    specs: Vec<AgentSpec>,
}

impl Rig {
    fn new(name: &str) -> Rig {
        Rig { model: Model::new(), state: tmp(&format!("state-{name}")), specs: Vec::new() }
    }

    fn status(&self, id: u64) -> PathBuf {
        self.state.join(format!("agent-1-{id}.status"))
    }

    /// An agent starts in `cwd`.
    fn start(&mut self, id: u64, cwd: &Path) {
        self.specs.push(AgentSpec { id, cwd: cwd.to_path_buf(), status: Some(self.status(id)) });
        self.model.agents(&self.specs, now());
    }

    /// An agent's tab closes.
    fn close(&mut self, id: u64) {
        self.specs.retain(|s| s.id != id);
        self.model.agents(&self.specs, now());
    }

    /// A hook of agent `id` ran (`phase`: pre, post or fail).
    fn hook(&self, id: u64, phase: &str, tool: &str, call: &str, cwd: &Path, input: serde_json::Value) {
        let name = match phase {
            "pre" => "PreToolUse",
            "post" => "PostToolUse",
            _ => "PostToolUseFailure",
        };
        let json = serde_json::json!({ "session_id": "s", "cwd": cwd, "hook_event_name": name, "tool_name": tool, "tool_use_id": call, "tool_input": input });
        agent_edits::record(json.to_string().as_bytes(), &self.status(id), now());
    }

    /// An agent's Edit tool writes `text` to `path`.
    fn edit(&self, id: u64, cwd: &Path, path: &Path, text: &str) {
        let call = format!("toolu_{}", now());
        let input = serde_json::json!({ "file_path": path });
        self.hook(id, "pre", "Edit", &call, cwd, input.clone());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        self.hook(id, "post", "Edit", &call, cwd, input);
        tick();
    }

    /// An agent's Bash call runs `f`.
    fn bash(&self, id: u64, cwd: &Path, f: impl FnOnce()) {
        let call = format!("toolu_{}", now());
        let input = serde_json::json!({ "command": "x" });
        self.hook(id, "pre", "Bash", &call, cwd, input.clone());
        tick();
        f();
        tick();
        self.hook(id, "post", "Bash", &call, cwd, input);
        tick();
    }

    fn pass(&mut self, ended: &[u64]) -> View {
        self.model.pass(now(), ended)
    }
}

/// The paths in the sections of place `top` credited to `agent` (none: other changes).
fn paths(view: &View, top: &Path, agent: Option<u64>) -> Vec<String> {
    view.sections.iter().filter(|s| s.top == top && s.agent == agent).flat_map(|s| s.files.iter().map(|f| f.path.clone())).collect()
}

fn file<'a>(view: &'a View, top: &Path, agent: Option<u64>, path: &str) -> Option<&'a ChangedFile> {
    view.sections.iter().filter(|s| s.top == top && s.agent == agent).flat_map(|s| s.files.iter()).find(|f| f.path == path)
}

#[test]
fn an_edit_is_credited_to_its_agent() {
    let repo = repo("credit");
    let mut rig = Rig::new("credit");
    rig.start(1, &repo);
    assert!(rig.pass(&[]).sections.is_empty());
    rig.edit(1, &repo, &repo.join("a.txt"), "one\ntwo\n");
    rig.edit(1, &repo, &repo.join("new/c.txt"), "new\n");
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt", "new/c.txt"]);
    assert!(paths(&view, &repo, None).is_empty());
    assert_eq!(file(&view, &repo, Some(1), "a.txt").map(|f| (f.status, f.added, f.removed)), Some(('M', 1, 0)));
    assert_eq!(file(&view, &repo, Some(1), "new/c.txt").map(|f| f.status), Some('A'));
    // The before copies were used up.
    let left: Vec<_> = std::fs::read_dir(rig.state.join("agent-1-1.before")).map(|d| d.flatten().collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn two_agents_have_their_own_lists_and_a_file_both_changed_is_under_both() {
    let repo = repo("two");
    let mut rig = Rig::new("two");
    rig.start(1, &repo);
    rig.start(2, &repo);
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nfrom 1\n");
    rig.edit(2, &repo, &repo.join("b.txt"), "keep\nfrom 2\n");
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt"]);
    assert_eq!(paths(&view, &repo, Some(2)), ["b.txt"]);
    // Agent 2 edits agent 1's file too.
    rig.edit(2, &repo, &repo.join("a.txt"), "one\nfrom 1\nfrom 2\n");
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt"]);
    assert_eq!(paths(&view, &repo, Some(2)), ["a.txt", "b.txt"]);
    // One place: the second agent started in the repository the first was in.
    assert_eq!(view.places.len(), 1);
    // The UI counts the file once.
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn the_users_own_earlier_edits_of_a_file_are_not_counted_after_an_agent_edits_it() {
    let repo = repo("before");
    let mut rig = Rig::new("before");
    rig.start(1, &repo);
    // A turn that changes b.txt only: a snap point, with a.txt as it was.
    rig.edit(1, &repo, &repo.join("b.txt"), "keep\nturn 1\n");
    rig.pass(&[1]);
    // The user's own edit of a.txt (saved in Eshvi-n), then the agent's.
    write(&repo, "a.txt", "one\nmine\n");
    rig.model.saved(&repo.join("a.txt"));
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nmine\nagent\n");
    let view = rig.pass(&[]);
    assert_eq!(file(&view, &repo, Some(1), "a.txt").map(|f| (f.added, f.removed)), Some((1, 0)), "only the agent's line");
    rig.pass(&[1]);
    // Reject goes back to the file as the agent found it, not past the user's edit.
    let top = repo.clone();
    assert_eq!(rig.model.reject(&top, "a.txt"), Ok(None));
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\nmine\n"));
    // Nothing more to undo: it is that of the snapshot (the user's own).
    assert_eq!(rig.model.reject(&top, "a.txt"), Ok(None));
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\nmine\n"));
    let view = rig.pass(&[]);
    assert!(file(&view, &repo, Some(1), "a.txt").is_none() && file(&view, &repo, None, "a.txt").is_none());
    // The turn before it can still be undone.
    assert_eq!(rig.model.reject(&top, "b.txt"), Ok(None));
    assert_eq!(read(&repo, "b.txt").as_deref(), Some("keep\n"));
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_file_that_was_gone_before_the_agent_wrote_it_is_new_and_a_skipped_copy_leaves_the_base_alone() {
    let repo = repo("absent");
    write(&repo, "n.txt", "old\n");
    let mut rig = Rig::new("absent");
    rig.start(1, &repo);
    // The user removed it; the agent writes it again: it was in the snapshot, so it is modified
    // (nobody has looked at the removal: it stays part of what is listed).
    std::fs::remove_file(repo.join("n.txt")).unwrap();
    rig.edit(1, &repo, &repo.join("n.txt"), "new\nfile\n");
    let view = rig.pass(&[]);
    assert_eq!(file(&view, &repo, Some(1), "n.txt").map(|f| (f.status, f.added, f.removed)), Some(('M', 2, 1)));
    // A copy that was skipped (too big, say): the user's earlier edit counts too.
    let base = view.places[0].base.clone();
    write(&repo, "a.txt", "one\nmine\n");
    let event = |phase, before| EditEvent { time: now(), phase, tool: Tool::Edit, id: "toolu_s".into(), cwd: repo.clone(), path: Some(repo.join("a.txt")), before, mtime: None };
    rig.model.apply(1, &event(Phase::Pre, Some(Before::Skipped)), now());
    write(&repo, "a.txt", "one\nmine\nagent\n");
    rig.model.apply(1, &event(Phase::Post, None), now());
    let view = rig.pass(&[]);
    assert_eq!(view.places[0].base, base, "left alone");
    assert_eq!(file(&view, &repo, Some(1), "a.txt").map(|f| (f.added, f.removed)), Some((2, 0)));
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_failed_edit_and_one_that_never_finished_credit_nobody() {
    let repo = repo("failed");
    let mut rig = Rig::new("failed");
    rig.start(1, &repo);
    let a = repo.join("a.txt");
    let input = serde_json::json!({ "file_path": a });
    rig.hook(1, "pre", "Edit", "toolu_f", &repo, input.clone());
    rig.hook(1, "fail", "Edit", "toolu_f", &repo, input);
    // A Pre with no Post (denied, or interrupted) whose file changed anyway.
    let b = repo.join("b.txt");
    rig.hook(1, "pre", "Edit", "toolu_p", &repo, serde_json::json!({ "file_path": b }));
    write(&repo, "b.txt", "keep\nsomeone\n");
    let view = rig.pass(&[1]);
    assert!(paths(&view, &repo, Some(1)).is_empty());
    assert_eq!(paths(&view, &repo, None), ["b.txt"]);
    // Its copy is gone with the turn.
    let left: Vec<_> = std::fs::read_dir(rig.state.join("agent-1-1.before")).unwrap().flatten().collect();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_bash_change_is_credited_by_modification_time_to_every_agent_whose_call_holds_it() {
    let repo = repo("bash");
    let mut rig = Rig::new("bash");
    rig.start(1, &repo);
    rig.start(2, &repo);
    rig.pass(&[]);
    rig.bash(1, &repo, || {
        write(&repo, "c.txt", "new\n");
        write(&repo, "a.txt", "one\nbash 1\n");
    });
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt", "c.txt"]);
    assert!(paths(&view, &repo, None).is_empty());
    // A file changed outside any call stays "other"; a second agent's call over a credited file
    // credits it too.
    write(&repo, "b.txt", "keep\nsomeone\n");
    tick();
    rig.bash(2, &repo, || write(&repo, "a.txt", "one\nbash 1\nbash 2\n"));
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt", "c.txt"]);
    assert_eq!(paths(&view, &repo, Some(2)), ["a.txt"]);
    assert_eq!(paths(&view, &repo, None), ["b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_deleted_file_is_credited_to_the_call_that_was_there_when_it_went() {
    let repo = repo("bashdel");
    let mut rig = Rig::new("bashdel");
    rig.start(1, &repo);
    rig.pass(&[]);
    rig.bash(1, &repo, || std::fs::remove_file(repo.join("gone.txt")).unwrap());
    let view = rig.pass(&[]);
    assert_eq!(file(&view, &repo, Some(1), "gone.txt").map(|f| (f.status, f.removed)), Some(('D', 2)));
    // One gone with no call about: "other".
    std::fs::remove_file(repo.join("b.txt")).unwrap();
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, None), ["b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_call_that_never_reported_back_ends_with_the_turn() {
    let repo = repo("denied");
    let mut rig = Rig::new("denied");
    rig.start(1, &repo);
    rig.pass(&[]);
    rig.hook(1, "pre", "Bash", "toolu_d", &repo, serde_json::json!({ "command": "rm -rf" }));
    tick();
    rig.pass(&[1]);
    tick();
    // Changed after the turn ended: not the agent's, though its call never closed.
    write(&repo, "z.txt", "later\n");
    let view = rig.pass(&[]);
    assert!(paths(&view, &repo, Some(1)).is_empty());
    assert_eq!(paths(&view, &repo, None), ["z.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_file_saved_in_eshvi_is_hidden_until_an_agent_changes_it() {
    let repo = repo("yours");
    let mut rig = Rig::new("yours");
    rig.start(1, &repo);
    rig.pass(&[]);
    write(&repo, "a.txt", "one\nmine\n");
    rig.model.saved(&repo.join("a.txt"));
    let view = rig.pass(&[]);
    assert!(view.sections.is_empty(), "{view:?}");
    // The race: a pass saw the file before the save was told of.
    tick();
    write(&repo, "b.txt", "keep\nmine too\n");
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, None), ["b.txt"]);
    rig.model.saved(&repo.join("b.txt"));
    assert!(rig.pass(&[]).sections.is_empty());
    // An agent changes it: shown, with only its own change counted.
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nmine\nagent\n");
    let view = rig.pass(&[]);
    assert_eq!(file(&view, &repo, Some(1), "a.txt").map(|f| (f.added, f.removed)), Some((1, 0)));
    // A Bash call that touches the other one: shown as the agent's too.
    rig.bash(1, &repo, || write(&repo, "b.txt", "keep\nmine too\nbash\n"));
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt", "b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_listed_file_is_not_hidden_by_a_save() {
    let repo = repo("notyours");
    let mut rig = Rig::new("notyours");
    rig.start(1, &repo);
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nagent\n");
    // An agent without hooks changed this one.
    write(&repo, "b.txt", "keep\nother agent\n");
    assert_eq!(paths(&rig.pass(&[]), &repo, None), ["b.txt"]);
    tick();
    write(&repo, "a.txt", "one\nagent\nmine\n");
    write(&repo, "b.txt", "keep\nother agent\nmine\n");
    rig.model.saved(&repo.join("a.txt"));
    rig.model.saved(&repo.join("b.txt"));
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt"]);
    assert_eq!(paths(&view, &repo, None), ["b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn what_nothing_explains_is_under_other_changes() {
    let repo = repo("other");
    let mut rig = Rig::new("other");
    rig.start(1, &repo);
    rig.pass(&[]);
    write(&repo, "c.txt", "from a terminal\n");
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, None), ["c.txt"]);
    assert!(view.sections.iter().all(|s| s.agent.is_none()));
    let _ = std::fs::remove_dir_all(repo);
}

/// A linked worktree of `repo` in `.claude/worktrees/w`, with a commit of its own.
fn worktree(repo: &Path) -> PathBuf {
    let wt = repo.join(".claude/worktrees/w");
    sh(repo, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    write(&wt, "x.txt", "committed there\n");
    sh(&wt, &["add", "."]);
    sh(&wt, &["commit", "-qm", "in the worktree"]);
    wt.canonicalize().unwrap()
}

#[test]
fn a_linked_worktree_is_found_by_the_folder_and_by_an_edit_and_starts_at_the_merge_base() {
    let repo = repo("wt");
    let mut rig = Rig::new("wt");
    rig.start(1, &repo);
    rig.start(2, &repo);
    rig.pass(&[]);
    let wt = worktree(&repo);
    // Agent 1's folder is the worktree from now on; agent 2's edit is a path in it.
    rig.hook(1, "post", "EnterWorktree", "toolu_e", &wt, serde_json::json!({ "name": "w" }));
    rig.edit(1, &wt, &wt.join("a.txt"), "one\nin the worktree\n");
    rig.edit(2, &repo, &wt.join("b.txt"), "keep\nfrom 2\n");
    let view = rig.pass(&[]);
    let place = view.places.iter().find(|p| p.top == wt).expect("a place for the worktree");
    assert!(place.worktree);
    assert_eq!(place.branch.as_deref(), Some("feat"));
    assert_eq!(paths(&view, &wt, Some(1)), ["a.txt"]);
    assert_eq!(paths(&view, &wt, Some(2)), ["b.txt"]);
    // Its commit is still listed: the base is the merge base, not its own HEAD.
    assert_eq!(paths(&view, &wt, None), ["x.txt"]);
    // Not a thing of the main repository's list.
    assert!(view.sections.iter().all(|s| s.top != repo));
    // Merged into main: they are taken off.
    sh(&wt, &["add", "."]);
    sh(&wt, &["commit", "-qm", "all"]);
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &wt, Some(1)), ["a.txt"], "committing in it keeps them");
    sh(&repo, &["merge", "-q", "--no-edit", "feat"]);
    let view = rig.pass(&[]);
    assert!(view.sections.is_empty(), "{view:?}");
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_worktree_an_agent_started_in_is_compared_with_its_own_head() {
    let repo = repo("wtstart");
    let wt = worktree(&repo);
    let mut rig = Rig::new("wtstart");
    rig.start(1, &wt);
    let view = rig.pass(&[]);
    let place = view.places.iter().find(|p| p.top == wt).unwrap();
    assert_eq!(place.branch.as_deref(), Some("feat"));
    // Its snapshot is of the working folder (the commit is behind it).
    assert!(view.sections.is_empty());
    rig.edit(1, &wt, &wt.join("a.txt"), "one\nin the worktree\n");
    assert_eq!(paths(&rig.pass(&[]), &wt, Some(1)), ["a.txt"]);
    // Committed in it: they are its own HEAD's, taken off.
    sh(&wt, &["commit", "-qam", "agent"]);
    assert!(rig.pass(&[]).sections.is_empty());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_nested_worktree_is_not_listed_in_the_main_repository_but_a_submodule_change_is() {
    let repo = repo("nested");
    let source = repo_with_file("subsrc", "s.txt");
    sh(&repo, &["submodule", "add", "-q", source.to_str().unwrap(), "sub"]);
    sh(&repo, &["commit", "-qm", "sub"]);
    let mut rig = Rig::new("nested");
    rig.start(1, &repo);
    rig.pass(&[]);
    // An agent makes a worktree in the repository, and the submodule moves on.
    let wt = repo.join(".claude/worktrees/w");
    sh(&repo, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    write(&repo.join("sub"), "s.txt", "changed\n");
    sh(&repo.join("sub"), &["commit", "-qam", "in the submodule"]);
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, None), ["sub"]);
    let _ = std::fs::remove_dir_all(repo);
    let _ = std::fs::remove_dir_all(source);
}

/// A repository with one committed file.
fn repo_with_file(name: &str, file: &str) -> PathBuf {
    let repo = tmp(name);
    sh(&repo, &["init", "-q", "-b", "main"]);
    write(&repo, file, "x\n");
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-qm", "init"]);
    repo
}

#[test]
fn a_removed_worktrees_place_goes_with_its_files() {
    let repo = repo("wtgone");
    let mut rig = Rig::new("wtgone");
    rig.start(1, &repo);
    let wt = worktree(&repo);
    rig.edit(1, &wt, &wt.join("a.txt"), "one\nin the worktree\n");
    let view = rig.pass(&[]);
    assert_eq!(view.places.len(), 2);
    assert!(!view.sections.is_empty());
    sh(&repo, &["worktree", "remove", "--force", wt.to_str().unwrap()]);
    let view = rig.pass(&[]);
    assert_eq!(view.places.len(), 1);
    assert!(view.sections.is_empty());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn an_ignored_file_an_agent_edited_is_listed_and_other_ignored_files_are_not() {
    let repo = repo("ignored");
    write(&repo, ".gitignore", "*.log\n");
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-qm", "ignore"]);
    write(&repo, "app.log", "old\n");
    write(&repo, "other.log", "x\n");
    let mut rig = Rig::new("ignored");
    rig.start(1, &repo);
    rig.edit(1, &repo, &repo.join("app.log"), "old\nnew\n");
    rig.edit(1, &repo, &repo.join("fresh.log"), "fresh\n");
    write(&repo, "other.log", "x\nchanged\n");
    let view = rig.pass(&[]);
    assert_eq!(file(&view, &repo, Some(1), "app.log").map(|f| (f.status, f.added, f.removed)), Some(('M', 1, 0)));
    assert_eq!(file(&view, &repo, Some(1), "fresh.log").map(|f| f.status), Some('A'));
    assert!(paths(&view, &repo, None).is_empty(), "{view:?}");
    // Accepted, it stays followed: not "deleted" for being ignored.
    assert!(rig.model.accept(&repo, &["app.log".to_owned()]));
    assert_eq!(paths(&rig.pass(&[]), &repo, Some(1)), ["fresh.log"]);
    rig.edit(1, &repo, &repo.join("app.log"), "old\nnew\nmore\n");
    assert_eq!(paths(&rig.pass(&[1]), &repo, Some(1)), ["app.log", "fresh.log"]);
    // Rejected: back as it was before the turn.
    assert_eq!(rig.model.reject(&repo, "app.log"), Ok(None));
    assert_eq!(read(&repo, "app.log").as_deref(), Some("old\nnew\n"));
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn many_files_are_accepted_in_one_go_and_only_the_ones_asked_for() {
    let repo = repo("many");
    let mut rig = Rig::new("many");
    rig.start(1, &repo);
    for (name, text) in [("a.txt", "one\n+\n"), ("b.txt", "keep\n+\n"), ("c.txt", "new\n"), ("d.txt", "d\n")] {
        rig.edit(1, &repo, &repo.join(name), text);
    }
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    rig.pass(&[]);
    // d.txt changes after the list was read: it isn't what "accept" was asked for.
    write(&repo, "d.txt", "d\nlater\n");
    let asked: Vec<String> = ["a.txt", "b.txt", "c.txt", "gone.txt"].iter().map(|s| (*s).to_owned()).collect();
    assert!(rig.model.accept(&repo, &asked));
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["d.txt"]);
    assert_eq!(file(&view, &repo, Some(1), "d.txt").map(|f| f.added), Some(2), "its whole change, not the part since");
    assert!(paths(&view, &repo, None).is_empty());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn paths_with_spaces_globs_a_leading_colon_and_non_ascii_names_are_taken_literally() {
    let repo = tmp("names");
    sh(&repo, &["init", "-q", "-b", "main"]);
    let names = ["sp ace.txt", "gl*ob[1].txt", ":colon.txt", "ünï.txt", "-dash.txt", "dir/in side.txt"];
    for n in names {
        write(&repo, n, "old\n");
    }
    write(&repo, "glxob1.txt", "decoy\n");
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-qm", "init"]);
    let mut rig = Rig::new("names");
    rig.start(1, &repo);
    for n in names {
        rig.edit(1, &repo, &repo.join(n), "old\nnew\n");
    }
    let view = rig.pass(&[1]);
    let mut want: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
    want.sort();
    assert_eq!(paths(&view, &repo, Some(1)), want);
    assert!(paths(&view, &repo, None).is_empty(), "the decoy file the glob would match is untouched");
    // Reject one, accept the rest in one go.
    assert_eq!(rig.model.reject(&repo, ":colon.txt"), Ok(None));
    assert_eq!(read(&repo, ":colon.txt").as_deref(), Some("old\n"));
    assert_eq!(read(&repo, "gl*ob[1].txt").as_deref(), Some("old\nnew\n"));
    let rest: Vec<String> = want.iter().filter(|n| *n != ":colon.txt").cloned().collect();
    assert!(rig.model.accept(&repo, &rest));
    assert!(rig.pass(&[]).sections.is_empty());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn an_edit_outside_any_repository_does_nothing() {
    let repo = repo("outside");
    let plain = tmp("outside-plain");
    let mut rig = Rig::new("outside");
    rig.start(1, &repo);
    let before = rig.pass(&[]);
    rig.edit(1, &plain, &plain.join("notes/plan.md"), "a plan\n");
    let view = rig.pass(&[1]);
    assert_eq!(view, before);
    assert!(view.sections.is_empty());
    // Its before copy is gone too.
    let left: Vec<_> = std::fs::read_dir(rig.state.join("agent-1-1.before")).map(|d| d.flatten().collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    let _ = std::fs::remove_dir_all(repo);
    let _ = std::fs::remove_dir_all(plain);
}

#[test]
fn an_edit_in_another_repository_follows_it_from_before_the_edit() {
    let repo = repo("home");
    let other = repo_with_file("elsewhere", "o.txt");
    let mut rig = Rig::new("elsewhere");
    rig.start(1, &repo);
    // Only looking into another repository doesn't follow it.
    rig.hook(1, "pre", "Bash", "toolu_l", &other, serde_json::json!({ "command": "ls" }));
    assert_eq!(rig.pass(&[]).places.len(), 1);
    write(&other, "o.txt", "x\nmine\n");
    rig.edit(1, &repo, &other.join("o.txt"), "x\nmine\nagent\n");
    let view = rig.pass(&[]);
    assert_eq!(view.places.len(), 2);
    assert_eq!(file(&view, &other, Some(1), "o.txt").map(|f| (f.added, f.removed)), Some((1, 0)));
    let _ = std::fs::remove_dir_all(repo);
    let _ = std::fs::remove_dir_all(other);
}

#[test]
fn accept_and_reject_in_a_worktree_leave_the_main_repository_alone() {
    let repo = repo("wtonly");
    let mut rig = Rig::new("wtonly");
    rig.start(1, &repo);
    let wt = worktree(&repo);
    rig.edit(1, &wt, &wt.join("a.txt"), "one\nworktree\n");
    rig.edit(1, &wt, &wt.join("b.txt"), "keep\nworktree\n");
    let view = rig.pass(&[1]);
    let main_base = view.places.iter().find(|p| p.top == repo).unwrap().base.clone();
    let index = std::fs::read(repo.join(".git/index")).unwrap();
    let main_status = sh(&repo, &["status", "--porcelain"]);
    assert_eq!(rig.model.reject(&wt, "a.txt"), Ok(None));
    assert_eq!(read(&wt, "a.txt").as_deref(), Some("one\n"));
    assert!(rig.model.accept(&wt, &["b.txt".to_owned()]));
    let view = rig.pass(&[]);
    assert!(view.sections.iter().all(|s| s.top == wt || s.files.is_empty()));
    assert!(paths(&view, &wt, Some(1)).is_empty(), "{view:?}");
    assert_eq!(view.places.iter().find(|p| p.top == repo).unwrap().base, main_base);
    assert_eq!(std::fs::read(repo.join(".git/index")).unwrap(), index);
    assert_eq!(sh(&repo, &["status", "--porcelain"]), main_status);
    assert_eq!(read(&repo, "a.txt").as_deref(), Some("one\n"));
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_closed_agents_files_stay_listed() {
    let repo = repo("closed");
    let mut rig = Rig::new("closed");
    rig.start(1, &repo);
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nagent\n");
    rig.pass(&[]);
    rig.close(1);
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_commit_in_the_repository_takes_the_files_that_now_equal_head_off_the_list() {
    let repo = repo("headmoved");
    let mut rig = Rig::new("headmoved");
    rig.start(1, &repo);
    rig.edit(1, &repo, &repo.join("a.txt"), "one\ntwo\n");
    rig.edit(1, &repo, &repo.join("b.txt"), "keep\ntwo\n");
    assert_eq!(paths(&rig.pass(&[]), &repo, Some(1)), ["a.txt", "b.txt"]);
    // (The model reads HEAD itself: nothing is told of the commit.)
    sh(&repo, &["add", "a.txt"]);
    sh(&repo, &["commit", "-qm", "a"]);
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

// What the UI's side makes of the model's view.

#[test]
fn sections_come_in_display_order_and_a_file_is_counted_once() {
    let repo = repo("order");
    let mut c = Changes::new(|| {});
    let mut one = info(1, &repo);
    one.status = Some(tmp("order-state").join("agent-1-1.status"));
    let two = info(2, &repo);
    c.on_agents(&[one, two]);
    settle(&mut c, |c| c.following());
    // The changes of the view, as the worker would say them.
    let file = |p: &str, n| ChangedFile { path: p.into(), status: 'M', added: n, removed: 0, binary: false };
    c.view = View {
        places: vec![PlaceView { top: repo.clone(), base: "b".into(), since: "10:00".into(), worktree: false, branch: None, from_branch_point: false }],
        sections: vec![
            model::SectionData { agent: Some(1), top: repo.clone(), files: vec![file("a.txt", 2), file("b.txt", 1)] },
            model::SectionData { agent: Some(2), top: repo.clone(), files: vec![file("a.txt", 2)] },
            model::SectionData { agent: Some(7), top: repo.clone(), files: vec![file("old.txt", 1)] },
            model::SectionData { agent: None, top: repo.clone(), files: vec![file("o.txt", 4)] },
        ],
    };
    let order = |current| c.sections(current).iter().map(|s| (s.agent, s.title.clone())).collect::<Vec<_>>();
    assert_eq!(order(None), [(Some(1), Some("Claude 1".into())), (Some(2), Some("Claude 2".into())), (Some(7), Some("Agent".into())), (None, None)]);
    assert_eq!(order(Some(2))[0], (Some(2), Some("Claude 2".into())));
    assert_eq!(c.sections(None)[0].since, "10:00");
    // a.txt is in two sections: once in the totals.
    assert_eq!(c.totals(), (2 + 1 + 1 + 4, 0));
    let _ = std::fs::remove_dir_all(repo);
}

// What an edit's before copy may take out of the list.

/// A hook-less event, for a model driven by hand.
fn event(tool: Tool, phase: Phase, id: &str, time: u64, cwd: &Path) -> EditEvent {
    EditEvent { time, phase, tool, id: id.into(), cwd: cwd.to_path_buf(), path: None, before: None, mtime: None }
}

fn added(view: &View, top: &Path, agent: Option<u64>, path: &str) -> Option<usize> {
    file(view, top, agent, path).map(|f| f.added)
}

#[test]
fn an_edit_after_a_shell_change_in_one_pass_shows_both() {
    let repo = repo("sed");
    let mut rig = Rig::new("sed");
    rig.start(1, &repo);
    rig.start(2, &repo);
    rig.pass(&[]);
    // `sed -i` by agent 1, then Edit by agent 1: the copy holds the sed's change.
    rig.bash(1, &repo, || write(&repo, "a.txt", "one\nsed\n"));
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nsed\nedit\n");
    // Bash by agent 1, then Edit by agent 2: both are credited.
    rig.bash(1, &repo, || write(&repo, "b.txt", "keep\nbash\n"));
    rig.edit(2, &repo, &repo.join("b.txt"), "keep\nbash\nedit\n");
    // A change nobody explains, then an Edit.
    write(&repo, "c.txt", "new\n");
    tick();
    rig.edit(2, &repo, &repo.join("c.txt"), "new\nedit\n");
    let view = rig.pass(&[]);
    assert_eq!(added(&view, &repo, Some(1), "a.txt"), Some(2));
    assert_eq!(added(&view, &repo, Some(1), "b.txt"), Some(2));
    assert_eq!(added(&view, &repo, Some(2), "b.txt"), Some(2));
    assert_eq!(added(&view, &repo, Some(2), "c.txt"), Some(2));
    assert!(paths(&view, &repo, None).is_empty(), "{view:?}");
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_save_in_the_same_batch_as_the_edit_counts_as_the_users() {
    let repo = repo("batch");
    let mut rig = Rig::new("batch");
    rig.start(1, &repo);
    rig.pass(&[]);
    write(&repo, "a.txt", "one\nmine\n");
    rig.model.saved(&repo.join("a.txt"));
    rig.edit(1, &repo, &repo.join("a.txt"), "one\nmine\nagent\n");
    let view = rig.pass(&[]);
    assert_eq!(added(&view, &repo, Some(1), "a.txt"), Some(1));
    // A save of a file somebody else changed first is not the user's alone.
    write(&repo, "b.txt", "keep\nother\n");
    rig.pass(&[]);
    tick();
    write(&repo, "b.txt", "keep\nother\nmine\n");
    rig.model.saved(&repo.join("b.txt"));
    rig.edit(1, &repo, &repo.join("b.txt"), "keep\nother\nmine\nagent\n");
    let view = rig.pass(&[]);
    assert_eq!(added(&view, &repo, Some(1), "b.txt"), Some(3));
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_place_at_the_branch_point_keeps_the_commits_when_a_file_is_edited() {
    let repo = repo("bp");
    let mut rig = Rig::new("bp");
    rig.start(1, &repo);
    rig.pass(&[]);
    let wt = repo.join(".claude/worktrees/w");
    sh(&repo, &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    let wt = wt.canonicalize().unwrap();
    write(&wt, "a.txt", "one\ncommitted\n");
    sh(&wt, &["commit", "-qam", "earlier"]);
    // The first thing the model sees of it is an edit of that file; and the user saved it there.
    rig.model.saved(&wt.join("a.txt"));
    rig.edit(1, &repo, &wt.join("a.txt"), "one\ncommitted\nedit\n");
    let view = rig.pass(&[]);
    assert_eq!(added(&view, &wt, Some(1), "a.txt"), Some(2), "the commit's change and the edit's");
    let place = |top: &Path| view.places.iter().find(|p| p.top == top).unwrap().from_branch_point;
    assert!(place(&wt));
    assert!(!place(&repo));
    let _ = std::fs::remove_dir_all(repo);
}

/// Main moves on, then the worktree takes it in: `how` is "rebase" or "merge".
fn main_moves_and_the_worktree_takes_it_in(how: &str) {
    let repo = repo(&format!("take-{how}"));
    let mut rig = Rig::new(&format!("take-{how}"));
    rig.start(1, &repo);
    rig.pass(&[]);
    let wt = worktree(&repo);
    rig.edit(1, &wt, &wt.join("a.txt"), "one\nagent\n");
    rig.pass(&[]);
    // A commit on main: nothing of it is the agent's, and nothing comes off yet.
    write(&repo, "m.txt", "main\n");
    sh(&repo, &["add", "m.txt"]);
    sh(&repo, &["commit", "-qm", "main moves"]);
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &wt, Some(1)), ["a.txt"]);
    // A commit in the worktree alone takes nothing off the list.
    sh(&wt, &["commit", "-qam", "agent"]);
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &wt, Some(1)), ["a.txt"]);
    assert_eq!(paths(&view, &wt, None), ["x.txt"]);
    // The worktree takes main in: m.txt is main's, not the agents'.
    sh(&wt, &[how, "main"]);
    assert_eq!(read(&wt, "m.txt").as_deref(), Some("main\n"));
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &wt, Some(1)), ["a.txt"]);
    assert_eq!(paths(&view, &wt, None), ["x.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_rebase_of_main_in_a_worktree_lists_only_the_agents_own_files() {
    main_moves_and_the_worktree_takes_it_in("rebase");
}

#[test]
fn a_merge_of_main_in_a_worktree_lists_only_the_agents_own_files() {
    main_moves_and_the_worktree_takes_it_in("merge");
}

#[test]
fn a_file_written_while_a_pass_runs_is_settled_by_the_next_pass() {
    let repo = repo("late");
    let mut rig = Rig::new("late");
    rig.start(1, &repo);
    rig.pass(&[]);
    tick();
    // A call that is still running: the file is newer than the pass, but the call has no end.
    write(&repo, "a.txt", "one\nbash\n");
    let m = git::mtime_ms(&repo.join("a.txt")).unwrap();
    rig.model.apply(1, &event(Tool::Bash, Phase::Pre, "b1", m - 20, &repo), m);
    let view = rig.model.pass(m - 1, &[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt"]);
    rig.model.apply(1, &event(Tool::Bash, Phase::Post, "b1", m + 5, &repo), m);
    // Its call was not read yet when the pass began: the file isn't marked as looked at.
    tick();
    write(&repo, "b.txt", "keep\nbash\n");
    let m = git::mtime_ms(&repo.join("b.txt")).unwrap();
    let view = rig.model.pass(m - 1, &[]);
    assert_eq!(paths(&view, &repo, None), ["b.txt"]);
    rig.model.apply(1, &event(Tool::Bash, Phase::Pre, "b2", m - 20, &repo), m);
    rig.model.apply(1, &event(Tool::Bash, Phase::Post, "b2", m + 10, &repo), m);
    let view = rig.model.pass(m + 100, &[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["a.txt", "b.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_deleted_file_no_agent_was_found_for_gets_one_more_try() {
    let repo = repo("goneagain");
    let mut rig = Rig::new("goneagain");
    rig.start(1, &repo);
    let t = now();
    rig.model.pass(t, &[]);
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    let view = rig.model.pass(t + 1000, &[]);
    assert_eq!(paths(&view, &repo, None), ["gone.txt"]);
    // The call that removed it is read late.
    rig.model.apply(1, &event(Tool::Bash, Phase::Pre, "b1", t + 300, &repo), t + 2000);
    rig.model.apply(1, &event(Tool::Bash, Phase::Post, "b1", t + 400, &repo), t + 2000);
    let view = rig.model.pass(t + 2000, &[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["gone.txt"]);
    // (Once: a later call doesn't take it.)
    rig.model.apply(1, &event(Tool::Bash, Phase::Pre, "b2", t + 2500, &repo), t + 3000);
    std::fs::remove_file(repo.join("b.txt")).unwrap();
    let view = rig.model.pass(t + 3000, &[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["b.txt", "gone.txt"]);
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_file_an_edit_call_has_open_is_not_credited_to_another_agents_call() {
    let repo = repo("openedit");
    let mut rig = Rig::new("openedit");
    rig.start(1, &repo);
    rig.start(2, &repo);
    rig.pass(&[]);
    let f = repo.join("b.txt");
    let input = serde_json::json!({ "file_path": f });
    rig.hook(2, "pre", "Bash", "toolu_b", &repo, serde_json::json!({ "command": "sleep" }));
    tick();
    rig.hook(1, "pre", "Edit", "toolu_e", &repo, input.clone());
    write(&repo, "b.txt", "keep\nedit\n");
    let view = rig.pass(&[]);
    assert!(paths(&view, &repo, Some(2)).is_empty(), "{view:?}");
    tick();
    rig.hook(1, "post", "Edit", "toolu_e", &repo, input);
    rig.hook(2, "post", "Bash", "toolu_b", &repo, serde_json::json!({ "command": "sleep" }));
    let view = rig.pass(&[]);
    assert_eq!(paths(&view, &repo, Some(1)), ["b.txt"]);
    assert!(paths(&view, &repo, Some(2)).is_empty(), "{view:?}");
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn an_edit_through_a_symlink_credits_the_target() {
    let repo = tmp("link");
    sh(&repo, &["init", "-q", "-b", "main"]);
    write(&repo, "target.txt", "t\n");
    std::os::unix::fs::symlink("target.txt", repo.join("link.txt")).unwrap();
    sh(&repo, &["add", "."]);
    sh(&repo, &["commit", "-qm", "init"]);
    let mut rig = Rig::new("link");
    rig.start(1, &repo);
    let link_before = entries_in(&repo, &rig.pass(&[]).places[0].base, &["link.txt".to_owned()]).unwrap();
    assert_eq!(link_before["link.txt"].0, "120000");
    rig.edit(1, &repo, &repo.join("link.txt"), "t\nvia the link\n");
    let view = rig.pass(&[1]);
    assert_eq!(paths(&view, &repo, Some(1)), ["target.txt"]);
    assert!(paths(&view, &repo, None).is_empty());
    let link_after = entries_in(&repo, &view.places[0].base, &["link.txt".to_owned()]).unwrap();
    assert_eq!(link_after, link_before, "the link's own entry is left alone");
    assert_eq!(rig.model.reject(&repo, "target.txt"), Ok(None));
    assert_eq!(read(&repo, "target.txt").as_deref(), Some("t\n"));
    assert!(std::fs::symlink_metadata(repo.join("link.txt")).unwrap().file_type().is_symlink());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn git_moving_is_noticed_without_a_pass() {
    let repo = repo("gitmoved");
    let mut rig = Rig::new("gitmoved");
    rig.start(1, &repo);
    let wt = worktree(&repo);
    rig.edit(1, &wt, &wt.join("a.txt"), "one\nin the worktree\n");
    rig.pass(&[]);
    assert!(!rig.model.git_moved());
    // A file alone doesn't count: that is for the disk watcher and the hooks.
    write(&repo, "a.txt", "changed\n");
    assert!(!rig.model.git_moved());
    // A commit in the worktree, one in the main repository, and the worktree removed.
    let steps: [(&Path, &[&str]); 3] =
        [(&wt, &["commit", "-qam", "there"]), (&repo, &["commit", "-qam", "here"]), (&repo, &["worktree", "remove", "--force", wt.to_str().unwrap()])];
    for (dir, args) in steps {
        sh(dir, args);
        assert!(rig.model.git_moved(), "{args:?}");
        rig.pass(&[]);
        assert!(!rig.model.git_moved(), "{args:?}: settled by the pass");
    }
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn a_commit_is_taken_in_when_gits_status_is_read() {
    let repo = repo("gitread");
    let mut c = Changes::new(|| {});
    c.on_agents(&[info(1, &repo)]);
    settle(&mut c, |c| c.following());
    write(&repo, "a.txt", "changed\n");
    c.refresh();
    settle(&mut c, |c| listed(c) == ["a.txt"]);
    sh(&repo, &["commit", "-qam", "all"]);
    c.git_read();
    settle(&mut c, |c| c.is_empty());
    let _ = std::fs::remove_dir_all(repo);
}

#[test]
fn the_comparison_names_where_it_starts() {
    assert_eq!(compared_text(false), "before the agents → now");
    assert_eq!(compared_text(true), "where it branched off → now");
}

#[test]
fn include_takes_what_it_names() {
    let two = vec!["a".to_owned(), "b".to_owned()];
    assert!(Include::File("a").takes("a") && !Include::File("a").takes("b"));
    assert!(Include::Files(&two).takes("b") && !Include::Files(&two).takes("c"));
    assert!(Include::All.takes("anything"));
}
