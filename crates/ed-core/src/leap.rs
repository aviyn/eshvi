//! Jumping by letters, as with flash.nvim: `s` (`S` for back), some of the text to go to, and
//! then the letter that shows there; or Enter for the nearest place.

use std::ops::Range;

use ed_proto::{FileId, Key, Pos, ViewId};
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
                self.leap_from(&leap, self.view().cursor, count)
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

    /// The places on the screen that have what is typed now, the nearest first.
    fn find_leaps(&self, leap: &mut Leap) {
        let before = std::mem::take(&mut leap.places);
        let Some(pattern) = self.leap_pattern(&leap.typed) else { return };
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
    }

    /// The text of `file` was changed, but not by what is typed: the places are others.
    pub(crate) fn look_for_leaps_again(&mut self, file: FileId) {
        if self.view().file != file {
            return;
        }
        if let Some(mut leap) = self.keys.leap.take() {
            self.find_leaps(&mut leap);
            self.keys.leap = Some(leap);
        }
    }

    /// Show the places for what is typed now, or give up if there are none.
    fn look_for_leaps(&mut self, mut leap: Leap) -> Did {
        self.find_leaps(&mut leap);
        // (Enter goes to one that doesn't show, too.)
        if !leap.typed.is_empty() && leap.places.is_empty() && self.leap_from(&leap, self.view().cursor, 1).is_none() {
            self.say(format!("There is no {} {} here", leap.typed, if leap.back { "before" } else { "after" }));
            if self.view().state.binding_context() == BindingContext::OperatorPending {
                self.feed(Key::Esc);
            }
            return Did::Failed;
        }
        self.keys.leap = Some(leap);
        Did::More
    }

    /// (`None` for nothing.)
    fn leap_pattern(&self, typed: &str) -> Option<Pattern> {
        if typed.is_empty() {
            return None;
        }
        search::compile(&regex::escape(typed), self.style, Case { ignore: self.options.ignorecase, smart: self.options.smartcase }).ok()
    }

    /// The place `count` further from `at`, whether it shows or not. Not past the text's end.
    fn leap_from(&self, leap: &Leap, at: usize, count: usize) -> Option<usize> {
        self.leaps_from(leap, at).nth(count.max(1) - 1)
    }

    fn leaps_from<'a>(&'a self, leap: &Leap, at: usize) -> impl Iterator<Item = usize> + 'a {
        let (pattern, back) = (self.leap_pattern(&leap.typed), leap.back);
        let next = move |at: &usize| {
            let (found, around) = pattern.as_ref()?.next(&self.file().text, *at, back, false)?;
            (!around).then_some(found.start)
        };
        std::iter::successors(next(&at), next)
    }

    /// Letters are others another time: a macro gets the number of the place, and Enter.
    fn record_leap(&mut self, leap: &Leap, to: usize) {
        let Some(from) = leap.recorded else { return };
        let count = self.leaps_from(leap, self.view().cursor).position(|at| at == to).map_or(1, |i| i + 1);
        let number = if count > 1 { count.to_string() } else { String::new() };
        let keys = number.chars().chain([if leap.back { 'S' } else { 's' }]).chain(leap.typed.chars()).map(Key::Char).collect();
        self.keys.record_instead(from, keys, Key::Enter);
    }

    /// For `.`: the next place with the text that was typed.
    pub(crate) fn leap_again(&mut self, count: usize) -> HostOutcome {
        let Some(Search { source, backward, .. }) = self.leapt.clone() else { return HostOutcome::Rejected };
        let leap = Leap { typed: source, back: backward, ..Leap::default() };
        self.leap_from(&leap, self.view().cursor, count).map_or(HostOutcome::Rejected, |at| self.place_target(at))
    }
}
