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
    /// A snippet to insert, as VS Code writes them: `f(${1:x})`.
    Snippet(String),
    /// Another key, by its name without the `<>`: one with Option (`M-x`) or ⌘ (`D-x`), Ctrl
    /// with one of the above (`C-left`), or `f5`. It does nothing, unless it stands for others.
    Named(String),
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
        let mut base = name;
        let (mut ctrl, mut shift, mut meta, mut cmd) = (false, false, false, false);
        while base.is_char_boundary(2) && base.len() > 2 && base.as_bytes()[1] == b'-' {
            match base.as_bytes()[0].to_ascii_lowercase() {
                b'c' => ctrl = true,
                b's' => shift = true,
                b'm' | b'a' => meta = true,
                b'd' => cmd = true,
                _ => return None,
            }
            base = &base[2..];
        }
        let modified = base.len() < name.len();
        let lower = base.to_ascii_lowercase();
        let known = NAMES.iter().find(|(n, _)| *n == lower).map(|(_, key)| key.clone());
        let mut chars = base.chars();
        let one = match (&known, chars.next(), chars.next()) {
            (Some(Key::Char(c)), ..) => Some(*c),
            (None, Some(c), None) if modified => Some(if shift { c.to_ascii_uppercase() } else { c }),
            _ => None,
        };
        let is_f = lower.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=35).contains(&n)));
        if one.is_none() && known.is_none() && !is_f && lower != "insert" {
            return None;
        }
        match (one, known) {
            _ if meta || cmd => {}
            (Some(c), _) => return Some(if ctrl { Key::ctrl(c) } else { Key::Char(c) }),
            // Shift is often still down from a character before: it is the key without it.
            (None, Some(key)) if !ctrl => return Some(key),
            _ => {}
        }
        let base = one.map_or(lower, String::from);
        let signs = [(ctrl, "C-"), (shift && one.is_none(), "S-"), (meta, "M-"), (cmd, "D-")];
        Some(Key::Named(signs.iter().filter(|(on, _)| *on).map(|(_, sign)| *sign).collect::<String>() + &base))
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

/// The other way around: `keys` gives the same keys for it, but for a `Text` and a `Snippet`,
/// which have no name. Those are written as their characters.
pub fn notation(keys: &[Key]) -> String {
    let mut out = String::new();
    for key in keys {
        match key {
            Key::Char('<') => out.push_str("<lt>"),
            Key::Char(c) => out.push(*c),
            Key::Ctrl(' ') => out.push_str("<C-Space>"),
            Key::Ctrl(c) => out.extend(["<C-", c.encode_utf8(&mut [0; 4]), ">"]),
            Key::Text(text) | Key::Snippet(text) => out.push_str(&text.replace('<', "<lt>")),
            Key::Esc => out.push_str("<Esc>"),
            Key::Enter => out.push_str("<CR>"),
            Key::Tab => out.push_str("<Tab>"),
            Key::ShiftTab => out.push_str("<S-Tab>"),
            Key::Backspace => out.push_str("<BS>"),
            Key::Delete => out.push_str("<Del>"),
            Key::Left => out.push_str("<Left>"),
            Key::Right => out.push_str("<Right>"),
            Key::Up => out.push_str("<Up>"),
            Key::Down => out.push_str("<Down>"),
            Key::Home => out.push_str("<Home>"),
            Key::End => out.push_str("<End>"),
            Key::PageUp => out.push_str("<PageUp>"),
            Key::PageDown => out.push_str("<PageDown>"),
            Key::Named(name) => out.extend(["<", &name.replace('<', "lt"), ">"]),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notation_of_keys() {
        for text in ["dw", "<C-w>v", "a<lt>b<Esc>", "<Up><S-Tab><PageDown><C-Space><C-\\>", "f <Space>", "\"ayiw", "f<CR><Tab><BS><Del>", "<M-lt><C-S-Left><F5>"] {
            assert_eq!(keys(&notation(&keys(text))), keys(text), "{text}");
        }
        assert_eq!(notation(&keys("d/a<lt>b<cr>")), "d/a<lt>b<CR>");
    }

    #[test]
    fn names_of_keys() {
        assert_eq!(keys("<C-w>v"), [Key::Ctrl('w'), Key::Char('v')]);
        assert_eq!(keys("a<lt>b<Esc>"), [Key::Char('a'), Key::Char('<'), Key::Char('b'), Key::Esc]);
        assert_eq!(keys("<C-I><C-[><C-M>"), [Key::Tab, Key::Esc, Key::Enter]);
        assert_eq!(keys("a < b > <b>"), "a < b > <b>".chars().map(Key::Char).collect::<Vec<_>>());
        assert_eq!(keys("<C-Space><C-Bslash>"), [Key::Ctrl(' '), Key::Ctrl('\\')]);
        assert_eq!(keys("<<"), [Key::Char('<'), Key::Char('<')]);
    }

    #[test]
    fn modifiers() {
        assert_eq!(keys("<S-CR><S-BS><S-Left><S-Space><S-Tab><S-a>"), [Key::Enter, Key::Backspace, Key::Left, Key::Char(' '), Key::ShiftTab, Key::Char('A')]);
        let named = |name: &str| vec![Key::Named(name.into())];
        for (notation, name) in [("<M-[>", "M-["), ("<A-x>", "M-x"), ("<M-X>", "M-X"), ("<M-S-x>", "M-X"), ("<M-lt>", "M-<"), ("<D-s>", "D-s"), ("<C-Left>", "C-left"), ("<C-S-M-Up>", "C-S-M-up"), ("<F5>", "f5"), ("<S-F12>", "S-f12"), ("<Insert>", "insert"), ("<C-M-->", "C-M--")] {
            assert_eq!(keys(notation), named(name), "{notation}");
        }
        for text in ["<x-y>", "<c->", "<m-ab>", "<f>", "<f99>", "<é-a>", "<->"] {
            assert_eq!(keys(text), text.chars().map(Key::Char).collect::<Vec<_>>(), "{text}");
        }
    }
}
