//! The agent panel: a column on the window's right, full height, with a tab per agent. What it
//! holds and how it is drawn is `ui::agent_panel`; here is what its keys, clicks and commands
//! do. `:EshviAgent` only tells the GUI (`gui_panel` with kind "agent"), as `:EshviPanel` does;
//! Neovim keeps what the IDE connection (`ide.lua`) needs: the shown agent's process and folder,
//! which this pushes to it when they change (`Eshvi.agent_set_shown`).

use std::path::PathBuf;

use nvim_bridge::gui::{AgentSession, AgentTabSession};
use ui::agent_panel::{has_hooks, maximized_after, without_continue, AgentLook, AgentPanel, AgentTab, Choice, Maximize, Press, Tool};
use ui::agent_strip::ChangesChip;

use super::*;
use crate::agent_status::{self, Conversation};
use crate::focus::Focus;
use crate::terminal_view::Look;

/// An agent as a session has it.
fn saved(tab: &AgentTab) -> AgentTabSession {
    AgentTabSession {
        tool: tab.tool.name.clone(),
        cwd: tab.cwd.to_string_lossy().into_owned(),
        conversation: tab.conversation.as_ref().map(|c| c.id.clone()).unwrap_or_default(),
        transcript: tab.conversation.as_ref().map(|c| c.transcript.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

/// The agents that run as a session has them, and the place of the shown one among them.
fn session_of(agents: &AgentPanel) -> (Vec<AgentTabSession>, Option<usize>) {
    let live: Vec<(u64, &AgentTab)> = agents.tabs.tabs.iter().filter_map(|t| Some((t.id, agents.data.get(&t.id).filter(|d| !d.exited)?))).collect();
    let current = agents.tabs.current.and_then(|id| live.iter().position(|(l, _)| *l == id));
    (live.iter().map(|(_, tab)| saved(tab)).collect(), current)
}

/// The conversation to resume in a session's agent: one whose file is there (nothing was said
/// in it yet, or it was cleaned up: Claude would only say it found none).
fn to_resume(saved: &AgentTabSession) -> Option<Conversation> {
    Conversation::new(&saved.conversation, &saved.transcript).filter(|c| c.transcript.is_file())
}

/// Whether an open agent is the one a session has: in the same conversation, or, without one,
/// the same tool in the same folder.
fn same_agent(saved: &AgentTabSession, open: &AgentTabSession) -> bool {
    saved.conversation == open.conversation && (!saved.conversation.is_empty() || (&saved.tool, &saved.cwd) == (&open.tool, &open.cwd))
}

impl VimApp {
    /// The agent panel is on screen.
    pub(super) fn agent_shown(&self) -> bool {
        self.config.agent.enabled && self.agents.shown
    }

    /// The panel is on screen with an agent in it: a region ⌃l can go to.
    pub(super) fn agent_on_screen(&self) -> bool {
        self.config.agent.enabled && self.agents.on_screen()
    }

    /// The panel fills everything right of the side bar: the editor, its tab pages and the
    /// bottom panel are not drawn (they keep their state and Neovim its size).
    pub(super) fn agent_maximized(&self) -> bool {
        self.config.agent.enabled && self.agents.fills()
    }

    /// The editor is needed (a file opened, the diff view, ⌃h): the panel goes back to its
    /// column, and the keyboard to the editor when the panel had it.
    pub(super) fn reveal_editor(&mut self) {
        if !self.agents.maximized {
            return;
        }
        self.agents.maximize_event(Maximize::EditorNeeded);
        if self.focus.in_agent() {
            self.set_focus(Focus::Editor);
        }
    }

    /// Maximize (showing the panel first), restore or toggle; the agent keeps the keyboard.
    fn maximize_agents(&mut self, ctx: &egui::Context, ev: Maximize) {
        if maximized_after(self.agents.maximized, ev) {
            self.show_agents(ctx, true);
            if let Some(id) = self.agents.tabs.current {
                self.set_focus(Focus::Agent(id));
            }
        }
        self.agents.maximize_event(ev);
    }

    /// The pointer is over the panel.
    pub(super) fn over_agent(&self, pos: Pos2) -> bool {
        self.config.agent.enabled && self.agents.over(pos)
    }

    // Commands.

    /// `:EshviAgent [toggle|show|hide|focus|new [name]|resume|next|prev|close [id]|select id|restart|
    /// maximize|restore|toggle_maximize]` (and `reveal_editor`, which `Eshvi.open_path` says).
    pub(super) fn agent_command(&mut self, ctx: &egui::Context, args: &[String]) {
        if !self.config.agent.enabled {
            return;
        }
        let action = args.first().map_or("toggle", String::as_str);
        let arg = args.get(1).map(String::as_str);
        let id_arg = arg.and_then(|a| a.parse::<u64>().ok());
        match action {
            "toggle" if self.agents.shown => self.hide_agents(),
            "toggle" | "focus" => self.show_agents(ctx, true),
            "show" => self.show_agents(ctx, false),
            "hide" => self.hide_agents(),
            "new" => self.new_command(ctx, arg),
            "resume" => self.resume_agent(ctx),
            "next" | "prev" => {
                match self.agents.tabs.cycle(self.agents.tabs.current, if action == "next" { 1 } else { -1 }) {
                    Some(id) => self.select_agent(id, true),
                    None => self.show_agents(ctx, true),
                }
            }
            "close" => {
                if let Some(id) = id_arg.or(self.agents.tabs.current) {
                    self.close_agent(id);
                }
            }
            "select" => {
                if let Some(id) = id_arg {
                    self.select_agent(id, true);
                }
            }
            "restart" => self.restart_agent(ctx),
            "maximize" => self.maximize_agents(ctx, Maximize::On),
            "restore" => self.maximize_agents(ctx, Maximize::Off),
            "toggle_maximize" => self.maximize_agents(ctx, Maximize::Toggle),
            "reveal_editor" => self.reveal_editor(),
            other => self.editor.push_message("emsg", &format!("EshviAgent: unknown action {other}")),
        }
    }

    /// Show the panel, with its last agent (a new one when there is none); `focus`: it gets
    /// the keyboard.
    fn show_agents(&mut self, ctx: &egui::Context, focus: bool) {
        if self.agents.shown {
            if let (true, Some(id)) = (focus, self.agents.tabs.current) {
                self.set_focus(Focus::Agent(id));
            }
            return;
        }
        match self.agents.tabs.current {
            Some(id) => self.select_agent(id, focus),
            None => {
                let tool = self.agents.tools[0].clone();
                self.start_agent(ctx, &tool, &[], focus);
            }
        }
    }

    pub(super) fn hide_agents(&mut self) {
        self.agents.hide();
        if self.focus.in_agent() {
            self.set_focus(Focus::Editor);
        }
    }

    /// `new [name]`: the tool by name, else the default; with several and no name, "+"'s menu.
    fn new_command(&mut self, ctx: &egui::Context, name: Option<&str>) {
        match name.filter(|n| !n.is_empty()) {
            Some(name) => match self.agents.tool_named(name).cloned() {
                Some(tool) => {
                    self.start_agent(ctx, &tool, &[], true);
                }
                None => self.editor.push_message("emsg", &format!("EshviAgent: no agent named {name} ([agent.commands])")),
            },
            None => self.new_from_button(ctx, None),
        }
    }

    /// "+": a new agent of the default tool, or, with several tools, the menu to pick one at
    /// `at` (the button).
    fn new_from_button(&mut self, ctx: &egui::Context, at: Option<Pos2>) {
        if self.agents.tools.len() > 1 {
            self.agents.choose(ctx, at);
        } else {
            let tool = self.agents.tools[0].clone();
            self.start_agent(ctx, &tool, &[], true);
        }
    }

    /// A new tab running the default tool as `claude --resume`, Claude's own conversation
    /// picker; only when the default tool is Claude. Its restart runs the plain command.
    fn resume_agent(&mut self, ctx: &egui::Context) {
        if !self.agents.can_resume() {
            return self.editor.push_message("emsg", "EshviAgent: resume needs claude as the default agent ([agent] command)");
        }
        let tool = self.agents.tools[0].clone();
        self.start_agent(ctx, &tool, &["--resume".to_owned()], true);
    }

    /// Start `tool` (with `extra` arguments for this start only) in a new tab, shown; `focus`:
    /// it gets the keyboard. Says why when it doesn't start.
    fn start_agent(&mut self, ctx: &egui::Context, tool: &Tool, extra: &[String], focus: bool) -> Option<u64> {
        let (id, tab) = self.spawn_agent(ctx, tool, extra, None, None)?;
        self.agents.add(id, tab);
        self.agents.shown = true;
        if focus {
            self.set_focus(Focus::Agent(id));
        }
        Some(id)
    }

    /// The terminal of an agent and its tab (`title`: kept by a restart; `cwd`: a session's,
    /// else the explorer's folder).
    fn spawn_agent(&mut self, ctx: &egui::Context, tool: &Tool, extra: &[String], title: Option<String>, cwd: Option<PathBuf>) -> Option<(u64, AgentTab)> {
        // (Claude Code lists the Eshvi-n processes it can connect to from their lock files.)
        nvim_bridge::remove_stale_ide_locks();
        let shell = term::shell_argv(self.config.terminal.shell.as_deref(), &self.config.terminal.shell_args);
        let cwd = cwd.unwrap_or_else(|| self.start_folder());
        let others: Vec<PathBuf> = self.explorer.folders().into_iter().map(|(_, dir)| dir).collect();
        let start = self.agents.prepare(ctx, &agent_status::dir("eshvi-n"), tool, extra, cwd, &others, shell, self.config.agent.width);
        match self.spawn_terminal(ctx, start.argv.clone(), Some(start.cwd.clone()), start.env.clone(), start.size, None) {
            Ok(t) => Some(self.agents.started(t, tool, start, title)),
            Err(e) => {
                let why = start.why_not(&e);
                log::warn!("agent: {why}");
                self.editor.push_message("emsg", &format!("EshviAgent: {why}. Set [terminal] shell to its full path in ~/.config/eshvi-n/config.toml"));
                None
            }
        }
    }

    /// Show agent `id` in the panel (opening it), and give it the keyboard when `focus`.
    fn select_agent(&mut self, id: u64, focus: bool) {
        if self.agents.tabs.get(id).is_none() {
            return;
        }
        self.agents.tabs.select(id);
        self.agents.shown = true;
        if focus {
            self.set_focus(Focus::Agent(id));
        }
    }

    /// End agent `id` (hanging up its process). The panel shows a neighbour, or hides when it
    /// was the last.
    pub(super) fn close_agent(&mut self, id: u64) {
        let was_focused = self.focus == Focus::Agent(id);
        let left = self.agents.remove(id);
        if !left {
            self.hide_agents();
        } else if was_focused {
            if let Some(next) = self.agents.tabs.current {
                self.set_focus(Focus::Agent(next));
            }
        }
    }

    /// Start the shown agent again in its tab (the plain command, even if it was resumed).
    fn restart_agent(&mut self, ctx: &egui::Context) {
        let Some(old) = self.agents.tabs.current else { return self.show_agents(ctx, true) };
        let Some(tool) = self.agents.data.get(&old).map(|t| t.tool.clone()) else { return };
        let title = self.agents.data.get(&old).map(|t| t.title.clone());
        let Some((id, tab)) = self.spawn_agent(ctx, &tool, &[], title, None) else { return };
        self.agents.replace(old, id, tab);
        self.agents.shown = true;
        self.set_focus(Focus::Agent(id));
    }

    // Time.

    /// Once a frame: titles, exits and activity of every agent (hidden ones too), the shown
    /// agent's process for `ide.lua`, and the agents for the Changes list.
    pub(super) fn tick_agents(&mut self, ctx: &egui::Context) {
        if !self.config.agent.enabled {
            return;
        }
        let ticked = self.agents.tick(ctx);
        for id in ticked.done {
            self.close_agent(id);
        }
        self.tell_ide_about_the_shown_agent();
        self.changes.on_agents(&self.agents.for_changes());
        // The hooks wrote (their edit logs too): who changed what is looked at again.
        if ticked.reports {
            self.changes.hooks_wrote();
        }
    }

    /// `Eshvi.agent_pid` (what "send to the agent" goes by: `ide_connected`'s pid is the
    /// agent's process) and the folder its relative paths are in: pushed to Neovim when they
    /// change.
    fn tell_ide_about_the_shown_agent(&mut self) {
        let now = self.agents.shown_process();
        if self.agent_told.as_ref() == Some(&now) || (self.agent_told.is_none() && now.is_none()) {
            return;
        }
        let (pid, cwd) = now.clone().unwrap_or((0, String::new()));
        self.bridge.send(UiCommand::Lua {
            code: "return Eshvi.agent_set_shown and Eshvi.agent_set_shown(...)".into(),
            args: vec![RpcValue::from(pid as i64), RpcValue::from(cwd.as_str())],
        });
        self.agent_told = Some(now);
    }

    // Drawing.

    /// The panel as a column at the window's right, if shown: the strip, then the shown agent's
    /// terminal. Before the editor's area is worked out, so Neovim's size is what is left.
    pub(super) fn show_agent_column(&mut self, ui: &mut egui::Ui) {
        self.hits.agent_strip = None;
        if !self.config.agent.enabled || !self.agents.shown || !self.grid_fonts.is_live(ui.ctx()) {
            self.agents.buttons.clear();
            self.agents.rect = None;
            return;
        }
        let ctx = ui.ctx().clone();
        let chrome = Chrome::from_editor(&self.editor);
        let deco = DecoColors::from_editor(&self.editor);
        let fonts = self.grid_fonts.agent.as_deref().unwrap_or_else(|| self.grid_fonts.terminal());
        let mut font = self.grid_fonts.sidebar_font_id(false);
        font.size = self.status_font_size + 1.0;
        let look = AgentLook {
            chrome: &chrome,
            font,
            strip_height: self.tab_height(),
            warning: deco.warning,
            changes: ChangesChip::of(&self.changes, &deco),
            terminal: Look {
                fonts,
                linespace: self.linespace,
                fg: rgb(self.editor.default_colors.fg),
                bg: chrome.panel,
                accent: chrome.accent,
                ansi: self.editor.term_colors,
                option_as_meta: self.config.terminal.option_as_meta,
                blink: self.blink.enabled,
                copy_on_select: self.config.terminal.copy_on_select,
                middle_click_paste: self.config.terminal.middle_click_paste,
            },
            columns: self.config.agent.width,
            agent_cell: crate::renderer::EguiGridRenderer::measure(&ctx, fonts, self.linespace).width,
            editor_cell: self.renderer.metrics().width,
            focus: self.focus,
            // (Not while the quit dialog is up: it has the keyboard, and its Esc isn't the agent's.)
            keys: self.quit_question.is_none(),
            hold_size: self.dragging_edge(&ctx),
            bar_drag: self.scrollbars.dragging(),
            covered: &self.popup_rects,
        };
        let out = self.agents.show(ui, &look, &mut self.icons);
        self.hits.agent_strip = self.agents.strip;
        self.term_bars.extend(out.bars);
        if let Some(id) = out.pressed {
            self.set_focus(Focus::Agent(id));
        }
        if let Some((target, dir)) = out.link {
            self.open_term_link(&ctx, target, dir);
        }
        match out.chosen {
            Some(Choice::Tool(i)) => {
                let tool = self.agents.tools[i].clone();
                self.start_agent(&ctx, &tool, &[], true);
            }
            Some(Choice::Resume) => self.resume_agent(&ctx),
            None => {}
        }
    }

    // Input.

    /// An input event, before it is Neovim's: while an agent has the keyboard its keys are its
    /// own (⌃h/j/k/l move to the next region), and the pointer over the panel is its own.
    /// Returns whether the event was taken.
    pub(super) fn agent_event(&mut self, ctx: &egui::Context, ev: &Event) -> bool {
        if !self.config.agent.enabled {
            return false;
        }
        match ev {
            Event::Key { key, pressed, modifiers, .. } if self.focus.in_agent() => {
                if let Some(dir) = self.takes_navigation(*key, *modifiers) {
                    // (The terminal draws after this: it must not see the key either.)
                    let key = *key;
                    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Key { key: k, modifiers, .. } if *k == key && modifiers.ctrl)));
                    if *pressed {
                        self.navigate(dir);
                    }
                    return true;
                }
                // Esc closes the Changes popup first; it is not the agent's then.
                if *key == egui::Key::Escape && *pressed && self.changes.popup {
                    self.changes.popup = false;
                    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Key { key: egui::Key::Escape, .. })));
                }
                true
            }
            Event::Text(_) | Event::Ime(_) | Event::Paste(_) | Event::Copy | Event::Cut if self.focus.in_agent() => true,
            Event::PointerButton { pos, pressed: true, button, .. } if self.over_agent(*pos) && !self.over_popup(ctx, *pos) => {
                self.agents.pressed = true;
                self.agent_press(ctx, *pos, *button);
                true
            }
            Event::PointerButton { pressed: false, .. } if std::mem::take(&mut self.agents.pressed) => true,
            Event::PointerMoved(_) if self.agents.pressed => true,
            Event::PointerMoved(pos) if self.over_agent(*pos) && !self.over_popup(ctx, *pos) => true,
            Event::MouseWheel { .. } if ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| self.over_agent(p) && !self.over_popup(ctx, p)) => true,
            _ => false,
        }
    }

    /// A press in the panel: a button of the strip does its thing, the edge is the splitter's
    /// (egui's), anywhere else gives the keyboard to the shown agent.
    fn agent_press(&mut self, ctx: &egui::Context, pos: Pos2, button: PointerButton) {
        match self.agents.press(pos, button) {
            Some(Press::Close(id)) => self.close_agent(id),
            Some(Press::Select(id)) => self.select_agent(id, true),
            Some(Press::Changes) if self.changes.popup => self.changes.popup = false,
            Some(Press::Changes) => self.changes.open(),
            Some(Press::New(at)) => self.new_from_button(ctx, at),
            Some(Press::Resume) => self.resume_agent(ctx),
            Some(Press::Maximize) => self.maximize_agents(ctx, Maximize::Toggle),
            Some(Press::Hide) => self.hide_agents(),
            None => {}
        }
    }

    // Sessions.

    /// The panel's part of a session.
    pub(super) fn agent_session(&self) -> Option<AgentSession> {
        if !self.config.agent.enabled {
            return None;
        }
        let (tabs, current) = session_of(&self.agents);
        Some(AgentSession {
            shown: self.agents.shown,
            width: self.agents.last_width.filter(|_| self.agents.maximized).or(self.agents.rect.map(|r| r.width())).or(self.agents.last_width).unwrap_or(0.0).round(),
            tabs,
            current,
        })
    }

    /// A loaded session's panel: shown or hidden as it was saved, at its width, with its agents
    /// started again (a fresh one when it has none to start).
    pub(super) fn apply_agent_session(&mut self, ctx: &egui::Context, a: &AgentSession) {
        if !self.config.agent.enabled {
            return;
        }
        if a.width >= 1.0 {
            self.agents.last_width = Some(a.width);
            self.agents.force_width = Some(a.width);
        }
        self.restore_agents(ctx, a);
        if a.shown {
            self.show_agents(ctx, false);
        } else {
            self.hide_agents();
        }
    }

    /// Start a session's agents in their folders, Claude Code in the conversation it was in.
    /// Agents already open stay, and stand in for the session's same ones.
    fn restore_agents(&mut self, ctx: &egui::Context, a: &AgentSession) {
        let open: Vec<(u64, AgentTabSession)> =
            self.agents.tabs.tabs.iter().filter_map(|t| Some((t.id, saved(self.agents.data.get(&t.id).filter(|d| !d.exited)?)))).collect();
        let found = super::session::already_open(&a.tabs, &open, |saved, (_, tab)| same_agent(saved, tab));
        let mut ids: Vec<Option<u64>> = Vec::new();
        let mut elsewhere = 0;
        for (saved, at) in a.tabs.iter().zip(found) {
            if let Some(i) = at {
                ids.push(Some(open[i].0));
                continue;
            }
            ids.push(None);
            let Some(tool) = self.agents.tool_named(&saved.tool).cloned() else {
                self.editor.push_message("wmsg", &format!("The session's agent {} isn't in the config any more ([agent.commands])", saved.tool));
                continue;
            };
            let conversation = to_resume(saved).filter(|_| has_hooks(&tool));
            if let Some(c) = &conversation {
                if self.agents.status_files(ctx, &agent_status::dir("eshvi-n")).is_some_and(|f| f.open_elsewhere(&c.id)) {
                    elsewhere += 1;
                    continue;
                }
            }
            let extra: Vec<String> = conversation.iter().flat_map(|c| ["--resume".to_owned(), c.id.clone()]).collect();
            let dir = self.session_folder(&saved.cwd);
            // (Nothing was said in its conversation: a fresh one, not the folder's latest, which
            // another of these tabs may be in.)
            let Some((id, mut tab)) = self.spawn_agent(ctx, &without_continue(&tool), &extra, None, dir) else { continue };
            tab.tool = tool;
            // (Known already: quitting before Claude says it must not lose it.)
            tab.conversation = conversation;
            self.agents.add(id, tab);
            *ids.last_mut().unwrap() = Some(id);
        }
        if let Some(id) = a.current.and_then(|i| ids.get(i).copied().flatten()) {
            self.agents.tabs.select(id);
        }
        if elsewhere > 0 {
            self.editor.push_message("wmsg", "Conversations open in another Eshvi-n window were not opened here too");
        }
    }

    /// The find field of an agent's terminal keeps egui's focus.
    pub(super) fn agents_keep_focus(&self, id: egui::Id) -> bool {
        self.agents.views.values().any(|v| v.find_id() == id)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use ui::agent_panel::tools;

    #[test]
    fn a_session_has_the_agents_that_run_and_the_conversations_they_are_in() {
        let mut agents = AgentPanel::new(tools(&["claude".to_owned()], &BTreeMap::from([("codex".to_owned(), vec!["codex".to_owned()])])));
        for (id, n, conversation) in [(10, 0, None), (20, 0, Conversation::new("1-2", "/t/1-2.jsonl")), (30, 1, None)] {
            let tool = agents.tools[n].clone();
            let title = agents.next_title(&tool);
            agents.tabs.add(id, false);
            let mut tab = AgentTab::new(tool, title, format!("/p/{id}").into());
            tab.exited = id == 10;
            tab.conversation = conversation;
            agents.data.insert(id, tab);
        }
        agents.tabs.select(20);
        let claude = AgentTabSession { tool: "claude".into(), cwd: "/p/20".into(), conversation: "1-2".into(), transcript: "/t/1-2.jsonl".into() };
        let codex = AgentTabSession { tool: "codex".into(), cwd: "/p/30".into(), ..Default::default() };
        assert_eq!(session_of(&agents), (vec![claude.clone(), codex.clone()], Some(0)));
        // The same conversation is the same agent, wherever it runs; without one, the tool and folder.
        assert!(same_agent(&claude, &AgentTabSession { cwd: "/q".into(), ..claude.clone() }));
        assert!(!same_agent(&claude, &AgentTabSession { conversation: "3".into(), ..claude.clone() }));
        assert!(!same_agent(&claude, &AgentTabSession { conversation: String::new(), ..claude.clone() }));
        assert!(same_agent(&codex, &codex) && !same_agent(&codex, &AgentTabSession { cwd: "/q".into(), ..codex.clone() }));
        // Resumed only if its file is there.
        assert_eq!(to_resume(&claude), None);
        let here = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert_eq!(to_resume(&AgentTabSession { transcript: here, ..claude }).map(|c| c.id), Some("1-2".to_owned()));
        assert_eq!(to_resume(&codex), None);
    }
}
