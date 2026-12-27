//! Which windows were open, for the next start from the Dock: `windows.json` beside the bookmarks.
//! Written as they open, close and move, so a crash loses nothing, and not when they close one by
//! one to quit (`Shared::layout`). An empty list isn't written: the last window closed, or only
//! one for some files was open, and the next start has what was there before.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// A window on a folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub folder: PathBuf,
    #[serde(flatten)]
    pub place: Place,
}

/// Where a window is on the screen, in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub size: [f32; 2],
    pub pos: Option<[f32; 2]>,
    /// It fills the screen; the size and position are those it goes back to.
    #[serde(default)]
    pub fullscreen: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    /// From the back to the front.
    windows: Vec<Window>,
}

/// How long a change waits for the next (a window that is dragged changes each frame).
const SOON: Duration = Duration::from_secs(1);

pub struct LastWindows {
    file: PathBuf,
    /// As in the file.
    saved: Vec<Window>,
    /// To be written, and when.
    pending: Option<(Instant, Vec<Window>)>,
}

impl LastWindows {
    /// `None`: no folder for it.
    pub fn load() -> Option<Self> {
        Some(Self::load_from(crate::bookmarks::path()?.with_file_name("windows.json")))
    }

    fn load_from(file: PathBuf) -> Self {
        let read = std::fs::read_to_string(&file).map_err(|e| (e.kind() != std::io::ErrorKind::NotFound).then(|| e.to_string()));
        let stored = read.and_then(|text| serde_json::from_str::<Stored>(&text).map_err(|e| Some(e.to_string())));
        let saved = stored.unwrap_or_else(|e| {
            if let Some(e) = e {
                log::warn!("ignoring {}: {e}", file.display());
            }
            Stored::default()
        });
        Self { file, saved: saved.windows, pending: None }
    }

    /// The windows to open again: those whose folder is still there, each once.
    pub fn to_open(&self) -> Vec<Window> {
        let mut windows: Vec<Window> = Vec::new();
        for w in &self.saved {
            if w.folder.is_dir() && !windows.iter().any(|o| o.folder == w.folder) {
                windows.push(w.clone());
            }
        }
        windows
    }

    /// The windows are these now. When to call again, if that is to be written later.
    pub fn now(&mut self, windows: Vec<Window>, now: Instant) -> Option<Instant> {
        if !windows.is_empty() {
            let due = self.pending.take().map_or(now + SOON, |(due, _)| due);
            self.pending = (windows != self.saved).then_some((due, windows));
        }
        if self.pending.as_ref().is_some_and(|(due, _)| *due <= now) {
            self.flush();
        }
        self.pending.as_ref().map(|(due, _)| *due)
    }

    /// Write what is still to be written.
    pub fn flush(&mut self) {
        let Some((_, windows)) = self.pending.take() else { return };
        let write = |windows: Vec<Window>| -> std::io::Result<()> {
            if let Some(dir) = self.file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let text = serde_json::to_string_pretty(&Stored { windows }).map_err(std::io::Error::other)?;
            crate::state_file::write_atomic(&self.file, &text)
        };
        if let Err(e) = write(windows.clone()) {
            log::warn!("the open windows were not saved to {}: {e}", self.file.display());
        }
        // (Also when it failed: not again each second.)
        self.saved = windows;
    }
}

/// `place` on the screens there are now (`[x, y, width, height]` each, in points): no larger than
/// the one it is on, and without a position if its title bar is on none (a monitor that is gone).
pub fn fit(place: Place, screens: &[[f32; 4]]) -> Place {
    // Enough of the title bar to drag it by.
    const GRIP: [f32; 2] = [80.0, 20.0];
    let overlap = |a: f32, b: f32, from: f32, len: f32| (b.min(from + len) - a.max(from)).max(0.0);
    // How much of the title bar is on it, if enough.
    let width_on = |s: &[f32; 4]| {
        let [x, y] = place.pos?;
        let width = overlap(x, x + place.size[0], s[0], s[2]);
        (width >= GRIP[0] && overlap(y, y + GRIP[1], s[1], s[3]) >= GRIP[1]).then_some(width)
    };
    let on = screens.iter().filter_map(|s| Some((s, width_on(s)?)));
    let screen = on.max_by(|a, b| a.1.total_cmp(&b.1)).map(|(s, _)| s);
    let Some(room) = screen.or(screens.first()) else { return place };
    Place {
        size: [place.size[0].min(room[2]), place.size[1].min(room[3])],
        pos: place.pos.filter(|_| screen.is_some()),
        ..place
    }
}

/// Whether a window on `folder` is one to come back: not `/` or the home folder, where the Dock
/// starts Eshvi-n and which have no session (`session.lua`).
pub fn has_session(folder: &Path) -> bool {
    !is_home_or_root(folder)
}

pub fn is_home_or_root(folder: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    folder.parent().is_none() || home.is_some_and(|h| folder == h || h.canonicalize().is_ok_and(|h| folder == h))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: Place = Place { size: [800.0, 600.0], pos: Some([100.0, 50.0]), fullscreen: false };

    fn window(folder: &Path) -> Window {
        Window { folder: folder.into(), place: PLACE }
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eshvi-windows-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_windows_are_written_a_moment_after_a_change_and_come_back() {
        let dir = dir("roundtrip");
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let file = dir.join("state/windows.json");
        let on_disk = || LastWindows::load_from(file.clone()).to_open();
        let mut last = LastWindows::load_from(file.clone());
        assert!(last.to_open().is_empty());

        let start = Instant::now();
        let due = last.now(vec![window(&a)], start).expect("to be written");
        // It moves meanwhile: written once, as it is then.
        let full = Window { place: Place { fullscreen: true, ..PLACE }, ..window(&b) };
        let both = vec![window(&a), full];
        assert_eq!(last.now(both.clone(), start + SOON / 2), Some(due));
        assert!(!file.exists());
        assert_eq!(last.now(both.clone(), due), None);
        assert_eq!(on_disk(), both);
        assert_eq!(last.now(both.clone(), due), None, "nothing new");

        // Back to what is written before it was due: nothing to write.
        assert!(last.now(vec![window(&b)], due).is_some());
        assert_eq!(last.now(both.clone(), due), None);

        // One is closed, then the last, right after: that one stays.
        last.now(vec![window(&b)], due);
        last.now(vec![], due);
        last.flush();
        assert_eq!(on_disk(), [window(&b)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_that_are_gone_or_twice_and_broken_files_are_left_out() {
        let dir = dir("gone");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("windows.json");
        let mut last = LastWindows::load_from(file.clone());
        last.now(vec![window(&dir.join("gone")), window(&dir), window(&dir)], Instant::now());
        last.flush();
        assert_eq!(LastWindows::load_from(file.clone()).to_open(), [window(&dir)]);
        std::fs::write(&file, "{ not json").unwrap();
        assert!(LastWindows::load_from(file).to_open().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_window_fits_the_screens_there_are() {
        let screen = [0.0, 0.0, 1440.0, 900.0];
        let left = [-1920.0, 0.0, 1920.0, 1080.0];
        assert_eq!(fit(PLACE, &[screen]), PLACE);
        let other = Place { pos: Some([-1500.0, 40.0]), size: [1800.0, 1000.0], ..PLACE };
        assert_eq!(fit(other, &[screen, left]), other);
        // That monitor is gone.
        assert_eq!(fit(Place { pos: Some([-1900.0, 40.0]), ..other }, &[screen]), Place { pos: None, size: [1440.0, 900.0], ..other });
        // Its title bar is below, or above, the screen; or only its edge is on it.
        for pos in [[100.0, 895.0], [100.0, -30.0], [1400.0, 50.0]] {
            assert_eq!(fit(Place { pos: Some(pos), ..PLACE }, &[screen]).pos, None, "{pos:?}");
        }
        assert_eq!(fit(PLACE, &[]), PLACE, "not known");
    }

    #[test]
    fn the_home_folder_and_the_root_dont_come_back() {
        assert!(!has_session(Path::new("/")));
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            assert!(!has_session(&home) && has_session(&home.join("x")));
        }
    }
}
