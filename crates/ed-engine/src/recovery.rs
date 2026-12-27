//! Copies of unsaved text, for when Eshvi ends without saving it.
//!
//! Every running engine that has any keeps them in a folder of its own, beside a file that it
//! holds a lock on. The system drops the lock however the program ends, so a folder whose lock
//! can be had is what a crash left.

use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ed_proto::FileId;
use serde::{Deserialize, Serialize};

use crate::disk::{why, Stamp};

/// A copy's first line; the text follows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Head {
    /// `None`: the file had no name yet.
    path: Option<PathBuf>,
    /// Seconds since 1970.
    time: u64,
    /// The file on disk that the text was made from; `None`: there was none.
    disk: Option<Stamp>,
}

pub struct Store {
    dir: PathBuf,
    /// This engine's name.
    name: String,
    /// Open, and locked, from the first copy on.
    lock: Option<File>,
    copies: HashMap<FileId, PathBuf>,
}

/// Unsaved text of an engine that ended.
#[derive(Clone, Debug)]
pub struct Found {
    copy: PathBuf,
    pub path: Option<PathBuf>,
    pub time: SystemTime,
    pub disk: Option<Stamp>,
}

impl Found {
    pub fn text(&self) -> Result<String, String> {
        let all = std::fs::read_to_string(&self.copy).map_err(|e| why(&e))?;
        all.split_once('\n').map(|(_, text)| text.to_owned()).ok_or_else(|| "it is damaged".into())
    }
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let name = format!("{time}-{}-{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        Store { dir, name, lock: None, copies: HashMap::new() }
    }

    fn own(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    /// Keep `text` for `file`, instead of what was kept for it before.
    pub fn keep(&mut self, file: FileId, path: Option<&Path>, disk: Option<Stamp>, text: &str) -> Result<(), String> {
        self.keep_in(file, path, disk, text).map_err(|e| why(&e))
    }

    fn keep_in(&mut self, file: FileId, path: Option<&Path>, disk: Option<Stamp>, text: &str) -> std::io::Result<()> {
        if self.lock.is_none() {
            private_folder(&self.dir)?;
            // (The lock is there before the folder is: one without a lock is a dead one's.)
            let lock = File::create(self.dir.join(format!("{}.lock", self.name)))?;
            lock.try_lock().map_err(std::io::Error::from)?;
            self.lock = Some(lock);
        }
        private_folder(&self.own())?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let head = serde_json::to_string(&Head { path: path.map(Path::to_owned), time, disk })?;
        let (copy, new) = (self.own().join(file.0.to_string()), self.own().join(format!("{}.new", file.0)));
        let mut out = File::create(&new)?;
        out.write_all(head.as_bytes())?;
        out.write_all(b"\n")?;
        out.write_all(text.as_bytes())?;
        drop(out);
        std::fs::rename(&new, &copy)?;
        self.copies.insert(file, copy);
        Ok(())
    }

    pub fn has(&self, file: FileId) -> bool {
        self.copies.contains_key(&file)
    }

    /// The text of `file` is saved, or isn't wanted.
    pub fn drop(&mut self, file: FileId) {
        if let Some(copy) = self.copies.remove(&file) {
            let _ = std::fs::remove_file(copy);
        }
    }

    /// What engines that ended left, the newest first.
    pub fn found(&self) -> Vec<Found> {
        let mut found = Vec::new();
        for folder in std::fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|e| e.path()) {
            if !folder.is_dir() || folder == self.own() || !is_dead(&folder) {
                continue;
            }
            let copies = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path());
            // (A `.new` is one that wasn't finished; the one before it is still there.)
            let copies: Vec<PathBuf> = copies.filter(|p| p.extension().is_none()).collect();
            if copies.is_empty() {
                remove(&folder);
            }
            found.extend(copies.into_iter().filter_map(|copy| {
                let head = head(&copy).inspect_err(|e| log::warn!("{} can't be read: {e}", copy.display())).ok()?;
                Some(Found { copy, path: head.path, time: UNIX_EPOCH + std::time::Duration::from_secs(head.time), disk: head.disk })
            }));
        }
        found.sort_by_key(|f| std::cmp::Reverse(f.time));
        found
    }

    /// It was restored, or isn't wanted.
    pub fn forget(&self, found: &Found) {
        let _ = std::fs::remove_file(&found.copy);
        let folder = found.copy.parent().expect("a copy is in a folder");
        if std::fs::read_dir(folder).is_ok_and(|mut d| d.next().is_none()) {
            remove(folder);
        }
    }
}

impl Drop for Store {
    /// The copies that are left stay, for whoever opens those files next.
    fn drop(&mut self) {
        let Some(lock) = self.lock.take() else { return };
        // (Closing it isn't enough: a program that is just being started has it open too.)
        let _ = lock.unlock();
        if self.copies.is_empty() {
            remove(&self.own());
        }
    }
}

fn head(copy: &Path) -> std::io::Result<Head> {
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(File::open(copy)?), &mut line)?;
    Ok(serde_json::from_str(&line)?)
}

fn lock_of(folder: &Path) -> PathBuf {
    folder.with_extension("lock")
}

fn is_dead(folder: &Path) -> bool {
    match File::open(lock_of(folder)) {
        Ok(lock) => match lock.try_lock() {
            Err(TryLockError::WouldBlock) => false,
            _ => {
                let _ = lock.unlock();
                true
            }
        },
        Err(_) => true,
    }
}

fn remove(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder);
    let _ = std::fs::remove_file(lock_of(folder));
}

/// Only its owner may look into it: what is in there may be secret.
fn private_folder(path: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(path)
}
