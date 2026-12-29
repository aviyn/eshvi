//! The agent panel: Claude Code and other coding agents in a column at the right, and what they
//! changed. What it holds and how it is drawn is `ui::agent_panel`, as in Eshvi-n. Here is what
//! its keys, clicks and commands do.

use std::path::{Path, PathBuf};

use ed_proto::Command;
use egui::{Event, PointerButton, Pos2};
use ui::agent_panel::{maximized_after, tools, AgentLook, AgentPanel, AgentTab, Choice, Maximize, Press, Tool};
use ui::agent_strip::ChangesChip;
use ui::changes::{Changes, Done, Include};
use ui::changes_popup;
use ui::decorations::DecoColors;
use ui::diff_view::reverted;
use ui::focus::Focus;
use ui::renderer::{EguiGridRenderer, GridRenderer};
use ui::scrollbar;
use ui::style::Chrome;

use super::Window;
use crate::config;

const OFF: &str = "The agent panel is off: enabled = true below [agent] in config.toml turns it on";

/// The panel, and what the window has with it.
pub struct Agents {
    pub panel: AgentPanel,
    /// What the agents changed.
    pub changes: Changes,
    /// The scroll bar of the agent that was drawn in this frame.
    pub bars: Vec<scrollbar::Target>,
}

impl Agents {
    pub fn new(config: &config::Agent, wake: impl Fn() + Send + 'static) -> Self {
        Self { panel: AgentPanel::new(tools(&config.command, &config.commands)), changes: Changes::new(wake), bars: Vec::new() }
    }
}

/// How an agent is told of a file, or of these lines of it (from 0): by its name from the folder
/// that the agent is in, where it is in that.
fn mention(path: &Path, cwd: &Path, lines: Option<(u32, u32)>) -> String {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let full = real(path);
    let name = full.strip_prefix(real(cwd)).ok().filter(|p| !p.as_os_str().is_empty()).unwrap_or(&full).to_string_lossy().into_owned();
    let lines = match lines {
        Some((from, to)) if from == to => format!("#L{}", from + 1),
        Some((from, to)) => format!("#L{}-{}", from + 1, to + 1),
        None => String::new(),
    };
    if name.contains(char::is_whitespace) { format!("@\"{name}{lines}\" ") } else { format!("@{name}{lines} ") }
}

impl Window {
    /// The panel fills everything right of the side bar.
    pub(super) fn agent_maximized(&self) -> bool {
        self.config.agent.enabled && self.agents.panel.fills()
    }

    /// The text is needed (a file opened, a diff, ⌃h): the panel goes back to its column, and
    /// the keyboard to the text when the panel had it.
    pub(super) fn reveal_text(&mut self) {
        if self.agents.panel.maximized {
            self.agents.panel.maximize_event(Maximize::EditorNeeded);
            if self.focus.in_agent() {
                self.set_focus(Focus::Editor);
            }
        }
    }

    /// Whether there is a panel. If not, that is said.
    fn has_agents(&mut self) -> bool {
        if !self.config.agent.enabled {
            self.editor.push_message("wmsg", OFF);
        }
        self.config.agent.enabled
    }

    // Commands.

    /// `:Agent`, ⌥⌘B: the panel with its last agent, or a new one. Again, and it is hidden.
    pub(super) fn toggle_agents(&mut self, ctx: &egui::Context) {
        if !self.has_agents() {
            return;
        }
        if self.agents.panel.shown {
            self.hide_agents();
        } else {
            self.show_agents(ctx);
        }
    }

    /// Show the panel, with the keyboard.
    fn show_agents(&mut self, ctx: &egui::Context) {
        match self.agents.panel.tabs.current {
            Some(id) => self.select_agent(id),
            None => {
                let tool = self.agents.panel.tools[0].clone();
                self.start_agent(ctx, &tool, &[]);
            }
        }
    }

    pub(super) fn hide_agents(&mut self) {
        self.agents.panel.hide();
        self.agents.changes.popup = false;
        if self.focus.in_agent() {
            self.set_focus(Focus::Editor);
        }
    }

    /// `:AgentMaximize`, ⇧⌥⌘B.
    pub(super) fn maximize_agents(&mut self, ctx: &egui::Context) {
        if !self.has_agents() {
            return;
        }
        if maximized_after(self.agents.panel.maximized, Maximize::Toggle) {
            self.show_agents(ctx);
        }
        // (None could be started: there is nothing to make large.)
        if self.agents.panel.on_screen() {
            self.agents.panel.maximize_event(Maximize::Toggle);
        }
    }

    /// `:AgentNew`, "+": an agent more. With several to choose from, a menu, at `at`.
    pub(super) fn new_agent(&mut self, ctx: &egui::Context, at: Option<Pos2>) {
        if !self.has_agents() {
            return;
        }
        if self.agents.panel.tools.len() > 1 && self.agents.panel.shown {
            self.agents.panel.choose(ctx, at);
        } else {
            let tool = self.agents.panel.tools[0].clone();
            self.start_agent(ctx, &tool, &[]);
        }
    }

    /// Claude Code's own list of conversations.
    fn resume_agent(&mut self, ctx: &egui::Context) {
        let tool = self.agents.panel.tools[0].clone();
        self.start_agent(ctx, &tool, &["--resume".to_owned()]);
    }

    /// Start an agent in the explorer's folder, with the keyboard; why not, if it doesn't start.
    fn start_agent(&mut self, ctx: &egui::Context, tool: &Tool, extra: &[String]) {
        if let Some((id, tab)) = self.launch_agent(ctx, tool, extra, self.terminal_folder()) {
            self.agents.panel.add(id, tab);
            self.select_agent(id);
        }
    }

    pub(super) fn launch_agent(&mut self, ctx: &egui::Context, tool: &Tool, extra: &[String], cwd: PathBuf) -> Option<(u64, AgentTab)> {
        let shell = term::shell_argv(self.config.terminal.shell.as_deref(), &self.config.terminal.shell_args);
        let others: Vec<PathBuf> = self.explorer.folders().into_iter().map(|(_, dir)| dir).collect();
        let status = self.folders.agents();
        // (So that it doesn't offer windows that are gone.)
        ide::remove_stale_locks(&self.folders.claude_ide());
        let panel = &mut self.agents.panel;
        let mut start = panel.prepare(ctx, &status, tool, extra, cwd, &others, shell, self.config.agent.width);
        start.env.push(self.seat.env());
        match super::bottom_panel::spawn(&self.config.terminal, ctx, start.argv.clone(), start.cwd.clone(), start.env.clone(), start.size, None) {
            Ok(terminal) => Some(panel.started(terminal, tool, start, None)),
            Err(e) => {
                let why = start.why_not(&e);
                self.complain(&format!("The agent can't be started: {why}. [terminal] shell in config.toml can have its full path"));
                None
            }
        }
    }

    /// Show this agent, with the keyboard.
    fn select_agent(&mut self, id: u64) {
        self.agents.panel.tabs.select(id);
        self.agents.panel.shown = true;
        self.set_focus(Focus::Agent(id));
    }

    /// End an agent. With none left the panel goes.
    fn close_agent(&mut self, id: u64) {
        let had = self.focus == Focus::Agent(id);
        let left = self.agents.panel.remove(id);
        match self.agents.panel.tabs.current {
            Some(next) if left && had => self.set_focus(Focus::Agent(next)),
            _ if left => {}
            _ => self.hide_agents(),
        }
    }

    /// `:AgentSend`, ⌥⌘K: name the file that shows, or what is selected in it, in the agent's
    /// prompt.
    pub(super) fn send_active(&mut self, lines: Option<(u32, u32)>) {
        if !self.has_agents() {
            return;
        }
        let selected = || {
            let cursor = self.active()?.cursors.first()?;
            let anchor = cursor.selection.as_ref()?.anchor;
            Some((anchor.line.min(cursor.pos.line), anchor.line.max(cursor.pos.line)))
        };
        let lines = lines.or_else(selected);
        let (path, modified) = self.active_tab().map_or((None, false), |t| (t.path.clone(), t.modified));
        match path {
            Some(path) => {
                if modified {
                    self.editor.push_message("wmsg", "The file isn't saved: the agent sees what is on disk");
                }
                self.send_to_agent(&[path], lines);
            }
            None => self.editor.push_message("wmsg", "The file has no name yet, so the agent can't look at it"),
        }
    }

    /// Name these in the prompt of the agent that shows, which gets the keyboard.
    pub(super) fn send_to_agent(&mut self, paths: &[PathBuf], lines: Option<(u32, u32)>) {
        let panel = &mut self.agents.panel;
        let runs = |t: &&AgentTab| !t.exited;
        let Some((id, tab)) = panel.tabs.current.and_then(|id| Some((id, panel.data.get(&id).filter(runs)?))) else {
            return self.editor.push_message("wmsg", "No agent runs: :Agent starts one");
        };
        // (Claude Code that is connected is told so, and shows it its own way.)
        let connected = panel.shown_process().is_some_and(|(pid, _)| self.claude.mention(pid, paths, lines));
        let text: String = paths.iter().map(|p| mention(p, &tab.cwd, lines)).collect();
        if let Some(view) = panel.views.get_mut(&id).filter(|_| !connected) {
            view.paste(&text);
        }
        self.select_agent(id);
    }

    // Time.

    /// Hear of the agents, and of what they changed. `disk`: files changed.
    pub(super) fn follow_agents(&mut self, ctx: &egui::Context, disk: bool) {
        if !self.config.agent.enabled {
            return;
        }
        let ticked = self.agents.panel.tick(ctx);
        for id in ticked.done {
            self.close_agent(id);
        }
        let Agents { panel, changes, .. } = &mut self.agents;
        changes.on_agents(&panel.for_changes());
        if ticked.reports {
            changes.hooks_wrote();
        }
        if disk {
            changes.refresh();
        }
        for done in self.agents.changes.poll() {
            match done {
                Done::Rejected => self.files_put_back(),
                Done::Failed(why) => self.complain(&why),
                Done::Note(note) => self.editor.push_message("wmsg", &note),
            }
        }
    }

    /// Files were written here, but not by the engine.
    fn files_put_back(&mut self) {
        self.send(Command::CheckFiles);
        self.scm.again = true;
    }

    /// Put a change of the agents' back in a file, as the diff view asks.
    pub(super) fn revert_in(&mut self, top: &Path, path: &str, start: usize, (expect, put): (&[String], &[String])) {
        let full = top.join(path);
        // (Changes that aren't saved would be in its way.)
        let done = if self.would_lose(top, std::iter::once(&path.to_owned())) { None } else { Some(revert(&full, start, expect, put)) };
        let Some(diff) = &mut self.diff else { return };
        match done {
            Some(Ok(())) => {
                // (It is what the user wants, as a file that they save is.)
                self.agents.changes.saved(&full);
                // One that the agents made, with nothing left in it, goes.
                self.agents.changes.remove_if_emptied(&full);
                self.agents.changes.refresh();
                diff.view.refresh(Some(path));
                self.files_put_back();
            }
            wrong => {
                diff.view.cancel_edit();
                if let Some(Err(why)) = wrong {
                    self.complain(&format!("{path} is as it was: {why}"));
                }
            }
        }
    }

    // Drawing.

    /// The panel at the right of what is left of the window, if it shows.
    pub(super) fn show_agent_panel(&mut self, ui: &mut egui::Ui) {
        self.agents.bars.clear();
        if !self.config.agent.enabled {
            self.agents.panel.hide();
        }
        let ctx = ui.ctx().clone();
        let grab = ctx.global_style().interaction.resize_grab_radius_side;
        if let Some(rect) = self.agents.panel.rect.filter(|_| self.agents.panel.shown) {
            let presses: Vec<(Pos2, PointerButton)> = ctx.input(|i| {
                let press = |e: &Event| if let Event::PointerButton { pos, button, pressed: true, .. } = e { Some((*pos, *button)) } else { None };
                i.events.iter().filter_map(press).collect()
            });
            for (pos, button) in presses {
                let edge = pos.x < rect.min.x + grab && !self.agents.panel.maximized;
                if rect.contains(pos) && !edge && !self.scrollbars.dragging() && !super::popup_at(&ctx, pos) {
                    self.press_in_agents(&ctx, pos, button);
                }
            }
        }
        // (What is over it has the mouse.)
        let covered = if ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| super::popup_at(&ctx, p)) { vec![egui::Rect::EVERYTHING] } else { Vec::new() };
        let chrome = Chrome::from_editor(&self.editor);
        let deco = DecoColors::from_editor(&self.editor);
        let fonts = self.fonts.agent.as_deref().unwrap_or_else(|| self.fonts.terminal());
        let look = AgentLook {
            chrome: &chrome,
            font: self.panel_font(false),
            strip_height: self.strip_height(),
            warning: deco.warning,
            changes: ChangesChip::of(&self.agents.changes, &deco),
            terminal: self.terminal_look(fonts, &chrome),
            columns: self.config.agent.width,
            agent_cell: EguiGridRenderer::measure(&ctx, fonts, 0.0).width,
            editor_cell: self.renderer.metrics().width,
            focus: if self.focused { self.focus } else { Focus::Editor },
            keys: self.terminals_have_keys(&ctx),
            hold_size: self.bottom.panel.resize.is_some() || ctx.dragged_id().is_some(),
            bar_drag: self.scrollbars.dragging(),
            covered: &covered,
        };
        let out = self.agents.panel.show(ui, &look, &mut self.icons);
        self.agents.bars = out.bars;
        if let Some(id) = out.pressed {
            self.set_focus(Focus::Agent(id));
        }
        if let Some((target, dir)) = out.link {
            self.open_link(&ctx, target, dir.as_deref());
        }
        match out.chosen {
            Some(Choice::Tool(i)) => {
                let tool = self.agents.panel.tools[i].clone();
                self.start_agent(&ctx, &tool, &[]);
            }
            Some(Choice::Resume) => self.resume_agent(&ctx),
            None => {}
        }
    }

    fn press_in_agents(&mut self, ctx: &egui::Context, pos: Pos2, button: PointerButton) {
        match self.agents.panel.press(pos, button) {
            Some(Press::Close(id)) => self.close_agent(id),
            Some(Press::Select(id)) => self.select_agent(id),
            Some(Press::Changes) if self.agents.changes.popup => self.agents.changes.popup = false,
            Some(Press::Changes) => self.agents.changes.open(),
            Some(Press::New(at)) => self.new_agent(ctx, at),
            Some(Press::Resume) => self.resume_agent(ctx),
            Some(Press::Maximize) => self.maximize_agents(ctx),
            Some(Press::Hide) => self.hide_agents(),
            None => {}
        }
    }

    /// What the agents changed, below the panel's strip.
    pub(super) fn show_changes(&mut self, ctx: &egui::Context) {
        let Some(strip) = self.agents.panel.strip.filter(|_| self.agents.changes.popup) else {
            self.agents.changes.popup = false;
            return;
        };
        let current = self.agents.panel.tabs.current;
        let changes = &mut self.agents.changes;
        let (rect, action) = changes_popup::show(ctx, &self.editor, changes, current, strip, self.explorer.font_size);
        // (A click elsewhere closes it. The strip's own button does that itself.)
        let away = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.latest_pos()).flatten()).is_some_and(|p| !rect.contains(p) && !strip.contains(p));
        if away {
            changes.popup = false;
        }
        use changes_popup::Action;
        let request = match action {
            // (That is there when all are in one place.)
            Some(Action::ReviewAll) => changes.sections(current).first().and_then(|s| changes.request(&s.top, Include::All)),
            Some(Action::ReviewSection(top, paths)) => changes.request(&top, Include::Files(&paths)),
            Some(Action::Diff(top, path)) => changes.request(&top, Include::File(&path)),
            Some(Action::AcceptSection(top, paths)) => {
                changes.accept(&top, &paths);
                changes.popup = !changes.is_empty();
                None
            }
            Some(Action::AcceptAll) => {
                changes.accept_all();
                None
            }
            Some(Action::Accept(top, path)) => {
                changes.accept(&top, &[path]);
                None
            }
            Some(Action::Reject(top, path)) => {
                let place = Some((top.clone(), path.clone()));
                if changes.confirm_reject != place {
                    changes.confirm_reject = place;
                } else if self.would_lose(&top, std::iter::once(&path)) {
                    self.agents.changes.confirm_reject = None;
                } else {
                    self.agents.changes.reject(&top, &path);
                }
                None
            }
            None => None,
        };
        if let Some(request) = request {
            self.agents.changes.popup = false;
            self.open_diff(ctx, request);
        }
    }
}

/// Write the file with these lines put back.
fn revert(path: &Path, start: usize, expect: &[String], put: &[String]) -> Result<(), String> {
    let text = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| "it isn't UTF-8")?,
        // (The agents deleted it: all of it comes back.)
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && expect.is_empty() => String::new(),
        Err(e) => return Err(e.to_string()),
    };
    let text = reverted(&text, start, expect, put).ok_or("it changed meanwhile: look again")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    // (Into the same file, which keeps its mode and what links to it.)
    std::fs::write(path, text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_from_the_agents_folder() {
        let cwd = Path::new("/no/such/work");
        assert_eq!(mention(&cwd.join("src/a.rs"), cwd, None), "@src/a.rs ");
        assert_eq!(mention(&cwd.join("src/a.rs"), cwd, Some((4, 6))), "@src/a.rs#L5-7 ");
        assert_eq!(mention(&cwd.join("a b.txt"), cwd, Some((0, 0))), "@\"a b.txt#L1\" ");
        assert_eq!(mention(Path::new("/no/such/else.rs"), cwd, None), "@/no/such/else.rs ");
        assert_eq!(mention(cwd, cwd, None), "@/no/such/work ");
    }
}
