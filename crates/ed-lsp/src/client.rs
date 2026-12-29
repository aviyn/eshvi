//! One server for one project: what it can do, what it was asked, and how it is.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ed_proto::FileId;
use ropey::Rope;
use serde_json::{json, Value};

use crate::position::Encoding;
use crate::process::Process;
use crate::servers::What;
use crate::{uri, Config};

pub enum State {
    /// It was told who asks, and hasn't answered yet.
    Starting,
    Running,
    /// It ended, and is started again then.
    Waiting(Instant),
    /// It isn't started any more, and why.
    Off(String),
}

/// A question that it hasn't answered.
pub struct Pending {
    pub what: What,
    /// Which question of the engine's that is part of.
    pub ask: u64,
    pub file: Option<FileId>,
    /// What the file was when it was asked.
    pub version: u64,
    pub text: Rope,
}

/// What it works on, by its own name for that: a title, and more about it.
pub struct Task {
    pub title: String,
    pub message: String,
    pub percent: Option<u32>,
}

pub struct Client {
    pub id: u64,
    pub config: Arc<Config>,
    pub root: PathBuf,
    pub process: Option<Process>,
    /// How many times it was started: what an earlier process says is of no interest.
    pub run: u64,
    pub state: State,
    /// How often it ended by itself, one soon after the other.
    pub crashes: u32,
    /// Since when it runs.
    pub since: Option<Instant>,
    pub can: Value,
    /// What it calls itself, or else its name in the settings.
    pub name: String,
    pub encoding: Encoding,
    last_id: i64,
    pub pending: HashMap<i64, Pending>,
    pub tasks: BTreeMap<String, Task>,
    /// What it says of files, as it said it.
    pub said: HashMap<PathBuf, Vec<Value>>,
}

impl Client {
    pub fn new(id: u64, config: Arc<Config>, root: PathBuf) -> Client {
        Client {
            id,
            name: config.name.clone(),
            config,
            root,
            process: None,
            run: 0,
            state: State::Starting,
            crashes: 0,
            since: None,
            can: Value::Null,
            encoding: Encoding::default(),
            last_id: 0,
            pending: HashMap::new(),
            tasks: BTreeMap::new(),
            said: HashMap::new(),
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, State::Running)
    }

    pub fn send(&self, message: Value) {
        if let Some(process) = &self.process {
            process.send(&message);
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn request(&mut self, method: &str, params: Value, pending: Pending) {
        self.last_id += 1;
        self.pending.insert(self.last_id, pending);
        self.send(json!({ "jsonrpc": "2.0", "id": self.last_id, "method": method, "params": params }));
    }

    /// Whether it has `name`, such as `hoverProvider`.
    pub fn has(&self, name: &str) -> bool {
        self.is_running() && !matches!(self.can[name], Value::Null | Value::Bool(false))
    }

    pub fn greet(&mut self) {
        let root = uri::of(&self.root);
        let folder = json!({ "uri": root, "name": name(&self.root) });
        let mut params = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "Eshvi", "version": env!("CARGO_PKG_VERSION") },
            "rootPath": self.root,
            "rootUri": root,
            "workspaceFolders": [folder],
            "capabilities": able(),
        });
        if let Some(options) = &self.config.init_options {
            params["initializationOptions"] = options.clone();
        }
        let pending = Pending { what: What::Start, ask: 0, file: None, version: 0, text: Rope::new() };
        self.request("initialize", params, pending);
    }

    /// The part of its settings called `section` (`a.b`), or all of them.
    pub fn setting(&self, section: Option<&str>) -> Value {
        let Some(all) = &self.config.settings else { return Value::Null };
        let Some(section) = section.filter(|s| !s.is_empty()) else { return all.clone() };
        // (`["a.b"] = …` is one name.)
        if let Some(whole) = all.get(section) {
            return whole.clone();
        }
        section.split('.').try_fold(all, |v, part| v.get(part)).cloned().unwrap_or(Value::Null)
    }

    /// What it works on.
    pub fn task(&self) -> Option<(String, Option<u32>)> {
        let task = self.tasks.values().next()?;
        let text = [&task.title, &task.message].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        Some((text, task.percent))
    }

    /// `$/progress`. Whether that is something.
    pub fn progress(&mut self, params: &Value) -> bool {
        let (token, value) = (params["token"].to_string(), &params["value"]);
        let percent = value["percentage"].as_u64().map(|p| p.min(100) as u32);
        let text = |name: &str| value[name].as_str().map(|t| t.trim().replace('\n', " "));
        match value["kind"].as_str() {
            Some("begin") => {
                let task = Task { title: text("title").unwrap_or_default(), message: text("message").unwrap_or_default(), percent };
                self.tasks.insert(token, task);
            }
            Some("report") => {
                let Some(task) = self.tasks.get_mut(&token) else { return false };
                task.message = text("message").unwrap_or(std::mem::take(&mut task.message));
                task.percent = percent.or(task.percent);
            }
            Some("end") => drop(self.tasks.remove(&token)),
            _ => return false,
        }
        true
    }
}

fn name(folder: &Path) -> String {
    folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned()
}

/// What Eshvi can do with what a server says.
fn able() -> Value {
    let formats = json!(["markdown", "plaintext"]);
    let up_to = |n: u32| (1..=n).collect::<Vec<_>>();
    json!({
        "general": { "positionEncodings": ["utf-8", "utf-16"] },
        "window": { "workDoneProgress": true, "showDocument": { "support": true } },
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "didChangeConfiguration": {},
            "workspaceEdit": { "documentChanges": true },
            "applyEdit": true,
            "inlayHint": { "refreshSupport": true },
            "semanticTokens": { "refreshSupport": true },
            "symbol": { "symbolKind": { "valueSet": up_to(26) } },
        },
        "textDocument": {
            "synchronization": { "didSave": true },
            "publishDiagnostics": { "versionSupport": true, "tagSupport": { "valueSet": [1] } },
            "completion": {
                "contextSupport": true,
                "completionItemKind": { "valueSet": up_to(25) },
                "completionItem": {
                    "snippetSupport": true,
                    "documentationFormat": formats,
                    "labelDetailsSupport": true,
                    "resolveSupport": { "properties": ["documentation", "detail", "additionalTextEdits"] },
                    "insertTextModeSupport": { "valueSet": [1, 2] },
                },
            },
            "hover": { "contentFormat": formats },
            "signatureHelp": {
                "contextSupport": true,
                "signatureInformation": {
                    "documentationFormat": formats,
                    "activeParameterSupport": true,
                    "parameterInformation": { "labelOffsetSupport": true },
                },
            },
            "definition": { "linkSupport": true },
            "implementation": { "linkSupport": true },
            "typeDefinition": { "linkSupport": true },
            "declaration": { "linkSupport": true },
            "references": {},
            "documentSymbol": { "hierarchicalDocumentSymbolSupport": true, "symbolKind": { "valueSet": up_to(26) } },
            "formatting": {},
            "rename": {},
            "codeAction": {
                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports"] } },
                "isPreferredSupport": true,
                "dataSupport": true,
                "resolveSupport": { "properties": ["edit", "command"] },
            },
            "inlayHint": {},
            "semanticTokens": {
                "requests": { "range": true, "full": true },
                "tokenTypes": [
                    "namespace", "type", "class", "enum", "interface", "struct", "typeParameter", "parameter", "variable", "property", "enumMember", "event", "function", "method", "macro",
                    "keyword", "modifier", "comment", "string", "number", "regexp", "operator", "decorator", "label",
                ],
                "tokenModifiers": ["declaration", "definition", "readonly", "static", "deprecated", "abstract", "async", "modification", "documentation", "defaultLibrary"],
                "formats": ["relative"],
                "overlappingTokenSupport": false,
                "multilineTokenSupport": false,
                // (They go on top of what the grammar says.)
                "augmentsSyntaxTokens": true,
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(settings: Option<Value>) -> Client {
        Client::new(1, Arc::new(Config { settings, ..Config::default() }), PathBuf::from("/x"))
    }

    #[test]
    fn settings_by_section() {
        let client = client(Some(json!({ "a": { "b": { "c": 1 } }, "x.y": 2 })));
        assert_eq!(client.setting(Some("a.b")), json!({ "c": 1 }));
        assert_eq!(client.setting(Some("x.y")), json!(2));
        assert_eq!(client.setting(Some("a.z")), Value::Null);
        assert_eq!(client.setting(None)["x.y"], json!(2));
        assert_eq!(super::tests::client(None).setting(Some("a")), Value::Null);
    }

    #[test]
    fn what_it_works_on() {
        let mut client = client(None);
        let say = |c: &mut Client, value: Value| c.progress(&json!({ "token": 1, "value": value }));
        assert!(!say(&mut client, json!({ "kind": "report", "percentage": 5 })));
        assert!(say(&mut client, json!({ "kind": "begin", "title": "Indexing" })));
        assert_eq!(client.task(), Some(("Indexing".into(), None)));
        assert!(say(&mut client, json!({ "kind": "report", "message": "3/9", "percentage": 33 })));
        assert!(say(&mut client, json!({ "kind": "report", "message": "4/9" })));
        assert_eq!(client.task(), Some(("Indexing 4/9".into(), Some(33))));
        assert!(say(&mut client, json!({ "kind": "end" })));
        assert_eq!(client.task(), None);
    }
}
