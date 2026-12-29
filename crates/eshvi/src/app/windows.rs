//! The window among the app's others: which folder is open where, what the others and macOS
//! want of it, and closing it or all of them.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ed_proto::{Command, Unsaved};
use host::join::Caller;
use host::last_windows::Place;
use host::open_windows::{beside, where_to_open, Task, Where, SIZE};
use host::Request as _;
use ui::file_dialog::Purpose;
use ui::focus::Focus;
use ui::quit_confirm::{self, Busy, Program};
use ui::terminal_view::TerminalView;

use super::dialogs::Question;
use super::{session, Window};
use crate::windows::Opening;

/// So many folders are in the menu.
const RECENT: usize = 10;

/// The folders for the menu.
#[derive(Default)]
pub struct Recent {
    /// Looked up when the window comes to the front: others are open then.
    front: bool,
    folders: Vec<PathBuf>,
}

/// How long a file may take to open.
const OPENS: Duration = Duration::from_secs(10);

/// A program in one of the window's terminals that waits until a file is closed.
pub struct Waiting {
    path: PathBuf,
    /// (Dropped, it is told.)
    _caller: Caller,
    since: Instant,
    /// Its tab was there.
    opened: bool,
    /// What had the keyboard.
    back: Focus,
}

impl Window {
    /// Open the files that a program in one of the terminals asks for, the first one to look at.
    fn open_for(&mut self, files: Vec<PathBuf>, caller: &Caller) {
        let back = self.focus;
        for path in files.into_iter().rev() {
            self.open_file(path.clone(), None);
            self.callers.push(Waiting { path, _caller: caller.clone(), since: Instant::now(), opened: false, back });
        }
    }

    /// Tell those whose files are closed, or never opened. The keyboard goes back to the terminal
    /// that the last one was asked for in.
    fn answer_callers(&mut self, ctx: &egui::Context) {
        if self.callers.is_empty() {
            return;
        }
        let tabs: Vec<PathBuf> = self.tabs.iter().filter_map(|t| t.path.clone()).collect();
        let mut back = None;
        self.callers.retain_mut(|w| {
            let there = tabs.iter().any(|t| *t == w.path || matches!((t.canonicalize(), w.path.canonicalize()), (Ok(a), Ok(b)) if a == b));
            w.opened |= there;
            let over = if w.opened { !there } else { w.since.elapsed() > OPENS };
            if over && w.opened {
                back = Some(w.back);
            }
            !over
        });
        if self.callers.iter().any(|w| !w.opened) {
            ctx.request_repaint_after(OPENS / 10);
        }
        if let Some(back @ Focus::Terminal(id)) = back.filter(|_| self.callers.is_empty() && self.focus == Focus::Editor) {
            if self.bottom.panel.shown && self.bottom.panel.shown_terminals().contains(&id) {
                self.set_focus(back);
            }
        }
    }

    /// Open a folder, as every way of asking for one does: the window that has it comes forward
    /// (this one shows it); else this window takes it, if it has none yet; else a new window.
    pub(super) fn open_folder(&mut self, ctx: &egui::Context, path: PathBuf) {
        let path = path.canonicalize().unwrap_or(path);
        if !path.is_dir() {
            return self.complain(&format!("Not a folder: {}", path.display()));
        }
        let request = Opening::default().at(Place { size: SIZE, pos: beside(ctx), fullscreen: false }).on_folder(path.clone());
        let here = self.explorer.has_folder(&path);
        let elsewhere = !here && self.seat.show_elsewhere(&request);
        match where_to_open(here, elsewhere, self.folder.is_some()) {
            Where::Here => self.show_own_folder(&path),
            Where::Elsewhere => {}
            Where::InPlace => {
                self.show_folder(ctx, path);
                self.explorer.visible = true;
            }
            Where::New => {
                if let Err(why) = self.seat.open(request) {
                    self.complain(&why);
                }
            }
        }
    }

    /// Show a folder that the window has in the explorer, and make it the active one.
    fn show_own_folder(&mut self, path: &std::path::Path) {
        self.explorer.choose(path);
        (self.explorer.visible, self.side) = (true, ui::side_bar::SideView::Explorer);
    }

    /// The folders that Open Recent offers, with what they are called there.
    pub(super) fn recent_folders(&mut self) -> Vec<(String, PathBuf)> {
        let front = self.seat.is_front();
        if front && !self.recent.front {
            self.recent.folders = session::recent(&self.folders).take(RECENT + 1).collect();
        }
        self.recent.front = front;
        let others = self.recent.folders.iter().filter(|f| self.folder.as_ref() != Some(f)).take(RECENT);
        others.map(|f| (self.folders.show(f), f.clone())).collect()
    }

    /// Keep up with the other windows, and with what macOS asks of the app.
    pub(super) fn follow_windows(&mut self, ctx: &egui::Context) {
        self.seat.follow(ctx);
        if !self.leaving {
            let mut busy = self.busy();
            // (What isn't asked about doesn't hold up macOS's quit either.)
            if !self.config.agent.confirm_quit {
                busy.agents.clear();
            }
            if !self.config.terminal.confirm_quit {
                busy.terminals.clear();
            }
            let unsaved = self.tabs.iter().any(|t| t.modified) || self.typing_in_diff();
            self.seat.report(self.folder.as_deref(), self.explorer.added().to_vec(), busy, unsaved);
        }
        for task in self.seat.take_tasks() {
            match task {
                Task::OpenFile(path) => self.open_file(path, None),
                Task::OpenFiles(files, caller) => self.open_for(files, &caller),
                Task::NewWindow => self.wanted = Some(Purpose::NewWindow),
                Task::ShowFolder(path) => self.show_own_folder(&path),
                Task::Saved(path) => drop(self.setting_saved(ctx, &path)),
                // (There are none with a name.)
                Task::LoadSession(_) => {}
            }
        }
        self.answer_callers(ctx);
        // (A question that is there already is answered first.)
        if self.seat.take_quit_wanted() && self.questions.is_empty() && self.dialog.is_none() {
            self.quit(ctx, true);
        }
        if self.seat.is_to_close(ctx, self.leaving) {
            self.questions.retain(|q| !matches!(q, Question::Quit { .. }));
            if self.typing_done() {
                self.end(ctx, Unsaved::Ask);
            } else {
                self.seat.stop_quit();
            }
        }
    }

    /// The window is to close: the engine says whether anything is unsaved first.
    pub(super) fn follow_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !self.leaving {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit(ctx, false);
        }
    }

    /// Close the window, or `all` of them, unless there is something to be asked first.
    pub(super) fn quit(&mut self, ctx: &egui::Context, all: bool) {
        if all && self.seat.is_quitting() {
            // (Again, while a window holds up the rest: that one is asked again.)
            return self.seat.quit_all();
        }
        if !self.typing_done() {
            return;
        }
        let busy = if all { self.seat.all_busy(self.busy()) } else { self.busy() };
        match quit_confirm::what_ends(&busy, self.config.agent.confirm_quit, self.config.terminal.confirm_quit) {
            Some(what) => self.ask(Question::Quit { ends: format!("{what}."), all }),
            None => self.close_windows(ctx, all),
        }
    }

    /// Close it, or `all`: each asks for itself what isn't saved.
    pub(super) fn close_windows(&mut self, ctx: &egui::Context, all: bool) {
        if all && !self.seat.alone() {
            self.seat.quit_all();
        } else {
            self.end(ctx, Unsaved::Ask);
        }
    }

    /// The engine says when it is through. (If it is gone, nobody would.)
    pub(super) fn end(&mut self, ctx: &egui::Context, unsaved: Unsaved) {
        if self.lost_engine {
            self.leave(ctx);
        } else if self.stuck_engine {
            self.ask(Question::Stuck);
        } else {
            self.send(Command::Quit(unsaved));
        }
    }

    /// What runs in the window, and would end with it.
    fn busy(&self) -> Busy {
        let runs = |view: &&TerminalView| view.terminal().is_running() && !view.terminal().at_shell_prompt();
        let views = self.bottom.panel.tabs.tabs.iter().filter_map(|t| self.bottom.panel.views.get(&t.id));
        let terminals = views.filter(runs).map(|v| Program { name: v.foreground_process().unwrap_or_default(), folder: None }).collect();
        Busy { agents: self.agents.panel.busy(), terminals, git: self.scm.ops.long().map(str::to_owned).into_iter().collect() }
    }
}
