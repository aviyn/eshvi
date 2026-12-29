//! The user's own snippets, in VS Code's files. In their folder are
//!
//! - `rust.json` for a language, and `all.json` for all of them;
//! - `rust/`, whose files are for that language;
//! - whole extensions of VS Code's with snippets, whose `package.json` says which are for what.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ed_lsp::{language_id, Item};
use serde_json::Value;

use crate::completion::is_word;
use crate::disk;
use crate::scripts::Language;

/// The files are looked at again after this long.
const AGAIN: Duration = Duration::from_secs(2);
/// The names of files that are for every language.
const ALL: [&str; 2] = ["all", "global"];

/// What is there for one language.
struct Known {
    looked: Instant,
    /// The files and folders that it is from, as they were.
    from: Vec<(PathBuf, Option<SystemTime>)>,
    all: Vec<Item>,
}

pub struct Snippets {
    pub folder: PathBuf,
    known: RefCell<HashMap<String, Known>>,
}

fn time_of(path: &Path) -> Option<SystemTime> {
    path.metadata().ok()?.modified().ok()
}

/// One text, or several lines of it.
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(lines) => Some(lines.iter().map(|l| l.as_str().unwrap_or_default()).collect::<Vec<_>>().join("\n")),
        _ => None,
    }
}

/// One name, or several.
fn names(value: &Value) -> Vec<&str> {
    match value {
        Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
        one => one.as_str().into_iter().collect(),
    }
}

/// VS Code's JSON, which can have comments, and commas after the last of something, as JSON.
fn strict(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Where there is a comma that nothing but blanks came after.
    let mut comma: Option<usize> = None;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                comma = None;
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => while chars.next_if(|c| *c != '\n').is_some() {},
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            c => {
                if let Some(at) = comma.filter(|_| matches!(c, '}' | ']')) {
                    out.replace_range(at..at + 1, " ");
                }
                if c == ',' {
                    comma = Some(out.len());
                } else if !c.is_whitespace() {
                    comma = None;
                }
                out.push(c);
            }
        }
    }
    out
}

fn json(path: &Path) -> Result<Option<Value>, String> {
    let Some((text, _)) = disk::read(path)? else { return Ok(None) };
    if text.trim().is_empty() {
        return Ok(None);
    }
    serde_json::from_str(&strict(text.trim_start_matches('\u{feff}'))).map(Some).map_err(|e| e.to_string())
}

/// The snippets of a file, one for each word that brings it up.
fn items(all: &Value, language: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for (name, one) in all.as_object().into_iter().flatten() {
        let Some(body) = text(&one["body"]) else { continue };
        let about = text(&one["description"]).filter(|d| !d.is_empty()).unwrap_or_else(|| name.clone());
        for word in names(&one["prefix"]).into_iter().filter(|w| !w.is_empty()) {
            let mut item = Item::word(word.to_owned());
            item.kind = "Snippet";
            item.detail = about.split('\n').next().unwrap_or_default().to_owned();
            item.sort = word.to_owned();
            item.docs = format!("{about}\n\n````{language}\n{body}\n````");
            (item.text, item.snippet) = (body.clone(), true);
            items.push(item);
        }
    }
    items
}

impl Snippets {
    pub fn new(folder: PathBuf) -> Snippets {
        Snippets { folder, known: RefCell::default() }
    }

    /// The user's file for a language.
    pub fn file(&self, language: Option<&str>) -> PathBuf {
        self.folder.join(format!("{}.json", language.unwrap_or(ALL[0])))
    }

    /// Those for a language, and what is wrong with files that weren't read before.
    pub fn of(&self, language: Option<&str>) -> (Vec<Item>, Vec<String>) {
        let key = language.unwrap_or_default();
        let mut known = self.known.borrow_mut();
        if let Some(known) = known.get_mut(key) {
            if known.looked.elapsed() < AGAIN || known.from.iter().all(|(path, time)| time_of(path) == *time) {
                known.looked = Instant::now();
                return (known.all.clone(), Vec::new());
            }
        }
        let (from, all, wrong) = self.read(key);
        known.insert(key.to_owned(), Known { looked: Instant::now(), from, all: all.clone() });
        (all, wrong)
    }

    fn read(&self, language: &str) -> (Vec<(PathBuf, Option<SystemTime>)>, Vec<Item>, Vec<String>) {
        let is_for = |name: &str| ALL.contains(&name) || (!language.is_empty() && (name == language || name == language_id(language)));
        let (mut from, mut files, mut wrong) = (vec![self.folder.clone()], Vec::new(), Vec::new());
        let within = |folder: &Path| {
            let mut all: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
            all.sort();
            all
        };
        let is_json = |path: &Path| path.extension().is_some_and(|e| e == "json");
        for path in within(&self.folder) {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if !path.is_dir() {
                files.extend(Some(path).filter(|p| is_json(p) && is_for(&name)));
                continue;
            }
            let package = path.join("package.json");
            if !package.is_file() {
                if is_for(&name) {
                    files.extend(within(&path).into_iter().filter(|p| is_json(p)));
                    from.push(path);
                }
                continue;
            }
            from.push(package.clone());
            match json(&package) {
                Ok(all) => {
                    let all = all.unwrap_or_default();
                    let parts = all["contributes"]["snippets"].as_array().into_iter().flatten();
                    let own = parts.filter(|p| names(&p["language"]).into_iter().any(is_for)).filter_map(|p| p["path"].as_str());
                    files.extend(own.map(|own| path.join(own.trim_start_matches("./"))));
                }
                Err(why) => wrong.push(format!("The snippets in {} can't be read: {why}", package.display())),
            }
        }
        let mut all = Vec::new();
        for path in files {
            match json(&path) {
                Ok(read) => all.extend(items(&read.unwrap_or_default(), language)),
                Err(why) => wrong.push(format!("The snippets in {} can't be read: {why}", path.display())),
            }
            from.push(path);
        }
        let from = from.into_iter().map(|path| (time_of(&path), path)).map(|(time, path)| (path, time)).collect();
        (from, all, wrong)
    }
}

/// How much of `word`, which can begin with something else than letters (`#if`), is before the
/// typed word that starts at `start`: so many bytes.
pub fn typed_before(line: &str, start: usize, word: &str) -> usize {
    let before = &line[..start];
    let parts = word.char_indices().filter(|(at, c)| *at > 0 && is_word(*c)).map(|(at, _)| at).chain([word.len()]);
    parts.filter(|at| !word[..*at].ends_with(is_word) && before.ends_with(&word[..*at])).last().unwrap_or(0)
}

/// What a snippet's variable is, unless it is about the text. `None`: there is none of that name.
pub fn variable(name: &str, file: Option<&str>, folder: &Path, language: Option<&Language>) -> Option<String> {
    let comment = language.and_then(|(_, comment)| comment.clone()).unwrap_or_default();
    let random = |n: u64| std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), n);
    let time = match name {
        "CURRENT_YEAR" => "%Y",
        "CURRENT_YEAR_SHORT" => "%y",
        "CURRENT_MONTH" => "%m",
        "CURRENT_MONTH_NAME" => "%B",
        "CURRENT_MONTH_NAME_SHORT" => "%b",
        "CURRENT_DATE" => "%d",
        "CURRENT_DAY_NAME" => "%A",
        "CURRENT_DAY_NAME_SHORT" => "%a",
        "CURRENT_HOUR" => "%H",
        "CURRENT_MINUTE" => "%M",
        "CURRENT_SECOND" => "%S",
        "CURRENT_SECONDS_UNIX" => "%s",
        "CURRENT_TIMEZONE_OFFSET" => "%:z",
        _ => "",
    };
    if !time.is_empty() {
        return Some(chrono::Local::now().format(time).to_string());
    }
    // (Most languages with `//` have the other one of C too.)
    let like_c = comment.trim() == "//";
    Some(match name {
        "WORKSPACE_FOLDER" => folder.to_string_lossy().into_owned(),
        "WORKSPACE_NAME" => folder.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        "RELATIVE_FILEPATH" => {
            let file = Path::new(file.unwrap_or_default());
            file.strip_prefix(folder).unwrap_or(file).to_string_lossy().into_owned()
        }
        "LINE_COMMENT" => comment.trim().to_owned(),
        "BLOCK_COMMENT_START" => if like_c { "/*".into() } else { comment.trim().to_owned() },
        "BLOCK_COMMENT_END" => if like_c { "*/".into() } else { String::new() },
        "RANDOM" => format!("{:06}", random(0) % 1_000_000),
        "RANDOM_HEX" => format!("{:06x}", random(0) % (1 << 24)),
        "UUID" => {
            // (Version 4: all but six bits are random.)
            let bits = (u128::from(random(0)) << 64 | u128::from(random(1))) & !(0xf << 76 | 0b11 << 62) | 4 << 76 | 0b10 << 62;
            let hex = format!("{bits:032x}");
            [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
        }
        _ => return None,
    })
}

/// What a new file for snippets has in it.
pub const EXAMPLE: &str = r#"{
  // Each has a name, the word that brings it up, and its text. Tab goes from $1 to $2 and so on,
  // and $0 is where it ends. VS Code's files for snippets are the same.
  "Name of a snippet": {
    "prefix": "example",
    "body": [
      "for ${1:it} in ${2:all} {",
      "\t$0",
      "}"
    ],
    "description": "What it is for"
  }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vs_codes_json() {
        let read = |text: &str| serde_json::from_str::<Value>(&strict(text)).unwrap();
        assert_eq!(read("// a\n{ \"a\": [1, 2, /* , */ ], \"b//\\\"\": \"/* , ] */\", // c\n }"), serde_json::json!({ "a": [1, 2], "b//\"": "/* , ] */" }));
        assert_eq!(items(&read(EXAMPLE), "x").len(), 1);
    }

    #[test]
    fn words_that_begin_with_something_else() {
        let before = |line: &str, word: &str| typed_before(line, line.trim_end_matches(is_word).len(), word);
        assert_eq!(before("  #i", "#if"), 1);
        assert_eq!(before("  i", "#if"), 0);
        assert_eq!(before("x else-i", "else-if"), 5);
        assert_eq!(before("for", "for"), 0);
        assert_eq!(before("a !", "!"), 1);
        assert_eq!(before("a b", "ab"), 0);
    }

    #[test]
    fn dates_and_the_like() {
        let language = ("rust".to_owned(), Some("//".to_owned()));
        let of = |name: &str| variable(name, Some("/a/b/c.rs"), Path::new("/a"), Some(&language));
        assert_eq!((of("CURRENT_YEAR").unwrap().len(), of("RANDOM").unwrap().len(), of("RANDOM_HEX").unwrap().len()), (4, 6, 6));
        let id = of("UUID").unwrap();
        assert_eq!((id.len(), &id[14..15], "89ab".contains(&id[19..20])), (36, "4", true), "{id}");
        assert_eq!((of("WORKSPACE_NAME").as_deref(), of("RELATIVE_FILEPATH").as_deref(), of("BLOCK_COMMENT_END").as_deref()), (Some("a"), Some("b/c.rs"), Some("*/")));
        assert_eq!(of("OTHER"), None);
    }
}
