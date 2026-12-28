//! Keys that stand for others (`keymap` in `init.lua`).

use ed_proto::{keys, Key, Keymap, Mode};

/// Those that are there unless `init.lua` has others for the same keys.
const OWN: [(&str, &str, &str); 13] = [
    ("n", "<Space>ss", ":PickSymbols"),
    ("n", "<Space>sS", ":PickProjectSymbols"),
    ("n", "<Space>sd", ":PickProblems"),
    ("n", "<Space>sg", ":PickGrep"),
    ("nv", "<Space>sw", ":PickGrepWord"),
    ("n", "<Space>sB", ":PickGrepOpen"),
    ("nv", "<Space>ca", ":CodeActions"),
    ("n", "<Space>hs", ":StageChange"),
    ("n", "<Space>hr", ":UndoChange"),
    // (As between the panels.)
    ("n", "<C-h>", "<C-w>h"),
    ("n", "<C-j>", "<C-w>j"),
    ("n", "<C-k>", "<C-w>k"),
    ("n", "<C-l>", "<C-w>l"),
];

pub struct Keymaps {
    maps: Vec<Map>,
    /// Keys that could still become one.
    typed: Vec<Key>,
}

struct Map {
    modes: String,
    keys: Vec<Key>,
    to: Vec<Key>,
}

impl Default for Keymaps {
    fn default() -> Keymaps {
        let mut maps = Keymaps { maps: Vec::new(), typed: Vec::new() };
        maps.set(Vec::new());
        maps
    }
}

impl Keymaps {
    pub fn set(&mut self, maps: Vec<Keymap>) {
        self.typed.clear();
        let own = OWN.map(|(modes, keys, to)| Keymap { modes: modes.into(), keys: keys.into(), to: to.into() });
        // (Of two for the same keys, the last one counts.)
        self.maps = own.into_iter().chain(maps).map(|m| Map { modes: m.modes, keys: keys(&m.keys), to: target(&m.to) }).collect();
    }

    pub fn is_waiting(&self) -> bool {
        !self.typed.is_empty()
    }

    fn of(&self, mode: Mode) -> impl Iterator<Item = &Map> {
        let letter = match mode {
            Mode::Normal => 'n',
            Mode::Insert | Mode::Replace => 'i',
            Mode::Visual | Mode::VisualLine | Mode::VisualBlock => 'v',
            Mode::Line | Mode::Confirm => ' ',
        };
        self.maps.iter().filter(move |m| m.modes.contains(letter) || (letter == 'v' && m.modes.contains('x')))
    }

    /// A key was typed: what the core gets for it, unless more keys could follow
    /// (`is_waiting`). `free`: no command is being typed that this key would go on with.
    pub fn key(&mut self, key: Key, mode: Mode, free: bool) -> Vec<Key> {
        if self.typed.is_empty() && !free {
            return vec![key];
        }
        self.typed.push(key);
        self.take(mode, false)
    }

    /// No more keys came.
    pub fn give_up(&mut self, mode: Mode) -> Vec<Key> {
        self.take(mode, true)
    }

    fn take(&mut self, mode: Mode, all: bool) -> Vec<Key> {
        let mut out = Vec::new();
        while !self.typed.is_empty() {
            let typed = &self.typed;
            if !all && self.of(mode).any(|m| m.keys.len() > typed.len() && m.keys.starts_with(typed)) {
                break;
            }
            let found = self.of(mode).filter(|m| !m.keys.is_empty() && typed.starts_with(&m.keys)).max_by_key(|m| m.keys.len());
            let used = match found {
                Some(map) => {
                    out.extend(map.to.iter().cloned());
                    map.keys.len()
                }
                None => {
                    out.push(typed[0].clone());
                    1
                }
            };
            self.typed.drain(..used);
        }
        out
    }
}

/// `:PickFiles` needs no `<CR>`, as in the plan's `init.lua`.
fn target(to: &str) -> Vec<Key> {
    let mut to = keys(to);
    if to.first() == Some(&Key::Char(':')) && !to.contains(&Key::Enter) {
        to.push(Key::Enter);
    }
    to
}

#[cfg(test)]
mod tests {
    use super::*;

    fn maps() -> Keymaps {
        let mut maps = Keymaps::default();
        let map = |modes: &str, keys: &str, to: &str| Keymap { modes: modes.into(), keys: keys.into(), to: to.into() };
        maps.set(vec![map("n", "<Space>sd", "x"), map("n", "<Space>ff", "no"), map("n", "<Space>ff", ":PickFiles"), map("nv", "<Space>f", "gg"), map("i", "jk", "<Esc>")]);
        maps
    }

    fn typed(maps: &mut Keymaps, notation: &str, mode: Mode) -> Vec<Key> {
        let mut out = Vec::new();
        for key in keys(notation) {
            out.extend(maps.key(key, mode, true));
        }
        out
    }

    #[test]
    fn keys_become_others() {
        let mut m = maps();
        assert_eq!(typed(&mut m, "<Space>ff", Mode::Normal), keys(":PickFiles<CR>"));
        assert_eq!(typed(&mut m, "x<Space>fx", Mode::Normal), keys("xggx"));
        // Eshvi's own, and the user's instead of one of those.
        assert_eq!(typed(&mut m, "<Space>ss<Space>sd", Mode::Normal), keys(":PickSymbols<CR>x"));
        assert_eq!(typed(&mut m, "<Space>f", Mode::Visual), keys("gg"));
        assert_eq!(typed(&mut m, "jjk", Mode::Insert), keys("j<Esc>"));
        assert_eq!(typed(&mut m, "jk", Mode::Insert), [Key::Esc]);
        assert_eq!(typed(&mut m, "<Space>ff", Mode::Line), keys(" ff"));
        m.set(vec![Keymap { modes: "n".into(), keys: "<A-j>".into(), to: "ddp".into() }]);
        assert_eq!(typed(&mut m, "<M-j>", Mode::Normal), keys("ddp"));
    }

    #[test]
    fn waiting_ends() {
        let mut m = maps();
        assert_eq!(typed(&mut m, "<Space>f", Mode::Normal), []);
        assert!(m.is_waiting());
        assert_eq!(m.give_up(Mode::Normal), keys("gg"));
        assert!(!m.is_waiting());
        // `f<Space>` is a command of its own.
        assert_eq!(m.key(Key::Char(' '), Mode::Normal, false), [Key::Char(' ')]);
    }
}
