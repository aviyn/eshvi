//! Running `git`: to look, without getting in the way of the user's own git; and to change
//! something, which can take long (a hook, a network) and can be stopped.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

pub use guard::program::{output, Stop};

/// How long git may take to look at something. (It is asked again; with a disk that is gone, it
/// would never end.)
pub const LOOK: Duration = Duration::from_secs(120);

/// What a git that was stopped by `Stop` says.
pub const STOPPED: &str = "it was cancelled";

/// `git` in `dir`, to look at something. It takes no lock: `git status` would, to write down
/// what it found, and a `git commit` of the user's at that moment would fail.
pub fn looking(dir: &Path) -> Command {
    let mut cmd = command(dir);
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
    cmd
}

/// `git` in `dir`, whatever repository the app was started from (by git, as its editor). It
/// never waits for an answer: there is no terminal to ask in.
pub fn command(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        cmd.env_remove(name);
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null()).arg("-C").arg(dir);
    cmd
}

/// What `cmd` says, which only looks, if it worked.
pub fn look(mut cmd: Command) -> Option<Vec<u8>> {
    let out = output(&mut cmd, None, &Stop::default(), Some(LOOK)).ok()?;
    out.status.success().then_some(out.stdout)
}
