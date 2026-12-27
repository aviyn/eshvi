//! Neovim's redraw events, applied to the model.

use super::*;
use crate::event::RedrawEvent;

impl Editor {
    /// Apply one event. `Flush` is handled by the caller, which only hands
    /// complete batches to the model.
    pub fn apply(&mut self, event: RedrawEvent) {
        use RedrawEvent::*;
        match event {
            SetTitle(t) => self.title = t,
            ModeInfoSet { cursor_style_enabled, modes } => {
                self.cursor_style_enabled = cursor_style_enabled;
                self.modes = modes;
            }
            ModeChange { mode, mode_idx } => {
                self.mode = mode;
                self.mode_idx = mode_idx;
            }
            OptionSet { name, value } => {
                self.options.insert(name, value);
            }
            MouseOn => self.mouse_enabled = true,
            MouseOff => self.mouse_enabled = false,
            BusyStart => self.busy = true,
            BusyStop => self.busy = false,
            Flush => {}
            UiSend(data) => self.tty_out.extend_from_slice(&data),

            GridResize { grid, width, height } => {
                self.grids
                    .entry(grid)
                    .and_modify(|g| g.resize(width, height))
                    .or_insert_with(|| Grid::new(width, height));
                // A float's size comes from its grid, and Neovim can move it
                // before resizing it: `win_float_pos` then has the old size.
                if let Some(w) = self.windows.get_mut(&grid).filter(|w| matches!(w.kind, WindowKind::Float { .. })) {
                    w.width = width;
                    w.height = height;
                }
            }
            DefaultColorsSet { fg, bg, sp } => {
                self.default_colors = DefaultColors { fg, bg, sp };
                self.hl_generation += 1;
            }
            HlAttrDefine { id, attr, groups } => {
                self.hl.insert(id, attr);
                self.hl_names.insert(id, groups);
                self.hl_generation += 1;
            }
            HlGroupSet { name, id } => {
                self.hl_groups.insert(name, id);
            }
            GridLine { grid, row, col_start, cells } => {
                if let Some(g) = self.grids.get_mut(&grid) {
                    g.put_line(row, col_start, &cells);
                }
            }
            GridClear { grid } => {
                if let Some(g) = self.grids.get_mut(&grid) {
                    g.clear();
                }
            }
            GridDestroy { grid } => {
                self.grids.remove(&grid);
                self.windows.remove(&grid);
                self.margins.remove(&grid);
            }
            GridCursorGoto { grid, row, col } => self.cursor = Cursor { grid, row, col },
            GridScroll { grid, top, bot, left, right, rows, cols: _ } => {
                if let Some(g) = self.grids.get_mut(&grid) {
                    if left == 0 && right >= g.width() && rows != 0 {
                        match self.scrolled.last_mut() {
                            Some(s) if s.grid == grid && (s.top, s.bot) == (top, bot) => s.rows += rows,
                            _ => self.scrolled.push(Scrolled { grid, top, bot, rows }),
                        }
                    }
                    g.scroll(top, bot, left, right, rows);
                }
            }

            WinPos { grid, win, start_row, start_col, width, height } => {
                let viewport = self.windows.get(&grid).and_then(|w| w.viewport);
                let margins = self.window_margins(grid);
                self.windows.insert(
                    grid,
                    Window {
                        grid,
                        win,
                        row: start_row as i64,
                        col: start_col as i64,
                        width,
                        height,
                        kind: WindowKind::Normal,
                        hidden: false,
                        viewport,
                        margins,
                        shift: 0,
                    },
                );
            }
            WinFloatPos {
                grid,
                win,
                anchor_grid,
                mouse_enabled,
                zindex,
                compindex,
                screen_row,
                screen_col,
                ..
            } => {
                let (width, height) = self
                    .grids
                    .get(&grid)
                    .map(|g| (g.width(), g.height()))
                    .unwrap_or((0, 0));
                let viewport = self.windows.get(&grid).and_then(|w| w.viewport);
                let margins = self.window_margins(grid);
                self.windows.insert(
                    grid,
                    Window {
                        grid,
                        win,
                        row: screen_row,
                        col: screen_col,
                        width,
                        height,
                        kind: WindowKind::Float { anchor_grid, mouse_enabled, zindex, compindex },
                        hidden: false,
                        viewport,
                        margins,
                        shift: 0,
                    },
                );
            }
            WinExternalPos { grid, win } => {
                let w = self.windows.entry(grid).or_insert_with(|| Window {
                    grid,
                    win,
                    row: 0,
                    col: 0,
                    width: 0,
                    height: 0,
                    kind: WindowKind::External,
                    hidden: false,
                    viewport: None,
                    margins: Margins::default(),
                    shift: 0,
                });
                w.kind = WindowKind::External;
            }
            WinHide { grid } => {
                if let Some(w) = self.windows.get_mut(&grid) {
                    w.hidden = true;
                }
            }
            WinClose { grid } => {
                self.windows.remove(&grid);
            }
            MsgSetPos { grid, row, scrolled, sep_char, zindex: _, compindex } => {
                let width = self.grids.get(&grid).map(|g| g.width()).unwrap_or(0);
                let height = self.grids.get(&grid).map(|g| g.height()).unwrap_or(0);
                self.windows.insert(
                    grid,
                    Window {
                        grid,
                        win: 0,
                        row: row as i64,
                        col: 0,
                        width,
                        height,
                        kind: WindowKind::Message { scrolled, sep_char, compindex },
                        hidden: false,
                        viewport: None,
                        margins: Margins::default(),
                        shift: 0,
                    },
                );
            }
            WinViewport { grid, topline, botline, curline, curcol, line_count, scroll_delta, .. } => {
                if let Some(w) = self.windows.get_mut(&grid) {
                    w.viewport =
                        Some(Viewport { topline, botline, curline, curcol, line_count, scroll_delta });
                }
            }
            WinViewportMargins { grid, top, bottom, left, right, .. } => {
                let margins = Margins { top, bottom, left, right };
                self.margins.insert(grid, margins);
                if let Some(w) = self.windows.get_mut(&grid) {
                    w.margins = margins;
                }
            }

            PopupmenuShow { items, selected, row, col, grid } => {
                self.popupmenu = Some(PopupMenu { items, selected, row, col, grid });
            }
            PopupmenuSelect { selected } => {
                if let Some(pm) = &mut self.popupmenu {
                    pm.selected = selected;
                }
            }
            PopupmenuHide => self.popupmenu = None,
            TablineUpdate { current, tabs } => {
                self.current_tab = current;
                self.tabs = tabs;
            }

            CmdlineShow { content, pos, firstc, prompt, indent, level } => {
                let line = Cmdline { content, pos, firstc, prompt, indent, level, special: None };
                self.cmdline.retain(|c| c.level < level);
                self.cmdline.push(line);
            }
            CmdlinePos { pos, level } => {
                if let Some(c) = self.cmdline.iter_mut().find(|c| c.level == level) {
                    c.pos = pos;
                }
            }
            CmdlineSpecialChar { c, shift, level } => {
                if let Some(line) = self.cmdline.iter_mut().find(|l| l.level == level) {
                    line.special = Some((c, shift));
                }
            }
            CmdlineHide { level } => self.cmdline.retain(|c| c.level < level),
            CmdlineBlockShow { lines } => self.cmdline_block = lines,
            CmdlineBlockAppend { line } => self.cmdline_block.push(line),
            CmdlineBlockHide => self.cmdline_block.clear(),

            MsgShow { kind, content, replace_last, history: _, append, id } => {
                self.next_msg_seq += 1;
                let seq = self.next_msg_seq;
                if kind == "empty" {
                    self.messages.clear();
                    return;
                }
                if let Some(m) = id.as_ref().and_then(|id| self.messages.iter_mut().find(|m| m.id.as_ref() == Some(id))) {
                    m.content = content;
                    m.kind = kind;
                    m.seq = seq;
                } else if append && !self.messages.is_empty() {
                    let m = self.messages.last_mut().unwrap();
                    m.content.extend(content);
                    m.seq = seq;
                } else {
                    if replace_last {
                        self.messages.pop();
                    }
                    self.messages.push(Message { seq, id, kind, content });
                    if self.messages.len() > MAX_MESSAGES {
                        self.messages.remove(0);
                    }
                }
            }
            // Prompts end with a clear; other messages are left to the UI,
            // which shows them as toasts that time out.
            MsgClear => self.messages.retain(|m| !m.is_prompt()),
            MsgShowmode(content) => self.showmode = content,
            MsgShowcmd(content) => self.showcmd = content,
            MsgRuler(content) => self.ruler = content,
            MsgHistoryShow(entries) => {
                let mut out: Vec<Message> = Vec::new();
                for (kind, content, append) in entries {
                    self.next_msg_seq += 1;
                    match out.last_mut() {
                        Some(m) if append => m.content.extend(content),
                        _ => out.push(Message { seq: self.next_msg_seq, id: None, kind, content }),
                    }
                }
                self.message_history = Some(out);
            }
        }
    }

    fn window_margins(&self, grid: u64) -> Margins {
        self.margins.get(&grid).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::LineCell;

    fn line(grid: u64, row: usize, text: &str) -> RedrawEvent {
        RedrawEvent::GridLine {
            grid,
            row,
            col_start: 0,
            cells: text
                .chars()
                .map(|c| LineCell { text: c.to_string(), hl_id: 0, repeat: 1 })
                .collect(),
        }
    }

    #[test]
    fn apply_grid_events() {
        let mut ed = Editor::new();
        ed.apply(RedrawEvent::GridResize { grid: 2, width: 3, height: 3 });
        ed.apply(line(2, 0, "abc"));
        ed.apply(line(2, 1, "def"));
        ed.apply(line(2, 2, "ghi"));
        ed.apply(RedrawEvent::GridScroll { grid: 2, top: 0, bot: 3, left: 0, right: 3, rows: 1, cols: 0 });
        ed.apply(line(2, 2, "jkl"));
        assert_eq!(ed.grid_text(2), ["def", "ghi", "jkl"]);
    }

    #[test]
    fn a_float_resized_after_it_moved_has_its_new_size() {
        let mut ed = Editor::new();
        ed.apply(RedrawEvent::GridResize { grid: 5, width: 15, height: 3 });
        let moved = |row| RedrawEvent::WinFloatPos {
            grid: 5,
            win: 1005,
            anchor: Default::default(),
            anchor_grid: 1,
            anchor_row: 0.0,
            anchor_col: 0.0,
            mouse_enabled: true,
            zindex: 50,
            compindex: 1,
            screen_row: row,
            screen_col: 0,
        };
        ed.apply(moved(26));
        assert_eq!(ed.windows[&5].height, 3);
        // blink's menu going from a short list to a long one.
        ed.apply(moved(19));
        ed.apply(RedrawEvent::GridResize { grid: 5, width: 20, height: 10 });
        assert_eq!((ed.windows[&5].row, ed.windows[&5].width, ed.windows[&5].height), (19, 20, 10));
    }

    #[test]
    fn a_float_pushed_over_its_anchor_float_is_shown_below_it() {
        let mut ed = Editor::new();
        let float = |ed: &mut Editor, grid, anchor_grid, row, col, (width, height)| {
            ed.apply(RedrawEvent::GridResize { grid, width, height });
            ed.apply(RedrawEvent::WinFloatPos {
                grid,
                win: grid as i64 + 1000,
                anchor: Default::default(),
                anchor_grid,
                anchor_row: 0.0,
                anchor_col: 0.0,
                mouse_enabled: true,
                zindex: 50,
                compindex: grid as i64,
                screen_row: row,
                screen_col: col,
            });
        };
        ed.apply(RedrawEvent::GridResize { grid: 2, width: 80, height: 30 });
        ed.apply(RedrawEvent::WinPos { grid: 2, win: 1000, start_row: 0, start_col: 0, width: 80, height: 30 });
        // A menu at rows 11..21, its docs below, pushed up to row 20 (over
        // the menu's last row), and the docs' scroll bar on its right.
        float(&mut ed, 3, 2, 11, 10, (34, 10));
        float(&mut ed, 4, 3, 20, 10, (67, 10));
        float(&mut ed, 5, 4, 20, 78, (1, 10));
        // The menu's own scroll bar, inside its rows: stays.
        float(&mut ed, 6, 3, 11, 44, (1, 10));
        ed.settle_floats();
        assert_eq!(ed.grid_origin(3), (11, 10));
        assert_eq!(ed.grid_origin(4), (21, 10));
        assert_eq!(ed.grid_origin(5), (21, 78));
        assert_eq!(ed.grid_origin(6), (11, 44));
        // Placed below it to begin with: nothing to do.
        float(&mut ed, 4, 3, 21, 10, (67, 8));
        ed.settle_floats();
        assert_eq!(ed.grid_origin(4), (21, 10));
    }

    #[test]
    fn draw_order_puts_floats_on_top_by_compindex() {
        let mut ed = Editor::new();
        for g in 1..=4 {
            ed.apply(RedrawEvent::GridResize { grid: g, width: 2, height: 2 });
        }
        ed.apply(RedrawEvent::WinFloatPos {
            grid: 4,
            win: 1003,
            anchor: Default::default(),
            anchor_grid: 2,
            anchor_row: 0.0,
            anchor_col: 0.0,
            mouse_enabled: true,
            zindex: 50,
            compindex: 2,
            screen_row: 1,
            screen_col: 1,
        });
        ed.apply(RedrawEvent::WinFloatPos {
            grid: 3,
            win: 1002,
            anchor: Default::default(),
            anchor_grid: 2,
            anchor_row: 0.0,
            anchor_col: 0.0,
            mouse_enabled: true,
            zindex: 50,
            compindex: 1,
            screen_row: 0,
            screen_col: 0,
        });
        ed.apply(RedrawEvent::WinPos { grid: 2, win: 1000, start_row: 0, start_col: 0, width: 2, height: 2 });
        assert_eq!(ed.draw_order(), [1, 2, 3, 4]);

        ed.apply(RedrawEvent::WinHide { grid: 3 });
        assert_eq!(ed.draw_order(), [1, 2, 4]);
    }

    #[test]
    fn grid_at_hits_topmost_grid() {
        let mut ed = Editor::new();
        ed.apply(RedrawEvent::GridResize { grid: 1, width: 20, height: 10 });
        ed.apply(RedrawEvent::GridResize { grid: 2, width: 20, height: 9 });
        ed.apply(RedrawEvent::WinPos { grid: 2, win: 1000, start_row: 0, start_col: 0, width: 20, height: 9 });
        ed.apply(RedrawEvent::GridResize { grid: 3, width: 4, height: 2 });
        ed.apply(RedrawEvent::WinFloatPos {
            grid: 3,
            win: 1001,
            anchor: Default::default(),
            anchor_grid: 2,
            anchor_row: 0.0,
            anchor_col: 0.0,
            mouse_enabled: true,
            zindex: 50,
            compindex: 1,
            screen_row: 2,
            screen_col: 5,
        });
        assert_eq!(ed.grid_at(3, 6), Some((3, 1, 1)));
        assert_eq!(ed.grid_at(1, 1), Some((2, 1, 1)));
        assert_eq!(ed.grid_at(9, 3), Some((1, 9, 3)));
        assert_eq!(ed.grid_at(10, 0), None);
    }

    #[test]
    fn popupmenu_show_select_hide() {
        let mut ed = Editor::new();
        let item = |w: &str| PmItem { word: w.into(), ..Default::default() };
        ed.apply(RedrawEvent::PopupmenuShow { items: vec![item("a"), item("b")], selected: -1, row: 1, col: 2, grid: 2 });
        ed.apply(RedrawEvent::PopupmenuSelect { selected: 1 });
        assert_eq!(ed.popupmenu.as_ref().unwrap().selected, 1);
        ed.apply(RedrawEvent::PopupmenuHide);
        assert!(ed.popupmenu.is_none());
    }

    #[test]
    fn cmdline_levels() {
        let mut ed = Editor::new();
        let show = |text: &str, level| RedrawEvent::CmdlineShow {
            content: vec![StyledChunk { style: ChunkStyle::Id(0), text: text.into() }],
            pos: text.len(),
            firstc: ":".into(),
            prompt: String::new(),
            indent: 0,
            level,
        };
        ed.apply(show("echo ", 1));
        ed.apply(show("1+1", 2));
        assert_eq!(ed.cmdline.len(), 2);
        ed.apply(RedrawEvent::CmdlinePos { pos: 1, level: 2 });
        assert_eq!(ed.cmdline[1].pos, 1);
        ed.apply(RedrawEvent::CmdlineHide { level: 2 });
        assert_eq!(ed.cmdline.len(), 1);
        assert_eq!(ed.cmdline[0].text(), "echo ");
        ed.apply(show("echo 2", 1));
        assert_eq!(ed.cmdline.len(), 1);
        ed.apply(RedrawEvent::CmdlineHide { level: 1 });
        assert!(ed.cmdline.is_empty());
    }

    fn chunk(text: &str) -> Vec<StyledChunk> {
        vec![StyledChunk { style: ChunkStyle::Id(0), text: text.into() }]
    }

    fn msg(kind: &str, text: &str, replace_last: bool, append: bool, id: Option<&str>) -> RedrawEvent {
        RedrawEvent::MsgShow {
            kind: kind.into(),
            content: chunk(text),
            replace_last,
            history: true,
            append,
            id: id.map(Into::into),
        }
    }

    #[test]
    fn messages_show_replace_append_and_id() {
        let mut ed = Editor::new();
        ed.apply(msg("echo", "one", false, false, None));
        ed.apply(msg("echo", "two", false, false, None));
        ed.apply(msg("echo", "TWO", true, false, None));
        ed.apply(msg("echo", "!", false, true, None));
        let texts: Vec<String> = ed.messages.iter().map(Message::text).collect();
        assert_eq!(texts, ["one", "TWO!"]);

        ed.apply(msg("progress", "10%", false, false, Some("lsp")));
        let seq = ed.messages.last().unwrap().seq;
        ed.apply(msg("progress", "50%", false, false, Some("lsp")));
        assert_eq!(ed.messages.len(), 3);
        assert_eq!(ed.messages[2].text(), "50%");
        assert_ne!(ed.messages[2].seq, seq);

        ed.apply(msg("confirm", "Save changes?", false, false, None));
        ed.apply(RedrawEvent::MsgClear);
        assert_eq!(ed.messages.len(), 3, "msg_clear only removes prompts");

        ed.apply(msg("empty", "", false, false, None));
        assert!(ed.messages.is_empty());
    }

    #[test]
    fn status_segments_per_window_and_global() {
        let mut ed = Editor::new();
        ed.apply(RedrawEvent::GridResize { grid: 1, width: 80, height: 24 });
        for (g, col, w) in [(2, 0, 30), (3, 31, 49)] {
            ed.apply(RedrawEvent::GridResize { grid: g, width: w, height: 23 });
            ed.apply(RedrawEvent::WinPos { grid: g, win: 1000 + g as i64, start_row: 0, start_col: col, width: w, height: 23 });
        }
        assert_eq!(
            ed.status_segments(false),
            [
                StatusSegment { row: 23, col_start: 0, col_end: 30, win: Some(1002) },
                StatusSegment { row: 23, col_start: 31, col_end: 80, win: Some(1003) },
            ]
        );
        assert_eq!(ed.status_segments(true), [StatusSegment { row: 23, col_start: 0, col_end: 80, win: None }]);
    }

    #[test]
    fn margins_before_win_pos_are_kept() {
        let mut ed = Editor::new();
        ed.apply(RedrawEvent::GridResize { grid: 4, width: 10, height: 5 });
        ed.apply(RedrawEvent::WinViewportMargins { grid: 4, win: 1001, top: 1, bottom: 0, left: 0, right: 0 });
        ed.apply(RedrawEvent::WinPos { grid: 4, win: 1001, start_row: 0, start_col: 0, width: 10, height: 5 });
        assert_eq!(ed.windows[&4].margins.top, 1);
    }

    #[test]
    fn cursor_screen_pos_adds_window_origin() {
        let mut ed = Editor::new();
        ed.apply(RedrawEvent::GridResize { grid: 2, width: 10, height: 10 });
        ed.apply(RedrawEvent::WinPos { grid: 2, win: 1000, start_row: 3, start_col: 5, width: 10, height: 10 });
        ed.apply(RedrawEvent::GridCursorGoto { grid: 2, row: 1, col: 2 });
        assert_eq!(ed.cursor_screen_pos(), (4, 7));
    }
}
