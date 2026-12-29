//! Eshvi's engine: the core on a thread of its own, with the files it edits. Commands go in and
//! events come out (`ed_proto`); neither side ever waits for the other.

mod changes;
mod clipboard;
mod colors;
mod completion;
mod disk;
mod engine;
mod files;
mod frame;
mod headings;
mod keymaps;
mod make;
mod memory;
mod recovery;
mod scripts;
mod snippets;
mod todo;
mod tokens;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ed_proto::{Command, Event, Layout};
use ed_syntax::Languages;

pub use clipboard::System;
pub use ed_core::{places, Cells, Clipboard, Options, Place, Private, Setting, Shows};
pub use ed_lsp::program;

/// What an engine starts with.
pub struct Start {
    /// The window's folder: paths that aren't absolute are from here.
    pub folder: PathBuf,
    /// Where copies of unsaved text go.
    pub recovery: PathBuf,
    /// A file of its own: which files were open last, and where the cursor was in each.
    pub files: PathBuf,
    /// Where each language server's log is.
    pub logs: PathBuf,
    /// The plugins that the app has: the files' names, and what is in them. One of the same name
    /// in `plugins` is used instead.
    pub shipped: &'static [(&'static str, &'static str)],
    /// Where plugins are, and macros: a file each.
    pub plugins: PathBuf,
    pub macros: PathBuf,
    /// Where the user's snippets are, in files as VS Code has them.
    pub snippets: PathBuf,
    pub clipboard: Box<dyn Clipboard>,
    pub layout: Box<dyn Layout>,
    /// Which languages there are. The GUI has the same ones.
    pub languages: Arc<Languages>,
    /// Called when there are events.
    pub wake: Box<dyn Fn() + Send>,
}

/// What wakes the engine.
enum In {
    Command(Command),
    /// The window has the events that take the keyboard from the text, of so many times.
    Heard(usize),
    /// There are colors that it stopped waiting for.
    Colors,
    /// A language server said something.
    Servers,
    /// It is known what is different from what git has.
    Changes,
    /// One that a plugin ran has ended.
    Program(scripts::Ended),
    /// `:make` has ended.
    Made(engine::Made),
    /// The build says something.
    Building,
    /// Nobody sends commands any more.
    Gone,
}

pub struct Engine {
    commands: Sender<In>,
    events: Receiver<Vec<Event>>,
    /// There won't be more of them.
    gone: Cell<bool>,
    thread: Option<JoinHandle<()>>,
    busy: Arc<Busy>,
}

/// How long the engine may take to end with its window, before that goes without it.
const PATIENCE: Duration = Duration::from_secs(3);

/// Since when the engine is at something. (It can hang: at a file on a network disk that is gone.)
struct Busy {
    start: Instant,
    /// In milliseconds from `start`; 0: it waits for something to do.
    since: AtomicU64,
}

impl Busy {
    fn begin(&self) {
        self.since.store(self.start.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
    }

    fn end(&self) {
        self.since.store(0, Ordering::Relaxed);
    }
}

impl Engine {
    pub fn start(start: Start) -> Engine {
        let (commands, inbox) = channel();
        let (outbox, events) = channel();
        // (Macros and plugins can run each other: the stack is for that.)
        let busy = Arc::new(Busy { start: Instant::now(), since: AtomicU64::new(0) });
        let thread = std::thread::Builder::new().name("engine".into()).stack_size(32 << 20).spawn({
            let (commands, busy) = (commands.clone(), busy.clone());
            move || engine::run(start, commands, inbox, outbox, &busy)
        });
        Engine { commands, events, gone: Cell::new(false), thread: Some(thread.expect("a thread")), busy }
    }

    pub fn send(&self, command: Command) {
        // (Nobody is there any more once it said `Exited`.)
        let _ = self.commands.send(In::Command(command));
    }

    /// What happened since the last time.
    pub fn events(&self) -> Vec<Event> {
        self.take(Vec::new())
    }

    /// `events`, and what else there is.
    fn take(&self, mut events: Vec<Event>) -> Vec<Event> {
        let taking = |events: &[Event]| usize::from(events.iter().any(Event::takes_keyboard));
        let mut times = taking(&events);
        loop {
            match self.events.try_recv() {
                Ok(more) => {
                    times += taking(&more);
                    events.extend(more);
                }
                Err(end) => {
                    self.gone.set(end == TryRecvError::Disconnected);
                    if times > 0 {
                        let _ = self.commands.send(In::Heard(times));
                    }
                    return events;
                }
            }
        }
    }

    /// It has ended, and all it said was heard: after `Exited`, or without that when something
    /// went wrong in Eshvi itself. Then there are copies of what wasn't saved.
    pub fn is_gone(&self) -> bool {
        self.gone.get()
    }

    /// How long it has been at the same thing.
    pub fn busy_for(&self) -> Duration {
        match self.busy.since.load(Ordering::Relaxed) {
            0 => Duration::ZERO,
            since => self.busy.start.elapsed().saturating_sub(Duration::from_millis(since)),
        }
    }

    /// `events`, but wait for something to happen.
    pub fn wait(&self, most: Duration) -> Vec<Event> {
        match self.events.recv_timeout(most) {
            Ok(events) => self.take(events),
            Err(end) => {
                self.gone.set(end == RecvTimeoutError::Disconnected);
                Vec::new()
            }
        }
    }
}

impl Drop for Engine {
    /// Without `Quit`, unsaved text is kept as after a crash.
    fn drop(&mut self) {
        let _ = self.commands.send(In::Gone);
        let until = Instant::now() + PATIENCE;
        // (One that hangs would hold up all windows. It makes its copies if it ever goes on.)
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        match self.thread.take() {
            Some(thread) if thread.is_finished() => drop(thread.join()),
            _ => log::error!("the engine hangs, and is left behind"),
        }
    }
}
