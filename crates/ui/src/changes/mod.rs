//! What the agents changed, who changed it and where: the UI's side. The model lives on a
//! worker thread (`model`, run by `worker`): hooks say which agent changed which files (`agent_edits`), a
//! comparison on disk with git says what changed (`git`), and the worker answers with a whole
//! `View` each time, so the UI holds only what is shown: the agents' titles (kept after a tab
//! closes), what was looked at, the popup, and a Reject waiting for its second click.
//!
//! A section is one agent's files in one place (a repository or a linked worktree), or "Other
//! changes" there: what differs and nobody is credited with. A file two agents changed is in both.

mod git;
mod model;
mod trees;
#[cfg(test)]
mod tests;
mod worker;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub use git::ChangedFile;
pub use model::PlaceView;
use model::{AgentSpec, SectionData, View};
use worker::{ChangesWorker, Reply, Request};

use crate::diff_view;

/// What the Changes list needs to know of an agent: where it runs, where its hooks report, and
/// whether it is working (output arriving).
pub struct AgentInfo {
    pub id: u64,
    pub cwd: String,
    pub active: bool,
    /// What its tab says.
    pub title: String,
    /// Its status file (`ESHVI_AGENT_STATUS`); none without hooks.
    pub status: Option<PathBuf>,
}

/// One agent's files in one place, or the files nobody is credited with there.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// None: "Other changes".
    pub agent: Option<u64>,
    /// The agent's title (None: other changes).
    pub title: Option<String>,
    /// The place.
    pub top: PathBuf,
    /// When the place was first followed ("14:05").
    pub since: String,
    /// The place is a linked worktree.
    pub worktree: bool,
    /// The branch checked out, for a worktree.
    pub branch: Option<String>,
    /// The place starts at the branch point (the merge base), not at `since`.
    pub from_branch_point: bool,
    pub files: Vec<ChangedFile>,
}

/// Which of a place's changed files the diff view shows.
#[derive(Clone, Copy)]
pub enum Include<'a> {
    /// That file alone.
    File(&'a str),
    /// These files (one section's).
    Files(&'a [String]),
    /// All of the place's.
    All,
}

impl Include<'_> {
    fn takes(&self, path: &str) -> bool {
        match self {
            Include::File(p) => *p == path,
            Include::Files(ps) => ps.iter().any(|p| p == path),
            Include::All => true,
        }
    }
}

/// What the view says the files are compared with: a place that starts at its branch point
/// says so.
fn compared_text(from_branch_point: bool) -> &'static str {
    if from_branch_point {
        "where it branched off → now"
    } else {
        "before the agents → now"
    }
}

/// What the GUI must do after a poll.
pub enum Done {
    /// A file was put back: Neovim reads changed files again.
    Rejected,
    Failed(String),
    /// Worth saying, not an error (why changes aren't followed).
    Note(String),
}

/// The GUI's side: the model's view, the agents' titles, and the popup.
pub struct Changes {
    worker: ChangesWorker,
    view: View,
    /// The agents as the worker was last told, in tab order.
    sent: Vec<AgentSpec>,
    /// Titles by agent id, kept after a tab closes.
    titles: HashMap<u64, String>,
    /// Agents (by buffer) working at the last report.
    active: HashSet<u64>,
    /// The files as last looked at.
    seen: Vec<(PathBuf, ChangedFile)>,
    /// Changed since they were last looked at: a dot on the chip.
    pub unseen: bool,
    pub popup: bool,
    /// A file (place and path) whose "Reject" was clicked once: the next click discards.
    pub confirm_reject: Option<(PathBuf, String)>,
}

impl Changes {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        Self {
            worker: ChangesWorker::new(wake),
            view: View::default(),
            sent: Vec::new(),
            titles: HashMap::new(),
            active: HashSet::new(),
            seen: Vec::new(),
            unseen: false,
            popup: false,
            confirm_reject: None,
        }
    }

    /// The agents were looked at (each frame): a change in them (a new one, one gone) is told to
    /// the worker, and so is one that went quiet (a turn ended).
    pub fn on_agents(&mut self, agents: &[AgentInfo]) {
        let specs: Vec<AgentSpec> = agents.iter().map(|a| AgentSpec { id: a.id, cwd: PathBuf::from(&a.cwd), status: a.status.clone() }).collect();
        for a in agents {
            self.titles.insert(a.id, a.title.clone());
        }
        if specs != self.sent {
            self.worker.send(Request::Agents(specs.clone()));
            self.sent = specs;
        }
        let active: HashSet<u64> = agents.iter().filter(|t| t.active).map(|t| t.id).collect();
        for id in self.active.iter().filter(|b| !active.contains(b)) {
            self.worker.send(Request::TurnEnded(*id));
        }
        self.active = active;
    }

    /// Take the worker's answers.
    pub fn poll(&mut self) -> Vec<Done> {
        let mut done = Vec::new();
        for reply in self.worker.replies.try_iter().collect::<Vec<_>>() {
            match reply {
                Reply::Note(note) => done.push(Done::Note(note)),
                Reply::View(view) => {
                    self.view = view;
                    self.look();
                }
                Reply::Rejected { path, result: Ok(kept) } => {
                    done.push(Done::Rejected);
                    if let Some(id) = kept {
                        done.push(Done::Note(kept_note(&path, &id)));
                    }
                }
                Reply::Rejected { path, result: Err(e) } => done.push(Done::Failed(format!("Couldn't put {path} back: {e}"))),
            }
        }
        done
    }

    /// The files in view now are what was looked at (the popup is open), or new ones are unseen.
    fn look(&mut self) {
        let now = self.all_files();
        if self.popup {
            self.seen = now;
        } else if !now.is_empty() && now != self.seen {
            self.unseen = true;
        }
    }

    /// Every file shown, once, as (place, file), sorted.
    fn all_files(&self) -> Vec<(PathBuf, ChangedFile)> {
        let mut files: Vec<(PathBuf, ChangedFile)> = Vec::new();
        for s in &self.view.sections {
            for f in &s.files {
                if !files.iter().any(|(t, g)| *t == s.top && g.path == f.path) {
                    files.push((s.top.clone(), f.clone()));
                }
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
        files
    }

    /// Whether anything is followed (an agent started in a git repository).
    pub fn following(&self) -> bool {
        !self.view.places.is_empty()
    }

    /// Whether there is no file to show.
    pub fn is_empty(&self) -> bool {
        self.view.sections.is_empty()
    }

    /// When the first place was first followed.
    pub fn since(&self) -> Option<&str> {
        self.view.places.first().map(|p| p.since.as_str())
    }

    /// The place at `top`: what the diff view compares against.
    pub fn place(&self, top: &Path) -> Option<&PlaceView> {
        self.view.places.iter().find(|p| p.top == top)
    }

    /// The sections in display order: the agent shown (`current`) first, then the other agents
    /// in tab order, the closed ones, and "Other changes" last.
    pub fn sections(&self, current: Option<u64>) -> Vec<Section> {
        let rank = |s: &SectionData| -> (u8, usize) {
            match s.agent {
                None => (3, 0),
                Some(a) if Some(a) == current => (0, 0),
                Some(a) => match self.sent.iter().position(|t| t.id == a) {
                    Some(i) => (1, i),
                    None => (2, a as usize),
                },
            }
        };
        let mut order: Vec<(usize, &SectionData)> = self.view.sections.iter().enumerate().collect();
        // (Stable: an agent's places and the places of "Other changes" stay in the model's order.)
        order.sort_by_key(|(_, s)| rank(s));
        order
            .into_iter()
            .filter_map(|(_, s)| {
                let place = self.place(&s.top)?;
                Some(Section {
                    agent: s.agent,
                    title: s.agent.map(|a| self.titles.get(&a).cloned().unwrap_or_else(|| "Agent".into())),
                    top: s.top.clone(),
                    since: place.since.clone(),
                    worktree: place.worktree,
                    branch: place.branch.clone(),
                    from_branch_point: place.from_branch_point,
                    files: s.files.clone(),
                })
            })
            .collect()
    }

    /// The changes in the place at `top` as the diff view's files: each against the place's
    /// snapshot, as it is now. `include`: which of them, each once.
    pub fn request(&self, top: &Path, include: Include) -> Option<diff_view::Request> {
        use diff_view::{FileSpec, Files, Mode, Side, Status};
        let place = self.place(top)?;
        let mut seen = HashSet::new();
        let files: Vec<FileSpec> = self
            .sections(None)
            .iter()
            .filter(|s| s.top == top)
            .flat_map(|s| s.files.iter())
            .filter(|f| include.takes(&f.path) && seen.insert(f.path.clone()))
            .map(|f| FileSpec {
                path: f.path.clone(),
                old_path: None,
                status: match f.status {
                    'A' => Status::Added,
                    'D' => Status::Deleted,
                    _ => Status::Modified,
                },
                left: Side::Ref(place.base.clone()),
                right: Side::Disk,
            })
            .collect();
        (!files.is_empty()).then(|| diff_view::Request {
            top: place.top.clone(),
            compared: compared_text(place.from_branch_point).into(),
            focus: None,
            files: Files::List(files),
            mode: Mode::Agents,
        })
    }

    /// Lines added and removed in all the files, each file (in its place) once.
    pub fn totals(&self) -> (usize, usize) {
        self.all_files().iter().fold((0, 0), |(a, r), (_, f)| (a + f.added, r + f.removed))
    }

    /// Ask for the files again (the disk changed).
    pub fn refresh(&self) {
        self.worker.send(Request::DiskChanged);
    }

    /// Git's status was read: a commit, a merge or a removed worktree may change the list.
    pub fn git_read(&self) {
        if self.following() {
            self.worker.send(Request::GitRead);
        }
    }

    /// An agent's hooks wrote something.
    pub fn hooks_wrote(&self) {
        self.worker.send(Request::HooksWrote);
    }

    /// A file was saved in Eshvi-n's Neovim (absolute path).
    pub fn saved(&self, path: &Path) {
        self.worker.send(Request::Saved(path.to_path_buf()));
    }

    pub fn open(&mut self) {
        self.popup = true;
        self.unseen = false;
        self.confirm_reject = None;
        self.seen = self.all_files();
        self.refresh();
    }

    /// "Accept all": every file shown is kept; the changes stay on disk, count from here.
    pub fn accept_all(&mut self) {
        let mut tops: Vec<PathBuf> = self.view.sections.iter().map(|s| s.top.clone()).collect();
        tops.sort();
        tops.dedup();
        for top in tops {
            let paths: Vec<String> = self.all_files().into_iter().filter(|(t, _)| *t == top).map(|(_, f)| f.path).collect();
            self.accept(&top, &paths);
        }
        self.popup = false;
    }

    /// Keep these files' changes (of the place at `top`): they drop off the list until changed
    /// again.
    pub fn accept(&mut self, top: &Path, paths: &[String]) {
        if paths.is_empty() {
            return;
        }
        self.worker.send(Request::Accept { top: top.to_path_buf(), paths: paths.to_vec() });
        // (Off the list at once; the worker's next view confirms.)
        for s in &mut self.view.sections {
            if s.top == top {
                s.files.retain(|f| !paths.contains(&f.path));
            }
        }
        self.view.sections.retain(|s| !s.files.is_empty());
        self.confirm_reject = None;
    }

    /// A file was saved from its diff view (`do` on the unwanted hunks, then `:w`): what is on
    /// disk is accepted, as the popup's "Accept" does. `path`: as Neovim names it. False: not a
    /// listed file.
    pub fn accept_saved(&mut self, path: &Path) -> bool {
        let Some((top, rel)) = self.listed(path) else { return false };
        self.accept(&top, &[rel]);
        true
    }

    /// The place and path of a listed file.
    fn listed(&self, path: &Path) -> Option<(PathBuf, String)> {
        let full = path.canonicalize().ok()?;
        self.view
            .sections
            .iter()
            .filter_map(|s| {
                let top = s.top.canonicalize().unwrap_or_else(|_| s.top.clone());
                let rel = full.strip_prefix(&top).ok()?.to_string_lossy().replace('\\', "/");
                s.files.iter().any(|f| f.path == rel).then(|| (s.top.clone(), rel))
            })
            .max_by_key(|(top, _)| top.as_os_str().len())
    }

    /// Undo a file's changes (after a confirming second click).
    pub fn reject(&mut self, top: &Path, path: &str) {
        self.worker.send(Request::Reject { top: top.to_path_buf(), path: path.to_owned() });
        self.confirm_reject = None;
    }

    /// A file was saved from its diff view: if the agents created it (since
    /// the snapshot) and it's now empty, every line of it was undone, so it
    /// goes, as it was before them. Returns its path in the repository when
    /// removed. (Not for any save: an empty file the user made stays.)
    pub fn remove_if_emptied(&self, path: &Path) -> Option<String> {
        let (top, rel) = self.listed(path)?;
        let full = path.canonicalize().ok()?;
        let added = self.view.sections.iter().any(|s| s.top == top && s.files.iter().any(|f| f.path == rel && f.status == 'A'));
        let empty = std::fs::metadata(&full).is_ok_and(|m| m.is_file() && m.len() == 0);
        (added && empty && std::fs::remove_file(&full).is_ok()).then_some(rel)
    }
}

/// What is said when a rejected file held contents that were in no snap
/// point: where they are now, and how to get them.
fn kept_note(path: &str, id: &str) -> String {
    let short = &id[..id.len().min(12)];
    log::info!("changes: {path} as it was before Reject is git object {id}");
    format!("{path} had changed since the agents' last turn. What Reject replaced is kept: git cat-file -p {short}")
}

#[cfg(test)]
impl Changes {
    /// A model showing exactly `sections` (a worker that is told nothing), for tests of what is drawn.
    pub fn with_sections(sections: Vec<Section>) -> Self {
        let mut changes = Self::new(|| {});
        for s in &sections {
            if let Some(a) = s.agent {
                changes.titles.insert(a, s.title.clone().unwrap_or_default());
            }
            if !changes.view.places.iter().any(|p| p.top == s.top) {
                changes.view.places.push(PlaceView {
                    top: s.top.clone(),
                    base: String::new(),
                    since: s.since.clone(),
                    worktree: s.worktree,
                    branch: s.branch.clone(),
                    from_branch_point: s.from_branch_point,
                });
            }
            changes.view.sections.push(SectionData { agent: s.agent, top: s.top.clone(), files: s.files.clone() });
        }
        changes
    }
}
