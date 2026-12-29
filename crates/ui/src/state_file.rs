//! Files outside the project that several Eshvi-n processes share (bookmarks, the agents' hook settings):
//! how they're written.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Write `text` to `file` the one way for files several Eshvi-n processes share: to a file aside in the same
/// folder (one that no other process and no other thread has), then renamed over the real one, so a reader
/// sees the old file or the new and a failed write leaves the old one and nothing aside. A link stays
/// one: what it leads to is written. So do the file's permissions.
pub fn write_atomic(file: &Path, text: &str) -> std::io::Result<()> {
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let file = &target(file);
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}-{}.tmp", std::process::id(), WRITTEN.fetch_add(1, Ordering::Relaxed)));
    let aside = file.with_file_name(name);
    let done = std::fs::write(&aside, text)
        .and_then(|()| match std::fs::metadata(file) {
            Ok(old) if old.is_file() => std::fs::set_permissions(&aside, old.permissions()),
            _ => Ok(()),
        })
        .and_then(|()| std::fs::rename(&aside, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    done
}

/// Where `file` leads, if it is a link (also one to a file that isn't there yet).
fn target(file: &Path) -> PathBuf {
    let mut file = file.to_owned();
    // (As many as the system follows; more are a circle.)
    for _ in 0..32 {
        let Ok(to) = std::fs::read_link(&file) else { break };
        file = file.parent().map_or(to.clone(), |folder| folder.join(&to));
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_stays_one_and_the_permissions_stay() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("eshvi-state-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let (real, link) = (dir.join("dotfiles/config.toml"), dir.join("config.toml"));
        std::os::unix::fs::symlink("dotfiles/config.toml", &link).unwrap();
        write_atomic(&link, "one").unwrap();
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "one", "it wasn't there yet");
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&link, "two").unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "two");
        assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn several_threads_can_write_the_same_file() {
        let dir = std::env::temp_dir().join(format!("eshvi-state-threads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("state.json");
        std::thread::scope(|scope| {
            for n in 0..8 {
                let file = &file;
                scope.spawn(move || (0..50).for_each(|_| write_atomic(file, &n.to_string().repeat(10_000)).unwrap()));
            }
        });
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.len() == 10_000 && text.bytes().all(|b| b == text.as_bytes()[0]), "one of them, whole");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_atomic_replaces_the_file_whole_and_leaves_nothing_aside() {
        let dir = std::env::temp_dir().join(format!("eshvi-state-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("state.json");
        write_atomic(&file, "one").unwrap();
        write_atomic(&file, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        let names = |d: &Path| -> Vec<String> { std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect() };
        assert_eq!(names(&dir), ["state.json"]);
        // A target that can't be replaced (a folder with something in it): the error comes back, the
        // target stays, and no file aside is left.
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("x")).unwrap();
        assert!(write_atomic(&blocked, "no").is_err());
        assert!(blocked.join("x").is_dir());
        assert!(!names(&dir).iter().any(|n| n.ends_with(".tmp")), "{:?} left over", names(&dir));
        let _ = std::fs::remove_dir_all(dir);
    }
}
