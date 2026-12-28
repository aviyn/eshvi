//! The splits: their text, the rows with their files' names, the lines between them, and the
//! mouse on all of these.

use std::time::{Duration, Instant};

use ed_proto::{Command, Do, FileId, Frame, Mode, Place, Pos, Press, Scope, Tab, ViewFrame, ViewId};
use egui::{CursorIcon, Modifiers, Pos2, Rect, Sense, Vec2};
use grid::{Cursor, Scrolled};
use ui::focus::Focus;
use ui::icons::IconTheme;
use ui::input::{wheel_step, WHEEL_NOTCH_ROWS};
use ui::renderer::{rgb, GridRenderer, LayerStyle};
use ui::scrollbar::{Bar, Target};
use ui::style::{self, Chrome, SplitButton};
use ui::tab_strip::{cut_title, show_strip_tooltip};

use super::{grid_of, OnGrid, Window, NO_NAME};
use crate::splits::{self, Placed, Splits};
use crate::text::{self, Lit};

/// What the mouse moves with its button down.
pub enum Drag {
    /// The end of a selection.
    Text { view: ViewId, last: Pos },
    /// A line between two splits, from its place `start`.
    Line { id: u32, across: bool, start: f32, at: f32 },
    /// A split, by its file's name. It is only a click until it has moved a little.
    Header { view: ViewId, from: Pos2, moving: bool },
    /// A file by its tab, to a split or beside one.
    Tab { file: FileId, from: Pos2, moving: bool },
}

/// How far a header or a tab is moved before it is a drag.
const SLACK: f32 = 6.0;
/// The dot of a file that isn't saved.
const DOT: f32 = 3.0;

/// Clicks and drags, without egui's focus (which Tab would move to).
fn mouse() -> Sense {
    Sense::CLICK | Sense::DRAG
}

/// The mouse as it is in this frame.
struct Mouse {
    pos: Option<Pos2>,
    pressed: bool,
    middle: bool,
    down: bool,
    modifiers: Modifiers,
}

/// What the mouse is on.
enum Over {
    Text(Placed),
    Header(Placed),
    /// Of its header.
    Button(Placed),
    Eye(Placed),
    /// The page that is shown instead of its text.
    Page(Placed),
    Line(splits::Line),
}

impl Window {
    /// The height of every strip of tabs or buttons, as in Eshvi-n.
    pub(super) fn strip_height(&self) -> f32 {
        (self.explorer.font_size * 2.4).round()
    }

    /// The panels' font.
    pub(super) fn panel_font(&self, bold: bool) -> egui::FontId {
        let mut font = self.fonts.sidebar_font_id(bold);
        font.size = self.explorer.font_size;
        font
    }

    pub(super) fn show_splits(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let painter = ui.painter_at(self.room);
        painter.rect_filled(self.room, 0.0, rgb(self.theme.background));
        self.renderer.begin_frame(&ctx, &self.editor);
        if let Some(last) = self.scroll_clock {
            let now = Instant::now();
            let on = self.renderer.animate_scroll(now.duration_since(last).as_secs_f32());
            self.scroll_clock = on.then_some(now);
            if on {
                ctx.request_repaint();
            }
        }
        let Some(frame) = &self.frame else { return };
        let m = self.renderer.metrics();
        let cell = Vec2::new(m.width, m.height);
        let header = (self.strip_height() * 0.7).round();
        self.splits = splits::place(frame, self.room, header, cell);
        let fast = self.pace.fast(Instant::now());
        self.fill(&ctx, cell, fast);
        if self.pace.fast(Instant::now()).is_some() || fast.is_some() {
            // (The cursor comes back by itself.)
            ctx.request_repaint();
        }

        // (Made in this order: of two in the same place, the later one has the mouse.)
        let mut over = None;
        for placed in self.splits.placed.clone() {
            let on = |rect: Rect, what: &str| ui.interact(rect, egui::Id::unique(("eshvi-split", what, placed.view.0)), mouse()).contains_pointer();
            if self.pages.get(placed.view).is_some() {
                // (Its links and text have the mouse themselves.)
                if ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| placed.text.contains(p) && !super::popup_at(&ctx, p)) {
                    over = Some(Over::Page(placed));
                }
            } else if on(placed.text, "text") {
                over = Some(Over::Text(placed));
            }
            if on(placed.header, "header") {
                let is_at = |rect: Rect| ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| rect.contains(p));
                over = Some(if is_at(split_button(&placed)) {
                    Over::Button(placed)
                } else if self.has_eye(placed.view) && is_at(eye_button(&placed)) {
                    Over::Eye(placed)
                } else {
                    Over::Header(placed)
                });
            }
        }
        for line in self.splits.lines.clone() {
            if ui.interact(line.grab, egui::Id::unique(("eshvi-line", line.id)), mouse()).contains_pointer() {
                over = Some(Over::Line(line));
            }
        }

        self.look_under_mouse(&ctx, over.as_ref());
        self.follow_mouse(&ctx, over.as_ref());
        self.follow_wheel(&ctx, over.as_ref());

        let (blink_on, next) = self.blink.state(&self.editor);
        if let Some(next) = next.filter(|_| self.focused) {
            ctx.request_repaint_after(next);
        }
        let active = self.frame.as_ref().map(|f| f.active);
        let typing_here = self.focused && self.focus == Focus::Editor && !self.picker.is_open();
        for placed in self.splits.placed.clone() {
            if self.pages.get(placed.view).is_some() {
                self.show_page(ui, &painter, &placed);
                self.paint_header(&painter, &placed, over.as_ref());
                continue;
            }
            let clip = painter.with_clip_rect(placed.text.with_max_x(placed.edge).intersect(painter.clip_rect()));
            let shade = self.shown.get(&placed.view).map_or(0, |s| text::shade(s.shown.gutter));
            let width = (shade as f32 * self.renderer.metrics().width).round();
            let style = LayerStyle { edge: Some((width, rgb(self.theme.gutter()))), full: Some((placed.edge, rgb(self.theme.cursor_line()))), ..LayerStyle::default() };
            self.renderer.paint_grid(&clip, &self.editor, grid_of(placed.view), placed.text.min, style);
            let cursor = self.shown.get(&placed.view).is_some_and(|s| s.shown.cursor.is_some());
            let active = active.filter(|a| *a != placed.view || fast != Some(placed.view));
            if active == Some(placed.view) && cursor && self.editor.cmdline.is_empty() && (blink_on || !typing_here) {
                self.renderer.paint_cursor(&clip, &self.editor, placed.text.min, typing_here);
            }
            // The others look as the main one does, which may not show itself.
            if active == Some(placed.view) && self.editor.cmdline.is_empty() && (blink_on || !typing_here) {
                let main = self.editor.cursor;
                for (row, col) in self.shown.get(&placed.view).map(|s| s.shown.others.clone()).unwrap_or_default() {
                    self.editor.cursor = Cursor { grid: grid_of(placed.view), row, col };
                    self.renderer.paint_cursor(&clip, &self.editor, placed.text.min, typing_here);
                }
                self.editor.cursor = main;
            }
            self.paint_header(&painter, &placed, over.as_ref());
        }
        self.paint_lines(&painter, over.as_ref());
        self.paint_landing(&ctx, &painter);
        let grids = &self.editor.grids;
        self.renderer.retain_grids(&|id| grids.contains_key(&id));
    }

    /// Put the text on the grids, and tell the engine how much room each split has.
    fn fill(&mut self, ctx: &egui::Context, cell: Vec2, fast: Option<ViewId>) {
        let Some(frame) = &self.frame else { return };
        let there = |view: &ViewId| frame.views.iter().any(|v| v.view == *view);
        if self.stale {
            self.shown.retain(|v, _| there(v));
            self.sizes.retain(|v, _| there(v));
            let grids: Vec<u64> = frame.views.iter().map(|v| grid_of(v.view)).collect();
            self.editor.grids.retain(|id, _| grids.contains(id));
        }
        let mut glides = false;
        for view in &frame.views {
            let Some(placed) = self.splits.get(view.view) else { continue };
            let size = placed.cells(cell);
            let room = (size.1 as u32, size.0.saturating_sub(text::gutter(view) + text::SPARE).max(1) as u32);
            if self.sizes.insert(view.view, room) != Some(room) {
                self.engine.send(Command::ViewSize { view: view.view, rows: room.0, columns: room.1 });
            }
            let before = self.shown.get(&view.view);
            let lit = Lit { fast: fast == Some(view.view), ..self.lit(frame, view) };
            if !self.stale && before.is_some_and(|b| b.size == size && b.lit == lit) {
                continue;
            }
            let grid = grid_of(view.view);
            let before = before.filter(|b| b.file == view.file && b.size == size);
            let shown = text::fill(&mut self.editor, &mut self.inks, &self.theme, view, &lit, grid, size.0, size.1, before.map(|b| &b.shown));
            if let Some(before) = before.filter(|b| b.shown.columns == shown.columns) {
                let rows = text::moved(&before.shown, &shown);
                // The keyboard pushing the cursor along at the edge: it stays in its row, so the
                // text steps. A glide at the keys' rate would shake that line.
                let pushed = rows.abs() <= 2 && before.shown.cursor.map(|c| c.0) == shown.cursor.map(|c| c.0);
                let by_mouse = self.scrolled.is_some_and(|t| t.elapsed() < Duration::from_millis(250));
                if by_mouse {
                    // (With no line that is still there, as many as the lines are apart.)
                    let line = |shown: &text::Shown| shown.rows.first().map_or(0, |r| r.0);
                    let far = if rows == 0 { line(&before.shown).abs_diff(line(&shown)) as f32 } else { rows.abs() as f32 };
                    // (The other splits stand still, and say nothing of this one's pace.)
                    if far > 0.0 {
                        self.pace.moved(view.view, far, Instant::now());
                    }
                }
                if rows != 0 && self.config.editor.smooth_scroll && (by_mouse || !pushed) {
                    for (row, cells) in &before.shown.plain {
                        self.renderer.leave_as(ctx, &self.editor, grid, *row, cells);
                    }
                    self.renderer.begin_scroll(Scrolled { grid, top: 0, bot: size.1, rows });
                    glides = true;
                } else if rows != 0 {
                    self.renderer.end_scroll(grid);
                }
            } else {
                self.renderer.end_scroll(grid);
            }
            if view.view == frame.active {
                if let Some((row, col)) = shown.cursor {
                    self.editor.cursor = Cursor { grid, row, col };
                }
            }
            self.shown.insert(view.view, OnGrid { file: view.file, size, lit, shown });
        }
        self.editor.mode_idx = text::mode_index(frame.mode);
        self.stale = false;
        if glides {
            // (The clock starts now, not at the last frame, which may be long ago.)
            self.scroll_clock.get_or_insert_with(Instant::now);
        }
    }

    /// The blocks that the mouse and the cursor are in have a line at their edge.
    fn lit(&self, frame: &Frame, view: &ViewFrame) -> Lit {
        let pointed = self.pointed.filter(|(v, _)| *v == view.view).map(|(_, line)| line);
        let cursor = view.cursors.first().filter(|_| frame.active == view.view).map(|c| c.pos.line);
        let mut scopes: Vec<Scope> = [pointed, cursor].into_iter().flatten().filter_map(|line| text::scope_at(view, line)).collect();
        scopes.dedup();
        let typing = frame.active == view.view && matches!(frame.mode, Mode::Insert | Mode::Replace);
        Lit { arrows: self.on_gutter == Some(view.view), scopes, typing, fast: false }
    }

    // The mouse.

    /// The place in the text of `view` nearest to `pos`.
    fn pos_in(&self, view: ViewId, pos: Pos2) -> Option<Pos> {
        let placed = self.splits.get(view)?;
        let shown = &self.shown.get(&view)?.shown;
        let frame = self.frame.as_ref()?.views.iter().find(|v| v.view == view)?;
        let m = self.renderer.metrics();
        let at = pos - placed.text.min;
        let row = (at.y / m.height).floor().max(0.0) as usize;
        let last = shown.rows.len().saturating_sub(1);
        // (Outside of the split, the row at that edge.)
        let row = if placed.text.y_range().contains(pos.y) { row } else { row.min(last) };
        Some(text::pos_at(frame, shown, row, at.x / m.width))
    }

    /// The cell of a split's text that `pos` is on.
    fn cell_at(&self, placed: &Placed, pos: Pos2) -> (usize, usize) {
        let m = self.renderer.metrics();
        let at = (pos - placed.text.min).max(Vec2::ZERO);
        ((at.y / m.height) as usize, (at.x / m.width) as usize)
    }

    /// The line whose fold the mouse is on.
    fn fold_at(&self, over: Option<&Over>, pos: Pos2) -> Option<(ViewId, u32)> {
        let Some(Over::Text(placed)) = over else { return None };
        let (row, col) = self.cell_at(placed, pos);
        text::fold_at(&self.shown.get(&placed.view)?.shown, row, col).map(|line| (placed.view, line))
    }

    /// While the mouse is on the line numbers, every line that can be folded has its arrow. And
    /// the block that it is in has a line at its edge.
    fn look_under_mouse(&mut self, ctx: &egui::Context, over: Option<&Over>) {
        let (pos, moved) = ctx.input(|i| {
            let moves = |e: &egui::Event| matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseWheel { .. });
            (i.pointer.hover_pos(), i.events.iter().any(moves))
        });
        self.pointing |= moved;
        let (mut on_gutter, mut pointed) = (None, None);
        if let (Some(Over::Text(placed)), Some(pos), None) = (over, pos, &self.drag) {
            if let Some(OnGrid { shown, .. }) = self.shown.get(&placed.view) {
                let (row, col) = self.cell_at(placed, pos);
                on_gutter = (col < shown.gutter).then_some(placed.view);
                pointed = shown.rows.get(row).filter(|_| self.pointing).map(|(line, _)| (placed.view, *line));
            }
        }
        if (on_gutter, pointed) != (self.on_gutter, self.pointed) {
            (self.on_gutter, self.pointed) = (on_gutter, pointed);
            ctx.request_repaint();
        }
    }

    fn follow_mouse(&mut self, ctx: &egui::Context, over: Option<&Over>) {
        let mouse = ctx.input(|i| Mouse {
            pos: i.pointer.latest_pos(),
            pressed: i.pointer.primary_pressed(),
            middle: i.pointer.button_pressed(egui::PointerButton::Middle),
            down: i.pointer.primary_down(),
            modifiers: i.modifiers,
        });
        let Some(pos) = mouse.pos else { return };
        match over {
            Some(Over::Header(p) | Over::Button(p) | Over::Eye(p)) if mouse.middle && !self.is_active(p.view) => self.send(Command::CloseView(p.view)),
            _ => {}
        }
        if self.scrollbars.dragging() {
            // (It has the mouse.)
        } else if let (true, Some(over)) = (mouse.pressed, over) {
            self.press(pos, mouse.modifiers, over);
        } else if mouse.down {
            self.drag_to(ctx, pos);
        }
        if !mouse.down {
            self.release(pos);
        }
        let icon = match (&self.drag, over) {
            (Some(Drag::Line { across, .. }), _) | (None, Some(Over::Line(splits::Line { across, .. }))) => {
                if *across { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical }
            }
            (Some(Drag::Header { moving: true, .. } | Drag::Tab { moving: true, .. }), _) => CursorIcon::Grabbing,
            (Some(Drag::Text { .. }), _) => CursorIcon::Text,
            (None, over) if self.fold_at(over, pos).is_some() => CursorIcon::PointingHand,
            (None, Some(Over::Text(_))) if !self.scrollbars.dragging() => CursorIcon::Text,
            (None, Some(Over::Button(_) | Over::Eye(_))) => CursorIcon::PointingHand,
            _ => return,
        };
        ctx.set_cursor_icon(icon);
    }

    fn press(&mut self, pos: Pos2, Modifiers { shift, alt, .. }: Modifiers, over: &Over) {
        self.set_focus(Focus::Editor);
        let times = self.clicks.press(Instant::now(), pos);
        match over {
            Over::Text(placed) => {
                if let Some((view, line)) = self.fold_at(Some(over), pos) {
                    self.send(Command::FocusView(view));
                    self.send(Command::ToggleFold { view, line });
                } else if let Some(at) = self.pos_in(placed.view, pos) {
                    self.send(Command::Pointer { view: placed.view, pos: at, press: if shift { Press::Extend } else if alt { Press::Add } else { Press::Down(times) } });
                    self.drag = (!alt || shift).then_some(Drag::Text { view: placed.view, last: at });
                }
            }
            Over::Button(placed) => match self.button_does(placed.view, alt) {
                // (The keyboard stays where it is.)
                SplitButton::Close => self.send(Command::CloseView(placed.view)),
                split => {
                    self.send(Command::FocusView(placed.view));
                    self.send(Command::Do(if split == SplitButton::Down { Do::SplitDown } else { Do::SplitRight }));
                }
            },
            Over::Eye(placed) => self.toggle_page_of(placed.view, alt),
            // (One beside its text doesn't take the keyboard from that.)
            Over::Page(placed) => {
                if self.pages.get(placed.view).is_some_and(|p| !p.beside) {
                    self.send(Command::FocusView(placed.view));
                }
            }
            Over::Header(placed) => {
                self.send(Command::FocusView(placed.view));
                self.drag = Some(Drag::Header { view: placed.view, from: pos, moving: false });
            }
            Over::Line(line) if times == 2 => self.send(Command::BalanceSplits(Some(line.id))),
            Over::Line(line) => self.drag = Some(Drag::Line { id: line.id, across: line.across, start: line.at, at: line.at }),
        }
    }

    fn is_active(&self, view: ViewId) -> bool {
        self.frame.as_ref().is_some_and(|f| f.active == view)
    }

    /// What the button of a split's header does: the split whose tab is selected makes another,
    /// the others close. With ⌥ there is always another one, below.
    fn button_does(&self, view: ViewId, alt: bool) -> SplitButton {
        if alt {
            SplitButton::Down
        } else if self.is_active(view) {
            SplitButton::Right
        } else {
            SplitButton::Close
        }
    }

    fn drag_to(&mut self, ctx: &egui::Context, pos: Pos2) {
        let room = self.room;
        let mut command = None;
        match &mut self.drag {
            Some(Drag::Text { view, last }) => {
                let (view, last) = (*view, *last);
                // Above or below the split it goes on by itself.
                let Some(text) = self.splits.get(view).map(|p| p.text) else { return };
                let beyond = if pos.y < text.min.y { -1 } else { i32::from(pos.y > text.max.y) };
                if beyond != 0 {
                    self.scrolled = Some(Instant::now());
                    self.send(Command::Scroll { view, lines: beyond, columns: 0 });
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
                if let Some(at) = self.pos_in(view, pos).filter(|at| *at != last) {
                    self.drag = Some(Drag::Text { view, last: at });
                    command = Some(Command::Pointer { view, pos: at, press: Press::Drag });
                }
            }
            Some(Drag::Line { id, across, at, .. }) => {
                let to = Splits::share(room, *across, pos);
                let far = (to - *at).abs() * if *across { room.width() } else { room.height() };
                if far >= 1.0 {
                    *at = to;
                    command = Some(Command::ResizeSplit { divider: *id, at: to });
                }
            }
            Some(Drag::Header { from, moving, .. }) => *moving |= from.distance(pos) > SLACK && self.splits.placed.len() > 1,
            Some(Drag::Tab { from, moving, .. }) => *moving |= from.distance(pos) > SLACK,
            None => {}
        }
        command.into_iter().for_each(|c| self.send(c));
    }

    /// The scroll bars of the last frame, of the text and of the panels: they have the mouse
    /// before what they are on.
    pub(super) fn follow_bars(&mut self, ctx: &egui::Context) {
        let (pos, pressed, down) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed(), i.pointer.primary_down()));
        let Some(pos) = pos else { return };
        let moved = if pressed && !super::popup_at(ctx, pos) {
            self.scrollbars.press(pos).1
        } else if down {
            self.scrollbars.drag_to(pos)
        } else {
            self.scrollbars.release();
            None
        };
        match moved {
            Some((Bar::Win(view), top)) if self.pages.get(ViewId(view as u32)).is_some() => self.pages.shown.scroll_to(view, top),
            Some((Bar::Win(view), line)) => {
                self.scrolled = Some(Instant::now());
                self.send(Command::ScrollTo { view: ViewId(view as u32), line: line.max(0) as u32 });
            }
            Some((Bar::Diff, y)) => {
                if let Some(diff) = &mut self.diff {
                    diff.view.scroll_to(y as f32);
                }
            }
            Some((Bar::Terminal(id), line)) => {
                if let Some(view) = self.bottom.panel.views.get(&id).or_else(|| self.agents.panel.views.get(&id)) {
                    view.scroll_to_line(line);
                }
            }
            None => {}
        }
    }

    fn release(&mut self, pos: Pos2) {
        match self.drag.take() {
            Some(Drag::Header { view, moving: true, .. }) => {
                if let Some((target, to, _)) = self.splits.drop_at(Some(view), pos) {
                    self.send(Command::MoveSplit { view, target, to });
                }
            }
            Some(Drag::Tab { file, moving: true, .. }) => {
                if let Some((view, to, _)) = self.splits.drop_at(None, pos) {
                    let beside = match to {
                        Place::Beside(side) => Some(side),
                        Place::Swap => None,
                    };
                    self.set_focus(Focus::Editor);
                    self.send(Command::ShowFile { file, view, beside });
                }
            }
            _ => {}
        }
    }

    /// `Esc` with the button down: as it was before.
    pub(super) fn end_drag(&mut self) {
        self.scrollbars.release();
        if let Some(Drag::Line { id, start, .. }) = self.drag.take() {
            self.send(Command::ResizeSplit { divider: id, at: start });
        }
    }

    fn follow_wheel(&mut self, ctx: &egui::Context, over: Option<&Over>) {
        if let Some(Over::Text(placed)) = over {
            let m = self.renderer.metrics();
            let mut moved = Vec2::ZERO;
            ctx.input(|i| {
                for event in &i.events {
                    if let egui::Event::MouseWheel { unit, delta, .. } = event {
                        moved += match unit {
                            egui::MouseWheelUnit::Point => Vec2::new(delta.x / m.width, delta.y / m.height),
                            egui::MouseWheelUnit::Line => *delta * WHEEL_NOTCH_ROWS,
                            egui::MouseWheelUnit::Page => *delta * placed.text.height() / m.height,
                        };
                    }
                }
            });
            if moved != Vec2::ZERO {
                let before = self.wheel.filter(|(v, _)| *v == placed.view).map_or(Vec2::ZERO, |(_, left)| left);
                // (Down the sheet is up the file.)
                self.wheel = Some((placed.view, before - moved));
            }
        }
        let Some((view, left)) = self.wheel else { return };
        let ((columns, x), (lines, y)) = (wheel_step(left.x), wheel_step(left.y));
        self.wheel = Some((view, Vec2::new(x, y)));
        if (columns, lines) != (0, 0) {
            self.scrolled = Some(Instant::now());
            self.send(Command::Scroll { view, lines: lines as i32, columns: columns as i32 });
        }
        if x.abs() >= 1.0 || y.abs() >= 1.0 {
            ctx.request_repaint();
        }
    }

    // Painting.

    /// The folders that a file is in and its name, for its split's header.
    fn header_parts(&self, tab: &Tab) -> (Vec<String>, String) {
        let Some(path) = &tab.path else { return (Vec::new(), NO_NAME.into()) };
        let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
        let parent = path.parent().unwrap_or(path);
        let inside = self.folder.as_deref().and_then(|f| ui::folders::shown(parent, f, &self.explorer.folders()));
        let shown = inside.unwrap_or_else(|| self.folders.show(parent));
        (shown.split('/').filter(|p| !p.is_empty()).map(str::to_owned).collect(), name)
    }

    fn paint_header(&mut self, painter: &egui::Painter, placed: &Placed, over: Option<&Over>) {
        let Some(frame) = &self.frame else { return };
        let Some(view) = frame.views.iter().find(|v| v.view == placed.view) else { return };
        let Some(tab) = self.tab(view.file).cloned() else { return };
        // (Beside the text, what the cursor is in is there.)
        let beside = self.pages.get(placed.view).is_some_and(|p| p.beside);
        let within = if beside { Vec::new() } else { view.within.clone() };
        let active = frame.active == placed.view;
        let chrome = Chrome::from_editor(&self.editor);
        let rect = placed.header;
        // (One split's name is on its tab, and nothing has to say which is the active one.)
        let alone = frame.views.len() == 1;
        let fill = rgb(self.theme.background);
        let wide = rect.with_max_x(placed.edge);
        painter.rect_filled(wide, 0.0, fill);
        // The active one of several stands out, in the accent's color while the keys go there.
        let typing_here = self.focused && self.focus == Focus::Editor;
        let (color, around) = match active {
            true if typing_here => (chrome.accent, chrome.fg),
            true => (chrome.fg, chrome.text(false)),
            false => (chrome.faint(), chrome.faint()),
        };
        if active && !alone && self.config.editor.split_bar {
            let bar = if typing_here { chrome.accent } else { chrome.dim(chrome.accent) };
            painter.rect_filled(wide.with_max_y(wide.min.y + 2.0), 0.0, bar);
        }
        let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
        let mut font = self.panel_font(false);
        font.size *= style::SMALL;
        let (mut dirs, mut name) = self.header_parts(&tab);
        if beside {
            (dirs, name) = (Vec::new(), format!("Preview {name}"));
        }
        let button = split_button(placed);
        let eye = self.has_eye(placed.view).then(|| eye_button(placed));
        let end = eye.unwrap_or(button).min.x - style::GAP;
        let from = rect.min.x + style::TAB_PAD;
        if alone {
            // As much of the end of it as there is room for.
            let parts: Vec<String> = dirs.into_iter().chain(within).collect();
            let shown = (0..parts.len()).find_map(|skip| {
                let text = (if skip > 0 { "… › " } else { "" }).to_owned() + &parts[skip..].join(" › ");
                let galley = painter.layout_no_wrap(text, font.clone(), chrome.faint());
                (galley.size().x <= end - from).then_some(galley)
            });
            if let Some(galley) = shown {
                painter.galley(Pos2::new(from, rect.center().y - galley.size().y / 2.0), galley, color);
            }
        } else {
            let icon = style::file_icon_size(&font);
            let icon_rect = Rect::from_center_size(Pos2::new(from + icon / 2.0, rect.center().y), Vec2::splat(icon));
            let file = IconTheme::get().file_icon(name.strip_prefix("Preview ").unwrap_or(&name));
            if active {
                self.paint_icon(&painter, file, icon_rect);
            } else {
                self.paint_icon_mono(&painter, file, icon_rect, color);
            }
            let mut x = icon_rect.max.x + style::GAP;
            // (A dot after the name while it isn't saved.)
            let dot = if tab.modified { style::GAP + 2.0 * DOT } else { 0.0 };
            let room = (end - x - dot).max(font.size);
            let name = cut_title(&painter, &name, &font, color, room);
            // As many of the folders as there is room for, the nearest ones.
            let before = (0..=dirs.len()).find_map(|skip| {
                let mut shown: Vec<&str> = dirs[skip..].iter().map(String::as_str).collect();
                if skip > 0 {
                    shown.insert(0, "…");
                }
                let text: String = shown.iter().map(|d| format!("{d} › ")).collect();
                let galley = painter.layout_no_wrap(text, font.clone(), around);
                (galley.size().x + name.size().x <= room).then_some(galley)
            });
            for galley in before.into_iter().chain([name]) {
                let size = galley.size();
                painter.galley(Pos2::new(x, rect.center().y - size.y / 2.0), galley, color);
                x += size.x;
            }
            if tab.modified {
                painter.circle_filled(Pos2::new(x + style::GAP + DOT, rect.center().y), DOT, color);
            }
            // What the cursor is in, as much of it as there is still room for, the innermost first.
            let room = end - x - dot;
            let code = (0..within.len()).find_map(|skip| {
                let text: String = (if skip > 0 { " › …" } else { "" }).chars().chain(within[skip..].iter().flat_map(|w| " › ".chars().chain(w.chars()))).collect();
                let galley = painter.layout_no_wrap(text, font.clone(), around);
                (galley.size().x <= room).then_some(galley)
            });
            if let Some(code) = code {
                painter.galley(Pos2::new(x + dot, rect.center().y - code.size().y / 2.0), code, color);
            }
        }
        if let Some(eye) = eye {
            let on = matches!(over, Some(Over::Eye(p)) if p.view == placed.view);
            let shown = self.pages.get(placed.view).is_some();
            style::paint_button_fill(&painter, eye, &chrome, fill, on, shown);
            style::paint_eye(&painter, eye.center(), (rect.height() * 0.5).round(), chrome.text(on || shown));
            if on {
                let tip = if shown { "Back to the Text (⇧⌘V)" } else { "Preview (⇧⌘V)" };
                show_strip_tooltip(painter.ctx(), eye, &format!("{tip}\n⌥ click: Preview Beside"));
            }
        }
        let on = matches!(over, Some(Over::Button(p)) if p.view == placed.view);
        let does = self.button_does(placed.view, painter.ctx().input(|i| i.modifiers.alt));
        style::split_button(&painter, does, button.center(), rect.height(), &chrome, fill, on);
        if on {
            let tip = match does {
                SplitButton::Right => "Split Right (⌘\\)\n⌥ click: Split Down",
                SplitButton::Down => "Split Down",
                SplitButton::Close => "Close Split\n⌥ click: Split Down",
            };
            show_strip_tooltip(painter.ctx(), button, tip);
        }
    }

    pub(super) fn paint_icon(&mut self, painter: &egui::Painter, icon: &str, rect: Rect) {
        let px = (rect.width() * painter.ctx().pixels_per_point()).round() as u32;
        if let Some(tex) = self.icons.get(painter.ctx(), icon, px) {
            painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), egui::Color32::WHITE);
        }
    }

    /// The same without its colors, in `tint`.
    fn paint_icon_mono(&mut self, painter: &egui::Painter, icon: &str, rect: Rect, tint: egui::Color32) {
        let px = (rect.width() * painter.ctx().pixels_per_point()).round() as u32;
        if let Some(tex) = self.icons.mono(painter.ctx(), icon, px) {
            painter.image(tex.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), tint);
        }
    }

    fn paint_lines(&self, painter: &egui::Painter, over: Option<&Over>) {
        let chrome = Chrome::from_editor(&self.editor);
        let mut lit = None;
        for line in &self.splits.lines {
            let dragged = matches!(self.drag, Some(Drag::Line { id, .. }) if id == line.id);
            let hovered = self.drag.is_none() && matches!(over, Some(Over::Line(l)) if l.id == line.id);
            if dragged || hovered {
                lit = Some(line);
                continue;
            }
            painter.line_segment([line.from, line.to], egui::Stroke::new(style::HAIRLINE, chrome.line()));
        }
        // (On top of those it meets.)
        if let Some(line) = lit {
            painter.line_segment([line.from, line.to], egui::Stroke::new(2.0, chrome.accent));
        }
    }

    /// The scroll bars of all that is on the screen.
    pub(super) fn paint_bars(&mut self, ui: &egui::Ui) {
        let under = self.agent_maximized();
        let views = self.frame.as_ref().map_or(&[][..], |f| &f.views).iter().filter(|_| self.diff.is_none() && !under);
        let (fg, bg) = (rgb(self.theme.foreground), rgb(self.theme.background));
        let texts = views.filter_map(|v| {
            let area = self.splits.get(v.view)?.text;
            if self.pages.get(v.view).is_some() {
                let (top, bottom, lines) = self.pages.shown.viewport(v.view.0.into())?;
                return Some(Target { bar: Bar::Win(v.view.0.into()), area, top, bottom, lines, fg, bg });
            }
            let last = v.lines.last().map_or(v.top_line, |l| l.number);
            Some(Target { bar: Bar::Win(v.view.0.into()), area, top: v.top_line.into(), bottom: i64::from(last) + 1, lines: v.line_count.into(), fg, bg })
        });
        let diff = self.diff.as_ref().filter(|_| !under).and_then(|d| d.view.scrollbar_target(fg, bg));
        let targets = texts.chain(diff).chain(std::mem::take(&mut self.bottom.bars)).chain(std::mem::take(&mut self.agents.bars)).collect();
        self.scrollbars.paint(ui.ctx(), ui.painter(), targets);
    }

    /// Where the split or the file that is dragged would go.
    fn paint_landing(&self, ctx: &egui::Context, painter: &egui::Painter) {
        let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else { return };
        let chrome = Chrome::from_editor(&self.editor);
        let split = match self.drag {
            Some(Drag::Header { view, moving: true, .. }) => Some(view),
            Some(Drag::Tab { file, moving: true, .. }) => {
                let name = self.tab(file).map_or_else(String::new, |t| self.header_parts(t).1);
                style::paint_dragged(ctx, pos, name, self.panel_font(false), chrome.shade(chrome.panel, style::ON), chrome.fg);
                None
            }
            _ => return,
        };
        let Some((_, to, rect)) = self.splits.drop_at(split, pos) else { return };
        let accent = chrome.accent;
        painter.rect_filled(rect, 0.0, accent.gamma_multiply(if to == Place::Swap { 0.15 } else { 0.22 }));
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, accent), egui::StrokeKind::Inside);
    }
}

/// The one beside it, where the file is Markdown.
fn eye_button(placed: &Placed) -> Rect {
    let button = split_button(placed);
    button.translate(Vec2::new(-button.width() - 2.0, 0.0))
}

/// The button at the right of a split's header.
fn split_button(placed: &Placed) -> Rect {
    let rect = placed.header;
    let size = style::button_size(rect.height());
    Rect::from_center_size(Pos2::new(rect.max.x - style::TAB_PAD * 0.5 - size / 2.0, rect.center().y), Vec2::splat(size))
}
