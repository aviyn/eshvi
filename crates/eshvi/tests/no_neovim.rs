//! Eshvi has no Neovim: not in the crates it is built from, nor in the features of those it
//! shares with Eshvi-n.

use std::process::Command;

fn tree(package: &str) -> String {
    let out = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "--offline", "-p", package, "-e", "normal,build", "--prefix", "none", "-f", "{p} [{f}]"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// The lines of `tree` that are Neovim's.
fn neovims(tree: &str) -> Vec<&str> {
    tree.lines()
        .filter(|l| {
            let name = l.split(' ').next().unwrap_or("");
            let features = l.rsplit_once('[').map_or("", |(_, f)| f).trim_end_matches(|c| c != ']').trim_end_matches(']');
            name.contains("nvim") || name.contains("neovim") || name == "eshvi-n" || (name == "grid" && features.split(',').any(|f| f == "nvim"))
        })
        .collect()
}

#[test]
fn eshvi_is_built_without_neovim() {
    let tree = tree("eshvi");
    assert!(tree.lines().any(|l| l.starts_with("ui ")) && tree.lines().any(|l| l.starts_with("grid ")), "{tree}");
    assert_eq!(neovims(&tree), Vec::<&str>::new());
}

/// Its one highlighter is `ed-syntax`.
#[test]
fn eshvi_is_built_without_eshvi_ns_highlighter() {
    let has = |package: &str, name: &str| tree(package).lines().any(|l| l.starts_with(&format!("{name} ")));
    assert!(has("eshvi", "ed-syntax") && !has("eshvi", "syntect"));
    assert!(has("eshvi-n", "syntect") && !has("eshvi-n", "ed-syntax"));
}

/// The check for Neovim sees it where it is.
#[test]
fn the_check_finds_neovim_in_eshvi_n() {
    let tree = tree("eshvi-n");
    let found = neovims(&tree);
    for name in ["nvim-rs ", "nvim-bridge ", "grid "] {
        assert!(found.iter().any(|l| l.starts_with(name)), "{name}: {found:?}");
    }
}
