//! What the window shows, as it is in the core now.

use std::ops::Range;
use std::path::PathBuf;

use ed_core::Core;
use ed_proto::{Area, CommandLine, Frame, Pos, Span, StyledLine, Tab, ViewFrame, ViewId, SEARCH_CURRENT, SEARCH_MATCH, SELECTION};

pub fn frame(core: &Core) -> Frame {
    Frame {
        views: core.areas().into_iter().filter_map(|(view, area)| view_frame(core, view, area)).collect(),
        dividers: core.dividers(),
        active: core.active(),
        mode: core.mode(),
        zoomed: core.zoomed(),
        recording: core.recording(),
    }
}

fn view_frame(core: &Core, view: ViewId, area: Area) -> Option<ViewFrame> {
    let file = core.file_of(view)?;
    let top = core.top(view);
    let shown = top..top + core.shown(view);
    let mut lines: Vec<StyledLine> =
        shown.clone().map(|n| StyledLine { number: n as u32, text: core.text_of_line(file, n).into(), spans: Vec::new() }).collect();
    for found in core.matches(view, shown.clone()) {
        mark(&mut lines, top, found, SEARCH_MATCH);
    }
    if view == core.active() {
        for (line, bytes) in core.selected_on(shown.clone()) {
            lines[line - top].spans.push(Span { start: bytes.start as u32, end: bytes.end as u32, name: SELECTION.into() });
        }
        let next = core.preview_at().and_then(|at| core.matches(view, at.line as usize..at.line as usize + 1).into_iter().find(|m| m.start == at));
        if let Some(found) = core.asked().or(next) {
            mark(&mut lines, top, found, SEARCH_CURRENT);
        }
    }
    let (skipped_rows, left) = core.skipped(view);
    let look = core.look(view);
    Some(ViewFrame {
        view,
        file,
        version: core.version(file),
        area,
        top_line: top as u32,
        skipped_rows,
        left,
        line_count: core.line_count(file) as u32,
        tab: core.indent_of(file).tabstop,
        wrap: look.wrap,
        number: look.number,
        relative_number: look.relativenumber,
        cursors: core.cursors(view),
        lines,
    })
}

/// Give `range`, which can go over several lines, a name.
fn mark(lines: &mut [StyledLine], top: usize, range: Range<Pos>, name: &str) {
    for line in range.start.line..=range.end.line {
        let Some(shown) = (line as usize).checked_sub(top).and_then(|i| lines.get_mut(i)) else { continue };
        let start = if line == range.start.line { range.start.byte } else { 0 };
        let end = if line == range.end.line { range.end.byte } else { shown.text.len() as u32 };
        if start < end {
            shown.spans.push(Span { start, end, name: name.into() });
        }
    }
}

pub fn tabs(core: &Core) -> Vec<Tab> {
    core.files().into_iter().map(|file| Tab { file, path: core.path(file).map(PathBuf::from), modified: core.modified(file) }).collect()
}

pub fn command_line(core: &Core) -> Option<CommandLine> {
    core.line().map(|(sign, text, cursor)| CommandLine { sign, text: text.to_owned(), cursor: cursor as u32 })
}
