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
    let Ok(meta) = path.metadata() else { return Now::Gone };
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

/// Write over the file itself, so that it keeps its owner, rights, links and tags. That can
/// leave half of it when it goes wrong, so the engine writes a recovery copy before.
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
