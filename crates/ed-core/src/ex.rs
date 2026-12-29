//! Reading a `:` command: its lines, its name and what follows.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    /// Counted from 1.
    Number(usize),
    /// `.`
    Here,
    /// `$`
    Last,
    Mark(char),
}

/// A line: `.+3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    pub base: Base,
    pub offset: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command<'a> {
    pub from: Option<Address>,
    /// The second one, or the only one.
    pub to: Option<Address>,
    pub name: &'a str,
    pub bang: bool,
    pub args: &'a str,
    /// The same three for a name with digits and `_` in it, which a macro's or a plugin's can
    /// have: `:s1` is that, or `:s` with `1`.
    pub long: Option<(&'a str, bool, &'a str)>,
}

/// An address that `text` starts with, and what is after it.
pub fn address(text: &str) -> Result<(Option<Address>, &str), String> {
    let text = text.trim_start();
    let mut chars = text.chars();
    let (base, mut rest) = match chars.next() {
        Some('.') => (Some(Base::Here), chars.as_str()),
        Some('$') => (Some(Base::Last), chars.as_str()),
        Some('\'') => match chars.next() {
            Some(name) => (Some(Base::Mark(name)), chars.as_str()),
            None => return Err("A mark's name has to follow '".into()),
        },
        Some('0'..='9') => {
            let (number, rest) = digits(text);
            (Some(Base::Number(number)), rest)
        }
        _ => (None, text),
    };
    let mut offset = None;
    loop {
        rest = rest.trim_start();
        let (sign, after) = match rest.as_bytes().first() {
            Some(b'+') => (1, &rest[1..]),
            Some(b'-') => (-1, &rest[1..]),
            _ => break,
        };
        let by;
        (by, rest) = if after.starts_with(|c: char| c.is_ascii_digit()) { digits(after) } else { (1, after) };
        let by = i64::try_from(by).unwrap_or(i64::MAX);
        offset = Some(offset.unwrap_or(0_i64).saturating_add(sign * by));
    }
    let address = match (base, offset) {
        (None, None) => None,
        (base, offset) => Some(Address { base: base.unwrap_or(Base::Here), offset: offset.unwrap_or(0) }),
    };
    Ok((address, rest))
}

fn digits(text: &str) -> (usize, &str) {
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    (text[..end].parse().unwrap_or(usize::MAX >> 2), &text[end..])
}

pub fn parse(text: &str) -> Result<Command<'_>, String> {
    let text = text.trim_start_matches([' ', '\t', ':']);
    let here = Address { base: Base::Here, offset: 0 };
    let (from, to, rest) = if let Some(rest) = text.strip_prefix('%') {
        (Some(Address { base: Base::Number(1), offset: 0 }), Some(Address { base: Base::Last, offset: 0 }), rest)
    } else {
        let (first, rest) = address(text)?;
        match rest.strip_prefix(',') {
            Some(rest) => {
                let (second, rest) = address(rest)?;
                (Some(first.unwrap_or(here)), Some(second.unwrap_or(here)), rest)
            }
            None => (None, first, rest),
        }
    };
    let rest = rest.trim_start();
    // (`:&` is `:s` again.)
    if let Some(args) = rest.strip_prefix('&') {
        return Ok(Command { from, to, name: "s", bang: false, args: args.trim_start(), long: None });
    }
    let end = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
    let long = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    let long = (end > 0 && long > end).then(|| {
        let (name, rest) = rest.split_at(long);
        let args = rest.strip_prefix('!');
        (name, args.is_some(), args.unwrap_or(rest).trim_start())
    });
    let (name, rest) = rest.split_at(end);
    // (`:s!a!b!` has it as its delimiter.)
    let (bang, args) = match rest.strip_prefix('!') {
        Some(args) if name != "s" => (true, args),
        _ => (false, rest),
    };
    if name.is_empty() && !args.trim().is_empty() {
        return Err(format!("Not a command: {}", rest.trim()));
    }
    Ok(Command { from, to, name, bang, args: args.trim_start(), long })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Base, offset: i64) -> Option<Address> {
        Some(Address { base, offset })
    }

    #[test]
    fn ranges() {
        let range = |text| parse(text).map(|c| (c.from, c.to, c.name.to_owned())).unwrap();
        assert_eq!(range("w"), (None, None, "w".into()));
        assert_eq!(range("12"), (None, at(Base::Number(12), 0), "".into()));
        assert_eq!(range(":%s/a/b/"), (at(Base::Number(1), 0), at(Base::Last, 0), "s".into()));
        assert_eq!(range("'<,'>d"), (at(Base::Mark('<'), 0), at(Base::Mark('>'), 0), "d".into()));
        assert_eq!(range(".,$-2t."), (at(Base::Here, 0), at(Base::Last, -2), "t".into()));
        assert_eq!(range(" +,+3 d"), (at(Base::Here, 1), at(Base::Here, 3), "d".into()));
        assert_eq!(range(",5d"), (at(Base::Here, 0), at(Base::Number(5), 0), "d".into()));
        assert_eq!(range("3-+2--d"), (None, at(Base::Number(3), -1), "d".into()));
        assert!(parse("'").is_err() && parse("#").is_err());
        let much = "9".repeat(19);
        let offset = |text: String| parse(&text).unwrap().to.unwrap().offset;
        assert!(offset(format!("+{much}+{much}+{much}d")) > 1 << 60);
        assert!(offset(format!("{much}-{much}-{much}-{much}d")) < -(1 << 60));
    }

    #[test]
    fn names_and_arguments() {
        let read = |text| {
            let c = parse(text).unwrap();
            (c.name, c.bang, c.args)
        };
        assert_eq!(read("e! a b"), ("e", true, "a b"));
        assert_eq!(read("s#a/b#c#g"), ("s", false, "#a/b#c#g"));
        assert_eq!(read("s!a!b!"), ("s", false, "!a!b!"));
        assert_eq!(read("m$"), ("m", false, "$"));
        assert_eq!((read("&"), read("%&&")), (("s", false, ""), ("s", false, "&")));
        assert_eq!(read("normal Ax "), ("normal", false, "Ax "));
        assert_eq!(parse("2let_line2! 3").unwrap().long, Some(("let_line2", true, "3")));
        assert_eq!((parse("d3").unwrap().long, parse("d 3").unwrap().long, parse("3").unwrap().long), (Some(("d3", false, "")), None, None));
    }
}
