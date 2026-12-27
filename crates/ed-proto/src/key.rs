//! Keys, and how Vim writes them: `<C-w>v`.

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A character that was typed, with Shift already in it.
    Char(char),
    /// Ctrl with a letter (in lower case) or another character. Ctrl-i is `Tab`, Ctrl-m
    /// `Enter` and Ctrl-[ `Esc`, as in a terminal.
    Ctrl(char),
    Esc,
    Enter,
    Tab,
    ShiftTab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// Text that came at once: pasted, or from an input method.
    Text(String),
}

const NAMES: &[(&str, Key)] = &[
    ("esc", Key::Esc),
    ("cr", Key::Enter),
    ("enter", Key::Enter),
    ("return", Key::Enter),
    ("tab", Key::Tab),
    ("s-tab", Key::ShiftTab),
    ("bs", Key::Backspace),
    ("del", Key::Delete),
    ("left", Key::Left),
    ("right", Key::Right),
    ("up", Key::Up),
    ("down", Key::Down),
    ("home", Key::Home),
    ("end", Key::End),
    ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown),
    ("space", Key::Char(' ')),
    ("lt", Key::Char('<')),
    ("bar", Key::Char('|')),
    ("bslash", Key::Char('\\')),
];

impl Key {
    pub fn ctrl(c: char) -> Key {
        match c.to_ascii_lowercase() {
            'i' => Key::Tab,
            'm' => Key::Enter,
            '[' => Key::Esc,
            c => Key::Ctrl(c),
        }
    }

    /// The key that types `c`, as when text is run as keys (`:normal`).
    pub fn typing(c: char) -> Key {
        match c {
            '\u{1b}' => Key::Esc,
            '\n' | '\r' => Key::Enter,
            '\t' => Key::Tab,
            '\u{8}' | '\u{7f}' => Key::Backspace,
            c if c < ' ' => Key::ctrl((c as u8 + 96) as char),
            c => Key::Char(c),
        }
    }

    fn named(name: &str) -> Option<Key> {
        let lower = name.to_ascii_lowercase();
        if let Some((_, key)) = NAMES.iter().find(|(n, _)| *n == lower) {
            return Some(key.clone());
        }
        let rest = lower.strip_prefix("c-")?;
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => Some(Key::ctrl(c)),
            // `<C-Space>`
            _ => match NAMES.iter().find(|(n, _)| *n == rest) {
                Some((_, Key::Char(c))) => Some(Key::Ctrl(*c)),
                _ => None,
            },
        }
    }
}

/// The keys in Vim's notation. A `<` that starts no key's name is that character.
pub fn keys(notation: &str) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut rest = notation;
    while let Some(c) = rest.chars().next() {
        let named = rest.strip_prefix('<').and_then(|r| r.split_once('>')).and_then(|(name, after)| Some((Key::named(name)?, after)));
        match named {
            Some((key, after)) => {
                keys.push(key);
                rest = after;
            }
            None => {
                keys.push(Key::typing(c));
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notation() {
        assert_eq!(keys("<C-w>v"), [Key::Ctrl('w'), Key::Char('v')]);
        assert_eq!(keys("a<lt>b<Esc>"), [Key::Char('a'), Key::Char('<'), Key::Char('b'), Key::Esc]);
        assert_eq!(keys("<C-I><C-[><C-M>"), [Key::Tab, Key::Esc, Key::Enter]);
        assert_eq!(keys("a < b > <b>"), "a < b > <b>".chars().map(Key::Char).collect::<Vec<_>>());
        assert_eq!(keys("<C-Space><C-Bslash>"), [Key::Ctrl(' '), Key::Ctrl('\\')]);
        assert_eq!(keys("<<"), [Key::Char('<'), Key::Char('<')]);
    }
}
