//! The server for an editor without an async runtime: it runs on a thread of its own, and what
//! Claude Code asks comes through a channel, to be answered in the editor's own time.

use std::path::PathBuf;
use std::sync::{mpsc, Arc};

use serde_json::Value as Json;
use tokio::sync::oneshot;

use crate::{Answer, Editor, Ide};

/// One question (see [`Editor::ask`]).
pub struct Ask {
    pub what: &'static str,
    pub args: Json,
    answer: oneshot::Sender<Result<Json, String>>,
}

impl Ask {
    pub fn answer(self, with: Result<Json, String>) {
        let _ = self.answer.send(with);
    }

    /// Whether somebody still waits for the answer.
    pub fn is_waited_for(&self) -> bool {
        !self.answer.is_closed()
    }
}

/// The server and what it asks. Dropped, it stops and its lock file goes.
pub struct Local {
    pub ide: Ide,
    pub asks: mpsc::Receiver<Ask>,
    _stop: oneshot::Sender<()>,
}

impl Drop for Local {
    fn drop(&mut self) {
        self.ide.shutdown();
    }
}

struct Channel {
    name: &'static str,
    asks: mpsc::Sender<Ask>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Editor for Channel {
    fn name(&self) -> &'static str {
        self.name
    }

    fn ask(&self, what: &'static str, args: Json) -> Answer {
        let (answer, wait) = oneshot::channel();
        let sent = self.asks.send(Ask { what, args, answer });
        (self.wake)();
        Box::pin(async move {
            sent.map_err(|_| "the window closed".to_owned())?;
            wait.await.map_err(|_| "the window closed".to_owned())?
        })
    }

    fn clients_changed(&self) {
        (self.wake)();
    }
}

/// Start the server, with its lock file in `dir`. `wake` is called when there is something to
/// take from `asks`, and when an agent connects or goes away.
pub fn serve(name: &'static str, workspace: Vec<String>, dir: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Local> {
    let (asks, from) = mpsc::channel();
    let (stop, stopped) = oneshot::channel::<()>();
    let (ready, started) = mpsc::channel();
    let editor = Arc::new(Channel { name, asks, wake: Box::new(wake) });
    std::thread::Builder::new().name("ide".into()).spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(e) => return drop(ready.send(Err(e.into()))),
        };
        runtime.block_on(async move {
            let ide = Ide::start(editor, workspace, Some(dir)).await;
            let runs = ide.is_ok();
            let _ = ready.send(ide);
            if runs {
                let _ = stopped.await;
            }
        });
    })?;
    let ide = started.recv()??;
    Ok(Local { ide, asks: from, _stop: stop })
}
