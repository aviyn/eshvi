//! What can be typed next, once a command was begun and nothing follows for a while.

use std::time::{Duration, Instant};

use ed_core::{built_in, goes_on, FOLLOWING, OBJECTS};
use ed_proto::{keys, Event, Key, Mode, NextKey, NextKeys};

use super::lists::{one_line, shown};
use super::State;

/// How long nothing is typed before it is shown.
const PAUSE: Duration = Duration::from_millis(400);

/// What the keys that go on after these are about.
const GROUPS: [(&str, &str); 7] = [
    ("<Space>c", "Code"),
    ("<Space>f", "Files"),
    ("<Space>g", "Commits"),
    ("<Space>h", "This change"),
    ("<Space>s", "Search"),
    ("<Space>u", "Looks"),
    ("gs", "What is around"),
];

/// With nothing typed yet: the modes, the keys, what they do, and whether more follow. Beside
/// those that other keymaps begin with.
const FIRST: [(&str, &str, &str, bool); 21] = [
    ("nv", "<Space>", "Files, search and more", true),
    ("nv", "g", "Go to, and more", true),
    ("nv", "z", "Folds, and scrolling", true),
    ("nv", "<C-w>", "Splits", true),
    ("nv", "[", "To the one before", true),
    ("nv", "]", "To the next one", true),
    ("nv", "\"", "With a register", true),
    ("nv", "@", "Play a macro", true),
    ("n", "q", "Record a macro, or end that", true),
    ("nv", "m", "Set a mark", true),
    ("nv", "'", "To a mark's line", true),
    ("nv", "s", "Jump by letters", true),
    ("nv", "S", "The same, back", true),
    ("n", "d", "Delete", true),
    ("n", "c", "Change", true),
    ("n", "y", "Copy", true),
    ("v", "i", "Select inside", true),
    ("v", "a", "Select around", true),
    ("nv", "K", "What this is", false),
    ("nv", ":", "A command", false),
    ("nv", "/", "Search", false),
];

/// The keys typed so far, and the mode, as the core has it.
type Begun = (char, Vec<Key>);

#[derive(Default)]
pub struct Following {
    /// When it is shown, unless something is typed.
    pub at: Option<Instant>,
    /// It shows, and does so for the next keys too, without another pause.
    pub shows: bool,
    /// It was asked for before anything was typed.
    pub start: bool,
    /// What the GUI has, and what that is for.
    told: Option<(Begun, NextKeys)>,
}

/// One of the keys that can follow.
struct Next {
    key: Key,
    what: Option<String>,
    more: usize,
}

/// Letters by the alphabet, small ones first; before them the signs, and after them keys with
/// a name.
fn order(key: &Key) -> (u8, String, bool) {
    match key {
        Key::Char(c) if c.is_alphanumeric() => (1, c.to_lowercase().collect(), c.is_uppercase()),
        Key::Char(c) => (0, c.to_string(), false),
        key => (2, shown(std::slice::from_ref(key)), false),
    }
}

impl State {
    /// The keys that were typed and wait for more.
    fn begun(&self) -> Option<Begun> {
        let typed = match self.keymaps.waiting() {
            Some(typed) => typed.to_vec(),
            None => match self.core.begun() {
                None if self.following.start => Vec::new(),
                begun => return begun,
            },
        };
        match self.core.mode() {
            Mode::Normal => Some(('n', typed)),
            Mode::Visual | Mode::VisualLine | Mode::VisualBlock => Some(('v', typed)),
            _ => None,
        }
    }

    /// Show it now, from the start if nothing was typed yet; or no longer.
    pub(super) fn toggle_next_keys(&mut self) {
        let shows = self.following.shows;
        if shows {
            self.keymaps.forget();
        } else if self.begun().is_none() {
            self.back_to_command_line();
        }
        (self.following.start, self.following.shows, self.following.at, self.keys_until) = (!shows, !shows, None, None);
    }

    /// Whether keys that could become others wait for as long as it takes: it shows what they
    /// can become, and by themselves they are nothing.
    pub(super) fn keys_can_wait(&self) -> bool {
        (self.core.options().keyhints || self.following.shows) && self.begun().is_some() && !self.keymaps.is_one(self.core.mode())
    }

    /// Something was typed.
    pub(super) fn follow_keys(&mut self) {
        let waits = (self.core.options().keyhints || self.following.shows) && self.begun().is_some();
        self.following.shows &= waits;
        self.following.at = (waits && !self.following.shows).then(|| Instant::now() + PAUSE);
    }

    /// A key while it shows what can follow. Whether that was all: what isn't there does nothing.
    pub(super) fn is_no_next_key(&mut self, key: &Key) -> bool {
        let Some(((mode, typed), next)) = &self.following.told else { return false };
        if !self.keymaps.is_waiting() {
            return false;
        }
        if *key == Key::Backspace {
            self.keymaps.take_back();
            return true;
        }
        // (What can follow a command of the core's own isn't all there: `"a` can be a register to
        // fill.)
        let own = typed.first().is_some_and(|k| goes_on(k, *mode == 'v'));
        let there = next.keys.iter().any(|n| keys(&n.key).first() == Some(key));
        if !own && !there {
            self.keymaps.forget();
        }
        !own && !there
    }

    /// Tell the GUI what can follow, or that nothing does any more.
    pub(super) fn say_following(&mut self) {
        let begun = if self.following.shows { self.begun() } else { None };
        if begun.as_ref() == self.following.told.as_ref().map(|(b, _)| b) {
            self.following.shows = begun.is_some();
            return;
        }
        self.following.told = begun.map(|b| {
            let next = self.next_keys(&b);
            (b, next)
        });
        if self.following.told.as_ref().is_some_and(|(_, next)| next.keys.is_empty()) {
            self.following.told = None;
        }
        self.following.shows = self.following.told.is_some();
        self.events.push(Event::NextKeys(self.following.told.as_ref().map(|(_, next)| next.clone())));
    }

    fn next_keys(&mut self, (mode, typed): &Begun) -> NextKeys {
        let mut all: Vec<Next> = Vec::new();
        // (The first that has a key says what it does.)
        let mut add = |keys: &[Key], what: String, goes_on: bool| {
            let Some([key, rest @ ..]) = keys.strip_prefix(&typed[..]) else { return };
            let i = all.iter().position(|n| n.key == *key).unwrap_or_else(|| {
                all.push(Next { key: key.clone(), what: None, more: 0 });
                all.len() - 1
            });
            if rest.is_empty() {
                all[i].what.get_or_insert(what);
            }
            all[i].more += usize::from(goes_on || !rest.is_empty());
        };
        let is_for = |modes: &str| modes.contains(*mode) || (*mode == 'v' && modes.contains('x'));
        let commands: Vec<_> = self.core.commands().into_iter().chain(self.lua.commands()).collect();
        let about = |to: &[Key]| {
            let text = shown(to);
            let command = text.strip_prefix(':').and_then(|name| commands.iter().find(|c| c.name == name || built_in(name).is_some_and(|b| c.name == b))).map(|c| c.what.clone());
            let own = || FOLLOWING.iter().find(|(_, k, _)| keys(k) == to).map(|(.., what)| (*what).to_owned());
            command.or_else(own).unwrap_or_else(|| one_line(&text))
        };
        self.keymaps.all().filter(|(modes, ..)| is_for(modes)).for_each(|(_, k, to, desc)| add(k, if desc.is_empty() { about(to) } else { desc.to_owned() }, false));
        for (modes, notation, whose) in self.lua.keys() {
            // (A text object has its `i` or `a` with it.)
            if is_for(&modes) {
                add(&keys(&notation), whose, false);
            }
        }
        FOLLOWING.iter().filter(|(modes, ..)| is_for(modes)).for_each(|(_, k, what)| add(&keys(k), (*what).to_owned(), false));
        let first = FIRST.iter().filter(|(modes, k, ..)| typed.is_empty() && is_for(modes) && (!matches!(*k, "s" | "S") || self.core.options().jumplabels));
        first.for_each(|(_, k, what, more)| add(&keys(k), (*what).to_owned(), *more));
        match typed[..] {
            [Key::Char('i' | 'a')] => OBJECTS.iter().for_each(|(k, what)| add(&[&typed[..], &keys(k)].concat(), (*what).to_owned(), false)),
            [Key::Char('"') | Key::Ctrl('r')] => {
                for (name, text) in self.core.registers() {
                    add(&[&typed[..], &[Key::Char(name)]].concat(), one_line(&text), false);
                }
            }
            [Key::Char('@')] => {
                for (name, _, steps) in self.lua.all() {
                    let mut name = name.chars();
                    if let (Some(name), None) = (name.next(), name.next()) {
                        add(&[&typed[..], &[Key::Char(name)]].concat(), one_line(&steps), false);
                    }
                }
            }
            _ => {}
        }
        all.sort_by_key(|n| order(&n.key));
        let next = |n: Next| {
            // (What the settings call them comes first.)
            let named = || self.keymaps.name(*mode, &[&typed[..], std::slice::from_ref(&n.key)].concat()).map(str::to_owned);
            let group = || GROUPS.iter().find(|(k, _)| keys(k).strip_prefix(&typed[..]) == Some(std::slice::from_ref(&n.key))).map(|(_, what)| (*what).to_owned());
            let what = n.what.clone().filter(|_| n.more == 0).or_else(named).or(n.what.clone()).or_else(group).unwrap_or_else(|| format!("{} more", n.more));
            NextKey { key: shown(std::slice::from_ref(&n.key)), what, more: n.more > 0 }
        };
        NextKeys { typed: shown(typed), keys: all.into_iter().map(next).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_order_of_keys() {
        let mut all = keys("bB<C-a>a A.");
        all.sort_by_key(order);
        assert_eq!(all, keys(" .aAbB<C-a>"));
    }
}
