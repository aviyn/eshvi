//! What Neovim is asked for when it shows a diff itself: `[git] diff` says so, or a file is
//! too large for the diff view.

use std::path::Path;

use nvim_bridge::{RpcValue, UiCommand};

use crate::diff_view::{side_name, FileSpec, Side, Status};
use crate::git::Commit;
use crate::scm_view::DiffSpec;

/// The call that opens it; `how` is `[agent] diff`. Paths go as
/// arguments: a file name can hold anything, `]==]` and quotes included.
pub fn diff_lua(spec: &DiffSpec, how: &str) -> UiCommand {
    let mut opts = Vec::new();
    for (key, value) in [
        ("left_path", &spec.left_path),
        ("right", &spec.right),
        ("left_label", &spec.left_label),
        ("right_label", &spec.right_label),
    ] {
        if let Some(v) = value {
            opts.push((RpcValue::from(key), RpcValue::from(v.as_str())));
        }
    }
    let mut args = vec![
        RpcValue::from(spec.top.to_string_lossy().as_ref()),
        RpcValue::from(spec.base.as_str()),
        RpcValue::from(spec.path.as_str()),
        RpcValue::from(spec.deleted),
        RpcValue::from(how),
    ];
    if !opts.is_empty() {
        args.push(RpcValue::Map(opts));
    }
    UiCommand::Lua { code: "return Eshvi.changes_diff(...)".into(), args }
}

/// A file of the view as Neovim's diff takes it (a file too large to show in
/// the view: `Eshvi.changes_diff` with "tab").
pub fn neovim_spec(top: &Path, f: &FileSpec) -> DiffSpec {
    let base = match &f.left {
        Side::Ref(r) => r.clone(),
        _ => String::new(),
    };
    let right = match &f.right {
        Side::Disk | Side::Missing | Side::Text(_) => None,
        Side::Index => Some(String::new()),
        Side::Ref(r) => Some(r.clone()),
    };
    DiffSpec {
        top: top.to_path_buf(),
        base,
        path: f.path.clone(),
        deleted: f.status == Status::Deleted,
        left_path: f.old_path.clone(),
        left_label: Some(side_name(&f.left)),
        right_label: Some(side_name(&f.right)),
        right,
    }
}

/// The call that opens all of a commit's changes (in a buffer, whatever
/// `[git] diff` says: they have no two sides to show).
pub fn commit_lua(top: &Path, commit: &Commit) -> UiCommand {
    let args = vec![RpcValue::from(top.to_string_lossy().as_ref()), RpcValue::from(commit.oid.as_str())];
    UiCommand::Lua { code: "return Eshvi.commit_diff(...)".into(), args }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua_call(cmd: UiCommand) -> (String, Vec<RpcValue>) {
        let UiCommand::Lua { code, args } = cmd else { panic!("not a Lua call: {cmd:?}") };
        (code, args)
    }

    #[test]
    fn the_lua_call_is_the_same_without_options() {
        let plain = DiffSpec { top: "/r".into(), base: "HEAD".into(), path: "a.txt".into(), deleted: true, ..Default::default() };
        let s = RpcValue::from;
        let (code, args) = lua_call(diff_lua(&plain, "float"));
        assert_eq!(code, "return Eshvi.changes_diff(...)");
        assert_eq!(args, vec![s("/r"), s("HEAD"), s("a.txt"), RpcValue::from(true), s("float")]);
        let spec = DiffSpec {
            left_path: Some("old.txt".into()),
            right: Some(String::new()),
            left_label: Some("HEAD".into()),
            right_label: Some("Index".into()),
            ..plain
        };
        let (_, args) = lua_call(diff_lua(&spec, "tab"));
        let opts = RpcValue::Map(vec![
            (s("left_path"), s("old.txt")),
            (s("right"), s("")),
            (s("left_label"), s("HEAD")),
            (s("right_label"), s("Index")),
        ]);
        assert_eq!(args, vec![s("/r"), s("HEAD"), s("a.txt"), RpcValue::from(true), s("tab"), opts]);
    }

    /// A file name can hold `]==]`, quotes and a newline: they travel as
    /// arguments, never as part of the code.
    #[test]
    fn a_hostile_file_name_stays_an_argument() {
        let name = "x]==]);os.execute('boom');--[==[\n\"q\"";
        let spec = DiffSpec { top: "/r]==]".into(), base: "HEAD".into(), path: name.into(), left_path: Some(name.into()), ..Default::default() };
        let (code, args) = lua_call(diff_lua(&spec, "tab"));
        assert!(!code.contains(name) && !code.contains("]==]"), "{code}");
        assert_eq!(args[2], RpcValue::from(name));
        let RpcValue::Map(opts) = &args[5] else { panic!("no options") };
        assert_eq!(opts[0].1, RpcValue::from(name));
    }

    #[test]
    fn the_neovim_spec_of_a_file_names_its_sides() {
        let spec = |status| FileSpec { path: "a.rs".into(), old_path: None, status, left: Side::Missing, right: Side::Disk };
        let top = std::path::Path::new("/r");
        let staged = FileSpec { left: Side::Ref("HEAD".into()), right: Side::Index, ..spec(Status::Modified) };
        let d = neovim_spec(top, &staged);
        assert_eq!((d.base.as_str(), d.right.as_deref(), d.deleted), ("HEAD", Some(""), false));
        assert_eq!((d.left_label.as_deref(), d.right_label.as_deref()), (Some("HEAD"), Some("index")));
        let work = FileSpec { left: Side::Index, right: Side::Disk, ..spec(Status::Modified) };
        let d = neovim_spec(top, &work);
        assert_eq!((d.base.as_str(), d.right.clone()), ("", None));
    }

    #[test]
    fn a_commits_changes_are_asked_for_by_its_hash() {
        let commit = Commit { oid: "0123abc".into(), ..Default::default() };
        let (code, args) = lua_call(commit_lua(Path::new("/r"), &commit));
        assert_eq!(code, "return Eshvi.commit_diff(...)");
        assert_eq!(args, vec![RpcValue::from("/r"), RpcValue::from("0123abc")]);
    }
}
