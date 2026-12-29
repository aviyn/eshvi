//! Source Control in the side bar: the repository of the explorer's folder, and what is done to it.

use std::path::{Path, PathBuf};
use std::time::Instant;

use ed_proto::Command;
use ui::bottom_panel::View;
use ui::decorations::Decorations;
use ui::focus::Focus;
use ui::git::{self, GitOpsWorker, GitStatusWorker, Op, OpDone, StatusResult};
use ui::scm_view::{self, ScmView};
use ui::side_bar::SideView;

use super::Window;

/// Git, and the panel that shows it.
pub struct SourceControl {
    pub view: ScmView,
    status: GitStatusWorker,
    pub ops: GitOpsWorker,
    /// The folder that was asked about last.
    folder: Option<PathBuf>,
    /// Read it again now.
    pub again: bool,
    /// A file was saved here.
    pub saved: bool,
    /// The panel showed in the last frame.
    shown: bool,
    /// The file that shows, its repository and that one's branch.
    head: Option<Head>,
}

struct Head {
    file: PathBuf,
    top: Option<PathBuf>,
    label: Option<String>,
    read: Instant,
}

impl SourceControl {
    pub fn new(wake: impl Fn() + Clone + Send + 'static) -> Self {
        Self {
            view: ScmView::new(13.0, false),
            status: GitStatusWorker::new(wake.clone()),
            ops: GitOpsWorker::new(wake),
            folder: None,
            again: false,
            saved: false,
            shown: false,
            head: None,
        }
    }

    /// Take what git said. Whether it said how things are.
    fn hear(&mut self, decos: &mut Decorations) -> bool {
        let mut heard = false;
        for StatusResult::Status(repo, details) in self.status.results.try_iter().collect::<Vec<_>>() {
            decos.set_git(repo.as_ref().map(git::Repo::decorations).unwrap_or_default());
            self.view.set_repo(repo);
            if let Some(details) = details {
                self.view.set_details(details);
            }
            heard = true;
        }
        heard
    }

    /// The branch that `file` is on.
    pub fn branch(&mut self, file: Option<&Path>) -> Option<String> {
        let Some(file) = file else { return self.view.repo().and_then(git::branch_label) };
        if !self.head.as_ref().is_some_and(|h| h.file == file && h.read.elapsed() < git::GIT_PERIOD) {
            let top = git::repo_top_of(file);
            let label = top.as_deref().and_then(git::head_label);
            self.head = Some(Head { file: file.to_owned(), top, label, read: Instant::now() });
        }
        let head = self.head.as_ref()?;
        git::branch_of(self.view.repo(), head.top.as_deref(), head.label.as_deref())
    }
}

impl Window {
    /// Hear of git, and ask it again: when files changed on disk, when the folder is another
    /// one, and every few seconds while the window has the keyboard.
    pub(super) fn follow_git(&mut self, ctx: &egui::Context, disk_changed: bool) {
        if self.scm.hear(&mut self.decos) {
            self.agents.changes.git_read();
        }
        self.follow_git_ops(ctx);
        let Some(folder) = self.explorer.active().map(Path::to_path_buf) else { return };
        let scm = &mut self.scm;
        // (The branches and the graph are read while they show.)
        let details = self.explorer.visible && self.side == SideView::Git;
        let other = scm.folder.as_ref() != Some(&folder);
        let now = std::mem::take(&mut scm.again) | (details && !scm.shown) | other;
        scm.shown = details;
        let due = scm.status.since_last().is_none_or(|t| t >= git::GIT_PERIOD);
        if now || disk_changed || (due && self.focused) {
            scm.status.refresh(&folder, now, details);
            scm.folder = Some(folder);
        }
        if self.focused {
            ctx.request_repaint_after(git::wait_for_git(self.scm.status.since_last()));
        }
    }

    /// What came of what git was told to do.
    fn follow_git_ops(&mut self, ctx: &egui::Context) {
        for done in self.scm.ops.poll() {
            match done {
                OpDone::Ran(op, result, ran) => {
                    self.bottom.panel.add_git_output(ctx, self.config.terminal.scrollback, &ran);
                    if let Some(diff) = &mut self.diff {
                        match result {
                            Ok(()) => diff.view.refresh(None),
                            Err(_) => diff.view.cancel_edit(),
                        }
                    }
                    match result {
                        Ok(()) => {
                            if matches!(op, Op::Commit { .. }) {
                                self.scm.view.committed();
                            }
                            // (A push that fails after a commit leaves that made.)
                            if let Some(next) = git::next(&op) {
                                self.run_git(next);
                            }
                        }
                        Err(why) => self.complain(&git::failure_message(&op, &why, true)),
                    }
                    self.scm.again = true;
                    // (The files can be others now, and what is staged of them.)
                    self.send(Command::CheckFiles);
                }
                OpDone::Undone(message) => self.scm.view.restore_message(message),
                OpDone::Files(commit, files) => self.scm.view.set_files(commit, files),
                OpDone::Stats(commit, stats) => self.scm.view.set_stats(commit, stats),
            }
        }
        self.scm.view.set_running(self.scm.ops.running.clone(), self.scm.ops.long().is_some());
    }

    pub(super) fn cancel_git(&mut self) {
        match self.scm.ops.running.is_empty() {
            true => self.editor.push_message("wmsg", "Git isn't doing anything"),
            false => self.scm.ops.cancel(),
        }
    }

    pub(super) fn run_git(&mut self, op: Op) {
        let folder = match op {
            Op::Init => self.explorer.active().map(Path::to_path_buf),
            _ => self.scm.view.top(),
        };
        let Some(folder) = folder else { return };
        if let Op::Discard { tracked, untracked } = &op {
            if self.would_lose(&folder, tracked.iter().chain(untracked)) {
                return;
            }
        }
        self.scm.ops.run(&folder, op);
    }

    /// Whether one of these files is open with changes that aren't saved, which is said then:
    /// putting it back on disk is not for now.
    pub(super) fn would_lose<'a>(&mut self, top: &Path, files: impl Iterator<Item = &'a String>) -> bool {
        // (Git's folder is the real one.)
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        let files: Vec<PathBuf> = files.map(|f| real(&top.join(f))).collect();
        let open = self.tabs.iter().filter(|t| t.modified).filter_map(|t| t.path.as_deref());
        let Some(lost) = open.map(real).find(|p| files.contains(p)) else { return false };
        let name = lost.file_name().unwrap_or_default().to_string_lossy();
        self.editor.push_message("wmsg", &format!("{name} has changes that aren't saved: save or undo them first"));
        true
    }

    /// Do what the diff view asked for in the repository at `top`.
    pub(super) fn run_git_in(&mut self, top: &Path, op: Op) {
        self.scm.ops.run(top, op);
    }

    pub(super) fn scm_action(&mut self, ctx: &egui::Context, action: scm_view::Action) {
        use scm_view::Action;
        match action {
            Action::Op(op) => self.run_git(op),
            Action::Diff(spec) => self.open_diff(ctx, spec.request()),
            Action::DiffAll(request) => self.open_diff(ctx, request),
            Action::CommitDiff(commit) => {
                if let Some(top) = self.scm.view.top() {
                    self.open_diff(ctx, scm_view::commit_request(&top, &commit));
                }
            }
            Action::Open(path) => {
                self.set_focus(Focus::Editor);
                self.open_file(path, None);
            }
            Action::Focus => self.set_focus(Focus::Side),
            Action::FocusEditor => self.set_focus(Focus::Editor),
            Action::Refresh => self.scm.again = true,
            Action::CommitFiles(commit) => {
                if let Some(top) = self.scm.view.top() {
                    self.scm.ops.files(&top, commit);
                }
            }
            Action::CommitStats(commit) => {
                if let Some(top) = self.scm.view.top() {
                    self.scm.ops.stats(&top, commit);
                }
            }
            Action::ChooseFolder(path) => self.explorer.choose(&path),
            Action::CopyText(text) => ctx.copy_text(text),
            Action::Reveal(path) => ui::platform::reveal_in_file_manager(&path),
            Action::CancelGit => self.cancel_git(),
            Action::ShowGitOutput => self.show_in_panel(ctx, View::Git),
            Action::SendToAgent(path) => self.send_to_agent(&[path], None)
        }
    }
}
