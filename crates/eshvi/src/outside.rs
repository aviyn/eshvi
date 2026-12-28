//! What macOS wants of the app: files opened with it from the Finder, and the Dock's Quit.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use ui::app_delegate::{self, Answers};

/// What was asked for, for the window to look at. There can be something before it is there.
#[derive(Clone, Default)]
pub struct Outside(Arc<Mutex<Asked>>);

#[derive(Default)]
struct Asked {
    paths: Vec<PathBuf>,
    quit: bool,
    /// Something would be lost if the app ended now.
    would_lose: bool,
    /// To wake the window with.
    ctx: Option<egui::Context>,
}

impl Outside {
    fn with<T>(&self, f: impl FnOnce(&mut Asked) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn ask(&self, f: impl FnOnce(&mut Asked)) {
        let ctx = self.with(|a| {
            f(a);
            a.ctx.clone()
        });
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    /// Hear of it, from when the event loop is there and before it runs.
    pub fn listen(&self) {
        let (quits, opens) = (self.clone(), self.clone());
        app_delegate::extend(Answers {
            may_end: Box::new(move || quits.may_end()),
            open: Box::new(move |paths| opens.open(paths)),
            dock_menu: None,
        });
    }

    fn may_end(&self) -> bool {
        let would_lose = self.with(|a| a.would_lose);
        if would_lose {
            self.ask(|a| a.quit = true);
        }
        !would_lose
    }

    pub fn open(&self, paths: Vec<PathBuf>) {
        self.ask(|a| a.paths.extend(paths));
    }

    pub fn wake(&self, ctx: &egui::Context) {
        self.with(|a| a.ctx = Some(ctx.clone()));
    }

    pub fn take_paths(&self) -> Vec<PathBuf> {
        self.with(|a| std::mem::take(&mut a.paths))
    }

    /// Whether the window is to quit. `would_lose`: whether to ask it from now on.
    pub fn take_quit(&self, would_lose: bool) -> bool {
        self.with(|a| {
            a.would_lose = would_lose;
            std::mem::take(&mut a.quit)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_ends_at_once_only_if_nothing_is_lost() {
        let outside = Outside::default();
        assert!(outside.may_end() && !outside.take_quit(true));
        assert!(!outside.may_end() && outside.take_quit(false));
        assert!(outside.may_end() && !outside.take_quit(false));
    }
}
