//! All servers and the files they know. Nothing here waits: questions go out, and the answers
//! are there later (`hear`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_proto::{Diagnostic, Edit, FileId, Hint, Pos, Problem, Problems, Progress, Running, Severity, Signatures, Span, Symbol};
use ropey::Rope;
use serde_json::{json, Value};

use crate::client::{Client, Pending, State};
use crate::position::{self, moved, Encoding};
use crate::process::{self, Process, Said};
use crate::read::{self, Action, Change, Item, Location, Texts};
use crate::{uri, Config};

/// How often a server that ended by itself is started again, and how long after.
const RESTARTS: [Duration; 3] = [Duration::from_millis(100), Duration::from_secs(1), Duration::from_secs(3)];
/// After it ran for this long, what was before doesn't count.
const WELL: Duration = Duration::from_secs(5 * 60);
/// Once one server answered, the others have this long.
const PATIENCE: Duration = Duration::from_secs(1);
/// How many changes are remembered, to move along what was said of the text before them.
const REMEMBERED: usize = 4000;
/// More changes than this at once are sent as the whole text.
const MANY: usize = 500;
/// How long the servers have to end when Eshvi does.
const GOODBYE: Duration = Duration::from_millis(400);

#[derive(Clone, Debug)]
pub enum Question {
    Hover(Pos),
    Definition(Pos),
    References(Pos),
    Implementation(Pos),
    TypeDefinition(Pos),
    Declaration(Pos),
    /// `typed`: the character that brought it up; `again`: there was one already.
    Signature { at: Pos, typed: Option<char>, again: bool },
    Complete { at: Pos, typed: Option<char> },
    Symbols,
    ProjectSymbols(String),
    Rename(Pos, String),
    /// How many columns an indentation has, and whether it is spaces.
    Format { columns: u32, spaces: bool },
    /// What it can do about this part, and about what is wrong in its lines.
    Actions(Range<Pos>),
    /// What it has to say between the words of this part.
    Hints(Range<Pos>),
    /// What the words of this part are, or of all of the text.
    Tokens(Option<Range<Pos>>),
}

/// What a request was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Start,
    Stop,
    Hover,
    Places,
    Signature,
    Complete(Pos),
    Resolve(Pos),
    Symbols,
    ProjectSymbols,
    Rename,
    Format,
    Actions,
    /// The rest of an action.
    Action,
    Hints,
    /// From here to there.
    Tokens(Pos, Pos),
    /// Something for others.
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// In Markdown.
    Hover { server: u64, text: String },
    Places(Vec<Location>),
    Signatures(Option<Signatures>),
    /// `more`: there are others once more is typed. `server` is who can say more of them.
    Completion { server: u64, items: Vec<Item>, more: bool },
    Item(Box<Item>),
    Symbols(Vec<Symbol>),
    ProjectSymbols(Vec<(Location, String, &'static str, String)>),
    /// The changes to each file.
    Renamed(Vec<(PathBuf, Vec<Change>)>),
    Formatted(Vec<Change>),
    Actions(Vec<Action>),
    /// What an action is: these changes to each file, and then this command (`run_command`).
    Action { changes: Vec<(PathBuf, Vec<Change>)>, command: Option<Value> },
    Hints(Vec<Hint>),
    /// What the words in `lines` are, each with its line, in the order of the text that the server
    /// had. `since` is what was changed after that.
    Tokens { server: u64, lines: Range<u32>, words: Vec<(u32, Span)>, since: Vec<Edit> },
    /// To `ask_server`, as it is, or why there is none.
    Other(Result<Value, String>),
    /// It has none, or won't say, and why if that is known.
    Nothing(Option<String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// To the question `ask`. `last`: no other server will answer it. `stale`: the file was
    /// changed since; places were moved along.
    Answer { ask: u64, answer: Answer, last: bool, stale: bool },
    /// Something else is wrong with some file.
    Diagnostics,
    /// They work on something else, or on nothing any more.
    Progress,
    Message { error: bool, text: String },
    /// It wants this place to be shown.
    Show(Location),
    /// It wants these changes to each file, and to hear whether they were made (`changed`).
    Change { by: Asker, changes: Vec<(PathBuf, Vec<Change>)> },
    /// Its hints are others now.
    Hints,
    /// The same for what it says of words.
    Tokens,
    /// A notification that isn't known here.
    Said { server: String, method: String, params: Value },
}

/// A server that asked something, and which of its questions that is.
#[derive(Clone, Debug, PartialEq)]
pub struct Asker {
    server: u64,
    run: u64,
    id: Value,
}

/// Something that is wrong, and how the server said it, which it may want to hear again.
struct Wrong {
    is: Diagnostic,
    said: Value,
}

/// A file that is open.
struct Doc {
    path: PathBuf,
    uri: String,
    language: String,
    /// The window's folder, if the file is in it.
    folder: Option<PathBuf>,
    version: u64,
    text: Rope,
    /// The changes until now, each with the version and the text before it.
    past: VecDeque<(u64, Rope, Edit)>,
    /// The servers it is for, in the order of the settings, and the version that each has.
    known: Vec<(u64, u64)>,
    /// What each server says is wrong, moved along to the text as it is now.
    diagnostics: Vec<(u64, Vec<Wrong>)>,
}

impl Doc {
    /// What the server `id` says is wrong now. In the order of the servers, whichever says it first.
    fn wrong(&mut self, id: u64, all: Vec<Wrong>) {
        self.diagnostics.retain(|(i, _)| *i != id);
        self.diagnostics.push((id, all));
        self.diagnostics.sort_by_key(|(id, _)| self.known.iter().position(|(i, _)| i == id));
    }

    /// Where `pos`, which was in the text of `version`, is now.
    fn now(&self, version: u64, pos: Pos, after: bool) -> Pos {
        self.past.iter().filter(|(v, ..)| *v >= version).fold(pos, |pos, (_, _, edit)| moved(pos, edit, after))
    }

    fn range_now(&self, version: u64, range: Range<Pos>) -> Range<Pos> {
        let (start, end) = (self.now(version, range.start, false), self.now(version, range.end, true));
        start..end.max(start)
    }

    /// The changes since `version`, unless that was too long ago.
    fn since(&self, version: u64) -> Option<Vec<Edit>> {
        let count = (self.version - version.min(self.version)) as usize;
        let first = self.past.len().checked_sub(count)?;
        Some(self.past.range(first..).map(|(_, _, edit)| edit.clone()).collect())
    }

    /// The text of `version`, unless that was too long ago.
    fn text_of(&self, version: u64) -> Option<&Rope> {
        if version == self.version {
            return Some(&self.text);
        }
        self.past.iter().find(|(v, ..)| *v == version).map(|(_, text, _)| text)
    }
}

/// A question that some servers haven't answered yet.
struct Asked {
    id: u64,
    left: usize,
    /// From when on nobody waits for the rest.
    until: Option<Instant>,
}

type Inbox = Receiver<(u64, u64, Said)>;

pub struct Servers {
    configs: Vec<Arc<Config>>,
    clients: Vec<Client>,
    docs: HashMap<FileId, Doc>,
    asked: Vec<Asked>,
    last_id: u64,
    said: Sender<(u64, u64, Said)>,
    inbox: Inbox,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Where each server's log is.
    logs: PathBuf,
    news: Vec<News>,
    /// How long a server has to run until what was before doesn't count.
    pub well: Duration,
}

impl Servers {
    /// `wake` is called when a server said something.
    pub fn new(logs: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Servers {
        let (said, inbox) = channel();
        Servers {
            configs: Vec::new(),
            clients: Vec::new(),
            docs: HashMap::new(),
            asked: Vec::new(),
            last_id: 0,
            said,
            inbox,
            wake: Arc::new(wake),
            logs,
            news: Vec::new(),
            well: WELL,
        }
    }

    // Which servers there are.

    /// These are the servers now. Those that are as before go on.
    pub fn configure(&mut self, configs: Vec<Config>) {
        let mut all: Vec<Arc<Config>> = Vec::new();
        for config in configs {
            // (Of two with the same name, the last one counts.)
            all.retain(|c| c.name != config.name);
            let known = self.configs.iter().find(|c| ***c == config).cloned();
            all.push(known.unwrap_or_else(|| Arc::new(config)));
        }
        self.configs = all;
        let (stay, go) = std::mem::take(&mut self.clients).into_iter().partition(|c: &Client| self.configs.contains(&c.config));
        self.clients = stay;
        self.forget(go);
        self.attach_all();
    }

    /// End these servers.
    fn forget(&mut self, clients: Vec<Client>) {
        if clients.is_empty() {
            return;
        }
        for client in &clients {
            self.drop_questions(client.pending.values().map(|p| p.ask).collect());
            for doc in self.docs.values_mut() {
                doc.known.retain(|(id, _)| *id != client.id);
                doc.diagnostics.retain(|(id, _)| *id != client.id);
            }
        }
        self.news.extend([News::Diagnostics, News::Progress]);
        // (Which can take a moment.)
        std::thread::spawn(move || say_goodbye(clients));
    }

    /// Start the servers for `file` again, or all.
    pub fn restart(&mut self, file: Option<FileId>) -> usize {
        let of: Option<Vec<u64>> = file.map(|f| self.docs.get(&f).map(|d| d.known.iter().map(|(id, _)| *id).collect()).unwrap_or_default());
        let (go, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.clients).into_iter().partition(|c| of.as_ref().is_none_or(|of| of.contains(&c.id)));
        self.clients = stay;
        let count = go.len();
        self.forget(go);
        self.attach_all();
        count
    }

    fn attach_all(&mut self) {
        let mut files: Vec<FileId> = self.docs.keys().copied().collect();
        files.sort();
        files.into_iter().for_each(|f| self.attach(f));
    }

    /// Find the servers for a file, and start those that aren't there yet.
    fn attach(&mut self, file: FileId) {
        let Some(doc) = self.docs.get(&file) else { return };
        let mut ids = Vec::new();
        for config in self.configs.iter().filter(|c| c.filetypes.contains(&doc.language)) {
            let Some(root) = root(config, &doc.path, doc.folder.as_deref()) else { continue };
            let there = self.clients.iter().find(|c| c.config == *config && c.root == root).map(|c| c.id);
            ids.push(there.unwrap_or_else(|| {
                self.last_id += 1;
                self.clients.push(Client::new(self.last_id, config.clone(), root));
                self.last_id
            }));
        }
        for id in &ids {
            let (id, doc) = (*id, self.docs.get_mut(&file).expect("it was there"));
            if doc.known.iter().any(|(i, _)| *i == id) {
                continue;
            }
            doc.known.push((id, doc.version));
            doc.known.sort_by_key(|(id, _)| ids.iter().position(|i| i == id));
            let at = self.at(id).expect("it was just found");
            if self.clients[at].is_running() {
                tell_of(&self.clients[at], &self.docs[&file]);
                self.take_up(at, file);
            } else if self.clients[at].run == 0 {
                self.start(at);
            }
        }
    }

    fn at(&self, id: u64) -> Option<usize> {
        self.clients.iter().position(|c| c.id == id)
    }

    fn log_of(&self, name: &str) -> PathBuf {
        self.logs.join(format!("{name}.log"))
    }

    fn log(&self, name: &str, text: &str) {
        log::info!("{name}: {text}");
        if let Some(mut file) = process::open_log(&self.log_of(name)) {
            let _ = writeln!(file, "[eshvi] {text}");
        }
    }

    fn start(&mut self, at: usize) {
        let log = self.log_of(&self.clients[at].config.name);
        let client = &mut self.clients[at];
        client.run += 1;
        let (id, run, said, wake) = (client.id, client.run, self.said.clone(), self.wake.clone());
        let hear = move |what| {
            let _ = said.send((id, run, what));
            wake();
        };
        let config = client.config.clone();
        match Process::start(&config.cmd, &config.env, &client.root, &log, hear) {
            Ok(process) => {
                (client.process, client.state) = (Some(process), State::Starting);
                client.greet();
                let text = format!("started {} in {}", config.cmd.join(" "), self.clients[at].root.display());
                self.log(&config.name, &text);
            }
            Err(why) => {
                self.log(&config.name, &why);
                self.clients[at].state = State::Off(why.clone());
                self.news.push(News::Message { error: true, text: format!("{} isn't started: {why}", config.name) });
            }
        }
    }

    // What the files are.

    /// This file is open, has this text, and is in this language. One that was open under another
    /// name, or in another language, is taken for a new one.
    pub fn open(&mut self, file: FileId, path: &Path, language: &str, folder: &Path, version: u64, text: Rope) {
        if self.docs.get(&file).is_some_and(|d| d.path == path && d.language == language) {
            return;
        }
        self.close(file);
        let doc = Doc {
            path: path.to_owned(),
            uri: uri::of(path),
            language: language.to_owned(),
            folder: Some(folder.to_owned()).filter(|f| path.starts_with(f)),
            version,
            text,
            past: VecDeque::new(),
            known: Vec::new(),
            diagnostics: Vec::new(),
        };
        self.docs.insert(file, doc);
        self.attach(file);
    }

    pub fn close(&mut self, file: FileId) {
        let Some(doc) = self.docs.remove(&file) else { return };
        for client in self.clients.iter().filter(|c| c.is_running() && doc.known.iter().any(|(id, _)| *id == c.id)) {
            client.notify("textDocument/didClose", json!({ "textDocument": { "uri": doc.uri } }));
        }
    }

    /// `file` was changed. The servers are told with the next `flush`.
    pub fn edited(&mut self, file: FileId, version: u64, edits: &[Edit]) {
        let Some(doc) = self.docs.get_mut(&file) else { return };
        // (It can have been opened with the last of these made.)
        let new = version.saturating_sub(doc.version) as usize;
        for edit in &edits[edits.len().saturating_sub(new)..] {
            let before = doc.text.clone();
            position::apply(&mut doc.text, edit);
            doc.past.push_back((doc.version, before, edit.clone()));
            doc.version += 1;
            for Wrong { is: d, .. } in doc.diagnostics.iter_mut().flat_map(|(_, all)| all) {
                d.start = moved(d.start, edit, false);
                d.end = moved(d.end, edit, true).max(d.start);
            }
        }
        debug_assert_eq!(doc.version, version);
        if doc.past.len() > REMEMBERED {
            doc.past.drain(..doc.past.len() - REMEMBERED);
        }
    }

    /// Tell the servers what was changed.
    pub fn flush(&mut self) {
        for doc in self.docs.values_mut() {
            for (id, known) in doc.known.iter_mut().filter(|(_, known)| *known != doc.version) {
                let Some(client) = self.clients.iter().find(|c| c.id == *id) else { continue };
                let sync = &client.can["textDocumentSync"];
                let kind = sync.as_u64().or(sync["change"].as_u64()).unwrap_or(0);
                let count = (doc.version - *known) as usize;
                let changes = match kind {
                    2 if count <= MANY.min(doc.past.len()) => {
                        let place = |text: &Rope, pos| position::to_server(text, pos, client.encoding);
                        let one = |(_, text, edit): &(u64, Rope, Edit)| {
                            json!({ "range": { "start": place(text, edit.start), "end": place(text, edit.old_end) }, "text": edit.inserted })
                        };
                        doc.past.range(doc.past.len() - count..).map(one).collect()
                    }
                    0 => Vec::new(),
                    _ => vec![json!({ "text": whole(&doc.text) })],
                };
                *known = doc.version;
                if client.is_running() && !changes.is_empty() {
                    client.notify("textDocument/didChange", json!({ "textDocument": { "uri": doc.uri, "version": doc.version }, "contentChanges": changes }));
                }
            }
        }
    }

    /// `file` was written to disk.
    pub fn saved(&mut self, file: FileId) {
        self.flush();
        let Some(doc) = self.docs.get(&file) else { return };
        for client in self.clients.iter().filter(|c| c.is_running() && doc.known.iter().any(|(id, _)| *id == c.id)) {
            let save = &client.can["textDocumentSync"]["save"];
            // (One that only gives a number for what it wants is told of everything.)
            if client.can["textDocumentSync"].is_number() || save.is_object() || *save == true {
                let mut params = json!({ "textDocument": { "uri": doc.uri } });
                if save["includeText"] == true {
                    params["text"] = whole(&doc.text).into();
                }
                client.notify("textDocument/didSave", params);
            }
        }
    }

    // Questions.

    /// Ask the servers for `file`. The number is what the answers have (`News::Answer`); an error
    /// is why there will be none. What is asked while something is typed (completion, signatures,
    /// symbols) is only answered for the last time.
    pub fn ask(&mut self, file: FileId, question: &Question) -> Result<u64, String> {
        self.flush();
        let (needs, method, what) = match question {
            Question::Hover(_) => ("hoverProvider", "textDocument/hover", What::Hover),
            Question::Definition(_) => ("definitionProvider", "textDocument/definition", What::Places),
            Question::References(_) => ("referencesProvider", "textDocument/references", What::Places),
            Question::Implementation(_) => ("implementationProvider", "textDocument/implementation", What::Places),
            Question::TypeDefinition(_) => ("typeDefinitionProvider", "textDocument/typeDefinition", What::Places),
            Question::Declaration(_) => ("declarationProvider", "textDocument/declaration", What::Places),
            Question::Signature { .. } => ("signatureHelpProvider", "textDocument/signatureHelp", What::Signature),
            Question::Complete { at, .. } => ("completionProvider", "textDocument/completion", What::Complete(*at)),
            Question::Symbols => ("documentSymbolProvider", "textDocument/documentSymbol", What::Symbols),
            Question::ProjectSymbols(_) => ("workspaceSymbolProvider", "workspace/symbol", What::ProjectSymbols),
            Question::Rename(..) => ("renameProvider", "textDocument/rename", What::Rename),
            Question::Format { .. } => ("documentFormattingProvider", "textDocument/formatting", What::Format),
            Question::Actions(_) => ("codeActionProvider", "textDocument/codeAction", What::Actions),
            Question::Hints(_) => ("inlayHintProvider", "textDocument/inlayHint", What::Hints),
            Question::Tokens(_) => ("semanticTokensProvider", "textDocument/semanticTokens/full", What::Tokens(Pos::default(), Pos::default())),
        };
        let mut able = self.of(file).into_iter().filter(|at| self.clients[*at].has(needs)).collect::<Vec<_>>();
        if able.is_empty() {
            return Err(self.why_not(file));
        }
        // (Two that change the same text would do it twice.)
        if matches!(what, What::Rename | What::Format) {
            able.truncate(1);
        }
        self.last_id += 1;
        let ask = self.last_id;
        let doc = &self.docs[&file];
        let mut given_up = Vec::new();
        for at in &able {
            let client = &mut self.clients[*at];
            // Only the last of these is of interest.
            if matches!(what, What::Complete(_) | What::Signature | What::Symbols | What::ProjectSymbols | What::Actions | What::Hints | What::Tokens(..)) {
                let same = |w: What| std::mem::discriminant(&w) == std::mem::discriminant(&what);
                let old: Vec<i64> = client.pending.iter().filter(|(_, p)| same(p.what) && p.file == Some(file)).map(|(id, _)| *id).collect();
                for id in old {
                    given_up.extend(client.pending.remove(&id).map(|p| p.ask));
                    client.notify("$/cancelRequest", json!({ "id": id }));
                }
            }
            let encoding = client.encoding;
            let place = |pos: Pos| position::to_server(&doc.text, pos, encoding);
            let mut params = json!({ "textDocument": { "uri": doc.uri } });
            let (mut method, mut what) = (method, what);
            match question {
                Question::Hover(at) | Question::Definition(at) | Question::Implementation(at) | Question::TypeDefinition(at) | Question::Declaration(at) => params["position"] = place(*at),
                Question::References(at) => (params["position"], params["context"]) = (place(*at), json!({ "includeDeclaration": true })),
                Question::Signature { at, typed, again } => {
                    params["position"] = place(*at);
                    params["context"] = trigger(*typed);
                    params["context"]["isRetrigger"] = (*again).into();
                }
                Question::Complete { at, typed } => {
                    // (It may only be told of the characters it named.)
                    let named = client.can[needs]["triggerCharacters"].as_array().into_iter().flatten().filter_map(Value::as_str);
                    let typed = typed.filter(|c| named.into_iter().any(|t| t.chars().eq([*c])));
                    (params["position"], params["context"]) = (place(*at), trigger(typed));
                }
                Question::Symbols => {}
                Question::ProjectSymbols(query) => params = json!({ "query": query }),
                Question::Rename(at, name) => (params["position"], params["newName"]) = (place(*at), name.as_str().into()),
                Question::Format { columns, spaces } => params["options"] = json!({ "tabSize": columns, "insertSpaces": spaces }),
                Question::Tokens(part) => {
                    // (Not every server can do both.)
                    let can = |how: &str| !matches!(client.can[needs][how], Value::Null | Value::Bool(false));
                    let all = Pos::default()..position::pos(&doc.text, doc.text.len_bytes());
                    let some = part.clone().filter(|_| can("range"));
                    let is_part = some.is_some() || !can("full");
                    let part = some.unwrap_or(all);
                    what = What::Tokens(part.start, part.end);
                    if is_part {
                        method = "textDocument/semanticTokens/range";
                        params["range"] = json!({ "start": place(part.start), "end": place(part.end) });
                    }
                }
                Question::Hints(part) => params["range"] = json!({ "start": place(part.start), "end": place(part.end) }),
                Question::Actions(part) => {
                    let wrong = doc.diagnostics.iter().filter(|(id, _)| *id == client.id).flat_map(|(_, all)| all);
                    let wrong = wrong.filter(|w| w.is.start.line <= part.end.line && w.is.end.line >= part.start.line);
                    // (Where it is now: that can be elsewhere than where it was said to be.)
                    let as_said = |w: &Wrong| {
                        let mut said = w.said.clone();
                        said["range"] = json!({ "start": place(w.is.start), "end": place(w.is.end) });
                        said
                    };
                    params["range"] = json!({ "start": place(part.start), "end": place(part.end) });
                    params["context"] = json!({ "diagnostics": wrong.map(as_said).collect::<Vec<_>>(), "triggerKind": 1 });
                }
            }
            client.request(method, params, Pending { what, ask, file: Some(file), version: doc.version, text: doc.text.clone() });
        }
        self.asked.retain(|a| !given_up.contains(&a.id));
        self.asked.push(Asked { id: ask, left: able.len(), until: None });
        Ok(ask)
    }

    /// Ask `server` for the rest of what it knows about `item`, which was for the word at `at`.
    /// `None`: that was all.
    pub fn resolve(&mut self, server: u64, file: FileId, at: Pos, item: &Item) -> Option<u64> {
        self.flush();
        let (index, doc) = (self.at(server)?, self.docs.get(&file)?);
        let client = &mut self.clients[index];
        if !client.is_running() || client.can["completionProvider"]["resolveProvider"] != true {
            return None;
        }
        self.last_id += 1;
        let ask = self.last_id;
        client.request("completionItem/resolve", item.raw.clone(), Pending { what: What::Resolve(at), ask, file: Some(file), version: doc.version, text: doc.text.clone() });
        self.asked.push(Asked { id: ask, left: 1, until: None });
        Some(ask)
    }

    /// Ask what an action for `file` is (`Answer::Action`), whose server may say that only now.
    /// The text is to be the one that the action was for.
    pub fn choose(&mut self, file: FileId, action: &Action) -> Result<u64, String> {
        self.flush();
        let doc = self.docs.get(&file).ok_or("The file was closed")?;
        let pending = |ask| Pending { what: What::Action, ask, file: Some(file), version: doc.version, text: doc.text.clone() };
        let at = self.clients.iter().position(|c| (c.id, c.run) == (action.server, action.run) && c.is_running()).ok_or("The language server was started again meanwhile")?;
        self.last_id += 1;
        let ask = self.last_id;
        let pending = pending(ask);
        self.asked.push(Asked { id: ask, left: 1, until: None });
        let client = &mut self.clients[at];
        // (With a command and nothing to go on, that is all there is of it.)
        let more = action.raw["command"].is_null() || !action.raw["data"].is_null();
        if client.can["codeActionProvider"]["resolveProvider"] == true && action.raw["edit"].is_null() && more {
            client.request("codeAction/resolve", action.raw.clone(), pending);
        } else {
            self.answer(at, pending, &json!({ "result": action.raw }));
            (self.wake)();
        }
        Ok(ask)
    }

    /// Have the server of an action run the command that is the rest of it.
    pub fn run_command(&mut self, action: &Action, command: &Value) -> Result<u64, String> {
        self.flush();
        let client = self.clients.iter_mut().find(|c| (c.id, c.run) == (action.server, action.run) && c.is_running()).ok_or("The language server was started again meanwhile")?;
        self.last_id += 1;
        let ask = self.last_id;
        let mut params = json!({ "command": command["command"] });
        if command["arguments"].is_array() {
            params["arguments"] = command["arguments"].clone();
        }
        client.request("workspace/executeCommand", params, Pending { what: What::Other, ask, file: None, version: 0, text: Rope::new() });
        self.asked.push(Asked { id: ask, left: 1, until: None });
        Ok(ask)
    }

    /// Whether the changes that a server wanted (`News::Change`) were made, or why not.
    pub fn changed(&mut self, by: &Asker, made: Result<(), String>) {
        // (It hears of the changes first.)
        self.flush();
        if let Some(client) = self.clients.iter().find(|c| (c.id, c.run) == (by.server, by.run)) {
            client.send(json!({ "jsonrpc": "2.0", "id": by.id, "result": applied(made) }));
        }
    }

    /// Ask the server that calls itself `name` for something that isn't known here: the one for
    /// `file`, or else any. With `at` that file and place are in what it is asked.
    pub fn ask_server(&mut self, name: &str, method: &str, mut params: Value, file: FileId, at: Option<Pos>) -> Result<u64, String> {
        self.flush();
        let is = |c: &Client| c.is_running() && c.name == name;
        let of = self.of(file).into_iter().find(|i| is(&self.clients[*i]));
        let index = of.or_else(|| self.clients.iter().position(is)).ok_or_else(|| format!("{name} isn't running"))?;
        let (client, doc) = (&mut self.clients[index], self.docs.get(&file));
        if let Some(at) = at {
            let doc = doc.ok_or("This file has no name yet")?;
            let to = if params["arguments"][0].is_object() { &mut params["arguments"][0] } else { &mut params };
            to["textDocument"] = json!({ "uri": doc.uri });
            to["position"] = position::to_server(&doc.text, at, client.encoding);
        }
        self.last_id += 1;
        let ask = self.last_id;
        let (version, text) = doc.map(|d| (d.version, d.text.clone())).unwrap_or_default();
        client.request(method, params, Pending { what: What::Other, ask, file: None, version, text });
        self.asked.push(Asked { id: ask, left: 1, until: None });
        Ok(ask)
    }

    /// Those that run.
    pub fn running(&self) -> Vec<Running> {
        let texts = |v: &Value| v.as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_owned)).collect();
        let one = |c: &Client| Running { name: c.name.clone(), root: c.root.clone(), commands: texts(&c.can["executeCommandProvider"]["commands"]), utf8: c.encoding == Encoding::Utf8 };
        self.clients.iter().filter(|c| c.is_running()).map(one).collect()
    }

    /// The servers for `file`, by their place in the list.
    fn of(&self, file: FileId) -> Vec<usize> {
        let known = self.docs.get(&file).map(|d| &d.known[..]).unwrap_or_default();
        known.iter().filter_map(|(id, _)| self.at(*id)).collect()
    }

    /// The characters after which the servers for `file` want to be asked for `provider`.
    pub fn triggers(&self, file: FileId, provider: &str) -> String {
        let all = self.of(file).into_iter().map(|at| &self.clients[at]).filter(|c| c.is_running());
        all.flat_map(|c| c.can[provider]["triggerCharacters"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect()
    }

    /// Whether a server for `file` has `provider`.
    pub fn can(&self, file: FileId, provider: &str) -> bool {
        !self.able(file, provider).is_empty()
    }

    /// The servers for `file` that have `provider`, in the order of the settings, each with the
    /// number of its run: started again it is another one.
    pub fn able(&self, file: FileId, provider: &str) -> Vec<(u64, u64)> {
        self.of(file).into_iter().map(|at| &self.clients[at]).filter(|c| c.has(provider)).map(|c| (c.id, c.run)).collect()
    }

    /// Why no server for `file` answers.
    pub fn why_not(&self, file: FileId) -> String {
        let clients: Vec<&Client> = self.of(file).into_iter().map(|at| &self.clients[at]).collect();
        let Some(first) = clients.first() else {
            return match self.docs.get(&file) {
                Some(doc) => format!("There is no language server for {} ([servers] in config.toml adds one)", doc.language),
                None => "There is no language server for this file".into(),
            };
        };
        if clients.iter().any(|c| c.is_running()) {
            return format!("{} can't do that", clients.iter().map(|c| &*c.config.name).collect::<Vec<_>>().join(" and "));
        }
        match &first.state {
            State::Off(why) => format!("{} isn't running: {why}", first.config.name),
            _ => format!("{} is still starting", first.config.name),
        }
    }

    /// Nobody waits for these answers any more: their servers are gone.
    fn drop_questions(&mut self, asks: Vec<u64>) {
        for ask in asks {
            self.answered(ask, Answer::Nothing(None), false);
        }
    }

    fn answered(&mut self, ask: u64, answer: Answer, stale: bool) {
        let Some(at) = self.asked.iter().position(|a| a.id == ask) else { return };
        let asked = &mut self.asked[at];
        asked.left -= 1;
        let last = asked.left == 0;
        asked.until = asked.until.or(Some(Instant::now() + PATIENCE));
        if last {
            self.asked.remove(at);
        }
        self.news.push(News::Answer { ask, answer, last, stale });
    }

    // What they say.

    /// What there is to do without anybody asking, and when.
    pub fn next(&self) -> Option<Instant> {
        let restarts = self.clients.iter().filter_map(|c| match c.state {
            State::Waiting(at) => Some(at),
            _ => None,
        });
        restarts.chain(self.asked.iter().filter_map(|a| a.until)).min()
    }

    /// The news since the last time.
    pub fn hear(&mut self) -> Vec<News> {
        while let Ok((id, run, said)) = self.inbox.try_recv() {
            // (Nor of one that was ended because it doesn't want to run.)
            let of = |c: &Client| c.run == run && !matches!(c.state, State::Off(_) | State::Waiting(_));
            let Some(at) = self.at(id).filter(|at| of(&self.clients[*at])) else { continue };
            match said {
                Said::Message(message) => self.message(at, &message),
                Said::Gone => self.gone(at),
            }
        }
        let now = Instant::now();
        for at in 0..self.clients.len() {
            if matches!(self.clients[at].state, State::Waiting(when) if when <= now) {
                self.start(at);
            }
        }
        let late: Vec<u64> = self.asked.iter().filter(|a| a.until.is_some_and(|t| t <= now)).map(|a| a.id).collect();
        for ask in late {
            self.asked.iter_mut().filter(|a| a.id == ask).for_each(|a| a.left = 1);
            self.answered(ask, Answer::Nothing(None), false);
        }
        std::mem::take(&mut self.news)
    }

    fn gone(&mut self, at: usize) {
        let client = &mut self.clients[at];
        let how = client.process.take().map(Process::end).unwrap_or_default();
        let asks = client.pending.drain().map(|(_, p)| p.ask).collect();
        client.tasks.clear();
        client.said.clear();
        client.can = Value::Null;
        if client.since.take().is_some_and(|t| t.elapsed() >= self.well) {
            client.crashes = 0;
        }
        client.crashes += 1;
        let (id, name, crashes) = (client.id, client.config.name.clone(), client.crashes);
        client.state = match RESTARTS.get(crashes as usize - 1) {
            Some(wait) => State::Waiting(Instant::now() + *wait),
            None => State::Off(format!("it ended {crashes} times (:LspLog has what it said, :LspRestart starts it again)")),
        };
        self.log(&name, &format!("ended: {how}"));
        self.docs.values_mut().for_each(|d| d.diagnostics.retain(|(i, _)| *i != id));
        self.drop_questions(asks);
        self.news.extend([News::Diagnostics, News::Progress]);
        self.news.push(match &self.clients[at].state {
            State::Off(why) => News::Message { error: true, text: format!("{name} stays off: {why}") },
            _ => News::Message { error: false, text: format!("{name} ended by itself, and is started again") },
        });
    }

    fn message(&mut self, at: usize, message: &Value) {
        let (id, params) = (&message["id"], &message["params"]);
        match message["method"].as_str() {
            Some(method) if !id.is_null() => {
                let client = &self.clients[at];
                let answer = match method {
                    "workspace/configuration" => {
                        let items = params["items"].as_array().into_iter().flatten();
                        Some(items.map(|i| client.setting(i["section"].as_str())).collect())
                    }
                    "workspace/workspaceFolders" => Some(json!([{ "uri": uri::of(&client.root), "name": client.root.file_name().unwrap_or_default().to_string_lossy() }])),
                    "workspace/applyEdit" => {
                        let docs = &self.docs;
                        let open = |path: &Path| docs.values().find(|d| d.path == *path).map(|d| d.text.clone());
                        let old = |path: &Path, version: u64| docs.values().any(|d| d.path == *path && d.version > version);
                        match read::workspace_edit(&params["edit"], client.encoding, &mut Texts { open: &open, read: HashMap::new() }, &old) {
                            Ok(changes) => {
                                let by = Asker { server: client.id, run: client.run, id: id.clone() };
                                return self.news.push(News::Change { by, changes });
                            }
                            Err(why) => {
                                self.news.push(News::Message { error: true, text: format!("{}: {why}", client.config.name) });
                                Some(applied(Err(why)))
                            }
                        }
                    }
                    "workspace/inlayHint/refresh" => {
                        self.news.push(News::Hints);
                        Some(Value::Null)
                    }
                    "workspace/semanticTokens/refresh" => {
                        self.news.push(News::Tokens);
                        Some(Value::Null)
                    }
                    "window/showDocument" => {
                        let open = |path: &Path| self.docs.values().find(|d| d.path == *path).map(|d| d.text.clone());
                        let place = json!({ "uri": params["uri"], "range": params["selection"] });
                        let found = read::locations(&place, client.encoding, &mut Texts { open: &open, read: HashMap::new() }).pop();
                        let success = found.is_some();
                        self.news.extend(found.map(News::Show));
                        Some(json!({ "success": success }))
                    }
                    "client/registerCapability" | "client/unregisterCapability" | "window/workDoneProgress/create" | "window/showMessageRequest" => Some(Value::Null),
                    _ if method.starts_with("workspace/") && method.ends_with("/refresh") => Some(Value::Null),
                    _ => None,
                };
                if method == "window/showMessageRequest" {
                    self.shown(at, params);
                }
                let mut reply = json!({ "jsonrpc": "2.0", "id": id });
                match answer {
                    Some(answer) => reply["result"] = answer,
                    None => reply["error"] = json!({ "code": -32601, "message": format!("Eshvi has no {method}") }),
                }
                self.clients[at].send(reply);
            }
            Some("textDocument/publishDiagnostics") => self.published(at, params),
            Some("$/progress") => {
                if self.clients[at].progress(params) {
                    self.news.push(News::Progress);
                }
            }
            Some("window/showMessage") => self.shown(at, params),
            Some("window/logMessage") => {
                let name = self.clients[at].config.name.clone();
                self.log(&name, params["message"].as_str().unwrap_or_default());
            }
            // (Those with `$/` can be left out.)
            Some(method) if !method.starts_with("$/") => {
                self.news.push(News::Said { server: self.clients[at].name.clone(), method: method.to_owned(), params: params.clone() });
            }
            Some(_) => {}
            None => {
                let pending = id.as_i64().and_then(|id| self.clients[at].pending.remove(&id));
                if let Some(pending) = pending {
                    self.answer(at, pending, message);
                }
            }
        }
    }

    /// It has something to tell the user.
    fn shown(&mut self, at: usize, params: &Value) {
        let name = self.clients[at].config.name.clone();
        let text = params["message"].as_str().unwrap_or_default().trim();
        self.log(&name, text);
        // (What isn't at least a warning is in the log.)
        if let Some(kind @ (1 | 2)) = params["type"].as_u64() {
            self.news.push(News::Message { error: kind == 1, text: format!("{name}: {text}") });
        }
    }

    fn answer(&mut self, at: usize, pending: Pending, message: &Value) {
        let Pending { what, ask, file, version, text } = pending;
        let (id, encoding) = (self.clients[at].id, self.clients[at].encoding);
        let result = &message["result"];
        if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
            let (name, why) = (self.clients[at].config.name.clone(), error["message"].as_str().unwrap_or("it gave no reason").trim().to_owned());
            self.log(&name, &format!("{what:?} failed: {why}"));
            if what == What::Start {
                self.clients[at].process = None;
                self.clients[at].state = State::Off(why.clone());
                self.news.push(News::Message { error: true, text: format!("{name} isn't running: {why}") });
            }
            if what == What::Other {
                return self.answered(ask, Answer::Other(Err(why)), false);
            }
            // (The text changed meanwhile, or it was told not to bother.)
            let quiet = matches!(error["code"].as_i64(), Some(-32802..=-32800));
            return self.answered(ask, Answer::Nothing((!quiet).then(|| format!("{name}: {why}"))), false);
        }
        let doc = file.and_then(|f| self.docs.get(&f));
        let stale = doc.is_some_and(|d| d.version != version);
        // Its changes and places are in the text as it was, which are moved along.
        let now = |range: Range<Pos>| doc.map_or(range.clone(), |d| d.range_now(version, range));
        let item_now = |mut item: Item| {
            // (What is typed goes after where the word starts.)
            item.start = item.start.map(|s| doc.map_or(s, |d| d.now(version, s, true)));
            item.more.iter_mut().for_each(|(range, _)| *range = now(range.clone()));
            item
        };
        let docs = &self.docs;
        let open = |path: &Path| docs.values().find(|d| d.path == *path).map(|d| d.text.clone());
        let texts = RefCell::new(Texts { open: &open, read: HashMap::new() });
        let old = |path: &Path, version: u64| docs.values().any(|d| d.path == *path && d.version > version);
        let edits = |edit: &Value| read::workspace_edit(edit, encoding, &mut texts.borrow_mut(), &old);
        let answer = match what {
            What::Start => return self.started(at, result),
            What::Stop => return,
            What::Hover => match read::markdown(&result["contents"]) {
                hover if hover.is_empty() => Answer::Nothing(None),
                text => Answer::Hover { server: id, text },
            },
            What::Places => Answer::Places(read::locations(result, encoding, &mut texts.borrow_mut())),
            What::Signature => Answer::Signatures(read::signatures(result)),
            What::Complete(cursor) => {
                let (items, more) = read::completion(result, &text, cursor, encoding);
                Answer::Completion { server: id, items: items.into_iter().map(item_now).collect(), more }
            }
            What::Resolve(cursor) => match read::item(result, &text, cursor, encoding) {
                Some(item) => Answer::Item(Box::new(item_now(item))),
                None => Answer::Nothing(None),
            },
            What::Symbols => {
                let mut symbols = read::symbols(result, &text, encoding);
                for s in &mut symbols {
                    Range { start: s.start, end: s.end } = now(s.start..s.end);
                    s.at = now(s.at..s.at).start;
                }
                Answer::Symbols(symbols)
            }
            What::ProjectSymbols => Answer::ProjectSymbols(read::project_symbols(result, encoding, &mut texts.borrow_mut())),
            What::Rename => match edits(result) {
                Ok(changes) => Answer::Renamed(changes),
                Err(why) => Answer::Nothing(Some(why)),
            },
            What::Format => Answer::Formatted(read::changes(result, &text, encoding)),
            What::Actions => Answer::Actions(read::actions(result, id, self.clients[at].run)),
            What::Action => match edits(&result["edit"]) {
                Ok(changes) => Answer::Action { changes, command: read::command(result).cloned() },
                Err(why) => Answer::Nothing(Some(why)),
            },
            What::Hints => {
                let mut hints = read::hints(result, &text, encoding);
                // (What is typed at its place goes on the other side of what it is about.)
                hints.iter_mut().for_each(|h| h.at = doc.map_or(h.at, |d| d.now(version, h.at, !h.of_next)));
                Answer::Hints(hints)
            }
            // (One that isn't ready may have nothing yet, which is no reason to forget what it said.)
            What::Tokens(..) if result.is_null() => Answer::Nothing(None),
            What::Tokens(start, end) => match doc.and_then(|d| d.since(version)) {
                Some(since) => {
                    let words = read::tokens(result, &self.clients[at].can["semanticTokensProvider"]["legend"], &text, encoding);
                    Answer::Tokens { server: id, lines: start.line..end.line + 1, words, since }
                }
                None => Answer::Nothing(None),
            },
            What::Other => Answer::Other(Ok(result.clone())),
        };
        self.answered(ask, answer, stale);
    }

    /// It is there: now it hears of its settings and files.
    fn started(&mut self, at: usize, result: &Value) {
        let client = &mut self.clients[at];
        client.can = result["capabilities"].clone();
        client.encoding = if client.can["positionEncoding"] == "utf-8" { Encoding::Utf8 } else { Encoding::Utf16 };
        client.state = State::Running;
        client.since = Some(Instant::now());
        client.name = result["serverInfo"]["name"].as_str().unwrap_or(&client.config.name).to_owned();
        client.notify("initialized", json!({}));
        if let Some(settings) = &client.config.settings {
            client.notify("workspace/didChangeConfiguration", json!({ "settings": settings }));
        }
        let id = client.id;
        let mut files: Vec<FileId> = self.docs.iter().filter(|(_, d)| d.known.iter().any(|(i, _)| *i == id)).map(|(f, _)| *f).collect();
        files.sort();
        for file in files {
            let doc = self.docs.get_mut(&file).expect("it was there");
            doc.known.iter_mut().filter(|(i, _)| *i == id).for_each(|(_, known)| *known = doc.version);
            tell_of(&self.clients[at], doc);
        }
        // (Whoever shows a file's symbols can ask for them now.)
        self.news.push(News::Progress);
    }

    fn published(&mut self, at: usize, params: &Value) {
        let Some(path) = params["uri"].as_str().and_then(uri::path) else { return };
        let said: Vec<Value> = params["diagnostics"].as_array().cloned().unwrap_or_default();
        let client = &mut self.clients[at];
        let (id, encoding) = (client.id, client.encoding);
        let same = |doc: &Doc| doc.path == path || (doc.path.file_name() == path.file_name() && doc.path.canonicalize().is_ok_and(|p| path.canonicalize().is_ok_and(|q| p == q)));
        if let Some(doc) = self.docs.values_mut().find(|d| same(d)) {
            // (Without a version it is about the last text that it got.)
            let last = doc.known.iter().find(|(i, _)| *i == id).map_or(doc.version, |(_, known)| *known);
            let version = params["version"].as_u64().unwrap_or(last);
            // One about a text of long ago is followed by another.
            let Some(text) = doc.text_of(version).cloned() else { return };
            let of = |v: &Value| {
                let mut d = read::diagnostic(v, &text, encoding)?;
                Range { start: d.start, end: d.end } = doc.range_now(version, d.start..d.end);
                Some(Wrong { is: d, said: v.clone() })
            };
            let all = said.iter().filter_map(of).collect();
            doc.wrong(id, all);
        }
        if said.is_empty() {
            client.said.remove(&path);
        } else {
            client.said.insert(path, said);
        }
        self.news.push(News::Diagnostics);
    }

    /// What `client` said of a file before that was opened here.
    fn take_up(&mut self, at: usize, file: FileId) {
        let (client, doc) = (&self.clients[at], self.docs.get_mut(&file).expect("it is open"));
        if let Some(said) = client.said.get(&doc.path) {
            let all = said.iter().filter_map(|d| Some(Wrong { is: read::diagnostic(d, &doc.text, client.encoding)?, said: d.clone() })).collect();
            doc.wrong(client.id, all);
            self.news.push(News::Diagnostics);
        }
    }

    // What there is to show.

    /// What is wrong with `file`, in the order of the text.
    pub fn diagnostics(&self, file: FileId) -> Vec<Diagnostic> {
        let mut all: Vec<Diagnostic> = self.docs.get(&file).into_iter().flat_map(|d| d.diagnostics.iter().flat_map(|(_, all)| all.iter().map(|w| w.is.clone()))).collect();
        all.sort_by_key(|d| (d.start, d.severity));
        all.dedup();
        all
    }

    /// The same, of what is on these lines.
    pub fn diagnostics_on(&self, file: FileId, lines: Range<u32>) -> Vec<Diagnostic> {
        let on = |d: &&Diagnostic| d.start.line < lines.end && d.end.line >= lines.start;
        let mut all: Vec<Diagnostic> = self.docs.get(&file).into_iter().flat_map(|d| d.diagnostics.iter().flat_map(|(_, all)| all.iter().map(|w| &w.is).filter(on).cloned())).collect();
        all.sort_by_key(|d| (d.start, d.severity));
        all.dedup();
        all
    }

    /// What is wrong with each file, open or not, in the order of their paths.
    pub fn all_diagnostics(&self) -> Vec<(PathBuf, Vec<Problem>)> {
        let problem = |is: Diagnostic, text: &Rope| {
            let units = |at| position::column(text, at, Encoding::Utf16) as u32;
            Problem { utf16: (units(is.start), units(is.end)), is }
        };
        let open: BTreeMap<&Path, (FileId, &Rope)> = self.docs.iter().map(|(file, d)| (&*d.path, (*file, &d.text))).collect();
        let of = |file, text| self.diagnostics(file).into_iter().map(|d| problem(d, text)).collect();
        let mut all: BTreeMap<PathBuf, Vec<Problem>> = open.iter().map(|(path, (file, text))| (path.to_path_buf(), of(*file, text))).collect();
        let mut texts = Texts { open: &|_| None, read: HashMap::new() };
        for client in &self.clients {
            for (path, said) in client.said.iter().filter(|(p, _)| !open.contains_key(&***p)) {
                let Some(text) = texts.of(path) else { continue };
                let found = said.iter().filter_map(|d| read::diagnostic(d, text, client.encoding));
                all.entry(path.clone()).or_default().extend(found.map(|d| problem(d, text)));
            }
        }
        all.into_iter().filter(|(_, found)| !found.is_empty()).collect()
    }

    /// Where a part of `file` is now, which was there in `version`.
    pub fn now(&self, file: FileId, version: u64, range: Range<Pos>) -> Range<Pos> {
        self.docs.get(&file).map_or(range.clone(), |d| d.range_now(version, range))
    }

    /// How many problems each file has, open or not.
    pub fn problems(&self) -> Vec<Problems> {
        let mut all: HashMap<&Path, (u32, u32)> = HashMap::new();
        for (path, said) in self.clients.iter().flat_map(|c| &c.said) {
            let count = all.entry(path).or_default();
            for severity in said.iter().map(read::severity) {
                count.0 += u32::from(severity == Severity::Error);
                count.1 += u32::from(severity == Severity::Warning);
            }
        }
        let mut all: Vec<Problems> = all.into_iter().filter(|(_, n)| *n != (0, 0)).map(|(path, (errors, warnings))| Problems { path: path.to_owned(), errors, warnings }).collect();
        all.sort_by(|a, b| a.path.cmp(&b.path));
        all
    }

    /// What they work on.
    pub fn progress(&self) -> Vec<Progress> {
        self.clients.iter().filter_map(|c| c.task().map(|(task, percent)| Progress { server: c.config.name.clone(), task, percent })).collect()
    }

    /// `:LspInfo`
    pub fn info(&self, file: FileId) -> String {
        let mut out = Vec::new();
        let here = self.of(file);
        if here.is_empty() {
            out.push(self.why_not(file));
        }
        for (at, client) in self.clients.iter().enumerate() {
            let state = match &client.state {
                State::Starting => "starting".into(),
                State::Running => match client.task() {
                    Some((task, percent)) => format!("running, {task}{}", percent.map_or(String::new(), |p| format!(" {p}%"))),
                    None => "running".into(),
                },
                State::Waiting(_) => "ended, and is started again".into(),
                State::Off(why) => format!("off: {why}"),
            };
            let count = self.docs.values().filter(|d| d.known.iter().any(|(id, _)| *id == client.id)).count();
            let files = if count == 1 { "1 open file".into() } else { format!("{count} open files") };
            let this = if here.contains(&at) { ", this one too" } else { "" };
            out.push(format!("{}: {state}\n  in {} with {files}{this}\n  {}", client.config.name, client.root.display(), client.config.cmd.join(" ")));
        }
        for config in self.configs.iter().filter(|c| self.clients.iter().all(|k| k.config != **c)) {
            out.push(format!("{}: not needed yet, for {}", config.name, config.filetypes.join(", ")));
        }
        out.join("\n")
    }

    /// `:LspLog`: the log of the first server for `file`, or of any.
    pub fn log_path(&self, file: FileId) -> Option<PathBuf> {
        let client = self.of(file).first().map(|at| &self.clients[*at]).or(self.clients.first())?;
        Some(self.log_of(&client.config.name)).filter(|p| p.exists())
    }
}

impl Drop for Servers {
    fn drop(&mut self) {
        say_goodbye(std::mem::take(&mut self.clients));
    }
}

/// Let them end by themselves, for a moment.
fn say_goodbye(mut clients: Vec<Client>) {
    for client in clients.iter_mut().filter(|c| c.process.is_some()) {
        let pending = Pending { what: What::Stop, ask: 0, file: None, version: 0, text: Rope::new() };
        client.request("shutdown", Value::Null, pending);
        client.notify("exit", Value::Null);
    }
    let end = Instant::now() + GOODBYE;
    while clients.iter_mut().filter_map(|c| c.process.as_mut()).any(|p| !p.has_ended()) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The answer to `workspace/applyEdit`.
fn applied(made: Result<(), String>) -> Value {
    match made {
        Ok(()) => json!({ "applied": true }),
        Err(why) => json!({ "applied": false, "failureReason": why }),
    }
}

fn trigger(typed: Option<char>) -> Value {
    match typed {
        Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c }),
        None => json!({ "triggerKind": 1 }),
    }
}

/// A file's text as servers have it, with a line break at its end.
fn whole(text: &Rope) -> String {
    let mut all = text.to_string();
    all.push('\n');
    all
}

fn tell_of(client: &Client, doc: &Doc) {
    let document = json!({ "uri": doc.uri, "languageId": language_id(&doc.language), "version": doc.version, "text": whole(&doc.text) });
    client.notify("textDocument/didOpen", json!({ "textDocument": document }));
}

/// A language's name in the protocol, where that isn't its grammar's.
pub fn language_id(language: &str) -> &str {
    match language {
        "bash" => "shellscript",
        "c_sharp" => "csharp",
        "make" => "makefile",
        "tsx" => "typescriptreact",
        other => other,
    }
}

/// A file's project: the nearest folder above it with the first of the markers that one has.
/// Without any it is the window's folder, or the one the file is in, or none if it needs one.
fn root(config: &Config, path: &Path, folder: Option<&Path>) -> Option<PathBuf> {
    let own = path.parent().unwrap_or(path);
    let marked = config.root_markers.iter().find_map(|m| own.ancestors().find(|dir| dir.join(m).exists()));
    let other = (!config.needs_root).then(|| folder.unwrap_or(own));
    marked.or(other).map(Path::to_owned)
}
