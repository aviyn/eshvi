//! The arguments that say what the first window is on: `eshvi-n <folder>`, `--nvim`.

use std::path::{Path, PathBuf};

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
}
