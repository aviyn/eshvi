//! What `:set` sets.

use ed_proto::Side;

/// How a file's lines are indented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indent {
    /// How many cells a tab goes to a multiple of.
    pub tabstop: u32,
    /// What `>` and `<` indent by; 0 is `tabstop`.
    pub shiftwidth: u32,
    /// The Tab key and `>` give spaces, not tabs.
    pub expandtab: bool,
}

impl Default for Indent {
    fn default() -> Indent {
        Indent { tabstop: 8, shiftwidth: 8, expandtab: false }
    }
}

impl Indent {
    pub fn width(self) -> usize {
        (if self.shiftwidth == 0 { self.tabstop } else { self.shiftwidth }).max(1) as usize
    }

    pub fn tab(self) -> usize {
        self.tabstop.max(1) as usize
    }

    /// The cells that the blanks `text` starts with take.
    pub fn cells(self, text: &str) -> usize {
        text.chars().map_while(|c| matches!(c, ' ' | '\t').then_some(c)).fold(0, |n, c| if c == '\t' { n + self.tab() - n % self.tab() } else { n + 1 })
    }

    /// Blanks that take `cells`.
    pub fn blanks(self, cells: usize) -> String {
        let tabs = if self.expandtab { 0 } else { cells / self.tab() };
        "\t".repeat(tabs) + &" ".repeat(cells - tabs * self.tab())
    }
}

/// How a split shows its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub number: bool,
    pub relativenumber: bool,
    pub wrap: bool,
    /// The line that the cursor is in has a background of its own.
    pub cursorline: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look { number: true, relativenumber: false, wrap: true, cursorline: false }
    }
}

/// `indent` and `look` are for files and splits to come; each has its own, which `:set`
/// changes too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub indent: Indent,
    pub look: Look,
    pub ignorecase: bool,
    pub smartcase: bool,
    pub hlsearch: bool,
    /// How many rows are kept above and below the cursor.
    pub scrolloff: u32,
    /// How wide `gq` and `gw` make lines; 0 is 79.
    pub textwidth: u32,
    /// `:vsplit` and `:split` put the new one at the right, and below.
    pub splitright: bool,
    pub splitbelow: bool,
    /// What is yanked and deleted goes to the system's clipboard, and `p` puts what is there.
    pub clipboard: bool,
    /// The bracket that goes with the one at the cursor is marked.
    pub matchparen: bool,
    /// Where else the word at the cursor is on the screen is marked.
    pub cursorword: bool,
    /// Typing a bracket or a quote puts the closing one after the cursor.
    pub autopairs: bool,
    /// `s` and `S` jump to what is typed after them; or else they are Vim's.
    pub jumplabels: bool,
    /// After a pause within a command it is shown what can follow.
    pub keyhints: bool,
    /// What language servers say between the words of a text is shown.
    pub inlayhints: bool,
    /// Words are colored by what language servers say that they are, not only by the grammar.
    pub semantictokens: bool,
    /// How long a plugin may run, in milliseconds.
    pub plugintimeout: u32,
    /// What `:make` runs, by the shell.
    pub makeprg: String,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            indent: Indent::default(),
            look: Look::default(),
            ignorecase: false,
            smartcase: false,
            hlsearch: true,
            scrolloff: 0,
            textwidth: 0,
            splitright: false,
            splitbelow: false,
            clipboard: false,
            matchparen: true,
            cursorword: true,
            autopairs: true,
            jumplabels: true,
            keyhints: true,
            inlayhints: true,
            semantictokens: true,
            plugintimeout: 1000,
            makeprg: "make".into(),
        }
    }
}

const NAMES: &[(&str, &str)] = &[
    ("number", "nu"),
    ("relativenumber", "rnu"),
    ("wrap", "wrap"),
    ("tabstop", "ts"),
    ("shiftwidth", "sw"),
    ("expandtab", "et"),
    ("ignorecase", "ic"),
    ("smartcase", "scs"),
    ("hlsearch", "hls"),
    ("cursorline", "cul"),
    ("scrolloff", "so"),
    ("textwidth", "tw"),
    ("splitright", "spr"),
    ("splitbelow", "sb"),
    ("clipboard", "cb"),
    ("matchparen", "matchparen"),
    ("cursorword", "cursorword"),
    ("autopairs", "autopairs"),
    ("jumplabels", "jumplabels"),
    ("keyhints", "keyhints"),
    ("inlayhints", "inlayhints"),
    ("semantictokens", "semantictokens"),
    ("plugintimeout", "pto"),
    ("makeprg", "mp"),
];

/// What an option is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    Flag(bool),
    Number(u32),
    Word(String),
}

impl Setting {
    /// The argument of `:set` that makes the option `name` this.
    pub fn arg(&self, name: &str) -> String {
        match self {
            Setting::Flag(on) => format!("{}{name}", if *on { "" } else { "no" }),
            Setting::Number(n) => format!("{name}={n}"),
            Setting::Word(word) => format!("{name}={word}"),
        }
    }
}

enum Value<'a> {
    Flag(&'a mut bool),
    Number(&'a mut u32),
    /// `clipboard`: whether it has one of the names that it can have.
    Clipboard(&'a mut bool),
    Text(&'a mut String),
}

/// Both are the one clipboard that a Mac has.
const CLIPBOARDS: [&str; 2] = ["unnamed", "unnamedplus"];

impl Options {
    /// Where a new split goes: above or on the left, as in Vim, unless it was said otherwise.
    pub fn side(&self, across: bool) -> Side {
        match (across, self.splitright, self.splitbelow) {
            (true, true, _) => Side::Right,
            (true, false, _) => Side::Left,
            (false, _, true) => Side::Down,
            (false, _, false) => Side::Up,
        }
    }

    /// All of them, by their long names.
    pub fn all(mut self) -> Vec<(&'static str, Setting)> {
        let mut setting = |name| match self.value(name) {
            Value::Flag(on) => Setting::Flag(*on),
            Value::Number(n) => Setting::Number(*n),
            Value::Text(text) => Setting::Word(text.clone()),
            Value::Clipboard(on) => Setting::Word(if *on { CLIPBOARDS[0] } else { "" }.into()),
        };
        NAMES.iter().map(|(name, _)| (*name, setting(name))).collect()
    }

    fn value(&mut self, name: &str) -> Value<'_> {
        match name {
            "number" => Value::Flag(&mut self.look.number),
            "relativenumber" => Value::Flag(&mut self.look.relativenumber),
            "wrap" => Value::Flag(&mut self.look.wrap),
            "tabstop" => Value::Number(&mut self.indent.tabstop),
            "shiftwidth" => Value::Number(&mut self.indent.shiftwidth),
            "expandtab" => Value::Flag(&mut self.indent.expandtab),
            "ignorecase" => Value::Flag(&mut self.ignorecase),
            "smartcase" => Value::Flag(&mut self.smartcase),
            "inlayhints" => Value::Flag(&mut self.inlayhints),
            "semantictokens" => Value::Flag(&mut self.semantictokens),
            "cursorline" => Value::Flag(&mut self.look.cursorline),
            "scrolloff" => Value::Number(&mut self.scrolloff),
            "textwidth" => Value::Number(&mut self.textwidth),
            "splitright" => Value::Flag(&mut self.splitright),
            "splitbelow" => Value::Flag(&mut self.splitbelow),
            "clipboard" => Value::Clipboard(&mut self.clipboard),
            "matchparen" => Value::Flag(&mut self.matchparen),
            "cursorword" => Value::Flag(&mut self.cursorword),
            "autopairs" => Value::Flag(&mut self.autopairs),
            "jumplabels" => Value::Flag(&mut self.jumplabels),
            "keyhints" => Value::Flag(&mut self.keyhints),
            "plugintimeout" => Value::Number(&mut self.plugintimeout),
            "makeprg" => Value::Text(&mut self.makeprg),
            _ => Value::Flag(&mut self.hlsearch),
        }
    }

    /// One argument of `:set`: `wrap`, `nowrap`, `wrap!`, `ts=4`, or `ts?`, which gives the
    /// message to show.
    pub fn set(&mut self, arg: &str) -> Result<Option<String>, String> {
        let end = arg.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(arg.len());
        let (word, rest) = arg.split_at(end);
        let find = |word: &str| NAMES.iter().find(|(long, short)| word == *long || word == *short).map(|(long, _)| *long);
        let (name, off) = match find(word) {
            Some(name) => (name, false),
            None => (word.strip_prefix("no").and_then(find).ok_or_else(|| format!("There is no option {word}"))?, true),
        };
        let wrong = || format!("Not a value for {name}: {arg}");
        match (self.value(name), rest) {
            (Value::Flag(flag), "?") => return Ok(Some(format!("{}{name}", if *flag { "" } else { "no" }))),
            (Value::Number(number), "?" | "") if !off => return Ok(Some(format!("{name}={number}"))),
            (Value::Flag(flag), "!") if !off => *flag = !*flag,
            (Value::Flag(flag), "") => *flag = !off,
            (Value::Number(number), _) if !off => {
                let new = rest.strip_prefix(['=', ':']).and_then(|n| n.parse().ok()).ok_or_else(wrong)?;
                // (A minute is long enough to think that Eshvi hangs.)
                let most = match name {
                    "plugintimeout" => 60_000,
                    "textwidth" => 1000,
                    _ => 100,
                };
                if new > most || (new == 0 && matches!(name, "tabstop" | "plugintimeout")) {
                    return Err(wrong());
                }
                *number = new;
            }
            (Value::Text(text), "?" | "") if !off => return Ok(Some(format!("{name}={text}"))),
            (Value::Text(text), _) if !off => {
                // (Blanks need no `\ ` here, but can have one, as in Vim.)
                let new = rest.strip_prefix(['=', ':']).ok_or_else(wrong)?.replace("\\ ", " ");
                *text = Some(new.trim()).filter(|n| !n.is_empty()).ok_or_else(wrong)?.to_owned();
            }
            (Value::Clipboard(on), "?" | "") if !off => return Ok(Some(format!("clipboard={}", if *on { CLIPBOARDS[0] } else { "" }))),
            (Value::Clipboard(on), _) if !off => {
                let new = rest.strip_prefix('+').unwrap_or(rest).strip_prefix(['=', ':']).ok_or_else(wrong)?;
                if !new.split(',').all(|n| n.is_empty() || CLIPBOARDS.contains(&n)) {
                    return Err(format!("clipboard is unnamed, unnamedplus or nothing, not {new}"));
                }
                *on = !new.is_empty() || (*on && rest.starts_with('+'));
            }
            _ => return Err(wrong()),
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_of_them_can_be_set_to_what_they_are() {
        let mut other = Options::default();
        for (name, setting) in Options::default().all() {
            let different = match setting {
                Setting::Flag(on) => Setting::Flag(!on),
                Setting::Number(n) => Setting::Number(n + 1),
                Setting::Word(_) => Setting::Word("unnamed".into()),
            };
            assert_eq!(other.set(&different.arg(name)), Ok(None), "{name}");
        }
        assert!(other.clone().all().iter().zip(Options::default().all()).all(|(a, b)| *a != b));
        for (name, setting) in Options::default().all() {
            assert_eq!(other.set(&setting.arg(name)), Ok(None), "{name}");
        }
        assert_eq!(other, Options::default());
    }

    #[test]
    fn set() {
        let mut options = Options::default();
        for arg in ["ts=4", "shiftwidth:2", "et", "nowrap", "nu!", "ic"] {
            assert_eq!(options.set(arg), Ok(None), "{arg}");
        }
        assert_eq!(options.indent, Indent { tabstop: 4, shiftwidth: 2, expandtab: true });
        assert_eq!(options.look, Look { number: false, wrap: false, ..Look::default() });
        assert_eq!(options.set("ts?"), Ok(Some("tabstop=4".into())));
        assert_eq!(options.set("wrap?"), Ok(Some("nowrap".into())));
        assert_eq!((options.set("plugintimeout=5000"), options.plugintimeout), (Ok(None), 5000));
        assert!(options.set("pto=0").is_err() && options.set("pto=100000").is_err());
        assert_eq!((options.set("so=12"), options.scrolloff), (Ok(None), 12));
        for (arg, on) in [("clipboard=unnamed", true), ("clipboard=", false), ("cb+=unnamedplus", true), ("cb+=", true), ("cb=unnamed,unnamedplus", true)] {
            assert_eq!((options.set(arg), options.clipboard), (Ok(None), on), "{arg}");
        }
        assert_eq!(options.set("clipboard?"), Ok(Some("clipboard=unnamed".into())));
        for arg in ["noclipboard", "clipboard=x", "clipboard!", "spell", "ts=0", "ts=x", "nots", "wrap=1", "=", ""] {
            assert!(options.set(arg).is_err(), "{arg}");
        }
    }

    #[test]
    fn blanks() {
        let tabs = Indent { tabstop: 4, shiftwidth: 0, expandtab: false };
        assert_eq!((tabs.width(), tabs.cells("  \tx"), tabs.blanks(6)), (4, 4, "\t  ".into()));
        assert_eq!(Indent { expandtab: true, ..tabs }.blanks(6), "      ");
    }
}
