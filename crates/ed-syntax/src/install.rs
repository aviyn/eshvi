//! Making languages ready. A grammar is compiled once and kept in a folder of its
//! name: `version`, `symbol`, `parser-<version>-<processor>.<dylib|so>` and its queries. It is
//! made again only when that is gone, is for another processor, or can't be read any more, or
//! when the settings say another place for it.
//!
//! One that couldn't be made leaves `<name>.failed`, and isn't tried again until it is asked
//! for with `again`, or the app lists another version of it. One that crashed the app leaves
//! `<name>.crashed`, and isn't loaded until it is asked for that way.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{anyhow, bail, ensure, Context, Result};

use crate::added::{hash, is_name, Place, Source};
use crate::grammar::Grammar;
use crate::list::Listed;
use crate::{builtin, Languages, Origin};

/// How far a language is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Downloading,
    Compiling,
    Ready,
    /// It isn't there, and why.
    Failed {
        why: String,
        /// It failed at an earlier start, which said so then; nothing was tried now.
        before: bool,
    },
    /// The user's own query for it doesn't work; the grammar's is used.
    OwnQuery { why: String },
}

/// How many are made at a time.
const AT_ONCE: usize = 4;

/// The largest archive that is taken (the largest listed is under 3 MB).
const LARGEST: &str = "50000000";

type Report<'a> = &'a (dyn Fn(&str, State) + Sync);

impl Languages {
    /// Make `names` ready to use: load those that are here, install the others. It takes as
    /// long as that takes, so not on the GUI's thread; `report` hears of each step, by the
    /// names given. `again`: also those that failed before.
    pub fn want(&self, names: &[String], again: bool, report: Report) {
        let mut todo: Vec<(String, &str)> = Vec::new();
        for given in names {
            let name = self.name(given);
            match name.as_deref().map(|n| self.origin(n)) {
                Some(Some(Origin::Builtin(builtin))) => {
                    if !self.loaded().contains_key(builtin.name) {
                        self.load_builtin(builtin, &|why| report(given, State::OwnQuery { why }));
                    }
                    report(given, State::Ready);
                }
                Some(Some(_)) => {
                    let name = name.expect("it has a grammar");
                    if !todo.iter().any(|(n, _)| *n == name) {
                        todo.push((name, given));
                    }
                }
                Some(None) => report(given, failed("the settings add it without a grammar")),
                None => report(given, failed("Eshvi has no grammar of this name")),
            }
        }
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..AT_ONCE.min(todo.len()) {
                scope.spawn(|| {
                    while let Some((name, given)) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let report = |state| report(given, state);
                        // (Those it needs come first, so it is whole once it is ready.)
                        let with = match self.origin(name) {
                            Some(Origin::Listed(l)) => l.with.clone(),
                            _ => Vec::new(),
                        };
                        let made = guard::job("making a language ready", || with.iter().chain([name]).try_for_each(|l| self.ready(l, again, false, &report)));
                        let made = made.unwrap_or_else(|| Err(failed("something went wrong in Eshvi itself")));
                        report(made.err().unwrap_or(State::Ready));
                    }
                });
            }
        });
    }

    /// Install what there is now of `names`, or of every installed language, where that is
    /// another version. It takes as long as `want`.
    pub fn update(&self, names: &[String], report: Report) {
        let mut all: Vec<String> = self.list.iter().map(|l| l.name.clone()).chain(self.added().iter().map(|a| a.name.clone())).collect();
        all.retain(|n| self.saved.join(n).is_dir());
        all.sort();
        all.dedup();
        for given in if names.is_empty() { &all } else { names } {
            let name = self.name(given).unwrap_or_default();
            let there = version(&self.saved.join(&name)).unwrap_or_default();
            let new = match self.origin(&name) {
                Some(Origin::Listed(listed)) => there != listed.version,
                Some(Origin::Own(source)) => source.moves() || !Origin::Own(source).fits(&there),
                _ => {
                    self.want(std::slice::from_ref(given), false, report);
                    continue;
                }
            };
            let report = |state| report(given, state);
            report(self.ready(&name, true, new, &report).err().unwrap_or(State::Ready));
        }
    }

    /// Remove an installed language. (One that the settings list is installed again at the next
    /// start.) The error is why it can't be.
    pub fn uninstall(&self, given: &str) -> Result<(), String> {
        let name = self.name(given).unwrap_or_default();
        if let Some(Origin::Builtin(_)) = self.origin(&name) {
            return Err(format!("{given} is part of Eshvi"));
        }
        let folder = self.saved.join(&name);
        if name.is_empty() || !folder.is_dir() {
            return Err(format!("{given} isn't installed"));
        }
        let making = self.making(&name);
        let _making = making.lock().unwrap_or_else(PoisonError::into_inner);
        // (What is loaded stays so until nobody uses it.)
        self.forget(&name);
        std::fs::remove_dir_all(&folder).map_err(|e| format!("{} can't be removed: {e}", folder.display()))
    }

    /// The app crashed in the grammar called `name`: it stays off until it is asked for with
    /// `again`. `false`: it is part of the app, or nobody knows it.
    pub fn turn_off(&self, name: &str) -> bool {
        is_name(name) && builtin::find(name).is_none() && self.saved.join(name).is_dir() && std::fs::write(self.crashed(name), "").is_ok()
    }

    fn crashed(&self, name: &str) -> PathBuf {
        self.saved.join(format!("{name}.crashed"))
    }

    fn making(&self, name: &str) -> Arc<Mutex<()>> {
        self.making.lock().unwrap_or_else(PoisonError::into_inner).entry(name.to_owned()).or_default().clone()
    }

    /// Load one, installed first if need be, or in any case with `new`. The error is the state
    /// to report.
    fn ready(&self, name: &str, again: bool, new: bool, report: &dyn Fn(State)) -> Result<(), State> {
        // (Two may want it at once: Markdown's second grammar can be in the user's list too.)
        let making = self.making(name);
        let _making = making.lock().unwrap_or_else(PoisonError::into_inner);
        // (While it waited, the settings may say something else by now.)
        let Some(origin) = self.origin(name).filter(|o| !matches!(o, Origin::Builtin(_))) else { return Ok(()) };
        if !new && self.loaded().contains_key(name) {
            return Ok(());
        }
        let crashed = self.crashed(name);
        if crashed.exists() {
            if !again {
                return Err(State::Failed { why: format!("Eshvi crashed in its grammar (:TSInstall {name} tries it again)"), before: true });
            }
            let _ = std::fs::remove_file(&crashed);
        }
        let folder = self.saved.join(name);
        let mark = self.saved.join(format!("{name}.failed"));
        let there = if new { Err(anyhow!("another version is wanted")) } else { self.load(name, &folder, &origin) };
        let (version, grammar) = match there {
            Ok(there) => there,
            Err(e) => {
                log::info!("{name} is to be installed: {e:#}");
                let wanted = match &origin {
                    Origin::Listed(listed) => listed.version.clone(),
                    Origin::Own(source) => source.version(),
                    Origin::Builtin(_) => String::new(),
                };
                // (Its first line is the version that failed. What is wrong in a folder of the
                // user's can have been put right.)
                let once = !matches!(&origin, Origin::Own(Source { place: Place::Folder(_), .. }));
                if let Some((version, why)) = std::fs::read_to_string(&mark).ok().as_deref().and_then(|t| t.split_once('\n')) {
                    if once && !again && version == wanted {
                        return Err(State::Failed { why: why.to_owned(), before: true });
                    }
                }
                self.install(name, &origin, &folder, report).and_then(|()| self.load(name, &folder, &origin)).map_err(|e| {
                    let why = format!("{e:#}");
                    // (What was there before is still there.)
                    if !new {
                        if let Err(e) = std::fs::write(&mark, format!("{wanted}\n{why}")) {
                            log::warn!("{}: {e}", mark.display());
                        }
                    }
                    State::Failed { why, before: false }
                })?
            }
        };
        let _ = std::fs::remove_file(&mark);
        let grammar = self.with_own_queries(name, grammar, &|why| report(State::OwnQuery { why }));
        self.keep(name, &version, grammar);
        self.changed();
        Ok(())
    }

    fn install(&self, name: &str, origin: &Origin, folder: &Path, report: &dyn Fn(State)) -> Result<()> {
        // Made beside its place and then moved there whole. (Another Eshvi may be at it too.)
        let new = self.saved.join(format!(".new-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(new.join("source")).with_context(|| format!("{} can't be made", new.display()))?;
        let made = match origin {
            Origin::Listed(listed) => self.make(listed, &new, report),
            Origin::Own(source) => self.make_own(name, source, &new, report),
            Origin::Builtin(_) => Ok(()),
        };
        let made = made.and_then(|()| {
            // (32 MB for some, and of no more use.)
            std::fs::remove_dir_all(new.join("source"))?;
            put(&new, folder).with_context(|| format!("{} can't be written", folder.display()))
        });
        let _ = std::fs::remove_dir_all(&new);
        made
    }

    /// Everything a listed grammar's folder has, in `new`.
    fn make(&self, listed: &Listed, new: &Path, report: &dyn Fn(State)) -> Result<()> {
        let Listed { package, version, .. } = listed;
        tools()?;
        report(State::Downloading);
        let archive = download(&format!("{}/{package}/{package}-{version}.crate", self.from))?;
        let sum = hash(&archive);
        ensure!(sum == listed.sha256, "the download of {package} {version} isn't what it should be (its checksum is {sum})");
        let source = new.join("source");
        // (`unpack` writes nothing outside of its folder.)
        tar::Archive::new(flate2::read::GzDecoder::new(&archive[..])).unpack(&source).context("the archive can't be unpacked")?;
        let root = source.join(format!("{package}-{version}"));
        let text = |path: &String| std::fs::read_to_string(root.join(path)).with_context(|| format!("{package} has no {path}"));
        let highlights = listed.highlights.iter().map(|q| match q.strip_prefix('@') {
            Some(other) => builtin::query(other).map(str::to_owned).ok_or_else(|| anyhow!("there is no query of {other}")),
            None => text(q),
        });
        let highlights: Vec<String> = highlights.chain([Ok(listed.extra.clone())]).collect::<Result<_>>()?;
        let injections = listed.injections.iter().map(text).collect::<Result<Vec<_>>>()?;
        report(State::Compiling);
        compile(&root.join(&listed.dir).join("src"), &library(new, version))?;
        write(new, version, &listed.symbol(), &highlights.join("\n"), &injections.join("\n"))
    }

    /// The same for one that the user added.
    fn make_own(&self, name: &str, source: &Source, new: &Path, report: &dyn Fn(State)) -> Result<()> {
        tools()?;
        let root = match &source.place {
            Place::Git { url, revision } => {
                report(State::Downloading);
                let to = new.join("source");
                fetch(url, revision, &to)?;
                to
            }
            Place::Folder(path) => {
                ensure!(path.is_dir(), "there is no folder {}", path.display());
                path.clone()
            }
        };
        let dir = root.join(&source.dir);
        let parser = std::fs::read(dir.join("src/parser.c")).map_err(|_| anyhow!("its grammar has no src/parser.c (`tree-sitter generate` makes one; if it is in another folder, name that with dir)"))?;
        let symbol = symbol(&parser).context("its src/parser.c isn't a tree-sitter parser")?;
        let short = symbol.trim_start_matches("tree_sitter_");
        // (Where most have them, and where editors do that keep those of many languages.)
        let places = [dir.join("queries"), dir.join("queries").join(short), root.join("queries"), root.join("queries").join(short)];
        let query = |file: &str| places.iter().find_map(|p| std::fs::read_to_string(p.join(file)).ok());
        let own = self.own.join(name).join("highlights.scm");
        let highlights = query("highlights.scm");
        ensure!(highlights.is_some() || own.is_file(), "its grammar has no queries/highlights.scm, and neither is there one of yours: {}", own.display());
        let scanner = std::fs::read(dir.join("src/scanner.c")).unwrap_or_default();
        let version = format!("{}.{}", source.version(), &hash(&[parser, scanner].concat())[..12]);
        report(State::Compiling);
        compile(&dir.join("src"), &library(new, &version))?;
        write(new, &version, &symbol, &highlights.unwrap_or_default(), &query("injections.scm").unwrap_or_default())
    }

    /// The saved grammar and its version, if it is from `origin`.
    fn load(&self, name: &str, folder: &Path, origin: &Origin) -> Result<(String, Grammar)> {
        let text = |name: &str| std::fs::read_to_string(folder.join(name)).with_context(|| format!("no {}", folder.join(name).display()));
        let version = version(folder)?;
        ensure!(origin.fits(&version), "{version} is there, which is from elsewhere");
        let library = library(folder, &version);
        ensure!(library.is_file(), "no {}", library.display());
        // (Those that an earlier Eshvi installed have no file for it.)
        let symbol = match origin {
            Origin::Listed(listed) => listed.symbol(),
            _ => text("symbol")?.trim().to_owned(),
        };
        let grammar = Grammar::load(name, &library, &symbol, &text("highlights.scm")?, &text("injections.scm")?, &self.aliases(name))?;
        Ok((version, grammar))
    }
}

/// `new` in the place of `folder`, which is there until it is and stays if it can't be.
fn put(new: &Path, folder: &Path) -> std::io::Result<()> {
    let old = new.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    let had = std::fs::rename(folder, &old).is_ok();
    let done = std::fs::rename(new, folder);
    if done.is_err() && had {
        std::fs::rename(&old, folder)?;
    }
    let _ = std::fs::remove_dir_all(&old);
    done
}

fn failed(why: &str) -> State {
    State::Failed { why: why.to_owned(), before: false }
}

fn version(folder: &Path) -> Result<String> {
    let file = folder.join("version");
    Ok(std::fs::read_to_string(&file).with_context(|| format!("no {}", file.display()))?.trim().to_owned())
}

/// What a grammar's folder has beside its library.
fn write(folder: &Path, version: &str, symbol: &str, highlights: &str, injections: &str) -> Result<()> {
    for (name, text) in [("version", version), ("symbol", symbol), ("highlights.scm", highlights), ("injections.scm", injections)] {
        std::fs::write(folder.join(name), text)?;
    }
    Ok(())
}

/// The function in a generated parser that gives the grammar.
fn symbol(parser: &[u8]) -> Option<String> {
    let start = b"TSLanguage *tree_sitter_";
    // (It is at the end, after all the tables.)
    let at = parser.windows(start.len()).rposition(|w| w == start)? + b"TSLanguage *".len();
    let name: String = parser[at..].iter().map(|b| *b as char).take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    Some(name)
}

/// The library in a grammar's folder. Its name has the version, as a system may give a library
/// it has loaded once for another one at the same path.
fn library(folder: &Path, version: &str) -> PathBuf {
    folder.join(format!("parser-{version}-{}.{}", std::env::consts::ARCH, std::env::consts::DLL_EXTENSION))
}

/// Get one commit of a repository.
fn fetch(url: &str, revision: &str, to: &Path) -> Result<()> {
    // (They would be options.)
    ensure!(!url.starts_with('-') && !revision.starts_with('-'), "{url} at {revision} isn't a repository and a commit");
    let git = |args: &[&str]| -> Result<()> {
        let mut git = Command::new("git");
        // (Whoever started Eshvi may have been working in another repository.)
        for variable in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            git.env_remove(variable);
        }
        let out = git
            .env("GIT_TERMINAL_PROMPT", "0")
            .arg("-C")
            .arg(to)
            .args(["-c", "http.lowSpeedLimit=1000", "-c", "http.lowSpeedTime=60"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { anyhow!("it needs `git` for the download") } else { e.into() })?;
        ensure!(out.status.success(), "{}", last_lines(&out.stderr));
        Ok(())
    };
    git(&["init", "--quiet"])?;
    // A whole commit id, a tag or a branch can be had alone. For the first digits of an id,
    // only all there is has it.
    if git(&["fetch", "--quiet", "--depth", "1", "--", url, revision]).is_ok() {
        return git(&["checkout", "--quiet", "--detach", "FETCH_HEAD"]);
    }
    git(&["fetch", "--quiet", "--tags", "--", url, "+refs/heads/*:refs/remotes/origin/*"]).with_context(|| format!("{url} can't be downloaded"))?;
    git(&["checkout", "--quiet", "--detach", revision, "--"]).map_err(|_| anyhow!("{url} has no commit {revision}"))
}

/// Whether there is a C compiler. (On a Mac without Apple's tools, `cc` is there all the same,
/// and only opens a window that offers to install them.)
fn tools() -> Result<()> {
    if cfg!(target_os = "macos") {
        let there = Command::new("xcode-select").arg("-p").stdin(Stdio::null()).output().is_ok_and(|o| o.status.success());
        ensure!(there, "it needs a C compiler. Apple's comes with `xcode-select --install`");
    }
    Ok(())
}

fn download(url: &str) -> Result<Vec<u8>> {
    let scheme = url.split_once("://").map_or("https", |(s, _)| s);
    let out = Command::new("curl")
        .args(["--fail", "--location", "--silent", "--show-error", "--user-agent", "eshvi"])
        .args(["--connect-timeout", "20", "--max-time", "300", "--max-filesize", LARGEST])
        .args(["--proto", &format!("={scheme}"), "--url", url])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { anyhow!("it needs `curl` for the download") } else { e.into() })?;
    ensure!(out.status.success(), "{url} can't be downloaded: {}", last_lines(&out.stderr));
    Ok(out.stdout)
}

/// A grammar's C into a library.
fn compile(source: &Path, library: &Path) -> Result<()> {
    if source.join("scanner.cc").exists() {
        bail!("its scanner is C++, which Eshvi doesn't compile");
    }
    let mut cc = Command::new("cc");
    cc.args(["-O2", "-std=c11", "-fPIC", "-shared", "-w", "-I"]).arg(source).arg("-o").arg(library).arg(source.join("parser.c"));
    let scanner = source.join("scanner.c");
    if scanner.exists() {
        cc.arg(scanner);
    }
    let out = cc
        .stdin(Stdio::null())
        .output()
        .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { anyhow!("it needs a C compiler (`cc`)") } else { e.into() })?;
    ensure!(out.status.success(), "it can't be compiled: {}", last_lines(&out.stderr));
    Ok(())
}

/// The end of what a program said about its failure.
fn last_lines(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_one_stays_when_the_new_one_cant_be_put_there() {
        let dir = std::env::temp_dir().join(format!("eshvi-put-{}", std::process::id()));
        let (new, folder) = (dir.join(".new-notes-1"), dir.join("notes"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("version"), "1").unwrap();
        assert!(put(&new, &folder).is_err(), "there is no new one");
        assert_eq!(std::fs::read_to_string(folder.join("version")).unwrap(), "1");
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("version"), "2").unwrap();
        put(&new, &folder).unwrap();
        assert_eq!(std::fs::read_to_string(folder.join("version")).unwrap(), "2");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing is left beside it");
        let _ = std::fs::remove_dir_all(dir);
    }
}
