//! The Outline and Neovim's other tree views in the side bar: what they send,
//! what they ask for, and `:EshviOutline`.

use nvim_bridge::gui::{TreeRegister, TreeSet};

use super::*;
use ui::outline::OutlineState;
use crate::tree_view::{self, How};

impl VimApp {
    /// Neovim sent a tree's rows (`Eshvi.tree.set`).
    pub(super) fn tree_set(&mut self, ctx: &egui::Context, set: TreeSet) {
        self.explorer.trees.entry(set.view.clone()).or_default().set(set);
        ctx.request_repaint();
    }

    /// A tree view registered with keys, or a side bar view of its own.
    pub(super) fn tree_register(&mut self, ctx: &egui::Context, reg: TreeRegister) {
        let tree = self.explorer.trees.entry(reg.view.clone()).or_default();
        tree.set_keys(reg.keys);
        if let Some(side) = reg.side {
            tree.set_hidden(side.filters.iter().filter(|f| f.hidden).map(|f| f.id.clone()));
            self.side_views.register(&reg.view, side);
            self.session_view_registered(&reg.view);
        }
        ctx.request_repaint();
    }

    /// A tree view was unregistered: its button goes, and the side bar shows the
    /// Explorer if it was showing this.
    pub(super) fn tree_unregister(&mut self, ctx: &egui::Context, view: &str) {
        self.explorer.trees.remove(view);
        let before = self.side;
        self.side = self.side_views.unregister(view, self.side);
        if self.side != before {
            self.set_focus(Focus::Editor);
        }
        ctx.request_repaint();
    }

    /// A key in a side bar tree view: its own, or one its source asked for.
    pub(super) fn tree_side_key(&mut self, id: u32, key: egui::Key, mods: egui::Modifiers) {
        let Some(view) = self.side_views.by_id(id).map(|i| i.view.clone()) else { return };
        let actions = self.explorer.trees.get_mut(&view).map(|t| t.key(key, mods)).unwrap_or_default();
        for action in actions {
            match action {
                tree_view::Action::FocusEditor => self.set_focus(Focus::Editor),
                tree_view::Action::Focus => {}
                action => self.tree_action(view.clone(), action),
            }
        }
    }

    /// Neovim selected a node (the Outline follows the cursor).
    pub(super) fn tree_select(&mut self, ctx: &egui::Context, view: &str, id: &str, path: &[String]) {
        if let Some(tree) = self.explorer.trees.get_mut(view) {
            tree.select(id, path);
            ctx.request_repaint();
        }
    }

    pub(super) fn tree_menu(&mut self, ctx: &egui::Context, view: &str, id: &str, items: Vec<String>) {
        if let Some(tree) = self.explorer.trees.get_mut(view) {
            tree.set_menu(id, items);
            ctx.request_repaint();
        }
    }

    /// What a tree view asked of Neovim.
    pub(super) fn tree_action(&mut self, view: String, action: tree_view::Action) {
        use tree_view::Action;
        match action {
            Action::Expand { id, gen } => self.bridge.send(UiCommand::TreeExpand { view, id, gen }),
            Action::Accept { id, how } => {
                self.bridge.send(UiCommand::TreeAccept { view, id, how: how.name().to_owned() });
                // Opened: the keyboard goes to the editor; peeked, it stays.
                if how == How::Open {
                    self.set_focus(Focus::Editor);
                }
            }
            Action::Menu { id } => self.bridge.send(UiCommand::TreeMenu { view, id }),
            Action::Run { id, index } => self.bridge.send(UiCommand::TreeRun { view, id, index }),
            Action::Button { index, selected, expanded } => self.bridge.send(UiCommand::TreeButton { view, index, selected, expanded }),
            Action::Key { id, key } => self.bridge.send(UiCommand::TreeKey { view, id, key }),
            Action::Filter { group, shown } => self.bridge.send(UiCommand::TreeFilter { view, group, shown }),
            Action::Focus | Action::FocusEditor => {}
        }
    }

    /// `[outline]` as Neovim should have it (the pane, Follow Cursor).
    pub(super) fn send_outline_config(&self) {
        let (enabled, follow) = (self.explorer.outline_enabled, self.explorer.outline_follow);
        self.bridge.send(UiCommand::Command(format!("lua Eshvi.outline.configure({{ enabled = {enabled}, follow_cursor = {follow} }})")));
    }

    /// `:EshviOutline <action>`, View › Outline.
    pub(super) fn outline_command(&mut self, action: &str) {
        if !self.explorer_enabled || !self.explorer.outline_enabled {
            return;
        }
        let state = OutlineState::of(&self.explorer, self.side).command(action);
        if !state.set(&mut self.explorer, &mut self.side) {
            self.set_focus(Focus::Editor);
        }
    }

    /// The wheel scrolled a Markdown preview of the Outline's file: the
    /// selection follows the heading at its top (the cursor, moving, takes it
    /// back).
    pub(super) fn follow_preview_scroll(&mut self, ctx: &egui::Context) {
        let Some((buf, line)) = self.preview.take_scrolled() else { return };
        if !self.explorer.outline_follow {
            return;
        }
        if let Some(tree) = self.explorer.trees.get_mut("outline") {
            if tree.buf == Some(buf) && tree.select_line(line) {
                ctx.request_repaint();
            }
        }
    }
}
