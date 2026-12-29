//! Which files were open, and where the cursor was in each: a file opens there again, and the
//! last ones can be chosen from (`:PickRecent`).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ed_proto::Pos;
use serde::{Deserialize, Serialize};

/// Files that are remembered.
const MOST: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Kept {
    path: PathBuf,
    line: u32,
    byte: u32,
    /// When it was open last, in milliseconds since 1970.
    time: u64,
}

/// One file on disk for all windows: what is there is read before any of it is changed.
pub struct Memory {
    file: PathBuf,
}

/// Git's own files, such as the message of a commit, are new every time.
fn is_gits(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == ".git")
}

impl Memory {
    pub fn new(file: PathBuf) -> Memory {
        Memory { file }
    }

    /// The last one first.
    fn all(&self) -> Vec<Kept> {
        std::fs::read(&self.file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    /// Where the cursor was in `path`.
    pub fn place(&self, path: &Path) -> Option<Pos> {
        self.all().into_iter().find(|k| k.path == path).map(|k| Pos::new(k.line, k.byte))
    }

    pub fn files(&self) -> Vec<PathBuf> {
        self.all().into_iter().map(|k| k.path).collect()
    }

    /// These files were open until now, the last one last. `None`: the cursor's place is as it was.
    pub fn note(&self, files: impl IntoIterator<Item = (PathBuf, Option<Pos>)>) {
        let files: Vec<_> = files.into_iter().filter(|(p, _)| !is_gits(p)).collect();
        if files.is_empty() {
            return;
        }
        // (What another window adds between reading and writing would be lost.)
        let _lock = self.lock().inspect_err(|why| log::warn!("{} can't be locked: {why}", self.file.display()));
        let mut all = self.all();
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        for (path, pos) in files {
            let old = all.iter().position(|k| k.path == path).map(|at| all.remove(at));
            let pos = pos.or(old.map(|k| Pos::new(k.line, k.byte))).unwrap_or_default();
            all.insert(0, Kept { path, line: pos.line, byte: pos.byte, time });
        }
        all.truncate(MOST);
        if let Err(why) = self.write(&all) {
            log::warn!("{} can't be written: {why}", self.file.display());
        }
    }

    /// The folder's lock, for as long as that is held. (The file itself is another each time.)
    fn lock(&self) -> std::io::Result<File> {
        let folder = self.file.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder)?;
        let folder = File::open(folder)?;
        folder.lock()?;
        Ok(folder)
    }

    /// (Another window can read it at any time, so it is put there whole.)
    fn write(&self, all: &[Kept]) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let new = self.file.with_extension(format!("{}-{}.new", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::write(&new, serde_json::to_vec(all)?)?;
        std::fs::rename(&new, &self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_files_and_their_places() {
        let dir = std::env::temp_dir().join(format!("eshvi-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (one, other) = (Memory::new(dir.join("state/files.json")), Memory::new(dir.join("state/files.json")));
        let [a, b, message] = ["/a", "/b", "/r/.git/COMMIT_EDITMSG"].map(PathBuf::from);
        assert_eq!((one.files(), one.place(&a)), (vec![], None));
        one.note([(a.clone(), None), (message, None)]);
        other.note([(b.clone(), Some(Pos::new(3, 1)))]);
        one.note([(a.clone(), Some(Pos::new(7, 2)))]);
        one.note([(a.clone(), None)]);
        assert_eq!((one.files(), one.place(&a), other.place(&b)), (vec![a, b], Some(Pos::new(7, 2)), Some(Pos::new(3, 1))));
        other.note((0..600).map(|n| (PathBuf::from(format!("/{n}")), None)));
        assert_eq!((one.files().len(), one.files()[0].clone()), (MOST, "/599".into()));
        // Several at once: none is lost.
        std::thread::scope(|s| {
            for window in 0..8 {
                let file = dir.join("state/files.json");
                s.spawn(move || (0..20).for_each(|n| Memory::new(file.clone()).note([(PathBuf::from(format!("/{window}/{n}")), None)])));
            }
        });
        assert_eq!(one.files().iter().filter(|f| f.components().count() == 3).count(), 160);
        assert_eq!(std::fs::read_dir(dir.join("state")).unwrap().count(), 1);
        std::fs::write(dir.join("state/files.json"), "[{").unwrap();
        assert_eq!(one.files(), Vec::<PathBuf>::new());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
