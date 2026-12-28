//! Whose settings a folder has: Eshvi-n was called Eshvi, and had them where Eshvi has its own.

use std::path::Path;

/// What only Eshvi's `config.toml` has.
const OWN: [&str; 6] = ["editor", "keys", "languages", "grammars", "servers", "plugins"];

/// Whether there is a `config.toml` in `folder` that Eshvi-n left there: with nothing of Eshvi's
/// in it, or beside it.
pub fn is_eshvi_ns(folder: &Path) -> bool {
    let there = |name: &str| folder.join(name).symlink_metadata().is_ok();
    if !there("config.toml") || there("init.lua") || there("plugins") {
        return false;
    }
    let text = std::fs::read_to_string(folder.join("config.toml")).unwrap_or_default();
    // (Also one with a mistake in it.)
    let (all, _) = toml::de::DeTable::parse_recoverable(&text);
    !all.get_ref().keys().any(|name| OWN.contains(&name.get_ref().as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_known_by_what_they_say() {
        let folder = std::env::temp_dir().join(format!("eshvi-whose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        assert!(!is_eshvi_ns(&folder), "there are none");
        for (text, is) in [("", true), ("theme = 1\n[explorer]\n# [editor]\n[neovim]", true), ("theme = 1\n [editor]\n", false), ("[keys.normal]\nx = 'y'", false), ("[ servers . clangd ]", false), ("editor.wrap = false", false), ("keys = { normal = { Q = ':q' } }", false), ("[terminal]\neditor = 1", true), ("[neovim]\nx = = 1\n[editor]", false)] {
            std::fs::write(folder.join("config.toml"), text).unwrap();
            assert_eq!(is_eshvi_ns(&folder), is, "{text}");
        }
        std::fs::write(folder.join("config.toml"), "").unwrap();
        std::fs::create_dir(folder.join("plugins")).unwrap();
        assert!(!is_eshvi_ns(&folder));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
