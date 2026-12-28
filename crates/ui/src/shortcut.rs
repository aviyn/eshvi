//! Keyboard shortcuts as menus write them: `⌘S`, `⇧⌘S`, `⌥⌘S`, `⌃\``, `F12`.

/// A parsed shortcut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shortcut {
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// One character ("S", "`", "-") or a key name ("F12").
    pub key: String,
}

/// Parse a macOS-style shortcut: modifier symbols (⌃ ⌥ ⇧ ⌘) then a key.
pub fn parse_shortcut(text: &str) -> Option<Shortcut> {
    let mut s = Shortcut::default();
    let mut rest = text.trim();
    while let Some(c) = rest.chars().next() {
        let flag = match c {
            '⌘' => &mut s.cmd,
            '⇧' => &mut s.shift,
            '⌥' => &mut s.alt,
            '⌃' => &mut s.ctrl,
            _ => break,
        };
        *flag = true;
        rest = &rest[c.len_utf8()..];
    }
    let single = rest.chars().count() == 1;
    let fkey = rest.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=20).contains(&n));
    (single || fkey).then(|| Shortcut { key: rest.to_uppercase(), ..s })
}

/// The shortcut for a menu item.
#[cfg(target_os = "macos")]
pub fn accelerator(s: &Shortcut) -> Option<muda::accelerator::Accelerator> {
    use muda::accelerator::{Accelerator, Code, Modifiers};
    let mut mods = Modifiers::empty();
    for (on, m) in [(s.cmd, Modifiers::META), (s.shift, Modifiers::SHIFT), (s.alt, Modifiers::ALT), (s.ctrl, Modifiers::CONTROL)] {
        if on {
            mods |= m;
        }
    }
    let code = match s.key.as_str() {
        k if k.len() > 1 => match k {
            "F1" => Code::F1,
            "F2" => Code::F2,
            "F3" => Code::F3,
            "F4" => Code::F4,
            "F5" => Code::F5,
            "F6" => Code::F6,
            "F7" => Code::F7,
            "F8" => Code::F8,
            "F9" => Code::F9,
            "F10" => Code::F10,
            "F11" => Code::F11,
            "F12" => Code::F12,
            _ => return None,
        },
        k => match k.chars().next()? {
            c @ 'A'..='Z' => format!("Key{c}").parse().ok()?,
            c @ '0'..='9' => format!("Digit{c}").parse().ok()?,
            '`' => Code::Backquote,
            '-' => Code::Minus,
            '=' => Code::Equal,
            ',' => Code::Comma,
            '.' => Code::Period,
            '/' => Code::Slash,
            '\\' => Code::Backslash,
            ';' => Code::Semicolon,
            '\'' => Code::Quote,
            '[' => Code::BracketLeft,
            ']' => Code::BracketRight,
            '↑' => Code::ArrowUp,
            '↓' => Code::ArrowDown,
            _ => return None,
        },
    };
    Some(Accelerator::new(mods, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_macos_shortcuts() {
        let s = |cmd, shift, alt, ctrl, key: &str| Some(Shortcut { cmd, shift, alt, ctrl, key: key.into() });
        assert_eq!(parse_shortcut("⌘S"), s(true, false, false, false, "S"));
        assert_eq!(parse_shortcut("⇧⌘s"), s(true, true, false, false, "S"));
        assert_eq!(parse_shortcut("⌥⌘S"), s(true, false, true, false, "S"));
        assert_eq!(parse_shortcut("⌃`"), s(false, false, false, true, "`"));
        assert_eq!(parse_shortcut("⌃⇧-"), s(false, true, false, true, "-"));
        assert_eq!(parse_shortcut("⇧F12"), s(false, true, false, false, "F12"));
        assert_eq!(parse_shortcut("⌘\\"), s(true, false, false, false, "\\"));
        assert_eq!(parse_shortcut("⌥⌘↑"), s(true, false, true, false, "↑"));
        for bad in ["", "⌘", ":w", "Ctrl-S", "F99"] {
            assert_eq!(parse_shortcut(bad), None, "{bad:?}");
        }
    }
}
