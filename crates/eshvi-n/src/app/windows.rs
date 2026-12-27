//! External windows (Neovim's `:wincmd T`-style OS windows) and the editor's scrollbars.

use super::*;

impl VimApp {
    /// External windows (`nvim_open_win` with `external = true`), as windows inside this one:
    /// resizing one resizes its grid, its button closes it, a click makes it Neovim's current
    /// window. (OS windows of their own would be egui viewports, whose renderer is one a
    /// thread: the newest Eshvi-n window's.)
    pub(super) fn show_external_windows(&mut self, ctx: &egui::Context) {
        let externals: Vec<(u64, i64)> = self
            .editor
            .windows
            .values()
            .filter(|w| w.kind == WindowKind::External && !w.hidden && self.editor.grids.contains_key(&w.grid))
            .map(|w| (w.grid, w.win))
            .collect();
        self.external_rects.clear();
        let m = self.renderer.metrics();
        let bg = rgb(self.editor.default_colors.bg);
        let chrome = style::Chrome::from_editor(&self.editor);
        let theme = crate::popup::PopupTheme::from_editor(&self.editor);
        let area = self.grid_area;
        for (grid, win) in externals {
            let Some(g) = self.editor.grids.get(&grid) else { continue };
            let (width, height) = (g.width(), g.height());
            let size = Vec2::new(width as f32 * m.width, height as f32 * m.height);
            let mut open = true;
            let shown = egui::Window::new("")
                .id(egui::Id::unique(("eshvi-external", win)))
                .title_bar(false)
                .default_pos(area.center() - size / 2.0)
                .default_size(size + Vec2::new(0.0, m.height))
                .constrain_to(area)
                .show(ctx, |ui| {
                    // A header to drag it by, with its close button.
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let (head, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), m.height), egui::Sense::hover());
                    let font = egui::FontId::proportional(13.0);
                    ui.painter().text(head.left_center(), egui::Align2::LEFT_CENTER, format!("Window {win}"), font, theme.dim_fg);
                    let at = head.right_center() - Vec2::new(m.height / 2.0, 0.0);
                    let button = Rect::from_center_size(at, Vec2::splat(style::button_size(m.height)));
                    let close = ui.interact(button, egui::Id::unique(("eshvi-external-close", win)), egui::Sense::click());
                    style::glyph_button(ui.painter(), style::Glyph::Cross, at, m.height, &chrome, theme.bg, close.hovered());
                    open = !close.clicked();
                    let rect = ui.available_rect_before_wrap();
                    let click = ui.allocate_rect(rect, egui::Sense::CLICK);
                    ui.painter().rect_filled(rect, 0.0, bg);
                    self.renderer.paint_grid(ui.painter(), &self.editor, grid, rect.min, LayerStyle::default());
                    if self.editor.cursor.grid == grid {
                        self.renderer.paint_cursor(ui.painter(), &self.editor, rect.min, self.focused);
                    }
                    (rect, click.is_pointer_button_down_on())
                });
            if let Some(shown) = shown {
                self.external_rects.push(shown.response.rect);
                if let Some((rect, pressed)) = shown.inner {
                    // Its size follows the window's.
                    let cols = (rect.width() / m.width + 0.01).floor().max(1.0) as usize;
                    let rows = (rect.height() / m.height + 0.01).floor().max(1.0) as usize;
                    if (cols, rows) != (width, height) && !self.external_resized.contains(&(grid, cols, rows)) {
                        // Only the last size asked for is remembered: going back
                        // to an earlier one is asked for again.
                        self.external_resized.retain(|(g, _, _)| *g != grid);
                        self.external_resized.push((grid, cols, rows));
                        self.bridge.send(UiCommand::ResizeGrid { grid, width: cols, height: rows });
                    }
                    if pressed && self.editor.cursor.grid != grid {
                        self.bridge.send(UiCommand::Command(format!("lua pcall(vim.api.nvim_set_current_win, {win})")));
                    }
                }
            }
            if !open {
                self.bridge.send(UiCommand::Command(format!("lua pcall(vim.api.nvim_win_close, {win}, false)")));
            }
        }
        let grids = &self.editor.grids;
        self.external_resized.retain(|(g, ..)| grids.contains_key(g));
    }

    /// Scrollbars on the editor windows (not floats or file trees), over
    /// their text area; while the diff view covers them, on it instead.
    pub(super) fn paint_scrollbars(&mut self, ctx: &egui::Context, painter: &egui::Painter) {
        let m = self.renderer.metrics();
        let (fg, bg) = (rgb(self.editor.default_colors.fg), rgb(self.editor.default_colors.bg));
        // (The editor is not drawn while the agent panel is maximized: only the terminals' bars.)
        let under_diff = self.diff.is_some() || self.agent_maximized();
        let mut targets: Vec<crate::scrollbar::Target> = self
            .editor
            .windows
            .values()
            .filter(|w| !under_diff && w.kind == WindowKind::Normal && !w.hidden && !self.sidebar_wins.contains(&w.win))
            .filter_map(|w| {
                // A Markdown preview's bar is over what it shows, not the
                // text behind it.
                let (top, bottom, lines) =
                    self.preview.viewport(w.win).or_else(|| w.viewport.as_ref().map(|v| (v.topline, v.botline, v.line_count)))?;
                let r = self.window_rect(w);
                let area = Rect::from_x_y_ranges(
                    r.x_range(),
                    r.min.y + w.margins.top as f32 * m.height..=r.max.y - w.margins.bottom as f32 * m.height,
                );
                Some(crate::scrollbar::Target { bar: crate::scrollbar::Bar::Win(w.win), area, top, bottom, lines, fg, bg })
            })
            .collect();
        // Popups (plugins' floats: a completion menu, its documentation, a
        // picker's list) get the same bar, in the popups' colors; a
        // plugin's own bar beside one isn't drawn (`is_plugin_scrollbar`).
        let theme = crate::popup::PopupTheme::from_editor(&self.editor);
        targets.extend(
            self.editor
                .windows
                .values()
                .filter(|w| matches!(w.kind, WindowKind::Float { .. }) && !w.hidden && !self.agent_maximized())
                .filter(|w| !self.is_container(w) && !self.is_plugin_scrollbar(w))
                .filter_map(|w| {
                    let v = w.viewport?;
                    let (row, col) = self.editor.grid_origin(w.grid);
                    let min = self.origin
                        + Vec2::new(col as f32 * m.width, (row + w.margins.top as i64) as f32 * m.height)
                        + self.float_offsets.get(&w.grid).copied().unwrap_or(Vec2::ZERO);
                    let rows = w.height.saturating_sub(w.margins.top + w.margins.bottom);
                    let mut area = Rect::from_min_size(min, Vec2::new(w.width as f32 * m.width, rows as f32 * m.height));
                    // Inside a frame: its border cells are outside it (the bar
                    // there would look like a popup of its own).
                    if self.editor.grids.get(&w.grid).is_some_and(crate::renderer::has_frame) {
                        area = area.shrink2(Vec2::new(m.width, m.height));
                    }
                    Some(crate::scrollbar::Target {
                        bar: crate::scrollbar::Bar::Win(w.win),
                        area,
                        top: v.topline,
                        bottom: v.botline,
                        lines: v.line_count,
                        fg: theme.fg,
                        bg: theme.bg,
                    })
                }),
        );
        // The terminals', as the panels drew them this frame.
        targets.append(&mut self.term_bars);
        if let Some(d) = self.diff.as_ref().filter(|_| !self.agent_maximized()) {
            let chrome = crate::style::Chrome::from_editor(&self.editor);
            targets.extend(d.scrollbar_target(chrome.fg, chrome.bg));
        }
        self.scrollbars.paint(ctx, painter, targets);
    }
}
