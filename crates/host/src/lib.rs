//! One app with several windows, each on a folder or on some files: the event loop that they
//! share (`run`), what they know of each other (`open_windows`), later starts that hand their
//! window to the app that runs (`join`), the windows of the last time (`last_windows`), and
//! whose menus are the app's (`menus`). And whose settings a folder has (`whose`).

pub mod join;
pub mod last_windows;
#[cfg(target_os = "macos")]
pub mod menus;
pub mod open_windows;
mod run;
pub mod whose;
#[cfg(test)]
mod testing;

pub use run::{run, App};

use std::fmt::Debug;
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::Serialize;

use last_windows::Place;
use open_windows::On;

/// A window to open, as the app has it. (It goes from one start of the app to another as JSON.)
pub trait Request: Clone + Debug + PartialEq + Serialize + DeserializeOwned + Send + 'static {
    /// What the window is on.
    fn on(&self) -> On<'_>;
    /// The files that a window which is there already could open instead.
    fn files(&self) -> &[PathBuf] {
        &[]
    }
    /// A named session of the folder, to load instead of its usual one.
    fn session(&self) -> Option<&str> {
        None
    }
    fn place(&self) -> Place;
    fn at(self, place: Place) -> Self;
    /// The same on a folder that was asked for by name.
    fn on_folder(self, folder: PathBuf) -> Self;
    /// The same for files, which no window has a folder of.
    fn on_files(self, files: &[PathBuf]) -> Self;
}
