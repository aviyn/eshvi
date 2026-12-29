//! What the language servers say that words are (`type`, `variable.parameter`), which goes on
//! top of what the grammar says: they know what a name stands for.

use std::collections::HashMap;
use std::ops::Range;

use ed_lsp::moved;
use ed_proto::{Edit, FileId, Pos, Span};

use crate::colors::{follow, Lines};

/// After more changes at once than this, what is known is forgotten and asked for again.
const MANY: usize = 200;
/// What a grammar knows as well, and at once.
const PLAIN: [&str; 5] = ["keyword", "string", "number", "boolean", "operator"];

/// What each server said of each file, moved along to the text as it is now.
#[derive(Default)]
pub struct Tokens {
    files: HashMap<FileId, Vec<(u64, Lines)>>,
}

fn first(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

impl Tokens {
    pub fn edited(&mut self, file: FileId, edits: &[Edit]) {
        if edits.len() > MANY {
            return self.forget(file);
        }
        for (_, lines) in self.files.get_mut(&file).into_iter().flatten() {
            edits.iter().for_each(|e| follow(lines, e));
        }
    }

    pub fn forget(&mut self, file: FileId) {
        self.files.remove(&file);
    }

    /// Only these servers say something now, the first of them first.
    pub fn only(&mut self, file: FileId, servers: &[(u64, u64)]) {
        let Some(said) = self.files.get_mut(&file) else { return };
        said.retain(|(server, _)| servers.iter().any(|(id, _)| id == server));
        said.sort_by_key(|(server, _)| servers.iter().position(|(id, _)| id == server));
    }

    /// `server` says that this is what there is in `lines`, which were changed `since`.
    pub fn say(&mut self, file: FileId, server: u64, lines: Range<u32>, words: Vec<(u32, Span)>, since: &[Edit]) {
        if since.len() > MANY {
            return;
        }
        let mut new = Lines::new();
        for (line, span) in words {
            new.entry(line as usize).or_default().push(span);
        }
        let (mut start, mut end) = (Pos::new(lines.start, 0), Pos::new(lines.end, 0));
        for edit in since {
            follow(&mut new, edit);
            (start, end) = (moved(start, edit, true), moved(end, edit, false));
        }
        let range = start.line as usize..end.line as usize;
        let said = self.files.entry(file).or_default();
        match said.iter_mut().find(|(id, _)| *id == server) {
            Some((_, known)) => {
                known.retain(|line, _| !range.contains(line));
                known.append(&mut new);
            }
            None => said.push((server, new)),
        }
    }

    /// The spans of a line: the grammar's, and what the servers know better. `colored`: the
    /// grammar has colors for this file.
    pub fn on(&self, file: FileId, line: usize, grammar: &[Span], colored: bool) -> Vec<Span> {
        let mut spans = grammar.to_vec();
        // (The first server's go on top.)
        for word in self.files.get(&file).into_iter().flatten().rev().filter_map(|(_, lines)| lines.get(&line)).flatten() {
            let kind = first(&word.name);
            // (Some servers say that text which isn't compiled is a comment.)
            let known = match kind {
                "comment" => grammar.iter().any(|s| first(&s.name) == "comment" && s.start < word.end && word.start < s.end),
                kind => colored && PLAIN.contains(&kind),
            };
            let same = |s: &Span| (s.start, s.end) == (word.start, word.end);
            // `function.builtin` says more than `function`.
            let more = |s: &Span| same(s) && s.name.len() > word.name.len() && first(&s.name) == &*word.name;
            if known || spans.iter().any(more) {
                continue;
            }
            spans.retain(|s| !same(s));
            spans.push(word.clone());
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: FileId = FileId(0);

    fn span(start: u32, end: u32, name: &str) -> Span {
        Span { start, end, name: name.into() }
    }

    /// A change that puts so many line breaks in at a place.
    fn breaks(line: u32, byte: u32, count: u32) -> Edit {
        let at = Pos::new(line, byte);
        Edit { start: at, old_end: at, new_end: Pos::new(line + count, 0), at: 0, removed: String::new(), inserted: "\n".repeat(count as usize) }
    }

    fn names(tokens: &Tokens, line: usize) -> Vec<String> {
        tokens.on(FILE, line, &[], false).into_iter().map(|s| format!("{}{}", s.name, s.start)).collect()
    }

    #[test]
    fn what_is_said_of_a_part_replaces_that_part() {
        let mut tokens = Tokens::default();
        tokens.say(FILE, 1, 0..4, (0..4).map(|n| (n, span(n, n + 1, "type"))).collect(), &[]);
        // Said of the lines 1 and 2, before two lines came in above them.
        let edit = breaks(0, 9, 2);
        tokens.edited(FILE, std::slice::from_ref(&edit));
        tokens.say(FILE, 1, 1..3, vec![(2, span(7, 8, "function"))], &[edit]);
        let all: Vec<_> = (0..6).map(|n| names(&tokens, n).join(" ")).collect();
        assert_eq!(all, ["type0", "", "", "", "function7", "type3"]);
        tokens.only(FILE, &[(2, 1)]);
        assert_eq!(names(&tokens, 0), [""; 0]);
    }

    #[test]
    fn servers_know_better_than_the_grammar() {
        let on = |grammar: &[Span], colored, words: &[Span]| {
            let mut tokens = Tokens::default();
            tokens.say(FILE, 1, 0..1, words.iter().map(|w| (0, w.clone())).collect(), &[]);
            tokens.on(FILE, 0, grammar, colored).into_iter().map(|s| s.name.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(on(&[span(0, 3, "constant")], true, &[span(0, 3, "type")]), ["type"], "instead of its guess");
        assert_eq!(on(&[span(0, 9, "string")], true, &[span(2, 5, "variable")]), ["string", "variable"], "within something");
        assert_eq!(on(&[span(0, 3, "function.builtin")], true, &[span(0, 3, "function")]), ["function.builtin"], "no less than was known");
        assert_eq!(on(&[], true, &[span(0, 3, "keyword")]), [""; 0]);
        assert_eq!(on(&[], false, &[span(0, 3, "keyword")]), ["keyword"], "without a grammar");
        assert_eq!(on(&[span(0, 3, "keyword")], true, &[span(0, 9, "comment")]), ["keyword", "comment"], "what isn't compiled");
        assert_eq!(on(&[span(0, 9, "comment.documentation")], true, &[span(0, 9, "comment")]), ["comment.documentation"]);
    }

    #[test]
    fn the_first_server_is_on_top() {
        let mut tokens = Tokens::default();
        tokens.say(FILE, 7, 0..1, vec![(0, span(0, 3, "type"))], &[]);
        tokens.say(FILE, 3, 0..1, vec![(0, span(0, 3, "function"))], &[]);
        tokens.only(FILE, &[(3, 1), (7, 1)]);
        assert_eq!(names(&tokens, 0), ["function0"]);
    }
}
