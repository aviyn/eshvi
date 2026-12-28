//! The Outline: what the active file defines, as a tree below the explorer.

use std::collections::HashMap;

use ed_proto::{FileId, Names, Pane, Pos, Symbol};
use lists::{TreeNode, TreeSet};
use ui::focus::Focus;
use ui::outline::OutlineState;
use ui::tree_view::{Action, How};

use super::Window;

/// As the explorer calls it.
pub const VIEW: &str = "outline";

/// Between the names in a node's id.
const IN: &str = "\x1f";

/// Kinds that hold other things: the cursor in one of them is "in" it, where a parameter or a
/// local is a smaller thing inside.
const HOLDERS: [&str; 11] = ["Function", "Method", "Constructor", "Class", "Module", "Namespace", "Package", "Struct", "Interface", "Enum", "File"];

#[derive(Default)]
pub struct Outline {
    pub names: Option<Names>,
    /// Of each name.
    ids: Vec<String>,
    /// Where the cursor was when its name was selected, and the name.
    followed: Option<(FileId, Pos, Option<usize>)>,
    /// One was chosen, and the cursor went there: it stays selected, not what it is in.
    chosen: Option<(Pos, usize)>,
}

/// The names as a tree, and each one's id: the names from the outermost on, with a number where
/// that would be another's. So they are the same after a change elsewhere.
fn tree(names: &[Symbol]) -> (Vec<TreeNode>, Vec<String>) {
    fn level(names: &[Symbol], at: &mut usize, depth: usize, of: &str, ids: &mut Vec<String>) -> Vec<TreeNode> {
        let mut nodes = Vec::new();
        let mut same: HashMap<String, usize> = HashMap::new();
        while let Some(name) = names.get(*at).filter(|n| n.depth >= depth) {
            let label = name.name.split_whitespace().collect::<Vec<_>>().join(" ");
            let count = same.entry(label.clone()).or_default();
            *count += 1;
            let id = if *count == 1 { format!("{of}{IN}{label}") } else { format!("{of}{IN}{label}#{count}") };
            ids.push(id.clone());
            *at += 1;
            let children = level(names, at, name.depth + 1, &id, ids);
            nodes.push(TreeNode {
                id,
                label,
                hint: name.detail.split_whitespace().collect::<Vec<_>>().join(" "),
                kind: name.kind.into(),
                line: Some(name.start.line as usize + 1),
                end_line: Some(name.end.line as usize + 1),
                children,
                ..TreeNode::default()
            });
        }
        nodes
    }
    let mut ids = Vec::new();
    let nodes = level(names, &mut 0, 0, "", &mut ids);
    (nodes, ids)
}

/// The innermost that holds others around the cursor, or else the innermost, or the last before.
fn name_at(names: &[Symbol], at: Pos) -> Option<usize> {
    let around = |s: &Symbol| s.start <= at && at <= s.end;
    let holds = |s: &Symbol| HOLDERS.contains(&s.kind);
    names.iter().rposition(|s| holds(s) && around(s)).or_else(|| names.iter().rposition(around)).or_else(|| names.iter().rposition(|s| s.start <= at))
}

impl Window {
    /// As `config.toml` has it.
    pub(super) fn set_outline(&mut self) {
        let config = &self.config.outline;
        (self.explorer.outline_enabled, self.explorer.outline_follow) = (config.enabled, config.follow_cursor);
        self.explorer.outline().set_sort(config.sort);
    }

    pub(super) fn set_names(&mut self, names: Names) {
        let (nodes, ids, message) = match &names.list {
            Ok(list) => {
                let (nodes, ids) = tree(list);
                let markdown = self.tab(names.file).is_some_and(|t| t.language.as_deref() == Some("markdown"));
                (nodes, ids, if markdown { "No headings found" } else { "No symbols found" }.to_owned())
            }
            Err(why) => (Vec::new(), Vec::new(), why.clone()),
        };
        let message = nodes.is_empty().then_some(message);
        let buf = Some(names.file.0.into());
        self.explorer.outline().set(TreeSet { view: VIEW.into(), nodes, message, expand: Some(1), buf, ..TreeSet::default() });
        self.outline = Outline { names: Some(names), ids, ..Outline::default() };
        self.follow_outline();
    }

    /// Select the name that the cursor is in, if it is in another one.
    pub(super) fn follow_outline(&mut self) {
        let Some((file, Some(at))) = self.active().map(|v| (v.file, v.cursors.first().map(|c| c.pos))) else { return };
        let Some(list) = self.outline.names.as_ref().filter(|n| n.file == file).and_then(|n| n.list.as_ref().ok()) else { return };
        if !self.explorer.outline_follow || self.outline.followed.is_some_and(|(f, was, _)| (f, was) == (file, at)) {
            return;
        }
        let chosen = self.outline.chosen.filter(|(there, _)| *there == at).map(|(_, name)| name);
        let name = chosen.or_else(|| name_at(list, at));
        let before = self.outline.followed.replace((file, at, name)).and_then(|(_, _, name)| name);
        let Some(id) = name.filter(|n| Some(*n) != before).and_then(|n| self.outline.ids.get(n)) else { return };
        if self.explorer.outline().selected() != Some(id) {
            // (Those that it is in are to be open.)
            let around: Vec<String> = id.match_indices(IN).skip(1).map(|(end, _)| id[..end].to_owned()).collect();
            self.explorer.outline().select(id, &around);
        }
    }

    pub(super) fn outline_action(&mut self, action: Action) {
        let Action::Accept { id, how } = action else { return };
        let Some(names) = &self.outline.names else { return };
        let Some(at) = self.outline.ids.iter().position(|i| *i == id) else { return };
        let Some(to) = names.list.as_ref().ok().and_then(|l| l.get(at)).map(|s| s.at) else { return };
        let Some(path) = self.tab(names.file).and_then(|t| t.path.clone()) else { return };
        self.outline.chosen = Some((to, at));
        self.open_file(path, Some(to));
        if how == How::Peek {
            self.set_focus(Focus::Side);
        }
    }

    pub(super) fn outline_command(&mut self, what: Pane) {
        if !self.config.outline.enabled {
            return self.complain("The Outline is off ([outline] enabled in config.toml)");
        }
        let state = OutlineState::of(&self.explorer, self.side);
        let state = match what {
            Pane::Toggle => state.toggle(),
            Pane::Show => state.show(),
            Pane::Hide => state.hide(),
            Pane::Focus => state.focus(),
        };
        let has_keyboard = state.set(&mut self.explorer, &mut self.side);
        if has_keyboard {
            self.set_focus(Focus::Side);
        } else if self.focus == Focus::Side {
            self.set_focus(Focus::Editor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(name: &str, kind: &'static str, depth: usize, lines: (u32, u32)) -> Symbol {
        let (start, end) = (Pos::new(lines.0, 0), Pos::new(lines.1, 5));
        Symbol { name: name.into(), detail: String::new(), kind, start, end, at: start, depth }
    }

    #[test]
    fn names_are_a_tree_and_each_has_an_id_of_its_own() {
        // (A heading of the third level right below one of the first.)
        let (nodes, ids) = tree(&[name("a", "Class", 0, (0, 9)), name("f", "Method", 1, (1, 2)), name("f", "Method", 1, (3, 4)), name("x", "Variable", 3, (4, 4)), name("b", "Class", 0, (10, 11))]);
        assert_eq!(ids, ["\x1fa", "\x1fa\x1ff", "\x1fa\x1ff#2", "\x1fa\x1ff#2\x1fx", "\x1fb"]);
        let labels = |nodes: &[TreeNode]| nodes.iter().map(|n| n.label.clone()).collect::<Vec<_>>();
        assert_eq!((labels(&nodes), labels(&nodes[0].children), labels(&nodes[0].children[1].children)), (vec!["a".into(), "b".into()], vec!["f".into(), "f".into()], vec!["x".into()]));
    }

    #[test]
    fn the_cursor_is_in_what_holds_others() {
        let names = [name("a", "Class", 0, (1, 9)), name("f", "Method", 1, (2, 4)), name("x", "Variable", 2, (3, 3)), name("y", "Variable", 0, (12, 12))];
        let at = |line, byte| name_at(&names, Pos::new(line, byte));
        assert_eq!([at(0, 0), at(1, 0), at(3, 2), at(8, 0), at(10, 0), at(12, 1)], [None, Some(0), Some(1), Some(0), Some(2), Some(3)]);
    }
}
