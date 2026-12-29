//! Names of files and links in a line, for `gf` and `gx`.

/// What a file's name can have in it. (Not `:` and blanks, which come after one.)
fn in_name(c: char) -> bool {
    c.is_alphanumeric() || "/.-_+#$%~@=".contains(c)
}

/// The name of a file at byte `at` of `line`, or after it, and the line's number that follows.
pub fn file_at(line: &str, at: usize) -> Option<(String, Option<u32>)> {
    let at = at.min(line.len());
    let from = if line[at..].starts_with(in_name) {
        line[..at].rfind(|c| !in_name(c)).map_or(0, |i| i + line[i..].chars().next().map_or(0, char::len_utf8))
    } else {
        at + line[at..].find(in_name)?
    };
    let end = line[from..].find(|c| !in_name(c)).map_or(line.len(), |i| from + i);
    // (A sentence's last word has its full stop with it.)
    let name = line[from..end].trim_end_matches('.');
    let name = if name.is_empty() { &line[from..end] } else { name };
    // `a.c:12`, `a.c(12)`, `a.c line 12`, `"a.c", line 12`
    let after = &line[from + name.len()..];
    let after = after.trim_start_matches(|c: char| c.is_whitespace() || "\"',:(@".contains(c));
    let after = after.strip_prefix("line").map_or(after, str::trim_start);
    let digits = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
    Some((name.to_owned(), after[..digits].parse().ok().filter(|n| *n > 0)))
}

/// The link at byte `at` of `line`: an address there, or that of the Markdown link whose text
/// it is, or else the only one in the line.
pub fn link_at(line: &str, at: usize) -> Option<String> {
    let all = links(line);
    let on = |(from, link): &&(usize, &str)| (*from..from + link.len()).contains(&at);
    if let Some((_, link)) = all.iter().find(on) {
        return Some((*link).to_owned());
    }
    // `[text](address)`
    let markdown = |(from, _): &&(usize, &str)| {
        let Some(text) = line[..*from].strip_suffix("](") else { return false };
        text.rfind('[').is_some_and(|open| (open..*from).contains(&at))
    };
    if let Some((_, link)) = all.iter().find(markdown) {
        return Some((*link).to_owned());
    }
    match &all[..] {
        [(_, link)] => Some((*link).to_owned()),
        _ => None,
    }
}

/// The addresses in `line`, and where each starts.
fn links(line: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = ["https://", "http://", "mailto:"].iter().filter_map(|s| line[from..].find(s)).min() {
        let start = from + at;
        let rest = &line[start..];
        let mut link = &rest[..rest.find(|c: char| c.is_whitespace() || c.is_control() || "\"'<>`|\\^{}".contains(c)).unwrap_or(rest.len())];
        // What a sentence has after it isn't in it, nor is a bracket that wasn't opened in it.
        loop {
            let unopened = |open: char, close: char| link.ends_with(close) && link.matches(close).count() > link.matches(open).count();
            if link.ends_with(['.', ',', ';', ':', '!', '?', '*']) || unopened('(', ')') || unopened('[', ']') {
                link = &link[..link.len() - 1];
            } else {
                break;
            }
        }
        // (`](` in the middle of one is the end of a link's text.)
        link = link.find("](").map_or(link, |i| &link[..i]);
        found.push((start, link));
        from = start + link.len().max(1);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_files() {
        let of = |line: &str| {
            let at = line.find('|').unwrap();
            file_at(&line.replacen('|', "", 1), at)
        };
        let is = |name: &str, line| Some((name.to_owned(), line));
        assert_eq!(of("`include \"de|fs.svh\""), is("defs.svh", None));
        assert_eq!(of("|`include \"defs.svh\""), is("include", None));
        assert_eq!(of("see src/ma|in.rs:12:5"), is("src/main.rs", Some(12)));
        assert_eq!(of("ERROR a.sv|(33): no"), is("33", None));
        assert_eq!(of("ERROR |a.sv(33): no"), is("a.sv", Some(33)));
        assert_eq!(of("File \"/a/b|.py\", line 7, in f"), is("/a/b.py", Some(7)));
        assert_eq!(of("|  It is in ../x/ü.md."), is("It", None));
        assert_eq!(of("It is in |../x/ü.md."), is("../x/ü.md", None));
        assert_eq!(of("a |"), None);
    }

    #[test]
    fn links_in_a_line() {
        let of = |line: &str| {
            let at = line.find('|').unwrap();
            link_at(&line.replacen('|', "", 1), at)
        };
        let is = |link: &str| Some(link.to_owned());
        assert_eq!(of("go to http|s://a.org/b?c=d#e, please"), is("https://a.org/b?c=d#e"));
        assert_eq!(of("(https://a.org/x_(y)|)."), is("https://a.org/x_(y)"));
        assert_eq!(of("[the te|xt](https://a.org) and [more](https://b.org)"), is("https://a.org"));
        assert_eq!(of("[the text](https://a.org) and [mo|re](https://b.org)"), is("https://b.org"));
        assert_eq!(of("[the text](https://a.org) a|nd [more](https://b.org)"), None);
        assert_eq!(of("|// see <https://a.org>"), is("https://a.org"));
        assert_eq!(of("|file:///etc/passwd javascript:x"), None);
    }
}
