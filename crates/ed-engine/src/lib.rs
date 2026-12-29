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
mod memory;
mod recovery;
mod scripts;
mod snippets;
mod tokens;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;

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
    /// There are colors that it stopped waiting for.
    Colors,
    /// A language server said something.
    Servers,
    /// It is known what is different from what git has.
    Changes,
    /// Nobody sends commands any more.
    Gone,
}

pub struct Engine {
    commands: Sender<In>,
    events: Receiver<Vec<Event>>,
    /// There won't be more of them.
    gone: Cell<bool>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(start: Start) -> Engine {
        let (commands, inbox) = channel();
        let (outbox, events) = channel();
        // (Macros and plugins can run each other: the stack is for that.)
        let thread = std::thread::Builder::new().name("engine".into()).stack_size(32 << 20).spawn({
            let commands = commands.clone();
            move || engine::run(start, commands, inbox, outbox)
        });
        Engine { commands, events, gone: Cell::new(false), thread: Some(thread.expect("a thread")) }
    }

    pub fn send(&self, command: Command) {
        // (Nobody is there any more once it said `Exited`.)
        let _ = self.commands.send(In::Command(command));
    }

    /// What happened since the last time.
    pub fn events(&self) -> Vec<Event> {
        let mut events = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(more) => events.extend(more),
                Err(end) => {
                    self.gone.set(end == TryRecvError::Disconnected);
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

    /// The same, but wait for something to happen.
    pub fn wait(&self, most: std::time::Duration) -> Vec<Event> {
        match self.events.recv_timeout(most) {
            Ok(mut events) => {
                events.extend(self.events());
                events
            }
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
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
