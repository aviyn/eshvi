//! A request for the tests.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::last_windows::Place;
use crate::open_windows::On;
use crate::Request;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Req {
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
    pub place: Place,
    pub session: Option<String>,
}

pub fn request(folder: &str) -> Req {
    Req { folder: folder.into(), files: vec![], place: Place { size: [800.0, 600.0], pos: None, fullscreen: false }, session: None }
}

impl Req {
    pub fn with_session(self, name: &str) -> Self {
        Self { session: Some(name.into()), ..self }
    }
}

impl Request for Req {
    fn on(&self) -> On<'_> {
        if self.files.is_empty() { On::Folder(&self.folder) } else { On::Files(&self.folder) }
    }
    fn files(&self) -> &[PathBuf] {
        &self.files
    }
    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }
    fn place(&self) -> Place {
        self.place
    }
    fn at(self, place: Place) -> Self {
        Self { place, ..self }
    }
    fn on_folder(self, folder: PathBuf) -> Self {
        Self { folder, files: vec![], ..self }
    }
    fn on_files(self, files: &[PathBuf]) -> Self {
        Self { files: files.to_vec(), ..self }
    }
}
