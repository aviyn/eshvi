//! What the mouse does: put the cursor somewhere, select, scroll, and move splits.

use ed_proto::{Divider, Key, Place, Pos, Press, ViewId};
use vimlet::Mode;

use crate::keys::Did;
use crate::{Core, Side};

impl Core {
    /// The mouse on the text of `view`.
    pub fn pointer(&mut self, view: ViewId, pos: Pos, press: Press) {
        if !self.views.contains_key(&view) {
            return;
        }
        if press != Press::Add || view != self.active {
            self.one_cursor();
        }
        self.cancel();
        // A drag that began in one split stays there.
        if press != Press::Drag {
            self.focus(view);
        } else if view != self.active {
            return;
        }
        let text = &self.file().text;
        let at = text.between_characters(text.at(pos), false);
        match press {
            Press::Down(times) => {
                self.end_visual();
                if times > 1 {
                    self.leave_insert();
                }
                self.put_cursor(at);
                match times {
                    2 => ["v", "i", "w"].iter().for_each(|k| self.press_all(k)),
                    3.. => self.press_all("V"),
                    _ => {}
                }
            }
            Press::Add => self.toggle_cursor(at),
            Press::Extend | Press::Drag => {
                if !self.view().state.mode().is_visual() {
                    let from = self.view().cursor;
                    if at == from {
                        return;
                    }
                    self.leave_insert();
                    self.put_cursor(from);
                    self.press_all("v");
                }
                self.put_cursor(at);
            }
        }
        self.uncover();
        self.sync();
        self.reveal_with(self.active, false);
    }

    /// What was inserted until now is a step to undo, and what follows is another.
    pub(crate) fn break_insertion(&mut self) {
        self.put_cursor(self.view().cursor);
    }

    /// Give up what is being typed: a command that isn't complete, or the line after `:`.
    fn cancel(&mut self) {
        if self.is_inserting() {
            // (Typed text that could have become a plugin's keys.)
            self.flush_bound();
        }
        if self.line.is_some() || self.confirm.is_some() {
            self.press(Key::Esc);
        }
        if !self.is_inserting() && self.is_pending() {
            self.end_pending_at_all();
        }
    }

    fn press_all(&mut self, keys: &str) {
        for key in ed_proto::keys(keys) {
            self.press(key);
        }
    }

    fn end_visual(&mut self) {
        if self.view().state.mode().is_visual() {
            self.press(Key::Esc);
        }
    }

    pub(crate) fn leave_insert(&mut self) {
        if matches!(self.view().state.mode(), Mode::Insert | Mode::Replace) {
            self.press(Key::Esc);
        }
    }

    /// End whatever is being typed or selected.
    pub(crate) fn end_typing(&mut self) {
        self.one_cursor();
        self.cancel();
        self.end_visual();
        self.leave_insert();
    }

    /// Put the cursor at a byte of the text, with a selection's end.
    pub(crate) fn put_cursor(&mut self, at: usize) {
        if matches!(self.view().state.mode(), Mode::Insert | Mode::Replace) {
            // (A key that moves ends what `.` repeats, and begins a new insertion.)
            self.do_one(Key::Left);
            self.keys.insert_start = at;
            let view = self.view_mut();
            (view.cursor, view.want) = (at, None);
            return;
        }
        let at = if self.view().selection.is_some() { at } else { self.on_character(at) };
        self.move_to(at);
        self.finish(Did::Done);
    }

    /// Move what `view` shows. The cursor stays on a line that shows.
    pub fn scroll(&mut self, id: ViewId, lines: i32, columns: i32) {
        let Some(view) = self.views.get(&id) else { return };
        let last = self.get(view.file).map_or(0, |f| f.text.last_line());
        let top = view.closed.away(view.top, lines.unsigned_abs() as usize, lines < 0, last);
        if columns != 0 && !view.look.wrap {
            let most = self.widest(id).saturating_sub(1);
            let view = self.views.get_mut(&id).expect("it was there");
            view.left = (i64::from(view.left) + i64::from(columns)).clamp(0, most.into()) as u32;
            let (left, width) = (view.left, view.columns);
            let x = self.x_in_line(id);
            let to = x.clamp(left, left + width - 1);
            if to != x {
                let line = self.line_in(id);
                self.put_in_view(id, line, Some(to));
            }
        }
        if lines != 0 {
            self.scroll_to(id, top);
        }
    }

    /// Show `line` at the top of `view`.
    pub fn scroll_to(&mut self, id: ViewId, line: usize) {
        let Some(view) = self.views.get(&id) else { return };
        let Some(file) = self.get(view.file) else { return };
        let top = view.closed.first(line.min(file.text.last_line()));
        let now = self.line_in(id);
        let to = self.in_margins(view, top, now);
        let view = self.views.get_mut(&id).expect("it was there");
        (view.top, view.skip) = (top, 0);
        if to != now {
            self.put_in_view(id, to, None);
        }
    }

    pub(crate) fn line_in(&self, id: ViewId) -> usize {
        let view = &self.views[&id];
        self.get(view.file).map_or(0, |f| f.text.line_of(view.cursor))
    }

    /// Put the cursor of `id` on `line`: in the column it was in, or in column `x`.
    pub(crate) fn put_in_view(&mut self, id: ViewId, line: usize, x: Option<u32>) {
        // (Of several, one alone doesn't go.)
        if self.cursors.as_ref().is_some_and(|c| c.view == id) {
            return;
        }
        if id == self.active {
            // (While something is typed after `/`, the cursor is where the search starts. And
            // `:s` asks about where it is.)
            if self.line.is_some() || self.confirm.is_some() {
                return;
            }
            self.cancel();
        }
        // (Its file may be another than the active split's.)
        let active = std::mem::replace(&mut self.active, id);
        self.keys.column = x.map_or_else(|| self.column(), |x| x as f32);
        let at = self.same_column(line);
        if id == active {
            if self.is_inserting() {
                self.put_cursor(at);
            } else {
                self.go_to_line(Some(line));
            }
            self.settle_view();
        } else {
            let at = self.on_character(at);
            let want = (self.keys.column, at);
            let view = self.view_mut();
            (view.cursor, view.want) = (at, Some(want));
        }
        self.active = active;
    }

    // Splits.

    /// The lines between the splits.
    pub fn dividers(&self) -> Vec<Divider> {
        self.splits.dividers()
    }

    pub fn zoomed(&self) -> bool {
        self.splits.zoomed()
    }

    /// Move a line between splits, or give its two sides the same room.
    pub fn move_divider(&mut self, id: u32, at: Option<f32>) {
        self.splits.move_divider(id, at);
    }

    pub fn balance(&mut self) {
        self.splits.balance();
    }

    pub fn move_view(&mut self, view: ViewId, target: ViewId, to: Place) {
        if view == target || !self.views.contains_key(&view) || !self.views.contains_key(&target) {
            return;
        }
        match to {
            Place::Beside(side) => self.splits.move_beside(view, target, side),
            Place::Swap => self.splits.swap(view, target),
        }
        self.focus(view);
    }

    /// Divide `view`; the new split shows the same, and is active then.
    pub fn split_view(&mut self, view: ViewId, side: Side) {
        self.focus(view);
        if self.active == view {
            self.split(side);
        }
    }

    /// Close a split; the last one closes its file.
    pub fn close_view(&mut self, view: ViewId) {
        if !self.views.contains_key(&view) {
            return;
        }
        if let Err(error) = self.close(view, false) {
            self.complain(error);
        }
        self.sync();
    }

    /// Show a file that is open, in the active split.
    pub fn select(&mut self, file: ed_proto::FileId) {
        if self.get(file).is_some() {
            self.cancel();
            self.show(file);
            self.sync();
        }
    }

    /// Show a file that is open in `view`, or in a new split beside it.
    pub fn show_in(&mut self, file: ed_proto::FileId, view: ViewId, beside: Option<ed_proto::Side>) {
        if self.get(file).is_none() || !self.views.contains_key(&view) {
            return;
        }
        self.focus(view);
        if let Some(side) = beside {
            self.cancel();
            self.split(side);
        }
        self.select(file);
    }
}
