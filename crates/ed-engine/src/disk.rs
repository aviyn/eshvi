//! Files on disk: read them, write them, and see whether they were changed meanwhile.

use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// What a file was like when it was read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// Its time and length, which say cheaply that it is the same.
    time: u128,
    len: u64,
    hash: u64,
}

impl Stamp {
    fn new(meta: &std::fs::Metadata, contents: &[u8]) -> Stamp {
        Stamp { time: time_of(meta), len: meta.len(), hash: hash(contents) }
    }
}

fn time_of(meta: &std::fs::Metadata) -> u128 {
    meta.modified().ok().and_then(|t: SystemTime| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

/// FNV-1a.
fn hash(contents: &[u8]) -> u64 {
    contents.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// How a file is now, next to a stamp of it.
pub enum Now {
    Same,
    /// Only its time is another.
    Touched(Stamp),
    Changed(Stamp, Result<String, String>),
    Gone,
}

pub fn now(path: &Path, before: Stamp) -> Now {
    let Some(meta) = path.metadata().ok().filter(std::fs::Metadata::is_file) else { return Now::Gone };
    if time_of(&meta) == before.time && meta.len() == before.len {
        return Now::Same;
    }
    let Ok(bytes) = std::fs::read(path) else { return Now::Gone };
    let stamp = Stamp::new(&meta, &bytes);
    if stamp.hash == before.hash && stamp.len == before.len {
        return Now::Touched(stamp);
    }
    Now::Changed(stamp, text(bytes))
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| "it isn't text in UTF-8, the only kind Eshvi can edit yet".into())
}

/// A file's text and stamp; `None` if there is no such file.
pub fn read(path: &Path) -> Result<Option<(String, Stamp)>, String> {
    let meta = match path.metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(why(&e)),
    };
    if meta.is_dir() {
        return Err("it is a folder".into());
    }
    // (Reading a pipe or a device might never end.)
    if !meta.is_file() {
        return Err("it isn't a file".into());
    }
    let bytes = std::fs::read(path).map_err(|e| why(&e))?;
    let stamp = Stamp::new(&meta, &bytes);
    Ok(Some((text(bytes)?, stamp)))
}

/// How many bytes still fit on the disk that `path` is on, if the system knows.
#[cfg(unix)]
fn room(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = if path.exists() { path } else { path.parent()? };
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut is = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: the path ends with a zero byte, and there is room for the answer.
    let is = unsafe {
        if libc::statfs(path.as_ptr(), is.as_mut_ptr()) != 0 {
            return None;
        }
        is.assume_init()
    };
    // (Some that are no disk say that they have nothing at all.)
    (is.f_blocks > 0).then(|| (is.f_bavail as u64).saturating_mul(is.f_bsize as u64))
}

#[cfg(not(unix))]
fn room(_path: &Path) -> Option<u64> {
    None
}

/// Whether `contents` fits where `path` is. What is there now isn't counted: it can go on
/// taking its place, as in a snapshot.
pub fn fits(path: &Path, contents: &str) -> Result<(), String> {
    match room(path) {
        Some(room) if room < contents.len() as u64 => Err("there isn't enough room on its disk. What is there is as it was (:w! tries it all the same)".into()),
        _ => Ok(()),
    }
}

/// Write over the file itself, so that it keeps its owner, rights, links and tags. That can
/// leave half of it when it goes wrong, so the engine writes a recovery copy before (and see
/// `fits`).
pub fn write(path: &Path, contents: &str) -> Result<Stamp, String> {
    let result = std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path).and_then(|mut file| {
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        file.metadata()
    });
    match result {
        Ok(meta) => Ok(Stamp::new(&meta, contents.as_bytes())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err("its folder doesn't exist".into()),
        Err(e) => Err(why(&e)),
    }
}

/// An error in words, without its number.
pub fn why(error: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match error.kind() {
        PermissionDenied => "you may not (permission denied)".into(),
        ReadOnlyFilesystem => "its disk can only be read".into(),
        StorageFull => "the disk is full".into(),
        IsADirectory => "it is a folder".into(),
        NotADirectory => "a part of its path isn't a folder".into(),
        _ => error.to_string(),
    }
}

/// `path` from `folder` on, with `~`, `.` and `..` worked out.
pub fn absolute(path: &Path, folder: &Path) -> PathBuf {
    let path = match (path.strip_prefix("~"), std::env::var_os("HOME")) {
        (Ok(rest), Some(home)) => Path::new(&home).join(rest),
        _ => folder.join(path),
    };
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // (Of a link, `..` is another folder than what is before it here.)
            Component::ParentDir if !out.is_symlink() => drop(out.pop()),
            part => out.push(part),
        }
    }
    out
}

/// Whether two paths are the same file.
pub fn same(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn there_is_room_for_a_small_file() {
        let folder = std::env::temp_dir();
        assert!(room(&folder).is_some_and(|r| r > 0));
        assert!(room(&folder.join("no such file")).is_some());
        assert_eq!((room(Path::new("/no/such/folder")), fits(&folder, "one\n")), (None, Ok(())));
    }
}
