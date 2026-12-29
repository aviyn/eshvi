//! What can be typed after the first keys of a command, for the panel that says so.

use ed_proto::Key;
use vimlet::BindingContext;

use crate::keys::Prefix;
use crate::surround::Surround;
use crate::Core;

/// The modes (`n`, `v`, and `o` after an operator), the keys, and what they do. Those with more
/// than one key where nothing else says what they do, that is.
pub const FOLLOWING: &[(&str, &str, &str)] = &[
    ("nvo", "gg", "The first line"),
    ("nvo", "ge", "Back to a word's end"),
    ("nvo", "gE", "The same, up to blanks"),
    ("nvo", "gj", "Down a row on the screen"),
    ("nvo", "gk", "Up a row on the screen"),
    ("nv", "gn", "Select the next match"),
    ("nv", "gN", "Select the match before"),
    ("o", "gn", "The next match"),
    ("o", "gN", "The match before"),
    ("nv", "gu", "To lower case"),
    ("nv", "gU", "To upper case"),
    ("nv", "g~", "Switch the case"),
    ("nv", "gJ", "Join lines, without a blank"),
    ("nv", "gv", "Select the same again"),
    ("n", "gi", "Insert where that ended"),
    ("nv", "gd", "The definition"),
    ("nv", "gD", "The declaration"),
    ("nv", "gy", "The type's definition"),
    ("nv", "gr", "Where it is used"),
    ("nv", "gI", "The implementations"),
    ("nv", "gl", "What is wrong here"),
    ("nv", "g.", "What can be done here"),
    ("nv", "gt", "The next tab"),
    ("nv", "gT", "The tab before"),
    ("nvo", "g*", "The next with this in it"),
    ("nvo", "g#", "The last with this in it"),
    ("nv", "g;", "Where the text was changed before"),
    ("nv", "g,", "The change after that"),
    ("nv", "gf", "The file named here"),
    ("nv", "gF", "The same, and the line after its name"),
    ("nv", "gx", "Open the link here"),
    ("n", "g&", "The last :s again, in all lines"),
    ("nv", "gq", "Fill lines to the width of the text"),
    ("nv", "gw", "The same, and stay here"),
    ("nv", "gsa", "Put something around"),
    ("n", "gsd", "Delete what is around"),
    ("n", "gsr", "Replace what is around"),
    ("n", "gsf", "Go to what is around"),
    ("n", "gsF", "Go back to what is around"),
    ("n", "gsh", "Mark what is around"),
    ("nv", "zz", "This line to the middle"),
    ("nv", "zt", "This line to the top"),
    ("nv", "zb", "This line to the bottom"),
    ("nv", "za", "Open or close the fold"),
    ("nv", "zA", "The same, with all in it"),
    ("nv", "zo", "Open the fold"),
    ("nv", "zO", "Open it, and all in it"),
    ("nv", "zc", "Close the fold"),
    ("nv", "zC", "Close all around the cursor"),
    ("nv", "zM", "Close all folds"),
    ("nv", "zR", "Open all folds"),
    ("nv", "zv", "Show the cursor's line"),
    ("nv", "<C-w>s", "Split, one above the other"),
    ("nv", "<C-w>v", "Split, side by side"),
    ("nv", "<C-w>h", "Go left"),
    ("nv", "<C-w>j", "Go down"),
    ("nv", "<C-w>k", "Go up"),
    ("nv", "<C-w>l", "Go right"),
    ("nv", "<C-w>H", "Move the split to the left"),
    ("nv", "<C-w>J", "Move the split to the bottom"),
    ("nv", "<C-w>K", "Move the split to the top"),
    ("nv", "<C-w>L", "Move the split to the right"),
    ("nv", "<C-w>q", "Close the split, or its file"),
    ("nv", "<C-w>c", "Close the split"),
    ("nv", "<C-w>f", "The file named here, in a split"),
    ("nv", "<C-w>F", "The same, and the line after its name"),
    ("nv", "<C-w>o", "Close the other splits"),
    ("nv", "<C-w>z", "Only this split, and back"),
    ("nv", "<C-w>=", "Equal sizes"),
    ("nv", "<C-w><lt>", "Narrower"),
    ("nv", "<C-w>>", "Wider"),
    ("nv", "<C-w>+", "Higher"),
    ("nv", "<C-w>-", "Lower"),
    ("nv", "ZZ", "Save and close"),
    ("nv", "ZQ", "Close without saving"),
    ("nv", "[c", "The change before"),
    ("nv", "[d", "The problem before"),
    ("nv", "[q", "The place found before"),
    ("nv", "[Q", "The first place found"),
    ("nv", "]c", "The next change"),
    ("nv", "]d", "The next problem"),
    ("nv", "]q", "The next place found"),
    ("nv", "]Q", "The last place found"),
];

/// After `i` and `a`, for an operator or a selection.
pub const OBJECTS: &[(&str, &str)] = &[
    ("w", "Word"),
    ("W", "Word up to blanks"),
    ("s", "Sentence"),
    ("p", "Paragraph"),
    ("t", "Tag"),
    ("(", "( )"),
    ("b", "( )"),
    ("[", "[ ]"),
    ("{", "{ }"),
    ("B", "{ }"),
    ("<lt>", "< >"),
    ("\"", "\" \""),
    ("'", "' '"),
    ("`", "` `"),
];

/// Whether a command of the core's own goes on after this key, so that any other can follow.
pub fn goes_on(key: &Key, selecting: bool) -> bool {
    match key {
        Key::Char(c) => "dcy<>=gzfFtTrmq\"@'`[]sSZ".contains(*c) || (selecting && matches!(c, 'i' | 'a')),
        key => *key == Key::Ctrl('w'),
    }
}

impl Core {
    /// The first keys of the command that is being typed, if it is one that has different ones
    /// after them, and the mode: `n`, `v`, `o` after an operator, or `i`.
    pub fn begun(&self) -> Option<(char, Vec<Key>)> {
        if self.confirm.is_some() {
            return None;
        }
        if self.keys.inserting_register {
            return Some(('i', vec![Key::Ctrl('r')]));
        }
        if self.line.is_some() || self.is_inserting() {
            return None;
        }
        let state = &self.view().state;
        let mode = if state.mode().is_visual() { 'v' } else { 'n' };
        if !self.keys.begun.is_empty() {
            return Some((mode, self.keys.begun.clone()));
        }
        if let Some(prefix) = self.keys.prefix {
            let keys = match prefix {
                Prefix::Register => vec![Key::Char('"')],
                Prefix::Play => vec![Key::Char('@')],
                Prefix::Z => vec![Key::Char('z')],
                Prefix::G => vec![Key::Char('g')],
                Prefix::Window(_) => vec![Key::Ctrl('w')],
                Prefix::Bracket { back } => vec![Key::Char(if back { '[' } else { ']' })],
                Prefix::Quit => vec![Key::Char('Z')],
                Prefix::Surround(Surround::Which) => vec![Key::Char('g'), Key::Char('s')],
                Prefix::Surround(_) | Prefix::Mark | Prefix::Record => return None,
            };
            return Some((mode, keys));
        }
        match (state.binding_context(), state.target_prefix()?) {
            (BindingContext::OperatorPending, 'g') => Some(('o', vec![Key::Char('g')])),
            (BindingContext::Literal, c @ ('i' | 'a')) => Some((if mode == 'v' { 'v' } else { 'o' }, vec![Key::Char(c)])),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ed_proto::keys;

    use super::*;
    use crate::keys::Did;

    fn with(text: &str) -> Core {
        let mut core = Core::new();
        core.open("a", text, None, None);
        core
    }

    /// They do nothing where there is nothing to do it with, as in the test.
    const IDLE: &[&str] = &["g&", "g;", "g,", "gx", "gk", "gv", "gn", "gN", "gT", "gt", "gJ", "za", "zA", "zo", "zO", "zc", "zC", "<C-w>h", "<C-w>j", "<C-w>k", "<C-w>l", "<C-w>q", "<C-w>c"];

    #[test]
    fn every_key_that_does_something_is_said() {
        let said = |mode: char, all: &[Key]| FOLLOWING.iter().any(|(modes, k, _)| modes.contains(mode) && keys(k).starts_with(all));
        let mut wrong = Vec::new();
        for first in ["g", "z", "<C-w>", "[", "]", "gs", "Z"] {
            for (mode, select) in [('n', ""), ('v', "v")] {
                for c in ' '..='~' {
                    if first == "<C-w>" && c.is_ascii_digit() {
                        continue;
                    }
                    let mut core = with("one two\nthree four\n");
                    core.keys(&format!("w{select}{first}"));
                    let mut all = keys(first);
                    assert_eq!(core.begun(), Some((mode, all.clone())));
                    all.push(Key::Char(c));
                    let does = core.command_key(Key::Char(c)) != Did::Failed;
                    let name = ed_proto::notation(&all);
                    if does != said(mode, &all) && (does || !IDLE.contains(&name.as_str())) {
                        wrong.push((mode, name, does));
                    }
                }
            }
        }
        assert_eq!(wrong, []);
    }

    #[test]
    fn what_is_half_typed() {
        let begun = |typed: &str| {
            let mut core = with("one (two)\n");
            core.keys(typed);
            core.begun().map(|(mode, keys)| (mode, ed_proto::notation(&keys)))
        };
        let is = |mode: char, keys: &str| Some((mode, keys.to_owned()));
        assert_eq!((begun("3g"), begun("vg"), begun("dg")), (is('n', "g"), is('v', "g"), is('o', "g")));
        assert_eq!((begun("ci"), begun("va"), begun("\""), begun("@")), (is('o', "i"), is('v', "a"), is('n', "\""), is('n', "@")));
        assert_eq!((begun("i<C-r>"), begun(":<C-r>"), begun("gs")), (is('i', "<C-r>"), is('i', "<C-r>"), is('n', "gs")));
        for typed in ["", "3", "d", "f", "m", "q", "i", ":g", "gsd", "gg", "g<Esc>", "s", "\"a"] {
            assert_eq!(begun(typed), None, "{typed}");
        }
    }

    #[test]
    fn the_text_objects_are_there() {
        for (key, _) in OBJECTS {
            for first in ["i", "a"] {
                let mut core = with("a. <b>(x [y {z \"q 'r `s` r' q\" z} y] x)</b> c.\n");
                core.keys("fs");
                core.keys(&format!("d{first}{key}"));
                assert_ne!(core.text(core.view().file), "a. <b>(x [y {z \"q 'r `s` r' q\" z} y] x)</b> c.\n", "d{first}{key}");
            }
        }
    }
}
