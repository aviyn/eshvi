//! Jumping by letters, as with flash.nvim: `s` (`S` for back), some of the text to go to, and
//! then the letter that shows there; or Enter for the nearest place.

use std::ops::Range;

use ed_proto::{Key, Pos, ViewId};
use vimlet::{BindingContext, HostOutcome};

use crate::keys::Did;
use crate::ops::Target;
use crate::search::{self, Case, Pattern};
use crate::{Core, Search};

/// In the order they are given out: those under the fingers first.
const LETTERS: &str = "asdfghjklqwertyuiopzxcvbnmASDFGHJKLQWERTYUIOPZXCVBNM";

/// A jump that is being typed.
#[derive(Clone, Debug, Default)]
pub struct Leap {
    back: bool,
    typed: String,
    /// The places that show, the nearest first, and the letter for each, while there are some.
    places: Vec<(Range<usize>, Option<char>)>,
    /// Where it starts in the keys that are recorded.
    recorded: Option<usize>,
}

/// What shows of it.
pub struct Leaping {
    pub places: Vec<(Range<Pos>, Option<char>)>,
}

impl Core {
    /// Whether `s` and `S` jump (`:set jumplabels`).
    pub(crate) fn leaps(&self, key: &Key) -> bool {
        self.options.jumplabels && matches!(key, Key::Char('s' | 'S'))
    }

    pub fn leaping(&self, view: ViewId) -> Option<Leaping> {
        let leap = self.keys.leap.as_ref().filter(|_| view == self.active)?;
        let text = &self.file().text;
        Some(Leaping { places: leap.places.iter().map(|(r, letter)| (text.pos(r.start)..text.pos(r.end), *letter)).collect() })
    }

    pub(crate) fn begin_leap(&mut self, back: bool) -> Did {
        let digits = self.keys.count().map_or(0, |c| c.to_string().len());
        let recorded = self.keys.recorded_keys().map(|n| n.saturating_sub(digits));
        self.keys.leap = Some(Leap { back, recorded, ..Leap::default() });
        Did::More
    }

    /// A key after `s`.
    pub(crate) fn leap_key(&mut self, mut leap: Leap, key: Key) -> Did {
        let place = match key {
            Key::Enter => {
                let count = self.keys.take_count().unwrap_or(1).max(self.keys.motion_count());
                let mut at = Some(self.view().cursor);
                for _ in 0..count {
                    at = at.and_then(|at| self.next_leap(&leap, at));
                }
                at.filter(|_| !leap.typed.is_empty())
            }
            Key::Char(c) => match leap.places.iter().find(|(_, letter)| *letter == Some(c)) {
                Some((range, _)) => {
                    let at = range.start;
                    self.record_leap(&leap, at);
                    Some(at)
                }
                None => {
                    leap.typed.push(c);
                    return self.look_for_leaps(leap);
                }
            },
            Key::Backspace if !leap.typed.is_empty() => {
                leap.typed.pop();
                return self.look_for_leaps(leap);
            }
            _ => None,
        };
        let operating = self.view().state.binding_context() == BindingContext::OperatorPending;
        let Some(at) = place else {
            if operating {
                self.feed(Key::Esc);
            }
            return if key == Key::Esc { Did::Done } else { Did::Failed };
        };
        if !operating {
            self.keys.take_count();
            self.keys.jump = Some(self.place());
            return self.move_to(at);
        }
        self.leapt = Some(Search { source: leap.typed, backward: leap.back, typed: true });
        self.keys.operating = true;
        self.keys.to = at;
        let version = self.file().version;
        let did = self.target(Key::Char('s'), Target::Leap);
        self.go_nowhere(did, version)
    }

    /// The places that have what is typed now.
    fn look_for_leaps(&mut self, mut leap: Leap) -> Did {
        let before = std::mem::take(&mut leap.places);
        let Some(pattern) = self.leap_pattern(&leap.typed).filter(|_| !leap.typed.is_empty()) else {
            self.keys.leap = Some(leap);
            return Did::More;
        };
        let (text, cursor) = (&self.file().text, self.view().cursor);
        let ahead = |r: &Range<usize>| if leap.back { r.start < cursor } else { r.start > cursor };
        let mut places: Vec<_> = self.shown(self.active).into_iter().flat_map(|lines| pattern.matches(text, lines).filter(ahead).collect::<Vec<_>>()).collect();
        places.sort_by_key(|r| r.start.abs_diff(cursor));
        // A letter that could be more of the text isn't one to jump by.
        let after: Vec<char> = places.iter().filter_map(|r| text.chars_from(r.end).next()).flat_map(char::to_lowercase).collect();
        let mut letters: Vec<char> = LETTERS.chars().filter(|c| !after.contains(&c.to_ascii_lowercase())).collect();
        // One that was seen at a place stays there.
        let mut given: Vec<Option<char>> = places
            .iter()
            .map(|r| {
                let letter = before.iter().find(|(b, _)| b.start == r.start).and_then(|(_, letter)| *letter)?;
                let i = letters.iter().position(|c| *c == letter)?;
                Some(letters.remove(i))
            })
            .collect();
        let mut letters = letters.into_iter();
        given.iter_mut().filter(|g| g.is_none()).for_each(|g| *g = letters.next());
        leap.places = places.into_iter().zip(given).collect();
        // (Enter goes to one that doesn't show, too.)
        if leap.places.is_empty() && self.next_leap(&leap, cursor).is_none() {
            self.say(format!("There is no {} {} here", leap.typed, if leap.back { "before" } else { "after" }));
            if self.view().state.binding_context() == BindingContext::OperatorPending {
                self.feed(Key::Esc);
            }
            return Did::Failed;
        }
        self.keys.leap = Some(leap);
        Did::More
    }

    fn leap_pattern(&self, typed: &str) -> Option<Pattern> {
        search::compile(&regex::escape(typed), self.style, Case { ignore: self.options.ignorecase, smart: self.options.smartcase }).ok()
    }

    /// The next place from `at` on, whether it shows or not. Not past the text's end.
    fn next_leap(&self, leap: &Leap, at: usize) -> Option<usize> {
        let (found, around) = self.leap_pattern(&leap.typed)?.next(&self.file().text, at, leap.back, false)?;
        (!around).then_some(found.start)
    }

    /// Letters are others another time: a macro gets the number of the place, and Enter.
    fn record_leap(&mut self, leap: &Leap, to: usize) {
        let Some(from) = leap.recorded else { return };
        let (mut at, mut count) = (Some(self.view().cursor), 0);
        while let Some(before) = at.filter(|at| *at != to) {
            (at, count) = (self.next_leap(leap, before), count + 1);
        }
        let number = if count > 1 { count.to_string() } else { String::new() };
        let keys = number.chars().chain([if leap.back { 'S' } else { 's' }]).chain(leap.typed.chars()).map(Key::Char).collect();
        self.keys.record_instead(from, keys, Key::Enter);
    }

    /// For `.`: the next place with the text that was typed.
    pub(crate) fn leap_again(&mut self, count: usize) -> HostOutcome {
        let Some(Search { source, backward, .. }) = self.leapt.clone() else { return HostOutcome::Rejected };
        let leap = Leap { typed: source, back: backward, ..Leap::default() };
        let mut at = Some(self.view().cursor);
        for _ in 0..count.max(1) {
            at = at.and_then(|at| self.next_leap(&leap, at));
        }
        at.map_or(HostOutcome::Rejected, |at| self.place_target(at))
    }
}
