//! What can be folded in a text, by its tree. No language's node names are needed: what goes
//! over several lines folds under its first one. A few words say where that is wrong (`else`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

use ed_proto::Fold;
use ropey::Rope;
use tree_sitter::{Node, Tree};

/// What is said of the lines that belong to one.
#[derive(Default)]
struct Under {
    /// The last one of the largest node that starts there.
    last: usize,
    /// Where another part of it starts (`else`), which has its own line.
    next: Option<usize>,
}

/// The words in the names of nodes that go on with what is before them.
const PARTS: [&str; 9] = ["else", "elif", "elseif", "elsif", "except", "catch", "finally", "rescue", "ensure"];
/// Nodes that hold whatever is after their first line, at its own column.
const SECTIONS: [&str; 2] = ["section", "table"];

/// The folds in `tree`, by their first lines, one for each. `None` when it was stopped.
pub fn folds(tree: &Tree, text: &Rope, stop: &AtomicBool) -> Option<Vec<Fold>> {
    let mut found: BTreeMap<usize, Under> = BTreeMap::new();
    // Lines of comments under each other, as one: the first, the last and their column.
    let mut comments: Vec<(usize, usize, usize)> = Vec::new();
    let mut nodes = vec![tree.root_node()];
    while let Some(node) = nodes.pop() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let (first, last) = lines(node);
        let children: Vec<Node> = node.children(&mut node.walk()).collect();
        if node.parent().is_some() && !node.is_error() && !is_list(node, &children, text) {
            let under = found.entry(first).or_default();
            under.last = under.last.max(last);
            let next = children.iter().find(|c| lines(**c).0 > first && c.kind().split('_').any(|w| PARTS.contains(&w)));
            under.next = under.next.into_iter().chain(next.map(|c| lines(*c).0)).min();
        }
        for child in children {
            let (first, last) = lines(child);
            if child.kind().contains("comment") {
                let column = child.start_position().column;
                if !starts_line(child, text) {
                    continue;
                }
                match comments.last_mut() {
                    Some(c) if c.1 + 1 == first && c.2 == column => c.1 = last,
                    _ => comments.push((first, last, column)),
                }
            } else if last > first {
                nodes.push(child);
            }
        }
    }
    let line = |l: usize| text.line(l).to_string();
    let comments = comments.into_iter().filter(|c| c.1 > c.0).map(|(first, last, _)| Fold { first: first as u32, last: last as u32, closes: false });
    let blocks = found.into_iter().filter_map(|(first, under)| Fold::new(first, under.next.map_or(under.last, |n| n - 1), line));
    let mut folds: Vec<Fold> = comments.chain(blocks).collect();
    folds.sort_by_key(|f| f.first);
    folds.dedup_by_key(|f| f.first);
    Some(folds)
}

/// The first and last line that a node has text on.
fn lines(node: Node) -> (usize, usize) {
    let (start, end) = (node.start_position(), node.end_position());
    (start.row, if end.column == 0 && end.row > start.row { end.row - 1 } else { end.row })
}

/// Whether there are only blanks before it.
fn starts_line(node: Node, text: &Rope) -> bool {
    let start = node.start_byte();
    text.byte_slice(start - node.start_position().column..start).chars().all(char::is_whitespace)
}

/// Whether a node is a list of things under each other (statements), so that the others don't
/// belong to the first. What has an end of its own (`}`) isn't.
fn is_list(node: Node, children: &[Node], text: &Rope) -> bool {
    if children.last().is_some_and(|c| !c.is_named()) || SECTIONS.contains(&node.kind()) {
        return false;
    }
    let (first, column) = (node.start_position().row, node.start_position().column);
    // (A `{` on a line of its own belongs to what is above it.)
    let opens = |c: &Node| {
        let word: String = text.byte_slice(c.start_byte()..).chars().take_while(|c| c.is_alphanumeric()).take(9).collect();
        word == "begin" || text.byte(c.start_byte()) == b'{'
    };
    let is_part = |c: &Node| c.kind().split('_').any(|w| PARTS.contains(&w));
    let beside = |c: &Node| c.is_named() && c.start_byte() < c.end_byte() && c.start_position().row > first && c.start_position().column == column;
    children.iter().any(|c| beside(c) && !opens(c) && !is_part(c))
}
