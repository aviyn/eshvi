//! What the window shows, as it is in the core now.

use std::ops::Range;

use ed_core::Core;
use ed_proto::{Area, CommandLine, Diagnostic, Frame, Pos, Severity, Span, StyledLine, ViewFrame, ViewId, SEARCH_CURRENT, SEARCH_MATCH, SELECTION, UNUSED};

use crate::changes::Changes;
use crate::colors::Colors;
use crate::engine::servers::Help;

pub fn frame(core: &Core, colors: &Colors, changes: &Changes, help: &Help) -> Frame {
    Frame {
        views: core.areas().into_iter().filter_map(|(view, area)| view_frame(core, colors, changes, help, view, area)).collect(),
        dividers: core.dividers(),
        active: core.active(),
        mode: core.mode(),
        zoomed: core.zoomed(),
        recording: core.recording(),
    }
}

fn view_frame(core: &Core, colors: &Colors, changes: &Changes, help: &Help, view: ViewId, area: Area) -> Option<ViewFrame> {
    let file = core.file_of(view)?;
    let top = core.top(view);
    let shown = top..top + core.shown(view);
    let line = |n| StyledLine { number: n as u32, text: core.text_of_line(file, n).into(), spans: colors.on(file, n).to_vec(), problem: None, change: changes.on(file, n) };
    let mut lines: Vec<StyledLine> = shown.clone().map(line).collect();
    mark_problems(&mut lines, top, help.servers.diagnostics_on(file, shown.start as u32..shown.end as u32));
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
        within: core.cursors(view).first().map_or(vec![], |c| help.within(file, c.pos)),
        cursors: core.cursors(view),
        lines,
    })
}

/// The worst go on top.
fn mark_problems(lines: &mut [StyledLine], top: usize, mut found: Vec<Diagnostic>) {
    found.sort_by_key(|d| std::cmp::Reverse(d.severity));
    for d in found {
        if d.unused {
            mark(lines, top, d.start..d.end, UNUSED);
            // (That it is grey says it already.)
            if d.severity >= Severity::Info {
                continue;
            }
        }
        // One that is about a place, not a text, is at the character there, or the last one.
        let end = if d.start == d.end { widened(lines, top, d.start) } else { d.start..d.end };
        mark(lines, top, end, d.severity.span());
        if let Some(line) = (d.start.line as usize).checked_sub(top).and_then(|i| lines.get_mut(i)) {
            line.problem = Some(line.problem.map_or(d.severity, |p| p.min(d.severity)));
        }
    }
}

fn widened(lines: &[StyledLine], top: usize, at: Pos) -> Range<Pos> {
    let text = (at.line as usize).checked_sub(top).and_then(|i| lines.get(i)).map_or("", |l| &*l.text);
    let from = (at.byte as usize).min(text.len());
    let (start, end) = match text.get(from..).and_then(|rest| rest.chars().next()) {
        Some(c) => (from, from + c.len_utf8()),
        None => (from - text.get(..from).and_then(|b| b.chars().next_back()).map_or(0, char::len_utf8), from),
    };
    Pos::new(at.line, start as u32)..Pos::new(at.line, end as u32)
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

pub fn command_line(core: &Core) -> Option<CommandLine> {
    core.line().map(|(sign, text, cursor)| CommandLine { sign, text: text.to_owned(), cursor: cursor as u32 })
}
