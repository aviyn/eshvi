//! From text to named spans, in one go: for popups, previews and diffs.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Arc;

use tree_sitter::{Node, Parser, QueryCursor, Range, StreamingIterator};

use crate::grammar::{untested, Grammar};
use crate::{Languages, Span};

/// How deep languages are followed into one another (a macro in a macro is one more).
const DEEPEST: u32 = 6;

/// Which of two captures over the same text counts: the greater. A language inside another
/// before the one around it, then the smaller node, then the later pattern (grammars' queries
/// go from the general to the particular).
type Rank = (u32, usize, Reverse<usize>, usize, usize);

struct Capture {
    rank: Rank,
    start: usize,
    end: usize,
    /// `None`: plain text.
    name: Option<Arc<str>>,
}

pub fn highlight(languages: &Languages, grammar: &Grammar, text: &str) -> Vec<Span> {
    let mut captures = Vec::new();
    collect(languages, grammar, text, &[], 0, &mut captures);
    flatten(captures, text)
}

/// The captures of `text` (of `within`, unless that is empty) and of the languages inside it.
fn collect(languages: &Languages, grammar: &Grammar, text: &str, within: &[Range], depth: u32, out: &mut Vec<Capture>) {
    let mut parser = Parser::new();
    if parser.set_language(&grammar.language).is_err() || parser.set_included_ranges(within).is_err() {
        return;
    }
    let Some(tree) = parser.parse(text, None) else { return };
    let mut cursor = QueryCursor::new();
    let hl = &grammar.highlights;
    let mut found = cursor.captures(&hl.query, tree.root_node(), text.as_bytes());
    while let Some((m, index)) = found.next() {
        let capture = m.captures()[*index];
        let which = capture.index as usize;
        let (start, end) = (capture.node.start_byte(), capture.node.end_byte());
        if hl.used[which] && start < end && !untested(&hl.query, m.pattern_index) {
            out.push(Capture { rank: (depth, start, Reverse(end), m.pattern_index, which), start, end, name: hl.names[which].clone() });
        }
    }
    if depth == DEEPEST {
        return;
    }
    for (lang, ranges) in inside(grammar, tree.root_node(), text) {
        if let Some(g) = languages.grammar(&lang) {
            collect(languages, &g, text, &ranges, depth + 1, out);
        }
    }
}

/// The languages inside a tree, each with the text that is to be read as one.
fn inside(grammar: &Grammar, root: Node, text: &str) -> Vec<(String, Vec<Range>)> {
    let Some(query) = &grammar.injections else { return Vec::new() };
    let capture = |name: &str| query.capture_index_for_name(name);
    let (content, language) = (capture("injection.content"), capture("injection.language"));
    let mut out: Vec<(String, Vec<Range>)> = Vec::new();
    // The patterns whose matches are all read as one text, and their place in `out`.
    let mut combined: Vec<(usize, String, usize)> = Vec::new();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, root, text.as_bytes());
    while let Some(m) = matches.next() {
        if untested(query, m.pattern_index) {
            continue;
        }
        let set = query.property_settings(m.pattern_index);
        let has = |key: &str| set.iter().any(|p| &*p.key == key);
        let named = set.iter().find(|p| &*p.key == "injection.language").and_then(|p| p.value.as_deref());
        let captured = || m.captures().iter().find(|c| Some(c.index) == language).map(|c| &text[c.node.byte_range()]);
        let Some(lang) = named.or_else(captured) else { continue };
        let ranges: Vec<Range> = m.captures().iter().filter(|c| Some(c.index) == content).flat_map(|c| own_text(c.node, has("injection.include-children"))).collect();
        if ranges.is_empty() {
            continue;
        }
        if has("injection.combined") {
            if let Some((_, _, at)) = combined.iter().find(|(p, l, _)| *p == m.pattern_index && l == lang) {
                out[*at].1.extend(ranges);
                continue;
            }
            combined.push((m.pattern_index, lang.to_owned(), out.len()));
        }
        out.push((lang.to_owned(), ranges));
    }
    out
}

/// A node's text: all of it, or what isn't in one of its named children (a quote's "> " before
/// each line of code in it; brackets are nodes too, but with no name).
fn own_text(node: Node, children: bool) -> Vec<Range> {
    if children || node.named_child_count() == 0 {
        return if node.start_byte() < node.end_byte() { vec![node.range()] } else { vec![] };
    }
    let mut out = Vec::new();
    let mut at = (node.start_byte(), node.start_position());
    let mut cursor = node.walk();
    let mut add = |from: (usize, tree_sitter::Point), to: (usize, tree_sitter::Point)| {
        if from.0 < to.0 {
            out.push(Range { start_byte: from.0, end_byte: to.0, start_point: from.1, end_point: to.1 });
        }
    };
    for child in node.named_children(&mut cursor) {
        add(at, (child.start_byte(), child.start_position()));
        at = (child.end_byte(), child.end_position());
    }
    add(at, (node.end_byte(), node.end_position()));
    out
}

/// One name for each stretch of text: that of the capture that counts there.
fn flatten(mut captures: Vec<Capture>, text: &str) -> Vec<Span> {
    captures.sort_by_key(|c| c.start);
    let mut edges: Vec<usize> = captures.iter().flat_map(|c| [c.start, c.end]).filter(|e| text.is_char_boundary(*e)).collect();
    edges.sort_unstable();
    edges.dedup();
    let mut out: Vec<Span> = Vec::new();
    let mut open: BinaryHeap<(Rank, usize)> = BinaryHeap::new();
    let mut next = 0;
    for edge in edges.windows(2) {
        let (start, end) = (edge[0], edge[1]);
        while captures.get(next).is_some_and(|c| c.start <= start) {
            open.push((captures[next].rank, next));
            next += 1;
        }
        while open.peek().is_some_and(|(_, i)| captures[*i].end <= start) {
            open.pop();
        }
        let Some(name) = open.peek().and_then(|(_, i)| captures[*i].name.clone()) else { continue };
        match out.last_mut() {
            Some(last) if last.end == start && last.name == name => last.end = end,
            _ => out.push(Span { start, end, name }),
        }
    }
    out
}
