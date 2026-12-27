//! Eshvi's engine: the core on a thread of its own, with the files it edits. Commands go in and
//! events come out (`ed_proto`); neither side ever waits for the other.

mod clipboard;
mod disk;
mod engine;
mod frame;
mod keymaps;
mod recovery;

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::JoinHandle;

use ed_proto::{Command, Event, Layout};

pub use clipboard::System;
pub use ed_core::{places, Cells, Clipboard, Private};

/// What an engine starts with.
pub struct Start {
    /// The window's folder: paths that aren't absolute are from here.
    pub folder: PathBuf,
    /// Where copies of unsaved text go.
    pub recovery: PathBuf,
    pub clipboard: Box<dyn Clipboard>,
    pub layout: Box<dyn Layout>,
    /// Called when there are events.
    pub wake: Box<dyn Fn() + Send>,
}

pub struct Engine {
    commands: Option<Sender<Command>>,
    events: Receiver<Vec<Event>>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(start: Start) -> Engine {
        let (commands, inbox) = channel();
        let (outbox, events) = channel();
        let thread = std::thread::Builder::new().name("engine".into()).spawn(move || engine::run(start, inbox, outbox)).expect("a thread");
        Engine { commands: Some(commands), events, thread: Some(thread) }
    }

    pub fn send(&self, command: Command) {
        // (Nobody is there any more once it said `Exited`.)
        let _ = self.commands.as_ref().expect("there until it is dropped").send(command);
    }

    /// What happened since the last time.
    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().flatten().collect()
    }

    /// The same, but wait for something to happen.
    pub fn wait(&self, most: std::time::Duration) -> Vec<Event> {
        let mut events = self.events.recv_timeout(most).unwrap_or_default();
        events.extend(self.events());
        events
    }
}

impl Drop for Engine {
    /// Without `Quit`, unsaved text is kept as after a crash.
    fn drop(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
