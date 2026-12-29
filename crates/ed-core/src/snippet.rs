//! Snippets, as language servers and VS Code write them: `for ${1:i} in $2 {$0}`. Here they
//! become text and the places in it that are to be filled in (`fields.rs` does that).

use std::collections::HashMap;
use std::ops::Range;

use regex::{Captures, Regex, RegexBuilder};

/// All of a snippet, as a place around the others.
pub const WHOLE: u32 = u32::MAX;
/// Nobody writes a longer one, but one that repeats itself in itself can become that.
pub const LONGEST: usize = 1 << 20;
const DEEPEST: usize = 50;
const MOST_PARTS: usize = 100_000;

enum Part {
    Text(String),
    Stop { number: u32, inside: Vec<Part>, choices: Vec<String>, change: Option<Change> },
    Variable { name: String, inside: Vec<Part>, change: Option<Change> },
}

/// `/pattern/format/options`: what is done to the text before it is put somewhere.
#[derive(Clone, Debug)]
pub struct Change {
    /// `None`: it isn't one that can be read, and the text stays as it is.
    pattern: Option<Regex>,
    all: bool,
    format: Vec<Format>,
}

#[derive(Clone, Debug)]
enum Format {
    Text(String),
    Group(usize, Case),
    /// `${1:?yes:no}`
    If { group: usize, yes: String, no: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Same,
    Up,
    Down,
    /// The first letter.
    Capital,
    Camel,
    Pascal,
    Snake,
    Kebab,
}

/// A part of the text that is to be filled in, or that has what is put in another one.
#[derive(Clone, Debug)]
pub struct Place {
    pub number: u32,
    /// In bytes.
    pub range: Range<usize>,
    /// The place around it. Those within one follow it.
    pub within: Option<usize>,
    /// It is the one that is filled in; the others with its number follow it.
    pub main: bool,
    /// What it can be.
    pub choices: Vec<String>,
    pub change: Option<Change>,
    /// It was in one that has another text now.
    pub gone: bool,
}

/// The text, and its places: the first one is all of it.
pub struct Filled {
    pub text: String,
    pub places: Vec<Place>,
}

// Reading.

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn next_if(&mut self, c: char) -> bool {
        let is = self.peek() == Some(c);
        if is {
            self.next();
        }
        is
    }

    fn take(&mut self, is: impl Fn(char) -> bool) -> &str {
        let (taken, rest) = self.rest.split_at(self.rest.find(|c| !is(c)).unwrap_or(self.rest.len()));
        self.rest = rest;
        taken
    }

    fn number(&mut self) -> Option<u32> {
        let digits = self.take(|c| c.is_ascii_digit());
        // (The largest is `WHOLE`.)
        (!digits.is_empty()).then(|| digits.parse().unwrap_or(WHOLE).min(WHOLE - 1))
    }

    /// Up to one of `ends`, which is taken too. A `\` before one of `escaped` goes; before
    /// anything else it is one.
    fn until(&mut self, ends: &str, escaped: &str) -> (String, Option<char>) {
        let mut out = String::new();
        while let Some(c) = self.next() {
            match c {
                '\\' if self.peek().is_some_and(|c| escaped.contains(c)) => out.extend(self.next()),
                c if ends.contains(c) => return (out, Some(c)),
                c => out.push(c),
            }
        }
        (out, None)
    }

    /// The parts up to the `}` that ends the place that they are in, if they are in one, or to
    /// the end.
    fn parts(&mut self, depth: usize) -> Vec<Part> {
        let mut parts = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.next() {
            match c {
                '\\' if self.peek().is_some_and(|c| "\\$}".contains(c)) => text.extend(self.next()),
                '}' if depth > 0 => break,
                '$' => match self.place(depth) {
                    Some(part) => {
                        parts.extend((!text.is_empty()).then(|| Part::Text(std::mem::take(&mut text))));
                        parts.push(part);
                    }
                    None => text.push('$'),
                },
                c => text.push(c),
            }
        }
        parts.extend((!text.is_empty()).then_some(Part::Text(text)));
        parts
    }

    /// What follows a `$`, unless that is only one.
    fn place(&mut self, depth: usize) -> Option<Part> {
        let before = self.rest;
        let braces = self.next_if('{');
        let number = self.number();
        let name = if number.is_none() { self.take(|c| c.is_ascii_alphanumeric() || c == '_').to_owned() } else { String::new() };
        if number.is_none() && name.is_empty() {
            self.rest = before;
            return None;
        }
        let (mut inside, mut choices, mut change) = (Vec::new(), Vec::new(), None);
        if braces {
            match self.next() {
                Some(':') if depth < DEEPEST => inside = self.parts(depth + 1),
                Some('|') if number.is_some() => {
                    loop {
                        let (choice, end) = self.until(",|", ",|\\");
                        choices.push(choice);
                        if end != Some(',') {
                            break;
                        }
                    }
                    self.next_if('}');
                }
                Some('/') => change = Some(self.change()),
                Some('}') | None => {}
                // (Some other language's, such as `${a[0]}`.)
                Some(_) => {
                    self.rest = before;
                    return None;
                }
            }
        }
        Some(match number {
            Some(number) => Part::Stop { number, inside, choices, change },
            None => Part::Variable { name, inside, change },
        })
    }

    /// What follows the `/` in `${1/pattern/format/options}`.
    fn change(&mut self) -> Change {
        let (pattern, _) = self.until("/", "/");
        let mut format = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.next() {
            match c {
                '\\' => match self.next() {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some(c) if "\\$}/".contains(c) => text.push(c),
                    c => text.extend(std::iter::once('\\').chain(c)),
                },
                '/' => break,
                '$' => {
                    let before = self.rest;
                    match self.group() {
                        Some(group) => {
                            format.extend((!text.is_empty()).then(|| Format::Text(std::mem::take(&mut text))));
                            format.push(group);
                        }
                        None => {
                            self.rest = before;
                            text.push('$');
                        }
                    }
                }
                c => text.push(c),
            }
        }
        format.extend((!text.is_empty()).then_some(Format::Text(text)));
        let (options, _) = self.until("}", "");
        let has = |c| options.contains(c);
        let pattern = RegexBuilder::new(&pattern).case_insensitive(has('i')).multi_line(has('m')).dot_matches_new_line(has('s')).build().ok();
        Change { pattern, all: has('g'), format }
    }

    fn group(&mut self) -> Option<Format> {
        let braces = self.next_if('{');
        let group = self.number()? as usize;
        if !braces || self.next_if('}') {
            return Some(Format::Group(group, Case::Same));
        }
        if !self.next_if(':') {
            return None;
        }
        let none = String::new;
        Some(match self.peek()? {
            '/' => {
                self.next();
                let case = match &*self.until("}", "").0 {
                    "upcase" => Case::Up,
                    "downcase" => Case::Down,
                    "capitalize" => Case::Capital,
                    "camelcase" => Case::Camel,
                    "pascalcase" => Case::Pascal,
                    "snakecase" => Case::Snake,
                    "kebabcase" => Case::Kebab,
                    _ => Case::Same,
                };
                Format::Group(group, case)
            }
            '+' => {
                self.next();
                Format::If { group, yes: self.until("}", "\\}").0, no: none() }
            }
            '?' => {
                self.next();
                let (yes, end) = self.until(":}", "\\:}");
                let no = if end == Some(':') { self.until("}", "\\}").0 } else { none() };
                Format::If { group, yes, no }
            }
            c => {
                if c == '-' {
                    self.next();
                }
                Format::If { group, yes: format!("${group}"), no: self.until("}", "\\}").0 }
            }
        })
    }
}

impl Change {
    pub fn of(&self, text: &str) -> String {
        let Some(pattern) = &self.pattern else { return text.to_owned() };
        let with = |found: &Captures| {
            let group = |n: usize| found.get(n).map_or("", |m| m.as_str());
            let mut out = String::new();
            for part in &self.format {
                match part {
                    Format::Text(text) => out.push_str(text),
                    Format::Group(n, case) => out.push_str(&case.of(group(*n))),
                    Format::If { group: n, no, .. } if group(*n).is_empty() => out.push_str(no),
                    // (`${1:-other}` is the group itself, if there is one.)
                    Format::If { group: n, yes, .. } if *yes == format!("${n}") => out.push_str(group(*n)),
                    Format::If { yes, .. } => out.push_str(yes),
                }
            }
            out
        };
        pattern.replacen(text, usize::from(!self.all), with).into_owned()
    }
}

impl Case {
    fn of(self, text: &str) -> String {
        let capital = |word: &str| {
            let mut rest = word.chars();
            rest.next().map_or(String::new(), |c| c.to_uppercase().chain(rest).collect())
        };
        // (A word starts after what is no letter, and at a capital after a small one.)
        let words = || {
            let mut words = vec![String::new()];
            let mut last = ' ';
            for c in text.chars() {
                if !c.is_alphanumeric() || (c.is_uppercase() && last.is_lowercase()) {
                    words.push(String::new());
                }
                words.last_mut().expect("there is one").extend(Some(c).filter(|c| c.is_alphanumeric()));
                last = c;
            }
            words.retain(|w| !w.is_empty());
            words
        };
        let small = |with: &str| words().iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join(with);
        match self {
            Case::Same => text.to_owned(),
            Case::Up => text.to_uppercase(),
            Case::Down => text.to_lowercase(),
            Case::Capital => capital(text),
            Case::Pascal => words().iter().map(|w| capital(w)).collect(),
            Case::Camel => words().iter().enumerate().map(|(i, w)| if i == 0 { w.to_lowercase() } else { capital(w) }).collect(),
            Case::Snake => small("_"),
            Case::Kebab => small("-"),
        }
    }
}

// Filling in what is known.

/// The value of a variable: empty if it has none now, and `None` if there is no such variable.
type Variables<'a> = &'a mut dyn FnMut(&str) -> Option<String>;

struct Filling<'a, 'v> {
    /// For each number, the place that is filled in.
    mains: HashMap<u32, &'a Part>,
    variables: Variables<'v>,
    text: String,
    places: Vec<Place>,
    /// How many more parts are looked at.
    left: usize,
}

/// The one of each number that has something in it at first, or else the first one.
fn mains<'a>(parts: &'a [Part], all: &mut HashMap<u32, &'a Part>) {
    for part in parts {
        match part {
            Part::Stop { number, inside, choices, change } => {
                let rank = |p: &Part| match p {
                    Part::Stop { inside, choices, change, .. } => (!inside.is_empty() || !choices.is_empty(), change.is_none()),
                    _ => (false, false),
                };
                let known = all.get(number).map(|p| rank(p));
                if known.is_none_or(|known| known < (!inside.is_empty() || !choices.is_empty(), change.is_none())) {
                    all.insert(*number, part);
                }
                mains(inside, all);
            }
            Part::Variable { inside, .. } => mains(inside, all),
            Part::Text(_) => {}
        }
    }
}

impl<'a> Filling<'a, '_> {
    fn push(&mut self, text: &str) {
        if self.text.len() + text.len() <= LONGEST {
            self.text.push_str(text);
        }
    }

    fn change(change: &Option<Change>, text: String) -> String {
        change.as_ref().map_or(text.clone(), |c| c.of(&text))
    }

    /// `around`: the numbers of the places that `parts` are in.
    fn fill(&mut self, parts: &'a [Part], within: usize, around: &mut Vec<u32>) {
        for part in parts {
            if self.left == 0 {
                return;
            }
            self.left -= 1;
            match part {
                Part::Text(text) => self.push(text),
                Part::Variable { name, inside, change } => match (self.variables)(name) {
                    Some(value) if !value.is_empty() => self.push(&Self::change(change, value)),
                    None if inside.is_empty() => self.push(name),
                    _ => self.fill(inside, within, around),
                },
                Part::Stop { number, inside, choices, change } => {
                    // (It can't be filled in with itself.)
                    if around.contains(number) {
                        continue;
                    }
                    let main = self.mains.get(number).copied().is_some_and(|m| std::ptr::eq(m, part));
                    let (at, start) = (self.places.len(), self.text.len());
                    self.places.push(Place { number: *number, range: start..start, within: Some(within), main, choices: choices.clone(), change: change.clone(), gone: false });
                    if main {
                        around.push(*number);
                        self.fill(inside, at, around);
                        around.pop();
                        choices.first().into_iter().for_each(|c| self.push(c));
                    } else {
                        let text = self.text_in(*number, around);
                        self.push(&Self::change(change, text));
                    }
                    self.places[at].range.end = self.text.len();
                }
            }
        }
    }

    /// What is in the place with this number at first.
    fn text_in(&mut self, number: u32, around: &mut Vec<u32>) -> String {
        let Some(Part::Stop { inside, choices, .. }) = self.mains.get(&number).copied() else { return String::new() };
        if around.len() > DEEPEST {
            return String::new();
        }
        let (text, places) = (std::mem::take(&mut self.text), std::mem::take(&mut self.places));
        around.push(number);
        self.fill(inside, 0, around);
        around.pop();
        choices.first().into_iter().for_each(|c| self.push(c));
        self.places = places;
        std::mem::replace(&mut self.text, text)
    }
}

pub fn fill(snippet: &str, variables: Variables) -> Filled {
    let parts = Reader { rest: snippet }.parts(0);
    let mut all = HashMap::new();
    mains(&parts, &mut all);
    let place = |number, range| Place { number, range, within: None, main: true, choices: Vec::new(), change: None, gone: false };
    let mut filling = Filling { mains: all, variables, text: String::new(), places: vec![place(WHOLE, 0..0)], left: MOST_PARTS };
    filling.fill(&parts, 0, &mut Vec::new());
    let Filling { text, mut places, .. } = filling;
    let end = text.len();
    places[0].range = 0..end;
    // (Without a `$0` it ends at its end.)
    if !places.iter().any(|p| p.number == 0) {
        places.push(Place { within: Some(0), ..place(0, end..end) });
    }
    Filled { text, places }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(snippet: &str) -> Filled {
        fill(snippet, &mut |name| match name {
            "NAME" => Some("some_file.rs".into()),
            "NONE" => Some(String::new()),
            _ => None,
        })
    }

    /// The text, and its places in the order in which they are filled in: `number@start-end`,
    /// with a `'` if it only follows.
    fn read(snippet: &str) -> (String, String) {
        let Filled { text, places } = filled(snippet);
        let one = |p: &Place| format!("{}@{}-{}{}", p.number, p.range.start, p.range.end, if p.main { "" } else { "'" });
        (text, places[1..].iter().map(one).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn places_and_what_is_in_them() {
        for (snippet, text, places) in [
            ("f($1)$0", "f()", "1@2-2 0@3-3"),
            ("f(${1:a}, ${2:b})", "f(a, b)", "1@2-3 2@5-6 0@7-7"),
            ("${2:x}${1}", "x", "2@0-1 1@1-1 0@1-1"),
            ("${1|one,t\\,wo|};", "one;", "1@0-3 0@4-4"),
            ("${1:a${2:b}}c", "abc", "1@0-2 2@1-2 0@3-3"),
            ("$1 ${1:x} $1", "x x x", "1@0-1' 1@2-3 1@4-5' 0@5-5"),
            ("${1:a$2}$1${2:b}", "ababb", "1@0-2 2@1-2' 1@2-4' 2@4-5 0@5-5"),
            ("${1:a$1}", "a", "1@0-1 0@1-1"),
            ("${1:$2}${2:$1}", "", "1@0-0 2@0-0' 2@0-0 1@0-0' 0@0-0"),
            ("a${0:b}c", "abc", "0@1-2"),
        ] {
            assert_eq!(read(snippet), (text.to_owned(), places.to_owned()), "{snippet}");
        }
    }

    #[test]
    fn what_is_only_text() {
        for (snippet, text) in [
            ("\\$display(\\\\\\})", "$display(\\})"),
            ("\\begin{a}\\n", "\\begin{a}\\n"),
            ("$ $$ ${ {}", "$ $$ ${ {}"),
            ("${a[0]} ${1", "${a[0]} "),
            ("${NAME} $NAME.x ${NONE:none} $NONE ${OTHER} ${OTHER:else}", "some_file.rs some_file.rs.x none  OTHER else"),
        ] {
            assert_eq!(read(snippet).0, text, "{snippet}");
        }
    }

    #[test]
    fn changes_on_the_way() {
        for (snippet, text) in [
            ("${NAME/(.*)\\..+$/$1/}", "some_file"),
            ("${NAME/^(.*)\\..+$/${1:/pascalcase}/}", "SomeFile"),
            ("${NAME/_/-/}", "some-file.rs"),
            ("${NAME/[aeiou]/${0:/upcase}/g}", "sOmE_fIlE.rs"),
            ("${NAME/(x)?s/${1:?yes:no}${1:+more}${1:-less}/}", "nolessome_file.rs"),
            ("${NAME/S(.)/$1\\/\\$/i}", "o/$me_file.rs"),
            ("${NAME/(?=no)/x/}", "some_file.rs"),
            ("${1:one two} ${1/(\\w+) (\\w+)/${2:/capitalize}${1:/upcase}/}", "one two TwoONE"),
        ] {
            assert_eq!(read(snippet).0, text, "{snippet}");
        }
        let cases = [Case::Camel, Case::Pascal, Case::Snake, Case::Kebab, Case::Down].map(|c| c.of("someName of_it"));
        assert_eq!(cases, ["someNameOfIt", "SomeNameOfIt", "some_name_of_it", "some-name-of-it", "somename of_it"]);
    }

    #[test]
    fn what_repeats_itself_has_an_end() {
        let twice: String = (1..60).map(|n| format!("${{{n}:${}${}}}", n + 1, n + 1)).collect();
        assert!(filled(&twice).text.len() <= LONGEST);
        filled(&"${1:".repeat(20_000));
        filled(&"$".repeat(20_000));
        filled(&"${1/".repeat(5_000));
    }
}
