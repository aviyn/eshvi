//! Open and save dialogs, as sheets on their window: the other windows go on meanwhile (a modal
//! dialog holds up the event loop they all share).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

/// What the dialog's answer is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    OpenFile,
    OpenFolder,
    TabFolder,
    AddFolder,
    NewWindow,
    SaveAs,
}

pub struct FileDialog {
    pub purpose: Purpose,
    answer: mpsc::Receiver<Option<PathBuf>>,
}

impl FileDialog {
    /// Show it on `window`, starting in `dir`, with `name` in Save As's field.
    pub fn open(purpose: Purpose, ctx: &egui::Context, window: Option<&winit::window::Window>, dir: Option<&Path>, name: Option<&str>) -> Self {
        let mut dialog = rfd::AsyncFileDialog::new().set_title(match purpose {
            Purpose::OpenFile => "Open",
            Purpose::OpenFolder => "Open Folder",
            Purpose::TabFolder => "Open Folder in New Tab",
            Purpose::AddFolder => "Add Folder to Window",
            Purpose::NewWindow => "New Window",
            Purpose::SaveAs => "Save As",
        });
        if let Some(window) = window {
            dialog = dialog.set_parent(window);
        }
        if let Some(dir) = dir {
            dialog = dialog.set_directory(dir);
        }
        if let Some(name) = name {
            dialog = dialog.set_file_name(name);
        }
        let (tx, answer) = mpsc::channel();
        // (Made here, on the main thread, where the dialog is shown; waited for elsewhere.)
        match purpose {
            Purpose::OpenFile => wait(dialog.pick_file(), tx, ctx),
            Purpose::SaveAs => wait(dialog.save_file(), tx, ctx),
            _ => wait(dialog.pick_folder(), tx, ctx),
        }
        Self { purpose, answer }
    }

    /// `None` while it is open; then what was chosen, if anything.
    pub fn poll(&self) -> Option<Option<PathBuf>> {
        match self.answer.try_recv() {
            Ok(path) => Some(path),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        }
    }
}

fn wait(dialog: impl Future<Output = Option<rfd::FileHandle>> + Send + 'static, tx: mpsc::Sender<Option<PathBuf>>, ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let path = block_on(dialog).map(|f| f.path().to_path_buf());
        let _ = tx.send(path);
        ctx.request_repaint();
    });
}

/// Run a future on this thread to its end.
fn block_on<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(std::thread::current())).into();
    let mut cx = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(value) => return value,
            std::task::Poll::Pending => std::thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_future_woken_from_another_thread_ends() {
        let state = std::sync::Arc::new(std::sync::Mutex::new((false, None::<std::task::Waker>)));
        let theirs = state.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let mut s = theirs.lock().unwrap();
            s.0 = true;
            if let Some(w) = s.1.take() {
                w.wake();
            }
        });
        let done = super::block_on(std::future::poll_fn(|cx| {
            let mut s = state.lock().unwrap();
            if s.0 {
                return std::task::Poll::Ready(7);
            }
            s.1 = Some(cx.waker().clone());
            std::task::Poll::Pending
        }));
        assert_eq!(done, 7);
    }
}
