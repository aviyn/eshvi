//! A language server for tests, which knows words. A test program is one when it is started
//! with `ESHVI_FAKE_LSP` set: it has a test called `fake_server` that calls `serve_if_asked`,
//! and `command` starts that.
//!
//! It says that each `wrong` in a text is an error and each `odd` a warning. A `K` on a word gets
//! that word back, but on some it does something else (`hover`). A name is defined where `def`
//! is before it.
//!
//! It can put any `wrong` right (a quick fix), and in what is selected swap the first two words
//! (which it says how only when asked), add a line to all `.fake` files by a command, or
//! fail. After each `let name` it has the hint `: fake`, and before what is in brackets `it:`.
//! Words that are the name of a kind of word are of that kind (`KINDS`), a `fixed` is a variable
//! that can't be changed, and a `later` is a class once there was a `K` on a `refresh`.
//!
//! In the environment: `FAKE_NAME` is before what it says; `FAKE_CANNOT` lists what it can't do;
//! `FAKE_PART` makes it say of all words only what those in a part of the text are; `FAKE_FULL`
//! makes it want whole texts, `FAKE_UTF16` count in UTF-16; `FAKE_SLOW` is how many
//! milliseconds each answer takes; `FAKE_DEAF` never answers.

use std::collections::BTreeMap;
use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::time::Duration;

use ropey::Rope;
use serde_json::{json, Value};

use crate::position::Encoding;
use crate::{uri, wire};

const KINDS: [&str; 7] = ["class", "variable", "parameter", "method", "comment", "keyword", "strange"];

/// What starts the server, for `cmd`.
pub fn command() -> Vec<String> {
    let own = std::env::current_exe().expect("a test program");
    vec![own.to_string_lossy().into_owned(), "fake_server".into(), "--nocapture".into(), "--test-threads=1".into()]
}

/// The environment of a server, with what else is to be in it.
pub fn env(more: &[(&str, &str)]) -> Vec<(String, String)> {
    std::iter::once(&("ESHVI_FAKE_LSP", "1")).chain(more).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn set(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

pub fn serve_if_asked() {
    if set("ESHVI_FAKE_LSP").is_none() {
        return;
    }
    let mut server = Server {
        name: set("FAKE_NAME").unwrap_or_default(),
        encoding: if set("FAKE_UTF16").is_some() { Encoding::Utf16 } else { Encoding::Utf8 },
        texts: BTreeMap::new(),
        settings: Value::Null,
        late: None,
        heard: Vec::new(),
    };
    let mut from = BufReader::new(std::io::stdin());
    while let Ok(Some(message)) = wire::read(&mut from) {
        server.hear(&message);
    }
    std::process::exit(0);
}

struct Server {
    name: String,
    encoding: Encoding,
    texts: BTreeMap<String, String>,
    settings: Value,
    /// Diagnostics that are only sent after the next change.
    late: Option<Value>,
    /// The notifications, by name.
    heard: Vec<String>,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Where `word` is in `text`: line and bytes.
fn all_of(text: &str, word: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (n, line) in text.split('\n').enumerate() {
        for (at, _) in line.match_indices(word) {
            let alone = !line[..at].ends_with(is_word) && !line[at + word.len()..].starts_with(is_word);
            if alone {
                out.push((n, at));
            }
        }
    }
    out
}

fn send(message: Value) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&wire::write(&message)).and_then(|()| out.flush());
}

fn notify(method: &str, params: Value) {
    send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
}

impl Server {
    fn units(&self, text: &str) -> usize {
        if self.encoding == Encoding::Utf8 { text.len() } else { text.encode_utf16().count() }
    }

    fn range(&self, text: &str, (line, at): (usize, usize), length: usize) -> Value {
        let line_text = text.split('\n').nth(line).unwrap_or_default();
        let place = |to: usize| json!({ "line": line, "character": self.units(&line_text[..to]) });
        json!({ "start": place(at), "end": place(at + length) })
    }

    /// The byte that a position is at.
    fn at(&self, text: &str, place: &Value) -> usize {
        let line = place["line"].as_u64().unwrap() as usize;
        let character = place["character"].as_u64().unwrap() as usize;
        let start = text.split('\n').take(line).map(|l| l.len() + 1).sum::<usize>();
        let line = text.split('\n').nth(line).unwrap_or_default();
        let found = line.char_indices().map(|(i, _)| i).chain([line.len()]).find(|i| self.units(&line[..*i]) >= character);
        start + found.unwrap_or(line.len())
    }

    fn word(&self, params: &Value) -> String {
        let text = &self.texts[params["textDocument"]["uri"].as_str().unwrap()];
        let at = self.at(text, &params["position"]);
        let start = text[..at].trim_end_matches(is_word).len();
        let end = text[at..].find(|c| !is_word(c)).map_or(text.len(), |e| at + e);
        text[start..end].to_owned()
    }

    fn hear(&mut self, message: &Value) {
        let (method, params) = (message["method"].as_str().unwrap_or_default(), &message["params"]);
        if message["id"].is_null() {
            self.heard.push(method.to_owned());
            return self.notified(method, params);
        }
        if method.is_empty() || (set("FAKE_DEAF").is_some() && method != "initialize") {
            // (An answer to a question of its own: the settings, or whether a change was made.)
            if message["id"] == "settings" {
                self.settings = message["result"][0].clone();
            }
            if message["id"] == "stamp" {
                self.heard.push(message["result"].to_string());
            }
            return;
        }
        if let Some(wait) = set("FAKE_SLOW").and_then(|w| w.parse().ok()).filter(|_| method != "initialize") {
            std::thread::sleep(Duration::from_millis(wait));
        }
        let mut reply = json!({ "jsonrpc": "2.0", "id": message["id"] });
        match self.answer(method, params) {
            Ok(result) => reply["result"] = result,
            Err((code, why)) => reply["error"] = json!({ "code": code, "message": why }),
        }
        send(reply);
    }

    fn notified(&mut self, method: &str, params: &Value) {
        let document = &params["textDocument"];
        let uri = document["uri"].as_str().unwrap_or_default().to_owned();
        match method {
            "exit" => std::process::exit(0),
            "initialized" => {
                send(json!({ "jsonrpc": "2.0", "id": "settings", "method": "workspace/configuration", "params": { "items": [{ "section": "fake.greeting" }] } }));
            }
            "textDocument/didOpen" => {
                let text = document["text"].as_str().unwrap().to_owned();
                self.texts.insert(uri.clone(), text);
                self.look_at(&uri, &document["version"]);
            }
            "textDocument/didClose" => drop(self.texts.remove(&uri)),
            "textDocument/didChange" => {
                let mut text = self.texts.remove(&uri).expect("a file that was opened");
                for change in params["contentChanges"].as_array().unwrap() {
                    let new = change["text"].as_str().unwrap();
                    if change["range"].is_object() {
                        let (from, to) = (self.at(&text, &change["range"]["start"]), self.at(&text, &change["range"]["end"]));
                        text.replace_range(from..to, new);
                    } else {
                        text = new.to_owned();
                    }
                }
                self.texts.insert(uri.clone(), text);
                if let Some(late) = self.late.take() {
                    notify("textDocument/publishDiagnostics", late);
                } else {
                    self.look_at(&uri, &document["version"]);
                }
            }
            _ => {}
        }
    }

    /// Say what is wrong with a file. With `late` in it that is only said after its next change.
    fn look_at(&mut self, uri: &str, version: &Value) {
        let text = &self.texts[uri];
        let mut all = Vec::new();
        for (word, severity) in [("wrong", 1), ("odd", 2)] {
            for at in all_of(text, word) {
                all.push(json!({ "range": self.range(text, at, word.len()), "severity": severity, "message": format!("{}{word} is {word}", self.name), "source": "fake", "code": word }));
            }
        }
        let said = json!({ "uri": uri, "version": version, "diagnostics": all });
        if text.contains("late") {
            self.late = Some(said);
        } else {
            notify("textDocument/publishDiagnostics", said);
        }
    }

    fn answer(&mut self, method: &str, params: &Value) -> Result<Value, (i32, String)> {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default().to_owned();
        Ok(match method {
            "initialize" => {
                if let Some(why) = set("FAKE_REFUSES") {
                    return Err((-32603, why));
                }
                let mut can = json!({
                    "positionEncoding": if self.encoding == Encoding::Utf8 { "utf-8" } else { "utf-16" },
                    "textDocumentSync": { "openClose": true, "change": if set("FAKE_FULL").is_some() { 1 } else { 2 }, "save": true },
                    "hoverProvider": true, "definitionProvider": true, "referencesProvider": true, "implementationProvider": {}, "typeDefinitionProvider": true, "declarationProvider": true,
                    "documentSymbolProvider": true, "workspaceSymbolProvider": true, "renameProvider": true, "documentFormattingProvider": true,
                    "completionProvider": { "triggerCharacters": ["."], "resolveProvider": true },
                    "codeActionProvider": { "resolveProvider": true }, "inlayHintProvider": true,
                    "signatureHelpProvider": { "triggerCharacters": ["(", ","] },
                    "semanticTokensProvider": { "legend": { "tokenTypes": KINDS, "tokenModifiers": ["readonly"] }, "range": true, "full": set("FAKE_PART").is_none() },
                });
                for cannot in set("FAKE_CANNOT").unwrap_or_default().split(',') {
                    can[cannot] = false.into();
                }
                can["executeCommandProvider"] = json!({ "commands": ["echo", "show", "fail", "stamp"] });
                json!({ "capabilities": can, "serverInfo": { "name": "fake one" } })
            }
            "shutdown" => Value::Null,
            // `echo` says what it was given, `show` wants the second line of that file to be shown.
            "workspace/executeCommand" => match params["command"].as_str().unwrap() {
                "echo" => params["arguments"].clone(),
                "show" => {
                    let place = json!({ "line": 1, "character": 2 });
                    send(json!({ "jsonrpc": "2.0", "id": "show", "method": "window/showDocument", "params": { "uri": params["arguments"][0], "selection": { "start": place, "end": place } } }));
                    notify("fake/shown", json!({ "what": params["arguments"][0] }));
                    Value::Null
                }
                // A line before the first of each file. What it hears of that it says too.
                "stamp" => {
                    let start = json!({ "line": 0, "character": 0 });
                    let edits: serde_json::Map<_, _> = self.files().into_keys().map(|uri| (uri, json!([{ "range": { "start": start, "end": start }, "newText": "stamp\n" }]))).collect();
                    send(json!({ "jsonrpc": "2.0", "id": "stamp", "method": "workspace/applyEdit", "params": { "edit": { "changes": edits } } }));
                    Value::Null
                }
                command => return Err((-32602, format!("no command {command}"))),
            },
            "textDocument/hover" => self.hover(&uri, params),
            "textDocument/definition" => self.places(&format!("def {}", self.word(params)), 4),
            "textDocument/typeDefinition" => self.places(&format!("type {}", self.word(params)), 5),
            "textDocument/declaration" => self.places(&format!("decl {}", self.word(params)), 5),
            "textDocument/implementation" => self.places(&format!("impl {}", self.word(params)), 5),
            "textDocument/references" => self.places(&self.word(params), 0),
            "textDocument/completion" => self.complete(&uri, params),
            "completionItem/resolve" => {
                let mut item = params.clone();
                item["documentation"] = json!({ "kind": "markdown", "value": format!("About **{}**", item["label"].as_str().unwrap()) });
                if item["label"] == "imported" {
                    item["additionalTextEdits"] = json!([{ "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 0 } }, "newText": "import imported\n" }]);
                }
                item
            }
            "textDocument/signatureHelp" => {
                let text = &self.texts[&uri];
                let before = &text[..self.at(text, &params["position"])];
                match before.rfind('(').filter(|open| !before[*open..].contains(')')) {
                    None => Value::Null,
                    Some(open) => {
                        let name = &before[before[..open].trim_end_matches(is_word).len()..open];
                        let label = format!("{name}(one, two)");
                        let parameters = [json!({ "label": "one" }), json!({ "label": "two", "documentation": "The *second* one" })];
                        json!({ "signatures": [{ "label": label, "parameters": parameters }], "activeSignature": 0, "activeParameter": before[open..].matches(',').count() })
                    }
                }
            }
            "textDocument/documentSymbol" => {
                let text = &self.texts[&uri];
                let lines = text.split('\n').count();
                let defs: Vec<_> = all_of(text, "def").into_iter().collect();
                let one = |(i, at): (usize, &(usize, usize))| {
                    let line = text.split('\n').nth(at.0).unwrap();
                    let name: String = line[at.1 + 4..].chars().take_while(|c| is_word(*c)).collect();
                    // (It goes on until the next one starts.)
                    let end = defs.get(i + 1).map_or(lines - 1, |next| next.0);
                    let range = json!({ "start": { "line": at.0, "character": 0 }, "end": { "line": end, "character": 0 } });
                    json!({ "name": name, "kind": 12, "range": range, "selectionRange": self.range(text, (at.0, at.1 + 4), name.len()) })
                };
                defs.iter().enumerate().map(one).collect()
            }
            "workspace/symbol" => {
                let query = params["query"].as_str().unwrap();
                let mut out = Vec::new();
                for (uri, text) in &self.texts {
                    for at in all_of(text, "def") {
                        let line = text.split('\n').nth(at.0).unwrap();
                        let name: String = line[at.1 + 4..].chars().take_while(|c| is_word(*c)).collect();
                        if name.contains(query) {
                            out.push(json!({ "name": name, "kind": 12, "containerName": "fake", "location": { "uri": uri, "range": self.range(text, (at.0, at.1 + 4), name.len()) } }));
                        }
                    }
                }
                out.into()
            }
            "textDocument/rename" => {
                let (word, new) = (self.word(params), params["newName"].as_str().unwrap());
                if new == "bad" {
                    return Err((-32602, "bad is no name".into()));
                }
                let mut changes = json!({});
                for (uri, text) in self.files() {
                    let mut edits: Vec<Value> = all_of(&text, &word).into_iter().map(|at| json!({ "range": self.range(&text, at, word.len()), "newText": new })).collect();
                    // (Which nobody can make sense of.)
                    if new == "twice" && text.contains("odd") {
                        edits.extend_from_within(..);
                    }
                    if !edits.is_empty() {
                        changes[uri] = edits.into();
                    }
                }
                json!({ "changes": changes })
            }
            "textDocument/codeAction" => {
                let text = &self.texts[&uri];
                let mut all = Vec::new();
                for d in params["context"]["diagnostics"].as_array().unwrap().iter().filter(|d| d["code"] == "wrong") {
                    all.push(json!({ "title": "Put it right", "kind": "quickfix", "isPreferred": true, "diagnostics": [d], "edit": { "changes": { uri.clone(): [{ "range": d["range"], "newText": "right" }] } } }));
                }
                let (from, to) = (self.at(text, &params["range"]["start"]), self.at(text, &params["range"]["end"]));
                if text[from..to].contains(' ') {
                    all.insert(0, json!({ "title": "Swap", "kind": "refactor.rewrite", "data": { "uri": uri, "range": params["range"], "words": text[from..to] } }));
                }
                if !text.contains("still") {
                    all.push(json!({ "title": "Stamp all files", "command": "stamp" }));
                    all.push(json!({ "title": "Fail", "kind": "source", "command": { "title": "Fail", "command": "fail" } }));
                }
                all.into()
            }
            "codeAction/resolve" => {
                let mut action = params.clone();
                let (one, two) = action["data"]["words"].as_str().and_then(|w| w.split_once(' ')).ok_or((-32602, "nothing to swap".to_owned()))?;
                let edit = json!({ "range": action["data"]["range"], "newText": format!("{two} {one}") });
                action["edit"] = json!({ "documentChanges": [{ "textDocument": { "uri": action["data"]["uri"], "version": null }, "edits": [edit] }] });
                action
            }
            "textDocument/inlayHint" => {
                let text = &self.texts[&uri];
                let lines = params["range"]["start"]["line"].as_u64().unwrap() as usize..=params["range"]["end"]["line"].as_u64().unwrap() as usize;
                let mut all = Vec::new();
                for (line, at) in all_of(text, "let").into_iter().filter(|(line, _)| lines.contains(line)) {
                    let rest = &text.split('\n').nth(line).unwrap()[at + 4..];
                    let end = at + 4 + rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                    all.push(json!({ "position": self.range(text, (line, end), 0)["start"], "label": format!("{}: fake", self.name), "kind": 1 }));
                    if let Some(open) = rest.find('(') {
                        all.push(json!({ "position": self.range(text, (line, at + 4 + open + 1), 0)["start"], "label": [{ "value": "it" }, { "value": ":" }], "kind": 2, "paddingRight": true }));
                    }
                }
                all.into()
            }
            "textDocument/semanticTokens/full" | "textDocument/semanticTokens/range" => {
                let text = &self.texts[&uri];
                let line = |end: &str| params["range"][end]["line"].as_u64().map(|n| n as usize);
                let lines = line("start").unwrap_or(0)..=line("end").unwrap_or(usize::MAX);
                let mut all: Vec<((usize, usize), usize, usize, u32)> = Vec::new();
                let refreshed = self.heard.iter().any(|h| h == "refreshed");
                for (word, kind, changes) in KINDS.iter().enumerate().map(|(i, k)| (*k, i, 0)).chain([("fixed", 1, 1), ("later", 0, 0)]) {
                    if word != "later" || refreshed {
                        all.extend(all_of(text, word).into_iter().map(|at| (at, word.len(), kind, changes)));
                    }
                }
                all.retain(|((line, _), ..)| lines.contains(line));
                all.sort();
                let mut before = (0, 0);
                let mut data = Vec::new();
                for ((line, at), length, kind, changes) in all {
                    let column = self.range(text, (line, at), 0)["start"]["character"].as_u64().unwrap();
                    data.extend([(line - before.0) as u64, if line == before.0 { column - before.1 } else { column }, length as u64, kind as u64, u64::from(changes)]);
                    before = (line, column);
                }
                json!({ "data": data })
            }
            "textDocument/formatting" => {
                let text = &self.texts[&uri];
                let indent = if params["options"]["insertSpaces"] == true { " ".repeat(params["options"]["tabSize"].as_u64().unwrap() as usize) } else { "\t".into() };
                // (All of it is replaced, as many servers do.)
                let new: Vec<String> = text.split('\n').map(|l| if l.starts_with([' ', '\t']) { format!("{indent}{}", l.trim()) } else { l.trim().to_owned() }).collect();
                let end = json!({ "line": text.split('\n').count() - 1, "character": 0 });
                json!([{ "range": { "start": { "line": 0, "character": 0 }, "end": end }, "newText": new.join("\n") }])
            }
            _ => return Err((-32601, format!("no {method}"))),
        })
    }

    fn hover(&mut self, uri: &str, params: &Value) -> Value {
        let word = self.word(params);
        let say = |text: String| json!({ "contents": { "kind": "markdown", "value": text } });
        match word.as_str() {
            "crash" => std::process::exit(3),
            "nothing" => Value::Null,
            // What it has of the file.
            "text" => say(format!("{:?}", self.texts[uri])),
            "settings" => say(self.settings.to_string()),
            "heard" => say(self.heard.join(" ")),
            "slow" => {
                std::thread::sleep(Duration::from_millis(300));
                say("slow".into())
            }
            "work" => {
                notify("$/progress", json!({ "token": "work", "value": { "kind": "begin", "title": "Working", "percentage": 40 } }));
                say("working".into())
            }
            "done" => {
                notify("$/progress", json!({ "token": "work", "value": { "kind": "end" } }));
                say("done".into())
            }
            "refresh" => {
                self.heard.push("refreshed".into());
                send(json!({ "jsonrpc": "2.0", "id": "refresh", "method": "workspace/semanticTokens/refresh" }));
                Value::Null
            }
            "tell" => {
                notify("window/showMessage", json!({ "type": 1, "message": "told you" }));
                Value::Null
            }
            word => say(format!("{}**{word}**", self.name)),
        }
    }

    /// The open files, and the `.fake` files beside them.
    fn files(&self) -> BTreeMap<String, String> {
        let mut all = self.texts.clone();
        let folders: Vec<PathBuf> = self.texts.keys().filter_map(|u| Some(uri::path(u)?.parent()?.to_owned())).collect();
        for entry in folders.iter().flat_map(|f| std::fs::read_dir(f).into_iter().flatten().flatten()) {
            if entry.path().extension().is_some_and(|e| e == "fake") {
                all.entry(uri::of(&entry.path())).or_insert_with(|| std::fs::read_to_string(entry.path()).unwrap());
            }
        }
        all
    }

    /// Where `what` is, without its first bytes.
    fn places(&self, what: &str, without: usize) -> Value {
        let mut out = Vec::new();
        for (uri, text) in self.files() {
            for (line, at) in all_of(&text, what) {
                out.push(json!({ "uri": uri, "range": self.range(&text, (line, at + without), what.len() - without) }));
            }
        }
        out.into()
    }

    fn complete(&self, uri: &str, params: &Value) -> Value {
        let text = &self.texts[uri];
        let at = self.at(text, &params["position"]);
        let start = text[..at].trim_end_matches(is_word).len();
        let words: &[(&str, u32)] = if text[..start].ends_with('.') { &[("len", 2), ("lend", 2)] } else { &[("format", 3), ("formula", 6), ("imported", 7), ("Fold", 7)] };
        let rope = Rope::from_str(text);
        let place = |byte| crate::position::to_server(&rope, crate::position::pos(&rope, byte), self.encoding);
        let item = |(i, (word, kind)): (usize, &(&str, u32))| {
            json!({
                "label": word, "kind": kind, "detail": format!("{}{word}()", self.name), "sortText": format!("{i}"),
                "textEdit": { "range": { "start": place(start), "end": place(at) }, "newText": word },
            })
        };
        let mut items: Vec<Value> = words.iter().enumerate().map(item).collect();
        if !text[..start].ends_with('.') {
            items.push(json!({ "label": "call", "kind": 3, "insertText": "call(${1:first}, ${2|one,two|})$0", "insertTextFormat": 2 }));
        }
        json!({ "isIncomplete": false, "items": items })
    }
}
