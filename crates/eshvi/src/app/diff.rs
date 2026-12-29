//! The diff view: what was changed in files, over the splits until it is closed.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ed_proto::{Command, Do, Pos, Swap};
use egui::{Event, Key, Modifiers, Rect};
use ui::diff_view::{self, Action, Coloring, DiffColors, DiffView, Edit, Look, Mode, Options, Request};
use ui::focus::Focus;
use ui::renderer::GridRenderer;
use ui::style::Chrome;

use super::Window;
use crate::menu::Act;

pub struct Diff {
    pub view: DiffView,
    /// The file that showed when it was opened: it goes when another one does.
    under: Option<PathBuf>,
    /// It is an edit that an agent waits for an answer about (`claude.rs`).
    pub proposal: Option<u64>,
    /// It is what `:Replace` would do (`replace.rs`), as it is to be done.
    pub swaps: Option<Vec<Swap>>,
    /// `:` was typed in it: the command line has the keyboard (`true`), or will have.
    command: Option<bool>,
}

impl Window {
    pub(super) fn open_diff(&mut self, ctx: &egui::Context, request: Request) {
        if !self.typing_done() {
            return;
        }
        self.reveal_text();
        self.leave_proposal();
        let options = Options { layout: self.diff_layout, context: self.config.diff.context, split: self.diff_split, ..Options::default() };
        let mut view = DiffView::new(request, options, super::repaint(ctx));
        view.writable = true;
        self.diff = Some(Diff { view, under: self.active_path(), proposal: None, swaps: None, command: None });
        self.set_focus(Focus::Diff);
        self.diff_opened = true;
        ctx.request_repaint();
    }

    /// Its layout, and where its sides divide, are the next one's.
    pub(super) fn close_diff(&mut self) {
        self.leave_proposal();
        let Some(diff) = self.diff.take() else { return };
        (self.diff_layout, self.diff_split) = (diff.view.layout, diff.view.split);
        if self.focus == Focus::Diff {
            self.set_focus(Focus::Editor);
        }
    }

    /// Another file shows now: that is what is wanted on the screen.
    pub(super) fn follow_diff(&mut self) {
        let shown = self.active_path();
        if self.diff.as_ref().is_some_and(|d| d.under != shown) {
            if self.typing_done() {
                return self.close_diff();
            }
            // (What was typed and can't be written is still there to see.)
            if let Some(diff) = &mut self.diff {
                diff.under = shown;
            }
        }
    }

    /// What is typed in the view is written, or didn't change anything. `false`: it can't be,
    /// and the typing goes on.
    pub(super) fn typing_done(&mut self) -> bool {
        let Some(diff) = &mut self.diff else { return true };
        if let Some(Action::Edit(edit)) = diff.view.finish_typing() {
            if !self.change_proposal(&edit) && !self.change_replacing(&edit) {
                self.diff_edit(edit);
            }
        }
        !self.typing_in_diff()
    }

    pub(super) fn typing_in_diff(&self) -> bool {
        self.diff.as_ref().is_some_and(|d| d.view.is_typing())
    }

    pub(super) fn active_path(&self) -> Option<PathBuf> {
        self.active_tab().and_then(|t| t.path.clone())
    }

    /// A menu's item while the view has the keyboard. Whether it was for the view.
    pub(super) fn act_in_diff(&mut self, ctx: &egui::Context, act: Act) -> bool {
        if self.focus != Focus::Diff {
            return false;
        }
        let Some(diff) = &mut self.diff else { return false };
        if diff.view.is_typing() {
            match act {
                Act::Do(Do::Undo | Do::Redo) => diff.view.undo_typing(act == Act::Do(Do::Undo)),
                Act::Paste => {
                    if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                        diff.view.paste(&text);
                    }
                }
                Act::Save => drop(self.typing_done()),
                Act::Do(Do::Cut | Do::SelectAll) => {}
                Act::Do(Do::Copy) => ctx.copy_text(diff.view.selected_text().unwrap_or_default()),
                // (They are about the changes as they are.)
                Act::Do(Do::Find | Do::NextChange | Do::PreviousChange) | Act::Close => return !self.typing_done() || self.act_in_diff(ctx, act),
                _ => return false,
            }
            return true;
        }
        match act {
            Act::Do(Do::Find) => diff.view.open_find(),
            Act::Do(Do::FindNext) => diff.view.find_step(true),
            Act::Do(Do::FindPrevious) => diff.view.find_step(false),
            Act::Do(Do::NextChange) => diff.view.goto_change(true),
            Act::Do(Do::PreviousChange) => diff.view.goto_change(false),
            // (The file under the view isn't seen now. Its own keys stage and discard.)
            Act::Do(Do::StageChange | Do::UndoChange) => {}
            Act::Do(Do::Copy) => {
                if let Some(text) = diff.view.selected_text() {
                    ctx.copy_text(text);
                }
            }
            Act::Close => self.leave_diff(ctx),
            _ => return false,
        }
        true
    }

    /// A key while the view has the keyboard. Whether it was one.
    pub(super) fn diff_key(&mut self, ctx: &egui::Context, event: &Event) -> bool {
        if let Some(diff) = self.diff.as_mut().filter(|d| d.view.is_typing()) {
            if *event == Event::Copy {
                return self.act_in_diff(ctx, Act::Do(Do::Copy));
            }
            if matches!(event, Event::Key { key: Key::Escape, pressed: true, .. }) {
                self.messages.dismiss_all(&mut self.editor);
            }
            if let Some(action) = diff.view.typing_event(event) {
                self.diff_action(ctx, action);
            }
            return matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Ime(_));
        }
        match event {
            Event::Key { key, pressed: true, modifiers, .. } => {
                if *key == Key::Escape {
                    self.messages.dismiss_all(&mut self.editor);
                }
                if ours(*key, *modifiers) {
                    if let Some(action) = self.diff.as_mut().and_then(|d| d.view.key(*key, *modifiers)) {
                        self.diff_action(ctx, action);
                    }
                }
                true
            }
            Event::Copy => self.act_in_diff(ctx, Act::Do(Do::Copy)),
            _ => false,
        }
    }

    /// The user closes it, which is an answer where one is waited for.
    fn leave_diff(&mut self, ctx: &egui::Context) {
        if !self.typing_done() {
            return;
        }
        if self.diff.as_ref().is_some_and(|d| d.proposal.is_some()) {
            self.reject_proposal(ctx);
        } else {
            self.close_diff();
        }
    }

    fn diff_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Close => self.leave_diff(ctx),
            Action::Open { .. } | Action::TooLarge(_) if !self.typing_done() => {}
            Action::Open { path, line } => {
                self.close_diff();
                self.open_file(path, Some(Pos::new(line.saturating_sub(1) as u32, 0)));
            }
            Action::TooLarge(file) => {
                let Some(top) = self.diff.as_ref().map(|d| d.view.top.clone()) else { return };
                self.close_diff();
                self.open_file(top.join(file.path), None);
            }
            Action::Typing { path } => {
                // (The file is written when it is done: changes that aren't saved would be in its way.)
                let top = self.diff.as_ref().filter(|d| !d.view.mode.is_planned()).map(|d| d.view.top.clone());
                if top.is_some_and(|top| self.would_lose(&top, std::iter::once(&path))) {
                    if let Some(diff) = &mut self.diff {
                        diff.view.forget_typing();
                    }
                }
            }
            Action::Command => {
                if let Some(diff) = &mut self.diff {
                    diff.command = Some(false);
                }
                self.focus = Focus::Editor;
                self.send(Command::Keys(":".into()));
            }
            Action::ReplaceAll => self.replace_shown(),
            Action::Edit(edit) if self.edit_proposal(ctx, &edit) || self.change_replacing(&edit) => {}
            Action::Edit(edit) => self.diff_edit(edit),
        }
    }

    fn diff_edit(&mut self, edit: Edit) {
        let Some(top) = self.diff.as_ref().map(|d| d.view.top.clone()) else { return };
        match &edit {
            Edit::Revert { path, start, expect, put } => return self.revert_in(&top, path, *start, (expect, put)),
            // (What it is compared with goes on.)
            Edit::Accept { path } => return self.agents.changes.accept(&top, std::slice::from_ref(path)),
            _ => {}
        }
        let files = match &edit {
            Edit::Files { paths, .. } => paths.clone(),
            edit => vec![edit.path().to_owned()],
        };
        let lost = edit.discards() && self.would_lose(&top, files.iter());
        match edit.git_op() {
            Some(op) if !lost => self.run_git_in(&top, op),
            _ => {
                if let Some(diff) = &mut self.diff {
                    diff.view.cancel_edit();
                }
            }
        }
    }

    /// Draw it in the splits' place, and do what it asks for.
    pub(super) fn show_diff(&mut self, ui: &mut egui::Ui) {
        // (The command line has been and gone: the keyboard is the view's again.)
        let typing = !self.editor.cmdline.is_empty();
        if let Some(diff) = &mut self.diff {
            match (diff.command, typing) {
                (Some(false), true) => diff.command = Some(true),
                (Some(true), false) => {
                    diff.command = None;
                    if self.focus == Focus::Editor {
                        self.focus = Focus::Diff;
                    }
                }
                _ => {}
            }
        }
        let ctx = ui.ctx().clone();
        let chrome = Chrome::from_editor(&self.editor);
        let theme = self.code_colors();
        let (m, bar_h, ui_font) = (self.renderer.metrics(), self.strip_height(), self.panel_font(false));
        let covered = self.edges(&ctx);
        let Some(mut diff) = self.diff.take() else { return };
        let view = &mut diff.view;
        view.poll();
        if view.mode == Mode::Agents {
            if let Some(place) = self.agents.changes.place(&view.top) {
                view.rebase(&place.base);
            }
        }
        view.set_coloring(Some(Coloring { theme, fg: chrome.fg }));
        if let Some(wait) = view.tick(Instant::now()) {
            ctx.request_repaint_after(wait);
        }
        // (A popup over it has the mouse, and an edge that is being dragged.)
        let under = ui.layer_id();
        let popup = ctx.input(|i| i.pointer.latest_pos()).and_then(|p| ctx.layer_id_at(p)).is_some_and(|l| l != under);
        view.busy = popup || ctx.dragged_id().is_some();
        view.bar_drag = self.scrollbars.dragging();
        view.covered = covered;
        if ctx.input(|i| i.pointer.any_pressed() && i.pointer.latest_pos().is_some_and(|p| self.room.contains(p))) && !popup && !view.bar_drag {
            self.set_focus(Focus::Diff);
        }
        let fonts = &self.fonts;
        let code = |bold: bool, italic: bool| fonts.font_id(bold, italic);
        let colors = DiffColors::from_editor(&self.editor);
        let look = Look { chrome, colors, ui: ui_font, code: &code, row_h: m.height, char_w: m.width, bar_h, too_large: "Open the file" };
        let actions = view.show(ui, self.room, &look, self.focus == Focus::Diff);
        self.diff = Some(diff);
        for action in actions {
            self.diff_action(&ctx, action);
        }
    }

    /// Where the side bar and the agent panel are resized, as far as that is inside the splits or
    /// the bottom panel.
    pub(super) fn edges(&self, ctx: &egui::Context) -> Vec<Rect> {
        let grab = ctx.global_style().interaction.resize_grab_radius_side;
        let left = Rect::from_min_max(self.room.min, egui::Pos2::new(self.room.min.x + grab, f32::INFINITY));
        let agents = self.agents.panel.rect.filter(|_| self.agents.panel.shown);
        let right = agents.map(|r| Rect::from_min_max(egui::Pos2::new(r.min.x - grab, r.min.y), egui::Pos2::new(r.min.x + grab, r.max.y)));
        self.explorer.visible.then_some(left).into_iter().chain(right).collect()
    }

    pub(super) fn code_colors(&mut self) -> Arc<dyn ui::code::CodeColors> {
        let colors = self.colors();
        let same = |c: &Arc<crate::theme::Colors>| Arc::ptr_eq(&c.theme, &colors.theme) && Arc::ptr_eq(&c.languages, &colors.languages);
        if !self.diff_colors.as_ref().is_some_and(same) {
            self.diff_colors = Some(Arc::new(colors));
        }
        self.diff_colors.clone().expect("it was made")
    }
}

/// The keys with ⌃ that the view knows. (Those with ⌘ are the menus'.)
fn ours(key: Key, m: Modifiers) -> bool {
    !m.mac_cmd && (!m.ctrl || matches!(key, Key::D | Key::U | Key::F | Key::B | Key::E | Key::Y))
}

/// The view's text fields.
pub fn has_field(id: egui::Id) -> bool {
    id == diff_view::find_id()
}
