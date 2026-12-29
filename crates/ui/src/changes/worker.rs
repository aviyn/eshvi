//! The thread that owns the model (`model::Model`): the UI sends what happened, the worker
//! answers with the whole `View` after each pass, so that nothing the UI holds can have moved on
//! meanwhile. Git and file work happens here only.

use std::path::PathBuf;
use std::sync::mpsc;

use super::model::{AgentSpec, Model, View};

/// What happened, as the UI tells the worker.
pub enum Request {
    /// The agents now (a new one is followed from where it started).
    Agents(Vec<AgentSpec>),
    /// An agent's hooks wrote something.
    HooksWrote,
    /// An agent's turn ended: the working folders are kept as snap points.
    TurnEnded(u64),
    /// Something on disk changed.
    DiskChanged,
    /// Git's status was read (every few seconds): commits, merges and removed worktrees are looked
    /// for, which the disk watcher doesn't see.
    GitRead,
    /// A file was saved in Eshvi-n's Neovim (absolute path).
    Saved(PathBuf),
    /// Keep these files of the place at `top` as they are now.
    Accept { top: PathBuf, paths: Vec<String> },
    /// Undo a file's latest turn.
    Reject { top: PathBuf, path: String },
}

impl Request {
    /// Whether it is answered at once (the rest wait for `REFRESH_EVERY`).
    fn urgent(&self) -> bool {
        !matches!(self, Self::HooksWrote | Self::DiskChanged | Self::GitRead | Self::Saved(_))
    }
}

pub enum Reply {
    /// Everything that is shown.
    View(View),
    /// Worth saying, not an error (why changes aren't followed).
    Note(String),
    /// A file was put back as it was (`Ok(Some)`: the blob its contents were kept as first);
    /// `Err`: why not.
    Rejected { path: String, result: Result<Option<String>, String> },
}

/// The least time between two passes for changes that only came by themselves (a build writing
/// files asks many times a second).
const REFRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// Milliseconds since the epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Runs the model off the UI thread; requests that pile up while a pass runs are taken together.
pub struct ChangesWorker {
    requests: mpsc::Sender<Request>,
    pub replies: mpsc::Receiver<Reply>,
}

impl ChangesWorker {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (req_tx, req_rx) = mpsc::channel::<Request>();
        let (res_tx, res_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("changes".into())
            .spawn(move || {
                let mut model = Model::new();
                let mut queue: Vec<Request> = Vec::new();
                let mut last_pass: Option<std::time::Instant> = None;
                while let Ok(req) = req_rx.recv() {
                    queue.push(req);
                    queue.extend(req_rx.try_iter());
                    // Only the disk or the hooks spoke, and the list was read a moment ago: wait
                    // out the rest, taking what else comes.
                    while !queue.iter().any(Request::urgent) {
                        let Some(wait) = last_pass.and_then(|t| REFRESH_EVERY.checked_sub(t.elapsed())) else { break };
                        match req_rx.recv_timeout(wait) {
                            Ok(req) => queue.push(req),
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    if queue.iter().all(|r| matches!(r, Request::GitRead)) && !model.git_moved() {
                        queue.clear();
                        continue;
                    }
                    let done = guard::job("following the agents' changes", || {
                        let now = now_ms();
                        let mut ended = Vec::new();
                        let mut replies = Vec::new();
                        for req in queue.drain(..) {
                            match req {
                                Request::Agents(specs) => model.agents(&specs, now),
                                Request::TurnEnded(id) => ended.push(id),
                                Request::Saved(path) => model.saved(&path),
                                Request::Accept { top, paths } => {
                                    model.accept(&top, &paths);
                                }
                                Request::Reject { top, path } => {
                                    let result = model.reject(&top, &path);
                                    replies.push(Reply::Rejected { path, result });
                                }
                                Request::HooksWrote | Request::DiskChanged | Request::GitRead => {}
                            }
                        }
                        let view = model.pass(now, &ended);
                        last_pass = Some(std::time::Instant::now());
                        replies.extend(model.take_notes().into_iter().map(Reply::Note));
                        replies.push(Reply::View(view));
                        for reply in replies {
                            if res_tx.send(reply).is_err() {
                                return false;
                            }
                        }
                        wake();
                        true
                    });
                    queue.clear();
                    if done == Some(false) {
                        return;
                    }
                }
            })
            .expect("changes thread");
        Self { requests: req_tx, replies: res_rx }
    }

    pub fn send(&self, req: Request) {
        let _ = self.requests.send(req);
    }
}
