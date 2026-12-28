//! Folds: lines that a split hides under the one before them. What can be folded in a file is
//! told by its language's grammar (`Core::set_folds`), or else by how it is indented.
//!
//! The cursor is never on a hidden line: a command that goes there shows it.

use std::ops::Range;

use ed_proto::{Edit, FileId, Fold, Folding, Scope, ViewId};
use vimlet::Shape;

use crate::file::File;
use crate::keys::{Did, LinesOperator};
use crate::view::View;
use crate::Core;

/// The closed folds of a split.
#[derive(Clone, Debug, Default)]
pub struct Closed {
    /// By their first lines. They can be in each other.
    folds: Vec<Fold>,
    /// What that comes to: lines that show, each with the last one hidden under it.
    groups: Vec<(usize, usize)>,
}

impl Closed {
    pub fn new(folds: Vec<Fold>) -> Closed {
        let mut groups: Vec<(usize, usize)> = Vec::new();
        for fold in &folds {
            let (first, last) = (fold.first as usize, fold.last as usize);
            match groups.last_mut() {
                Some(group) if first <= group.1 => group.1 = group.1.max(last),
                _ => groups.push((first, last)),
            }
        }
        Closed { folds, groups }
    }

    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    fn close(&mut self, fold: Fold) {
        let mut folds = std::mem::take(&mut self.folds);
        folds.retain(|f| f.first != fold.first);
        folds.insert(folds.partition_point(|f| f.first < fold.first), fold);
        *self = Closed::new(folds);
    }

    fn open(&mut self, which: impl Fn(&Fold) -> bool) {
        if self.folds.iter().any(&which) {
            self.folds.retain(|f| !which(f));
            *self = Closed::new(std::mem::take(&mut self.folds));
        }
    }

    pub fn edited(&mut self, edit: &Edit) {
        if !self.is_empty() {
            *self = Closed::new(moved(&self.folds, edit));
        }
    }

    /// The line that `line` is hidden under, or itself, and the last one that is hidden there.
    pub fn group(&self, line: usize) -> (usize, usize) {
        let after = self.groups.partition_point(|g| g.0 <= line);
        match after.checked_sub(1).map(|i| self.groups[i]) {
            Some(group) if line <= group.1 => group,
            _ => (line, line),
        }
    }

    pub fn first(&self, line: usize) -> usize {
        self.group(line).0
    }

    pub fn last(&self, line: usize) -> usize {
        self.group(line).1
    }

    /// The line that shows before the one that `line` is on.
    pub fn before(&self, line: usize) -> Option<usize> {
        self.first(line).checked_sub(1).map(|l| self.first(l))
    }

    /// The one after it. `end` is the text's last.
    pub fn after(&self, line: usize, end: usize) -> Option<usize> {
        Some(self.last(line) + 1).filter(|l| *l <= end)
    }

    /// The line `count` further, or as far as there are any.
    pub fn away(&self, line: usize, count: usize, back: bool, end: usize) -> usize {
        if self.is_empty() {
            return if back { line.saturating_sub(count) } else { line.saturating_add(count).min(end) };
        }
        let mut at = self.first(line);
        for _ in 0..count {
            let Some(next) = (if back { self.before(at) } else { self.after(at, end) }) else { break };
            at = next;
        }
        at
    }

    fn at(&self, line: usize) -> Option<&Fold> {
        self.folds.binary_search_by_key(&(line as u32), |f| f.first).ok().map(|i| &self.folds[i])
    }
}

/// `folds` after `edit`, still by their first lines.
pub fn moved(folds: &[Fold], edit: &Edit) -> Vec<Fold> {
    let mut folds: Vec<Fold> = folds.iter().filter_map(|f| f.moved(edit)).collect();
    // (Two lines can have become one.)
    folds.dedup_by_key(|f| f.first);
    folds
}

/// The folds of a file that nothing but its indentation tells about: a line and the ones under
/// it that are indented more. Only `lines` are looked at.
fn by_indent(file: &File, lines: Range<usize>) -> Vec<Fold> {
    let line = |l: usize| file.text.line(l).into_owned();
    let mut folds = Vec::new();
    // The lines that others may still belong to, and the last line with text.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut last = 0;
    for at in lines.start..=lines.end {
        let end = at == lines.end;
        let text = if end { "".into() } else { file.text.line(at) };
        if text.trim().is_empty() && !end {
            continue;
        }
        let cells = if end { 0 } else { file.indent.cells(&text) };
        while let Some(&(first, of)) = open.last().filter(|(_, c)| *c >= cells) {
            open.pop();
            if last > first {
                // (What only ends it is at the same column.)
                let ends = !end && of == cells && ed_proto::only_ends(&text);
                folds.extend(Fold::new(first, if ends { at } else { last }, line));
            }
        }
        open.push((at, cells));
        last = at;
    }
    folds.sort_by_key(|f| f.first);
    folds
}

/// Whether the next line with text is indented more.
fn is_indented_after(file: &File, line: usize) -> bool {
    let cells = |l: usize| Some(file.text.line(l)).filter(|t| !t.trim().is_empty()).map(|t| file.indent.cells(&t));
    let Some(own) = cells(line) else { return false };
    (line + 1..file.text.lines()).find_map(cells).is_some_and(|c| c > own)
}

/// The block of a fold, if it is one: what is under its first line is indented more. (Comments
/// and a text's chapters aren't.)
fn scope(file: &File, fold: &Fold) -> Option<Scope> {
    let opens = |text: &str| matches!(text.trim(), "" | "{" | "(" | "[" | "begin");
    let cells = |line: usize| file.indent.cells(&file.text.line(line));
    let first = file.text.line(fold.first as usize);
    if ["/*", "<!--", "--[["].iter().any(|c| first.trim_start().starts_with(c)) {
        return None;
    }
    let column = file.indent.cells(&first);
    let inside = (fold.first as usize + 1..=fold.last as usize).find(|l| !opens(&file.text.line(*l)))?;
    (cells(inside) > column).then_some(Scope { first: fold.first, last: fold.last, column: column as u32 })
}

/// How far from the screen the blocks of a file without a grammar are looked for.
const NEAR: usize = 1000;

/// What `z` and another key do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Close,
    Open,
    Toggle,
}

impl Core {
    /// What can be folded in `file`, by first lines, as its grammar has it. `None`: that isn't
    /// known.
    pub fn set_folds(&mut self, file: FileId, folds: Option<Vec<Fold>>) {
        if let Some(file) = self.files.iter_mut().find(|f| f.id == file) {
            file.folds = folds;
        }
    }

    fn folds_of(&self, file: &File) -> Vec<Fold> {
        file.folds.clone().unwrap_or_else(|| by_indent(file, 0..file.text.lines()))
    }

    /// Whether lines belong to `line`, and whether `view` hides them.
    pub fn folding(&self, view: ViewId, line: usize) -> Option<Folding> {
        let view = self.views.get(&view)?;
        let file = self.get(view.file)?;
        if let Some(fold) = view.closed.at(line) {
            // (Other lines may be hidden after it.)
            let ends = fold.closes && view.closed.last(line) == fold.last as usize;
            let end = if ends { file.text.line(fold.last as usize).trim().to_owned() } else { String::new() };
            return Some(Folding::Closed(end.into()));
        }
        let can = match &file.folds {
            Some(folds) => folds.binary_search_by_key(&(line as u32), |f| f.first).is_ok(),
            None => is_indented_after(file, line),
        };
        can.then_some(Folding::Open)
    }

    /// The blocks that some of the lines on the screen are in, by their first lines. One that is
    /// folded is only a line.
    pub fn scopes(&self, id: ViewId) -> Vec<Scope> {
        let Some(view) = self.views.get(&id) else { return Vec::new() };
        let Some(file) = self.get(view.file) else { return Vec::new() };
        let shown = self.shown(id);
        let (Some(top), Some(end)) = (shown.first().map(|l| l.start), shown.last().map(|l| l.end)) else { return Vec::new() };
        let near;
        let folds = match &file.folds {
            Some(folds) => folds,
            None => {
                near = by_indent(file, top.saturating_sub(NEAR)..(end + NEAR).min(file.text.lines()));
                &near
            }
        };
        let there = |f: &&Fold| f.last as usize >= top && view.closed.group(f.first as usize) == (f.first as usize, f.first as usize);
        folds[..folds.partition_point(|f| (f.first as usize) < end)].iter().filter(there).filter_map(|f| scope(file, f)).collect()
    }

    /// Hide the lines that belong to `line` in `view`, or show them.
    pub fn toggle_fold(&mut self, id: ViewId, line: usize) {
        let Some(view) = self.views.get(&id) else { return };
        let Some(file) = self.get(view.file) else { return };
        if view.closed.at(line).is_some() {
            self.closed(id).open(|f| f.first as usize == line);
        } else if let Some(fold) = self.folds_of(file).into_iter().find(|f| f.first as usize == line) {
            self.closed(id).close(fold);
            let (first, cursor) = (self.views[&id].closed.first(line), self.line_in(id));
            if self.views[&id].closed.first(cursor) != cursor {
                self.put_in_view(id, first, None);
            }
        }
        self.reveal(id);
    }

    fn closed(&mut self, id: ViewId) -> &mut Closed {
        &mut self.views.get_mut(&id).expect("it was there").closed
    }

    /// The commands that start with `z` and are about folds, or `None` for another.
    pub(crate) fn fold_key(&mut self, c: char, count: usize) -> Option<Did> {
        let how = match c {
            'c' | 'C' => How::Close,
            'o' | 'O' => How::Open,
            'a' | 'A' => How::Toggle,
            'M' | 'R' => {
                let folds = if c == 'M' { self.folds_of(self.file()) } else { Vec::new() };
                self.view_mut().closed = Closed::new(folds);
                self.go_to_first();
                return Some(Did::Done);
            }
            // (The cursor's line always shows.)
            'v' => return Some(Did::Done),
            _ => return None,
        };
        let line = self.pos().line as usize;
        let is_closed = self.view().closed.at(line).is_some();
        let count = if c.is_ascii_uppercase() { usize::MAX } else { count };
        let done = if how == How::Open || (how == How::Toggle && is_closed) {
            let last = self.view().closed.last(line);
            let all = c.is_ascii_uppercase();
            self.view_mut().closed.open(|f| f.first as usize == line || (all && (line..=last).contains(&(f.first as usize))));
            is_closed
        } else {
            // The ones around the cursor that aren't closed yet, from the innermost.
            let around = |f: &Fold| (f.first as usize..=f.last as usize).contains(&line);
            let mut folds: Vec<Fold> = self.folds_of(self.file()).into_iter().filter(around).collect();
            folds.retain(|f| self.view().closed.at(f.first as usize).is_none());
            let any = !folds.is_empty();
            folds.into_iter().rev().take(count).for_each(|f| self.view_mut().closed.close(f));
            self.go_to_first();
            any
        };
        if !done {
            self.complain(if how == How::Open { "There is no closed fold here" } else { "There is nothing to fold here" });
        }
        Some(Did::when(done))
    }

    /// After folds were closed: put the cursor on the line that its own is hidden under.
    fn go_to_first(&mut self) {
        let line = self.pos().line as usize;
        let first = self.view().closed.first(line);
        if first != line {
            self.go_to_line(Some(first));
        }
    }

    /// The cursor went somewhere: show that line, if it was hidden. Whole lines being selected
    /// stay as they are, up to the line that the cursor's is hidden under.
    pub(crate) fn uncover(&mut self) {
        let line = self.pos().line as usize;
        let first = self.view().closed.first(line);
        if first == line {
            return;
        }
        if self.view().selection.is_some_and(|s| s.shape == Shape::Line) {
            let at = self.same_column(first);
            let view = self.view_mut();
            view.cursor = at;
            view.selection.iter_mut().for_each(|s| s.cursor.0 = at);
        } else {
            self.view_mut().closed.open(|f| (f.first as usize) < line && line <= f.last as usize);
        }
    }

    /// Before something is done with the lines that are selected: those that are hidden under
    /// the last one are among them.
    pub(crate) fn select_hidden(&mut self) {
        let view = self.view();
        let Some(s) = view.selection.filter(|s| s.shape == Shape::Line && !view.closed.is_empty()) else { return };
        let text = &self.file().text;
        let line = text.line_of(s.anchor.0.max(s.cursor.0));
        let last = view.closed.last(line);
        if last == line {
            return;
        }
        let at = text.start(last);
        let down = s.cursor >= s.anchor;
        let view = self.view_mut();
        let Some(s) = &mut view.selection else { return };
        if down {
            (view.cursor, s.cursor.0) = (at, at);
        } else {
            s.anchor.0 = at;
        }
    }

    /// The lines from the first of `count` that show, down from the cursor (or up), to the
    /// last one that is hidden under the last of them.
    fn lines_over_folds(&self, count: usize, back: bool) -> (usize, usize) {
        let (closed, line) = (&self.view().closed, self.pos().line as usize);
        let to = closed.away(line, count - 1, back, self.file().text.last_line());
        (line.min(to), closed.last(line.max(to)))
    }

    /// `dd`, `3dd`, `dj` and the like, when hidden lines are among those: an operator takes
    /// them too, and counts only what shows. `None` when there are none, or `key` is no such
    /// motion.
    pub(crate) fn operate_on_folds(&mut self, key: &ed_proto::Key) -> Option<Did> {
        use ed_proto::Key;
        if self.view().closed.is_empty() || self.view().state.target_prefix().is_some() {
            return None;
        }
        let (operator, times) = self.keys.lines_operator()?;
        let (count, back) = match key {
            Key::Char(c) if *c == operator.0 => (times, false),
            Key::Char('j') | Key::Down => (times + 1, false),
            Key::Char('k') | Key::Up => (times + 1, true),
            _ => return None,
        };
        let (first, last) = self.lines_over_folds(count, back);
        let here = self.pos().line as usize;
        let own = *key == Key::Char(operator.0);
        // Nothing hidden; or no line to go to, which is no motion.
        let stuck = !own && if back { first == here } else { last == self.view().closed.last(here) };
        if stuck && last > here {
            self.feed(Key::Esc);
            return Some(Did::Failed);
        }
        if stuck || last - first < count {
            return None;
        }
        self.feed(Key::Esc);
        Some(self.operate_on_lines(operator, first, last, if own { times } else { count }))
    }

    /// The same for a command that is about whole lines by itself (`Y`), and for `.`.
    pub(crate) fn operate_from_here(&mut self, operator: LinesOperator, count: usize) -> Did {
        let (first, last) = self.lines_over_folds(count.max(1), false);
        self.operate_on_lines(operator, first, last, count.max(1))
    }

    fn operate_on_lines(&mut self, (operator, plugin): LinesOperator, first: usize, last: usize, shown: usize) -> Did {
        use ed_proto::Key;
        if first != self.pos().line as usize {
            let at = self.same_column(first);
            self.view_mut().cursor = at;
        }
        self.view_mut().state.set_count(last + 1 - first);
        if let Some(plugin) = plugin {
            // (`gqq`, which stands for the plugins' operators.)
            if self.feed(Key::Char('g')) != Did::More || self.feed(Key::Char('q')) != Did::More {
                return Did::Failed;
            }
            self.operate_for(plugin.clone());
            let did = self.feed(Key::Char('q'));
            self.keys.over_folds = Some(((operator, Some(plugin)), shown));
            return did;
        }
        let by_g = matches!(operator, 'u' | 'U' | '~');
        if by_g && self.feed(Key::Char('g')) != Did::More {
            return Did::Failed;
        }
        if self.feed(Key::Char(operator)) != Did::More {
            return Did::Failed;
        }
        self.keys.operating = true;
        let version = self.file().version;
        let did = self.feed(Key::Char(operator));
        // (`c` goes on with what is typed, which vimlet repeats.)
        if self.file().version != version && operator != 'c' {
            self.keys.over_folds = Some(((operator, None), shown));
        }
        did
    }

    /// `o`, and `p` of whole lines, put theirs after what is hidden under the cursor's line.
    pub(crate) fn go_to_hidden_end(&mut self) {
        let line = self.pos().line as usize;
        let last = self.view().closed.last(line);
        if last > line {
            self.keys.indent_like = Some(self.view().cursor);
            let at = self.file().text.start(last);
            self.view_mut().cursor = at;
        }
    }
}

impl View {
    /// The lines that show from `from` on, as long as `more` says so, in runs of neighbours.
    pub fn runs(&self, from: usize, to: usize) -> Vec<std::ops::Range<usize>> {
        let mut runs = Vec::new();
        let mut at = Some(from);
        while let Some(start) = at.filter(|a| *a <= to) {
            let next = self.closed.groups.partition_point(|g| g.0 < start);
            let end = self.closed.groups.get(next).map_or(to, |g| g.0.min(to));
            runs.push(start..end + 1);
            at = Some(self.closed.last(end) + 1);
        }
        runs
    }
}
