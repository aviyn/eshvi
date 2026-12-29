//! Recording a macro: the keys typed become whole commands (`Step`), each once it is complete.
//! What a command inserts is its text as it was in the end, with the Backspaces done.

use ed_proto::{notation, Key, Step};

use crate::objects;

/// What the core says after a key, for the recording.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// The line that is being typed after `:`, `/` or `?`.
    pub line: Option<String>,
    pub inserting: bool,
    pub selecting: bool,
    /// A closing bracket came by itself in the last insertion, and wasn't typed.
    pub unclosed: bool,
    /// No command is under way: the next key begins one.
    pub at_rest: bool,
}

#[derive(Debug)]
pub struct Recorder {
    pub name: char,
    steps: Vec<Step>,
    /// Those of the command that isn't complete yet.
    keys: Vec<Key>,
    /// Where in `keys` the insertion starts.
    inserts: Option<usize>,
    /// Where what is typed after `:` starts, and what was there by itself (`'<,'>`).
    line: Option<(usize, String)>,
    /// A register was put in that line, which another time has something else.
    as_typed: bool,
    /// The last line that was typed to its end: the sign, and the text.
    entered: Option<(char, String)>,
    /// Something was selected on the way, or already when the command began.
    selected: bool,
    began_selecting: bool,
    /// Only the very keys will do.
    exact: bool,
}

impl Recorder {
    pub fn new(name: char, selecting: bool) -> Recorder {
        Recorder { name, steps: Vec::new(), keys: Vec::new(), inserts: None, line: None, as_typed: false, entered: None, selected: selecting, began_selecting: selecting, exact: false }
    }

    /// How many keys of the command being typed there are.
    pub fn typed(&self) -> usize {
        self.keys.len()
    }

    /// `keys` for those from number `from` on.
    pub fn replace(&mut self, from: usize, keys: Vec<Key>) {
        self.keys.truncate(from);
        self.keys.extend(keys);
    }

    /// `key` was typed, and this is how it was before and after. `entered` is the line that it
    /// ended, and `exact` whether it did something that only the keys themselves can say.
    pub fn key(&mut self, key: Key, before: &State, after: &State, entered: Option<(char, String)>, exact: bool) {
        self.exact |= exact;
        self.selected |= after.selecting;
        self.as_typed |= before.line.is_some() && key == Key::Ctrl('r');
        self.keys.push(key);
        if before.line.is_some() && after.line.as_ref().is_none_or(|_| entered.is_some()) {
            if let (Some((at, first)), Some((sign, text))) = (self.line.take(), entered) {
                if !self.as_typed {
                    self.keys.truncate(at);
                    let rest = text.strip_prefix(&first).unwrap_or_else(|| {
                        self.keys.push(Key::Ctrl('u'));
                        &text
                    });
                    self.keys.extend(rest.chars().map(Key::Char));
                    self.keys.push(Key::Enter);
                }
                self.entered = Some((sign, text));
            }
        }
        if let (None, Some(line)) = (&self.line, &after.line) {
            self.line = Some((self.keys.len(), line.clone()));
        }
        if after.inserting && !before.inserting && self.inserts.is_none() {
            self.inserts = Some(self.keys.len());
        }
        if after.at_rest {
            self.exact |= self.inserts.is_some() && after.unclosed;
            self.complete();
        }
    }

    /// The command ended by itself (a click, say), if there was one.
    pub fn settle(&mut self, now: &State) {
        if now.at_rest && !self.keys.is_empty() {
            self.keys.push(Key::Esc);
            self.exact |= self.inserts.is_some() && now.unclosed;
            self.complete();
        }
    }

    /// Nothing more is recorded.
    pub fn end(mut self) -> Vec<Step> {
        // (A selection that goes on.)
        self.exact = true;
        self.complete();
        self.steps
    }

    fn complete(&mut self) {
        let done = std::mem::replace(self, Recorder::new(self.name, false));
        self.steps = done.steps.clone();
        if !done.keys.is_empty() {
            self.steps.extend(done.step());
        }
    }

    fn step(self) -> Vec<Step> {
        let keys = &self.keys;
        let normal = |keys: &[Key], text| vec![Step::Normal { keys: notation(keys), text }];
        let has_text = |keys: &[Key]| keys.iter().any(|k| matches!(k, Key::Text(_) | Key::Snippet(_)));
        let given_up = matches!(keys.last(), Some(Key::Esc | Key::Ctrl('c')));
        if self.exact || self.began_selecting {
            return exactly(keys);
        }
        if let Some(at) = self.inserts {
            let typed = &keys[at..keys.len() - usize::from(given_up)];
            return match typed_text(typed) {
                Some(text) if !has_text(&keys[..at]) => normal(&keys[..at], Some(text).filter(|t| !t.is_empty())),
                _ => exactly(keys),
            };
        }
        match &self.entered {
            Some((':', text)) if !self.selected && !self.as_typed => return if text.is_empty() { Vec::new() } else { vec![Step::Cmd(text.clone())] },
            Some(('/', text)) if keys[0] == Key::Char('/') && !self.as_typed && !text.is_empty() => return vec![Step::Search(text.clone())],
            Some(_) => {}
            // (It did nothing.)
            None if given_up && !self.selected => return Vec::new(),
            None => {}
        }
        if has_text(keys) { exactly(keys) } else { normal(keys, None) }
    }
}

fn exactly(keys: &[Key]) -> Vec<Step> {
    let mut steps = Vec::new();
    for part in keys.split_inclusive(|k| matches!(k, Key::Text(_) | Key::Snippet(_))) {
        let (text, keys) = match part.split_last() {
            Some((Key::Text(text), keys)) => (Some(Step::Paste(text.clone())), keys),
            Some((Key::Snippet(text), keys)) => (Some(Step::Snippet(text.clone())), keys),
            _ => (None, part),
        };
        if !keys.is_empty() {
            steps.push(Step::Keys(notation(keys)));
        }
        steps.extend(text);
    }
    steps
}

/// What typing `keys` inserts, if that is all they do.
fn typed_text(keys: &[Key]) -> Option<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut text = String::new();
    for key in keys {
        // What is on this line, which is where these stay.
        let line = text.rfind('\n').map_or(0, |i| i + 1);
        match key {
            Key::Char(c) => text.push(*c),
            Key::Enter => text.push('\n'),
            Key::Tab => text.push('\t'),
            // (These lines and tabs would come out as typed ones do.)
            Key::Text(t) if !t.contains(char::is_control) => text.push_str(t),
            // (After a line break there can be blanks, and a Tab can be several.)
            Key::Backspace if !text.is_empty() && !text.ends_with(['\n', '\t']) => {
                let last = text.graphemes(true).next_back().map_or(0, str::len);
                text.truncate(text.len() - last);
            }
            Key::Ctrl('w') if !text[line..].trim_start().is_empty() => text.truncate(line + objects::word_before(&text[line..])),
            Key::Ctrl('u') if text[line..].starts_with(|c: char| !c.is_whitespace()) => text.truncate(line),
            // (Those of the completion menu.)
            Key::Ctrl('n' | 'p' | ' ' | '@') => {}
            _ => return None,
        }
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed_proto::keys;

    #[test]
    fn typed_text_has_its_backspaces_done() {
        let typed = |notation: &str| typed_text(&keys(notation));
        assert_eq!(typed("helo<BS>lo").as_deref(), Some("hello"));
        assert_eq!(typed("one two<C-w>x<CR>y").as_deref(), Some("one x\ny"));
        assert_eq!(typed("a<CR>one two<C-u>b").as_deref(), Some("a\nb"));
        assert_eq!(typed("e\u{301}<BS>x").as_deref(), Some("x"));
        assert_eq!(typed_text(&[Key::Char('a'), Key::Text("bc".into())]).as_deref(), Some("abc"));
        for other in ["<BS>", "a<BS><BS>", "a<Left>", "a<CR><BS>", "<Tab><BS>", "  <C-w>", " a<C-u>", "<C-r>a", "a<Del>"] {
            assert_eq!(typed(other), None, "{other}");
        }
        assert_eq!(typed_text(&[Key::Text("a\n\tb".into())]), None);
    }
}
