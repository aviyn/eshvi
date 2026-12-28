//! What a split shows: scrolling, and the commands that depend on how lines are laid out.

use ed_proto::{Room, ViewId};

use crate::file::File;
use crate::view::View;
use crate::Core;

impl Core {
    fn room(&self, view: &View, file: &File) -> Room {
        Room { width: view.columns as f32, tab: file.indent.tabstop, wrap: view.look.wrap }
    }

    fn rows_of(&self, view: &View, line: usize) -> usize {
        let Some(file) = self.get(view.file) else { return 1 };
        self.layout.rows(file.line(&file.text.line(line), line), self.room(view, file)) as usize
    }

    // A line that others are hidden under counts as itself, and they don't at all: from one line
    // to the next is `closed.after` and `closed.before`.

    /// The line that is about `rows` rows below `line` (above, if `back`): as many whole lines
    /// as fit in those rows, but at least one.
    fn lines_away(&self, line: usize, rows: usize, back: bool) -> usize {
        let last = self.file().text.last_line();
        let (mut at, mut left) = (line, rows);
        loop {
            let closed = &self.view().closed;
            let next = if back { closed.before(at) } else { closed.after(at, last) };
            let Some(next) = next else { return at };
            // (What is passed is the line that leaves the rows.)
            let height = self.rows_of(self.view(), if back { next } else { at });
            if height > left && at != line {
                return at;
            }
            at = next;
            left = left.saturating_sub(height);
            if left == 0 {
                return at;
            }
        }
    }

    /// The last line that is shown whole when `top` is the first.
    pub(crate) fn bottom(&self, view: &View, top: usize) -> usize {
        let last = self.get(view.file).map_or(0, |f| f.text.last_line());
        let mut rows = self.rows_of(view, top);
        let mut line = top;
        while let Some(next) = view.closed.after(line, last) {
            rows += self.rows_of(view, next);
            if rows > view.rows as usize {
                break;
            }
            line = next;
        }
        line
    }

    /// The first line to show for `line` to be at the bottom.
    fn top_for_bottom(&self, view: &View, line: usize) -> usize {
        let mut top = view.closed.first(line);
        let mut rows = self.rows_of(view, top);
        while let Some(next) = view.closed.before(top) {
            rows += self.rows_of(view, next);
            if rows > view.rows as usize {
                break;
            }
            top = next;
        }
        top
    }

    /// The line that has to show with `line` for `scrolloff`: that many rows above it or below
    /// it, or fewer when lines have several.
    fn margin(&self, view: &View, line: usize, back: bool) -> usize {
        let last = self.get(view.file).map_or(0, |f| f.text.last_line());
        let mut left = (self.options.scrolloff.min(view.rows.saturating_sub(1) / 2)) as usize;
        let mut at = line;
        while left > 0 {
            let Some(next) = (if back { view.closed.before(at) } else { view.closed.after(at, last) }) else { break };
            let height = self.rows_of(view, next);
            if height > left {
                break;
            }
            (at, left) = (next, left - height);
        }
        at
    }

    /// The line nearest to `line` that the cursor can be in while `top` is the first that shows.
    pub(crate) fn in_margins(&self, view: &View, top: usize, line: usize) -> usize {
        let (first, bottom) = (view.closed.first(0), self.bottom(view, top));
        let last = self.get(view.file).map_or(0, |f| f.text.last_line());
        let low = if top <= first { top } else { self.margin(view, top, false).min(bottom) };
        // (At the text's end there is nothing more to show.)
        let high = if view.closed.after(bottom, last).is_none() { bottom } else { self.margin(view, bottom, true).max(top) };
        if low > high { line.clamp(top, bottom) } else { line.clamp(low, high) }
    }

    /// Scroll `view` so that its cursor is in it, with some rows around it (`scrolloff`): no
    /// further than needed when it is near, and with it in the middle when it is far.
    pub(crate) fn reveal(&mut self, id: ViewId) {
        self.reveal_with(id, true);
    }

    /// `margins`: with those rows. (A click doesn't move what it is on.)
    pub(crate) fn reveal_with(&mut self, id: ViewId, margins: bool) {
        let Some(view) = self.views.get(&id) else { return };
        let Some(file) = self.get(view.file) else { return };
        let (closed, last) = (&view.closed, file.text.last_line());
        let line = closed.first(file.text.line_of(view.cursor));
        let top = closed.first(view.top.min(last));
        let far = view.rows as usize;
        let margin = |back| if margins { self.margin(view, line, back) } else { line };
        // (The line itself is what has to show, however many rows it has.)
        let high = margin(true).max(self.top_for_bottom(view, line));
        let top = if line < top {
            if closed.away(top, far - 1, true, last) <= line { high } else { self.around(view, line) }
        // (Rows needn't be counted for what is further than there are rows.)
        } else if closed.away(top, 2 * far - 1, false, last) < line {
            self.around(view, line)
        } else if top > high {
            high
        } else {
            let low = margin(false);
            if low > self.bottom(view, top) { self.top_for_bottom(view, low).min(high) } else { top }
        };
        self.views.get_mut(&id).expect("it was there").top = top;
        self.reveal_in_line(id);
    }

    /// The same within the cursor's line: its row, if the line has more than the split, and its
    /// column, if lines aren't wrapped.
    fn reveal_in_line(&mut self, id: ViewId) {
        let view = &self.views[&id];
        let Some(file) = self.get(view.file) else { return };
        let line = file.text.line_of(view.cursor);
        let (mut skip, mut left) = (0, 0);
        if !view.look.wrap {
            let x = self.x_in_line(id);
            left = view.left.clamp((x + 1).saturating_sub(view.columns), x);
        } else if line == view.top {
            let content = file.text.line(line);
            let room = self.room(view, file);
            let rows = self.layout.rows(file.line(&content, line), room);
            if rows > view.rows {
                let (row, _) = self.layout.x_of(file.line(&content, line), (view.cursor - file.text.start(line)) as u32, room);
                skip = view.skip.min(rows - view.rows).clamp((row + 1).saturating_sub(view.rows), row);
            }
        }
        let view = self.views.get_mut(&id).expect("it was there");
        (view.skip, view.left) = (skip, left);
    }

    /// The column that the cursor of `id` is in, in a line that isn't wrapped.
    pub(crate) fn x_in_line(&self, id: ViewId) -> u32 {
        let view = &self.views[&id];
        let Some(file) = self.get(view.file) else { return 0 };
        let line = file.text.line_of(view.cursor);
        self.layout.x_of(file.line(&file.text.line(line), line), (view.cursor - file.text.start(line)) as u32, file.endless()).1 as u32
    }

    /// How many columns the longest of the lines that show has.
    pub(crate) fn widest(&self, id: ViewId) -> u32 {
        let view = &self.views[&id];
        let Some(file) = self.get(view.file) else { return 0 };
        let last = view.closed.away(view.top, view.rows as usize - 1, false, file.text.last_line());
        let lines = view.runs(view.closed.first(view.top.min(last)), last).into_iter().flatten();
        let width = |line: usize| {
            let text = file.text.line(line);
            self.layout.x_of(file.line(&text, line), text.len() as u32, file.endless()).1 as u32
        };
        lines.map(width).max().unwrap_or(0)
    }

    fn middle(&self, view: &View, line: usize) -> usize {
        let above = (view.rows as usize).saturating_sub(self.rows_of(view, line)) / 2;
        let (mut top, mut rows) = (line, 0);
        while let Some(next) = view.closed.before(top) {
            rows += self.rows_of(view, next);
            if rows > above {
                break;
            }
            top = next;
        }
        top
    }

    /// The first line to show for `line` to be in the middle, or the last line at the bottom.
    fn around(&self, view: &View, line: usize) -> usize {
        let last = self.get(view.file).map_or(0, |f| f.text.last_line());
        self.middle(view, line).min(self.top_for_bottom(view, last))
    }

    pub(crate) fn center(&mut self) {
        let view = self.view();
        let top = self.around(view, self.file().text.line_of(view.cursor));
        self.view_mut().top = top;
    }

    /// `zz`, `zt` and `zb`.
    pub(crate) fn put_line(&mut self, sign: char) {
        let view = self.view();
        let line = self.file().text.line_of(view.cursor);
        let top = match sign {
            't' => line,
            'b' => self.top_for_bottom(view, line),
            _ => self.middle(view, line),
        };
        self.view_mut().top = top;
    }

    /// `Ctrl-d` and `Ctrl-u`: scroll half of the rows (or `count`), and take the cursor along.
    /// Where it goes, or `None` when it can't go further.
    pub(crate) fn half_page(&mut self, back: bool, count: Option<usize>) -> Option<usize> {
        if let Some(count) = count {
            self.view_mut().scroll = Some(count as u32);
        }
        let view = self.view();
        let rows = view.scroll.unwrap_or(view.rows / 2).clamp(1, view.rows) as usize;
        let text = &self.file().text;
        let line = text.line_of(view.cursor);
        if line == if back { 0 } else { view.closed.first(text.last_line()) } {
            return None;
        }
        let to = self.lines_away(line, rows, back);
        // No further than the last line at the bottom.
        let most = self.top_for_bottom(view, text.last_line()).max(view.top);
        let top = self.lines_away(view.top, rows, back);
        self.view_mut().top = top.min(most);
        Some(to)
    }

    /// `Ctrl-f` and `Ctrl-b`: all rows but two.
    pub(crate) fn page(&mut self, back: bool, count: usize) -> Option<usize> {
        let view = self.view();
        let last = view.closed.first(self.file().text.last_line());
        let line = self.file().text.line_of(view.cursor);
        let rows = view.rows.saturating_sub(2).max(1) as usize;
        let mut top = view.top;
        for _ in 0..count {
            top = self.lines_away(top, rows, back);
        }
        if top == view.top && line == if back { 0 } else { last } {
            return None;
        }
        let to = self.in_margins(view, top, line);
        self.view_mut().top = top;
        Some(to)
    }

    /// `H`, `M` and `L`: the line they go to.
    pub(crate) fn screen_line(&self, sign: char, count: usize) -> usize {
        let view = self.view();
        let (top, bottom) = (view.top, self.bottom(view, view.top));
        match sign {
            'H' => self.in_margins(view, top, view.closed.away(top, count - 1, false, bottom)),
            'L' => self.in_margins(view, top, view.closed.away(bottom, count - 1, true, bottom).max(top)),
            _ => {
                // The line in the middle of the rows that have text.
                let mut lines = view.runs(top, bottom).into_iter().flatten();
                let rows: usize = lines.clone().map(|l| self.rows_of(view, l)).sum();
                let mut left = rows.div_ceil(2);
                lines.find(|l| {
                    let height = self.rows_of(view, *l);
                    let there = height >= left;
                    left = left.saturating_sub(height);
                    there
                })
                .unwrap_or(bottom)
            }
        }
    }

    /// `gj` and `gk`: the character `count` rows further, or `None` past the text's end.
    pub(crate) fn rows_away(&mut self, back: bool, count: usize) -> Option<usize> {
        let (view, file) = (self.view(), self.file());
        let room = self.room(view, file);
        let mut line = file.text.line_of(view.cursor);
        let (mut row, now) = self.layout.x_of(file.line(&file.text.line(line), line), (view.cursor - file.text.start(line)) as u32, room);
        let x = view.x.unwrap_or(now);
        for _ in 0..count {
            if back && row > 0 {
                row -= 1;
            } else if back {
                line = view.closed.before(line)?;
                row = self.rows_of(view, line) as u32 - 1;
            } else if row + 1 < self.rows_of(view, line) as u32 {
                row += 1;
            } else {
                (line, row) = (view.closed.after(line, file.text.last_line())?, 0);
            }
        }
        let at = file.text.start(line) + self.layout.byte_at(file.line(&file.text.line(line), line), row, x, room) as usize;
        self.view_mut().x = Some(x);
        Some(at)
    }
}
