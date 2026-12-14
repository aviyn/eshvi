//! How a window's folders are named where several are shown together: the explorer's sections,
//! the picker's rows, the tabs and the Problems list.

use std::path::{Path, PathBuf};

/// What each folder is called: its own name, with as many of the folders above it as tell it
/// from another of that name ("a/src" and "b/src").
pub fn names(folders: &[PathBuf]) -> Vec<String> {
    let last = |folder: &Path, n: usize| -> String {
        let parts: Vec<_> = folder.iter().collect();
        let tail: PathBuf = parts[parts.len().saturating_sub(n)..].iter().collect();
        tail.to_string_lossy().into_owned()
    };
    folders
        .iter()
        .map(|folder| {
            let depth = folder.iter().count();
            let alone = |n: &usize| folders.iter().all(|other| other == folder || last(other, *n) != last(folder, *n));
            last(folder, (1..depth).find(alone).unwrap_or(depth))
        })
        .collect()
}

/// `path` as shown: relative to `cwd`, or, in another of the window's `folders` (by name),
/// that name and the rest; `None` outside them all.
pub fn shown(path: &Path, cwd: &Path, folders: &[(String, PathBuf)]) -> Option<String> {
    let slashes = |p: &Path| p.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    if let Ok(rel) = path.strip_prefix(cwd) {
        return Some(slashes(rel));
    }
    // (One inside another: the one that says the most.)
    let (name, folder) = folders.iter().filter(|(_, f)| path.starts_with(f)).max_by_key(|(_, f)| f.iter().count())?;
    let rel = slashes(path.strip_prefix(folder).ok()?);
    Some(if rel.is_empty() { name.clone() } else { format!("{name}/{rel}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_one_name_are_told_apart_by_the_ones_above() {
        let of = |list: &[&str]| names(&list.iter().map(PathBuf::from).collect::<Vec<_>>());
        assert_eq!(of(&["/w/one", "/w/two"]), ["one", "two"]);
        assert_eq!(of(&["/a/src", "/b/src", "/b/lib"]), ["a/src", "b/src", "lib"]);
        // One is the end of the other: as long as it can be.
        assert_eq!(of(&["/src", "/a/src"]), ["/src", "a/src"]);
        assert_eq!(of(&["/w"]), ["w"]);
        assert_eq!(of(&["/"]), ["/"]);
    }

    #[test]
    fn a_path_is_shown_in_the_folder_it_is_in() {
        let folders = [("two".to_owned(), PathBuf::from("/w/two")), ("deep".to_owned(), PathBuf::from("/w/two/x/deep"))];
        let of = |p: &str| shown(Path::new(p), Path::new("/w/one"), &folders);
        assert_eq!(of("/w/one/a/b.rs").as_deref(), Some("a/b.rs"));
        assert_eq!(of("/w/one").as_deref(), Some(""));
        assert_eq!(of("/w/two/a/b.rs").as_deref(), Some("two/a/b.rs"));
        assert_eq!(of("/w/two").as_deref(), Some("two"));
        assert_eq!(of("/w/two/x/deep/c").as_deref(), Some("deep/c"));
        assert_eq!(of("/w/twofold/c"), None);
    }
}
