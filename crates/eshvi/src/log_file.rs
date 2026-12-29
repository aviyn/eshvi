//! What Eshvi writes down of itself, in a file (`:Log`): most people start it where nobody sees
//! what a program prints.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use env_logger::{Builder, Logger, Target, WriteStyle};
use log::{LevelFilter, Log, Metadata, Record};

/// A longer one is put aside, in the place of the one before it.
const LONGEST: u64 = 1 << 20;

/// Eshvi's own crates, of which more is written down than of others'.
const OURS: [&str; 13] = ["eshvi", "guard", "host", "ui", "ide", "term", "preview", "ed_core", "ed_engine", "ed_lsp", "ed_lua", "ed_syntax", "svtrace"];

/// Write to the file `at` too, if there is one. What is printed is as before (`RUST_LOG`).
pub fn start(at: Option<PathBuf>) {
    let screen = env_logger::Builder::from_default_env().build();
    let both = Both { screen, file: at.map(|at| logger(Rolling::new(at))) };
    let most = both.file.as_ref().map_or(LevelFilter::Off, Logger::filter).max(both.screen.filter());
    if log::set_boxed_logger(Box::new(both)).is_ok() {
        log::set_max_level(most);
    }
}

fn logger(to: Rolling) -> Logger {
    let mut builder = Builder::new();
    builder.filter_level(LevelFilter::Warn);
    for own in OURS {
        builder.filter_module(own, LevelFilter::Info);
    }
    builder.target(Target::Pipe(Box::new(to))).write_style(WriteStyle::Never).build()
}

struct Both {
    screen: Logger,
    file: Option<Logger>,
}

impl Log for Both {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.screen.enabled(metadata) || self.file.as_ref().is_some_and(|f| f.enabled(metadata))
    }

    fn log(&self, record: &Record) {
        self.screen.log(record);
        if let Some(file) = &self.file {
            file.log(record);
        }
    }

    fn flush(&self) {}
}

/// A file that is opened with the first line for it, and begun anew when it is long.
struct Rolling {
    path: PathBuf,
    file: Option<File>,
    length: u64,
}

impl Rolling {
    fn new(path: PathBuf) -> Self {
        Self { path, file: None, length: 0 }
    }

    fn open(&mut self) -> std::io::Result<()> {
        if self.file.is_some() && self.length <= LONGEST {
            return Ok(());
        }
        self.file = None;
        std::fs::create_dir_all(self.path.parent().unwrap_or(Path::new("/")))?;
        let long = |m: std::fs::Metadata| m.len() > LONGEST;
        // (Another Eshvi may have put it aside meanwhile.)
        if self.path.metadata().is_ok_and(long) {
            std::fs::rename(&self.path, self.path.with_extension("old.log"))?;
        }
        // (Several can write to one: each line is written whole, at the end.)
        let file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.length = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }
}

impl Write for Rolling {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.open()?;
        let file = self.file.as_mut().expect("it was just opened");
        file.write_all(bytes)?;
        self.length += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(to: &Logger, target: &str, level: log::Level, what: &str) {
        to.log(&Record::builder().target(target).level(level).args(format_args!("{what}")).build());
    }

    #[test]
    fn a_long_log_is_begun_anew() {
        let dir = std::env::temp_dir().join(format!("eshvi-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("state/eshvi.log");
        let to = logger(Rolling::new(path.clone()));
        assert!(!dir.exists(), "it is made with the first line");
        say(&to, "ed_engine::engine", log::Level::Info, "ours");
        say(&to, "wgpu_core", log::Level::Info, "theirs");
        say(&to, "wgpu_core", log::Level::Warn, "their warning");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("ours") && !text.contains("theirs") && text.contains("their warning"), "{text}");
        let long = "x".repeat(LONGEST as usize / 4);
        for _ in 0..6 {
            say(&to, "eshvi", log::Level::Error, &long);
        }
        let len = |p: &Path| p.metadata().unwrap().len();
        let old = path.with_extension("old.log");
        assert!(len(&old) > LONGEST && len(&path) < LONGEST, "{} {}", len(&old), len(&path));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
