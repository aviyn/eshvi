//! Eshvi's folders, which Eshvi-n had while it was called Eshvi. As long as its things are
//! still in them, Eshvi writes nothing there and says how to move them.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Hash)]
pub struct Folders {
    home: PathBuf,
    config: PathBuf,
    data: PathBuf,
    state: PathBuf,
    cache: PathBuf,
    /// Claude Code's own.
    claude: PathBuf,
}

/// Eshvi-n's things in Eshvi's folders.
#[derive(Clone, Debug, PartialEq)]
pub struct InTheWay {
    /// The folder that has them, as people write it (`~/.config/eshvi`).
    pub folder: String,
    /// What moves them; `None`: Eshvi-n isn't installed where it is looked for.
    pub command: Option<String>,
}

impl Folders {
    pub fn from_env() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let xdg = |var: &str, default: &str| std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(default)).join("eshvi");
        Some(Self { config: xdg("XDG_CONFIG_HOME", ".config"), data: xdg("XDG_DATA_HOME", ".local/share"), state: xdg("XDG_STATE_HOME", ".local/state"), cache: xdg("XDG_CACHE_HOME", ".cache"), claude: ide::lock_dir(), home })
    }

    /// In a home folder where nothing says otherwise.
    #[cfg(test)]
    pub fn under(home: &Path) -> Self {
        let at = |p: &str| home.join(p).join("eshvi");
        Self { home: home.to_owned(), config: at(".config"), data: at(".local/share"), state: at(".local/state"), cache: at(".cache"), claude: home.join(".claude/ide") }
    }

    /// Whether they hold what Eshvi-n left. The same rule as its `--move-old-folders`
    /// (`eshvi-n/src/old_folders.rs`), so what is found here is what that moves: Neovim's folder,
    /// or settings with nothing of Eshvi's.
    pub fn eshvi_ns(&self) -> Option<InTheWay> {
        let there = |p: PathBuf| p.symlink_metadata().is_ok();
        let settings = host::whose::is_eshvi_ns(&self.config);
        let folder = if settings { Some(&self.config) } else { [&self.config, &self.data, &self.state].into_iter().find(|d| there(d.join("nvim"))) }?;
        let installed = [PathBuf::from("/Applications"), self.home.join("Applications")].into_iter().map(|a| a.join("Eshvi-n.app/Contents/MacOS/eshvi-n")).find(|p| p.is_file());
        Some(InTheWay { folder: self.show(folder), command: installed.map(|p| format!("{} --move-old-folders", quoted(&p))) })
    }

    /// Where the settings are: these two files, and the folders below.
    pub fn settings(&self) -> &Path {
        &self.config
    }

    pub fn init_lua(&self) -> PathBuf {
        self.config.join("init.lua")
    }

    pub fn config_toml(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    /// The user's own themes: a file each.
    pub fn themes(&self) -> PathBuf {
        self.config.join("themes")
    }

    /// The user's own plugins: a file each.
    pub fn plugins(&self) -> PathBuf {
        self.config.join("plugins")
    }

    /// The macros that were recorded: a file each.
    pub fn macros(&self) -> PathBuf {
        self.config.join("macros")
    }

    /// The user's own snippets.
    pub fn snippets(&self) -> PathBuf {
        self.config.join("snippets")
    }

    /// Copies of text that isn't saved.
    pub fn recovery(&self) -> PathBuf {
        self.state.join("recovery")
    }

    /// Which files were open last, and where in each.
    pub fn files(&self) -> PathBuf {
        self.state.join("files.json")
    }

    /// What language servers say of themselves: a file each.
    pub fn logs(&self) -> PathBuf {
        self.state.join("lsp")
    }

    /// What Eshvi itself writes down.
    pub fn log(&self) -> PathBuf {
        self.state.join("eshvi.log")
    }

    /// What was open in each folder: a file each.
    pub fn sessions(&self) -> PathBuf {
        self.state.join("sessions")
    }

    /// Which windows were open last, and where.
    pub fn windows(&self) -> PathBuf {
        self.state.join("windows.json")
    }

    /// Where the app that runs hears of later starts.
    pub fn run(&self) -> PathBuf {
        self.state.join("run")
    }

    pub fn bookmarks(&self) -> PathBuf {
        self.state.join("bookmarks.json")
    }

    /// Where Claude Code's hooks say what it does.
    pub fn agents(&self) -> PathBuf {
        self.cache.join("agent")
    }

    /// Where Claude Code looks for the windows that it can connect to.
    pub fn claude_ide(&self) -> PathBuf {
        self.claude.clone()
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Make `config.toml` if there is none. The app's plugins are put there to be read and
    /// changed, if there is no folder for them. (`init.lua` is the user's to make.)
    pub fn make_settings(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.config)?;
        let mut files = vec![(self.config_toml(), crate::config::NEW)];
        let plugins = self.plugins();
        if plugins.symlink_metadata().is_err() {
            std::fs::create_dir(&plugins)?;
            files.extend(crate::config::PLUGINS.iter().map(|(name, text)| (plugins.join(name), *text)));
        }
        for (path, text) in files {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
                Ok(mut file) => std::io::Write::write_all(&mut file, text.as_bytes())?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// The user's own languages: a folder each.
    pub fn languages(&self) -> PathBuf {
        self.config.join("languages")
    }

    /// The grammars that were compiled here.
    pub fn grammars(&self) -> PathBuf {
        self.data.join("grammars")
    }

    pub fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

/// For a shell, in quotes when it needs them.
fn quoted(path: &Path) -> String {
    let path = path.display().to_string();
    if path.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        path
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Home {
        fn new(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("eshvi-folders-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(&home).unwrap();
            Self(home)
        }

        fn write(&self, path: &str) {
            let p = self.0.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }

        fn found(&self) -> Option<InTheWay> {
            Folders::under(&self.0).eshvi_ns()
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn neovims_folder_is_found_in_any_of_them() {
        for (file, folder) in [
            (".config/eshvi/nvim/init.lua", "~/.config/eshvi"),
            (".local/share/eshvi/nvim/lazy/x", "~/.local/share/eshvi"),
            (".local/state/eshvi/nvim/shada/x", "~/.local/state/eshvi"),
            (".config/eshvi/config.toml", "~/.config/eshvi"),
        ] {
            let h = Home::new("found");
            h.write(file);
            assert_eq!(h.found().map(|f| f.folder).as_deref(), Some(folder), "{file}");
        }
    }

    #[test]
    fn eshvis_own_folders_are_not_in_the_way() {
        let h = Home::new("own");
        assert_eq!(h.found(), None);
        h.write(".config/eshvi/init.lua");
        h.write(".config/eshvi/config.toml");
        h.write(".local/state/eshvi/recovery/x");
        assert_eq!(h.found(), None);
    }

    #[test]
    fn new_settings_are_eshvis_and_old_ones_stay() {
        let h = Home::new("settings");
        let folders = Folders::under(&h.0);
        folders.make_settings().unwrap();
        assert_eq!(h.found(), None);
        std::fs::write(folders.config_toml(), "theme = \"day\"").unwrap();
        folders.make_settings().unwrap();
        assert_eq!(std::fs::read_to_string(folders.config_toml()).unwrap(), "theme = \"day\"");
        assert!(!folders.init_lua().exists());
        // (One that was thrown away doesn't come back as a file.)
        let sort = folders.plugins().join("sort.lua");
        assert!(std::fs::read_to_string(&sort).unwrap().contains("SortLines"));
        std::fs::remove_file(&sort).unwrap();
        folders.make_settings().unwrap();
        assert!(!sort.exists() && folders.plugins().join("align.lua").exists());
    }

    #[test]
    fn the_command_is_that_of_the_installed_eshvi_n() {
        let h = Home::new("with space");
        h.write(".config/eshvi/nvim/init.lua");
        h.write("Applications/Eshvi-n.app/Contents/MacOS/eshvi-n");
        // (One in /Applications comes first, on a computer that has it.)
        if !Path::new("/Applications/Eshvi-n.app").exists() {
            let command = h.found().unwrap().command.unwrap();
            assert!(command.starts_with('\'') && command.ends_with("/Applications/Eshvi-n.app/Contents/MacOS/eshvi-n' --move-old-folders"), "{command}");
        }
    }
}
