//! Making the listed languages ready. A grammar is compiled once and kept in a folder of its
//! name: `version`, `parser-<version>-<processor>.<dylib|so>` and its queries. It is made
//! again only when that is gone, is for another processor, or can't be read any more.
//!
//! One that couldn't be made leaves `<name>.failed`, and isn't tried again until it is asked
//! for with `again`, or the app lists another version of it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::PoisonError;

use anyhow::{anyhow, bail, ensure, Context, Result};
use sha2::{Digest, Sha256};

use crate::grammar::Grammar;
use crate::list::Listed;
use crate::{builtin, Languages};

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
        let mut todo: Vec<(&Listed, &str)> = Vec::new();
        for name in names {
            let lang = name.to_ascii_lowercase();
            if builtin::find(&lang).is_some() {
                report(name, State::Ready);
            } else if let Some(listed) = self.list.iter().find(|l| l.is(&lang)) {
                if !todo.iter().any(|(l, _)| l.name == listed.name) {
                    todo.push((listed, name));
                }
            } else {
                report(name, State::Failed { why: "Eshvi has no grammar of this name".into(), before: false });
            }
        }
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..AT_ONCE.min(todo.len()) {
                scope.spawn(|| {
                    while let Some((listed, name)) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let report = |state| report(name, state);
                        // (Those it needs come first, so it is whole once it is ready.)
                        let with = listed.with.iter().filter_map(|w| self.list.iter().find(|l| l.name == *w));
                        let made = with.chain([*listed]).try_for_each(|l| self.ready(l, again, &report));
                        report(made.err().unwrap_or(State::Ready));
                    }
                });
            }
        });
    }

    /// Install the listed version of `names`, or of every installed language, where there is
    /// another one. It takes as long as `want`.
    pub fn update(&self, names: &[String], report: Report) {
        let all: Vec<String> = self.list.iter().filter(|l| self.saved.join(&l.name).is_dir()).map(|l| l.name.clone()).collect();
        for name in if names.is_empty() { &all } else { names } {
            let lang = name.to_ascii_lowercase();
            let Some(listed) = self.list.iter().find(|l| l.is(&lang)) else {
                self.want(std::slice::from_ref(name), false, report);
                continue;
            };
            let folder = self.saved.join(&listed.name);
            let version = std::fs::read_to_string(folder.join("version")).unwrap_or_default();
            let done = if version.trim() == listed.version { self.ready(listed, true, &|s| report(name, s)) } else { self.replace(listed, &folder, &|s| report(name, s)) };
            report(name, done.err().unwrap_or(State::Ready));
        }
    }

    fn replace(&self, listed: &Listed, folder: &Path, report: &dyn Fn(State)) -> Result<(), State> {
        let _making = listed.making.lock().unwrap_or_else(PoisonError::into_inner);
        let grammar = self.install(listed, folder, report).and_then(|()| load(folder, listed)).map_err(|e| State::Failed { why: format!("{e:#}"), before: false })?;
        let _ = std::fs::remove_file(self.saved.join(format!("{}.failed", listed.name)));
        self.keep(&listed.name, std::sync::Arc::new(self.with_own_query(&listed.name, grammar, &|why| report(State::OwnQuery { why }))));
        Ok(())
    }

    /// Remove an installed language. (One that `init.lua` lists is installed again at the next
    /// start.) The error is why it can't be.
    pub fn uninstall(&self, name: &str) -> Result<(), String> {
        let lang = name.to_ascii_lowercase();
        if builtin::find(&lang).is_some() {
            return Err(format!("{name} is part of Eshvi"));
        }
        let folder = self.list.iter().find(|l| l.is(&lang)).map(|l| (l, self.saved.join(&l.name)));
        let Some((listed, folder)) = folder.filter(|(_, f)| f.is_dir()) else { return Err(format!("{name} isn't installed")) };
        let _making = listed.making.lock().unwrap_or_else(PoisonError::into_inner);
        // (What is loaded stays so until nobody uses it.)
        self.loaded.write().unwrap_or_else(PoisonError::into_inner).remove(&listed.name);
        std::fs::remove_dir_all(&folder).map_err(|e| format!("{} can't be removed: {e}", folder.display()))
    }

    /// Load one, installed first if need be. The error is the state to report.
    fn ready(&self, listed: &Listed, again: bool, report: &dyn Fn(State)) -> Result<(), State> {
        let name = &listed.name;
        // (Two may want it at once: Markdown's second grammar can be in the user's list too.)
        let _making = listed.making.lock().unwrap_or_else(PoisonError::into_inner);
        if self.loaded.read().unwrap_or_else(PoisonError::into_inner).contains_key(name) {
            return Ok(());
        }
        let folder = self.saved.join(name);
        let failed = self.saved.join(format!("{name}.failed"));
        let grammar = match load(&folder, listed) {
            Ok(grammar) => grammar,
            Err(e) => {
                log::info!("{name} is to be installed: {e:#}");
                // (Its first line is the version that failed.)
                if let Some((version, why)) = std::fs::read_to_string(&failed).ok().as_deref().and_then(|t| t.split_once('\n')) {
                    if !again && version == listed.version {
                        return Err(State::Failed { why: why.to_owned(), before: true });
                    }
                }
                self.install(listed, &folder, report).and_then(|()| load(&folder, listed)).map_err(|e| {
                    let why = format!("{e:#}");
                    if let Err(e) = std::fs::write(&failed, format!("{}\n{why}", listed.version)) {
                        log::warn!("{}: {e}", failed.display());
                    }
                    State::Failed { why, before: false }
                })?
            }
        };
        let _ = std::fs::remove_file(&failed);
        let grammar = self.with_own_query(name, grammar, &|why| report(State::OwnQuery { why }));
        self.keep(name, std::sync::Arc::new(grammar));
        Ok(())
    }

    fn install(&self, listed: &Listed, folder: &Path, report: &dyn Fn(State)) -> Result<()> {
        // Made beside its place and then moved there whole. (Another Eshvi may be at it too.)
        let new = self.saved.join(format!(".new-{}-{}", listed.name, std::process::id()));
        let _ = std::fs::remove_dir_all(&new);
        std::fs::create_dir_all(new.join("source")).with_context(|| format!("{} can't be made", new.display()))?;
        let made = self.make(listed, &new, report).and_then(|()| {
            let _ = std::fs::remove_dir_all(folder);
            std::fs::rename(&new, folder).with_context(|| format!("{} can't be written", folder.display()))
        });
        let _ = std::fs::remove_dir_all(&new);
        made
    }

    /// Everything a grammar's folder has, in `new`.
    fn make(&self, listed: &Listed, new: &Path, report: &dyn Fn(State)) -> Result<()> {
        let Listed { package, version, .. } = listed;
        tools()?;
        report(State::Downloading);
        let archive = download(&format!("{}/{package}/{package}-{version}.crate", self.from))?;
        let sum: String = Sha256::digest(&archive).iter().map(|b| format!("{b:02x}")).collect();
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
        std::fs::write(new.join("highlights.scm"), highlights.join("\n"))?;
        std::fs::write(new.join("injections.scm"), listed.injections.iter().map(text).collect::<Result<Vec<_>>>()?.join("\n"))?;
        report(State::Compiling);
        compile(&root.join(&listed.dir).join("src"), &library(new, version))?;
        std::fs::write(new.join("version"), version)?;
        // (32 MB for some, and of no more use.)
        std::fs::remove_dir_all(&source)?;
        Ok(())
    }
}

/// The library in a grammar's folder. Its name has the version, as a system may give a library
/// it has loaded once for another one at the same path.
fn library(folder: &Path, version: &str) -> PathBuf {
    folder.join(format!("parser-{version}-{}.{}", std::env::consts::ARCH, std::env::consts::DLL_EXTENSION))
}

/// The saved grammar: of the version that is there, not only the listed one, so that a new
/// Eshvi doesn't compile all of them again.
fn load(folder: &Path, listed: &Listed) -> Result<Grammar> {
    let text = |name: &str| std::fs::read_to_string(folder.join(name)).with_context(|| format!("no {}", folder.join(name).display()));
    let library = library(folder, text("version")?.trim());
    ensure!(library.is_file(), "no {}", library.display());
    Grammar::load(&library, &listed.symbol(), &text("highlights.scm")?, &text("injections.scm")?)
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
