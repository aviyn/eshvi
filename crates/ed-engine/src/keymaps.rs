//! Keys that stand for others (`[keys]` in `config.toml`, and `keymap` in `init.lua`).

use ed_proto::{keys, Key, Keymap, Mode};

/// Those that are there unless the settings have others for the same keys.
const OWN: [(&str, &str, &str); 35] = [
    ("n", "<Space><Space>", ":PickFiles"),
    ("n", "<Space>,", ":PickOpen"),
    ("n", "<Space>/", ":PickGrep"),
    ("n", "<Space>:", ":PickCommandHistory"),
    ("n", "<Space>?", ":Keys"),
    ("n", "<Space>ff", ":PickFiles"),
    ("n", "<Space>fb", ":PickOpen"),
    ("n", "<Space>fg", ":PickGitFiles"),
    ("n", "<Space>fr", ":PickRecent"),
    ("n", "<Space>fp", ":PickFolders"),
    ("n", "<Space>gf", ":PickFileHistory"),
    ("n", "<Space>gL", ":PickLineHistory"),
    ("n", "<Space>ss", ":PickSymbols"),
    ("n", "<Space>sS", ":PickProjectSymbols"),
    ("n", "<Space>sd", ":PickProblems"),
    ("n", "<Space>sg", ":PickGrep"),
    ("nv", "<Space>sw", ":PickGrepWord"),
    ("n", "<Space>sB", ":PickGrepOpen"),
    ("n", "<Space>sb", ":PickLines"),
    ("n", "<Space>s\"", ":PickRegisters"),
    ("n", "<Space>s/", ":PickSearchHistory"),
    ("n", "<Space>sC", ":PickCommands"),
    ("n", "<Space>sj", ":PickJumps"),
    ("n", "<Space>sk", ":PickKeymaps"),
    ("n", "<Space>sm", ":PickMarks"),
    ("n", "<Space>sR", ":PickAgain"),
    ("n", "<Space>su", ":PickUndo"),
    ("n", "<Space>uC", ":PickThemes"),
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
    /// What the keys that go on after some are called: the modes, those, and the name.
    names: Vec<(String, Vec<Key>, String)>,
    /// Keys that could still become one.
    typed: Vec<Key>,
}

struct Map {
    modes: String,
    keys: Vec<Key>,
    to: Vec<Key>,
    /// What it does, or nothing.
    desc: String,
}

impl Default for Keymaps {
    fn default() -> Keymaps {
        let mut maps = Keymaps { maps: Vec::new(), names: Vec::new(), typed: Vec::new() };
        maps.set(Vec::new());
        maps
    }
}

impl Keymaps {
    pub fn set(&mut self, maps: Vec<Keymap>) {
        self.typed.clear();
        let own = OWN.map(|(modes, keys, to)| Keymap { modes: modes.into(), keys: keys.into(), to: to.into(), ..Keymap::default() });
        let (names, maps): (Vec<Keymap>, Vec<Keymap>) = maps.into_iter().partition(|m| m.to.is_empty() && !m.desc.is_empty());
        self.names = names.into_iter().map(|m| (m.modes, keys(&m.keys), m.desc)).collect();
        self.maps.clear();
        // (Of two for the same keys, the last one counts.)
        for map in own.into_iter().chain(maps) {
            let keys = keys(&map.keys);
            if map.to.is_empty() {
                let off = map.modes.replace('x', "v");
                self.maps.iter_mut().filter(|m| m.keys == keys).for_each(|m| m.modes.retain(|c| !off.contains(if c == 'x' { 'v' } else { c })));
                self.maps.retain(|m| !m.modes.is_empty());
            } else {
                self.maps.push(Map { modes: map.modes, keys, to: target(&map.to), desc: map.desc });
            }
        }
    }

    /// The name that the keys after these have.
    pub fn name(&self, mode: char, keys: &[Key]) -> Option<&str> {
        self.names.iter().rev().find(|(modes, k, _)| (modes.contains(mode) || (mode == 'v' && modes.contains('x'))) && k == keys).map(|(.., name)| name.as_str())
    }

    /// The modes, the keys, what they stand for, and what that does if it was said: those that
    /// count.
    pub fn all(&self) -> impl Iterator<Item = (&str, &[Key], &[Key], &str)> {
        let counts = |(i, m): &(usize, &Map)| !self.maps[i + 1..].iter().any(|n| n.keys == m.keys && m.modes.chars().all(|c| n.modes.contains(c)));
        self.maps.iter().enumerate().filter(counts).map(|(_, m)| (m.modes.as_str(), &m.keys[..], &m.to[..], m.desc.as_str()))
    }

    pub fn is_waiting(&self) -> bool {
        !self.typed.is_empty()
    }

    /// The keys that wait for more.
    pub fn waiting(&self) -> Option<&[Key]> {
        Some(&self.typed[..]).filter(|t| !t.is_empty())
    }

    /// Whether they stand for something as they are.
    pub fn is_one(&self, mode: Mode) -> bool {
        self.of(mode).any(|m| m.keys == self.typed)
    }

    /// The last of them wasn't meant.
    pub fn take_back(&mut self) {
        self.typed.pop();
    }

    pub fn forget(&mut self) {
        self.typed.clear();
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
        let map = |modes: &str, keys: &str, to: &str| Keymap { modes: modes.into(), keys: keys.into(), to: to.into(), ..Keymap::default() };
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
        m.set(vec![Keymap { modes: "n".into(), keys: "<A-j>".into(), to: "ddp".into(), ..Keymap::default() }]);
        assert_eq!(typed(&mut m, "<M-j>", Mode::Normal), keys("ddp"));
    }

    #[test]
    fn keys_can_be_what_they_were() {
        let mut m = Keymaps::default();
        let off = |modes: &str, keys: &str| Keymap { modes: modes.into(), keys: keys.into(), ..Keymap::default() };
        m.set(vec![off("n", "<C-h>"), off("n", "<Space>ca"), off("n", "gone")]);
        assert_eq!(typed(&mut m, "<C-h><C-l>", Mode::Normal), keys("<C-h><C-w>l"));
        assert_eq!(typed(&mut m, "<Space>ca", Mode::Visual), keys(":CodeActions<CR>"), "that is another mode");
        assert_eq!(m.name('n', &keys("gone")), None);
        assert!(!m.all().any(|(modes, k, ..)| modes.contains('n') && k == keys("<Space>ca")));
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
