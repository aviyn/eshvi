//! The views of a chip's design (`design`) in the window: its trees in the side bar, its lists,
//! and what it asks of the language servers.

use std::path::Path;
use std::time::Instant;

use ed_proto::{Command, Listed, PickerItem, Pos, Server};
use lists::{PickerItem as Row, PickerOpen};
use ui::focus::Focus;
use ui::side_bar::SideView;
use ui::tree_view::{self, How};

use super::Window;
use crate::design::{self, Do, Place};

/// The byte in `line` that so many bytes or UTF-16 units are before.
fn byte(line: &str, units: u32, utf8: bool) -> usize {
    if utf8 {
        return line.floor_char_boundary(units as usize);
    }
    let mut left = units as usize;
    let end = line.char_indices().find(|(_, c)| {
        let there = left == 0;
        left = left.saturating_sub(c.len_utf16());
        there
    });
    end.map_or(line.len(), |(at, _)| at)
}

/// `place` as the engine has it, with its line and where it ends there.
fn found(place: &Place, text: &str) -> (Pos, String, usize) {
    let line = text.lines().nth(place.start.0 as usize).unwrap_or_default();
    let at = byte(line, place.start.1, place.utf8);
    let end = if place.end.0 == place.start.0 { byte(line, place.end.1, place.utf8) } else { line.len() };
    (Pos::new(place.start.0, at as u32), line.to_owned(), end.max(at))
}

fn read(path: &Path) -> String {
    std::fs::read(path).map(|t| String::from_utf8_lossy(&t).into_owned()).unwrap_or_default()
}

/// Start svtrace for whoever has said nothing of it, if it came with Eshvi.
pub fn with_svtrace(mut servers: Vec<Server>) -> Vec<Server> {
    let shipped = std::env::current_exe().ok().and_then(|exe| design::shipped(exe.parent()?));
    servers.extend(shipped.filter(|s| servers.iter().all(|own| own.name != s.name)));
    servers
}

impl Window {
    /// Do what the design has to do, now and later.
    pub(super) fn follow_design(&mut self, ctx: &egui::Context) {
        self.design.tick(Instant::now());
        for what in self.design.take() {
            self.do_for_design(ctx, what);
        }
        if let Some(next) = self.design.next() {
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
        }
    }

    pub(super) fn design_command(&mut self, ctx: &egui::Context, what: ed_proto::Design) {
        let here = self.active_tab().and_then(|t| t.path.clone()).zip(self.active()).map(|(path, view)| {
            let at = view.cursors.first().map(|c| c.pos).unwrap_or_default();
            let line = view.lines.iter().find(|l| l.number == at.line).map(|l| &*l.text).unwrap_or_default();
            let units = line.get(..at.byte as usize).map_or(0, |t| t.encode_utf16().count()) as u32;
            Place { path, start: (at.line, units), end: (at.line, units), utf8: false }
        });
        self.design.command(what, here, self.folders.home());
        self.follow_design(ctx);
    }

    fn do_for_design(&mut self, ctx: &egui::Context, what: Do) {
        match what {
            Do::Ask { id, server, method, params, cursor } => self.send(Command::AskServer { id, server: server.into(), method: method.into(), params, cursor }),
            Do::Views(true) => {
                for (view, keys, side) in design::views() {
                    let tree = self.explorer.trees.entry(view.into()).or_default();
                    tree.set_keys(keys);
                    tree.set_hidden(side.filters.iter().filter(|f| f.hidden).map(|f| f.id.clone()));
                    self.side_views.register(view, side);
                }
            }
            Do::Views(false) => {
                for (view, ..) in design::views() {
                    self.explorer.trees.remove(view);
                    let side = self.side_views.unregister(view, self.side);
                    if side != self.side && self.focus == Focus::Side {
                        self.set_focus(Focus::Editor);
                    }
                    self.side = side;
                }
            }
            Do::Show(view) => {
                if let Some(info) = self.side_views.by_view(view) {
                    self.side = SideView::Tree(info.id);
                    self.explorer.visible = true;
                    self.set_focus(Focus::Side);
                }
            }
            Do::Tree(set) => {
                if let Some(tree) = self.explorer.trees.get_mut(&set.view) {
                    tree.set(set);
                }
            }
            Do::Select { view, id, path } => {
                if let Some(tree) = self.explorer.trees.get_mut(view) {
                    tree.select(&id, &path);
                }
            }
            Do::Menu { view, id, items } => {
                if let Some(tree) = self.explorer.trees.get_mut(view) {
                    tree.set_menu(&id, items);
                }
            }
            Do::Open { place, stay } => {
                let (at, ..) = found(&place, &read(&place.path));
                let focus = self.focus;
                self.open_file(place.path, Some(at));
                if stay {
                    self.set_focus(focus);
                }
            }
            Do::Places { title, places } => {
                let item = |place: Place| {
                    let (pos, line, end) = found(&place, &read(&place.path));
                    PickerItem { path: place.path, pos, what: Listed::Place { start: pos.byte as usize, end, line } }
                };
                let items = places.into_iter().map(item).collect();
                self.pick(ctx, ed_proto::Picker { title, items, live: false, selected: 0, unsaved: Vec::new() });
            }
            Do::Choose { title, items, live } => {
                self.pickers += 1;
                self.design_picker = Some(self.pickers);
                self.offered.clear();
                let open = PickerOpen {
                    id: self.pickers,
                    title,
                    source: "items".into(),
                    items: rows(items),
                    live: live.is_some(),
                    hint: live.unwrap_or_default().into(),
                    ..PickerOpen::default()
                };
                self.picker.open_gated(ctx, open, &|_| true);
            }
            Do::Found { gen, items } => {
                if let Some(id) = self.design_picker {
                    self.picker.set_items(id, gen, rows(items));
                }
            }
            Do::Copy(text) => ctx.copy_text(text),
            Do::Say(text) => self.editor.push_message("echo", &text),
            Do::Complain(text) => self.complain(&text),
        }
        ctx.request_repaint();
    }

    /// A key while a tree has the side bar and the keyboard.
    pub(super) fn tree_key(&mut self, ctx: &egui::Context, id: u32, key: egui::Key, mods: egui::Modifiers) {
        let Some(view) = self.side_views.by_id(id).map(|i| i.view.clone()) else { return };
        let actions = self.explorer.trees.get_mut(&view).map(|t| t.key(key, mods)).unwrap_or_default();
        for action in actions {
            self.tree_action(ctx, &view, action);
        }
    }

    pub(super) fn tree_action(&mut self, ctx: &egui::Context, view: &str, action: tree_view::Action) {
        use tree_view::Action;
        let Some(view) = [design::HIERARCHY, design::TRACE].into_iter().find(|v| *v == view) else { return };
        match action {
            Action::Expand { id, gen } => self.design.expand(view, &id, gen),
            Action::Accept { id, how } => self.design.accept(view, &id, how == How::Peek),
            Action::Menu { id } => self.design.open_menu(view, &id),
            Action::Run { index, .. } => self.design.run(index.saturating_sub(1)),
            Action::Button { index, expanded, .. } => self.design.button(view, index.saturating_sub(1), &expanded),
            Action::Key { id, key } => self.design.key(view, id.as_deref(), &key),
            Action::FocusEditor => self.set_focus(Focus::Editor),
            Action::Filter { .. } | Action::Focus => {}
        }
        self.follow_design(ctx);
    }
}

fn rows(items: Vec<(String, String)>) -> Vec<Row> {
    items.into_iter().map(|(text, desc)| Row { text, desc, ..Row::default() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_in_a_line() {
        assert_eq!([0, 1, 3, 4, 9].map(|n| byte("a😀bc", n, false)), [0, 1, 5, 6, 7]);
        assert_eq!([0, 1, 5, 9].map(|n| byte("a😀bc", n, true)), [0, 1, 5, 7]);
        let place = Place { path: "x".into(), start: (1, 2), end: (1, 5), utf8: false };
        assert_eq!(found(&place, "one\n  two;\n"), (Pos::new(1, 2), "  two;".into(), 5));
        // (The file was changed since.)
        assert_eq!(found(&place, "one\n"), (Pos::new(1, 0), String::new(), 0));
    }
}
