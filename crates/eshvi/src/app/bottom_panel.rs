//! The bottom panel: terminals, Problems and what git said, under the status bar. What it holds
//! and how it is drawn is `ui::bottom_panel`, as in Eshvi-n. Here is what its keys, clicks and
//! commands do.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed_proto::{Build, Command, Diagnostic, Do, Found, Jump, Pane, Panel, Pos, Problem, Severity, Side, ViewId};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Sense};
use ui::bottom_panel::{self, clamp_height, BottomPanel, Hit, PanelLook, View};
use ui::decorations::DecoColors;
use ui::focus::{self, Dir, Focus, Region};
use ui::fonts::GridFonts;
use ui::links::{self, Target};
use ui::popup::PopupTheme;
use ui::problems::{self, Scope};
use ui::renderer::{rgb, GridRenderer};
use ui::scrollbar;
use ui::style::Chrome;
use ui::terminal_view::{self, TerminalView};
use ui::{side_bar, tree_view};

use super::Window;
use crate::config;
use crate::menu::Act;
use crate::splits::Placed;

/// The panel, and what the window has with it.
pub struct Bottom {
    pub panel: BottomPanel,
    /// The engine was told to say what all problems are.
    listing: bool,
    /// The scroll bars of the terminals that were drawn in this frame.
    pub bars: Vec<scrollbar::Target>,
}

impl Bottom {
    pub fn new() -> Self {
        Self { panel: BottomPanel::new(), listing: false, bars: Vec::new() }
    }
}

/// A server's problem as the list has it.
fn item(file: &Path, d: &Diagnostic) -> problems::Item {
    problems::Item { source: d.source.clone(), code: d.code.clone(), ..place(file, d.start, d.severity, &d.message) }
}

fn place(file: &Path, at: Pos, severity: Severity, text: &str) -> problems::Item {
    problems::Item {
        file: file.to_owned(),
        lnum: at.line as usize + 1,
        col: at.byte as usize + 1,
        severity: match severity {
            Severity::Error => problems::Severity::Error,
            Severity::Warning => problems::Severity::Warn,
            Severity::Info | Severity::Hint => problems::Severity::Info,
        },
        message: text.to_owned(),
        source: String::new(),
        code: String::new(),
    }
}

fn dir_of(side: Side) -> Dir {
    match side {
        Side::Left => Dir::Left,
        Side::Right => Dir::Right,
        Side::Up => Dir::Up,
        Side::Down => Dir::Down,
    }
}

/// The split at the edge that the keyboard comes in at, going `dir`: the active one if it is
/// there, else the first.
fn entered(placed: &[Placed], active: Option<ViewId>, dir: Dir) -> Option<ViewId> {
    // (How far from that edge.)
    let far = |p: &Placed| match dir {
        Dir::Right => p.text.min.x,
        Dir::Left => -p.text.max.x,
        Dir::Up => -p.text.max.y,
        Dir::Down => p.text.min.y,
    };
    let edge = placed.iter().map(far).min_by(f32::total_cmp)?;
    let there: Vec<ViewId> = placed.iter().filter(|p| far(p) - edge < 1.0).map(|p| p.view).collect();
    active.filter(|a| there.contains(a)).or(there.first().copied())
}

/// Start a program in a terminal, under the text `before`.
pub(super) fn spawn(config: &config::Terminal, ctx: &egui::Context, argv: Vec<String>, cwd: PathBuf, env: Vec<(String, String)>, size: term::Size, before: Option<String>) -> std::io::Result<term::Terminal> {
    let mut options = term::SpawnOptions::new(argv, size);
    options.cwd = Some(cwd);
    // (Its own name, which `[terminal] env` can still change.)
    options.env = [("TERM_PROGRAM".to_owned(), "eshvi".to_owned())].into_iter().chain(env).collect();
    options.before = before;
    options.scrollback = config.scrollback;
    options.keys = term::keys::KeyOptions { option_as_meta: config.option_as_meta };
    options.wake = Some(Arc::new(super::repaint(ctx)));
    term::Terminal::spawn(options)
}

impl Window {
    /// The panel's height, with the text and the status bar in the rest of `available`.
    pub(super) fn bottom_height(&self, available: f32) -> f32 {
        if !self.bottom.panel.shown {
            return 0.0;
        }
        let rows = self.config.terminal.height.clamp(3, 100);
        clamp_height(self.bottom.panel.height, rows, self.renderer.metrics().height, self.strip_height(), available).round()
    }

    // The keyboard.

    /// A panel that is gone hasn't the keyboard any more, and a field of one has it with its panel.
    pub(super) fn sync_focus(&mut self, ctx: &egui::Context) {
        let panel = &self.bottom.panel;
        let there = match self.focus {
            Focus::Terminal(id) => panel.shown && panel.shown_terminals().contains(&id) && panel.views.contains_key(&id),
            Focus::Problems => panel.shown && matches!(panel.view, View::Problems | View::Found),
            Focus::Agent(id) => self.agents.panel.shown && self.agents.panel.tabs.current == Some(id),
            _ => true,
        };
        if !there {
            self.set_focus(Focus::Editor);
        }
        // (What an agent is in the place of can't have it. A command line can, or a question.)
        let under = matches!(self.focus, Focus::Editor | Focus::Terminal(_) | Focus::Problems | Focus::Diff);
        if let Some(id) = self.agents.panel.tabs.current.filter(|_| under && self.agent_maximized() && self.editor.cmdline.is_empty()) {
            self.set_focus(Focus::Agent(id));
        }
        if self.focus != Focus::Problems {
            ctx.memory_mut(|m| m.surrender_focus(bottom_panel::filter_id()));
        }
    }

    /// `:Panel` and its like, and the menus'. One that shows a panel gives it the keyboard; when
    /// it has that already, the panel goes.
    pub(super) fn toggle_panel(&mut self, ctx: &egui::Context, what: Panel) {
        let view = match what {
            Panel::Explorer => return self.toggle_side(side_bar::SideView::Explorer),
            Panel::Preview { beside } => return self.toggle_page(beside),
            Panel::Outline(what) => return self.outline_command(what),
            Panel::CancelGit => return self.cancel_git(),
            Panel::Log => return self.open_log(),
            Panel::SourceControl => return self.toggle_side(side_bar::SideView::Git),
            Panel::NewTerminal => return self.new_terminal(ctx, false),
            Panel::Agent => return self.toggle_agents(ctx),
            Panel::NewAgent => return self.new_agent(ctx, None),
            Panel::MaximizeAgent => return self.maximize_agents(ctx),
            Panel::SendToAgent(lines) => return self.send_active(lines),
            Panel::ProposedEdit => return self.show_proposals(ctx),
            Panel::Found(what) if what != Pane::Toggle => return self.pane_command(ctx, View::Found, what),
            Panel::BuildOutput(what) if what != Pane::Toggle => return self.pane_command(ctx, View::Build, what),
            // (Behind the agent it isn't seen: it is wanted, not hidden.)
            _ if self.agent_maximized() => {
                self.reveal_text();
                self.bottom.panel.shown = false;
                return self.toggle_panel(ctx, what);
            }
            // (Whatever it shows.)
            Panel::Bottom if self.bottom.panel.shown => return self.hide_panel(),
            Panel::Bottom | Panel::Terminal => View::Terminals,
            Panel::Problems => View::Problems,
            Panel::Found(_) => View::Found,
            Panel::BuildOutput(_) => View::Build,
            Panel::GitOutput => View::Git,
        };
        let shows = self.bottom.panel.shown && self.bottom.panel.view == view;
        if shows && self.focus.in_panel() {
            self.hide_panel();
        } else {
            self.show_in_panel(ctx, view);
        }
    }

    /// Show this in the panel, with the keyboard. The terminals are a new one when there is none.
    pub(super) fn show_in_panel(&mut self, ctx: &egui::Context, view: View) {
        match view {
            View::Terminals if self.bottom.panel.tabs.tabs.is_empty() => {
                // (It says why when it doesn't start.)
                self.new_terminal(ctx, false);
                return;
            }
            View::Terminals => drop(self.bottom.panel.show_terminals()),
            View::Git => drop(self.bottom.panel.git_output(ctx, self.config.terminal.scrollback, true)),
            View::Build => drop(self.bottom.panel.build_output(ctx, self.config.terminal.scrollback, true)),
            View::Problems => {}
            // (Also with nothing in it yet it has its button.)
            View::Found => drop(self.bottom.panel.found_title.get_or_insert_default()),
        }
        self.bottom.panel.shown = true;
        self.bottom.panel.view = view;
        self.set_focus(self.bottom.panel.focus());
    }

    /// Of what comes up by itself: a list, or what a build said.
    fn pane_command(&mut self, ctx: &egui::Context, view: View, what: Pane) {
        let panel = &mut self.bottom.panel;
        let shows = panel.shown && panel.view == view;
        match what {
            Pane::Hide if shows => self.hide_panel(),
            // (A build has ended, say, and something is typed in a terminal: the list has its
            // button there.)
            Pane::Show if !self.focus.in_panel() => (panel.shown, panel.view) = (true, view),
            Pane::Focus if shows && self.focus.in_panel() => self.set_focus(Focus::Editor),
            Pane::Focus => self.show_in_panel(ctx, view),
            _ => {}
        }
    }

    pub(super) fn hide_panel(&mut self) {
        self.bottom.panel.shown = false;
        if self.focus.in_panel() {
            self.set_focus(Focus::Editor);
        }
    }

    /// `Ctrl-w h` and its like, where there is no split that way.
    pub(super) fn leave_text(&mut self, side: Side) {
        // (It may have gone elsewhere since the key.)
        if self.focus == Focus::Editor {
            self.navigate(dir_of(side));
        }
    }

    /// ⌃h/j/k/l in a panel or the diff view, if it isn't for the program in a terminal.
    pub(super) fn takes_navigation(&self, key: Key, m: Modifiers) -> Option<Dir> {
        let dir = Dir::from_key(key).filter(|_| m.ctrl && !m.shift && !m.alt && !m.mac_cmd)?;
        let keeps = |view: &TerminalView| focus::keeps_ctrl_hjkl(view.foreground_process().as_deref(), &self.config.terminal.keep_ctrl_hjkl);
        match self.focus {
            Focus::Editor => None,
            Focus::Terminal(_) | Focus::Agent(_) => (!self.focused_terminal().is_some_and(keeps)).then_some(dir),
            Focus::Side | Focus::Problems | Focus::Diff => Some(dir),
        }
    }

    /// Give the keyboard to what is in this direction.
    pub(super) fn navigate(&mut self, dir: Dir) {
        let tabs = &self.bottom.panel.tabs;
        // (Between two terminals first.)
        if let (Focus::Terminal(id), Some(left), Some(right)) = (self.focus, tabs.current, tabs.split) {
            match dir {
                Dir::Right if id == left => return self.set_focus(Focus::Terminal(right)),
                Dir::Left if id == right => return self.set_focus(Focus::Terminal(left)),
                _ => {}
            }
        }
        let present = focus::Present { side: self.explorer.visible, panel: self.bottom.panel.shown, agent: self.config.agent.enabled && self.agents.panel.on_screen() };
        let mut to = focus::neighbour(self.focus.region(), dir, present);
        // (A large agent panel is beside the side bar. To the text, that comes back.)
        if to == Some(Region::Editor) && self.agent_maximized() {
            if self.focus == Focus::Side {
                to = Some(Region::Agent);
            } else {
                self.reveal_text();
            }
        }
        match to {
            Some(Region::Side) => self.set_focus(Focus::Side),
            Some(Region::Panel) => self.set_focus(self.bottom.panel.focus()),
            Some(Region::Editor) => {
                self.set_focus(Focus::Editor);
                let active = self.frame.as_ref().map(|f| f.active);
                if let Some(view) = entered(&self.splits.placed, active, dir).filter(|v| Some(*v) != active && self.diff.is_none()) {
                    self.send(Command::FocusView(view));
                }
            }
            Some(Region::Agent) => {
                if let Some(id) = self.agents.panel.tabs.current {
                    self.set_focus(Focus::Agent(id));
                }
            }
            None => {}
        }
    }

    pub(super) fn focused_terminal(&self) -> Option<&TerminalView> {
        match self.focus {
            Focus::Terminal(id) => self.bottom.panel.views.get(&id),
            Focus::Agent(id) => self.agents.panel.views.get(&id),
            _ => None,
        }
    }

    pub(super) fn focused_terminal_mut(&mut self) -> Option<&mut TerminalView> {
        match self.focus {
            Focus::Terminal(id) => self.bottom.panel.views.get_mut(&id),
            Focus::Agent(id) => self.agents.panel.views.get_mut(&id),
            _ => None,
        }
    }

    /// The keys are for the terminal or the agent that has the focus: no question has them, nor
    /// a picker. (A terminal's own field is the terminal's affair.)
    pub(super) fn terminals_have_keys(&self, ctx: &egui::Context) -> bool {
        let finding = |id| self.focused_terminal().is_some_and(|v| v.find_id() == id);
        let elsewhere = self.picker.is_open() || ctx.memory(|m| m.focused()).is_some_and(|id| !finding(id));
        self.questions.is_empty() && self.dialog.is_none() && !elsewhere
    }

    pub(super) fn terminal_look<'a>(&self, fonts: &'a GridFonts, chrome: &Chrome) -> terminal_view::Look<'a> {
        let config = &self.config.terminal;
        terminal_view::Look {
            fonts,
            linespace: 0.0,
            fg: rgb(self.theme.foreground),
            bg: chrome.panel,
            accent: chrome.accent,
            ansi: self.editor.term_colors,
            option_as_meta: config.option_as_meta,
            blink: self.blink.enabled,
            copy_on_select: config.copy_on_select,
            middle_click_paste: config.middle_click_paste,
        }
    }

    /// A menu's item while the panel has the keyboard. Whether it was for the panel.
    pub(super) fn act_in_panel(&mut self, act: Act) -> bool {
        if let Some(view) = self.focused_terminal_mut().filter(|_| matches!(act, Act::Do(Do::Find | Do::FindNext | Do::FindPrevious))) {
            match act {
                Act::Do(Do::Find) => view.open_find(),
                _ => drop(view.terminal().search_step(act == Act::Do(Do::FindNext))),
            }
            return true;
        }
        let panel = &mut self.bottom.panel;
        match (self.focus, act) {
            (Focus::Problems, Act::Do(Do::Find)) => panel.focus_filter = true,
            (Focus::Problems, Act::Do(Do::FindNext | Do::FindPrevious)) => {}
            // (The outputs have no tab, as Problems hasn't.)
            (Focus::Terminal(id), Act::Close) if panel.tabs.get(id).is_some() => self.close_terminal(id),
            (Focus::Terminal(_) | Focus::Problems, Act::Close) => self.hide_panel(),
            // (What it is at goes on: its tab's "×" ends it.)
            (Focus::Agent(_), Act::Close) => self.hide_agents(),
            _ => return false,
        }
        true
    }

    /// A key while Problems has the keyboard.
    pub(super) fn problems_key(&mut self, key: Key, modifiers: Modifiers) {
        if key == Key::Slash && !modifiers.any() {
            self.bottom.panel.focus_filter = true;
            return;
        }
        for action in self.bottom.panel.list().tree.key(key, modifiers) {
            self.problems_action(action);
        }
    }

    // Terminals.

    /// The folder that a new terminal is in: the explorer's, or the file's, or home.
    pub(super) fn terminal_folder(&self) -> PathBuf {
        let own = self.explorer.active().map(Path::to_path_buf);
        let folder = own.or_else(|| self.active_path().and_then(|p| p.parent().map(Path::to_path_buf)));
        folder.filter(|f| f.is_dir()).unwrap_or_else(|| self.folders.home().to_owned())
    }

    /// Start a terminal, shown (`beside` the one that is) and with the keyboard.
    fn new_terminal(&mut self, ctx: &egui::Context, beside: bool) {
        self.terminal_in(ctx, self.terminal_folder(), beside);
    }

    pub(super) fn terminal_in(&mut self, ctx: &egui::Context, dir: PathBuf, beside: bool) {
        if let Some(id) = self.add_terminal(ctx, dir, beside, "".into()) {
            self.bottom.panel.shown = true;
            self.bottom.panel.view = View::Terminals;
            self.set_focus(Focus::Terminal(id));
        }
    }

    /// Start a terminal under the `text` that was in one. Why not, if it doesn't start.
    pub(super) fn add_terminal(&mut self, ctx: &egui::Context, dir: PathBuf, beside: bool, text: Arc<str>) -> Option<u64> {
        let config = &self.config.terminal;
        let size = term::Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        let before = (!text.is_empty()).then(|| format!("{text}{}", bottom_panel::RESTORED));
        match spawn(config, ctx, term::shell_argv(config.shell.as_deref(), &config.shell_args), dir, vec![self.seat.env()], size, before) {
            Ok(started) => Some(self.bottom.panel.add_terminal(started, beside, text)),
            Err(e) => {
                self.complain(&format!("A terminal can't be started: {e}"));
                None
            }
        }
    }

    fn select_terminal(&mut self, id: u64) {
        self.bottom.panel.tabs.select(id);
        self.bottom.panel.shown = true;
        self.bottom.panel.view = View::Terminals;
        self.set_focus(Focus::Terminal(id));
    }

    /// The terminal `step` places after the one that shows.
    pub(super) fn step_terminal(&mut self, step: isize) {
        let tabs = &self.bottom.panel.tabs;
        if let Some(id) = tabs.cycle(tabs.current, step) {
            self.select_terminal(id);
        }
    }

    /// A terminal beside the one that shows; there is one already: that has the keyboard.
    fn split_terminal(&mut self, ctx: &egui::Context) {
        match self.bottom.panel.tabs.split {
            Some(id) => self.select_terminal(id),
            None => self.new_terminal(ctx, true),
        }
    }

    pub(super) fn close_current_terminal(&mut self) {
        let focused = Some(self.focus).and_then(|f| if let Focus::Terminal(id) = f { Some(id) } else { None });
        let tabs = &self.bottom.panel.tabs;
        if let Some(id) = focused.filter(|id| tabs.get(*id).is_some()).or(tabs.current) {
            self.close_terminal(id);
        }
    }

    /// End a terminal and what runs in it. With none left the panel goes.
    fn close_terminal(&mut self, id: u64) {
        let had = self.focus == Focus::Terminal(id);
        let left = self.bottom.panel.tabs.remove(id);
        self.bottom.panel.views.remove(&id);
        if !left && self.bottom.panel.view == View::Terminals {
            self.hide_panel();
        } else if had {
            self.set_focus(self.bottom.panel.focus());
        }
    }

    /// Hear of the terminals; those whose shell ended well are closed.
    pub(super) fn follow_terminals(&mut self, ctx: &egui::Context) {
        let drawn = self.bottom.panel.shown && !self.agent_maximized();
        for id in self.bottom.panel.tick(ctx, drawn) {
            self.close_terminal(id);
        }
    }

    // Problems.

    pub(super) fn set_problems(&mut self, files: &[(PathBuf, Vec<Problem>)]) {
        self.claude.problems = files.to_vec();
        let items = files.iter().flat_map(|(file, of)| of.iter().map(|d| item(file, &d.is)));
        self.bottom.panel.problems.model.set(items.collect());
        self.bottom.panel.mark_dirty();
    }

    /// The places that `]q` goes through, and which of them it is at.
    pub(super) fn set_found(&mut self, found: Found) {
        let deco = DecoColors::from_editor(&self.editor);
        let panel = &mut self.bottom.panel;
        let (model, places) = (&mut panel.found.model, &found.places);
        // (Of what a search found nothing is said to be wrong.)
        model.plain = places.iter().all(|p| p.severity.is_none());
        model.set_in_order(places.iter().map(|p| place(&p.path, p.pos, p.severity.unwrap_or(Severity::Info), &p.text)).collect());
        panel.found_title = Some(found.title);
        panel.mark_dirty();
        if let Some(at) = found.at {
            panel.found.select(at, bottom_panel::numbers([deco.error, deco.warning, deco.info]));
        }
    }

    /// `:make` runs, says something, or has ended.
    pub(super) fn follow_build(&mut self, ctx: &egui::Context, news: Build) {
        let (panel, scrollback) = (&mut self.bottom.panel, self.config.terminal.scrollback);
        match news {
            Build::Began { what, folder } => panel.build_began(ctx, scrollback, &what, &folder),
            Build::Said(said) => panel.build_said(ctx, scrollback, &said),
            Build::Ended { ok, how } => panel.build_ended(ctx, scrollback, ok, &how),
        }
    }

    /// The problems are only listed while that is of use. The lists know the file and the folders.
    fn follow_problems(&mut self) {
        let shows = self.bottom.panel.shown && self.bottom.panel.view == View::Problems;
        // (An agent can ask for them at any time.)
        let listing = shows || self.claude.connected();
        if listing != self.bottom.listing {
            self.bottom.listing = listing;
            self.send(Command::ListProblems(listing));
        }
        if !self.bottom.panel.shown || !matches!(self.bottom.panel.view, View::Problems | View::Found) {
            return;
        }
        let (current, root, folders) = (self.active_path(), self.explorer.active().map(Path::to_path_buf), self.explorer.folders());
        let model = &mut self.bottom.panel.list().model;
        if (&model.current, &model.root, &model.folders) != (&current, &root, &folders) {
            (model.current, model.root, model.folders) = (current, root, folders);
            self.bottom.panel.mark_dirty();
        }
    }

    fn problems_action(&mut self, action: tree_view::Action) {
        use tree_view::Action;
        match action {
            Action::Accept { id, .. } => {
                let found = self.bottom.panel.view == View::Found;
                let Some((number, item)) = self.bottom.panel.list().item(&id) else { return };
                if found {
                    // (`]q` goes on from there.)
                    self.go_to_text();
                    return self.send(Command::GoToFound(Jump::To(Some(number))));
                }
                let (file, at) = (item.file.clone(), Pos::new(item.lnum as u32 - 1, item.col as u32 - 1));
                self.open_file(file, Some(at));
            }
            Action::Focus => self.set_focus(Focus::Problems),
            Action::FocusEditor => self.set_focus(Focus::Editor),
            _ => {}
        }
    }

    // The mouse.

    /// The panel's top edge is dragged.
    pub(super) fn follow_panel_edge(&mut self, ctx: &egui::Context) {
        let Some((from, height)) = self.bottom.panel.resize else { return };
        let (down, pos) = ctx.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
        match pos {
            Some(pos) if down => self.bottom.panel.height = Some(height + from - pos.y),
            _ => self.bottom.panel.resize = None,
        }
    }

    /// The panel is dragged by what is at `rect`: its edge, or the status bar.
    pub(super) fn drags_panel(&mut self, ui: &egui::Ui, rect: Rect, name: &str) {
        let Some(panel) = self.bottom.panel.rect.filter(|_| self.bottom.panel.shown) else { return };
        let resp = ui.interact(rect, egui::Id::unique(("eshvi-panel-edge", name)), Sense::DRAG);
        if resp.contains_pointer() || self.bottom.panel.resize.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if resp.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) {
            if let Some(pos) = ui.input(|i| i.pointer.latest_pos()) {
                self.bottom.panel.resize = Some((pos.y, panel.height()));
            }
        }
    }

    /// The button went down in the panel: on a button of its strip, or on what gets the keyboard.
    fn press_in_panel(&mut self, ctx: &egui::Context, pos: Pos2, button: PointerButton) {
        let panel = &mut self.bottom.panel;
        let primary = button == PointerButton::Primary;
        match panel.hits.at(pos) {
            Some(Hit::Tab(id)) if button == PointerButton::Middle => self.close_terminal(id),
            Some(Hit::Filter) => self.set_focus(Focus::Problems),
            Some(_) if !primary => {}
            Some(Hit::Tab(id)) => self.select_terminal(id),
            Some(Hit::CloseTab(id)) => self.close_terminal(id),
            // (The button of what shows goes back to the terminals.)
            Some(Hit::Problems) => {
                let view = if panel.view == View::Problems { View::Terminals } else { View::Problems };
                self.show_in_panel(ctx, view);
            }
            Some(Hit::Found) => {
                let view = if panel.view == View::Found { View::Terminals } else { View::Found };
                self.show_in_panel(ctx, view);
            }
            Some(Hit::Build) => {
                let view = if panel.view == View::Build { View::Terminals } else { View::Build };
                self.show_in_panel(ctx, view);
            }
            Some(Hit::Git) => {
                let view = if panel.view == View::Git { View::Terminals } else { View::Git };
                self.show_in_panel(ctx, view);
            }
            Some(Hit::New) => self.new_terminal(ctx, false),
            Some(Hit::Split) => self.split_terminal(ctx),
            Some(Hit::Close) => self.hide_panel(),
            Some(Hit::Scope) => {
                let scope = &mut panel.list().model.scope;
                *scope = if *scope == Scope::File { Scope::Workspace } else { Scope::File };
                panel.mark_dirty();
            }
            Some(Hit::Severity(severity)) => {
                panel.list().model.toggle(severity);
                panel.mark_dirty();
            }
            None => {
                let on = panel.terminal_at(pos).filter(|_| !panel.hits.strip.is_some_and(|s| s.contains(pos)));
                let focus = on.map_or_else(|| panel.focus(), Focus::Terminal);
                self.set_focus(focus);
            }
        }
    }

    // Drawing.

    pub(super) fn show_bottom_panel(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        self.bottom.bars.clear();
        self.follow_problems();
        if !self.bottom.panel.shown {
            return;
        }
        let mut covered = self.edges(&ctx);
        covered.extend(self.bottom.panel.resize_zone());
        let presses: Vec<(Pos2, PointerButton)> = ctx.input(|i| {
            let press = |e: &Event| if let Event::PointerButton { pos, button, pressed: true, .. } = e { Some((*pos, *button)) } else { None };
            i.events.iter().filter_map(press).collect()
        });
        for (pos, button) in presses {
            let free = !covered.iter().any(|r| r.contains(pos)) && !self.scrollbars.dragging();
            // (The filter's field is one over the strip.)
            let on_top = super::popup_at(&ctx, pos) && !self.bottom.panel.hits.filter.is_some_and(|r| r.contains(pos));
            if rect.contains(pos) && free && !on_top {
                self.press_in_panel(&ctx, pos, button);
            }
        }
        // (A press can have closed it.)
        if !self.bottom.panel.shown {
            ctx.request_repaint();
            return;
        }
        // (What is over it has the mouse.)
        if ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| super::popup_at(&ctx, p)) {
            covered.push(Rect::EVERYTHING);
        }
        let chrome = Chrome::from_editor(&self.editor);
        let theme = PopupTheme::from_editor(&self.editor);
        let deco = DecoColors::from_editor(&self.editor);
        let size = self.explorer.font_size;
        let totals = self.decos.totals();
        let look = PanelLook {
            chrome: &chrome,
            font: self.panel_font(false),
            strip_height: self.strip_height(),
            badge: (totals.errors as usize, totals.warnings as usize),
            colors: [deco.error, deco.warning, deco.info],
            field: [rgb(self.theme.background), theme.fg, theme.accent],
            list: (self.panel_font(false), size, side_bar::row_height(size)),
            terminal: self.terminal_look(self.fonts.terminal(), &chrome),
            focus: if self.focused { self.focus } else { Focus::Editor },
            keys: self.terminals_have_keys(&ctx),
            hold_size: self.bottom.panel.resize.is_some() || ctx.dragged_id().is_some(),
            bar_drag: self.scrollbars.dragging(),
            covered: &covered,
        };
        let out = self.bottom.panel.show(ui, rect, &look, &mut self.icons);
        if let Some(zone) = self.bottom.panel.resize_zone() {
            self.drags_panel(ui, zone, "top");
        }
        self.bottom.bars = out.bars;
        if let Some(id) = out.pressed {
            self.set_focus(Focus::Terminal(id));
        }
        for (target, dir) in out.links {
            self.open_link(&ctx, target, dir.as_deref());
        }
        for action in out.actions {
            self.problems_action(action);
        }
    }

    /// Open what was ⌘-clicked in a terminal.
    pub(super) fn open_link(&mut self, ctx: &egui::Context, target: Target, dir: Option<&Path>) {
        match target {
            Target::Url(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            Target::File { path, line, col } => {
                let full = links::resolve(&path, dir, Some(self.folders.home())).unwrap_or_else(|| path.into());
                let at = line.map(|l| Pos::new(l.saturating_sub(1), col.unwrap_or(1).saturating_sub(1)));
                self.open_file(full, at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_comes_in_at_the_nearest_split() {
        let at = |n, x: f32, y: f32| {
            let rect = Rect::from_min_size(Pos2::new(x, y), egui::Vec2::splat(100.0));
            Placed { view: ViewId(n), text: rect, header: rect, edge: rect.max.x }
        };
        // 1 | 2
        // 1 | 3
        let mut all = [at(1, 0.0, 0.0), at(2, 100.0, 0.0), at(3, 100.0, 100.0)];
        all[0].text.max.y = 200.0;
        assert_eq!(entered(&all, Some(ViewId(2)), Dir::Right), Some(ViewId(1)));
        // From below it is one of two: the active one of them, or the first.
        assert_eq!(entered(&all, Some(ViewId(3)), Dir::Up), Some(ViewId(3)));
        assert_eq!(entered(&all, Some(ViewId(2)), Dir::Up), Some(ViewId(1)));
        assert_eq!(entered(&all, Some(ViewId(1)), Dir::Left), Some(ViewId(2)));
        assert_eq!(entered(&[], None, Dir::Left), None);
    }
}
