//! What is around the text: the explorer, the tabs, the status bar and the file picker.

use std::path::Path;

use ed_proto::{Command, Do, FileId, Mode, Pos, Side, Tab, Unsaved};
use egui::{Pos2, Rect, Sense, Vec2};
use lists::{PickerItem, PickerOpen};
use ui::decorations::DecoColors;
use ui::explorer_view::{self, ExplorerColors, ExplorerView};
use ui::file_dialog::Purpose;
use ui::icons::IconTheme;
use ui::picker::{self, CodeTheme, Look, Subject};
use ui::popup::PopupTheme;
use ui::renderer::CellMetrics;
use ui::side_bar::{self, SideView};
use ui::status_bar::{self, Palette};
use ui::style::{self, Chrome, Glyph};
use ui::tab_strip::{cut_title, paint_tab, show_strip_tooltip, tab_width, TabLook};

use super::editing::Drag;
use super::help::query_id;
use super::{Window, NO_NAME};

/// What a tab says: the file's name, and the folder it is in where two have the same.
fn labels(tabs: &[Tab]) -> Vec<String> {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
    let names: Vec<Option<String>> = tabs.iter().map(|t| t.path.as_deref().and_then(name)).collect();
    let label = |(tab, own): (&Tab, &Option<String>)| {
        let Some(own) = own else { return NO_NAME.to_owned() };
        let folder = tab.path.as_deref().and_then(Path::parent).and_then(name);
        match folder.filter(|_| names.iter().filter(|n| n.as_ref() == Some(own)).count() > 1) {
            Some(folder) => format!("{own} — {folder}"),
            None => own.clone(),
        }
    };
    tabs.iter().zip(&names).map(label).collect()
}

/// The mode as the status bar says it, and as its color is called.
fn mode_name(mode: Mode) -> (&'static str, &'static str) {
    match mode {
        Mode::Normal => ("NORMAL", "normal"),
        Mode::Insert => ("INSERT", "insert"),
        Mode::Replace => ("REPLACE", "replace"),
        Mode::Visual => ("VISUAL", "visual"),
        Mode::VisualLine => ("V-LINE", "visual"),
        Mode::VisualBlock => ("V-BLOCK", "visual"),
        Mode::Line | Mode::Confirm => ("COMMAND", "cmdline"),
    }
}

impl Window {
    // The explorer.

    pub(super) fn show_explorer(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // The file shown is the one selected there.
        if let Some(path) = self.active_tab().and_then(|t| t.path.clone()) {
            // (A window without a folder shows the file's.)
            if let Some(root) = self.explorer.set_active(path) {
                let _ = self.explorer.add_folder(&root, &ctx);
            }
        }
        let chrome = Chrome::from_editor(&self.editor);
        let colors = ExplorerColors::from_chrome(&chrome);
        let theme = PopupTheme::from_editor(&self.editor);
        let mut visible = self.explorer.visible;
        let shown = egui::Panel::left("eshvi-explorer")
            .resizable(true)
            .default_size(self.config.explorer.width)
            .size_range(140.0..=800.0)
            .drag_to_open(false)
            .frame(egui::Frame::new().fill(colors.bg))
            .show_collapsible(ui, &mut visible, |ui| {
                let font = self.panel_font(false);
                let row = side_bar::row_height(self.explorer.font_size);
                let (reserved, height) = (ExplorerView::header_reserved(row), self.strip_height());
                let (header, _) = side_bar::header(ui, SideView::Explorer, None, reserved, row, height, &font, &colors, &[], self.explorer.icons());
                self.explorer.show(ui, header, &colors, &theme, &self.fonts, &self.decos, &DecoColors::from_editor(&self.editor))
            });
        self.explorer.visible = visible;
        for action in shown.map(|s| s.inner).unwrap_or_default() {
            self.explorer_action(&ctx, action);
        }
    }

    pub(super) fn explorer_action(&mut self, ctx: &egui::Context, action: explorer_view::Action) {
        use explorer_view::Action;
        match action {
            Action::Open(path) => {
                self.send(Command::Open { path, at: None, beside: None });
                self.explorer.focused = false;
            }
            Action::OpenSplit(path) => {
                self.open_beside(path, Side::Right);
                self.explorer.focused = false;
            }
            Action::FocusEditor => self.explorer.focused = false,
            Action::OpenFolder(path) | Action::ParentFolder(path) => self.show_folder(ctx, path),
            Action::PickFolder => self.wanted = Some(Purpose::OpenFolder),
            Action::PickAddFolder => self.wanted = Some(Purpose::AddFolder),
            Action::AddFolder(path) => self.add_folder(ctx, &path),
            Action::RemoveFolder(path) => {
                if let Err(e) = self.explorer.remove_folder(&path, ctx) {
                    self.complain(&e);
                }
                self.tell_folders();
            }
            Action::Renamed { from, to } => self.send(Command::PathRenamed { from, to }),
            Action::Deleted(path) => self.send(Command::PathDeleted(path)),
            Action::CopyText(text) => ctx.copy_text(text),
            Action::Reveal(path) => ui::platform::reveal_in_file_manager(&path),
            Action::Error(message) => self.complain(&message),
            Action::Note(message) => self.editor.push_message("wmsg", &message),
            // (What the explorer doesn't offer here.)
            Action::OpenInNewTab(_) | Action::PickTabRoot | Action::Terminal(_) | Action::SendToAgent(_) | Action::Tree { .. } | Action::OutlineFollow(_) => {}
        }
    }

    pub(super) fn add_folder(&mut self, ctx: &egui::Context, path: &Path) {
        // (With none of its own yet, it is the one.)
        if self.folder.is_none() {
            self.show_folder(ctx, path.to_path_buf());
        } else if let Err(e) = self.explorer.add_folder(path, ctx) {
            self.complain(&e);
        } else {
            self.tell_folders();
        }
        self.explorer.visible = true;
    }

    // The tabs.

    pub(super) fn show_tabs(&mut self, ui: &mut egui::Ui) {
        // (Before the engine has said what is open, the strip is there, empty.)
        let chrome = Chrome::from_editor(&self.editor);
        let font = self.panel_font(false);
        let height = self.strip_height();
        let current = self.active().map(|v| v.file);
        let focused = self.focused && !self.explorer.focused;
        let tabs: Vec<(FileId, bool, String, Option<String>)> =
            self.tabs.iter().zip(labels(&self.tabs)).map(|(t, l)| (t.file, t.modified, l, t.path.as_deref().map(|p| self.folders.show(p)))).collect();
        let mut command = None;
        let mut grabbed = None;
        let dragging = self.drag.is_some();
        let mut icons = Vec::new();
        let shown = egui::Panel::top("eshvi-tabs").exact_size(height).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(chrome.panel)).show(ui, |ui| {
            let strip = ui.max_rect();
            let painter = ui.painter_at(strip);
            painter.hline(strip.x_range(), strip.max.y - 0.5, egui::Stroke::new(style::HAIRLINE, chrome.line()));
            let hover = ui.ctx().input(|i| i.pointer.hover_pos()).filter(|p| strip.contains(*p));
            let look = TabLook { chrome: &chrome, content_bg: chrome.bg, focused, height };
            let icon_w = style::file_icon_size(&font);
            // The tabs share the strip (less "+").
            let share = (strip.width() - height - 4.0) / tabs.len().max(1) as f32;
            let title_max = (share - tab_width(icon_w, 0.0, style::button_size(height))).max(font.size * 1.5);
            let mut x = strip.min.x;
            for (file, modified, label, path) in &tabs {
                let is_current = Some(*file) == current;
                let color = chrome.text(is_current && focused);
                let title = cut_title(&painter, label, &font, color, title_max);
                let rect = Rect::from_min_size(Pos2::new(x, strip.min.y), Vec2::new(tab_width(icon_w, title.size().x, style::button_size(height)), strip.height()));
                x = rect.max.x;
                let hit = paint_tab(&painter, &look, rect, is_current, title, color, icon_w, hover, modified.then_some(color), &mut |_, at, _| icons.push((at, label.clone())));
                let resp = ui.interact(rect, egui::Id::unique(("eshvi-tab", file.0)), Sense::CLICK);
                let on_close = hover.is_some_and(|p| hit.slot.contains(p));
                if resp.contains_pointer() && !on_close {
                    grabbed = ui.input(|i| i.pointer.primary_pressed().then(|| i.pointer.latest_pos()).flatten()).map(|from| (*file, from)).or(grabbed);
                }
                if let (true, false, Some(path)) = (resp.hovered(), dragging, path) {
                    show_strip_tooltip(ui.ctx(), rect, path);
                }
                if resp.middle_clicked() || (resp.clicked() && on_close) {
                    command = Some(Command::CloseTab { file: *file, unsaved: Unsaved::Ask });
                } else if resp.clicked() {
                    command = Some(Command::SelectTab(*file));
                }
            }
            let plus = Rect::from_min_size(Pos2::new(x + 2.0, strip.min.y), Vec2::splat(strip.height()));
            let resp = ui.interact(plus, egui::Id::unique("eshvi-tab-new"), Sense::CLICK);
            style::glyph_button(&painter, Glyph::Plus, plus.center(), height, &chrome, chrome.panel, resp.hovered());
            if resp.clicked() {
                command = Some(Command::Do(Do::New));
            }
            painter
        });
        for (rect, label) in icons {
            // (A label's folder comes after the name.)
            let name = label.split(" — ").next().unwrap_or_default();
            self.paint_icon(&shown.inner, IconTheme::get().file_icon(name), rect);
        }
        if let Some((file, from)) = grabbed {
            // (Moved from here it goes to a split.)
            self.drag = Some(Drag::Tab { file, from, moving: false });
        }
        if let Some(command) = command {
            self.explorer.focused = false;
            self.send(command);
        }
    }

    // The status bar.

    pub(super) fn show_status(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        let chrome = Chrome::from_editor(&self.editor);
        let mut font = self.panel_font(false);
        font.size -= 1.0;
        let deco = DecoColors::from_editor(&self.editor);
        let (mode, kind) = mode_name(self.mode());
        let tab = self.active_tab().cloned();
        let file = tab.as_ref().map(|t| t.file);
        if self.held.0 != file {
            self.held = (file, [0.0; 2]);
        }
        let name = tab.as_ref().and_then(|t| t.path.as_deref()).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let filetype = name.as_deref().zip(tab.as_ref().and_then(|t| t.language.as_deref())).map(|(n, kind)| (kind.to_owned(), IconTheme::get().file_icon(n).to_owned()));
        let (line, column, lines) = self.active().map_or((1, 1, 1), |v| {
            let at = v.cursors.first().map(|c| c.pos).unwrap_or_default();
            let text = v.lines.iter().find(|l| l.number == at.line).map(|l| l.text.as_ref()).unwrap_or_default();
            let column = text.get(..at.byte as usize).map_or(0, |t| t.chars().count());
            (i64::from(at.line) + 1, column + 1, i64::from(v.line_count))
        });
        let bar = status_bar::Bar {
            mode,
            mode_color: Some(status_bar::mode_color(kind)),
            branch: None,
            file: status_bar::file_label(name.as_deref().unwrap_or(NO_NAME), tab.is_some_and(|t| t.modified), false),
            problems: self.help.counts.then(|| self.decos.totals()).map(|p| (p.errors, p.warnings)),
            problem_colors: [deco.error, deco.warning],
            filetype,
            progress: status_bar::progress_text(line, lines),
            position: format!("{line}:{column}"),
            held: self.held.1,
        };
        let hits = status_bar::paint(&painter, rect, &bar, &Palette::of(chrome), &font, &mut self.icons);
        self.held.1 = hits.held;
        if let Some(counts) = hits.counts {
            let resp = ui.interact(counts, egui::Id::unique("eshvi-problems"), Sense::CLICK);
            if resp.clicked() {
                self.send(Command::Do(Do::Problems));
            }
            if resp.hovered() {
                show_strip_tooltip(ui.ctx(), counts, "Problems (⇧⌘M)");
            }
        }
        // What the language servers are at, where there is room between the two sides.
        if let Some(work) = self.help.progress.first().filter(|_| hits.right_start - hits.left_end > 100.0) {
            let at = Pos2::new(hits.left_end + 18.0, rect.center().y);
            let text = format!("{}: {}", work.server, work.task);
            status_bar::paint_work(&painter, at, hits.right_start - 60.0, chrome.fg, &chrome, font, work.percent, &text);
        }
    }

    // The file picker.

    pub(super) fn pick_files(&mut self, ctx: &egui::Context) {
        self.pickers += 1;
        self.help.unsaved.clear();
        let cwd = self.folder.clone().or_else(|| self.explorer.active().map(Path::to_path_buf));
        let Some(cwd) = cwd else {
            return self.editor.push_message("wmsg", "There is no folder to look for files in. File › Open Folder… opens one.");
        };
        let folders = self.explorer.folders();
        // The open files come first, but not the one that shows.
        let current = self.active_tab().and_then(|t| t.path.clone());
        self.offered = self.tabs.iter().filter_map(|t| t.path.clone()).filter(|p| Some(p) != current.as_ref()).collect();
        let items = self.offered.iter().map(|p| PickerItem {
            text: ui::folders::shown(p, &cwd, &folders).unwrap_or_else(|| p.display().to_string()),
            path: Some(p.to_string_lossy().into_owned()),
            group: Some("buffer".into()),
            ..PickerItem::default()
        });
        let open = PickerOpen {
            id: self.pickers,
            title: "Go to file".into(),
            source: "smart".into(),
            items: items.collect(),
            folders: folders.into_iter().filter(|(_, f)| *f != cwd).collect(),
            cwd: cwd.to_string_lossy().into_owned(),
            files: true,
            multi: true,
            exclude: current.map(|p| p.to_string_lossy().into_owned()),
            preview: true,
            ..PickerOpen::default()
        };
        self.picker.open_gated(ctx, open, &|_| true);
    }

    pub(super) fn show_picker(&mut self, ctx: &egui::Context, metrics: CellMetrics) {
        // (A question comes first.)
        if !self.picker.is_open() || !self.questions.is_empty() {
            return;
        }
        let theme = PopupTheme::from_editor(&self.editor);
        let deco = DecoColors::from_editor(&self.editor);
        let colors = self.colors();
        let look = Look {
            theme: &theme,
            chrome: &Chrome::from_editor(&self.editor),
            fonts: &self.fonts,
            metrics,
            area: self.room,
            code: &CodeTheme::from_editor(&self.editor, theme.accent),
            problems: [deco.error, deco.warning, deco.info],
            preview: self.config.picker.preview,
            syntax: Some(&colors),
        };
        for action in self.picker.show(ctx, &look, &mut self.icons) {
            self.picked(ctx, action);
        }
    }

    fn picked(&mut self, ctx: &egui::Context, action: picker::Action) {
        use picker::Action;
        match action {
            Action::Opened(id) => self.picker.typed(ctx, id, &[]),
            Action::Preview { request, .. } => {
                if let Subject::Path(path) = request.key {
                    let text = self.help.unsaved.iter().find(|(p, _)| p.as_os_str() == path.as_str()).map(|(_, text)| text.clone());
                    self.previews.ask(request.req, path, text, request.lnum, self.theme.clone());
                }
            }
            Action::Cancel(_) => self.picker.close(),
            Action::Accept { id, chosen, how } if self.picker.id() == Some(id) => {
                self.picker.close();
                self.explorer.focused = false;
                // (Several, "quickfix", are opened: there is no such list yet.)
                for file in chosen {
                    let own = file.idx.and_then(|i| self.offered.get(i.checked_sub(1)?).cloned());
                    let Some(path) = file.path.map(Into::into).or(own) else { continue };
                    let at = file.lnum.map(|l| Pos::new(l.saturating_sub(1) as u32, file.col.unwrap_or(1).saturating_sub(1) as u32));
                    let beside = match how {
                        "vsplit" => Some(Side::Right),
                        "split" => Some(Side::Down),
                        _ => None,
                    };
                    let beside = beside.zip(self.frame.as_ref()).map(|(side, f)| (f.active, side));
                    self.send(Command::Open { path, at, beside });
                }
            }
            Action::Query { id, gen, text } => self.send(Command::PickerQuery { id: query_id(id, gen), text }),
            Action::Accept { .. } | Action::Selected { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_of_the_same_name_say_their_folder() {
        let tab = |n, path: &str| Tab { file: FileId(n), path: (!path.is_empty()).then(|| path.into()), modified: false, language: None };
        assert_eq!(labels(&[tab(1, "/w/a/lib.rs"), tab(2, "/w/b/lib.rs"), tab(3, "/w/main.rs"), tab(4, "")]), ["lib.rs — a", "lib.rs — b", "main.rs", "Untitled"]);
    }
}
