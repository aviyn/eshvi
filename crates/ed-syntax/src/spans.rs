//! From text to named spans: all of a text once (for popups, previews and diffs), or what is
//! on the screen of one that is edited (`live.rs`).

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::{ControlFlow, Range as Bytes};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ropey::Rope;
use tree_sitter::{Node, ParseOptions, Parser, Query, QueryCursor, Range, StreamingIterator, Tree};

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

/// A language's part in a text of another, as it was read last.
#[derive(Clone)]
pub struct Inner {
    grammar: Arc<Grammar>,
    pub tree: Tree,
    /// It was edited since.
    pub stale: bool,
}

/// What a text is read with, and what of it was read before.
pub struct Reading<'a> {
    pub languages: &'a Languages,
    pub text: &'a Rope,
    /// Set from another thread when nobody wants the answer any more.
    pub stop: &'a AtomicBool,
    /// The languages inside: those of the time before, and those of this one.
    pub old: Vec<Inner>,
    pub inner: Vec<Inner>,
}

pub fn highlight(languages: &Languages, grammar: &Grammar, text: &str) -> Vec<Span> {
    let text = Rope::from_str(text);
    let mut reading = Reading { languages, text: &text, stop: &AtomicBool::new(false), old: Vec::new(), inner: Vec::new() };
    match reading.parse(grammar, &[], None) {
        Some(tree) => reading.spans(grammar, &tree, 0..text.len_bytes()),
        None => Vec::new(),
    }
}

type Pieces<'a> = std::iter::Map<ropey::iter::Chunks<'a>, fn(&'a str) -> &'a [u8]>;

/// A node's text, for the queries' tests.
fn node_text<'a>(text: &'a Rope) -> impl FnMut(Node) -> Pieces<'a> {
    move |node| text.byte_slice(node.byte_range()).chunks().map(str::as_bytes)
}

fn touch(a: &Bytes<usize>, b: Bytes<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Reading<'_> {
    /// Read the text (of `within`, unless that is empty); with `old`, only what is different.
    pub fn parse(&self, grammar: &Grammar, within: &[Range], old: Option<&Tree>) -> Option<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&grammar.language).ok()?;
        parser.set_included_ranges(within).ok()?;
        let text = self.text;
        let mut read = |byte: usize, _| {
            if byte >= text.len_bytes() {
                return "";
            }
            let (chunk, start, _, _) = text.chunk_at_byte(byte);
            &chunk[byte - start..]
        };
        let mut go_on = |_: &_| if self.stop.load(Ordering::Relaxed) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) };
        // (Its scanner is native code, which nothing can check.)
        let _at = guard::crash::at(grammar.at);
        parser.parse_with_options(&mut read, old, Some(ParseOptions::new().progress_callback(&mut go_on)))
    }

    /// The spans in `bytes`, in order and not overlapping.
    pub fn spans(&mut self, grammar: &Grammar, tree: &Tree, bytes: Bytes<usize>) -> Vec<Span> {
        let mut captures = Vec::new();
        self.collect(grammar, tree, &bytes, 0, &mut captures);
        flatten(captures, self.text, &bytes)
    }

    /// The captures in `bytes`, also those of the languages inside.
    fn collect(&mut self, grammar: &Grammar, tree: &Tree, bytes: &Bytes<usize>, depth: u32, out: &mut Vec<Capture>) {
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes.clone());
        let hl = &grammar.highlights;
        let mut found = cursor.captures(&hl.query, tree.root_node(), node_text(self.text));
        while let Some((m, index)) = found.next() {
            let capture = m.captures()[*index];
            let which = capture.index as usize;
            let (start, end) = (capture.node.start_byte(), capture.node.end_byte());
            if hl.used[which] && touch(bytes, start..end) && !untested(&hl.query, m.pattern_index) {
                out.push(Capture { rank: (depth, start, Reverse(end), m.pattern_index, which), start, end, name: hl.names[which].clone() });
            }
        }
        if depth == DEEPEST {
            return;
        }
        let mut parts = Vec::new();
        if let Some(query) = &grammar.injections {
            inside(query, tree.root_node(), self.text, Some(bytes), &mut parts);
        }
        if let Some(query) = &grammar.combined {
            inside(query, tree.root_node(), self.text, None, &mut parts);
        }
        for (lang, ranges) in parts {
            if !ranges.iter().any(|r| touch(bytes, r.start_byte..r.end_byte)) {
                continue;
            }
            let Some(grammar) = self.languages.grammar(&lang) else { continue };
            let Some(inner) = self.part(grammar, &ranges) else { continue };
            self.collect(&inner.grammar, &inner.tree, bytes, depth + 1, out);
        }
    }

    /// The tree of a language inside: the one there was, if nothing in it was changed.
    fn part(&mut self, grammar: Arc<Grammar>, ranges: &[Range]) -> Option<Inner> {
        let is = |i: &Inner| Arc::ptr_eq(&i.grammar, &grammar) && i.tree.included_ranges().first().is_some_and(|r| r.start_byte == ranges[0].start_byte);
        let same = |i: &Inner| !i.stale && i.tree.included_ranges() == ranges;
        if let Some(inner) = self.inner.iter().find(|i| is(i) && same(i)) {
            return Some(inner.clone());
        }
        let old = self.old.iter().position(is).map(|i| self.old.swap_remove(i));
        let inner = match old {
            Some(old) if same(&old) => old,
            old => Inner { tree: self.parse(&grammar, ranges, old.as_ref().map(|o| &o.tree))?, stale: false, grammar },
        };
        self.inner.push(inner.clone());
        Some(inner)
    }
}

/// The languages inside a tree, each with the text that is to be read as one: those in
/// `bytes`, or all.
fn inside(query: &Query, root: Node, text: &Rope, bytes: Option<&Bytes<usize>>, out: &mut Vec<(String, Vec<Range>)>) {
    let capture = |name: &str| query.capture_index_for_name(name);
    let (content, language) = (capture("injection.content"), capture("injection.language"));
    // The patterns whose matches are all read as one text, and their place in `out`.
    let mut combined: Vec<(usize, String, usize)> = Vec::new();
    let mut cursor = QueryCursor::new();
    if let Some(bytes) = bytes {
        cursor.set_byte_range(bytes.clone());
    }
    let mut matches = cursor.matches(query, root, node_text(text));
    while let Some(m) = matches.next() {
        let set = query.property_settings(m.pattern_index);
        let has = |key: &str| set.iter().any(|p| &*p.key == key);
        let named = set.iter().find(|p| &*p.key == "injection.language").and_then(|p| p.value.as_deref().map(str::to_owned));
        let captured = || m.captures().iter().find(|c| Some(c.index) == language).map(|c| text.byte_slice(c.node.byte_range()).to_string());
        let Some(lang) = named.or_else(captured) else { continue };
        let ranges: Vec<Range> = m.captures().iter().filter(|c| Some(c.index) == content).flat_map(|c| own_text(c.node, has("injection.include-children"))).collect();
        if ranges.is_empty() {
            continue;
        }
        if has("injection.combined") {
            if let Some((_, _, at)) = combined.iter().find(|(p, l, _)| *p == m.pattern_index && *l == lang) {
                out[*at].1.extend(ranges);
                continue;
            }
            combined.push((m.pattern_index, lang.clone(), out.len()));
        }
        out.push((lang, ranges));
    }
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

/// One name for each stretch of `bytes`: that of the capture that counts there.
fn flatten(mut captures: Vec<Capture>, text: &Rope, bytes: &Bytes<usize>) -> Vec<Span> {
    captures.sort_by_key(|c| c.start);
    let whole = |e: &usize| text.char_to_byte(text.byte_to_char(*e)) == *e;
    let mut edges: Vec<usize> = captures.iter().flat_map(|c| [c.start.max(bytes.start), c.end.min(bytes.end)]).collect();
    edges.sort_unstable();
    edges.dedup();
    edges.retain(whole);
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
