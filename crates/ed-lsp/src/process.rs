//! A server's process, with a thread that reads what it says and one that writes to it: one
//! that is slow, or stuck, holds up nobody.

use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::wire;

pub enum Said {
    Message(Value),
    /// It ended, or says nothing any more.
    Gone,
}

pub struct Process {
    child: Child,
    to: Sender<Vec<u8>>,
}

/// A log that is longer is begun anew at the next start.
const LONGEST_LOG: u64 = 2 << 20;

/// The program that `name` is: a path (which can start with `~`), or a name in `PATH`.
pub fn program(name: &str) -> Option<PathBuf> {
    let is_program = |path: &Path| {
        #[cfg(unix)]
        let runs = |m: std::fs::Metadata| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let runs = |_| true;
        path.metadata().is_ok_and(|m| m.is_file() && runs(m))
    };
    let name = home(name);
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(|p| is_program(p));
    }
    let ends: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd"] } else { &[""] };
    let folders = std::env::var_os("PATH")?;
    let found = std::env::split_paths(&folders).flat_map(|d| ends.iter().map(move |e| (d.clone(), e))).map(|(d, e)| d.join(format!("{name}{e}"))).find(|p| is_program(p));
    found
}

/// With the home folder for `~`.
fn home(text: &str) -> String {
    match text.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with('/')).zip(std::env::var("HOME").ok()) {
        Some((rest, home)) => format!("{home}{rest}"),
        None => text.to_owned(),
    }
}

impl Process {
    /// Start `cmd` in the folder `root`. What it prints beside its messages goes to `log`.
    pub fn start(cmd: &[String], env: &[(String, String)], root: &Path, log: &Path, said: impl Fn(Said) + Send + 'static) -> Result<Process, String> {
        let (name, args) = cmd.split_first().ok_or("it has no cmd")?;
        let path = program(name).ok_or_else(|| format!("there is no program {name}"))?;
        let mut command = Command::new(path);
        command.args(args.iter().map(|a| home(a))).envs(env.iter().map(|(k, v)| (k, home(v))));
        if root.is_dir() {
            command.current_dir(root);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(open_log(log).map_or_else(Stdio::null, Stdio::from));
        // (A group of its own, so that what it started can be ended with it.)
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn().map_err(|e| format!("{name} can't be started: {e}"))?;
        let (mut stdin, stdout) = (child.stdin.take().expect("a pipe"), child.stdout.take().expect("a pipe"));
        let (to, inbox) = channel::<Vec<u8>>();
        let thread = |name: &str| std::thread::Builder::new().name(name.into());
        let writer = thread("lsp-write").spawn(move || {
            for bytes in inbox {
                if stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_err() {
                    // (It ended, which the reader hears too.)
                    return;
                }
            }
        });
        let reader = thread("lsp-read").spawn(move || {
            let mut from = BufReader::new(stdout);
            loop {
                match wire::read(&mut from) {
                    Ok(Some(message)) => said(Said::Message(message)),
                    Ok(None) => return said(Said::Gone),
                    Err(e) => {
                        log::warn!("a language server can't be read any more: {e}");
                        return said(Said::Gone);
                    }
                }
            }
        });
        let process = Process { child, to };
        writer.and(reader).map_err(|e| format!("{name} can't be started: {e}"))?;
        Ok(process)
    }

    pub fn send(&self, message: &Value) {
        let _ = self.to.send(wire::write(message));
    }

    pub fn has_ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// How it ended, for the log. (It is ended, if it hasn't.)
    pub fn end(mut self) -> String {
        let end = Instant::now() + Duration::from_millis(50);
        while !self.has_ended() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
        let by_itself = self.child.try_wait().ok().flatten();
        by_itself.map_or_else(|| "it closed its output".into(), |status| status.to_string())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        // SAFETY: a signal to the group that was made for this child. The child hasn't been
        // waited for, or its group is empty, in which case nothing gets it.
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn open_log(path: &Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(path.parent()?).ok()?;
    let long = path.metadata().is_ok_and(|m| m.len() > LONGEST_LOG);
    let mut options = std::fs::OpenOptions::new();
    let options = if long { options.write(true).truncate(true) } else { options.append(true) };
    options.create(true).open(path).ok()
}
