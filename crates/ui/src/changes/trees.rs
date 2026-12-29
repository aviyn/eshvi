//! Git trees with some of their files changed: all of them at once, however many there are. An
//! index for each took four processes a tree, and there is a tree for each of an agent's turns.
//!
//! The folders above the files are read level by level (one `git cat-file` a level) and written
//! the same way back up (one `git mktree` a level).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use super::git::{git_stdin, Entry};

const TREE: &str = "40000";

/// What a folder has: by name, the mode and the object.
type Folder = BTreeMap<Vec<u8>, Entry>;

/// Each of `trees` with every path as `entry` says (none: gone).
pub fn trees_with(top: &Path, trees: &[&str], entries: &[(&str, Option<&Entry>)]) -> Option<Vec<String>> {
    let roots: Vec<&str> = trees.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
    // The folders that something is changed in, and those above them, by how deep they are.
    let mut levels: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::from([(0, BTreeSet::from([""]))]);
    for (path, _) in entries {
        for (depth, (slash, _)) in path.match_indices('/').enumerate() {
            levels.entry(depth + 1).or_default().insert(&path[..slash]);
        }
    }
    let mut folders: HashMap<(usize, &str), Folder> = HashMap::new();
    for dirs in levels.values() {
        let mut ids = Vec::new();
        for (root, id) in roots.iter().enumerate() {
            for dir in dirs {
                let id = if dir.is_empty() {
                    (*id).to_owned()
                } else {
                    let (above, name) = split(dir);
                    match folders[&(root, above)].get(name.as_bytes()) {
                        Some((mode, id)) if mode == TREE => id.clone(),
                        // (It isn't there, or is a file.)
                        _ => {
                            folders.insert((root, dir), Folder::new());
                            continue;
                        }
                    }
                };
                ids.push(((root, *dir), id));
            }
        }
        let known = read(top, ids.iter().map(|(_, id)| id.as_str()).collect())?;
        for (at, id) in ids {
            folders.insert(at, known.get(&id)?.clone());
        }
    }
    let mut changed: BTreeSet<(usize, &str)> = BTreeSet::new();
    for root in 0..roots.len() {
        for (path, entry) in entries {
            let (dir, name) = split(path);
            let folder = folders.get_mut(&(root, dir))?;
            let before = folder.get(name.as_bytes());
            // (A folder of that name isn't the file.)
            if before == *entry || (entry.is_none() && before.is_some_and(|(mode, _)| mode == TREE)) {
                continue;
            }
            match entry {
                Some(entry) => drop(folder.insert(name.as_bytes().to_vec(), (*entry).clone())),
                None => drop(folder.remove(name.as_bytes())),
            }
            changed.insert((root, dir));
        }
    }
    let mut done: Vec<String> = roots.iter().map(|r| (*r).to_owned()).collect();
    for dirs in levels.values().rev() {
        let written: Vec<(usize, &str)> = (0..roots.len()).flat_map(|root| dirs.iter().map(move |d| (root, *d))).filter(|at| changed.contains(at)).collect();
        let ids = write(top, written.iter().map(|at| &folders[at]).collect())?;
        for ((root, dir), id) in written.into_iter().zip(ids) {
            if dir.is_empty() {
                done[root] = id;
                continue;
            }
            // (Git has no empty folders.)
            let gone = folders[&(root, dir)].is_empty();
            let (above, name) = split(dir);
            let folder = folders.get_mut(&(root, above))?;
            if gone {
                // (A file in its place stays.)
                if folder.get(name.as_bytes()).is_some_and(|(mode, _)| mode == TREE) {
                    folder.remove(name.as_bytes());
                }
            } else {
                folder.insert(name.as_bytes().to_vec(), (TREE.to_owned(), id));
            }
            changed.insert((root, above));
        }
    }
    trees.iter().map(|t| Some(done[roots.iter().position(|r| r == t)?].clone())).collect()
}

/// The folder of a path (`""`: the top one) and its name there.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn read(top: &Path, ids: BTreeSet<&str>) -> Option<HashMap<String, Folder>> {
    if ids.is_empty() {
        return Some(HashMap::new());
    }
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    let out = git_stdin(top, None, &["cat-file", "--batch"], input.as_bytes())?;
    let mut rest = &out[..];
    let mut found = HashMap::new();
    for id in ids {
        // "<id> tree <size>\n", as many bytes, "\n"
        let end = rest.iter().position(|b| *b == b'\n')?;
        let size: usize = std::str::from_utf8(&rest[..end]).ok()?.strip_prefix(id)?.strip_prefix(" tree ")?.parse().ok()?;
        let body = rest.get(end + 1..end + 1 + size)?;
        found.insert(id.to_owned(), folder(body, id.len() / 2)?);
        rest = rest.get(end + size + 2..)?;
    }
    Some(found)
}

/// A tree as git keeps it: "<mode> <name>\0" and the `width` bytes of an object's name, again
/// and again.
fn folder(mut body: &[u8], width: usize) -> Option<Folder> {
    let mut folder = Folder::new();
    while !body.is_empty() {
        let space = body.iter().position(|b| *b == b' ')?;
        let end = body.iter().position(|b| *b == 0)?;
        let id = body.get(end + 1..end + 1 + width)?.iter().map(|b| format!("{b:02x}")).collect();
        folder.insert(body.get(space + 1..end)?.to_vec(), (String::from_utf8(body[..space].to_vec()).ok()?, id));
        body = &body[end + 1 + width..];
    }
    Some(folder)
}

fn write(top: &Path, folders: Vec<&Folder>) -> Option<Vec<String>> {
    if folders.is_empty() {
        return Some(Vec::new());
    }
    let mut input = Vec::new();
    for folder in &folders {
        for (name, (mode, id)) in *folder {
            let kind = match mode.as_str() {
                TREE => "tree",
                "160000" => "commit",
                _ => "blob",
            };
            input.extend_from_slice(format!("{mode} {kind} {id}\t").as_bytes());
            input.extend_from_slice(name);
            input.push(0);
        }
        input.push(0);
    }
    // (A submodule's commit isn't in this repository.)
    let out = git_stdin(top, None, &["mktree", "--batch", "--missing", "-z"], &input)?;
    let ids: Vec<String> = String::from_utf8(out).ok()?.lines().map(str::to_owned).collect();
    (ids.len() == folders.len()).then_some(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::git::{entries_in, git_text};
    use crate::diff_view::testing::Repo;

    fn files(repo: &Repo, tree: &str) -> Vec<String> {
        git_text(&repo.dir, &["ls-tree", "-r", "--format=%(objectmode) %(path)", tree]).unwrap().lines().map(str::to_owned).collect()
    }

    #[test]
    fn files_are_set_and_removed_in_all_trees() {
        let repo = Repo::new("trees");
        let tree = |what: &str| {
            repo.commit(what);
            git_text(&repo.dir, &["rev-parse", "HEAD^{tree}"]).unwrap()
        };
        repo.write("top.txt", "1\n");
        repo.write("a/b/deep.txt", "1\n");
        repo.write("a/b/other é.txt", "1\n");
        repo.write("a.b", "sorts between\n");
        let first = tree("first");
        repo.write("a/b/deep.txt", "2\n");
        repo.write("only/here.txt", "1\n");
        let second = tree("second");
        repo.write("a/b/deep.txt", "3\n");
        repo.write("new/folder/file.txt", "1\n");
        std::fs::remove_file(repo.dir.join("only/here.txt")).unwrap();
        std::fs::remove_file(repo.dir.join("top.txt")).unwrap();
        let now = tree("now");
        let paths = ["a/b/deep.txt", "new/folder/file.txt", "only/here.txt", "top.txt"].map(str::to_owned);
        let want = entries_in(&repo.dir, &now, &paths).unwrap();
        let entries: Vec<(&str, Option<&Entry>)> = paths.iter().map(|p| (p.as_str(), want.get(p))).collect();
        let made = trees_with(&repo.dir, &[&first, &second, &first, &now], &entries).unwrap();
        assert_eq!(made, [&now, &now, &now, &now].map(String::clone), "{:?}", files(&repo, &made[0]));
        // One file alone, and the last one of all.
        let one = trees_with(&repo.dir, &[&first], &entries[..1]).unwrap();
        assert_eq!(files(&repo, &one[0]).len(), 4);
        let all = ["top.txt", "a/b/deep.txt", "a/b/other é.txt", "a.b"].map(|p| (p, None));
        let none = trees_with(&repo.dir, &[&first], &all).unwrap();
        assert_eq!(files(&repo, &none[0]), [""; 0]);
        // A file where a folder was, and the other way round.
        let blob = want["a/b/deep.txt"].clone();
        let swapped = trees_with(&repo.dir, &[&first], &[("a/b", Some(&blob)), ("top.txt/in", Some(&blob))]).unwrap();
        assert_eq!(files(&repo, &swapped[0]), ["100644 a.b", "100644 a/b", "100644 top.txt/in"]);
        // Not a file: it stays.
        assert_eq!(trees_with(&repo.dir, &[&first], &[("a", None), ("no/such", None)]).unwrap(), std::slice::from_ref(&first));
    }

    #[test]
    fn a_submodule_stays() {
        let repo = Repo::new("trees-sub");
        repo.write("a.txt", "1\n");
        repo.commit("first");
        let head = git_text(&repo.dir, &["rev-parse", "HEAD"]).unwrap();
        let sub = ("160000".to_owned(), "1".repeat(head.len()));
        let tree = git_text(&repo.dir, &["rev-parse", "HEAD^{tree}"]).unwrap();
        let with = trees_with(&repo.dir, &[&tree], &[("sub", Some(&sub))]).unwrap();
        let without = trees_with(&repo.dir, &[&with[0]], &[("a.txt", None)]).unwrap();
        assert_eq!(files(&repo, &without[0]), ["160000 sub"]);
    }
}
