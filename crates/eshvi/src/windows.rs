//! What a window is asked for with, and how one opens: Eshvi is one app with several windows
//! (`host`), however often it is started.

use std::path::{Path, PathBuf};

use host::last_windows::Place;
use host::open_windows::{No, On, SIZE};
use serde::{Deserialize, Serialize};

use crate::app::{title, App};
use crate::folders::Folders;
use crate::menu::{Act, ItemState, MenuBar};

pub type Seat = host::open_windows::Seat<Opening>;

pub const USAGE: &str = "usage: eshvi [--version] [--new-instance] [folder] [file ...]\n\nIt ends when the window closes, or in one of Eshvi's own terminals when the files' tabs do.";

/// What a window opens with, and where.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opening {
    /// The window's folder; `None`: it has none of its own yet.
    pub folder: Option<PathBuf>,
    /// With any, the window is for those, and not *the* window of its folder.
    pub files: Vec<PathBuf>,
    pub place: Place,
}

impl Default for Opening {
    fn default() -> Self {
        Self { folder: None, files: Vec::new(), place: Place { size: SIZE, pos: None, fullscreen: false } }
    }
}

impl Opening {
    /// From the arguments, for a start in the folder `cwd`. A window that isn't started from a
    /// terminal is in `/` (or the home folder), which isn't a folder to work in.
    pub fn from_args(args: &[PathBuf], cwd: Option<PathBuf>, home: &Path) -> Result<Self, String> {
        let base = cwd.clone().unwrap_or_else(|| home.to_owned());
        let paths = args.iter().map(|a| base.join(a));
        let (mut folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.partition(|p| p.is_dir());
        if folders.len() > 1 {
            return Err(format!("eshvi: one folder at a time\n{USAGE}"));
        }
        let here = cwd.filter(|c| c.parent().is_some() && c != home);
        let real = |p: PathBuf| p.canonicalize().unwrap_or(p);
        Ok(Self { folder: folders.pop().or(here).map(real), files, ..Self::default() })
    }
}

impl host::Request for Opening {
    fn on(&self) -> On<'_> {
        // (No folder is none that a file is in, or that is asked for by name.)
        let folder = self.folder.as_deref().unwrap_or(Path::new(""));
        if self.files.is_empty() { On::Folder(folder) } else { On::Files(folder) }
    }

    fn files(&self) -> &[PathBuf] {
        &self.files
    }

    fn place(&self) -> Place {
        self.place
    }

    fn at(self, place: Place) -> Self {
        Self { place, ..self }
    }

    fn on_folder(self, folder: PathBuf) -> Self {
        // (One name for a folder, whatever link led there: an open one is found by it.)
        Self { folder: Some(folder.canonicalize().unwrap_or(folder)), files: Vec::new(), ..self }
    }

    fn on_files(self, files: &[PathBuf]) -> Self {
        Self { folder: None, files: files.to_vec(), ..self }
    }
}

/// The app, for `host::run`.
pub struct Eshvi {
    pub folders: Folders,
    /// What later starts find it by, unless it is on its own.
    pub name: Option<String>,
}

impl host::App for Eshvi {
    type Request = Opening;
    type Ready = Opening;

    fn name(&self) -> &'static str {
        "Eshvi"
    }

    fn icon(&self) -> egui::IconData {
        egui::IconData::default()
    }

    fn listens_as(&self) -> Option<String> {
        self.name.clone()
    }

    fn ready(&self, opening: Opening) -> Opening {
        opening
    }

    fn dress(&self, viewport: egui::ViewportBuilder, _ready: &Opening) -> egui::ViewportBuilder {
        // (The app paints the title bar, under the system's own buttons.)
        let own = title::OURS;
        viewport.with_drag_and_drop(true).with_fullsize_content_view(own).with_titlebar_shown(!own).with_title_shown(!own)
    }

    fn window(&self, cc: &eframe::CreationContext<'_>, opening: Opening, seat: Seat) -> Box<dyn eframe::App> {
        Box::new(App::new(&cc.egui_ctx, self.folders.clone(), opening, seat))
    }

    fn menu(&self, ctx: &egui::Context, window: No) -> Box<dyn FnMut(bool) -> bool> {
        let mut menu = MenuBar::new(ctx, window);
        Box::new(move |front| {
            if front {
                menu.keep_installed();
            }
            menu.update(&|act| ItemState { enabled: matches!(act, Act::Quit | Act::CloseWindow), checked: None });
            menu.poll().iter().any(|c| matches!(c, crate::menu::Chosen::Act(Act::Quit | Act::CloseWindow)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host::Request as _;

    #[test]
    fn arguments_are_a_folder_and_files() {
        let home = std::env::temp_dir().join(format!("eshvi-args-{}", std::process::id()));
        std::fs::create_dir_all(home.join("work/src")).unwrap();
        let home = home.canonicalize().unwrap();
        let work = home.join("work");
        let of = |args: &[&str], cwd: &PathBuf| Opening::from_args(&args.iter().map(PathBuf::from).collect::<Vec<_>>(), Some(cwd.clone()), &home);
        let with = |folder: PathBuf, files: Vec<PathBuf>| Ok(Opening { folder: Some(folder), files, ..Opening::default() });
        assert_eq!(of(&[], &work), with(work.clone(), vec![]));
        assert_eq!(of(&["src", "new.rs"], &work), with(work.join("src"), vec![work.join("new.rs")]));
        assert_eq!(of(&["."], &home), with(home.clone(), vec![]), "asked for by name");
        for nowhere in [&home, &PathBuf::from("/")] {
            assert_eq!(of(&[], nowhere), Ok(Opening::default()));
        }
        assert!(of(&["src", "."], &work).is_err());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_window_is_on_its_folder_or_on_files() {
        let plain = Opening::default();
        assert_eq!(plain.on(), On::Folder(Path::new("")));
        assert_eq!(plain.clone().on_folder("/no/such".into()).on(), On::Folder(Path::new("/no/such")));
        let files = Opening { folder: Some("/a".into()), files: vec!["/a/b".into()], ..plain.clone() };
        assert_eq!(files.on(), On::Files(Path::new("/a")));
        assert_eq!(files.clone().on_folder("/c".into()).files, Vec::<PathBuf>::new());
        assert_eq!(plain.on_files(&["/a/b".into()]), Opening { folder: None, files: vec!["/a/b".into()], ..Opening::default() });
        assert_eq!(serde_json::from_str::<Opening>(&serde_json::to_string(&files).unwrap()).unwrap(), files);
    }
}
