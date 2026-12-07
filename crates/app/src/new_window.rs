//! File › New Window: another Eshvi process rooted at a folder, and the
//! `eshvi <folder>` argument that roots it there.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The folder to start in: the only positional argument, when it is an
/// existing directory. Any other arguments belong to Neovim.
pub fn folder_arg(nvim_args: &[String]) -> Option<PathBuf> {
    match nvim_args {
        [one] if !one.starts_with('-') && Path::new(one).is_dir() => Some(PathBuf::from(one)),
        _ => None,
    }
}

/// `program` as a path from `dir` when it is a relative path (`./build/bin/nvim`, not
/// `nvim`, which is looked up on PATH wherever it starts).
pub fn absolute_program(program: &str, dir: &Path) -> String {
    let path = Path::new(program);
    if program.contains('/') && path.is_relative() {
        dir.join(path).to_string_lossy().into_owned()
    } else {
        program.to_owned()
    }
}

/// The command that starts a new Eshvi on `folder`: same `--nvim` and
/// `--font-size` as this one, no files, detached from this process.
pub fn command(exe: &Path, folder: &Path, nvim: &str, font_size: Option<f32>, pos: Option<[f32; 2]>) -> Command {
    let mut cmd = Command::new(exe);
    if nvim != "nvim" {
        cmd.arg("--nvim").arg(nvim);
    }
    if let Some(size) = font_size {
        cmd.arg("--font-size").arg(size.to_string());
    }
    cmd.current_dir(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // The new window asks to be brought to the front (see `main`).
    cmd.env("ESHVI_ACTIVATE", "1");
    if let Some([x, y]) = pos {
        cmd.env("ESHVI_WINDOW_POS", format!("{x},{y}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

/// Start it. The child is reaped by a thread, so it never lingers as a zombie.
pub fn spawn(folder: &Path, nvim: &str, font_size: Option<f32>, pos: Option<[f32; 2]>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("New Window: {e}"))?;
    let mut child = command(&exe, folder, nvim, font_size, pos).spawn().map_err(|e| format!("New Window: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// What the parent asked of this window: where to put it (`ESHVI_WINDOW_POS`, in points) and
/// to come to the front (`ESHVI_ACTIVATE`). Taken out of the environment, so the terminals,
/// agents and Neovim (and an Eshvi started from them) don't inherit them. Call it first,
/// before any thread starts.
pub fn take_launch_env() -> (Option<egui::Pos2>, bool) {
    let pos = std::env::var("ESHVI_WINDOW_POS").ok().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some(egui::pos2(x.parse().ok()?, y.parse().ok()?))
    });
    let activate = std::env::var_os("ESHVI_ACTIVATE").is_some();
    std::env::remove_var("ESHVI_WINDOW_POS");
    std::env::remove_var("ESHVI_ACTIVATE");
    (pos, activate)
}

/// A window started by File › New Window comes to the front.
pub fn activate_if_asked(activate: bool) {
    #[cfg(not(target_os = "macos"))]
    let _ = activate;
    #[cfg(target_os = "macos")]
    if activate {
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            objc2_app_kit::NSApplication::sharedApplication(mtm).activate();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_nvim_is_from_where_eshvi_started() {
        let here = Path::new("/work");
        assert_eq!(absolute_program("./build/bin/nvim", here), "/work/./build/bin/nvim");
        assert_eq!(absolute_program("build/nvim", here), "/work/build/nvim");
        assert_eq!(absolute_program("/opt/nvim", here), "/opt/nvim");
        assert_eq!(absolute_program("nvim", here), "nvim", "on PATH");
    }

    #[test]
    fn folder_arg_rule() {
        let dir = std::env::temp_dir().to_string_lossy().into_owned();
        let file = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert_eq!(folder_arg(std::slice::from_ref(&dir)), Some(PathBuf::from(&dir)));
        assert_eq!(folder_arg(std::slice::from_ref(&file)), None);
        assert_eq!(folder_arg(&[dir.clone(), file]), None);
        assert_eq!(folder_arg(&[dir.clone(), dir]), None);
        assert_eq!(folder_arg(&[]), None);
        assert_eq!(folder_arg(&["+10".into()]), None);
    }

    #[test]
    fn spawn_command() {
        let cmd = command(Path::new("/x/eshvi"), Path::new("/proj"), "/opt/nvim", Some(15.0), Some([40.0, 50.0]));
        assert_eq!(cmd.get_program(), "/x/eshvi");
        assert_eq!(cmd.get_current_dir(), Some(Path::new("/proj")));
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(cmd.get_envs().find(|(k, _)| *k == "ESHVI_WINDOW_POS").and_then(|(_, v)| v), Some(std::ffi::OsStr::new("40,50")));
        assert_eq!(args, ["--nvim", "/opt/nvim", "--font-size", "15"]);
        let plain = command(Path::new("/x/eshvi"), Path::new("/proj"), "nvim", None, None);
        assert_eq!(plain.get_args().count(), 0);
    }
}
