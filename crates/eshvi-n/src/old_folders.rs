//! Eshvi-n was called Eshvi until 2026-12-26 and kept its things in `eshvi` folders, which now
//! belong to another app. It doesn't move them by itself: at start it says what to run
//! (`note`), and `eshvi-n --move-old-folders` moves them (`main`).
//!
//! That the `eshvi` folders exist says nothing (the new app has the same ones): what tells is
//! Neovim's folder in one of them, or settings with no `init.lua` beside them. Only what is known
//! to be Eshvi-n's is moved, so anything else stays where it is.

use std::io;
use std::path::{Path, PathBuf};

/// `eshvi-n --move-old-folders`.
pub const FLAG: &str = "--move-old-folders";

const OLD: &str = "eshvi";
const NEW: &str = "eshvi-n";

/// Where the folders are.
struct Bases {
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
}

impl Bases {
    fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let xdg = |var: &str, default: &str| std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(default));
        Some(Self {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            data: xdg("XDG_DATA_HOME", ".local/share"),
            state: xdg("XDG_STATE_HOME", ".local/state"),
            cache: xdg("XDG_CACHE_HOME", ".cache"),
            home,
        })
    }

    /// Each folder and what in it is Eshvi-n's. The settings come last: with them moved there is
    /// nothing more to say at start, so a move that stopped half way can be run again.
    fn all(&self) -> [(&Path, &'static [&'static str]); 4] {
        [
            (&self.data, &["nvim"]),
            (&self.state, &["nvim", "sessions", "bookmarks.json", "windows.json"]),
            (&self.cache, &["nvim", "agent"]),
            (&self.config, &["nvim", "config.toml"]),
        ]
    }

    fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// Whether the `eshvi` folders are the ones Eshvi-n had.
    fn old_ones(&self) -> bool {
        let config = self.config.join(OLD);
        [&self.config, &self.data, &self.state].iter().any(|b| there(&b.join(OLD).join("nvim"))) || (there(&config.join("config.toml")) && !there(&config.join("init.lua")))
    }

    /// Eshvi-n's own settings, when there are some.
    fn new_settings(&self) -> Option<PathBuf> {
        ["nvim", "config.toml"].iter().map(|n| self.config.join(NEW).join(n)).find(|p| there(p))
    }
}

/// Whether there is something at `path`, be it a link to nowhere.
fn there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// What to tell the user at start: only with old folders there and no settings of Eshvi-n's own.
pub fn note() -> Option<String> {
    let program = std::env::current_exe().ok()?;
    note_in(&Bases::from_env()?, &program)
}

fn note_in(bases: &Bases, program: &Path) -> Option<String> {
    if bases.new_settings().is_some() || !bases.old_ones() {
        return None;
    }
    let program = program.display().to_string().replace('\'', "'\\''");
    Some(format!(
        "Eshvi is now called Eshvi-n. Your settings, Neovim config, plugins and sessions are still in the old \"eshvi\" folders. To keep them, quit Eshvi-n and run this in a terminal:\n\n'{program}' {FLAG}"
    ))
}

/// Move the folders and say what was done; the exit status.
pub fn main() -> i32 {
    let Some(bases) = Bases::from_env() else {
        eprintln!("eshvi-n: HOME isn't set");
        return 1;
    };
    match move_all(&bases, &mut |line| println!("{line}")) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("eshvi-n: {e}");
            1
        }
    }
}

fn move_all(bases: &Bases, say: &mut dyn FnMut(String)) -> Result<(), String> {
    if !bases.old_ones() {
        // (A move that stopped before the links were done.)
        relink_all(bases, say)?;
        say("No old Eshvi folders to move.".into());
        return Ok(());
    }
    if let Some(p) = bases.new_settings() {
        return Err(format!("nothing was moved: {} is there already. Move it away to use the old settings", bases.show(&p)));
    }
    for name in [OLD, NEW] {
        if running(&bases.state.join(name).join("run")) {
            return Err("nothing was moved: Eshvi is running. Quit it and run this again".into());
        }
    }
    for (base, names) in bases.all() {
        let (old, new) = (base.join(OLD), base.join(NEW));
        let failed = |e: io::Error| format!("{} was not moved: {e}", bases.show(&old));
        // A link to a folder kept elsewhere (dotfiles): the link moves, not what is in the folder.
        if old.is_symlink() {
            if there(&new) {
                return Err(format!("{} is a link and {} is there already: move it yourself", bases.show(&old), bases.show(&new)));
            }
            std::fs::rename(&old, &new).map_err(failed)?;
            say(format!("Moved {} to {}", bases.show(&old), bases.show(&new)));
            continue;
        }
        for name in names {
            let (from, to) = (old.join(name), new.join(name));
            if !there(&from) {
                continue;
            }
            std::fs::create_dir_all(&new).map_err(failed)?;
            // (Made by an Eshvi-n that was started before the move.)
            if there(&to) {
                let aside = free_name(&to);
                std::fs::rename(&to, &aside).map_err(failed)?;
                say(format!("Kept what was in {} as {}", bases.show(&to), bases.show(&aside)));
            }
            std::fs::rename(&from, &to).map_err(failed)?;
            say(format!("Moved {} to {}", bases.show(&from), bases.show(&to)));
        }
        // The locks of Eshvis that are gone, and the folder when nothing else is in it.
        if *base == *bases.state {
            let _ = std::fs::remove_dir_all(old.join("run"));
        }
        let _ = std::fs::remove_dir(&old);
    }
    relink_all(bases, say)?;
    // lazy.nvim's list of the plugins' own specs, by folder. It makes it again when it's gone.
    let _ = std::fs::remove_file(bases.state.join(NEW).join("nvim/lazy/pkg-cache.lua"));
    let mason = bases.data.join(NEW).join("nvim/mason/packages");
    if std::fs::read_dir(mason).is_ok_and(|mut d| d.next().is_some()) {
        say("Tools that Mason installed may have the old folder written in them: if one doesn't start, install it again with :MasonInstall".into());
    }
    Ok(())
}

/// Whether an Eshvi of the folder `run` (`join.rs`) holds its lock.
fn running(run: &Path) -> bool {
    std::fs::read_dir(run).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "lock")).any(|p| {
        let Ok(lock) = std::fs::File::options().write(true).open(&p) else { return false };
        matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock))
    })
}

fn free_name(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    (1..)
        .map(|n| path.with_file_name(if n == 1 { format!("{name}.before-move") } else { format!("{name}.before-move-{n}") }))
        .find(|p| !there(p))
        .unwrap()
}

/// Links in the moved folders that name an old one (nvim-treesitter's queries do) name the new one.
fn relink_all(bases: &Bases, say: &mut dyn FnMut(String)) -> Result<(), String> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (base, _) in bases.all() {
        moved.push((base.join(OLD), base.join(NEW)));
        if let Some(real) = base.canonicalize().ok().filter(|r| r != base) {
            moved.push((real.join(OLD), real.join(NEW)));
        }
    }
    let mut count = 0;
    for (base, _) in bases.all() {
        relink(&base.join(NEW), &moved, &mut count).map_err(|e| format!("the links in {} were not all changed: {e}. Run this again", bases.show(&base.join(NEW))))?;
    }
    if count > 0 {
        say(format!("Changed {count} links that named the old folders"));
    }
    Ok(())
}

fn relink(dir: &Path, moved: &[(PathBuf, PathBuf)], count: &mut usize) -> io::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let (path, kind) = (entry.path(), entry.file_type()?);
        if kind.is_dir() {
            relink(&path, moved, count)?;
        } else if kind.is_symlink() {
            let target = std::fs::read_link(&path)?;
            let Some(target) = moved.iter().find_map(|(old, new)| target.strip_prefix(old).ok().map(|rest| new.join(rest))) else { continue };
            // (Only to what did move.)
            if !there(&target) {
                continue;
            }
            // Made aside and renamed over it: the link is never missing.
            let aside = free_name(&path);
            symlink(&target, &aside)?;
            std::fs::rename(&aside, &path)?;
            *count += 1;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Home(Bases);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("eshvi-old-folders-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            let b = Bases { config: home.join(".config"), data: home.join(".local/share"), state: home.join(".local/state"), cache: home.join(".cache"), home };
            for (base, _) in b.all() {
                std::fs::create_dir_all(base).unwrap();
            }
            Self(b)
        }

        /// As Eshvi 0.1.30 left them.
        fn with_old(name: &str) -> Self {
            let h = Self::new(name);
            h.write(".config/eshvi/config.toml", "old");
            h.write(".config/eshvi/nvim/init.lua", "old");
            h.write(".local/share/eshvi/nvim/lazy/ts/queries/rust/a.scm", "q");
            std::fs::create_dir_all(h.at(".local/share/eshvi/nvim/site/queries")).unwrap();
            symlink(&h.at(".local/share/eshvi/nvim/lazy/ts/queries/rust"), &h.at(".local/share/eshvi/nvim/site/queries/rust")).unwrap();
            h.write(".local/state/eshvi/sessions/auto/a.json", "{}");
            h.write(".local/state/eshvi/bookmarks.json", "[]");
            h.write(".local/state/eshvi/run/0.lock", "");
            h.write(".local/state/eshvi/nvim/lazy/pkg-cache.lua", "dir=\"~/.local/share/eshvi/nvim\"");
            h.write(".cache/eshvi/nvim/x", "x");
            h
        }

        fn at(&self, path: &str) -> PathBuf {
            self.0.home.join(path)
        }

        fn write(&self, path: &str, text: &str) {
            let p = self.at(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.at(path)).ok()
        }

        fn note(&self) -> Option<String> {
            note_in(&self.0, Path::new("/Applications/Eshvi-n.app/Contents/MacOS/eshvi-n"))
        }

        fn run(&self) -> Result<String, String> {
            let mut said = Vec::new();
            move_all(&self.0, &mut |l| said.push(l)).map(|()| said.join("\n"))
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.home);
        }
    }

    #[test]
    fn the_old_folders_are_moved_and_their_links_still_work() {
        let h = Home::with_old("move");
        let note = h.note().unwrap();
        assert!(note.ends_with("run this in a terminal:\n\n'/Applications/Eshvi-n.app/Contents/MacOS/eshvi-n' --move-old-folders"), "{note}");
        let said = h.run().unwrap();
        assert!(said.contains("Moved ~/.config/eshvi/nvim to ~/.config/eshvi-n/nvim") && said.contains("Changed 1 links"), "{said}");
        for (path, text) in [
            (".config/eshvi-n/config.toml", "old"),
            (".config/eshvi-n/nvim/init.lua", "old"),
            (".local/share/eshvi-n/nvim/site/queries/rust/a.scm", "q"),
            (".local/state/eshvi-n/sessions/auto/a.json", "{}"),
            (".local/state/eshvi-n/bookmarks.json", "[]"),
            (".cache/eshvi-n/nvim/x", "x"),
        ] {
            assert_eq!(h.read(path).as_deref(), Some(text), "{path}");
        }
        for old in [".config/eshvi", ".local/share/eshvi", ".local/state/eshvi", ".cache/eshvi"] {
            assert!(!there(&h.at(old)), "{old} is gone");
        }
        assert!(!there(&h.at(".local/state/eshvi-n/nvim/lazy/pkg-cache.lua")), "it names the old folder");
        assert_eq!(h.note(), None);
        assert_eq!(h.run().unwrap(), "No old Eshvi folders to move.");
    }

    #[test]
    fn nothing_is_said_or_moved_for_the_new_apps_folders() {
        let h = Home::new("other-app");
        assert_eq!(h.note(), None, "nothing there");
        h.write(".config/eshvi/init.lua", "new app");
        h.write(".config/eshvi/config.toml", "new app");
        h.write(".local/state/eshvi/recovery/a", "text");
        assert_eq!(h.note(), None);
        h.run().unwrap();
        assert_eq!(h.read(".config/eshvi/config.toml").as_deref(), Some("new app"));
        assert!(!there(&h.at(".config/eshvi-n")));
    }

    #[test]
    fn what_isnt_known_stays() {
        let h = Home::with_old("unknown");
        h.write(".config/eshvi/mine.txt", "mine");
        h.run().unwrap();
        assert_eq!(h.read(".config/eshvi/mine.txt").as_deref(), Some("mine"));
        assert!(!there(&h.at(".config/eshvi/nvim")));
    }

    #[test]
    fn settings_only_are_old_ones_too() {
        let h = Home::new("settings-only");
        h.write(".config/eshvi/config.toml", "[neovim]\nconfig = \"shared\"");
        assert!(h.note().is_some());
        h.run().unwrap();
        assert!(h.read(".config/eshvi-n/config.toml").is_some());
    }

    #[test]
    fn new_settings_are_never_replaced() {
        let h = Home::with_old("settings");
        h.write(".config/eshvi-n/config.toml", "new");
        assert_eq!(h.note(), None);
        let e = h.run().unwrap_err();
        assert!(e.contains("~/.config/eshvi-n/config.toml is there already"), "{e}");
        assert_eq!(h.read(".config/eshvi-n/config.toml").as_deref(), Some("new"));
        assert!(there(&h.at(".local/share/eshvi/nvim")), "nothing moved");
    }

    #[test]
    fn what_a_first_start_made_is_kept_aside() {
        let h = Home::with_old("aside");
        h.write(".local/share/eshvi-n/nvim/new", "n");
        h.run().unwrap();
        assert_eq!(h.read(".local/share/eshvi-n/nvim.before-move/new").as_deref(), Some("n"));
        assert_eq!(h.read(".local/share/eshvi-n/nvim/lazy/ts/queries/rust/a.scm").as_deref(), Some("q"));
    }

    #[test]
    fn nothing_moves_while_one_runs() {
        let h = Home::with_old("running");
        let lock = std::fs::File::options().write(true).open(h.at(".local/state/eshvi/run/0.lock")).unwrap();
        lock.try_lock().unwrap();
        assert!(h.run().unwrap_err().contains("is running"));
        assert!(there(&h.at(".local/share/eshvi/nvim")) && !there(&h.at(".local/share/eshvi-n")));
        // (Not by closing it: a program that another test starts just now has a copy of the open file.)
        lock.unlock().unwrap();
        h.run().unwrap();
    }

    #[test]
    fn a_linked_folder_moves_as_a_link() {
        let h = Home::with_old("dotfiles");
        std::fs::rename(h.at(".config/eshvi"), h.at("dotfiles")).unwrap();
        symlink(Path::new("../dotfiles"), &h.at(".config/eshvi")).unwrap();
        h.run().unwrap();
        assert!(h.at(".config/eshvi-n").is_symlink() && !there(&h.at(".config/eshvi")));
        assert_eq!(h.read("dotfiles/config.toml").as_deref(), Some("old"), "what is in it stays there");
        assert_eq!(h.read(".config/eshvi-n/nvim/init.lua").as_deref(), Some("old"));
    }
}
