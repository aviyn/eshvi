//! What grammars call things. Each has names of its own (Lua's `if` is a `conditional`, Rust's
//! a `keyword`): these are made the same, so a theme needs only one.

/// Names, or the first parts of longer ones, and what they are here.
const SAME: [(&str, &str); 40] = [
    ("character", "string"),
    ("character.special", "string.special"),
    ("charset", "keyword"),
    ("cimport", "keyword"),
    ("cinclude", "keyword"),
    ("conditional", "keyword"),
    ("delimiter", "punctuation.delimiter"),
    ("escape", "string.escape"),
    ("exception", "keyword"),
    ("field", "property"),
    ("float", "number"),
    ("function.call", "function"),
    ("function.method.call", "function.method"),
    ("import", "keyword"),
    ("include", "keyword"),
    ("keyframes", "keyword"),
    ("media", "keyword"),
    ("method", "function.method"),
    ("method.call", "function.method"),
    ("namespace", "module"),
    ("number.float", "number"),
    ("parameter", "variable.parameter"),
    ("preproc", "keyword.directive"),
    ("repeat", "keyword"),
    ("storageclass", "keyword"),
    ("string.regex", "string.regexp"),
    ("supports", "keyword"),
    ("symbol", "string.special"),
    ("text.danger", "comment.error"),
    ("text.emphasis", "markup.italic"),
    ("text.literal", "markup.raw"),
    ("text.note", "comment.note"),
    ("text.reference", "markup.link"),
    ("text.strong", "markup.strong"),
    ("text.title", "markup.heading"),
    ("text.uri", "markup.link"),
    ("text.warning", "comment.warning"),
    ("type.definition", "type"),
    ("variable.field", "property"),
    ("variable.member", "property"),
];

/// What a query's capture makes of its text.
#[derive(Debug, PartialEq)]
pub enum Capture {
    /// It is this.
    Is(String),
    /// It is plain text, whatever it is in.
    Plain,
    /// Nothing: it serves the query's own tests, or something other than color. (Errors too: a
    /// signature alone in a popup is one, and so is a file while it's typed.)
    Not,
}

/// `aliases` are the user's own, which count before those here.
pub fn capture(name: &str, aliases: &[(String, String)]) -> Capture {
    let name = name.to_ascii_lowercase();
    let own = || prefixes(&name).find_map(|part| aliases.iter().find(|(n, _)| *n == part).map(|(_, same)| format!("{same}{}", &name[part.len()..])));
    let name = own().unwrap_or(name);
    if name.starts_with('_') || ["error", "spell", "nospell", "conceal", "clean", "fold", "indent", "local", "injection"].contains(&name.split('.').next().unwrap_or("")) {
        return Capture::Not;
    }
    if name == "none" {
        return Capture::Plain;
    }
    let same = prefixes(&name).find_map(|part| SAME.iter().find(|(n, _)| *n == part).map(|(_, same)| format!("{same}{}", &name[part.len()..])));
    Capture::Is(same.unwrap_or(name))
}

/// The name and its first parts, the longest first: `a.b.c`, `a.b`, `a`. (What has another
/// name here is the longest of them; the rest stays behind it.)
fn prefixes(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), |n| n.rfind('.').map(|dot| &n[..dot]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammars_names_are_made_the_same() {
        let is = |n: &str| match capture(n, &[]) {
            Capture::Is(name) => name,
            other => panic!("{n}: {other:?}"),
        };
        assert_eq!(is("keyword"), "keyword");
        assert_eq!(is("conditional"), "keyword");
        assert_eq!(is("conditional.ternary"), "keyword.ternary");
        assert_eq!(is("function.macro"), "function.macro");
        assert_eq!(is("text.title"), "markup.heading");
        assert_eq!(is("cImport"), "keyword");
        assert_eq!(capture("none", &[]), Capture::Plain);
        assert_eq!(capture("_name", &[]), Capture::Not);
        assert_eq!(capture("spell", &[]), Capture::Not);
        let own = [("my.thing".to_owned(), "conditional".to_owned()), ("field".into(), "type".into())];
        assert_eq!(capture("my.thing.x", &own), Capture::Is("keyword.x".into()));
        assert_eq!(capture("field", &own), Capture::Is("type".into()));
        assert_eq!(capture("my", &own), Capture::Is("my".into()));
    }
}
