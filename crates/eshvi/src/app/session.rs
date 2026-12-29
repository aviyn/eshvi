//! A window on a folder comes back as it was left: its files and splits, the side bar, the bottom
//! panel with its terminals, and the agents in their conversations. That is a file for each
//! folder, written a moment after something changed. One that was started with files is only for
//! those: it neither takes that up nor changes it. Nor does a second window on the folder.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_proto::{Arrangement, Command};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use ui::agent_panel::{has_hooks, without_continue, AgentTab};
use ui::agent_status::Conversation;
use ui::bottom_panel::View;
use ui::focus::Focus;
use ui::side_bar::SideView;
use ui::state_file::write_atomic;

use super::Window;
use crate::folders::Folders;

/// How often it is looked at whether there is something to write.
const EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Session {
    folder: PathBuf,
    text: Arrangement,
    /// The splits that show a page of Markdown, by their place among all, and whether that is
    /// one beside its text.
    pages: Vec<(usize, bool)>,
    side: Side,
    panel: Panel,
    /// `None`: there was no agent panel.
    agents: Option<Agents>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Side {
    shown: bool,
    width: f32,
    view: Bar,
    expanded: Vec<PathBuf>,
    /// The folders that were added to the window's own.
    folders: Vec<PathBuf>,
    /// Those whose sections are closed.
    closed: Vec<PathBuf>,
    /// The Outline is folded.
    no_outline: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Bar {
    Git,
    #[default]
    #[serde(other)]
    Explorer,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Panel {
    shown: bool,
    height: f32,
    view: Below,
    /// The folders that the terminals were in. (Their last lines are in a file of their own.)
    terminals: Vec<PathBuf>,
    current: Option<usize>,
    split: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Below {
    Terminals,
    Git,
    #[default]
    #[serde(other)]
    Problems,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Agents {
    shown: bool,
    width: f32,
    tabs: Vec<Agent>,
    current: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Agent {
    tool: String,
    cwd: PathBuf,
    conversation: String,
    transcript: PathBuf,
}

/// What the window has of it.
#[derive(Default)]
pub struct Keeper {
    /// The window was started with files.
    off: bool,
    /// Where it is kept, if it is.
    place: Option<Place>,
    /// The files and splits, as the engine said last.
    pub text: Arrangement,
    looked: Option<Instant>,
}

impl Keeper {
    pub fn new(off: bool) -> Self {
        Self { off, ..Self::default() }
    }
}

struct Place {
    file: PathBuf,
    terminals: PathBuf,
    /// No other window has it as long as this one does.
    _lock: File,
    written: Option<(Session, Vec<Arc<str>>)>,
}

impl Place {
    fn write(&mut self, now: (Session, Vec<Arc<str>>)) -> std::io::Result<()> {
        let old = self.written.as_ref();
        if old.is_none_or(|(_, texts)| *texts != now.1) {
            if now.1.iter().all(|t| t.is_empty()) {
                match std::fs::remove_file(&self.terminals) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            } else {
                private_folder(self.terminals.parent().expect("it is in a folder"))?;
                write_atomic(&self.terminals, &serde_json::to_string(&now.1.iter().map(|t| &**t).collect::<Vec<&str>>())?)?;
            }
        }
        if old.is_none_or(|(session, _)| *session != now.0) {
            write_atomic(&self.file, &serde_json::to_string_pretty(&now.0)?)?;
        }
        self.written = Some(now);
        Ok(())
    }
}

/// Make a folder that only the user can look into, and that no backup has: what terminals showed
/// can be anything.
fn private_folder(dir: &Path) -> std::io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut new = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut new, 0o700);
    new.create(dir)?;
    #[cfg(all(target_os = "macos", not(test)))]
    {
        let dir = dir.to_owned();
        std::thread::spawn(move || drop(std::process::Command::new("tmutil").arg("addexclusion").arg(dir).output()));
    }
    Ok(())
}

/// The file's name for this folder: one that people recognize, and that no other folder has.
fn name_of(folder: &Path) -> String {
    let hash = sha2::Sha256::digest(folder.as_os_str().as_encoded_bytes());
    let hash: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    let name: String = folder.file_name().unwrap_or_default().to_string_lossy().chars().take(60).collect();
    format!("{name}-{hash}")
}

fn read(file: &Path) -> Result<Option<Session>, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// The folders that were open, the last one first, as long as they are there.
pub fn recent(folders: &Folders) -> impl Iterator<Item = PathBuf> {
    let files = std::fs::read_dir(folders.sessions()).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json"));
    let mut files: Vec<_> = files.filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    files.sort_by(|a, b| b.cmp(a));
    files.into_iter().filter_map(|(_, file)| read(&file).ok()?.map(|s| s.folder)).filter(|f| f.is_dir())
}

impl Window {
    /// The window's folder is another one now: keep this from here on, after what there was in
    /// it, if there is nothing in the window yet.
    pub(super) fn take_up_session(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.folder.clone().filter(|f| f.parent().is_some() && f != self.folders.home()) else { return };
        if self.session.off || !self.config.session.auto {
            return;
        }
        let dir = self.folders.sessions();
        let name = name_of(&folder);
        let lock = std::fs::create_dir_all(&dir).and_then(|()| File::create(dir.join(format!("{name}.lock"))));
        let lock = match lock.map(|lock| lock.try_lock().map(|()| lock)) {
            Ok(Ok(lock)) => lock,
            // (Another window has it.)
            Ok(Err(std::fs::TryLockError::WouldBlock)) => return,
            Ok(Err(std::fs::TryLockError::Error(e))) | Err(e) => return self.cant_keep(&e.to_string()),
        };
        let place = Place { file: dir.join(format!("{name}.json")), terminals: dir.join("terminals").join(format!("{name}.json")), _lock: lock, written: None };
        let was = read(&place.file).unwrap_or_else(|e| {
            self.complain(&format!("What was open here can't be read ({e}): {}", place.file.display()));
            None
        });
        if let Some(was) = was {
            let blank = self.tabs.iter().all(|t| t.path.is_none() && !t.modified) && self.bottom.panel.tabs.tabs.is_empty() && self.agents.panel.tabs.tabs.is_empty();
            if !blank {
                // (What is open is another folder's. This one's stays for when it opens by itself.)
                return;
            }
            let texts = std::fs::read_to_string(&place.terminals).ok().and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok()).unwrap_or_default();
            self.restore(ctx, was, texts);
        }
        self.session.place = Some(place);
        self.send(Command::FollowArrangement);
    }

    fn cant_keep(&mut self, why: &str) {
        self.session.place = None;
        self.complain(&format!("What is open can't be kept for the next time: {why}"));
    }

    /// Write what is different, if it is time for that.
    pub(super) fn follow_session(&mut self, ctx: &egui::Context) {
        if self.session.place.is_none() {
            return;
        }
        let wait = self.session.looked.map_or(EVERY, |at| EVERY.saturating_sub(at.elapsed()));
        if self.session.looked.is_none() {
            // (Not before what was sent to the engine is done.)
            self.session.looked = Some(Instant::now());
        }
        if wait.is_zero() {
            self.keep_session(ctx, false);
        } else {
            ctx.request_repaint_after(wait);
        }
    }

    /// `last`: the window closes, or is to be another folder's.
    pub(super) fn keep_session(&mut self, ctx: &egui::Context, last: bool) {
        if self.session.place.is_none() {
            return;
        }
        self.session.looked = Some(Instant::now());
        if last {
            self.bottom.panel.read_dirs();
        }
        self.bottom.panel.read_texts(ctx, self.config.terminal.restore_scrollback, last);
        let now = self.session_now();
        let place = self.session.place.as_mut().expect("it is there");
        if last {
            // (Also if nothing is different: it is the latest.)
            place.written = None;
        }
        if place.written.as_ref() != Some(&now) {
            if let Err(e) = place.write(now) {
                self.cant_keep(&e.to_string());
            }
        }
        if last {
            self.session = Keeper::new(self.session.off);
        }
    }

    fn session_now(&self) -> (Session, Vec<Arc<str>>) {
        let panel = &self.bottom.panel;
        let (terminals, current, split) = panel.tabs.session();
        let (dirs, texts) = terminals.into_iter().map(|t| (PathBuf::from(t.dir), t.text)).unzip();
        let session = Session {
            folder: self.folder.clone().unwrap_or_default(),
            text: self.session.text.clone(),
            pages: self.pages_now(),
            side: Side {
                shown: self.explorer.visible,
                width: self.side_width.round(),
                view: if self.side == SideView::Git { Bar::Git } else { Bar::Explorer },
                expanded: self.explorer.expanded_dirs(),
                folders: self.explorer.added().to_vec(),
                closed: self.explorer.closed_folders(),
                no_outline: !self.explorer.outline_open,
            },
            panel: Panel {
                shown: panel.shown,
                height: panel.rect.map_or_else(|| panel.height.unwrap_or(0.0), |r| r.height()).round(),
                view: match panel.view {
                    // (Nor is what a build said.)
                    View::Terminals | View::Build => Below::Terminals,
                    View::Git => Below::Git,
                    // (What was found isn't kept.)
                    View::Problems | View::Found => Below::Problems,
                },
                terminals: dirs,
                current,
                split,
            },
            agents: self.config.agent.enabled.then(|| self.agents_now()),
        };
        (session, texts)
    }

    fn agents_now(&self) -> Agents {
        let panel = &self.agents.panel;
        let live: Vec<(u64, &AgentTab)> = panel.tabs.tabs.iter().filter_map(|t| Some((t.id, panel.data.get(&t.id).filter(|d| !d.exited)?))).collect();
        let kept = |tab: &AgentTab| {
            let (conversation, transcript) = tab.conversation.as_ref().map(|c| (c.id.clone(), c.transcript.clone())).unwrap_or_default();
            Agent { tool: tab.tool.name.clone(), cwd: tab.cwd.clone(), conversation, transcript }
        };
        Agents {
            shown: panel.shown,
            // (Not that of a large one.)
            width: panel.rect.filter(|_| !panel.maximized).map(|r| r.width()).or(panel.last_width).unwrap_or(0.0).round(),
            tabs: live.iter().map(|(_, tab)| kept(tab)).collect(),
            current: panel.tabs.current.and_then(|id| live.iter().position(|(l, _)| *l == id)),
        }
    }

    /// Everything as it was, with the keyboard in the text.
    fn restore(&mut self, ctx: &egui::Context, was: Session, texts: Vec<String>) {
        let Session { side, panel, agents, text, pages, .. } = was;
        (self.explorer.visible, self.explorer.outline_open) = (side.shown, !side.no_outline);
        if side.width >= 1.0 {
            self.side_width = side.width.clamp(140.0, 800.0);
            self.force_side_width = true;
        }
        self.side = if side.view == Bar::Git { SideView::Git } else { SideView::Explorer };
        // (Before the agents, which are told of the folders.)
        for gone in self.explorer.restore(side.folders, side.expanded, side.closed, ctx) {
            self.editor.push_message("wmsg", &format!("{} is gone; it is no longer in the window", gone.display()));
        }
        self.tell_folders();
        self.session.text = text.clone();
        self.send(Command::Arrange(text));
        self.pages.back = (!pages.is_empty()).then(|| (pages, Instant::now()));
        self.restore_panel(ctx, panel, texts);
        if let Some(agents) = agents.filter(|_| self.config.agent.enabled) {
            self.restore_agents(ctx, agents);
        }
        self.set_focus(Focus::Editor);
    }

    fn restore_panel(&mut self, ctx: &egui::Context, was: Panel, texts: Vec<String>) {
        let mut texts = texts.into_iter().filter(|_| self.config.terminal.restore_scrollback > 0).collect::<Vec<_>>().into_iter();
        let mut ids = Vec::new();
        for dir in was.terminals {
            let dir = self.or_own_folder(dir);
            ids.push(self.add_terminal(ctx, dir, false, texts.next().unwrap_or_default().into()));
        }
        let id_of = |at: Option<usize>| at.and_then(|i| ids.get(i).copied().flatten());
        let panel = &mut self.bottom.panel;
        panel.tabs.show(id_of(was.current), id_of(was.split));
        panel.view = match was.view {
            Below::Terminals => View::Terminals,
            // (It comes back empty.)
            Below::Git => {
                panel.git_output(ctx, self.config.terminal.scrollback, true);
                View::Git
            }
            Below::Problems => View::Problems,
        };
        if was.height >= 1.0 {
            panel.height = Some(was.height);
        }
        // (With a terminal that couldn't be started there may be nothing in it.)
        panel.shown = was.shown && (was.view != Below::Terminals || !panel.tabs.tabs.is_empty());
    }

    /// Start the agents again in their folders, Claude Code in the conversation that it was in.
    fn restore_agents(&mut self, ctx: &egui::Context, was: Agents) {
        if was.width >= 1.0 {
            (self.agents.panel.last_width, self.agents.panel.force_width) = (Some(was.width), Some(was.width));
        }
        let status = self.folders.agents();
        let mut ids = Vec::new();
        let mut elsewhere = false;
        for kept in was.tabs {
            ids.push(None);
            let Some(tool) = self.agents.panel.tool_named(&kept.tool).cloned() else {
                self.editor.push_message("wmsg", &format!("The agent {} that was open isn't in config.toml any more ([agent.commands])", kept.tool));
                continue;
            };
            // (One in which nothing was said yet has no file, and Claude would only say so.)
            let conversation = Conversation::new(&kept.conversation, &kept.transcript.to_string_lossy()).filter(|c| c.transcript.is_file() && has_hooks(&tool));
            if let Some(c) = &conversation {
                if self.agents.panel.status_files(ctx, &status).is_some_and(|f| f.open_elsewhere(&c.id)) {
                    elsewhere = true;
                    continue;
                }
            }
            let extra: Vec<String> = conversation.iter().flat_map(|c| ["--resume".to_owned(), c.id.clone()]).collect();
            let cwd = self.or_own_folder(kept.cwd);
            // (Without a conversation it is a new one, not the folder's latest, which another tab
            // may be in.)
            let Some((id, mut tab)) = self.launch_agent(ctx, &without_continue(&tool), &extra, cwd) else { continue };
            // (Known already: quitting before Claude says it must not lose it.)
            (tab.tool, tab.conversation) = (tool, conversation);
            self.agents.panel.add(id, tab);
            *ids.last_mut().expect("it was just added") = Some(id);
        }
        if let Some(id) = was.current.and_then(|i| ids.get(i).copied().flatten()) {
            self.agents.panel.tabs.select(id);
        }
        self.agents.panel.shown = was.shown && self.agents.panel.tabs.current.is_some();
        if elsewhere {
            self.editor.push_message("wmsg", "A conversation that is open in another window wasn't opened here too");
        }
    }

    fn or_own_folder(&self, dir: PathBuf) -> PathBuf {
        if dir.is_dir() { dir } else { self.terminal_folder() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_the_same_name_have_their_own() {
        let (a, b) = (name_of(Path::new("/a/work")), name_of(Path::new("/b/work")));
        assert!(a.starts_with("work-") && b.starts_with("work-") && a != b, "{a} {b}");
        assert_eq!((a.len(), &a), (5 + 16, &name_of(Path::new("/a/work"))));
    }

    #[test]
    fn what_a_later_eshvi_wrote_is_read_too() {
        let text = r#"{"folder":"/a","side":{"shown":true,"view":"outline","more":1},"panel":{"view":"debug"},"new":[]}"#;
        let session: Session = serde_json::from_str(text).unwrap();
        assert!(session.side.shown && session.side.view == Bar::Explorer && session.panel.view == Below::Problems);
    }
}
