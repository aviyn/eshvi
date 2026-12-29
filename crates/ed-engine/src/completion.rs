//! The menu of what a word can be completed to: what the language servers say, and after that
//! the user's snippets and the words of the open files. It opens while typing, and by `Ctrl-Space`.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_core::Core;
use ed_lsp::Item;
use ed_proto::{Completion, CompletionItem, FileId, Pos, ViewId};

/// More items than this aren't shown: what is typed next says which.
const MOST: usize = 500;
/// The words and snippets come when the servers haven't answered for this long.
const PATIENCE: Duration = Duration::from_millis(500);
/// How much text is looked through for words, in bytes, and how short they can be.
const LOOKED_AT: usize = 500_000;
const SHORTEST: usize = 3;

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where the word before `at` starts in `line`.
pub fn word_start(line: &str, at: usize) -> usize {
    line[..at].trim_end_matches(is_word).len()
}

/// Whose items they are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Whose {
    Server(u64),
    /// The user's snippets, or what a place of one can be.
    Snippets,
    Words,
}

impl Whose {
    fn server(self) -> Option<u64> {
        match self {
            Whose::Server(server) => Some(server),
            _ => None,
        }
    }
}

/// What one of them has.
struct List {
    /// To which question.
    ask: u64,
    whose: Whose,
    items: Vec<Known>,
}

struct Known {
    item: Item,
    /// The version of the text that its places are in.
    version: u64,
    /// The server was asked for all it knows of it, and this is that.
    asked: bool,
    whole: bool,
}

/// An item, by its list and its place in that.
type Place = (usize, usize);

pub struct Menu {
    pub view: ViewId,
    pub file: FileId,
    /// Where the word that is typed starts.
    pub start: Pos,
    lists: Vec<List>,
    /// The question that isn't answered yet, and since when that is so.
    pub ask: Option<(u64, Instant)>,
    /// The servers have others once more is typed.
    pub more: bool,
    /// It has the snippets and the words of the files too, once the servers answered.
    pub with_words: bool,
    /// It is what a place in a snippet can be, and nothing else.
    pub choosing: bool,
    shown: Vec<Place>,
    items: Arc<[CompletionItem]>,
    selected: usize,
    /// The user chose the selected one, which is this: whose it is, and its label. Else it is
    /// only the first.
    kept: Option<(Whose, String)>,
    /// The documentation is shown too.
    pub docs: bool,
}

/// What accepting an item does.
pub struct Accepted {
    pub item: Item,
    pub server: Option<u64>,
    pub version: u64,
    pub whole: bool,
}

impl Menu {
    pub fn new(view: ViewId, file: FileId, start: Pos) -> Menu {
        Menu { view, file, start, lists: Vec::new(), ask: None, more: false, with_words: true, choosing: false, shown: Vec::new(), items: Arc::new([]), selected: 0, kept: None, docs: false }
    }

    /// What there is to choose from for a place in a snippet, that starts at `start`.
    pub fn choices(view: ViewId, file: FileId, start: Pos, choices: &[String]) -> Menu {
        let mut menu = Menu::new(view, file, start);
        (menu.with_words, menu.choosing) = (false, true);
        menu.add_own(Whose::Snippets, choices.iter().cloned().map(Item::word).collect());
        menu
    }

    pub fn is_shown(&self) -> bool {
        !self.shown.is_empty()
    }

    /// When the words come although the servers haven't answered.
    pub fn next(&self) -> Option<Instant> {
        self.ask.filter(|_| self.needs_words()).map(|(_, since)| since + PATIENCE)
    }

    /// Whether it is to have words, and has none yet.
    pub fn needs_words(&self) -> bool {
        self.with_words && self.lists.iter().all(|l| l.whose != Whose::Words)
    }

    /// What a server said to the question `ask`. `order`: the servers, whichever answers first.
    pub fn add(&mut self, ask: u64, server: u64, order: &[u64], version: u64, items: Vec<Item>, more: bool) {
        let list = List { ask, whose: Whose::Server(server), items: items.into_iter().map(|item| Known { item, version, asked: false, whole: false }).collect() };
        self.more |= more;
        self.lists.retain(|l| l.whose != list.whose);
        self.lists.push(list);
        // (The words stay last.)
        self.lists.sort_by_key(|l| (l.whose == Whose::Words, l.whose == Whose::Snippets, order.iter().position(|s| Some(*s) == l.whose.server())));
    }

    /// All servers answered `ask`.
    pub fn answered(&mut self, ask: u64) {
        self.ask = None;
        self.lists.retain(|l| l.whose.server().is_none() || l.ask == ask);
    }

    /// What there is without a server.
    pub fn add_words(&mut self, snippets: Vec<Item>, words: Vec<String>) {
        self.add_own(Whose::Snippets, snippets);
        self.add_own(Whose::Words, words.into_iter().map(Item::word).collect());
    }

    fn add_own(&mut self, whose: Whose, items: Vec<Item>) {
        self.lists.push(List { ask: 0, whose, items: items.into_iter().map(|item| Known { item, version: 0, asked: true, whole: true }).collect() });
    }

    /// Show what fits the word as it is now, in `line` with the cursor at `at`.
    pub fn narrow(&mut self, line: &str, at: usize) {
        let mut fitting = Vec::new();
        let mut names = HashSet::new();
        for (l, list) in self.lists.iter().enumerate() {
            for (i, Known { item, .. }) in list.items.iter().enumerate() {
                let start = item.start.map_or(self.start.byte, |s| s.byte) as usize;
                let Some(typed) = line.get(start..at) else { continue };
                // (A word that a server says too is the server's.)
                if list.whose == Whose::Words && names.contains(&*item.text) {
                    continue;
                }
                let Some(rank) = rank(typed, &item.filter) else { continue };
                // (Of `call(${1:x})` it is `call`.)
                let name = if item.snippet { item.text.split(|c| !is_word(c)).next().unwrap_or_default() } else { &*item.text };
                names.insert(name);
                fitting.push(((list.whose == Whose::Words, Reverse(rank), list.whose == Whose::Snippets), (l, i)));
            }
        }
        // (Those that fit equally well are in the servers' order, and words by how near they are.)
        fitting.sort_by(|(a, (l, i)), (b, (m, k))| a.cmp(b).then_with(|| self.lists[*l].items[*i].item.sort.cmp(&self.lists[*m].items[*k].item.sort)).then_with(|| (l, i).cmp(&(m, k))));
        self.shown = fitting.into_iter().map(|(_, place)| place).take(MOST).collect();
        let item = |(l, i): &Place| {
            let item = &self.lists[*l].items[*i].item;
            CompletionItem { label: item.label.clone(), kind: item.kind, detail: item.detail.clone() }
        };
        self.items = self.shown.iter().map(item).collect();
        let again = self.kept.as_ref().and_then(|(whose, label)| self.shown.iter().position(|(l, i)| self.lists[*l].whose == *whose && self.lists[*l].items[*i].item.label == *label));
        if again.is_none() {
            self.kept = None;
        }
        self.selected = again.unwrap_or(0);
    }

    /// Whether the user chose the selected item.
    pub fn moved(&self) -> bool {
        self.kept.is_some()
    }

    /// Something else is typed: the first item is as good as any.
    pub fn typed_on(&mut self) {
        self.kept = None;
    }

    fn choose(&mut self, index: usize) {
        self.selected = index;
        self.kept = self.place().map(|(l, i)| (self.lists[l].whose, self.lists[l].items[i].item.label.clone()));
    }

    fn place(&self) -> Option<Place> {
        self.shown.get(self.selected).copied()
    }

    /// Select the one `by` further, around the ends.
    pub fn go(&mut self, by: isize) {
        if self.is_shown() {
            self.choose((self.selected as isize + by).rem_euclid(self.shown.len() as isize) as usize);
        }
    }

    /// Whether there is an item `index`, which is selected then.
    pub fn select(&mut self, index: usize) -> bool {
        let there = index < self.shown.len();
        if there {
            self.choose(index);
        }
        there
    }

    /// The selected item, and whose it is.
    pub fn chosen(&self) -> Option<Accepted> {
        let (l, i) = self.place()?;
        let (list, known) = (&self.lists[l], &self.lists[l].items[i]);
        Some(Accepted { item: known.item.clone(), server: list.whose.server(), version: known.version, whole: known.whole })
    }

    /// The selected item, if its server can say more of it and wasn't asked: the server, and
    /// which one of its items it is.
    pub fn unknown(&mut self) -> Option<(u64, usize, Item)> {
        let (l, i) = self.place().filter(|_| self.docs)?;
        let server = self.lists[l].whose.server()?;
        let known = &mut self.lists[l].items[i];
        (!std::mem::replace(&mut known.asked, true)).then(|| (server, i, known.item.clone()))
    }

    /// All that `server` knows of its item `index`, with its places in the text of `version`.
    pub fn learn(&mut self, server: u64, index: usize, version: u64, item: Item) {
        let Some(list) = self.lists.iter_mut().find(|l| l.whose == Whose::Server(server)) else { return };
        if let Some(known) = list.items.get_mut(index).filter(|k| k.item.label == item.label) {
            (known.item.docs, known.item.more) = (item.docs, item.more);
            (known.version, known.whole) = (version, true);
        }
    }

    pub fn event(&self) -> Option<Completion> {
        let (l, i) = self.place()?;
        let docs = self.docs.then(|| self.lists[l].items[i].item.docs.clone());
        Some(Completion { view: self.view, at: self.start, items: self.items.clone(), selected: self.selected, docs })
    }
}

/// How well `word` goes on from `typed`; more is better. `None`: it doesn't.
fn rank(typed: &str, word: &str) -> Option<u8> {
    if typed.is_empty() {
        return Some(0);
    }
    if word.starts_with(typed) {
        return Some(if word.len() == typed.len() { 4 } else { 3 });
    }
    let lower = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<Vec<char>>();
    let (small, letters) = (lower(typed), lower(word));
    if letters.starts_with(&small) {
        return Some(2);
    }
    // The letters in their order, the first one where a part of the word starts.
    let mut last = ' ';
    let starts = word.chars().enumerate().filter_map(|(i, c)| {
        let start = is_word(c) && (!is_word(last) || last == '_' || (c.is_uppercase() && !last.is_uppercase()));
        last = c;
        start.then_some(i)
    });
    let fits = |from: usize| {
        let mut rest = letters[from.min(letters.len())..].iter();
        small.iter().enumerate().all(|(i, c)| if i == 0 { rest.next() == Some(c) } else { rest.any(|l| l == c) })
    };
    starts.collect::<Vec<_>>().into_iter().any(fits).then_some(1)
}

/// The words of the open files: those of `file` first, the nearest to `at` first. The one that
/// is there itself isn't among them.
pub fn words(core: &Core, file: FileId, at: Pos) -> Vec<String> {
    let mut left = LOOKED_AT;
    let mut known = HashSet::new();
    let mut out = Vec::new();
    let mut take = |line: &str, except: Option<usize>| {
        let mut from = 0;
        for part in line.split(|c| !is_word(c)) {
            let start = from;
            from = start + part.len() + line[start + part.len()..].chars().next().map_or(0, char::len_utf8);
            let here = except.is_some_and(|at| (start..=start + part.len()).contains(&at));
            if !here && part.chars().count() >= SHORTEST && !part.starts_with(|c: char| c.is_ascii_digit()) && !known.contains(part) {
                known.insert(part.to_owned());
                out.push(part.to_owned());
            }
        }
    };
    let mut look = |file: FileId, line: u32, except: Option<usize>| {
        let text = core.text_of_line(file, line as usize);
        // (A line of a megabyte isn't one of words.)
        if text.len() < 10_000 {
            take(&text, except);
        }
        left = left.saturating_sub(text.len() + 1);
        left > 0
    };
    if !look(file, at.line, Some(at.byte as usize)) {
        return out;
    }
    let count = core.line_count(file) as u32;
    for away in 1..count.max(1) {
        let before = at.line.checked_sub(away);
        let after = Some(at.line + away).filter(|l| *l < count);
        if (before.is_none() && after.is_none()) || !before.into_iter().chain(after).all(|l| look(file, l, None)) {
            break;
        }
    }
    for other in core.files().into_iter().filter(|f| *f != file) {
        if !(0..core.line_count(other) as u32).all(|l| look(other, l, None)) {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fits_and_how_well() {
        let ranks = ["for", "format", "Format", "perform", "is_formal", "fnOrder", "fr"].map(|w| rank("for", w));
        assert_eq!(ranks, [Some(4), Some(3), Some(2), None, Some(1), Some(1), None]);
        assert_eq!(rank("", "x"), Some(0));
        assert_eq!(rank("É", "été"), Some(2));
        assert_eq!(rank("$di", "$display"), Some(3));
    }

    #[test]
    fn words_near_the_cursor_come_first() {
        let mut core = Core::new();
        let a = core.open("/a", "far away\nab 1st near\nnow neither\nnear été_1\nlast", None, None);
        let b = core.open("/b", "other far", None, None);
        assert_eq!(words(&core, a, Pos::new(2, 3)), ["neither", "near", "été_1", "far", "away", "last", "other"]);
        assert_eq!(words(&core, b, Pos::new(0, 9)), ["other", "far", "away", "near", "now", "neither", "été_1", "last"]);
    }

    fn item(text: &str, sort: &str, start: Option<u32>) -> Item {
        let mut item = Item::word(text.into());
        (item.sort, item.start) = (sort.into(), start.map(|s| Pos::new(0, s)));
        item
    }

    fn labels(menu: &Menu) -> Vec<String> {
        menu.event().map_or(vec![], |e| e.items.iter().map(|i| i.label.clone()).collect())
    }

    #[test]
    fn the_menu_narrows_and_keeps_what_was_chosen() {
        let mut menu = Menu::new(ViewId(0), FileId(0), Pos::new(0, 2));
        menu.ask = Some((1, Instant::now()));
        menu.add_words(vec![], vec!["fold".into(), "format".into(), "fob".into()]);
        menu.narrow("a fo", 4);
        assert_eq!(labels(&menu), ["fold", "format", "fob"]);
        menu.go(-1);
        menu.add(1, 7, &[7], 0, vec![item("format", "2", None), item("fork", "1", None), item("a fold", "3", Some(0)), item("Fox", "0", None)], false);
        menu.narrow("a fo", 4);
        assert_eq!(labels(&menu), ["fork", "format", "a fold", "Fox", "fold", "fob"]);
        assert_eq!((menu.event().unwrap().selected, menu.moved()), (5, true));
        menu.typed_on();
        menu.narrow("a for", 5);
        assert_eq!((labels(&menu), menu.event().unwrap().selected, menu.moved()), (vec!["fork".into(), "format".into()], 0, false));
        // The next answer is instead of the last one.
        menu.add(2, 7, &[7], 0, vec![item("form", "", None)], true);
        menu.answered(2);
        menu.narrow("a for", 5);
        assert_eq!(labels(&menu), ["form", "format"]);
        menu.narrow("a fox", 5);
        assert!(!menu.is_shown() && menu.event().is_none());
    }

    #[test]
    fn snippets_are_after_what_fits_as_well() {
        let mut menu = Menu::new(ViewId(0), FileId(0), Pos::new(0, 0));
        let snippet = |name: &str, text: &str| {
            let mut item = item(name, name, None);
            (item.snippet, item.text) = (true, text.into());
            item
        };
        menu.add(1, 7, &[7], 0, vec![item("former", "1", None), snippet("fob", "fob($1)")], false);
        menu.add_words(vec![snippet("for", "for $1 {}"), snippet("fort", "x")], vec!["for".into(), "fob".into(), "fort".into()]);
        menu.narrow("fo", 2);
        assert_eq!(labels(&menu), ["former", "fob", "for", "fort", "fort"]);
        menu.narrow("for", 3);
        assert_eq!(labels(&menu), ["for", "former", "fort", "fort"]);
    }

    #[test]
    fn servers_keep_their_order() {
        for first in [8, 9] {
            let mut menu = Menu::new(ViewId(0), FileId(0), Pos::new(0, 0));
            menu.add_words(vec![], vec!["foe".into()]);
            for server in [first, 17 - first] {
                menu.add(1, server, &[8, 9], 0, vec![item(&format!("fo{server}"), "", None)], false);
            }
            menu.narrow("fo", 2);
            assert_eq!(labels(&menu), ["fo8", "fo9", "foe"]);
        }
    }
}
