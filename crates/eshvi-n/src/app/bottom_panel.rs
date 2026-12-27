//! The bottom panel: Problems,
//! drawn by `tree_view` from the diagnostics Neovim reports, the Git output (what
//! Source Control's git commands said: a terminal with no process, fed their text)
//! and terminals (`crates/term`, drawn by `terminal_view`), under Neovim's grid and as
//! wide as the editor. Its height and what it shows belong to the GUI; `:EshviPanel`,
//! `:EshviTerminal`, `:EshviProblems` and `:EshviGitOutput` only tell it (`gui_panel`).
//!
//! The panel opens on the terminals (the button, ⌘J and `:EshviPanel`); Problems and the
//! Git output open from their own buttons at the right end of the strip, their keys and
//! their commands.
//!
//! What it holds and how it is drawn is `ui::bottom_panel`, which eshvi has too. Here are the
//! commands, and what its keys and clicks do.

use std::path::PathBuf;

use egui::Rect;

use super::*;
use nvim_bridge::gui::{PanelSession, TerminalSession};
use crate::focus::{self, Dir, Focus, Region};
use crate::problems::{self, Severity};
use crate::terminal_view::{Look, TerminalView};
use crate::tree_view;
pub(super) use ui::bottom_panel::{BottomPanel, View};
use ui::bottom_panel::{clamp_height, Hit, PanelLook, TabState};

/// What stands between a restored terminal's old lines and its new shell's.
const RESTORED: &str = "\x1b[0;2m── restored from the last session ──\x1b[0m\r\n";

impl VimApp {
    /// The panel is on screen.
    pub(super) fn bottom_shown(&self) -> bool {
        self.panel_enabled && self.bottom.shown
    }

    /// Whether `pos` is over the panel.
    pub(super) fn over_bottom_panel(&self, pos: Pos2) -> bool {
        self.panel_enabled && self.bottom.shown && self.bottom.rect.is_some_and(|r| r.contains(pos))
    }

    /// A panel's edge (the bottom panel's, the agent's or the side bar's) is being dragged:
    /// the terminals keep their size until it ends, and the diff view isn't a press's.
    pub(super) fn dragging_edge(&self, ctx: &egui::Context) -> bool {
        self.bottom.resize.is_some() || ctx.dragged_id().is_some()
    }

    /// The band along the strip's top edge that resizes the panel.
    pub(super) fn bottom_resize_zone(&self) -> Option<Rect> {
        self.bottom.resize_zone().filter(|_| self.panel_enabled)
    }

    /// Whether a press at `pos` grabs the panel's top edge: the band along
    /// it (a few points of it are above the panel), or the native status
    /// bar right above (not its branch or problem counts, which are buttons).
    pub(super) fn grabs_panel_edge(&self, pos: Pos2) -> bool {
        let Some(zone) = self.bottom_resize_zone() else { return false };
        let on_bar = self.native_bar_rect.is_some_and(|bar| bar.contains(pos) && (zone.min.y - bar.max.y).abs() <= 4.0)
            && !self.branch_rect.is_some_and(|r| r.contains(pos))
            && !self.problems_rect.is_some_and(|r| r.contains(pos));
        zone.contains(pos) || on_bar
    }

    /// The panel's height in points now.
    pub(super) fn bottom_height(&self, available: f32) -> f32 {
        let row = self.renderer.metrics().height;
        clamp_height(self.bottom.height, self.config.terminal.height.clamp(3, 100), row, self.tab_height(), available)
    }

    // Focus.

    /// Give the keyboard to `focus`.
    pub(super) fn set_focus(&mut self, focus: Focus) {
        // The editor's place is the diff view while that covers it.
        let focus = if focus == Focus::Editor && self.diff.is_some() { Focus::Diff } else { focus };
        self.focus = focus;
        self.explorer.focused = focus == Focus::Side;
        if focus != Focus::Editor {
            // (The terminal window of `:EshviTermDebug` is one more place the keys can be.)
            if let Some(d) = &mut self.term_debug {
                d.focused = false;
            }
        }
    }

    /// Keep `focus` and the side bar's own flag (which its views set when
    /// clicked into) the same thing.
    pub(super) fn sync_focus(&mut self) {
        if self.explorer.focused && self.focus != Focus::Side {
            self.focus = Focus::Side;
        } else if !self.explorer.focused && self.focus == Focus::Side {
            self.focus = Focus::Editor;
        }
        // The view is closed: the keyboard is Neovim's.
        if self.focus == Focus::Diff && self.diff.is_none() {
            self.focus = Focus::Editor;
        }
        // The panel is gone: the keyboard is Neovim's.
        let gone = match self.focus {
            Focus::Problems | Focus::Terminal(_) => !self.bottom.shown || !self.panel_enabled,
            _ => false,
        };
        if gone {
            self.set_focus(Focus::Editor);
        }
        if let Focus::Terminal(id) = self.focus {
            if !self.bottom.views.contains_key(&id) || !self.bottom.shown_terminals().contains(&id) {
                self.set_focus(Focus::Editor);
            }
        }
        if self.focus == Focus::Problems && self.bottom.view != View::Problems {
            self.set_focus(Focus::Editor);
        }
        if let Focus::Agent(id) = self.focus {
            if !self.config.agent.enabled || !self.agents.shown || self.agents.tabs.current != Some(id) || !self.agents.views.contains_key(&id) {
                self.set_focus(Focus::Editor);
            }
        }
        // The agent panel is maximized: the editor and the bottom panel aren't on screen, so
        // the keyboard isn't theirs (the side bar's, a question from Neovim and the picker are).
        if self.agent_maximized() && matches!(self.focus, Focus::Editor | Focus::Terminal(_) | Focus::Problems | Focus::Diff) && !self.neovim_asks() && !self.picker.is_open() {
            if let Some(id) = self.agents.tabs.current {
                self.set_focus(Focus::Agent(id));
            }
        }
    }

    /// Neovim waits for an answer: a prompt (`:confirm`, a swap file, "Press ENTER") or a
    /// command line with a prompt of its own (`input()`, `vim.ui.input`).
    pub(super) fn neovim_asks(&self) -> bool {
        self.editor.messages.iter().any(grid::Message::is_prompt) || self.editor.cmdline.iter().any(|c| !c.prompt.is_empty())
    }

    /// A question from Neovim takes the keyboard from whatever had it (a terminal, the agent,
    /// the side bar, the diff view, a text field), and gives it back once answered, unless
    /// it was moved meanwhile. (As the diff view lends it to `:`, `diff_cmd`.)
    pub(super) fn follow_prompt(&mut self, ctx: &egui::Context) {
        let (to, back) = crate::focus::lend_to_prompt(self.neovim_asks(), self.focus, self.prompt_return);
        self.prompt_return = back;
        let Some(to) = to else { return };
        // Not `set_focus`, which would give the editor's place to the diff view.
        self.focus = to;
        self.explorer.focused = to == Focus::Side;
        if to == Focus::Editor {
            // (A text field with the keyboard, or `:EshviTermDebug`'s window, gives it up too.)
            if let Some(d) = &mut self.term_debug {
                d.focused = false;
            }
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        } else {
            // (Gone meanwhile, a panel or the view: the editor keeps it.)
            self.sync_focus();
        }
    }

    /// Which regions are on screen.
    fn present(&self) -> focus::Present {
        focus::Present {
            side: self.explorer_enabled && self.explorer.visible,
            panel: self.panel_enabled && self.bottom.shown,
            agent: self.agent_on_screen(),
        }
    }

    /// ⌃h/j/k/l from Neovim's edge (`gui_navigate`).
    pub(super) fn navigate_from_editor(&mut self, dir: Dir) {
        self.navigate_region(Region::Editor, dir);
    }

    /// ⌃h/j/k/l in the side bar, Problems or a terminal.
    pub(super) fn navigate(&mut self, dir: Dir) {
        // Between split terminals first.
        if let Focus::Terminal(id) = self.focus {
            let (cur, split) = (self.bottom.tabs.current, self.bottom.tabs.split);
            match (dir, split) {
                (Dir::Right, Some(s)) if cur == Some(id) => return self.set_focus(Focus::Terminal(s)),
                (Dir::Left, Some(_)) if split == Some(id) => return self.set_focus(Focus::Terminal(cur.unwrap_or(id))),
                _ => {}
            }
        }
        self.navigate_region(self.focus.region(), dir);
    }

    fn navigate_region(&mut self, from: Region, dir: Dir) {
        let Some(mut to) = focus::neighbour(from, dir, self.present()) else { return };
        // The agent panel maximized: from the side bar the next place is the panel, and the
        // editor (from the panel) is brought back.
        if self.agent_maximized() && to == Region::Editor {
            if from == Region::Side {
                to = Region::Agent;
            } else {
                self.reveal_editor();
            }
        }
        match to {
            Region::Side => self.set_focus(Focus::Side),
            Region::Panel => {
                // Coming in from the left: the left terminal; from the right, none yet.
                let mut f = self.bottom.focus();
                if let (Focus::Terminal(_), Dir::Left, Some(s), View::Terminals) = (f, dir, self.bottom.tabs.split, self.bottom.view) {
                    f = Focus::Terminal(s);
                }
                self.set_focus(f);
            }
            Region::Agent => {
                if let Some(id) = self.agents.tabs.current {
                    self.set_focus(Focus::Agent(id));
                }
            }
            Region::Editor => {
                self.set_focus(Focus::Editor);
                self.bridge.send(UiCommand::Command(focus::enter_editor(dir)));
            }
        }
    }

    /// ⌃h/j/k/l pressed while `focus` has the keyboard: whether the GUI takes it
    /// as a move (a terminal whose program keeps those keys is left alone).
    pub(super) fn takes_navigation(&self, key: egui::Key, modifiers: egui::Modifiers) -> Option<Dir> {
        let plain_ctrl = modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd;
        let dir = Dir::from_key(key).filter(|_| plain_ctrl)?;
        match self.focus {
            Focus::Side | Focus::Problems | Focus::Diff => Some(dir),
            Focus::Terminal(id) => {
                let foreground = self.bottom.views.get(&id).and_then(|v| v.foreground_process());
                (!focus::keeps_ctrl_hjkl(foreground.as_deref(), &self.config.terminal.keep_ctrl_hjkl)).then_some(dir)
            }
            Focus::Agent(id) => {
                let foreground = self.agents.views.get(&id).and_then(|v| v.foreground_process());
                (!focus::keeps_ctrl_hjkl(foreground.as_deref(), &self.config.terminal.keep_ctrl_hjkl)).then_some(dir)
            }
            Focus::Editor => None,
        }
    }

    // Commands.

    /// `:EshviPanel`, `:EshviTerminal`, `:EshviProblems` and `:EshviGitOutput`.
    pub(super) fn panel_command(&mut self, ctx: &egui::Context, kind: &str, args: &[String]) {
        if kind == "agent" {
            return self.agent_command(ctx, args);
        }
        if !self.panel_enabled {
            return;
        }
        let arg = |n: usize| args.get(n).map(String::as_str);
        match kind {
            "panel" => match arg(0).unwrap_or("toggle") {
                "toggle" if self.bottom.shown => self.hide_panel(),
                "toggle" | "show" => self.show_panel(ctx),
                "hide" => self.hide_panel(),
                other => self.editor.push_message("emsg", &format!("EshviPanel: unknown action {other}")),
            },
            "terminal" => self.terminal_command(ctx, arg(0).unwrap_or("toggle"), arg(1)),
            "problems" => self.problems_command(args),
            "git_output" => self.git_output_command(ctx, arg(0).unwrap_or("toggle")),
            _ => {}
        }
    }

    /// Show the panel on the terminals, focused; with no shell to start, on Problems.
    fn show_panel(&mut self, ctx: &egui::Context) {
        if !self.show_terminals(ctx) {
            self.show_problems();
        }
    }

    pub(super) fn hide_panel(&mut self) {
        self.bottom.shown = false;
        if self.focus.in_panel() {
            self.set_focus(Focus::Editor);
        }
    }

    /// Show the terminals (a new one when there is none), focused. Whether there are any
    /// to show: a shell that wouldn't start leaves the panel as it was.
    fn show_terminals(&mut self, ctx: &egui::Context) -> bool {
        if self.bottom.tabs.tabs.is_empty() && self.new_terminal(ctx, false).is_none() {
            return false;
        }
        if let Some(id) = self.bottom.show_terminals() {
            self.set_focus(Focus::Terminal(id));
        }
        true
    }

    fn show_problems(&mut self) {
        self.bottom.shown = true;
        self.bottom.view = View::Problems;
        self.set_focus(Focus::Problems);
    }

    /// Show the Git output, focused.
    fn show_git_output(&mut self, ctx: &egui::Context) {
        self.bottom.git_output(ctx, self.config.terminal.scrollback, true);
        self.bottom.shown = true;
        self.bottom.view = View::Git;
        self.set_focus(self.bottom.focus());
    }

    /// `:EshviGitOutput [toggle|show|hide]`, as `:EshviProblems` does them.
    fn git_output_command(&mut self, ctx: &egui::Context, action: &str) {
        match action {
            "toggle" if self.bottom.shown && self.bottom.view == View::Git => {
                if self.focus.in_panel() {
                    self.hide_panel();
                } else {
                    self.set_focus(self.bottom.focus());
                }
            }
            "toggle" | "show" => self.show_git_output(ctx),
            "hide" => {
                if self.bottom.view == View::Git {
                    self.hide_panel();
                }
            }
            other => self.editor.push_message("emsg", &format!("EshviGitOutput: unknown action {other}")),
        }
    }

    /// What git commands said (`OpDone::Ran`): written at the end of the Git output.
    pub(super) fn add_git_output(&mut self, ctx: &egui::Context, ran: &[crate::git::Ran]) {
        self.bottom.add_git_output(ctx, self.config.terminal.scrollback, ran);
    }

    fn terminal_command(&mut self, ctx: &egui::Context, action: &str, arg: Option<&str>) {
        let id_arg = arg.and_then(|a| a.parse::<u64>().ok());
        match action {
            // As the toggle of a keyboard shortcut does: shown and not focused, it focuses; focused, it hides.
            "toggle" => {
                if self.bottom.shown && self.bottom.view == View::Terminals {
                    if self.focus.in_panel() {
                        self.hide_panel();
                    } else {
                        let f = self.bottom.focus();
                        self.set_focus(f);
                    }
                } else {
                    self.show_terminals(ctx);
                }
            }
            "show" => {
                self.show_terminals(ctx);
            }
            "hide" => {
                if self.bottom.view == View::Terminals {
                    self.hide_panel();
                }
            }
            "new" => {
                self.new_terminal(ctx, false);
            }
            "next" | "prev" => {
                let from = self.bottom.tabs.current;
                if let Some(id) = self.bottom.tabs.cycle(from, if action == "next" { 1 } else { -1 }) {
                    self.select_terminal(id);
                }
            }
            "close" => {
                let id = id_arg.or(match self.focus {
                    Focus::Terminal(id) => Some(id),
                    _ => self.bottom.tabs.current,
                });
                if let Some(id) = id {
                    self.close_terminal(id);
                }
            }
            "select" => {
                if let Some(id) = id_arg {
                    self.select_terminal(id);
                }
            }
            "split" => self.split_terminal(ctx),
            "height" => {
                if let Some(rows) = arg.and_then(|a| a.parse::<f32>().ok()) {
                    self.bottom.height = Some(rows.max(3.0) * self.renderer.metrics().height + self.tab_height());
                }
            }
            other => self.editor.push_message("emsg", &format!("EshviTerminal: unknown action {other}")),
        }
    }

    fn problems_command(&mut self, args: &[String]) {
        use problems::Scope;
        let (first, rest) = (args.first().map(String::as_str).unwrap_or("toggle"), args.get(1));
        match first {
            "toggle" => {
                if let Some(scope) = rest.and_then(|s| scope_named(s)) {
                    self.set_scope(scope);
                    self.show_problems();
                } else if self.bottom.shown && self.bottom.view == View::Problems {
                    if self.focus == Focus::Problems {
                        self.hide_panel();
                    } else {
                        self.set_focus(Focus::Problems);
                    }
                } else {
                    self.show_problems();
                }
            }
            "show" | "file" | "workspace" => {
                let scope = if first == "show" { rest.and_then(|s| scope_named(s)) } else { scope_named(first) };
                if let Some(scope) = scope {
                    self.set_scope(scope);
                }
                self.show_problems();
            }
            "hide" => {
                if self.bottom.view == View::Problems {
                    self.hide_panel();
                }
            }
            "severity" => {
                if let Some(s) = rest.and_then(|k| k.chars().next()).and_then(Severity::from_letter) {
                    self.bottom.problems.toggle(s);
                    self.bottom.mark_dirty();
                }
            }
            "filter" => {
                self.bottom.problems.filter = args[1..].join(" ");
                self.bottom.mark_dirty();
            }
            other => self.editor.push_message("emsg", &format!("EshviProblems: unknown action {other}")),
        }
        let _ = Scope::Workspace;
    }

    pub(super) fn set_scope(&mut self, scope: problems::Scope) {
        self.bottom.problems.scope = scope;
        self.bottom.mark_dirty();
    }

    // Terminals.

    /// Start a terminal: the login shell in the explorer's folder. Shown (beside the
    /// shown one with `as_split`), and focused.
    fn new_terminal(&mut self, ctx: &egui::Context, as_split: bool) -> Option<u64> {
        self.new_terminal_in(ctx, self.start_folder(), as_split)
    }

    /// Start a terminal in `dir` (the explorer's "Open in Terminal").
    pub(super) fn terminal_in(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.new_terminal_in(ctx, dir, false);
    }

    fn new_terminal_in(&mut self, ctx: &egui::Context, dir: PathBuf, as_split: bool) -> Option<u64> {
        let id = self.add_terminal(ctx, Some(dir), as_split, "".into())?;
        self.bottom.shown = true;
        self.bottom.view = View::Terminals;
        self.set_focus(Focus::Terminal(id));
        Some(id)
    }

    /// Start a terminal in `cwd`, in a tab of its own, under a session's `text`. Says why when
    /// it doesn't start.
    fn add_terminal(&mut self, ctx: &egui::Context, cwd: Option<PathBuf>, as_split: bool, text: Arc<str>) -> Option<u64> {
        let before = (!text.is_empty()).then(|| format!("{text}{RESTORED}"));
        let size = term::Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        match self.spawn_terminal(ctx, term::shell_argv(self.config.terminal.shell.as_deref(), &self.config.terminal.shell_args), cwd, Vec::new(), size, before) {
            Ok(t) => Some(self.bottom.add_terminal(t, as_split, text)),
            Err(e) => {
                log::warn!("terminal: {e}");
                self.editor.push_message("emsg", &format!("Could not start a terminal: {e}"));
                None
            }
        }
    }

    /// Start `argv` on a PTY in `cwd`, with the terminals' settings (`[terminal] scrollback`,
    /// `option_as_meta`) and a wake-up for the window: what a terminal of either panel is.
    pub(super) fn spawn_terminal(
        &self,
        ctx: &egui::Context,
        argv: Vec<String>,
        cwd: Option<std::path::PathBuf>,
        env: Vec<(String, String)>,
        size: term::Size,
        before: Option<String>,
    ) -> std::io::Result<term::Terminal> {
        let wake = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint()) as term::Wake
        };
        let mut opts = term::SpawnOptions::new(argv, size);
        opts.cwd = cwd;
        opts.base_env = self.request.env.clone();
        opts.env = env;
        opts.before = before;
        opts.scrollback = self.config.terminal.scrollback;
        opts.keys = term::keys::KeyOptions { option_as_meta: self.config.terminal.option_as_meta };
        opts.wake = Some(wake);
        term::Terminal::spawn(opts)
    }

    fn select_terminal(&mut self, id: u64) {
        if self.bottom.tabs.get(id).is_none() {
            return;
        }
        self.bottom.tabs.select(id);
        self.bottom.shown = true;
        self.bottom.view = View::Terminals;
        self.set_focus(Focus::Terminal(id));
    }

    /// A terminal beside the shown one; with one already, it gets the keyboard.
    fn split_terminal(&mut self, ctx: &egui::Context) {
        if !(self.bottom.shown && self.bottom.view == View::Terminals) {
            self.show_terminals(ctx);
        }
        if let Some(s) = self.bottom.tabs.split {
            return self.set_focus(Focus::Terminal(s));
        }
        if self.bottom.tabs.current.is_some() {
            self.new_terminal(ctx, true);
        }
    }

    /// End terminal `id` (hanging up its process). With none left the panel goes.
    pub(super) fn close_terminal(&mut self, id: u64) {
        let was_focused = self.focus == Focus::Terminal(id);
        let left = self.bottom.tabs.remove(id);
        self.bottom.views.remove(&id);
        if !left {
            if self.bottom.view == View::Terminals {
                self.hide_panel();
            }
        } else if was_focused {
            let f = self.bottom.focus();
            self.set_focus(f);
        }
    }

    /// Follow the terminals, and close those whose shell said it ended well.
    pub(super) fn tick_terminals(&mut self, ctx: &egui::Context) {
        // (Not drawn while the agent panel is maximized: they run on.)
        let drawn = self.bottom.shown && !self.agent_maximized();
        for id in self.bottom.tick(ctx, drawn) {
            self.close_terminal(id);
        }
        self.bottom.read_texts(ctx, self.config.terminal.restore_scrollback, false);
    }

    // Problems.

    /// What Neovim reported.
    pub(super) fn set_problems(&mut self, items: &[nvim_bridge::gui::Problem]) {
        let item = |p: &nvim_bridge::gui::Problem| problems::Item {
            file: PathBuf::from(&p.file),
            lnum: p.lnum.max(1),
            col: p.col.max(1),
            severity: match p.severity {
                2 => Severity::Warn,
                3 => Severity::Info,
                _ => Severity::Error,
            },
            message: p.message.clone(),
            source: p.source.clone(),
            code: p.code.clone(),
        };
        self.bottom.problems.set(items.iter().map(item).collect());
        self.bottom.mark_dirty();
    }

    /// The file being edited and the root, for the file scope and the folders shown.
    fn sync_problem_context(&mut self) {
        let m = &mut self.bottom.problems;
        let root = self.explorer.active().map(std::path::Path::to_path_buf);
        let folders = self.explorer.folders();
        if m.current != self.active_file || m.root != root || m.folders != folders {
            m.current = self.active_file.clone();
            m.root = root;
            m.folders = folders;
            self.bottom.mark_dirty();
        }
    }

    /// Open problem `id` of the list: the file at that place, in the editor window.
    fn open_problem(&mut self, id: &str) {
        let Some(&i) = self.bottom.rows_index().get(id) else { return };
        let Some(item) = self.bottom.problems.items().get(i) else { return };
        let (file, line, col) = (item.file.clone(), item.lnum, item.col);
        self.open_file_at(&file, line, col);
        self.set_focus(Focus::Editor);
    }

    /// Open `path` in the editor window (Neovim's `Eshvi.editor_window`, as the explorer
    /// opens files), at a line and column (from 1; line 0: where the file has the cursor).
    pub(super) fn open_file_at(&self, path: &std::path::Path, line: usize, col: usize) {
        let code = "local path, line, col = ...
            local win = Eshvi.editor_window()
            if win then vim.api.nvim_set_current_win(win) end
            Eshvi.open_path(path, { line = line, col = col - 1 })";
        self.bridge.send(UiCommand::Lua {
            code: code.into(),
            args: vec![RpcValue::from(path.to_string_lossy().as_ref()), RpcValue::from(line as i64), RpcValue::from(col as i64)],
        });
    }

    /// A key while Problems has the keyboard. Returns whether it was taken (`/` and
    /// ⌘F go to the filter; Esc gives the keyboard to the editor).
    pub(super) fn problems_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> bool {
        if (key == egui::Key::Slash && !modifiers.any()) || (key == egui::Key::F && modifiers.mac_cmd && !modifiers.shift) {
            self.bottom.focus_filter = true;
            return true;
        }
        let actions = self.bottom.tree.key(key, modifiers);
        for action in actions {
            self.problems_action(action);
        }
        true
    }

    fn problems_action(&mut self, action: tree_view::Action) {
        use tree_view::Action;
        match action {
            Action::Accept { id, .. } => self.open_problem(&id),
            Action::Focus => self.set_focus(Focus::Problems),
            Action::FocusEditor => self.set_focus(Focus::Editor),
            _ => {}
        }
    }

    // Input.

    /// An input event, before it is Neovim's: while Problems or a terminal has the
    /// keyboard its keys are theirs (⌃h/j/k/l move to the next region), and the
    /// pointer over the panel is its own. Returns whether the event was taken.
    pub(super) fn panel_event(&mut self, ctx: &egui::Context, ev: &Event) -> bool {
        match ev {
            Event::Key { key, pressed, modifiers, .. } if self.focus.in_panel() && !self.filter_has_keyboard(ctx) => {
                if let Some(dir) = self.takes_navigation(*key, *modifiers) {
                    // (The terminal draws after this: it must not see the key either.)
                    let key = *key;
                    ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Key { key: k, modifiers, .. } if *k == key && modifiers.ctrl)));
                    if *pressed {
                        self.navigate(dir);
                    }
                    return true;
                }
                if self.focus == Focus::Problems && *pressed {
                    if *key == egui::Key::Slash && !modifiers.any() {
                        // (Not typed into the field it opens.)
                        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(t) if t == "/")));
                    }
                    self.problems_key(*key, *modifiers);
                }
                true
            }
            Event::Text(_) | Event::Ime(_) | Event::Paste(_) | Event::Copy | Event::Cut if self.focus.in_panel() && !self.filter_has_keyboard(ctx) => true,
            Event::PointerButton { pos, pressed: true, button: PointerButton::Primary, .. }
                if self.grabs_panel_edge(*pos) && !self.over_popup(ctx, *pos) =>
            {
                self.bottom.pressed = true;
                let height = self.bottom.rect.map_or(0.0, |r| r.height());
                self.bottom.resize = Some((pos.y, height));
                true
            }
            Event::PointerButton { pos, pressed: true, button, .. } if self.over_bottom_panel(*pos) && !self.over_popup(ctx, *pos) => {
                self.bottom.pressed = true;
                self.panel_press(ctx, *pos, *button);
                true
            }
            Event::PointerButton { pressed: false, .. } if self.bottom.resize.is_some() => {
                self.bottom.resize = None;
                self.bottom.pressed = false;
                true
            }
            Event::PointerButton { pressed: false, .. } if std::mem::take(&mut self.bottom.pressed) => true,
            Event::PointerMoved(pos) if self.bottom.resize.is_some() => {
                if let Some((start_y, start_height)) = self.bottom.resize {
                    self.bottom.height = Some(start_height + (start_y - pos.y));
                }
                true
            }
            Event::PointerMoved(_) if self.bottom.pressed => true,
            Event::MouseWheel { .. } if ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| self.over_bottom_panel(p) && !self.over_popup(ctx, p)) => true,
            _ => false,
        }
    }

    /// The Problems filter field has the keyboard.
    fn filter_has_keyboard(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.has_focus(ui::bottom_panel::filter_id()))
    }

    /// A press in the panel: its top edge resizes it, a button of the strip does its
    /// thing, anywhere else gives the keyboard to what is under the pointer.
    fn panel_press(&mut self, ctx: &egui::Context, pos: Pos2, button: PointerButton) {
        if button == PointerButton::Primary && self.bottom_resize_zone().is_some_and(|z| z.contains(pos)) {
            let height = self.bottom.rect.map_or(0.0, |r| r.height());
            self.bottom.resize = Some((pos.y, height));
            return;
        }
        let primary = button == PointerButton::Primary;
        match self.bottom.hits.at(pos) {
            Some(Hit::Tab(id)) if button == PointerButton::Middle => self.close_terminal(id),
            Some(Hit::Tab(id)) if primary => self.select_terminal(id),
            Some(Hit::CloseTab(id)) if primary => self.close_terminal(id),
            // The button of the view shown goes back to the terminals.
            Some(Hit::Problems) if primary => {
                if self.bottom.view == View::Problems {
                    self.show_panel(ctx);
                } else {
                    self.show_problems();
                }
            }
            Some(Hit::Git) if primary => {
                if self.bottom.view == View::Git {
                    self.show_panel(ctx);
                } else {
                    self.show_git_output(ctx);
                }
            }
            Some(Hit::New) if primary => {
                self.new_terminal(ctx, false);
            }
            Some(Hit::Split) if primary => self.split_terminal(ctx),
            Some(Hit::Close) if primary => self.hide_panel(),
            Some(Hit::Scope) if primary => {
                let scope = match self.bottom.problems.scope {
                    problems::Scope::File => problems::Scope::Workspace,
                    problems::Scope::Workspace => problems::Scope::File,
                };
                self.set_scope(scope);
            }
            Some(Hit::Severity(s)) if primary => {
                self.bottom.problems.toggle(s);
                self.bottom.mark_dirty();
            }
            // Clicked into: egui focuses the field.
            Some(Hit::Filter) => self.set_focus(Focus::Problems),
            Some(_) => {}
            None => {
                let in_strip = self.bottom.hits.strip.is_some_and(|r| r.contains(pos));
                let focus = match (self.bottom.view, in_strip) {
                    (View::Terminals, false) => self.bottom.terminal_at(pos).map_or_else(|| self.bottom.focus(), Focus::Terminal),
                    (View::Terminals, true) => self.bottom.focus(),
                    (View::Git, _) => self.bottom.focus(),
                    (View::Problems, _) => Focus::Problems,
                };
                self.set_focus(focus);
            }
        }
    }

    // Drawing.

    /// Draw the panel into `rect` and take what it asks for.
    pub(super) fn show_bottom_panel(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        self.sync_problem_context();
        // (A session can bring the panel back showing it, or its terminals: a new one, and
        // Problems if it doesn't start.)
        if self.bottom.view == View::Git {
            self.bottom.git_output(&ctx, self.config.terminal.scrollback, true);
        }
        if self.bottom.view == View::Terminals && self.bottom.tabs.tabs.is_empty() {
            // (The keyboard stays where it is.)
            let focus = self.focus;
            if self.new_terminal(&ctx, false).is_some() {
                self.set_focus(focus);
            } else {
                self.bottom.view = View::Problems;
            }
        }
        let chrome = Chrome::from_editor(&self.editor);
        let theme = crate::popup::PopupTheme::from_editor(&self.editor);
        let mut font = self.grid_fonts.sidebar_font_id(false);
        font.size = self.status_font_size + 1.0;
        // The list's font: the sidebar's, or the editor's (`[terminal] problems_font`).
        let list = if self.problems_proportional {
            let mut font = self.grid_fonts.sidebar_font_id(false);
            font.size = self.explorer.font_size;
            (font, self.explorer.font_size, side_bar::row_height(self.explorer.font_size))
        } else {
            (self.grid_fonts.font_id(false, false).0, self.grid_fonts.size, self.renderer.metrics().height)
        };
        let look = PanelLook {
            chrome: &chrome,
            font,
            strip_height: self.tab_height(),
            badge: self.bottom.problems.badge(),
            colors: self.problem_colors(),
            field: [rgb(self.editor.default_colors.bg), theme.fg, theme.accent],
            list,
            terminal: Look {
                fonts: self.grid_fonts.terminal(),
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
            focus: self.focus,
            // (Not while the quit dialog is up: it has the keyboard.)
            keys: self.quit_question.is_none(),
            hold_size: self.dragging_edge(&ctx),
            bar_drag: self.scrollbars.dragging(),
            covered: &self.popup_rects,
        };
        let out = self.bottom.show(ui, rect, &look, &mut self.icons);
        // What the views asked for.
        if let Some(id) = out.pressed {
            self.set_focus(Focus::Terminal(id));
        }
        self.term_bars.extend(out.bars);
        for (target, dir) in out.links {
            self.open_term_link(&ctx, target, dir);
        }
        for action in out.actions {
            self.problems_action(action);
        }
    }

    // The status bar follows the focus (the title stays the editor's, as VS Code's).

    /// The focused terminal's tab title, or "Problems" or "Git", while the panel has the keyboard.
    pub(super) fn focus_label(&self) -> Option<String> {
        match self.focus {
            Focus::Terminal(id) if self.bottom.git == Some(id) => Some("Git".into()),
            Focus::Terminal(id) => self.bottom.tabs.get(id).map(TabState::title),
            Focus::Agent(id) => self.agents.data.get(&id).map(|t| t.shown_title().to_owned()),
            Focus::Problems => Some("Problems".into()),
            _ => None,
        }
    }

    /// A terminal has the keyboard.
    pub(super) fn terminal_focused(&self) -> bool {
        self.focus.in_terminal()
    }

    /// The focused panel terminal (the bottom panel's or the agent's).
    pub(super) fn focused_terminal(&self) -> Option<&TerminalView> {
        match self.focus {
            Focus::Terminal(id) => self.bottom.views.get(&id),
            Focus::Agent(id) => self.agents.views.get(&id),
            _ => None,
        }
    }

    /// Edit › Find and friends: the focused terminal's find bar, or Problems' filter.
    pub(super) fn panel_find(&mut self, action: &str) {
        match self.focus {
            Focus::Terminal(id) | Focus::Agent(id) => {
                let views = if self.focus.in_agent() { &mut self.agents.views } else { &mut self.bottom.views };
                if let Some(v) = views.get_mut(&id) {
                    match action {
                        "find" => v.open_find(),
                        _ => {
                            v.terminal().search_step(action == "find_next");
                        }
                    }
                }
            }
            Focus::Problems if action == "find" => self.bottom.focus_filter = true,
            _ => {}
        }
    }

    // Sessions.

    /// The panel's part of a session.
    pub(super) fn panel_session(&self) -> Option<PanelSession> {
        if !self.panel_enabled {
            return None;
        }
        let (terminals, current, split) = self.bottom.tabs.session();
        let terminals = terminals.into_iter().map(|t| TerminalSession { dir: t.dir, text: t.text }).collect();
        Some(PanelSession {
            shown: self.bottom.shown,
            height: self.bottom.rect.map_or_else(|| self.bottom.height.unwrap_or(0.0), |r| r.height()).round(),
            view: match self.bottom.view {
                View::Problems => "problems",
                View::Git => "git",
                View::Terminals => "terminal",
            }
            .into(),
            terminals,
            current,
            split,
        })
    }

    /// A loaded session's panel: shown as it was, with what it showed, and its terminals: new
    /// shells, in the folders the old ones were in, under their last lines. Terminals already
    /// open stay, and stand in for the session's in the same folders. (The Git output comes back empty.)
    pub(super) fn apply_panel_session(&mut self, ctx: &egui::Context, p: &PanelSession) {
        if !self.panel_enabled {
            return;
        }
        self.restore_terminals(ctx, p);
        self.bottom.view = match p.view.as_str() {
            "git" => View::Git,
            "terminal" => View::Terminals,
            _ => View::Problems,
        };
        if p.height >= 1.0 {
            self.bottom.height = Some(p.height);
        }
        if p.shown {
            self.bottom.shown = true;
        } else {
            self.hide_panel();
        }
    }

    fn restore_terminals(&mut self, ctx: &egui::Context, p: &PanelSession) {
        if p.terminals.is_empty() {
            return;
        }
        self.bottom.read_dirs();
        let open: Vec<(u64, Option<PathBuf>)> = self.bottom.tabs.tabs.iter().filter(|t| !t.exited).map(|t| (t.id, t.dir.clone())).collect();
        let found = super::session::already_open(&p.terminals, &open, |saved, (_, dir)| dir.as_deref() == Some(std::path::Path::new(&saved.dir)));
        let mut ids: Vec<Option<u64>> = Vec::new();
        for (saved, at) in p.terminals.iter().zip(found) {
            ids.push(match at {
                Some(i) => Some(open[i].0),
                None => {
                    let dir = self.session_folder(&saved.dir);
                    let text = if self.config.terminal.restore_scrollback == 0 { "".into() } else { saved.text.clone() };
                    self.add_terminal(ctx, dir, false, text)
                }
            });
        }
        let id_of = |at: Option<usize>| at.and_then(|i| ids.get(i).copied().flatten());
        self.bottom.tabs.show(id_of(p.current), id_of(p.split));
    }

    /// The folder a session names, or the explorer's when it is gone.
    pub(super) fn session_folder(&self, saved: &str) -> Option<PathBuf> {
        let dir = PathBuf::from(saved);
        if dir.is_dir() {
            return Some(dir);
        }
        log::warn!("session: {saved} is gone, using the explorer's folder");
        Some(self.start_folder())
    }
}

fn scope_named(name: &str) -> Option<problems::Scope> {
    match name {
        "file" => Some(problems::Scope::File),
        "workspace" => Some(problems::Scope::Workspace),
        _ => None,
    }
}
