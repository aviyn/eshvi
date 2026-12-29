//! What the window shows, as it is in the core now.

use std::ops::Range;

use ed_core::Core;
use ed_proto::{Area, CommandLine, Diagnostic, Frame, Pos, Severity, Span, StyledLine, ViewFrame, ViewId, BRACKET, SEARCH_CURRENT, SEARCH_MATCH, SELECTION, UNUSED, WORD};

use crate::changes::Changes;
use crate::colors::Colors;
use crate::engine::servers::Help;
use crate::todo;

pub fn frame(core: &Core, colors: &Colors, changes: &Changes, help: &Help) -> Frame {
    Frame {
        views: core.areas().into_iter().filter_map(|(view, area)| view_frame(core, colors, changes, help, view, area)).collect(),
        dividers: core.dividers(),
        active: core.active(),
        mode: core.mode(),
        zoomed: core.zoomed(),
        recording: core.recording(),
        inlay_hints: core.wants_hints(),
    }
}

fn view_frame(core: &Core, colors: &Colors, changes: &Changes, help: &Help, view: ViewId, area: Area) -> Option<ViewFrame> {
    let file = core.file_of(view)?;
    // (Folds are between these.)
    let shown = core.shown(view);
    let line = |n| {
        let text = core.text_of_line(file, n);
        let mut spans = help.tokens.on(file, n, colors.on(file, n), colors.has(file));
        todo::mark(&text, &mut spans);
        StyledLine {
            number: n as u32,
            text: text.into(),
            hints: core.hints_on(file, n).to_vec(),
            spans,
            problem: None,
            change: changes.on(file, n),
            fold: core.folding(view, n),
        }
    };
    let mut lines: Vec<StyledLine> = shown.iter().cloned().flatten().map(line).collect();
    let all = shown.first().map_or(0, |l| l.start) as u32..shown.last().map_or(0, |l| l.end) as u32;
    mark_problems(&mut lines, help.servers.diagnostics_on(file, all));
    for word in core.cursor_words(view) {
        mark(&mut lines, word, WORD);
    }
    let leap = core.leaping(view);
    let found: Vec<_> = match &leap {
        Some(leap) => leap.places.iter().map(|(place, _)| place.clone()).collect(),
        None => shown.iter().flat_map(|l| core.matches(view, l.clone())).collect(),
    };
    for found in found {
        mark(&mut lines, found, SEARCH_MATCH);
    }
    if view == core.active() {
        for at in core.brackets(view).into_iter().flatten() {
            mark(&mut lines, at..Pos::new(at.line, at.byte + 1), BRACKET);
        }
        for (line, bytes) in shown.iter().flat_map(|l| core.selected_on(l.clone())) {
            if let Some(line) = on(&mut lines, line as u32) {
                line.spans.push(Span { start: bytes.start as u32, end: bytes.end as u32, name: SELECTION.into() });
            }
        }
        for part in core.shown_around() {
            mark(&mut lines, part.clone(), SEARCH_CURRENT);
        }
        let next = core.preview_at().and_then(|at| core.matches(view, at.line as usize..at.line as usize + 1).into_iter().find(|m| m.start == at));
        if let Some(found) = core.asked().or(next) {
            mark(&mut lines, found, SEARCH_CURRENT);
        }
    }
    let (skipped_rows, left) = core.skipped(view);
    let look = core.look(view);
    let cursors = core.cursors(view);
    Some(ViewFrame {
        view,
        file,
        version: core.version(file),
        area,
        top_line: core.top(view) as u32,
        skipped_rows,
        left,
        line_count: core.line_count(file) as u32,
        tab: core.indent_of(file).tabstop,
        wrap: look.wrap,
        number: look.number,
        relative_number: look.relativenumber,
        // (What is selected would hardly be seen on it.)
        cursor_line: look.cursorline && cursors.iter().all(|c| c.selection.is_none()),
        within: cursors.first().map_or(vec![], |c| help.within(file, c.pos)),
        cursors,
        scopes: core.scopes(view),
        jump: leap.map(|l| l.places.into_iter().filter_map(|(place, letter)| Some((place.end, letter?))).collect()),
        lines,
    })
}

/// The line with this number, if it shows.
fn on(lines: &mut [StyledLine], number: u32) -> Option<&mut StyledLine> {
    lines.binary_search_by_key(&number, |l| l.number).ok().map(|i| &mut lines[i])
}

/// The worst go on top.
fn mark_problems(lines: &mut [StyledLine], mut found: Vec<Diagnostic>) {
    found.sort_by_key(|d| std::cmp::Reverse(d.severity));
    for d in found {
        if d.unused {
            mark(lines, d.start..d.end, UNUSED);
            // (That it is grey says it already.)
            if d.severity >= Severity::Info {
                continue;
            }
        }
        // One that is about a place, not a text, is at the character there, or the last one.
        let end = if d.start == d.end { widened(lines, d.start) } else { d.start..d.end };
        mark(lines, end, d.severity.span());
        if let Some(line) = on(lines, d.start.line) {
            line.problem = Some(line.problem.map_or(d.severity, |p| p.min(d.severity)));
        }
    }
}

fn widened(lines: &mut [StyledLine], at: Pos) -> Range<Pos> {
    let text = on(lines, at.line).map_or("", |l| &*l.text);
    let from = (at.byte as usize).min(text.len());
    let (start, end) = match text.get(from..).and_then(|rest| rest.chars().next()) {
        Some(c) => (from, from + c.len_utf8()),
        None => (from - text.get(..from).and_then(|b| b.chars().next_back()).map_or(0, char::len_utf8), from),
    };
    Pos::new(at.line, start as u32)..Pos::new(at.line, end as u32)
}

/// Give `range`, which can go over several lines, a name.
fn mark(lines: &mut [StyledLine], range: Range<Pos>, name: &str) {
    let first = lines.partition_point(|l| l.number < range.start.line);
    for shown in lines[first..].iter_mut().take_while(|l| l.number <= range.end.line) {
        let line = shown.number;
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
