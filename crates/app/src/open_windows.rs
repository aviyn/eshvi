//! What the windows of this Eshvi know of each other: which are open and on what folder, which
//! was in front last, windows asked for, and quitting them all. The host (`host.rs`) opens and
//! drops them; each window has a `Seat` here, given up when it is dropped.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::agent_status::AgentState;

/// A window's number: never used again.
pub type No = u64;

/// A new window's size, in points.
pub const SIZE: [f32; 2] = [1100.0, 720.0];

/// A window to open.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub folder: PathBuf,
    pub nvim: String,
    pub nvim_args: Vec<String>,
    pub font_size: Option<f32>,
    pub size: [f32; 2],
    pub pos: Option<[f32; 2]>,
}

impl Request {
    /// A window on a folder that was asked for by name. Neovim is told so
    /// (`g:eshvi_folder_given`): the home folder, given, isn't "started from the Dock", which
    /// restores the latest session of any folder.
    pub fn on_folder(self, folder: PathBuf) -> Self {
        Self { folder, nvim_args: vec!["--cmd".into(), "let g:eshvi_folder_given = 1".into()], ..self }
    }
}

/// What would end with a window: each agent (its tab's name and state) and the program each
/// terminal runs besides its shell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Busy {
    pub agents: Vec<(String, AgentState)>,
    pub terminals: Vec<Program>,
}

/// A program a terminal runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// Empty: not known.
    pub name: String,
    /// The folder of its window, if that is another one.
    pub folder: Option<String>,
}

struct Open {
    no: No,
    ctx: egui::Context,
    folder: PathBuf,
    busy: Busy,
    /// A buffer has unsaved changes.
    unsaved: bool,
}

/// Quitting: the windows still to close, one after another.
struct Quit {
    left: VecDeque<No>,
    /// Raised when the one whose turn it is is to be asked (again).
    asks: u32,
}

#[derive(Default)]
struct Windows {
    open: Vec<Open>,
    last: No,
    /// The window that has the keyboard, or had it last.
    front: Option<No>,
    wanted: Vec<Request>,
    /// How many more windows can be opened before a restart.
    spares: usize,
    quit: Option<Quit>,
    /// macOS asked to quit (the Dock, logging out): the front window is to ask about it.
    quit_wanted: bool,
}

impl Windows {
    fn get(&self, no: No) -> Option<&Open> {
        self.open.iter().find(|w| w.no == no)
    }

    fn wake(&self, no: Option<No>) {
        if let Some(w) = no.and_then(|no| self.get(no)) {
            w.ctx.request_repaint();
        }
    }

    fn turn(&self) -> Option<No> {
        self.quit.as_ref()?.left.front().copied()
    }

    fn close(&mut self, no: No) {
        self.open.retain(|w| w.no != no);
        if self.front == Some(no) {
            self.front = self.open.last().map(|w| w.no);
            self.wake(self.front);
        }
        if let Some(q) = &mut self.quit {
            let turn = q.left.front() == Some(&no);
            q.left.retain(|n| *n != no);
            if turn {
                q.asks += 1;
            }
            if q.left.is_empty() {
                self.quit = None;
            }
            self.wake(self.turn());
        }
    }
}

/// The record, shared by the windows and the host (all on the main thread).
#[derive(Clone, Default)]
pub struct Shared(Rc<RefCell<Windows>>);

impl Shared {
    pub fn add(&self, ctx: &egui::Context, folder: &Path) -> Seat {
        let mut w = self.0.borrow_mut();
        w.last += 1;
        let no = w.last;
        w.open.push(Open { no, ctx: ctx.clone(), folder: folder.to_path_buf(), busy: Busy::default(), unsaved: false });
        w.front = Some(no);
        Seat { no, shared: self.clone() }
    }

    /// A window is gone (its `Seat` says so too, unless a panic came in between).
    pub fn closed(&self, no: No) {
        self.0.borrow_mut().close(no);
    }

    pub fn is_open(&self, no: No) -> bool {
        self.0.borrow().get(no).is_some()
    }

    /// The windows asked for since the last call.
    pub fn take_wanted(&self) -> Vec<Request> {
        std::mem::take(&mut self.0.borrow_mut().wanted)
    }

    pub fn set_spares(&self, n: usize) {
        self.0.borrow_mut().spares = n;
    }

    /// Whether quitting now would lose something: what the windows ask about.
    pub fn would_lose(&self) -> bool {
        self.0.borrow().open.iter().any(|w| {
            w.unsaved || !w.busy.terminals.is_empty() || w.busy.agents.iter().any(|(_, s)| *s != AgentState::Idle)
        })
    }

    /// macOS wants to quit: the front window asks, as for ⌘Q.
    pub fn want_quit(&self) {
        let mut w = self.0.borrow_mut();
        w.quit_wanted = true;
        if let Some(front) = w.front.and_then(|no| w.get(no)) {
            front.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            front.ctx.request_repaint();
        }
    }
}

/// A window's place in the record.
pub struct Seat {
    no: No,
    shared: Shared,
}

impl Drop for Seat {
    fn drop(&mut self) {
        // (Not while a window reads the record: a panic there must not become a second one.)
        if let Ok(mut w) = self.shared.0.try_borrow_mut() {
            w.close(self.no);
        }
    }
}

impl Seat {
    pub fn no(&self) -> No {
        self.no
    }

    /// The window got the keyboard.
    pub fn focused(&self) {
        self.shared.0.borrow_mut().front = Some(self.no);
    }

    pub fn is_front(&self) -> bool {
        self.shared.0.borrow().front == Some(self.no)
    }

    pub fn alone(&self) -> bool {
        self.shared.0.borrow().open.len() <= 1
    }

    /// Tell the others of this window (each frame; `folder`: its main one, if it is known).
    pub fn report(&self, folder: Option<&Path>, busy: Busy, unsaved: bool) {
        let mut w = self.shared.0.borrow_mut();
        let Some(me) = w.open.iter_mut().find(|w| w.no == self.no) else { return };
        if let Some(folder) = folder.filter(|f| *f != me.folder) {
            me.folder = folder.to_path_buf();
        }
        (me.busy, me.unsaved) = (busy, unsaved);
    }

    /// Open a window, or bring forward the one that is on that folder already.
    pub fn open(&self, request: Request) -> Result<(), String> {
        let mut w = self.shared.0.borrow_mut();
        if let Some(there) = w.open.iter().find(|w| w.folder == request.folder) {
            there.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            there.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            there.ctx.request_repaint();
            return Ok(());
        }
        if w.spares <= w.wanted.len() {
            return Err("New Window: too many windows were opened since Eshvi started; quit and start it again".into());
        }
        w.wanted.push(request);
        Ok(())
    }

    /// What quitting would end in all windows: this one's `own`, and the others' with their
    /// folder's name.
    pub fn all_busy(&self, own: Busy) -> Busy {
        let mut all = own;
        for other in self.shared.0.borrow().open.iter().filter(|w| w.no != self.no) {
            let folder = other.folder.file_name().map_or_else(|| other.folder.to_string_lossy(), |n| n.to_string_lossy());
            all.agents.extend(other.busy.agents.iter().map(|(name, s)| (format!("{name} in {folder}"), *s)));
            all.terminals.extend(other.busy.terminals.iter().map(|p| Program { folder: Some(folder.to_string()), ..p.clone() }));
        }
        all
    }

    /// Close every window: first those with unsaved changes, which ask (Cancel there must not
    /// have cost any other window), and this one last of its kind, so that the Dock brings its
    /// session back. Asked again while that goes on: the one whose turn it is is asked again.
    pub fn quit_all(&self) {
        let mut w = self.shared.0.borrow_mut();
        match &mut w.quit {
            Some(q) => q.asks += 1,
            None => {
                let mut left: Vec<(bool, bool, No)> = w.open.iter().map(|w| (!w.unsaved, w.no == self.no, w.no)).collect();
                left.sort();
                w.quit = Some(Quit { left: left.into_iter().map(|(_, _, no)| no).collect(), asks: 1 });
            }
        }
        w.wake(w.turn());
    }

    pub fn is_quitting(&self) -> bool {
        self.shared.0.borrow().quit.is_some()
    }

    /// While all windows are being closed and it is this one's turn: a number that changes
    /// each time it is to ask Neovim.
    pub fn turn(&self) -> Option<u32> {
        let w = self.shared.0.borrow();
        (w.turn() == Some(self.no)).then(|| w.quit.as_ref().map_or(0, |q| q.asks))
    }

    /// The user kept this window: the rest stay too.
    pub fn stop_quit(&self) {
        self.shared.0.borrow_mut().quit = None;
    }

    /// Quit, asked for in a window that can't ask about the others: the one opened last asks.
    /// `false`: there is none.
    pub fn quit_elsewhere(&self) -> bool {
        let mut w = self.shared.0.borrow_mut();
        let Some(other) = w.open.iter().rev().find(|w| w.no != self.no).map(|w| w.no) else { return false };
        w.front = Some(other);
        drop(w);
        self.shared.want_quit();
        true
    }

    /// Whether this window is to ask about a quit that macOS wants.
    pub fn take_quit_wanted(&self) -> bool {
        let mut w = self.shared.0.borrow_mut();
        w.front == Some(self.no) && std::mem::take(&mut w.quit_wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(folder: &str) -> Request {
        Request { folder: folder.into(), nvim: "nvim".into(), nvim_args: vec![], font_size: None, size: [800.0, 600.0], pos: None }
    }

    fn three() -> (Shared, Seat, Seat, Seat) {
        let shared = Shared::default();
        shared.set_spares(2);
        let add = |folder: &str| shared.add(&egui::Context::default(), Path::new(folder));
        let (a, b, c) = (add("/a"), add("/b"), add("/c"));
        (shared, a, b, c)
    }

    #[test]
    fn a_folder_that_is_open_is_not_opened_again() {
        let (shared, a, b, _c) = three();
        a.open(request("/b")).unwrap();
        assert!(shared.take_wanted().is_empty(), "its window comes forward");
        a.open(request("/d")).unwrap();
        assert_eq!(shared.take_wanted(), [request("/d")]);
        // It went on to another folder, or closed: free again.
        b.report(Some(Path::new("/e")), Busy::default(), false);
        a.open(request("/b")).unwrap();
        assert_eq!(shared.take_wanted().len(), 1);
        drop(b);
        a.open(request("/e")).unwrap();
        a.open(request("/f")).unwrap();
        assert!(a.open(request("/g")).is_err(), "no more spares");
    }

    #[test]
    fn quitting_closes_the_others_one_by_one_and_the_asking_window_last() {
        let (shared, a, b, c) = three();
        b.quit_all();
        assert!(a.turn().is_some() && b.turn().is_none() && c.turn().is_none());
        let no = a.no();
        drop(a);
        assert!(!shared.is_open(no));
        assert!(c.turn().is_some() && b.turn().is_none());
        drop(c);
        assert!(b.turn().is_some());
        drop(b);
        assert!(shared.0.borrow().open.is_empty() && shared.0.borrow().quit.is_none());
    }

    #[test]
    fn windows_with_unsaved_changes_are_asked_first() {
        let (_shared, a, b, c) = three();
        b.report(None, Busy::default(), true);
        c.report(None, Busy::default(), true);
        c.quit_all();
        assert!(b.turn().is_some(), "before the clean one, and before the asking one");
        drop(b);
        assert!(c.turn().is_some());
        // Cancelled there: the clean window is still open, and stays.
        c.stop_quit();
        assert!(a.turn().is_none() && !a.alone());
    }

    #[test]
    fn a_window_that_stays_keeps_the_rest() {
        let (_shared, a, b, c) = three();
        c.quit_all();
        drop(a);
        assert!(b.turn().is_some());
        b.stop_quit();
        assert!(b.turn().is_none() && c.turn().is_none() && !c.is_quitting());
        // Closed later by itself: the other one isn't asked.
        drop(b);
        assert!(c.turn().is_none());
        // And quitting again starts over.
        c.quit_all();
        assert!(c.turn().is_some());
    }

    #[test]
    fn quitting_again_asks_the_window_whose_turn_it_is_again() {
        let (_shared, a, b, _c) = three();
        b.quit_all();
        let first = a.turn();
        b.quit_all();
        assert!(a.turn().is_some() && a.turn() != first && b.turn().is_none());
    }

    #[test]
    fn a_window_closed_out_of_turn_is_skipped() {
        let (_shared, a, b, c) = three();
        c.quit_all();
        let asks = a.turn();
        drop(b);
        assert_eq!(a.turn(), asks, "not asked twice");
        drop(a);
        assert!(c.turn().is_some());
    }

    #[test]
    fn the_front_window_is_the_last_focused_and_asks_for_macos() {
        let (shared, a, _b, c) = three();
        assert!(c.is_front(), "the newest");
        a.focused();
        shared.want_quit();
        assert!(!c.take_quit_wanted() && a.take_quit_wanted() && !a.take_quit_wanted());
        drop(a);
        assert!(c.is_front(), "another takes over");
    }

    #[test]
    fn a_window_that_cant_ask_hands_the_quit_to_another() {
        let (_shared, a, b, c) = three();
        assert!(c.quit_elsewhere());
        assert!(!c.take_quit_wanted() && !a.take_quit_wanted() && b.take_quit_wanted());
        drop((a, b));
        assert!(!c.quit_elsewhere(), "alone");
    }

    #[test]
    fn what_the_others_run_is_named_by_their_folder() {
        let (shared, a, b, _c) = three();
        assert!(!shared.would_lose());
        let run = |name: &str, state| Busy { agents: vec![(name.into(), state)], terminals: vec![] };
        b.report(None, run("Claude", AgentState::Idle), false);
        assert!(!shared.would_lose(), "an idle agent");
        b.report(None, Busy { terminals: vec![Program { name: "make".into(), folder: None }], ..run("Claude", AgentState::Running) }, false);
        assert!(shared.would_lose());
        let all = a.all_busy(run("Codex", AgentState::Running));
        let names: Vec<&str> = all.agents.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!((names, all.terminals), (vec!["Codex", "Claude in b"], vec![Program { name: "make".into(), folder: Some("b".into()) }]));
        b.report(None, Busy::default(), true);
        assert!(shared.would_lose(), "unsaved changes");
    }
}
