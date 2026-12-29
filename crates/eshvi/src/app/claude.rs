//! Claude Code's link to the window (the `ide` crate serves it): Claude is told what is selected,
//! asks for problems and open files, and shows the edits that it wants to make in the diff view,
//! where the user accepts or rejects them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_proto::{Command, Pos, Problem, Selected, Severity};
use ide::{Ask, Ide, Local};
use serde_json::{json, Value as Json};
use ui::diff_view::{reverted, Edit, FileSpec, Files, Mode, Request, Side, Status};
use ui::focus::Focus;

use super::Window;

/// The selection is told once it rests this long.
const RESTS: Duration = Duration::from_millis(80);
/// A file that isn't saved by then won't be.
const SAVES: Duration = Duration::from_secs(5);

const TO_ANSWER: &str = ":AgentDiff shows it";

#[derive(Default)]
pub struct Claude {
    /// The server, while the agent panel is on.
    local: Option<Local>,
    /// An agent is connected, and the engine says what is selected and wrong.
    connected: bool,
    /// What to tell next, and when.
    selected: Option<(Selected, Instant)>,
    pub problems: Vec<(PathBuf, Vec<Problem>)>,
    /// Files that are being saved for an agent.
    saves: Vec<(Ask, PathBuf, Instant)>,
    /// What waits for the user, the first of it first.
    proposals: Vec<Proposal>,
}

/// An edit that an agent wants to make.
struct Proposal {
    /// The call that is answered.
    call: u64,
    /// What the agent calls it.
    tab: String,
    path: PathBuf,
    /// The whole file as it would be.
    text: Arc<str>,
}

impl Claude {
    pub fn connected(&self) -> bool {
        self.connected
    }

    fn ide(&self) -> Option<&Ide> {
        self.local.as_ref().map(|l| &l.ide)
    }

    /// What an agent that is started here finds the window by.
    pub fn env(&self) -> Vec<(String, String)> {
        let port = self.ide().map(|ide| ("CLAUDE_CODE_SSE_PORT".to_owned(), ide.port().to_string()));
        port.into_iter().chain([("ENABLE_IDE_INTEGRATION".to_owned(), "true".to_owned())]).collect()
    }

    pub fn set_workspace(&self, folders: &[PathBuf]) {
        if let Some(ide) = self.ide() {
            ide.set_workspace(folders.iter().map(|f| f.to_string_lossy().into_owned()).collect());
        }
    }

    pub fn set_selected(&mut self, selected: Selected) {
        self.selected = Some((selected, Instant::now() + RESTS));
    }

    /// Name these files, or these lines (from 0), to the agent that is process `pid`. `false`: it
    /// isn't connected.
    pub fn mention(&self, pid: u32, paths: &[PathBuf], lines: Option<(u32, u32)>) -> bool {
        let Some(ide) = self.ide().filter(|ide| ide.has_client(pid.into())) else { return false };
        for path in paths {
            let mut params = json!({ "filePath": path.to_string_lossy() });
            if let Some((from, to)) = lines {
                (params["lineStart"], params["lineEnd"]) = (from.into(), to.into());
            }
            ide.at_mentioned(params, Some(pid.into()));
        }
        true
    }

    pub fn saved(&mut self, path: &Path) {
        self.save_ended(path, Ok(()));
    }

    pub fn not_saved(&mut self, path: Option<&Path>, why: &str) {
        if let Some(path) = path {
            self.save_ended(path, Err(why));
        }
    }

    fn save_ended(&mut self, saved: &Path, result: Result<(), &str>) {
        for (ask, path, _) in self.saves.extract_if(.., |(_, path, _)| same(saved, path)) {
            ask.answer(Ok(match result {
                Ok(()) => json!({ "success": true, "filePath": path, "saved": true, "message": "Saved" }),
                Err(why) => json!({ "success": false, "filePath": path, "saved": false, "message": why }),
            }));
        }
    }

    fn decided(&self, call: u64, texts: &[&str]) {
        if let Some(ide) = self.ide() {
            ide.diff_done(call, texts.iter().map(|t| json!({ "type": "text", "text": t })).collect());
        }
    }
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

fn uri(path: &Path) -> String {
    ed_lsp::uri::of(path)
}

/// As Claude Code takes it.
fn selection(s: &Selected) -> Json {
    let place = |(line, character): (u32, u32)| json!({ "line": line, "character": character });
    json!({
        "filePath": s.path,
        "fileUrl": uri(&s.path),
        "text": s.text.as_deref().unwrap_or_default(),
        "selection": { "start": place(s.start), "end": place(s.end), "isEmpty": s.text.is_none() },
    })
}

fn problem(problem: &Problem) -> Json {
    let d = &problem.is;
    let place = |p: Pos, character: u32| json!({ "line": p.line, "character": character });
    let severity = match d.severity {
        Severity::Error => "Error",
        Severity::Warning => "Warning",
        Severity::Info => "Information",
        Severity::Hint => "Hint",
    };
    let some = |s: &str| if s.is_empty() { Json::Null } else { s.into() };
    json!({ "message": d.message, "severity": severity, "source": some(&d.source), "code": some(&d.code), "range": { "start": place(d.start, problem.utf16.0), "end": place(d.end, problem.utf16.1) } })
}

/// Where `text` starts in the file.
fn find(path: &Path, text: &str) -> Option<Pos> {
    let file = std::fs::read_to_string(path).ok()?;
    let before = &file[..file.find(text).filter(|_| !text.is_empty())?];
    let line = before.matches('\n').count();
    Some(Pos::new(line as u32, (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32))
}

impl Window {
    /// Serve the link while there is an agent panel.
    pub(super) fn offer_claude(&mut self, ctx: &egui::Context) {
        if !self.config.agent.enabled {
            self.claude = Claude::default();
        } else if self.claude.local.is_none() {
            match ide::serve("Eshvi", Vec::new(), self.folders.claude_ide(), super::repaint(ctx)) {
                Ok(local) => self.claude.local = Some(local),
                Err(e) => log::warn!("Claude Code can't connect: {e}"),
            }
            self.tell_folders();
        }
        self.agents.panel.env = self.claude.env();
    }

    /// Do what the agents ask for, and tell them what is selected.
    pub(super) fn follow_claude(&mut self, ctx: &egui::Context) {
        let asks: Vec<Ask> = self.claude.local.iter().flat_map(|l| l.asks.try_iter()).collect();
        for ask in asks {
            self.answer_agent(ctx, ask);
        }
        let connected = self.claude.ide().is_some_and(Ide::connected);
        if connected != self.claude.connected {
            self.claude.connected = connected;
            self.send(Command::FollowSelection(connected));
        }
        let now = Instant::now();
        if let Some((selected, at)) = self.claude.selected.take() {
            match at.checked_duration_since(now) {
                Some(left) if !left.is_zero() => {
                    self.claude.selected = Some((selected, at));
                    ctx.request_repaint_after(left);
                }
                _ => {
                    if let Some(ide) = self.claude.ide() {
                        ide.selection_changed(selection(&selected));
                    }
                }
            }
        }
        for (ask, path, _) in self.claude.saves.extract_if(.., |(.., until)| *until <= now) {
            ask.answer(Ok(json!({ "success": false, "filePath": path, "saved": false, "message": "It wasn't saved" })));
        }
        if let Some(left) = self.claude.saves.iter().map(|(.., until)| *until - now).min() {
            ctx.request_repaint_after(left);
        }
    }

    fn answer_agent(&mut self, ctx: &egui::Context, ask: Ask) {
        let args = ask.args.clone();
        let named = args["filePath"].as_str().map(PathBuf::from).unwrap_or_default();
        let tab = self.tabs.iter().find(|t| t.path.as_deref().is_some_and(|p| same(p, &named)));
        let not_open = || json!({ "success": false, "message": format!("Document not open: {}", named.display()) });
        let answer = match ask.what {
            "diagnostics" => match args["uri"].as_str().filter(|u| !u.is_empty()) {
                Some(uri) => {
                    let path = ed_lsp::uri::path(uri).unwrap_or_default();
                    let of = self.claude.problems.iter().find(|(p, _)| same(p, &path)).map_or(&[][..], |(_, of)| of);
                    json!([{ "uri": uri, "diagnostics": of.iter().map(problem).collect::<Vec<_>>() }])
                }
                None => self.claude.problems.iter().filter(|(_, of)| !of.is_empty()).map(|(path, of)| json!({ "uri": uri(path), "diagnostics": of.iter().map(problem).collect::<Vec<_>>() })).collect(),
            },
            "open_editors" => {
                let active = self.active().map(|v| v.file);
                let tabs = self.tabs.iter().filter_map(|t| {
                    let path = t.path.as_deref()?;
                    Some(json!({
                        "uri": uri(path),
                        "isActive": Some(t.file) == active,
                        "label": path.file_name().unwrap_or_default().to_string_lossy(),
                        "languageId": t.language.as_deref().unwrap_or("plaintext"),
                        "isDirty": t.modified,
                    }))
                });
                json!({ "tabs": tabs.collect::<Vec<_>>() })
            }
            "document_dirty" => tab.map_or_else(not_open, |t| json!({ "success": true, "filePath": named, "isDirty": t.modified, "isUntitled": false })),
            "save_document" => match tab {
                Some(t) => {
                    self.send(Command::Save(t.file));
                    self.claude.saves.push((ask, named, Instant::now() + SAVES));
                    return;
                }
                None => not_open(),
            },
            "open_file" => {
                let there = named.is_file();
                if there {
                    let at = args["startText"].as_str().and_then(|text| find(&named, text));
                    self.open_file(named.clone(), at);
                }
                json!({ "success": there, "filePath": named })
            }
            "open_diff" => {
                self.propose(ctx, &args);
                json!(true)
            }
            "close_diff" => json!(self.withdraw(ctx, |p| Some(p.tab.as_str()) == args.as_str())),
            "close_all_diffs" => json!(self.withdraw(ctx, |_| true)),
            what => return ask.answer(Err(format!("{what}: not in Eshvi"))),
        };
        ask.answer(Ok(answer));
    }

    // Edits that wait for the user.

    fn propose(&mut self, ctx: &egui::Context, args: &Json) {
        let text = |name: &str| args[name].as_str().unwrap_or_default();
        let tab = args["tab_name"].as_str().unwrap_or("diff").to_owned();
        // (Another one of that name takes its place.)
        while let Some(old) = self.claude.proposals.iter().find(|p| p.tab == tab).map(|p| p.call) {
            self.claude.decided(old, &["DIFF_REJECTED", &tab]);
            self.forget(old);
        }
        let path = [text("new_file_path"), text("old_file_path")].into_iter().find(|p| !p.is_empty()).unwrap_or_default().into();
        let call = args["call_id"].as_u64().unwrap_or_default();
        let proposal = Proposal { call, tab, path, text: text("new_file_contents").into() };
        let name = proposal.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.claude.proposals.push(proposal);
        // (Who types in the text goes on with that. And there is one at a time.)
        let busy = self.focus == Focus::Editor || self.typing_in_diff() || self.diff.as_ref().is_some_and(|d| d.proposal.is_some());
        if busy {
            self.editor.push_message("wmsg", &format!("The agent wants to change {name}: {TO_ANSWER}"));
        } else {
            self.show_proposal(ctx, call);
        }
    }

    /// `:AgentDiff`: what waits, with the keyboard.
    pub(super) fn show_proposals(&mut self, ctx: &egui::Context) {
        let Some(first) = self.claude.proposals.first().map(|p| p.call) else {
            return self.editor.push_message("wmsg", "No agent waits for an answer about an edit");
        };
        let shown = self.diff.as_ref().and_then(|d| d.proposal);
        if shown.is_none() {
            self.show_proposal(ctx, first);
        }
        self.set_focus(Focus::Diff);
    }

    /// The keyboard stays where it is.
    fn show_proposal(&mut self, ctx: &egui::Context, call: u64) {
        let Some(p) = self.claude.proposals.iter().find(|p| p.call == call) else { return };
        let folders = self.explorer.folders();
        let top = folders.iter().map(|(_, dir)| dir.as_path()).filter(|dir| p.path.starts_with(dir)).max_by_key(|dir| dir.as_os_str().len());
        let top = top.or(p.path.parent()).unwrap_or(Path::new("/")).to_owned();
        let file = FileSpec {
            path: p.path.strip_prefix(&top).unwrap_or(&p.path).to_string_lossy().into_owned(),
            old_path: None,
            status: if p.path.exists() { Status::Modified } else { Status::Added },
            left: Side::Disk,
            right: Side::Text(p.text.clone()),
        };
        let request = Request { top, compared: "The agent wants to change".into(), files: Files::List(vec![file]), focus: None, mode: Mode::Proposal };
        let focus = self.focus;
        self.open_diff(ctx, request);
        if let Some(diff) = &mut self.diff {
            diff.proposal = Some(call);
        }
        if !matches!(focus, Focus::Editor | Focus::Diff) {
            self.diff_opened = false;
            self.set_focus(focus);
        }
    }

    /// The view goes, but what it showed still waits.
    pub(super) fn leave_proposal(&mut self) {
        let Some(call) = self.diff.as_mut().and_then(|d| d.proposal.take()) else { return };
        if self.claude.proposals.iter().any(|p| p.call == call) {
            self.editor.push_message("wmsg", &format!("The agent still waits for an answer about its edit: {TO_ANSWER}"));
        }
    }

    /// Not any more, and the view of it goes.
    fn forget(&mut self, call: u64) {
        self.claude.proposals.retain(|p| p.call != call);
        if self.diff.as_ref().is_some_and(|d| d.proposal == Some(call)) {
            self.close_diff();
        }
    }

    /// The agents don't ask about these any more. How many there were.
    fn withdraw(&mut self, ctx: &egui::Context, which: impl Fn(&Proposal) -> bool) -> usize {
        let calls: Vec<u64> = self.claude.proposals.iter().filter(|p| which(p)).map(|p| p.call).collect();
        let shown = self.diff.as_ref().and_then(|d| d.proposal);
        for call in &calls {
            self.claude.decided(*call, &["TAB_CLOSED"]);
            self.forget(*call);
        }
        if shown.is_some_and(|s| calls.contains(&s)) {
            self.next_proposal(ctx);
        }
        calls.len()
    }

    /// After an answer: the next one that waits.
    fn next_proposal(&mut self, ctx: &egui::Context) {
        if let Some(next) = self.claude.proposals.first().map(|p| p.call) {
            self.show_proposal(ctx, next);
        }
    }

    /// Some lines of what is proposed become others. Whether the view is of a proposal.
    pub(super) fn change_proposal(&mut self, edit: &Edit) -> bool {
        let Some(diff) = &mut self.diff else { return false };
        let Some(call) = diff.proposal else { return false };
        let Some(p) = self.claude.proposals.iter_mut().find(|p| p.call == call) else { return true };
        if let Edit::Revert { path, start, expect, put } = edit {
            match reverted(&p.text, *start, expect, put) {
                Some(text) => {
                    p.text = text.into();
                    diff.view.propose(path, p.text.clone());
                }
                None => diff.view.cancel_edit(),
            }
        }
        true
    }

    /// What the user did in the view of a proposal. Whether it is one.
    pub(super) fn edit_proposal(&mut self, ctx: &egui::Context, edit: &Edit) -> bool {
        let Some(call) = self.diff.as_ref().and_then(|d| d.proposal) else { return false };
        let Some(p) = self.claude.proposals.iter_mut().find(|p| p.call == call) else { return true };
        match edit {
            Edit::Revert { .. } => return self.change_proposal(edit),
            Edit::Accept { .. } => {
                let (path, text) = (p.path.clone(), p.text.clone());
                let name = path.to_string_lossy().into_owned();
                if self.would_lose(Path::new("/"), std::iter::once(&name)) {
                    return true;
                }
                let folder = path.parent().map_or(Ok(()), std::fs::create_dir_all);
                if let Err(e) = folder.and_then(|()| std::fs::write(&path, text.as_bytes())) {
                    self.complain(&format!("{name} can't be written: {e}"));
                    return true;
                }
                self.claude.decided(call, &["FILE_SAVED", &text]);
                self.send(Command::CheckFiles);
                self.scm.again = true;
                self.answered(ctx, call);
            }
            Edit::Reject { .. } => self.reject_proposal(ctx),
            _ => {}
        }
        true
    }

    /// The view was closed by the user. Whether it was a proposal's.
    pub(super) fn reject_proposal(&mut self, ctx: &egui::Context) {
        let Some(call) = self.diff.as_ref().and_then(|d| d.proposal) else { return };
        let tab = self.claude.proposals.iter().find(|p| p.call == call).map(|p| p.tab.clone()).unwrap_or_default();
        self.claude.decided(call, &["DIFF_REJECTED", &tab]);
        self.answered(ctx, call);
    }

    /// The next one, or back to the agent.
    fn answered(&mut self, ctx: &egui::Context, call: u64) {
        let had = self.focus == Focus::Diff;
        self.forget(call);
        self.next_proposal(ctx);
        if had && self.diff.is_none() {
            if let Some(id) = self.agents.panel.tabs.current.filter(|_| self.agents.panel.shown) {
                self.set_focus(Focus::Agent(id));
            }
        }
    }
}
