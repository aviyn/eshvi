//! What language servers know, as the window shows it: popups at the text, the completion menu,
//! the lists of places, and how many problems there are.

use std::path::{Path, PathBuf};

use ed_proto::{About, Command, Completion, Listed, Pos, Progress, Severity, Signatures, ViewId};
use egui::{Pos2, Rect, Vec2};
use grid::{PmItem, PopupMenu};
use lists::{Diagnostic, Parameter, PickerItem, PickerLine, PickerOpen, Signature, SignatureHelp};
use ui::focus::Focus;
use ui::lsp_popups::{LspPopups, PopupCtx};
use ui::popupmenu::{Action, PopupMenuView};
use ui::renderer::GridRenderer;

use super::Window;
use crate::text;

/// Longer lines are cut in the lists.
const LINE: usize = 200;

/// The popups that the engine asked for.
#[derive(Default)]
pub struct Help {
    /// Hover or problems, and where.
    popup: LspPopups,
    at: Option<(ViewId, Pos)>,
    /// The call that is typed, at the cursor.
    call: LspPopups,
    menu: Option<Menu>,
    pub view: PopupMenuView,
    pub progress: Vec<Progress>,
    /// There was something wrong once, so the status bar says how much is.
    pub counts: bool,
    /// The texts of open files that aren't as on disk, for the picker's preview.
    pub unsaved: Vec<(PathBuf, String)>,
}

struct Menu {
    view: ViewId,
    at: Pos,
    items: PopupMenu,
}

fn severity(severity: Severity) -> grid::Severity {
    match severity {
        Severity::Error => grid::Severity::Error,
        Severity::Warning => grid::Severity::Warning,
        Severity::Info => grid::Severity::Info,
        Severity::Hint => grid::Severity::Hint,
    }
}

impl Help {
    pub fn set_popup(&mut self, popup: Option<ed_proto::Popup>) {
        self.popup.close_all();
        self.at = popup.as_ref().map(|p| (p.view, p.at));
        match popup.map(|p| p.about) {
            Some(About::Hover(markdown)) => self.popup.hover(&markdown),
            Some(About::Diagnostics(found)) => {
                let one = |d: ed_proto::Diagnostic| Diagnostic { severity: severity(d.severity), message: d.message, source: d.source, code: d.code };
                self.popup.diagnostics(found.into_iter().map(one).collect());
            }
            None => {}
        }
    }

    pub fn set_signatures(&mut self, signatures: Option<Signatures>) {
        let Some(Signatures { list, active }) = signatures else { return self.call.close_all() };
        let one = |s: ed_proto::Signature| Signature {
            label: s.label,
            documentation: String::new(),
            parameters: s.parameters.into_iter().map(|p| Parameter { start: p.start, end: p.end, documentation: p.docs }).collect(),
            active_parameter: s.active,
        };
        self.call.signature(SignatureHelp { signatures: list.into_iter().map(one).collect(), active_signature: active, active_parameter: None });
    }

    pub fn set_completion(&mut self, completion: Option<Completion>) {
        let Some(Completion { view, at, items, selected, docs }) = completion else {
            self.menu = None;
            return;
        };
        let selected = selected as i64;
        self.view.set_requested_doc(selected, docs.unwrap_or_default());
        match &mut self.menu {
            // (Only the selection moved, most of the time.)
            Some(menu) if menu.view == view && menu.at == at && menu.items.items.len() == items.len() && menu.items.items.iter().zip(&*items).all(|(a, b)| a.word == b.label && a.kind == b.kind && a.menu == b.detail) => {
                menu.items.selected = selected;
            }
            menu => {
                let item = |i: &ed_proto::CompletionItem| PmItem { word: i.label.clone(), kind: i.kind.into(), menu: i.detail.clone(), info: String::new() };
                *menu = Some(Menu { view, at, items: PopupMenu { items: items.iter().map(item).collect(), selected, row: 0, col: 0, grid: 0 } });
            }
        }
    }

    /// Whether `Ctrl-f` and `Ctrl-b` are for what the menu says of an item.
    pub fn docs_scroll(&self) -> bool {
        self.menu.is_some() && self.view.doc_scrolls()
    }
}

impl Window {
    /// Where the cell at `pos` is on the screen, if it is.
    pub(super) fn point_of(&self, view: ViewId, pos: Pos) -> Option<Pos2> {
        let placed = self.splits.get(view)?;
        let frame = self.frame.as_ref()?.views.iter().find(|v| v.view == view)?;
        let cell = text::cell_of(frame, &self.shown.get(&view)?.shown, pos)?;
        Some(self.point(placed.text, cell))
    }

    fn point(&self, text: Rect, (row, col): (usize, usize)) -> Pos2 {
        let m = self.renderer.metrics();
        text.min + Vec2::new(col as f32 * m.width, row as f32 * m.height)
    }

    /// The popups at the text. The menu goes on top.
    pub(super) fn show_help(&mut self, ctx: &egui::Context) {
        // (What has the keyboard is something else.)
        if self.picker.is_open() || self.focus != Focus::Editor || !self.questions.is_empty() || self.dialog.is_some() {
            return;
        }
        let colors = self.colors();
        let m = self.renderer.metrics();
        let popup = self.help.at.and_then(|(view, at)| self.point_of(view, at));
        let cursor = self.frame.as_ref().map(|f| f.active).and_then(|view| Some((self.splits.get(view)?.text, self.shown.get(&view)?.shown.cursor?))).map(|(text, cell)| self.point(text, cell));
        let menu = self.help.menu.as_ref().and_then(|m| self.point_of(m.view, m.at));
        let pc = |cursor| PopupCtx { editor: &self.editor, fonts: &self.fonts, metrics: m, screen: self.room, cursor, syntax: Some(&colors) };
        if let Some(at) = popup {
            self.help.popup.show(ctx, &pc(at));
        }
        if let Some(at) = cursor {
            self.help.call.show(ctx, &pc(at));
        }
        let mut chosen = None;
        if let (Some(at), Some(menu)) = (menu, &self.help.menu) {
            self.help.view.at = Some(at);
            let (_, action) = self.help.view.show(ctx, &self.editor, &menu.items, &self.fonts, m, self.room, None, Some(&colors));
            chosen = action;
        }
        if let Some(Action::Select(item)) = chosen {
            self.send(Command::Complete(item as usize));
        }
    }

    // Lists to choose a place from.

    pub(super) fn pick(&mut self, ctx: &egui::Context, picker: ed_proto::Picker) {
        self.pickers += 1;
        let ed_proto::Picker { title, items, live, selected, unsaved } = picker;
        self.help.unsaved = unsaved;
        self.offered = items.iter().map(|i| i.path.clone()).collect();
        let open = PickerOpen {
            id: self.pickers,
            title,
            source: "items".into(),
            items: items.into_iter().map(|i| self.row(i, live)).collect(),
            cwd: self.folder.as_deref().unwrap_or(self.folders.home()).to_string_lossy().into_owned(),
            multi: true,
            preview: true,
            selected: selected + 1,
            live,
            hint: "Type to search symbols".into(),
            ..PickerOpen::default()
        };
        self.picker.open_gated(ctx, open, &|_| true);
    }

    /// Choose something to be done, in the order that it is offered.
    pub(super) fn offer(&mut self, ctx: &egui::Context, id: u64, all: Vec<ed_proto::Offer>) {
        self.pickers += 1;
        self.action_picker = Some((self.pickers, id));
        self.help.unsaved.clear();
        self.offered.clear();
        let open = PickerOpen {
            id: self.pickers,
            title: "Code actions".into(),
            source: "items".into(),
            items: all.into_iter().map(|o| PickerItem { text: o.title, hint: o.kind.into(), ..PickerItem::default() }).collect(),
            cwd: self.folder.as_deref().unwrap_or(self.folders.home()).to_string_lossy().into_owned(),
            ..PickerOpen::default()
        };
        self.picker.open_gated(ctx, open, &|_| true);
    }

    /// A row of the picker. `anywhere`: a name can be in any file, so that is said.
    fn row(&self, item: ed_proto::PickerItem, anywhere: bool) -> PickerItem {
        let ed_proto::PickerItem { path, pos, what } = item;
        let file = self.name_of(&path);
        let (lnum, col) = (pos.line as usize + 1, pos.byte as usize + 1);
        let row = PickerItem { path: Some(path.to_string_lossy().into_owned()), lnum: Some(lnum), col: Some(col), ..PickerItem::default() };
        match what {
            Listed::Place { line, start, end } => {
                let line = cut(&line, start, end);
                PickerItem { search: Some(format!("{file} {}", line.text)), text: file, line: Some(line), ..row }
            }
            Listed::Symbol { name, kind, depth, of } => {
                let desc = match (anywhere, of.is_empty()) {
                    (false, _) => of,
                    (true, true) => file,
                    (true, false) => format!("{of} — {file}"),
                };
                PickerItem { text: name, kind: Some(kind.into()), depth, desc, ..row }
            }
            Listed::Diagnostic(d) => {
                let message = d.message.lines().next().unwrap_or_default().trim().to_owned();
                let end = if d.end.line == d.start.line { d.end.byte as usize } else { usize::MAX };
                PickerItem {
                    search: Some(format!("{message} {file}")),
                    desc: format!("{file}:{lnum}"),
                    text: message,
                    severity: Some(d.severity as u8 + 1),
                    marks: vec![(col - 1, end.max(col))],
                    ..row
                }
            }
        }
    }

    /// A file as the lists show it.
    fn name_of(&self, path: &Path) -> String {
        let inside = self.folder.as_deref().and_then(|f| ui::folders::shown(path, f, &self.explorer.folders()));
        inside.unwrap_or_else(|| self.folders.show(path))
    }

    /// The rows for a query of the live picker.
    pub(super) fn found(&mut self, id: u64, items: Vec<ed_proto::PickerItem>) {
        let rows = items.into_iter().map(|i| self.row(i, true)).collect();
        let (id, gen) = halves(id);
        self.picker.set_items(id, gen, rows);
    }
}

/// A picker's query, and which one it is, in one number for the engine.
pub fn query_id(id: i64, gen: i64) -> u64 {
    (id as u64) << 32 | (gen as u64 & 0xffff_ffff)
}

fn halves(id: u64) -> (i64, i64) {
    ((id >> 32) as i64, (id & 0xffff_ffff) as i64)
}

/// A place's line without the blanks before it, and not too long.
fn cut(line: &str, start: usize, end: usize) -> PickerLine {
    let blanks = line.len() - line.trim_start().len();
    // (What it is about is always there.)
    let from = if start > blanks + LINE / 2 { line.floor_char_boundary(start - LINE / 4) } else { blanks.min(start) };
    let to = line.floor_char_boundary((from + LINE).max(end));
    let text = line[from..to].trim_end();
    let on = |at: usize| (at.max(from) - from).min(text.len());
    PickerLine { ranges: vec![(on(start), on(end))], text: text.to_owned(), line_ranges: vec![(start, end)] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_places_line_is_cut_around_it() {
        let line = cut("\t\tlet x = one();  ", 10, 13);
        assert_eq!((line.text.as_str(), line.ranges, line.line_ranges), ("let x = one();", vec![(8, 11)], vec![(10, 13)]));
        let long = format!("{}one{}", "é".repeat(300), "x".repeat(300));
        let line = cut(&long, 600, 603);
        let (start, end) = line.ranges[0];
        assert!(&line.text[start..end] == "one" && line.text.len() <= LINE + 1, "{line:?}");
        assert_eq!(cut("", 0, 0).text, "");
        assert_eq!(cut("  x", 0, 1).ranges, [(0, 1)]);
    }

    #[test]
    fn a_query_is_one_number() {
        assert_eq!(halves(query_id(7, 3)), (7, 3));
    }
}
