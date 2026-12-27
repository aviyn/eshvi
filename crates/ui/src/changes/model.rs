//! What the agents changed, and who: the worker's model. Hooks (`agent_edits`) say which agent
//! changed which file, where; a comparison on disk with git (`git`) says what changed.
//!
//! - A **place** is a working tree that is followed: a snapshot of it, taken when an agent
//!   started there, when one edited there (another repository), or, for a linked worktree an
//!   agent's `cwd` or edit is in, the tree of the merge base with the main worktree's `HEAD`
//!   (the agent's commits there count).
//! - A **credit** says that an agent changed a file in a place: an edit tool on its Post, or a
//!   Bash call whose interval holds the file's modification time (or, for a deleted file, the
//!   time it was first seen gone). A file may have several.
//! - **Yours** are files saved in Eshvi-n's own Neovim that nobody had changed: not shown until
//!   something touches them again.
//! - Everything else that differs is "Other changes": nothing on disk goes unshown.
//!
//! The model is driven by calls (`agents`, `saved`, `accept`, `reject`, `pass`), so it runs
//! without a thread in tests; `worker` runs it on one.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::git::{self, ChangedFile, RepoInfo, Snapshot, Was};
use crate::agent_edits::{Before, EditEvent, EditLog, Phase, Tool};

/// A file as the model names it: its place's top, and its path in it.
pub type Key = (PathBuf, String);

/// The most Bash intervals kept.
const MAX_INTERVALS: usize = 4000;

/// An agent as the model is told of it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentSpec {
    pub id: u64,
    /// Where it started.
    pub cwd: PathBuf,
    /// Its status file (`ESHVI_AGENT_STATUS`): the hooks' logs are beside it.
    pub status: Option<PathBuf>,
}

/// A place as the UI is told of it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceView {
    pub top: PathBuf,
    /// The tree its files are compared against.
    pub base: String,
    /// When it was taken ("14:05").
    pub since: String,
    /// A linked worktree.
    pub worktree: bool,
    /// The branch checked out there (a worktree; none when detached).
    pub branch: Option<String>,
    /// It starts at the branch point (the merge base with the main worktree's `HEAD`), not at
    /// the time `since` says.
    pub from_branch_point: bool,
}

/// The files of one agent in one place (none: those nobody is credited with).
#[derive(Clone, Debug, PartialEq)]
pub struct SectionData {
    pub agent: Option<u64>,
    pub top: PathBuf,
    pub files: Vec<ChangedFile>,
}

/// The model as the UI shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub places: Vec<PlaceView>,
    /// By place, each agent's (by id) and then "Other changes". Not empty ones.
    pub sections: Vec<SectionData>,
}

/// A working tree that is followed.
struct Place {
    snap: Snapshot,
    worktree: bool,
    branch: Option<String>,
    /// Whose `HEAD` a commit is looked for in: the main worktree's, for a worktree found through
    /// the hooks (merging takes its files off, committing in it doesn't); none: its own.
    compare: Option<PathBuf>,
    /// That `HEAD` at the last look.
    head: Option<String>,
    /// For a place that compares with the main worktree: its own `HEAD` at the last look (a
    /// rebase or merge there moves it).
    own_head: Option<String>,
    /// It starts at the merge base: what was there before the agents (commits included) counts.
    branch_point: bool,
    /// What differs from the snapshot, as of the last pass.
    files: Vec<ChangedFile>,
    /// Of those, the user's own saves: not shown.
    hidden: HashSet<String>,
    /// When it was last read (milliseconds).
    checked: u64,
}

impl Place {
    /// The `HEAD` commits are looked for in and, if that is the main worktree's, this one's own;
    /// and whether either moved since the last look.
    fn heads(&self) -> (Option<String>, Option<String>, bool) {
        let head = git::head_of(self.compare.as_deref().unwrap_or(&self.snap.top));
        let own = self.compare.as_ref().and_then(|_| git::head_of(&self.snap.top));
        let moved = head.is_some() && head != self.head || own.is_some() && own != self.own_head;
        (head, own, moved)
    }
}

/// A Bash call.
struct Interval {
    agent: u64,
    id: String,
    cwd: PathBuf,
    start: u64,
    /// None: still running (or never reported back).
    end: Option<u64>,
}

/// An edit call that began and hasn't finished.
struct OpenEdit {
    before: Option<Before>,
    /// The file's modification time at its Pre.
    mtime: Option<u64>,
    /// The file, in its place.
    key: Option<Key>,
}

struct AgentRec {
    id: u64,
    log: Option<EditLog>,
    /// Edit calls that began (by tool call id), and what became of the file's before copy.
    open: HashMap<String, OpenEdit>,
    /// The top of the place it started in.
    start: Option<PathBuf>,
    live: bool,
}

pub struct Model {
    places: Vec<Place>,
    agents: Vec<AgentRec>,
    credits: BTreeMap<Key, Vec<u64>>,
    /// Files saved in Eshvi-n while nobody's changes were in them, by the modification time of the
    /// save.
    yours: HashMap<Key, u64>,
    /// The modification time of the last save in Eshvi-n of each file.
    saved: HashMap<Key, u64>,
    /// The modification time each listed file had when last looked at for a shell credit.
    looked: HashMap<Key, u64>,
    /// Each listed deleted file seen gone: none once agents were found for it (or the retry was
    /// made); else the start of the window to look in again on the next pass.
    gone: HashMap<Key, Option<u64>>,
    /// The modification time each file had when it was first listed (continuously).
    first_listed: HashMap<Key, Option<u64>>,
    intervals: Vec<Interval>,
    infos: HashMap<PathBuf, RepoInfo>,
    /// Folders an agent started in that aren't followed (not said twice).
    tried: HashSet<PathBuf>,
    notes: Vec<String>,
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    pub fn new() -> Self {
        Self {
            places: Vec::new(),
            agents: Vec::new(),
            credits: BTreeMap::new(),
            yours: HashMap::new(),
            saved: HashMap::new(),
            looked: HashMap::new(),
            gone: HashMap::new(),
            first_listed: HashMap::new(),
            intervals: Vec::new(),
            infos: HashMap::new(),
            tried: HashSet::new(),
            notes: Vec::new(),
        }
    }

    /// What is worth saying (why changes aren't followed), once.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// The agents now: a new one gets the place it started in; one that is gone stops being read
    /// (what it changed stays listed).
    pub fn agents(&mut self, specs: &[AgentSpec], now: u64) {
        for spec in specs {
            if self.agents.iter().any(|a| a.id == spec.id) {
                continue;
            }
            let start = self.start_place(&spec.cwd, now);
            self.agents.push(AgentRec { id: spec.id, log: spec.status.as_deref().map(EditLog::new), open: HashMap::new(), start, live: true });
        }
        let gone: Vec<u64> = self.agents.iter().filter(|a| a.live && !specs.iter().any(|s| s.id == a.id)).map(|a| a.id).collect();
        for id in gone {
            self.stop(id, now);
            if let Some(a) = self.agents.iter_mut().find(|a| a.id == id) {
                a.live = false;
                a.log = None;
            }
        }
    }

    /// The agent's calls that never reported back are over (a turn's end, or the agent's).
    fn stop(&mut self, id: u64, now: u64) {
        for iv in self.intervals.iter_mut().filter(|iv| iv.agent == id && iv.end.is_none()) {
            iv.end = Some(now);
        }
        if let Some(a) = self.agents.iter_mut().find(|a| a.id == id) {
            let open: Vec<String> = a.open.drain().map(|(id, _)| id).collect();
            if let Some(log) = &a.log {
                for call in open {
                    log.remove_before(&call);
                }
            }
        }
    }

    /// The repository `dir` is in.
    fn info(&mut self, dir: &Path) -> Option<RepoInfo> {
        if let Some(info) = self.infos.get(dir) {
            return Some(info.clone());
        }
        let info = git::repo_info(dir)?;
        self.infos.insert(dir.to_path_buf(), info.clone());
        Some(info)
    }

    /// The place an agent starts in: a snapshot now, unless there is one.
    fn start_place(&mut self, cwd: &Path, now: u64) -> Option<PathBuf> {
        let Some(info) = self.info(cwd) else {
            if let Err(why) = git::snapshot(cwd) {
                if self.tried.insert(cwd.to_path_buf()) && self.places.is_empty() {
                    self.notes.push(format!("Agent changes aren't followed: {why}"));
                }
            }
            return None;
        };
        if !self.places.iter().any(|p| p.snap.top == info.top) {
            match git::snapshot(&info.top) {
                Ok(snap) => {
                    let head = git::head_of(&info.top);
                    let branch = info.linked.then(|| git::branch_of(&info.top)).flatten();
                    self.places.push(Place { snap, worktree: info.linked, branch, compare: None, head, own_head: None, branch_point: false, files: Vec::new(), hidden: HashSet::new(), checked: now });
                }
                Err(why) => {
                    if self.tried.insert(cwd.to_path_buf()) && self.places.is_empty() {
                        self.notes.push(format!("Agent changes aren't followed: {why}"));
                    }
                    return None;
                }
            }
        }
        Some(info.top)
    }

    /// The place of repository `info`, made if it isn't there: for a linked worktree from its
    /// merge base with the main worktree's `HEAD`; for another repository (`edited`: an agent
    /// edited a file there) from a snapshot now.
    fn place_for(&mut self, info: &RepoInfo, edited: bool, now: u64) -> Option<(usize, bool)> {
        if let Some(i) = self.places.iter().position(|p| p.snap.top == info.top) {
            return Some((i, false));
        }
        if !info.linked && !edited {
            return None;
        }
        let main_head = info.main.as_deref().filter(|_| info.linked).and_then(git::head_of);
        let at_base = main_head.as_deref().and_then(|h| git::snapshot_at_merge_base(&info.top, h));
        let found_base = at_base.is_some();
        let snap = match at_base {
            Some(snap) => snap,
            None => git::snapshot(&info.top).ok()?,
        };
        let (compare, head) = match (&main_head, found_base) {
            (Some(h), true) => (info.main.clone(), Some(h.clone())),
            _ => (None, git::head_of(&info.top)),
        };
        let own_head = compare.as_ref().and_then(|_| git::head_of(&info.top));
        let branch = info.linked.then(|| git::branch_of(&info.top)).flatten();
        self.places.push(Place { snap, worktree: info.linked, branch, compare, head, own_head, branch_point: found_base, files: Vec::new(), hidden: HashSet::new(), checked: now });
        Some((self.places.len() - 1, true))
    }

    /// The agent's folder is in a linked worktree: it is followed.
    fn follow_cwd(&mut self, cwd: &Path, now: u64) {
        if cwd.as_os_str().is_empty() {
            return;
        }
        if let Some(info) = self.info(cwd).filter(|i| i.linked) {
            self.place_for(&info, false, now);
        }
    }

    /// Where `path` is: its repository and its path in it. The folder it is in may not be there
    /// (a new file's): the nearest one that is.
    fn locate(&mut self, path: &Path) -> Option<(RepoInfo, String)> {
        // A file that is there is the one the edit tools write, through any link in the way.
        if let Ok(full) = path.canonicalize() {
            let info = self.info(full.parent()?)?;
            let rel = full.strip_prefix(&info.top).ok()?.to_str()?.to_owned();
            return Some((info, rel));
        }
        let mut dir = path.parent()?;
        while !dir.is_dir() {
            dir = dir.parent()?;
        }
        let canon = dir.canonicalize().ok()?;
        let full = canon.join(path.strip_prefix(dir).ok()?);
        let info = self.info(&canon)?;
        let rel = full.strip_prefix(&info.top).ok()?.to_str()?.to_owned();
        Some((info, rel))
    }

    /// Read what the agents' hooks logged since the last time, and take it in.
    fn read_logs(&mut self, now: u64) {
        let mut events: Vec<(u64, EditEvent)> = Vec::new();
        for rec in &mut self.agents {
            if let Some(log) = &mut rec.log {
                events.extend(log.read_new().into_iter().map(|e| (rec.id, e)));
            }
        }
        // (Stable: each agent's own order stays.)
        events.sort_by_key(|(_, e)| e.time);
        for (agent, event) in events {
            self.apply(agent, &event, now);
        }
    }

    /// Take in one logged event.
    pub fn apply(&mut self, agent: u64, e: &EditEvent, now: u64) {
        self.follow_cwd(&e.cwd, now);
        match (e.tool, e.phase) {
            (Tool::Bash, Phase::Pre) => {
                let cwd = e.cwd.canonicalize().unwrap_or_else(|_| e.cwd.clone());
                self.intervals.push(Interval { agent, id: e.id.clone(), cwd, start: e.time, end: None });
                if self.intervals.len() > MAX_INTERVALS {
                    let excess = self.intervals.len() - MAX_INTERVALS;
                    self.intervals.drain(..excess);
                }
            }
            (Tool::Bash, _) => {
                for iv in self.intervals.iter_mut().filter(|iv| iv.agent == agent && iv.id == e.id && iv.end.is_none()) {
                    iv.end = Some(e.time);
                }
            }
            (tool, Phase::Pre) if tool.is_edit() => {
                let key = e.path.as_deref().and_then(|p| self.locate(p)).map(|(info, rel)| (info.top, rel));
                if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent) {
                    a.open.insert(e.id.clone(), OpenEdit { before: e.before, mtime: e.mtime, key });
                }
            }
            (tool, Phase::Fail) if tool.is_edit() => {
                let (copy, ..) = self.finish_edit(agent, &e.id);
                if let Some(copy) = copy {
                    let _ = std::fs::remove_file(copy);
                }
            }
            (tool, Phase::Post) if tool.is_edit() => self.edited(agent, e, now),
            _ => {}
        }
    }

    /// The edit call is over: its before copy's place, what became of the copy, and the file's
    /// modification time before it.
    fn finish_edit(&mut self, agent: u64, id: &str) -> (Option<PathBuf>, Option<Before>, Option<u64>) {
        let Some(a) = self.agents.iter_mut().find(|a| a.id == agent) else { return (None, None, None) };
        let open = a.open.remove(id);
        let (before, mtime) = open.map_or((None, None), |o| (o.before, o.mtime));
        let copy = a.log.as_ref().and_then(|l| l.before_path(id)).filter(|_| before == Some(Before::Copy));
        (copy, before, mtime)
    }

    /// Whether an edit call of some agent is on `key` and hasn't finished.
    fn edit_open(&self, key: &Key) -> bool {
        self.agents.iter().any(|a| a.open.values().any(|o| o.key.as_ref() == Some(key)))
    }

    /// An edit tool succeeded: the agent is credited with the file.
    ///
    /// If nobody was, the file as it was before the edit (its copy) becomes the snapshot's
    /// version of it only when that is known to hold nothing of anyone else's: it is the
    /// user's own save in Eshvi-n (not listed as another's change), or the place was just made by
    /// this edit (the snapshot has the edit in it), or git ignores the file and it wasn't
    /// followed yet (the snapshot lacks it). A place that starts at the branch point keeps it:
    /// only the last applies. Otherwise the snapshot stays, so a change nobody has looked at
    /// (a `sed -i`, a background shell) is not swallowed, and the agents whose Bash calls held
    /// the file's modification time then are credited too.
    fn edited(&mut self, agent: u64, e: &EditEvent, now: u64) {
        let (copy, before, mtime) = self.finish_edit(agent, &e.id);
        let done = |copy: Option<PathBuf>| {
            if let Some(copy) = copy {
                let _ = std::fs::remove_file(copy);
            }
        };
        let Some((info, rel)) = e.path.as_deref().and_then(|p| self.locate(p)) else { return done(copy) };
        let Some((i, created)) = self.place_for(&info, true, now) else { return done(copy) };
        let key: Key = (info.top.clone(), rel.clone());
        if self.credits.get(&key).is_none_or(Vec::is_empty) {
            let place = &self.places[i];
            let new_ignored = !place.snap.forced.contains(&rel) && git::is_ignored(&info.top, &rel);
            let made_here = created && !place.branch_point;
            let listed_as_others = place.files.iter().any(|f| f.path == rel) && !place.hidden.contains(&rel) && !self.yours.contains_key(&key);
            let yours = !place.branch_point && mtime.is_some() && self.saved.get(&key) == mtime.as_ref() && !listed_as_others;
            let was = match before {
                Some(Before::Copy) if yours || made_here || new_ignored => copy.as_deref().map(Was::Copy),
                Some(Before::Absent) if made_here || new_ignored => Some(Was::Absent),
                _ => None,
            };
            if let Some(was) = was {
                if let Some(next) = git::put_was(&self.places[i].snap, &rel, was) {
                    self.places[i].snap = next;
                }
            } else if let Some(m) = mtime.filter(|m| self.saved.get(&key) != Some(m)) {
                let agents = self.shell_agents(&info.top, Some(m), self.places[i].checked, now);
                self.credit(&key, &agents);
            }
            if new_ignored {
                self.places[i].snap.forced.push(rel.clone());
            }
        }
        done(copy);
        self.credit(&key, &[agent]);
        self.yours.remove(&key);
        // (The file's change is the edit's: a Bash call overlapping it isn't credited with it.)
        if let Some(m) = git::mtime_ms(&info.top.join(&rel)) {
            self.looked.insert(key, m);
        }
    }

    fn credit(&mut self, key: &Key, agents: &[u64]) {
        let list = self.credits.entry(key.clone()).or_default();
        for a in agents {
            if !list.contains(a) {
                list.push(*a);
            }
        }
    }

    /// A file was saved in Eshvi-n's Neovim (`path` absolute). It is the user's own change, not
    /// shown, unless it was listed before this save (someone else's change is in it).
    pub fn saved(&mut self, path: &Path) {
        let Some(m) = git::mtime_ms(path) else { return };
        let Ok(canon) = path.canonicalize() else { return };
        let Some(i) = (0..self.places.len()).filter(|&i| canon.starts_with(&self.places[i].snap.top)).max_by_key(|&i| self.places[i].snap.top.as_os_str().len()) else { return };
        let top = self.places[i].snap.top.clone();
        let Some(rel) = canon.strip_prefix(&top).ok().and_then(Path::to_str).map(str::to_owned) else { return };
        let key: Key = (top, rel);
        self.saved.insert(key.clone(), m);
        let credited = self.credits.get(&key).is_some_and(|c| !c.is_empty());
        // Listed already, not because of this save: it has changes of someone else's in it.
        let listed = self.places[i].files.iter().any(|f| f.path == key.1) && self.first_listed.get(&key) != Some(&Some(m));
        if self.yours.contains_key(&key) || (!credited && !listed) {
            self.yours.insert(key, m);
        }
    }

    /// Accept `paths` of the place at `top` as they are on disk now. False: no such place, or
    /// git failed (nothing changed).
    pub fn accept(&mut self, top: &Path, paths: &[String]) -> bool {
        let Some(i) = self.places.iter().position(|p| p.snap.top == top) else { return false };
        let Some(next) = git::accept_now(&self.places[i].snap, paths) else { return false };
        self.places[i].snap = next;
        self.places[i].files.retain(|f| !paths.contains(&f.path));
        for path in paths {
            self.drop_file(&(top.to_path_buf(), path.clone()));
        }
        true
    }

    /// Forget who changed a file (it was accepted).
    fn drop_file(&mut self, key: &Key) {
        self.credits.remove(key);
        self.yours.remove(key);
        self.gone.remove(key);
        self.first_listed.remove(key);
    }

    /// Put `path` of the place at `top` back as it was before the agents' latest turn. `Ok`: the
    /// blob its contents were kept as, if they were in no snap point.
    pub fn reject(&mut self, top: &Path, path: &str) -> Result<Option<String>, String> {
        let Some(place) = self.places.iter().find(|p| p.snap.top == top) else { return Err("that folder isn't followed any more".into()) };
        let put = git::reject_file(&place.snap, path).map_err(|e| e.to_string())?;
        // (Written by Eshvi-n: no Bash call gets the credit for it.)
        let key: Key = (top.to_path_buf(), path.to_owned());
        if let Some(m) = git::mtime_ms(&top.join(path)) {
            self.looked.insert(key, m);
        }
        Ok(put.and_then(|p| p.kept))
    }

    /// Read the logs, look at every place again and say what is there. `ended`: agents whose turn
    /// ended (their working folders are kept as snap points, and what they began and never
    /// finished is over).
    pub fn pass(&mut self, now: u64, ended: &[u64]) -> View {
        self.read_logs(now);
        self.drop_removed();
        let turn = self.turn_places(ended);
        for i in 0..self.places.len() {
            self.check_head(i);
            self.list_place(i, now, turn.contains(&i));
        }
        for &id in ended {
            self.stop(id, now);
        }
        self.view()
    }

    /// The places where an ended turn changed something, or began.
    fn turn_places(&self, ended: &[u64]) -> HashSet<usize> {
        let at = |top: &Path| self.places.iter().position(|p| p.snap.top == top);
        let mut places = HashSet::new();
        for (key, agents) in &self.credits {
            if agents.iter().any(|a| ended.contains(a)) {
                places.extend(at(&key.0));
            }
        }
        for rec in self.agents.iter().filter(|a| ended.contains(&a.id)) {
            places.extend(rec.start.as_deref().and_then(at));
        }
        places
    }

    /// A place whose folder is gone (a removed worktree) goes, with what is known of its files.
    fn drop_removed(&mut self) {
        let gone: Vec<PathBuf> = self.places.iter().filter(|p| !p.snap.top.exists()).map(|p| p.snap.top.clone()).collect();
        if gone.is_empty() {
            return;
        }
        self.places.retain(|p| !gone.contains(&p.snap.top));
        self.credits.retain(|k, _| !gone.contains(&k.0));
        self.yours.retain(|k, _| !gone.contains(&k.0));
        self.saved.retain(|k, _| !gone.contains(&k.0));
        self.looked.retain(|k, _| !gone.contains(&k.0));
        self.gone.retain(|k, _| !gone.contains(&k.0));
        self.first_listed.retain(|k, _| !gone.contains(&k.0));
        self.infos.retain(|_, i| !gone.contains(&i.top));
        for a in &mut self.agents {
            if a.start.as_ref().is_some_and(|s| gone.contains(s)) {
                a.start = None;
            }
        }
    }

    /// Whether git moved since the last pass: a place's folder is gone, or a `HEAD` it goes by is
    /// at another commit. Cheap: nothing is listed.
    pub fn git_moved(&self) -> bool {
        self.places.iter().any(|p| !p.snap.top.exists() || p.heads().2)
    }

    /// `HEAD` moved (a commit here or in a terminal, a checkout, a merge): the files that now
    /// equal it are accepted. A worktree compares with the main worktree's `HEAD`, and looks
    /// when that moves, or its own does (a rebase or merge of main there brings in everything
    /// main changed); a commit there alone takes nothing off.
    fn check_head(&mut self, i: usize) {
        let (head, own, moved) = self.places[i].heads();
        let place = &mut self.places[i];
        let top = place.snap.top.clone();
        if head.is_some() {
            place.head.clone_from(&head);
        }
        if own.is_some() {
            place.own_head = own;
        }
        let Some(head) = head.filter(|_| moved) else { return };
        if let Some((next, done)) = git::accept_committed(&self.places[i].snap, &head) {
            self.places[i].snap = next;
            for path in done {
                self.drop_file(&(top.clone(), path));
            }
        }
    }

    /// Read place `i`'s files again (`write`: keep the working folder as a snap point), and
    /// settle who they belong to.
    fn list_place(&mut self, i: usize, now: u64, write: bool) {
        let snap = self.places[i].snap.clone();
        let listed = if write { git::changed(&snap).map(|(files, tree)| (files, Some(tree))) } else { git::changed_now(&snap).map(|files| (files, None)) };
        // (Git failed: what was known stays.)
        let Some((files, tree)) = listed else { return };
        let top = snap.top.clone();
        let files: Vec<ChangedFile> = files.into_iter().filter(|f| !git::is_nested_worktree(&top, &f.path)).collect();
        if let Some(tree) = tree {
            let place = &mut self.places[i];
            if place.snap.points.last().unwrap_or(&place.snap.base) != &tree {
                place.snap.points.push(tree);
            }
        }
        // What is no longer listed is forgotten: changed back, or accepted from outside.
        let names: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
        let keep = |k: &Key| k.0 != top || names.contains(k.1.as_str());
        self.credits.retain(|k, _| keep(k));
        self.yours.retain(|k, _| keep(k));
        self.gone.retain(|k, _| keep(k));
        self.first_listed.retain(|k, _| keep(k));
        let from = self.places[i].checked;
        let mut hidden = HashSet::new();
        for f in &files {
            let key: Key = (top.clone(), f.path.clone());
            let cur = self.look_at(&key, f.status == 'D', from, now);
            let credited = self.credits.get(&key).is_some_and(|c| !c.is_empty());
            if !credited && cur.is_some() && self.yours.get(&key) == cur.as_ref() {
                hidden.insert(f.path.clone());
            }
        }
        let place = &mut self.places[i];
        place.files = files;
        place.hidden = hidden;
        place.checked = now;
    }

    /// Credit a listed file to the agents whose Bash calls changed it, as far as they can be
    /// told: the call's interval holds the file's modification time (or, for a deleted file,
    /// the time between the last look and this one, if that is when it was first seen gone; one
    /// more try on the next pass if no agent was found). A file an edit call has open is left
    /// alone until the call is over. A modification time that isn't before this pass began
    /// isn't marked as looked at: the next pass settles it. Returns the modification time.
    fn look_at(&mut self, key: &Key, deleted: bool, from: u64, now: u64) -> Option<u64> {
        let cur = if deleted { None } else { git::mtime_ms(&key.0.join(&key.1)) };
        self.first_listed.entry(key.clone()).or_insert(cur);
        if self.edit_open(key) {
            return cur;
        }
        match cur {
            None => match self.gone.get(key).copied() {
                None => {
                    let agents = self.shell_agents(&key.0, None, from, now);
                    self.credit(key, &agents);
                    self.gone.insert(key.clone(), agents.is_empty().then_some(from));
                }
                Some(Some(again)) => {
                    let agents = self.shell_agents(&key.0, None, again, now);
                    self.credit(key, &agents);
                    self.gone.insert(key.clone(), None);
                }
                Some(None) => {}
            },
            Some(m) => {
                self.gone.remove(key);
                if self.looked.get(key) != Some(&m) {
                    if m < now {
                        self.looked.insert(key.clone(), m);
                    }
                    if self.saved.get(key) != Some(&m) {
                        let agents = self.shell_agents(&key.0, Some(m), from, now);
                        self.credit(key, &agents);
                    }
                }
            }
        }
        cur
    }

    /// The agents whose Bash calls could have changed a file of the place at `top`: those that
    /// were running at `at` (a call that hasn't ended runs on), or, none: at some time from
    /// `from` to `now`. Several: those whose folder is in that place, if any are.
    fn shell_agents(&self, top: &Path, at: Option<u64>, from: u64, now: u64) -> Vec<u64> {
        let hits: Vec<&Interval> = self
            .intervals
            .iter()
            .filter(|iv| match at {
                Some(m) => iv.start <= m && m <= iv.end.unwrap_or(u64::MAX),
                None => iv.start <= now && iv.end.unwrap_or(now) >= from,
            })
            .collect();
        let here: Vec<&Interval> = hits.iter().copied().filter(|iv| self.place_of(&iv.cwd) == Some(top)).collect();
        let mut agents = Vec::new();
        for iv in if here.is_empty() { &hits } else { &here } {
            if !agents.contains(&iv.agent) {
                agents.push(iv.agent);
            }
        }
        agents
    }

    /// The place a folder is in: the innermost (a worktree is inside its main repository).
    fn place_of(&self, dir: &Path) -> Option<&Path> {
        self.places.iter().map(|p| p.snap.top.as_path()).filter(|t| dir.starts_with(t)).max_by_key(|t| t.as_os_str().len())
    }

    /// What is shown now.
    pub fn view(&self) -> View {
        let mut view = View::default();
        for place in &self.places {
            let top = &place.snap.top;
            view.places.push(PlaceView { top: top.clone(), base: place.snap.base.clone(), since: place.snap.since.clone(), worktree: place.worktree, branch: place.branch.clone(), from_branch_point: place.branch_point });
            let mut by_agent: BTreeMap<u64, Vec<ChangedFile>> = BTreeMap::new();
            let mut other = Vec::new();
            for f in place.files.iter().filter(|f| !place.hidden.contains(&f.path)) {
                match self.credits.get(&(top.clone(), f.path.clone())).filter(|c| !c.is_empty()) {
                    Some(agents) => {
                        for a in agents {
                            by_agent.entry(*a).or_default().push(f.clone());
                        }
                    }
                    None => other.push(f.clone()),
                }
            }
            for (id, files) in by_agent {
                view.sections.push(SectionData { agent: Some(id), top: top.clone(), files });
            }
            if !other.is_empty() {
                view.sections.push(SectionData { agent: None, top: top.clone(), files: other });
            }
        }
        view
    }
}
