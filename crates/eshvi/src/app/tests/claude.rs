//! Claude Code's link, with a client that connects as Claude Code 2.1 does.

use std::sync::mpsc::{channel, Receiver};

use futures::{SinkExt, StreamExt};
use serde_json::{json, Value as Json};
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
use ui::focus::Focus;

use super::agent::{home, says, FILES};
use super::*;

struct Claude {
    to: UnboundedSender<String>,
    from: Receiver<Json>,
    heard: Vec<Json>,
    calls: i64,
}

impl Claude {
    /// By the window's lock file.
    fn connect(home: &Home, w: &mut Win) -> Self {
        let dir = home.0.join(".claude/ide");
        let lock = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "lock")).unwrap();
        let port = lock.file_stem().unwrap().to_str().unwrap().to_owned();
        let info: Json = serde_json::from_str(&std::fs::read_to_string(&lock).unwrap()).unwrap();
        assert_eq!((&info["ideName"], &info["workspaceFolders"]), (&json!("Eshvi"), &json!([home.0.join("work")])));
        let (to, mut sends) = unbounded_channel::<String>();
        let (hears, from) = channel();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async move {
                let mut request = format!("ws://127.0.0.1:{port}").into_client_request().unwrap();
                request.headers_mut().insert("X-Claude-Code-Ide-Authorization", info["authToken"].as_str().unwrap().parse().unwrap());
                request.headers_mut().insert("Sec-WebSocket-Protocol", "mcp".parse().unwrap());
                let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
                loop {
                    tokio::select! {
                        text = sends.recv() => match text {
                            Some(text) => ws.send(Message::text(text)).await.unwrap(),
                            None => return drop(ws.close(None).await),
                        },
                        got = ws.next() => match got {
                            Some(Ok(Message::Text(text))) => drop(hears.send(serde_json::from_str(&text).unwrap())),
                            Some(Ok(_)) => {}
                            _ => return,
                        },
                    }
                }
            });
        });
        let claude = Self { to, from, heard: Vec::new(), calls: 0 };
        let pid = w.w().agents.panel.shown_process().map_or(1, |(pid, _)| pid);
        claude.say(json!({ "jsonrpc": "2.0", "method": "ide_connected", "params": { "pid": pid } }));
        w.until("it is connected", |w| w.claude.connected());
        claude
    }

    fn say(&self, what: Json) {
        self.to.send(what.to_string()).unwrap();
    }

    /// Call a tool. The number of the call.
    fn call(&mut self, name: &str, args: Json) -> i64 {
        self.calls += 1;
        self.say(json!({ "jsonrpc": "2.0", "id": self.calls, "method": "tools/call", "params": { "name": name, "arguments": args } }));
        self.calls
    }

    /// The first message that `is` takes, which is waited for.
    #[track_caller]
    fn hear(&mut self, w: &mut Win, is: impl Fn(&Json) -> bool) -> Json {
        let end = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            w.h.step();
            self.heard.extend(self.from.try_iter());
            if let Some(i) = self.heard.iter().position(&is) {
                return self.heard.remove(i);
            }
            assert!(Instant::now() < end, "it isn't said; what is: {:?}\n{}", self.heard, w.all());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The texts of the answer to a call.
    #[track_caller]
    fn answer(&mut self, w: &mut Win, call: i64) -> Vec<String> {
        let answer = self.hear(w, |m| m["id"] == call);
        answer["result"]["content"].as_array().unwrap().iter().map(|c| c["text"].as_str().unwrap().to_owned()).collect()
    }

    #[track_caller]
    fn ask(&mut self, w: &mut Win, name: &str, args: Json) -> Json {
        let call = self.call(name, args);
        serde_json::from_str(&self.answer(w, call)[0]).unwrap()
    }

    fn propose(&mut self, home: &Home, file: &str, text: &str, tab: &str) -> i64 {
        let path = home.0.join("work").join(file);
        self.call("openDiff", json!({ "old_file_path": path, "new_file_path": path, "new_file_contents": text, "tab_name": tab }))
    }
}

fn proposes(w: &Window) -> bool {
    w.diff.as_ref().is_some_and(|d| d.proposal.is_some() && d.view.loaded() == (1, 1))
}

#[test]
fn claude_hears_what_is_selected_and_named() {
    let home = home(&[("work/a.txt", "one\nz\u{e9}ro\nthree\n"), ("work/b.txt", "b\n")]);
    let mut w = home.open(&["b.txt", "a.txt"]);
    w.agent();
    let mut claude = Claude::connect(&home, &mut w);
    let selection = |m: &Json| m["method"] == "selection_changed";
    let first = claude.hear(&mut w, selection)["params"].take();
    assert_eq!((&first["filePath"], &first["selection"]["isEmpty"], &first["text"]), (&json!(home.0.join("work/a.txt")), &json!(true), &json!("")));
    // (From the "r" of the second line, which has 3 bytes before it but 2 units, to the "h" of the third.)
    w.w().send(Command::Keys("jfrvjb".into()));
    w.w().send(Command::Keys("l".into()));
    let moved = claude.hear(&mut w, |m| selection(m) && m["params"]["selection"]["isEmpty"] == false)["params"].take();
    assert_eq!((&moved["text"], &moved["selection"]), (&json!("ro\nth"), &json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 2, "character": 2 }, "isEmpty": false })));
    w.w().send(Command::Keys("<Esc>Vk".into()));
    let lines = claude.hear(&mut w, |m| selection(m) && m["params"]["selection"]["start"] == json!({ "line": 1, "character": 0 }))["params"].take();
    assert_eq!((&lines["text"], &lines["selection"]["end"]), (&json!("z\u{e9}ro\nthree"), &json!({ "line": 2, "character": 5 })));
    // What is sent to the agent isn't typed: it is told.
    w.act(Act::Panel(Panel::SendToAgent(None)));
    let named = claude.hear(&mut w, |m| m["method"] == "at_mentioned")["params"].take();
    assert_eq!(named, json!({ "filePath": home.0.join("work/a.txt"), "lineStart": 1, "lineEnd": 2 }));
    assert!(w.w().focus.in_agent() && !says(w.w()).contains('@'), "{}", says(w.w()));
    // One that isn't connected has it typed.
    drop(claude);
    w.until("it is gone", |w| !w.claude.connected());
    w.act(Act::Panel(Panel::SendToAgent(None)));
    w.until("it is typed", |w| says(w).contains("@a.txt#L2-3"));
    // The lock file goes with the window.
    drop(w);
    assert_eq!(std::fs::read_dir(home.0.join(".claude/ide")).unwrap().count(), 0);
}

#[test]
fn claude_asks_for_files_and_problems() {
    let home = home(&[("work/a.fake", "def one\nés wrong\n"), ("work/b.txt", "b\nhere it is\n"), (".config/eshvi/init.lua", &servers::init(&[]))]);
    let mut w = home.open(&["a.fake"]);
    let mut claude = Claude::connect(&home, &mut w);
    w.until("there is a problem", |w| w.claude.problems.iter().any(|(_, of)| !of.is_empty()));
    let uri = format!("file://{}", home.0.join("work/a.fake").display());
    let problems = claude.ask(&mut w, "getDiagnostics", json!({}));
    let wrong = json!([{ "uri": uri, "diagnostics": [{ "message": "wrong is wrong", "severity": "Error", "source": "fake", "code": "wrong", "range": { "start": { "line": 1, "character": 3 }, "end": { "line": 1, "character": 8 } } }] }]);
    assert_eq!(problems, wrong);
    assert_eq!(claude.ask(&mut w, "getDiagnostics", json!({ "uri": uri })), wrong);
    assert_eq!(claude.ask(&mut w, "getDiagnostics", json!({ "uri": "file:///no" })), json!([{ "uri": "file:///no", "diagnostics": [] }]));

    let b = home.0.join("work/b.txt");
    assert_eq!(claude.ask(&mut w, "saveDocument", json!({ "filePath": b }))["success"], false);
    assert_eq!(claude.ask(&mut w, "openFile", json!({ "filePath": b, "startText": "it is" }))["success"], true);
    w.until("it is open", |w| w.active_path().is_some_and(|p| p.ends_with("b.txt")));
    assert_eq!(w.w().active().unwrap().cursors[0].pos, Pos::new(1, 5));
    w.w().send(Command::Keys("x".into()));
    w.until("it is changed", |w| w.active_tab().is_some_and(|t| t.modified));
    let open = claude.ask(&mut w, "getOpenEditors", json!({}));
    assert_eq!((&open["tabs"][0]["label"], &open["tabs"][0]["languageId"]), (&json!("a.fake"), &json!("fake")));
    assert_eq!((&open["tabs"][1]["isActive"], &open["tabs"][1]["isDirty"]), (&json!(true), &json!(true)));
    assert_eq!(claude.ask(&mut w, "checkDocumentDirty", json!({ "filePath": b }))["isDirty"], true);
    assert_eq!(claude.ask(&mut w, "saveDocument", json!({ "filePath": b }))["saved"], true);
    assert_eq!(home.read("work/b.txt"), "b\nhere t is\n");
    // One that can't be written is said to be so.
    w.w().send(Command::Keys("x".into()));
    home.write("work/b.txt", "changed by another\n");
    assert_eq!(claude.ask(&mut w, "saveDocument", json!({ "filePath": b }))["saved"], false);
}

#[test]
fn an_edit_that_claude_proposes_is_accepted_or_rejected() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    w.agent();
    let mut claude = Claude::connect(&home, &mut w);
    let call = claude.propose(&home, "a.txt", "ONE\ntwo\nthree\nfour\n", "first");
    w.until("it shows", proposes);
    // (The agent asks too, so the keyboard stays there.)
    assert!(w.w().focus.in_agent());
    // One of the two changes is left out.
    w.key(Key::H, Modifiers::CTRL);
    w.until("the view has the keys", |w| w.focus == Focus::Diff);
    w.key(Key::N, Modifiers::NONE);
    w.key(Key::R, Modifiers::NONE);
    w.until("there is one change", |w| w.diff.as_ref().unwrap().view.totals() == (1, 0));
    assert_eq!(home.read("work/a.txt"), "one\ntwo\nthree\n");
    w.key(Key::A, Modifiers::NONE);
    assert_eq!(claude.answer(&mut w, call), ["FILE_SAVED", "one\ntwo\nthree\nfour\n"]);
    assert_eq!(home.read("work/a.txt"), "one\ntwo\nthree\nfour\n");
    w.until("the text has it", |w| w.active().is_some_and(|v| v.line_count == 4));
    assert!(w.w().diff.is_none() && w.w().focus.in_agent());

    // Two at once: one after the other. A new file has a folder made for it.
    let first = claude.propose(&home, "a.txt", "x\n", "second");
    let second = claude.propose(&home, "new/n.txt", "n\n", "third");
    w.until("the first shows", proposes);
    w.settle();
    assert_eq!(w.w().diff.as_ref().unwrap().view.sections[0].spec.path, "a.txt");
    w.key(Key::H, Modifiers::CTRL);
    w.key(Key::Escape, Modifiers::NONE);
    assert_eq!(claude.answer(&mut w, first), ["DIFF_REJECTED", "second"]);
    assert_eq!(home.read("work/a.txt"), "one\ntwo\nthree\nfour\n");
    w.until("the second shows", proposes);
    assert_eq!(w.w().diff.as_ref().unwrap().view.sections[0].spec.path, "new/n.txt");
    assert_eq!(w.w().focus, Focus::Diff);
    w.key(Key::A, Modifiers::NONE);
    assert_eq!(claude.answer(&mut w, second), ["FILE_SAVED", "n\n"]);
    assert_eq!(home.read("work/new/n.txt"), "n\n");
}

#[test]
fn a_proposed_edit_waits_until_it_is_answered() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    let mut claude = Claude::connect(&home, &mut w);
    // Who types isn't interrupted.
    let call = claude.propose(&home, "a.txt", "x\n", "one");
    w.until("it is said", |w| w.editor.messages.last().is_some_and(|m| m.text().contains("wants to change a.txt")));
    assert!(w.w().diff.is_none());
    w.command("AgentDiff");
    w.until("it shows", |w| proposes(w) && w.focus == Focus::Diff);
    // Another file is looked at meanwhile.
    let other = home.0.join("work/b c.txt");
    w.h.state_mut().as_mut().unwrap().open_file(other, None);
    w.settle();
    assert!(w.w().diff.is_none() && w.message().contains(":AgentDiff"), "{}", w.message());
    w.command("AgentDiff");
    w.until("it shows again", proposes);
    // Claude was answered in the terminal.
    let close = claude.call("close_tab", json!({ "tab_name": "one" }));
    assert_eq!(claude.answer(&mut w, call), ["TAB_CLOSED"]);
    assert_eq!(claude.answer(&mut w, close), ["TAB_CLOSED"]);
    w.until("it is gone", |w| w.diff.is_none());

    // The same name again: the old one is rejected.
    let old = claude.propose(&home, "a.txt", "x\n", "again");
    let new = claude.propose(&home, "a.txt", "y\n", "again");
    assert_eq!(claude.answer(&mut w, old), ["DIFF_REJECTED", "again"]);
    // There are changes that aren't saved: they aren't lost.
    w.command("e a.txt");
    w.w().send(Command::Keys("x".into()));
    w.until("it is changed", |w| w.active_tab().is_some_and(|t| t.modified));
    w.command("AgentDiff");
    w.until("it shows", proposes);
    w.key(Key::A, Modifiers::NONE);
    assert!(w.message().contains("aren't saved") && w.w().diff.is_some(), "{}", w.message());
    let all = claude.call("closeAllDiffTabs", json!({}));
    assert_eq!(claude.answer(&mut w, all), ["CLOSED_1_DIFF_TABS"]);
    assert_eq!(claude.answer(&mut w, new), ["TAB_CLOSED"]);
    assert_eq!(home.read("work/a.txt"), "one\ntwo\nthree\n");

    // It goes with the agent.
    claude.propose(&home, "a.txt", "x\n", "last");
    w.settle();
    w.command("AgentDiff");
    w.until("it shows", proposes);
    drop(claude);
    w.until("it is gone", |w| w.diff.is_none() && !w.claude.connected());
    w.command("AgentDiff");
    assert!(w.message().contains("No agent waits"), "{}", w.message());
}

#[test]
fn a_proposed_edit_looks_like_this() {
    let home = home(&[("work/a.rs", "fn one() -> u32 {\n    1\n}\n\nfn two() -> u32 {\n    2\n}\n")]);
    let mut w = home.open(&["a.rs"]);
    let mut claude = Claude::connect(&home, &mut w);
    claude.propose(&home, "a.rs", "fn one() -> u64 {\n    1\n}\n\nfn two() -> u32 {\n    1 + 1\n}\n", "one");
    w.settle();
    w.command("AgentDiff");
    w.until("it shows", |w| proposes(w) && w.editor.cmdline.is_empty());
    w.key(Key::N, Modifiers::NONE);
    w.until("messages are gone", |w| w.editor.messages.is_empty());
    w.settle();
    w.h.snapshot("proposed_edit");
}

#[test]
fn a_proposed_edit_is_changed_before_it_is_accepted() {
    let home = home(FILES);
    let mut w = home.open(&["a.txt"]);
    let mut claude = Claude::connect(&home, &mut w);
    let call = claude.propose(&home, "a.txt", "one\nTWO\nthree\n", "one");
    w.until("it is said", |w| w.editor.messages.last().is_some_and(|m| m.text().contains("wants to change a.txt")));
    w.command("AgentDiff");
    w.until("it shows", |w| proposes(w) && w.focus == Focus::Diff);
    w.until("it is read", |w| w.diff.as_ref().unwrap().view.sections[0].loaded.is_some());
    w.key(Key::CloseBracket, Modifiers::NONE);
    w.key(Key::C, Modifiers::NONE);
    w.key(Key::I, Modifiers::NONE);
    w.typed("i");
    w.typed("a ");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is what is proposed", |w| w.diff.as_ref().unwrap().view.sections[0].diff().is_some_and(|d| d.new[1] == "a TWO") && !w.typing_in_diff());
    assert_eq!(home.read("work/a.txt"), "one\ntwo\nthree\n");
    w.key(Key::A, Modifiers::NONE);
    assert_eq!(claude.answer(&mut w, call), ["FILE_SAVED", "one\na TWO\nthree\n"]);
    assert_eq!(home.read("work/a.txt"), "one\na TWO\nthree\n");
}
