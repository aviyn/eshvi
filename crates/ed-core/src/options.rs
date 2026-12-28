//! What `:set` sets.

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
}

impl Default for Look {
    fn default() -> Look {
        Look { number: true, relativenumber: false, wrap: true }
    }
}

/// `indent` and `look` are for files and splits to come; each has its own, which `:set`
/// changes too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub indent: Indent,
    pub look: Look,
    pub ignorecase: bool,
    pub smartcase: bool,
    pub hlsearch: bool,
    /// What language servers say between the words of a text is shown.
    pub inlayhints: bool,
    /// How long a plugin may run, in milliseconds.
    pub plugintimeout: u32,
}

impl Default for Options {
    fn default() -> Options {
        Options { indent: Indent::default(), look: Look::default(), ignorecase: false, smartcase: false, hlsearch: true, inlayhints: true, plugintimeout: 1000 }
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
    ("inlayhints", "inlayhints"),
    ("plugintimeout", "pto"),
];

enum Value<'a> {
    Flag(&'a mut bool),
    Number(&'a mut u32),
}

impl Options {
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
            "plugintimeout" => Value::Number(&mut self.plugintimeout),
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
                let most = if name == "plugintimeout" { 60_000 } else { 100 };
                if new > most || (new == 0 && matches!(name, "tabstop" | "plugintimeout")) {
                    return Err(wrong());
                }
                *number = new;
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
    fn set() {
        let mut options = Options::default();
        for arg in ["ts=4", "shiftwidth:2", "et", "nowrap", "nu!", "ic"] {
            assert_eq!(options.set(arg), Ok(None), "{arg}");
        }
        assert_eq!(options.indent, Indent { tabstop: 4, shiftwidth: 2, expandtab: true });
        assert_eq!(options.look, Look { number: false, relativenumber: false, wrap: false });
        assert_eq!(options.set("ts?"), Ok(Some("tabstop=4".into())));
        assert_eq!(options.set("wrap?"), Ok(Some("nowrap".into())));
        assert_eq!((options.set("plugintimeout=5000"), options.plugintimeout), (Ok(None), 5000));
        assert!(options.set("pto=0").is_err() && options.set("pto=100000").is_err());
        for arg in ["spell", "ts=0", "ts=x", "nots", "wrap=1", "=", ""] {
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
