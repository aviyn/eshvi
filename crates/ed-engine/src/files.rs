//! Opening and writing files: what the engine does for a command, and at once for one in a macro
//! (`scripts.rs`), whose next command is for that file.

use std::path::{Path, PathBuf};

use ed_core::Core;
use ed_proto::{FileId, Pos, Side};

use crate::disk::{self, Now, Stamp};

/// What was done, for the engine to note.
pub enum Did {
    /// A file is open that wasn't.
    Opened { file: FileId, stamp: Option<Stamp> },
    ReadAgain { file: FileId, stamp: Stamp },
    /// To its own path.
    Written { file: FileId, path: PathBuf, stamp: Stamp },
}

pub fn opened(core: &Core, path: &Path) -> Option<FileId> {
    core.files().into_iter().find(|f| core.path(*f).is_some_and(|p| disk::same(Path::new(p), path)))
}

/// Show a file; nothing was done if it was open already.
pub fn open(core: &mut Core, folder: &Path, path: &Path, split: Option<Side>, at: Option<Pos>) -> Result<Option<Did>, String> {
    let path = disk::absolute(path, folder);
    let name = path.to_str().ok_or_else(|| format!("{} can't be opened: its name isn't text in UTF-8", path.display()))?;
    if let Some(open) = opened(core, &path) {
        let path = core.path(open).expect("it was found by its path").to_owned();
        core.open(&path, "", split, at);
        return Ok(None);
    }
    let (text, stamp) = match disk::read(&path).map_err(|why| format!("{name} can't be opened: {why}"))? {
        Some((text, stamp)) => (text, Some(stamp)),
        None => (String::new(), None),
    };
    let file = core.open(name, &text, split, at);
    Ok(Some(Did::Opened { file, stamp }))
}

/// `:e!`
pub fn read_again(core: &mut Core, file: FileId) -> Result<Option<Did>, String> {
    let Some(path) = core.path(file).map(PathBuf::from) else { return Ok(None) };
    match disk::read(&path) {
        Ok(Some((text, stamp))) => {
            core.reload(file, &text);
            Ok(Some(Did::ReadAgain { file, stamp }))
        }
        Ok(None) => Err(format!("{} isn't there any more", path.display())),
        Err(why) => Err(format!("{} can't be read: {why}", path.display())),
    }
}

/// Where a file is to be written.
pub struct Target {
    file: FileId,
    path: PathBuf,
    /// As the core has it: `:w` can name the same file in another way.
    name: String,
    to_own: bool,
    force: bool,
}

/// Where `to` is, or the file's own path. Not if there is something that the user hasn't seen,
/// but for `force`; `known` is what the file was when it was read or written last.
pub fn target(core: &Core, folder: &Path, known: Option<Stamp>, file: FileId, to: Option<&str>, force: bool) -> Result<Target, String> {
    let own = core.path(file).map(PathBuf::from);
    let path = match to {
        Some(to) => disk::absolute(Path::new(to), folder),
        None => own.clone().ok_or("This file has no name yet (:w name)")?,
    };
    let name = path.to_str().ok_or_else(|| format!("{} isn't a name in UTF-8", path.display()))?.to_owned();
    let to_own = own.as_deref().is_none_or(|own| disk::same(own, &path));
    if !force {
        match known.filter(|_| own.is_some() && to_own) {
            Some(stamp) => {
                if matches!(disk::now(&path, stamp), Now::Changed(..)) {
                    return Err(format!("{name} was changed on disk since it was read. :w! writes over that, :e! reads it again"));
                }
            }
            None if path.exists() => return Err(format!("{name} exists already (:w! writes over it)")),
            None => {}
        }
    }
    if own.is_none() && opened(core, &path).is_some() {
        return Err(format!("{name} is open in another tab"));
    }
    let name = own.filter(|_| to_own).and_then(|p| p.to_str().map(str::to_owned)).unwrap_or(name);
    Ok(Target { file, path, name, to_own, force })
}

impl Target {
    /// The path that it was written to; nothing is to be noted for a copy.
    pub fn write(self, core: &mut Core) -> Result<(String, Option<Did>), String> {
        let Target { file, path, name, to_own, force } = self;
        let contents = core.contents(file);
        let fits = if force { Ok(()) } else { disk::fits(&path, &contents) };
        let stamp = fits.and_then(|()| disk::write(&path, &contents)).map_err(|why| format!("{name} wasn't saved: {why}"))?;
        if !to_own {
            core.tell(false, &format!("Written to {name}"));
            return Ok((name, None));
        }
        Ok((name, Some(Did::Written { file, path, stamp })))
    }
}
