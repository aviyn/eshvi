//! What servers answer, read into Eshvi's types. Whatever is missing or strange in an answer is
//! left out.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use ed_proto::{Diagnostic, Hint, Parameter, Pos, Severity, Signature, Signatures, Symbol};
use ropey::Rope;
use serde_json::{json, Value};

use crate::position::{self, Encoding};
use crate::uri;

/// A change to a text: what is in the range becomes the other.
pub type Change = (Range<Pos>, String);

/// A place in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub start: Pos,
    pub end: Pos,
    /// The line it starts in.
    pub line: String,
}

/// What a word can be completed to.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub kind: &'static str,
    pub detail: String,
    /// What the typed word is compared with.
    pub filter: String,
    pub sort: String,
    /// What is put in, and where in it the cursor goes.
    pub text: String,
    pub cursor: usize,
    /// The lines after the first are indented as they should be.
    pub indented: bool,
    /// Where what it replaces starts, if that isn't where the word does.
    pub start: Option<Pos>,
    /// How many bytes after the cursor it replaces too.
    pub after: usize,
    /// In Markdown.
    pub docs: String,
    /// Changes elsewhere that go with it, such as an import.
    pub more: Vec<Change>,
    /// As the server said it.
    pub(crate) raw: Value,
}

/// Something that a server can do for a part of a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: String,
    /// `quickfix`, `refactor.extract`, …; empty if it isn't said.
    pub kind: String,
    /// The most likely one to want.
    pub preferred: bool,
    /// Whose it is, and which run of that.
    pub(crate) server: u64,
    pub(crate) run: u64,
    /// As the server said it: an action, or only a command.
    pub(crate) raw: Value,
}

impl Item {
    /// A word that no server says.
    pub fn word(word: String) -> Item {
        Item {
            label: word.clone(),
            kind: "",
            detail: String::new(),
            filter: word.clone(),
            sort: String::new(),
            cursor: word.len(),
            text: word,
            indented: false,
            start: None,
            after: 0,
            docs: String::new(),
            more: Vec::new(),
            raw: Value::Null,
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// `MarkupContent`, `MarkedString`, or several of those, as Markdown.
pub fn markdown(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_owned(),
        Value::Array(all) => all.iter().map(markdown).filter(|m| !m.is_empty()).collect::<Vec<_>>().join("\n\n---\n\n"),
        Value::Object(o) => {
            let said = value["value"].as_str().unwrap_or_default().trim();
            let language = o.get("language").and_then(Value::as_str);
            match language {
                _ if said.is_empty() => String::new(),
                Some(language) => fenced(language, said),
                // (Its lines and spaces are to stay.)
                None if value["kind"] == "plaintext" => fenced("", said),
                None => said.to_owned(),
            }
        }
        _ => String::new(),
    }
}

fn fenced(language: &str, code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{language}\n{code}\n{fence}")
}

const KINDS: [&str; 26] = [
    "", "Text", "Method", "Function", "Constructor", "Field", "Variable", "Class", "Interface", "Module", "Property", "Unit", "Value", "Enum", "Keyword", "Snippet", "Color", "File",
    "Reference", "Folder", "EnumMember", "Constant", "Struct", "Event", "Operator", "TypeParameter",
];
const SYMBOLS: [&str; 27] = [
    "", "File", "Module", "Namespace", "Package", "Class", "Method", "Property", "Field", "Constructor", "Enum", "Interface", "Function", "Variable", "Constant", "String", "Number", "Boolean",
    "Array", "Object", "Key", "Null", "EnumMember", "Struct", "Event", "Operator", "TypeParameter",
];

fn kind(names: &'static [&'static str], value: &Value) -> &'static str {
    value.as_u64().and_then(|n| names.get(n as usize)).copied().unwrap_or_default()
}

/// The texts of files, each read once.
pub struct Texts<'a> {
    pub open: &'a dyn Fn(&std::path::Path) -> Option<Rope>,
    pub read: HashMap<PathBuf, Option<Rope>>,
}

impl Texts<'_> {
    pub fn of(&mut self, path: &std::path::Path) -> Option<&Rope> {
        let open = self.open;
        let read = || open(path).or_else(|| std::fs::read(path).ok().map(|t| Rope::from_str(&String::from_utf8_lossy(&t).replace("\r\n", "\n"))));
        self.read.entry(path.to_owned()).or_insert_with(read).as_ref()
    }
}

/// `Location`, `LocationLink`, or several, each once.
pub fn locations(value: &Value, encoding: Encoding, texts: &mut Texts) -> Vec<Location> {
    let all: Vec<&Value> = if value.is_array() { list(value).collect() } else { vec![value] };
    let mut out: Vec<Location> = Vec::new();
    for one in all {
        let (uri, range) = if one["targetUri"].is_string() { (&one["targetUri"], &one["targetSelectionRange"]) } else { (&one["uri"], &one["range"]) };
        let Some(found) = location(uri, range, encoding, texts) else { continue };
        if !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

fn location(uri: &Value, range: &Value, encoding: Encoding, texts: &mut Texts) -> Option<Location> {
    let path = uri::path(uri.as_str()?)?;
    let text = texts.of(&path)?;
    // (A project's symbol can come without its range.)
    let range = position::range(text, range, encoding).unwrap_or_default();
    let line = text.get_line(range.start.line as usize).map(|l| l.to_string()).unwrap_or_default();
    Some(Location { path, start: range.start, end: range.end, line: line.trim_end_matches('\n').to_owned() })
}

pub fn symbols(value: &Value, text: &Rope, encoding: Encoding) -> Vec<Symbol> {
    fn add(value: &Value, depth: usize, read: &dyn Fn(&Value) -> Option<Range<Pos>>, out: &mut Vec<Symbol>) {
        // (A `SymbolInformation` has a location, and no children.)
        let range = if value["range"].is_object() { &value["range"] } else { &value["location"]["range"] };
        let Some(range) = read(range) else { return };
        let at = read(&value["selectionRange"]).map_or(range.start, |r| r.start);
        out.push(Symbol { name: self::text(&value["name"]), detail: self::text(&value["detail"]), kind: kind(&SYMBOLS, &value["kind"]), start: range.start, end: range.end, at, depth });
        // (Nobody nests them deeper. A stack has an end.)
        if depth < 100 {
            list(&value["children"]).for_each(|c| add(c, depth + 1, read, out));
        }
    }
    let read = |range: &Value| position::range(text, range, encoding);
    let mut out = Vec::new();
    list(value).for_each(|s| add(s, 0, &read, &mut out));
    out.sort_by_key(|s| (s.start, s.depth));
    out
}

/// A symbol of the project: where it is, its name, kind, and what it is in.
pub fn project_symbols(value: &Value, encoding: Encoding, texts: &mut Texts) -> Vec<(Location, String, &'static str, String)> {
    let one = |s: &Value| Some((location(&s["location"]["uri"], &s["location"]["range"], encoding, texts)?, text(&s["name"]), kind(&SYMBOLS, &s["kind"]), text(&s["containerName"])));
    list(value).filter_map(one).collect()
}

pub fn signatures(value: &Value) -> Option<Signatures> {
    let index = |v: &Value| v.as_u64().map(|n| n as usize);
    let all = index(&value["activeParameter"]);
    let one = |s: &Value| {
        let label = text(&s["label"]);
        let units: Vec<usize> = label.char_indices().flat_map(|(at, c)| std::iter::repeat_n(at, c.len_utf16())).chain([label.len()]).collect();
        let mut from = 0;
        let parameter = |p: &Value| {
            let (start, end) = match &p["label"] {
                // (Counted as in UTF-16, whatever is agreed for files.)
                Value::Array(ends) => (*units.get(index(ends.first()?)?)?, *units.get(index(ends.get(1)?)?)?),
                // Its name, after the ones before it.
                name => {
                    let name = name.as_str().filter(|n| !n.is_empty())?;
                    let start = from + label[from..].find(name)?;
                    from = start + name.len();
                    (start, from)
                }
            };
            Some(Parameter { start, end, docs: markdown(&p["documentation"]) })
        };
        let parameters = list(&s["parameters"]).map(parameter).map(Option::unwrap_or_default).collect();
        Signature { parameters, active: index(&s["activeParameter"]).or(all), label }
    };
    let list: Vec<Signature> = list(&value["signatures"]).map(one).filter(|s| !s.label.is_empty()).collect();
    let active = index(&value["activeSignature"]).filter(|i| *i < list.len()).unwrap_or(0);
    (!list.is_empty()).then_some(Signatures { list, active })
}

pub fn diagnostic(value: &Value, text: &Rope, encoding: Encoding) -> Option<Diagnostic> {
    let range = position::range(text, &value["range"], encoding)?;
    let code = match &value["code"] {
        Value::Number(n) => n.to_string(),
        code => self::text(code),
    };
    Some(Diagnostic {
        start: range.start,
        end: range.end,
        severity: severity(value),
        message: self::text(&value["message"]).trim().to_owned(),
        source: self::text(&value["source"]),
        code,
        unused: list(&value["tags"]).any(|t| t == 1),
    })
}

pub fn severity(diagnostic: &Value) -> Severity {
    match diagnostic["severity"].as_u64() {
        Some(2) => Severity::Warning,
        Some(3) => Severity::Info,
        Some(4) => Severity::Hint,
        _ => Severity::Error,
    }
}

pub fn changes(value: &Value, text: &Rope, encoding: Encoding) -> Vec<Change> {
    list(value).filter_map(|e| position::change(text, &e["range"], e["newText"].as_str()?, encoding)).collect()
}

/// The actions of `server`. Those that can't be done now are left out.
pub fn actions(value: &Value, server: u64, run: u64) -> Vec<Action> {
    let one = |a: &Value| {
        let title = a["title"].as_str()?.split('\n').next()?.trim().to_owned();
        let can = !title.is_empty() && a["disabled"].is_null();
        can.then(|| Action { title, kind: text(&a["kind"]), preferred: a["isPreferred"] == true, server, run, raw: a.clone() })
    };
    list(value).filter_map(one).collect()
}

/// The command of an action, or the one that is all of it.
pub fn command(action: &Value) -> Option<&Value> {
    [action, &action["command"]].into_iter().find(|c| c["command"].is_string())
}

pub fn hints(value: &Value, text: &Rope, encoding: Encoding) -> Vec<Hint> {
    let one = |h: &Value| {
        let at = position::range(text, &json!({ "start": h["position"], "end": h["position"] }), encoding)?.start;
        let label = match &h["label"] {
            Value::String(s) => s.clone(),
            parts => list(parts).filter_map(|p| p["value"].as_str()).collect(),
        };
        // (It is drawn in a line.)
        let label: String = label.trim().chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let space = |name: &str| if h[name] == true { " " } else { "" };
        // (2: the name of a parameter.)
        (!label.is_empty()).then(|| Hint { at, text: format!("{}{label}{}", space("paddingLeft"), space("paddingRight")).into(), of_next: h["kind"] == 2 })
    };
    let mut all: Vec<Hint> = list(value).filter_map(one).collect();
    all.sort_by_key(|h| h.at);
    all
}

/// A `WorkspaceEdit`: the changes to each file. An error is what it needs that can't be done.
/// `old`: whether there is a newer text of a file than the one with that number.
pub fn workspace_edit(value: &Value, encoding: Encoding, texts: &mut Texts, old: &dyn Fn(&Path, u64) -> bool) -> Result<Vec<(PathBuf, Vec<Change>)>, String> {
    let mut out: Vec<(PathBuf, Vec<Change>)> = Vec::new();
    let mut add = |uri: &str, edits: &Value| {
        let path = uri::path(uri).ok_or_else(|| format!("{uri} would change, which isn't a file"))?;
        let text = texts.of(&path).ok_or_else(|| format!("{} would change, and can't be read", path.display()))?;
        let mut new = changes(edits, text, encoding);
        match out.iter_mut().find(|(p, _)| *p == path) {
            Some((_, changes)) => changes.append(&mut new),
            None => out.push((path, new)),
        }
        Ok::<(), String>(())
    };
    if value["documentChanges"].is_array() {
        for change in list(&value["documentChanges"]) {
            if change["kind"].is_string() {
                return Err("it would create, rename or delete files too, which Eshvi can't do for a server".into());
            }
            let of = &change["textDocument"];
            let uri = of["uri"].as_str().unwrap_or_default();
            // (Some always say 0.)
            if let (Some(path), Some(version @ 1..)) = (uri::path(uri), of["version"].as_u64()) {
                if old(&path, version) {
                    return Err("The text was changed meanwhile, so nothing was done".into());
                }
            }
            add(uri, &change["edits"])?;
        }
    } else {
        for (uri, edits) in value["changes"].as_object().into_iter().flatten() {
            add(uri, edits)?;
        }
    }
    out.retain(|(_, changes)| !changes.is_empty());
    Ok(out)
}

/// The items for the word at `cursor`, and whether there are others once more of it is typed.
pub fn completion(value: &Value, text: &Rope, cursor: Pos, encoding: Encoding) -> (Vec<Item>, bool) {
    let items = if value.is_array() { value } else { &value["items"] };
    (list(items).filter_map(|i| item(i, text, cursor, encoding)).collect(), value["isIncomplete"] == true)
}

pub fn item(value: &Value, text: &Rope, cursor: Pos, encoding: Encoding) -> Option<Item> {
    let label = value["label"].as_str()?.trim();
    let edit = &value["textEdit"];
    let new = edit["newText"].as_str().or(value["insertText"].as_str()).unwrap_or(label).replace("\r\n", "\n");
    // (No server is told that Eshvi has snippets. Some send them all the same.)
    let (new, at) = if value["insertTextFormat"] == 2 { plain(&new) } else { (new.clone(), new.len()) };
    let range = if edit["range"].is_object() { &edit["range"] } else { &edit["insert"] };
    let range = position::range(text, range, encoding).filter(|r| r.start.line == cursor.line && r.start <= cursor && r.end.line == cursor.line);
    let details = &value["labelDetails"];
    let more = details["detail"].as_str().unwrap_or_default();
    let detail = [&details["description"], &value["detail"]].into_iter().filter_map(Value::as_str).find(|d| !d.is_empty()).unwrap_or_default();
    Some(Item {
        label: format!("{label}{more}"),
        kind: kind(&KINDS, &value["kind"]),
        detail: detail.split('\n').next().unwrap_or_default().to_owned(),
        filter: value["filterText"].as_str().unwrap_or(label).to_owned(),
        sort: value["sortText"].as_str().unwrap_or(label).to_owned(),
        text: new,
        cursor: at,
        indented: value["insertTextMode"] == 1,
        start: range.as_ref().map(|r| r.start),
        after: range.map_or(0, |r| r.end.byte.saturating_sub(cursor.byte) as usize),
        docs: docs(value),
        more: changes(&value["additionalTextEdits"], text, encoding),
        raw: value.clone(),
    })
}

/// About an item: its type, unless what follows says that too, and what it is for.
fn docs(value: &Value) -> String {
    let about = markdown(&value["documentation"]);
    let detail = value["detail"].as_str().unwrap_or_default().trim();
    if detail.is_empty() || about.contains(detail) {
        return about;
    }
    // (No language: the server doesn't say in which one it is.)
    let detail = fenced("", detail);
    if about.is_empty() { detail } else { format!("{detail}\n\n---\n\n{about}") }
}

/// A snippet as text, with what its fields have in them at first, and where the first field is.
fn plain(snippet: &str) -> (String, usize) {
    /// Up to the `}` that ends the field, if it is in one.
    fn read(chars: &mut std::iter::Peekable<std::str::Chars>, in_field: bool, out: &mut String, first: &mut Option<(u32, usize)>) {
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                '}' if in_field => return,
                '$' => {
                    let braces = chars.next_if_eq(&'{').is_some();
                    let mut name = String::new();
                    let number = chars.peek().is_some_and(char::is_ascii_digit);
                    while let Some(c) = chars.next_if(|c| c.is_ascii_digit() || (!number && (c.is_ascii_alphabetic() || *c == '_'))) {
                        name.push(c);
                    }
                    if name.is_empty() {
                        out.push_str(if braces { "${" } else { "$" });
                        continue;
                    }
                    // (0 is where it ends: after all others.)
                    let number = name.parse::<u32>().ok().map(|n| if n == 0 { u32::MAX } else { n });
                    if let Some(number) = number.filter(|n| first.is_none_or(|(f, _)| *n < f)) {
                        *first = Some((number, out.len()));
                    }
                    if !braces {
                        continue;
                    }
                    match chars.next() {
                        Some(':') => read(chars, true, out, first),
                        // `${1|one,two|}`: the first of them.
                        Some('|') => {
                            let choices: String = chars.by_ref().take_while(|c| *c != '|').collect();
                            out.push_str(choices.split(',').next().unwrap_or_default());
                            chars.next();
                        }
                        Some('/') => read(chars, true, &mut String::new(), &mut Some((0, 0))),
                        _ => {}
                    }
                }
                c => out.push(c),
            }
        }
    }
    let (mut out, mut first) = (String::new(), None);
    read(&mut snippet.chars().peekable(), false, &mut out, &mut first);
    let at = first.map_or(out.len(), |(_, at)| at);
    (out, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hovers_in_all_forms() {
        for (said, is) in [
            (json!({ "kind": "markdown", "value": " **a**\n" }), "**a**"),
            (json!({ "kind": "plaintext", "value": "a *b*" }), "```\na *b*\n```"),
            (json!({ "language": "c", "value": "int a; // ```" }), "````c\nint a; // ```\n````"),
            (json!(["a", "", { "language": "c", "value": "b" }]), "a\n\n---\n\n```c\nb\n```"),
            (json!(null), ""),
        ] {
            assert_eq!(markdown(&said), is);
        }
    }

    #[test]
    fn snippets_become_text() {
        for (snippet, is, at) in [
            ("f($1)$0", "f()", 2),
            ("f(${1:a}, ${2:b})$0", "f(a, b)", 2),
            ("${2:x}${1:y}", "xy", 1),
            ("a$0b", "ab", 1),
            ("\\$display(\\\\\\})", "$display(\\})", 12),
            ("${1|one,two|};", "one;", 0),
            ("${1:a${2:b}}c", "abc", 0),
            ("$ ${TM_FILE}x", "$ x", 3),
            ("${1/a/b/}x${", "x${", 0),
        ] {
            assert_eq!(plain(snippet), (is.to_owned(), at), "{snippet}");
        }
    }

    #[test]
    fn signatures_and_their_parameters() {
        let help = signatures(&json!({
            "signatures": [
                { "label": "f(é: int, b: int)", "parameters": [{ "label": [2, 8] }, { "label": "b: int", "documentation": "the second" }], "activeParameter": 0 },
                { "label": "f(a, a)", "parameters": [{ "label": "a" }, { "label": "a" }, { "label": [90, 99] }] },
            ],
            "activeSignature": 7,
            "activeParameter": 1,
        }))
        .unwrap();
        let ends = |s: &Signature| s.parameters.iter().map(|p| (p.start, p.end)).collect::<Vec<_>>();
        assert_eq!((help.active, help.list[0].active, help.list[1].active), (0, Some(0), Some(1)));
        assert_eq!((ends(&help.list[0]), ends(&help.list[1])), (vec![(2, 9), (11, 17)], vec![(2, 3), (5, 6), (0, 0)]));
        assert_eq!(help.list[0].parameters[1].docs, "the second");
        assert_eq!(signatures(&json!({ "signatures": [] })), None);
        assert_eq!(signatures(&Value::Null), None);
    }

    fn range(a: (u32, u32), b: (u32, u32)) -> Value {
        json!({ "start": { "line": a.0, "character": a.1 }, "end": { "line": b.0, "character": b.1 } })
    }

    #[test]
    fn symbols_in_both_forms() {
        let text = Rope::from_str("impl A {\n  fn f() {}\n}\nfn g() {}");
        let nested = json!([
            { "name": "g", "kind": 12, "range": range((3, 0), (3, 9)), "selectionRange": range((3, 3), (3, 4)) },
            { "name": "impl A", "kind": 19, "range": range((0, 0), (2, 1)), "selectionRange": range((0, 5), (0, 6)),
              "children": [{ "name": "f", "detail": "fn()", "kind": 6, "range": range((1, 2), (1, 11)), "selectionRange": range((1, 5), (1, 6)) }] },
        ]);
        let all: Vec<_> = symbols(&nested, &text, Encoding::Utf8).into_iter().map(|s| (s.name, s.kind, s.depth, s.at)).collect();
        assert_eq!(all, [("impl A".into(), "Object", 0, Pos::new(0, 5)), ("f".into(), "Method", 1, Pos::new(1, 5)), ("g".into(), "Function", 0, Pos::new(3, 3))]);
        let flat = json!([{ "name": "f", "kind": 12, "location": { "uri": "file:///a", "range": range((1, 2), (1, 11)) } }, { "name": "bad" }]);
        assert_eq!(symbols(&flat, &text, Encoding::Utf8).len(), 1);
    }

    #[test]
    fn items_say_what_they_replace() {
        let text = Rope::from_str("let x = foo.ba(1);");
        let cursor = Pos::new(0, 14);
        let read = |v: Value| item(&v, &text, cursor, Encoding::Utf16).unwrap();
        let word = read(json!({ "label": "bar", "kind": 2, "detail": "fn()" }));
        assert_eq!((&*word.text, word.cursor, word.start, word.kind, &*word.docs), ("bar", 3, None, "Method", "```\nfn()\n```"));
        let edit = read(json!({
            "label": " bar", "labelDetails": { "detail": "(…)", "description": "i32" }, "detail": "fn() -> i32", "sortText": "1", "filterText": "baz",
            "textEdit": { "range": range((0, 12), (0, 17)), "newText": "bar(${1:a})" }, "insertTextFormat": 2,
            "additionalTextEdits": [{ "range": range((0, 0), (0, 0)), "newText": "use bar;\n" }],
            "documentation": "Bars. fn() -> i32",
        }));
        assert_eq!((&*edit.label, &*edit.detail, &*edit.filter, &*edit.sort), ("bar(…)", "i32", "baz", "1"));
        assert_eq!((&*edit.text, edit.cursor, edit.start, edit.after), ("bar(a)", 4, Some(Pos::new(0, 12)), 3));
        assert_eq!((edit.more.len(), &*edit.docs), (1, "Bars. fn() -> i32"));
        assert!(item(&json!({}), &text, cursor, Encoding::Utf16).is_none());
    }

    #[test]
    fn changes_to_several_files() {
        let open = |path: &std::path::Path| (path == std::path::Path::new("/a")).then(|| Rope::from_str("one two"));
        let old = |_: &Path, version| version < 3;
        let mut texts = Texts { open: &open, read: HashMap::new() };
        let edits = json!([{ "range": range((0, 4), (0, 7)), "newText": "2" }]);
        let is = Ok(vec![(PathBuf::from("/a"), vec![(Pos::new(0, 4)..Pos::new(0, 7), "2".to_owned())])]);
        assert_eq!(workspace_edit(&json!({ "changes": { "file:///a": edits } }), Encoding::Utf8, &mut texts, &old), is);
        let document = json!({ "textDocument": { "uri": "file:///a", "version": 3 }, "edits": edits });
        assert_eq!(workspace_edit(&json!({ "documentChanges": [document] }), Encoding::Utf8, &mut texts, &old), is);
        let late = json!({ "textDocument": { "uri": "file:///a", "version": 2 }, "edits": edits });
        assert!(workspace_edit(&json!({ "documentChanges": [late] }), Encoding::Utf8, &mut texts, &old).unwrap_err().contains("meanwhile"));
        let moving = json!({ "documentChanges": [document, { "kind": "rename", "oldUri": "file:///a", "newUri": "file:///b" }] });
        assert!(workspace_edit(&moving, Encoding::Utf8, &mut texts, &old).unwrap_err().contains("rename"));
        assert!(workspace_edit(&json!({ "changes": { "file:///no/such/file": edits } }), Encoding::Utf8, &mut texts, &old).unwrap_err().contains("can't be read"));
        assert_eq!(workspace_edit(&Value::Null, Encoding::Utf8, &mut texts, &old), Ok(vec![]));
    }
    #[test]
    fn actions_and_commands() {
        let all = json!([
            { "title": "Import x", "kind": "quickfix", "isPreferred": true, "edit": {} },
            { "title": "Run\nit", "command": "run", "arguments": [1] },
            { "title": "Inline", "disabled": { "reason": "it is used twice" } },
            { "title": "Both", "kind": "refactor", "edit": {}, "command": { "title": "", "command": "after" } },
            {},
        ]);
        let all = actions(&all, 1, 2);
        let said: Vec<_> = all.iter().map(|a| (&*a.title, &*a.kind, a.preferred, command(&a.raw).map(|c| c["command"].as_str().unwrap()))).collect();
        assert_eq!(said, [("Import x", "quickfix", true, None), ("Run", "", false, Some("run")), ("Both", "refactor", false, Some("after"))]);
    }

    #[test]
    fn hints_in_the_order_of_the_text() {
        let text = Rope::from_str("let 😀 = f(1);");
        let all = json!([
            { "position": { "line": 0, "character": 11 }, "label": [{ "value": "of" }, { "value": ":" }], "paddingRight": true, "kind": 2 },
            { "position": { "line": 0, "character": 6 }, "label": ": i32\n", "paddingLeft": true },
            { "position": { "line": 0, "character": 6 }, "label": "" },
        ]);
        let hint = |byte, text: &str, of_next| Hint { at: Pos::new(0, byte), text: text.into(), of_next };
        assert_eq!(hints(&all, &text, Encoding::Utf16), [hint(8, " : i32", false), hint(13, "of: ", true)]);
    }
}
