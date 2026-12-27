//! Files outside the project that several Eshvi-n processes share (bookmarks, the agents' hook settings):
//! how they're written.

use std::path::Path;

/// Write `text` to `file` the one way for files several Eshvi-n processes share: to a file aside in the same
/// folder (named by pid: two Eshvi-n processes don't share it), then renamed over the real one, so a reader
/// sees the old file or the new and a failed write leaves the old one and nothing aside.
pub fn write_atomic(file: &Path, text: &str) -> std::io::Result<()> {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let aside = file.with_file_name(name);
    let done = std::fs::write(&aside, text).and_then(|()| std::fs::rename(&aside, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&aside);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // The file aside is named by pid, in the same folder (a rename across folders isn't atomic).
        let aside = format!("state.json.{}.tmp", std::process::id());
        // A target that can't be replaced (a folder with something in it): the error comes back, the
        // target stays, and no file aside is left.
        let blocked = dir.join("blocked");
        std::fs::create_dir_all(blocked.join("x")).unwrap();
        assert!(write_atomic(&blocked, "no").is_err());
        assert!(blocked.join("x").is_dir());
        assert!(!names(&dir).iter().any(|n| n.ends_with(".tmp")), "{:?} left over ({aside})", names(&dir));
        let _ = std::fs::remove_dir_all(dir);
    }
}
