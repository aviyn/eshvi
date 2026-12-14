//! What the windows of this Eshvi know of each other: which are open and on what folder, which
//! was in front last, windows asked for, and quitting them all. The host (`host.rs`) opens and
//! drops them; each window has a `Seat` here, given up when it is dropped.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use crate::agent_status::AgentState;
use crate::last_windows::{Place, Window};

/// A window's number: never used again.
pub type No = u64;

/// A new window's size, in points.
pub const SIZE: [f32; 2] = [1100.0, 720.0];

/// A window to open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub folder: PathBuf,
    pub nvim: String,
    pub nvim_args: Vec<String>,
    /// Neovim was given files or options: the window is for those, and not *the* window of its
    /// folder (it has no session either).
    pub with_args: bool,
    pub font_size: Option<f32>,
    pub size: [f32; 2],
    pub pos: Option<[f32; 2]>,
    pub fullscreen: bool,
    /// The environment of what runs in it, when it came from another `eshvi` (`join.rs`);
    /// `None`: this process's.
    pub env: Option<Vec<(String, String)>>,
}

/// Where a window is, as the others see it.
pub enum On<'a> {
    Folder(&'a Path),
    /// On some files; the folder is where Neovim runs.
    Files(&'a Path),
    /// No Neovim (it only says something).
    Nothing,
}

/// Something for a window to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Task {
    OpenFile(PathBuf),
    /// Ask for a folder, as New Window does.
    NewWindow,
}

impl Request {
    /// A variable of the environment of what runs in the window.
    pub fn var(&self, name: &str) -> Option<String> {
        match &self.env {
            Some(env) => env.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()),
            None => std::env::var(name).ok(),
        }
    }

    pub fn place(&self) -> Place {
        Place { size: self.size, pos: self.pos, fullscreen: self.fullscreen }
    }

    pub fn at(self, Place { size, pos, fullscreen }: Place) -> Self {
        Self { size, pos, fullscreen, ..self }
    }

    /// A window on a folder that was asked for by name. Neovim is told so
    /// (`g:eshvi_folder_given`): the home folder, given, isn't "started from the Dock", which
    /// restores the latest session of any folder.
    pub fn on_folder(self, folder: PathBuf) -> Self {
        // (One name for a folder, whatever link led there: an open one is found by it.)
        let folder = folder.canonicalize().unwrap_or(folder);
        Self { folder, nvim_args: vec!["--cmd".into(), "let g:eshvi_folder_given = 1".into()], with_args: false, ..self }
    }

    /// A window for `files`.
    pub fn on_files(self, files: &[PathBuf]) -> Self {
        let folder = files.first().and_then(|f| f.parent()).map_or(self.folder, Path::to_path_buf);
        let nvim_args = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
        Self { folder, nvim_args, with_args: true, ..self }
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
    /// It is the window of that folder.
    of_folder: bool,
    has_neovim: bool,
    place: Option<Place>,
    /// Higher: had the keyboard later.
    used: u64,
    tasks: Vec<Task>,
    busy: Busy,
    /// A buffer has unsaved changes.
    unsaved: bool,
}

/// Quitting: the windows still to close, one after another.
struct Quit {
    left: VecDeque<No>,
    /// The windows there were.
    layout: Vec<Window>,
    /// Raised when the one whose turn it is is to be asked (again).
    asks: u32,
}

#[derive(Default)]
struct Windows {
    open: Vec<Open>,
    last: No,
    uses: u64,
    /// The window that has the keyboard, or had it last.
    front: Option<No>,
    wanted: Vec<Request>,
    /// How many more windows can be opened before a restart.
    spares: usize,
    quit: Option<Quit>,
    /// Windows to go to full screen, one after another: macOS refuses a second one meanwhile.
    fill: VecDeque<No>,
    /// The one to be in front after that.
    fill_front: Option<No>,
    /// macOS asked to quit (the Dock, logging out): the front window is to ask about it.
    quit_wanted: bool,
}

impl Open {
    /// Bring it forward.
    fn show(&self) {
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.ctx.request_repaint();
    }
}

impl Windows {
    /// The window of the folder that is asked for, if it is open.
    fn of_folder(&self, request: &Request) -> Option<&Open> {
        self.open.iter().find(|w| !request.with_args && w.of_folder && w.folder == request.folder)
    }

    /// The window that had the keyboard last and has a Neovim.
    fn front_neovim(&self) -> Option<No> {
        let front = self.front.and_then(|no| self.get(no)).filter(|w| w.has_neovim);
        front.or_else(|| self.open.iter().rev().find(|w| w.has_neovim)).map(|w| w.no)
    }

    fn get(&self, no: No) -> Option<&Open> {
        self.open.iter().find(|w| w.no == no)
    }

    fn wake(&self, no: Option<No>) {
        if let Some(w) = no.and_then(|no| self.get(no)) {
            w.ctx.request_repaint();
        }
    }

    fn focused(&mut self, no: No) {
        self.front = Some(no);
        self.uses += 1;
        if let Some(open) = self.open.iter_mut().find(|w| w.no == no) {
            open.used = self.uses;
        }
    }

    /// The windows that a start from the Dock opens again, from the back to the front: as they
    /// were before quitting, while they close.
    fn layout(&self) -> Vec<Window> {
        if let Some(quit) = &self.quit {
            return quit.layout.clone();
        }
        let mut open: Vec<&Open> = self.open.iter().filter(|w| w.of_folder && crate::last_windows::has_session(&w.folder)).collect();
        open.sort_by_key(|w| w.used);
        open.into_iter().filter_map(|w| Some(Window { folder: w.folder.clone(), place: w.place? })).collect()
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
        if self.fill.contains(&no) {
            self.filled(no);
        }
    }

    /// Window `no` is done with going to full screen: the next one's turn.
    fn filled(&mut self, no: No) {
        self.fill.retain(|n| *n != no);
        if !self.fill.is_empty() {
            return self.wake(self.fill.front().copied());
        }
        if let Some(front) = self.fill_front.take().filter(|no| self.get(*no).is_some()) {
            self.focused(front);
            self.get(front).inspect(|w| w.show());
        }
    }
}

/// The record, shared by the windows and the host (all on the main thread).
#[derive(Clone, Default)]
pub struct Shared(Rc<RefCell<Windows>>);

impl Shared {
    pub fn add(&self, ctx: &egui::Context, on: On) -> Seat {
        let (folder, of_folder, has_neovim) = match on {
            On::Folder(f) => (f, true, true),
            On::Files(f) => (f, false, true),
            On::Nothing => (Path::new(""), false, false),
        };
        let mut w = self.0.borrow_mut();
        w.last += 1;
        let no = w.last;
        w.open.push(Open {
            no,
            ctx: ctx.clone(),
            folder: folder.to_path_buf(),
            of_folder,
            has_neovim,
            place: None,
            used: 0,
            tasks: Vec::new(),
            busy: Busy::default(),
            unsaved: false,
        });
        w.focused(no);
        Seat { no, shared: self.clone() }
    }

    /// A window is gone (its `Seat` says so too, unless a panic came in between).
    pub fn closed(&self, no: No) {
        self.0.borrow_mut().close(no);
    }

    pub fn is_open(&self, no: No) -> bool {
        self.0.borrow().get(no).is_some()
    }

    /// The windows to open again at the next start.
    pub fn layout(&self) -> Vec<Window> {
        self.0.borrow().layout()
    }

    /// The windows asked for since the last call.
    pub fn take_wanted(&self) -> Vec<Request> {
        std::mem::take(&mut self.0.borrow_mut().wanted)
    }

    pub fn set_spares(&self, n: usize) {
        self.0.borrow_mut().spares = n;
    }

    /// Bring forward the window of the folder that is asked for; `false`: it isn't open.
    pub fn show_folder(&self, request: &Request) -> bool {
        let w = self.0.borrow();
        let there = w.of_folder(request);
        there.inspect(|w| w.show()).is_some()
    }

    /// Bring the front window forward.
    pub fn show_front(&self) {
        let w = self.0.borrow();
        if let Some(front) = w.front.and_then(|no| w.get(no)) {
            front.show();
        }
    }

    /// The windows of the last time are open: bring the last one forward, also once those that go
    /// to full screen have (each comes forward by that).
    pub fn all_opened(&self) {
        self.show_front();
        let mut w = self.0.borrow_mut();
        w.fill_front = w.front.filter(|_| !w.fill.is_empty());
    }

    /// Have a window do something, and bring it forward: a file goes to the window whose folder
    /// it is in (the innermost), anything else to the front one. `false`: there is none.
    pub fn give(&self, task: Task) -> bool {
        let mut w = self.0.borrow_mut();
        let home = match &task {
            Task::OpenFile(file) => {
                let around = w.open.iter().filter(|w| w.of_folder && file.starts_with(&w.folder));
                around.max_by_key(|w| w.folder.components().count()).map(|w| w.no)
            }
            Task::NewWindow => None,
        };
        let Some(no) = home.or_else(|| w.front_neovim()) else { return false };
        let Some(open) = w.open.iter_mut().find(|w| w.no == no) else { return false };
        open.tasks.push(task);
        open.show();
        true
    }

    /// Where to put a window that isn't asked for in another: offset from the front one, so it
    /// doesn't land exactly on top.
    pub fn beside_front(&self) -> Option<[f32; 2]> {
        let ctx = {
            let w = self.0.borrow();
            w.front.and_then(|no| w.get(no))?.ctx.clone()
        };
        beside(&ctx)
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

/// A place for another window beside `ctx`'s.
pub fn beside(ctx: &egui::Context) -> Option<[f32; 2]> {
    ctx.input(|i| i.viewport().outer_rect).map(|r| [r.min.x + 40.0, r.min.y + 40.0])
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
        self.shared.0.borrow_mut().focused(self.no);
    }

    /// The window is to go to full screen, when it is its turn.
    pub fn fill(&self) {
        self.shared.0.borrow_mut().fill.push_back(self.no);
    }

    pub fn is_filling(&self) -> bool {
        self.shared.0.borrow().fill.contains(&self.no)
    }

    pub fn fill_turn(&self) -> bool {
        self.shared.0.borrow().fill.front() == Some(&self.no)
    }

    pub fn filled(&self) {
        self.shared.0.borrow_mut().filled(self.no);
    }

    /// The window is there on the screen.
    pub fn placed(&self, place: Place) {
        let mut w = self.shared.0.borrow_mut();
        if let Some(me) = w.open.iter_mut().find(|w| w.no == self.no) {
            me.place = Some(match me.place {
                // (What it goes back to is what it was.)
                Some(before) if place.fullscreen => Place { fullscreen: true, ..before },
                _ => place,
            });
        }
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
        if self.shared.show_folder(&request) {
            return Ok(());
        }
        let mut w = self.shared.0.borrow_mut();
        if w.spares <= w.wanted.len() {
            return Err("New Window: too many windows were opened since Eshvi started; quit and start it again".into());
        }
        w.wanted.push(request);
        Ok(())
    }

    /// What this window was given to do since the last call.
    pub fn take_tasks(&self) -> Vec<Task> {
        let mut w = self.shared.0.borrow_mut();
        w.open.iter_mut().find(|w| w.no == self.no).map(|w| std::mem::take(&mut w.tasks)).unwrap_or_default()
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
                let layout = w.layout();
                w.quit = Some(Quit { layout, left: left.into_iter().map(|(_, _, no)| no).collect(), asks: 1 });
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
        w.focused(other);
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
        Request { folder: folder.into(), nvim: "nvim".into(), nvim_args: vec![], with_args: false, font_size: None, size: [800.0, 600.0], pos: None, fullscreen: false, env: None }
    }

    fn three() -> (Shared, Seat, Seat, Seat) {
        let shared = Shared::default();
        shared.set_spares(2);
        let add = |folder: &str| shared.add(&egui::Context::default(), On::Folder(Path::new(folder)));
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
    fn a_window_on_files_is_not_its_folders() {
        let shared = Shared::default();
        let _files = shared.add(&egui::Context::default(), On::Files(Path::new("/a")));
        assert!(!shared.show_folder(&request("/a")));
        let _folder = shared.add(&egui::Context::default(), On::Folder(Path::new("/a")));
        assert!(shared.show_folder(&request("/a")));
        let files = request("/a").on_files(&["/a/b c.txt".into(), "/a/d".into()]);
        assert_eq!((files.folder.as_path(), &files.nvim_args[..]), (Path::new("/a"), &["/a/b c.txt".to_owned(), "/a/d".to_owned()][..]));
        assert!(!shared.show_folder(&files), "files get a window of their own");
    }

    #[test]
    fn a_file_goes_to_the_window_of_its_folder_else_the_front_one() {
        let (shared, a, b, c) = three();
        let inner = shared.add(&egui::Context::default(), On::Folder(Path::new("/a/src")));
        let trouble = shared.add(&egui::Context::default(), On::Nothing);
        let file = |f: &str| Task::OpenFile(f.into());
        for f in ["/a/x", "/a/src/y", "/ab/z"] {
            assert!(shared.give(file(f)));
        }
        b.focused();
        assert!(shared.give(file("/other")) && shared.give(Task::NewWindow));
        assert_eq!(a.take_tasks(), [file("/a/x")]);
        assert_eq!(inner.take_tasks(), [file("/a/src/y"), file("/ab/z")], "its own, and as the last with a Neovim");
        assert_eq!(b.take_tasks(), [file("/other"), Task::NewWindow]);
        assert!(b.take_tasks().is_empty() && c.take_tasks().is_empty() && trouble.take_tasks().is_empty());
        drop((a, b, c, inner));
        assert!(!shared.give(Task::NewWindow), "no window with a Neovim");
    }

    #[test]
    fn a_window_has_the_environment_it_came_with() {
        let own = Request { env: Some(vec![("A".into(), "1".into())]), ..request("/a") };
        assert_eq!((own.var("A").as_deref(), own.var("PATH")), (Some("1"), None));
        assert_eq!(request("/a").var("PATH"), std::env::var("PATH").ok());
        assert_eq!(own.clone().on_folder("/b".into()).env, own.env, "a window opened from it too");
    }

    #[test]
    fn the_windows_to_come_back_are_those_before_quitting_with_the_front_one_last() {
        let (shared, a, b, c) = three();
        let place = Place { size: [800.0, 600.0], pos: Some([10.0, 20.0]), fullscreen: false };
        for seat in [&a, &b, &c] {
            seat.placed(place);
        }
        let files = shared.add(&egui::Context::default(), On::Files(Path::new("/f")));
        let home = shared.add(&egui::Context::default(), On::Folder(Path::new("/")));
        files.placed(place);
        home.placed(place);
        a.focused();
        let folders = || shared.layout().iter().map(|w| w.folder.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(folders(), ["/b", "/c", "/a"], "not the one on files, nor the root's");
        // Full screen: with the size it goes back to.
        b.placed(Place { size: [1440.0, 900.0], pos: Some([0.0, 0.0]), fullscreen: true });
        assert_eq!(shared.layout()[0].place, Place { fullscreen: true, ..place });
        b.placed(place);
        // Closed by itself: gone.
        drop(c);
        assert_eq!(folders(), ["/b", "/a"]);
        // Quitting: all stay in the list, until it is stopped.
        a.quit_all();
        drop(b);
        assert_eq!(folders(), ["/b", "/a"]);
        a.stop_quit();
        assert_eq!(folders(), ["/a"]);
        drop((files, home));
        a.quit_all();
        drop(a);
        assert!(folders().is_empty(), "over: there is nothing to say");
    }

    #[test]
    fn windows_go_to_full_screen_one_by_one_and_the_front_one_is_in_front_after() {
        let (shared, a, b, c) = three();
        a.fill();
        b.fill();
        shared.all_opened();
        assert!(a.fill_turn() && !b.fill_turn() && b.is_filling() && !c.is_filling());
        // It comes forward with that.
        a.focused();
        a.filled();
        assert!(b.fill_turn() && !a.is_filling());
        b.focused();
        // (Closed meanwhile: not waited for.)
        drop(b);
        assert!(c.is_front());
        a.focused();
        a.fill();
        a.filled();
        assert!(a.is_front(), "later, by itself, it moves no other");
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
