//! The agent panel: a column on the window's
//! right, full height, with a tab per agent. Each agent is a process on a PTY (`crates/term`)
//! drawn by a `TerminalView`, started in the explorer's folder. `:EshviAgent` only tells the GUI
//! (`gui_panel` with kind "agent"), as `:EshviPanel` does; Neovim keeps what the IDE connection
//! (`ide.lua`) needs: the shown agent's process and folder, which this pushes to it when they
//! change (`Eshvi.agent_set_shown`).
//!
//! The strip (tabs, "+", the history button, the Changes chip, "×") is `agent::paint_strip`.
//! The pieces here that need no window are pure and tested: tab titles (`tab_label`), activity,
//! the tools "+" offers, and the panel's widths.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use super::agent::{most_urgent, paint_strip, AgentButton, Signal, Strip, StripTab};
use crate::agent_status::{self, AgentState, Conversation, StatusFiles};
use super::bottom_panel::TabSet;
use super::*;
use nvim_bridge::gui::{AgentSession, AgentTabSession};
use crate::focus::Focus;
use crate::terminal_view::{Look, TerminalView};

/// How long an agent must print nothing to stop being "running", where the output is all there is.
pub(super) const IDLE: Duration = Duration::from_millis(1500);

/// How long after the user interrupted a running agent, with no hook and no output, it counts
/// as idle (Claude Code runs no Stop hook then).
pub(super) const INTERRUPTED: Duration = Duration::from_secs(2);

/// The environment of an agent's terminal: the configured `base`, where its hooks report, and
/// `ConEmuANSI=ON`: Claude Code sends OSC 9;4 progress reports only to a terminal it knows
/// takes them, by this variable (or by TERM_PROGRAM, which Eshvi-n sets to its own name, and
/// nothing else in Claude keys off ConEmuANSI while that is set). Only agents get it; the
/// bottom panel's terminals do not.
pub(super) fn agent_env(base: &[(String, String)], status: Option<&std::path::Path>) -> Vec<(String, String)> {
    let mut env = base.to_vec();
    if let Some(file) = status {
        env.push((agent_status::ENV.to_owned(), file.to_string_lossy().into_owned()));
        // The edit hooks run this program (`agent_edits`).
        if let Ok(exe) = std::env::current_exe() {
            env.push((agent_status::HOOK_ENV.to_owned(), exe.to_string_lossy().into_owned()));
        }
    }
    env.push(("ConEmuANSI".to_owned(), "ON".to_owned()));
    env
}

/// How long a running agent whose progress went off, with no waiting hook yet, stays running:
/// the hook of a permission prompt may come just after the progress clears.
pub(super) const PROGRESS_SETTLE: Duration = Duration::from_millis(400);

/// An agent "+" can start: the default tool (`[agent] command`) first, then `[agent.commands]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Tool {
    pub name: String,
    pub cmd: Vec<String>,
}

fn basename(program: &str) -> String {
    std::path::Path::new(program).file_name().map_or_else(|| program.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// The tools: the default one (named after its program), then the others by name.
pub(super) fn tools(default: &[String], commands: &BTreeMap<String, Vec<String>>) -> Vec<Tool> {
    let default = if default.is_empty() { vec!["claude".to_owned()] } else { default.to_vec() };
    let default_name = basename(&default[0]);
    let mut out = vec![Tool { name: default_name.clone(), cmd: default }];
    out.extend(commands.iter().filter(|(name, _)| **name != default_name).map(|(name, cmd)| Tool { name: name.clone(), cmd: cmd.clone() }));
    out
}

/// Whether the tool is Claude Code, which reports its state through hooks.
pub(super) fn has_hooks(tool: &Tool) -> bool {
    tool.cmd.first().is_some_and(|p| agent_status::is_claude(p))
}

/// The tool without Claude's `--continue` (the folder's latest conversation).
fn without_continue(tool: &Tool) -> Tool {
    let mut tool = tool.clone();
    if has_hooks(&tool) {
        tool.cmd.retain(|a| a != "--continue" && a != "-c");
    }
    tool
}

/// The command a start runs: the tool's, with Claude Code's hooks (`--settings`, right after the
/// program) when given, the window's `others`, the folders it doesn't start in (`--add-dir`:
/// Claude Code may read them and, as it is allowed, change them), and `extra` arguments for this
/// start only (`--resume`; the tab keeps the plain tool, so its restart doesn't). Claude's
/// `--continue` wins over `--resume`, so a configured one is left out of a resume.
pub(super) fn start_argv(tool: &Tool, extra: &[String], settings: Option<&std::path::Path>, others: &[PathBuf]) -> Vec<String> {
    let mut argv = if extra.iter().any(|a| a == "--resume") { without_continue(tool).cmd } else { tool.cmd.clone() };
    if let (Some(file), true) = (settings, has_hooks(tool)) {
        argv.splice(1..1, ["--settings".to_owned(), file.to_string_lossy().into_owned()]);
    }
    if has_hooks(tool) {
        // (With "=": on its own the option takes every argument after it as a folder.)
        argv.splice(1..1, others.iter().map(|dir| format!("--add-dir={}", dir.to_string_lossy())));
    }
    argv.extend(extra.iter().cloned());
    argv
}

/// What a tab says until the agent sets a title: the tool's name and how many of it were
/// started, "Claude 2".
pub(super) fn default_title(tool: &str, n: usize) -> String {
    let mut chars = tool.chars();
    let first: String = chars.next().into_iter().flat_map(char::to_uppercase).collect();
    format!("{first}{} {n}", chars.as_str())
}

/// Characters a title may start with that aren't part of it: a status glyph (Claude Code's
/// spinner "◐ ", the idle "✳ ", an emoji) and the spaces after it.
fn leading_glyph(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c' | '*' | '\u{B7}')
        || ('\u{2000}'..='\u{2BFF}').contains(&c) // punctuation, arrows, shapes, dingbats, braille
        || ('\u{FE00}'..='\u{FE0F}').contains(&c)
        || ('\u{1F300}'..='\u{1FAFF}').contains(&c) // emoji
}

/// The terminal title an agent set (OSC 0/2) as a tab title:
/// Claude Code sets the session's topic behind a status glyph, so only the text after the glyphs
/// counts. `None` until it is a real title: not empty, a path, "Claude Code" (its default), nor
/// the tool's own name or command.
pub(super) fn tab_label(raw: &str, tool: &Tool) -> Option<String> {
    let text = raw.trim_start_matches(leading_glyph).trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    let lower = text.to_lowercase();
    let mut chars = text.chars();
    let drive = matches!((chars.next(), chars.next(), chars.next()), (Some(d), Some(':'), Some('/' | '\\')) if d.is_ascii_alphabetic());
    let program = tool.cmd.first().map_or_else(String::new, |p| basename(p));
    let not_a_title = text.is_empty()
        || text.starts_with("term://")
        || text.starts_with(['/', '~'])
        || drive
        || lower == "claude code"
        || lower == tool.name.to_lowercase()
        || text == tool.cmd.join(" ")
        || text == program;
    (!not_a_title).then(|| text.to_owned())
}

/// What the terminal and the hooks showed of an agent, as of one look.
#[derive(Default)]
pub(super) struct Seen {
    /// The terminal's output counter.
    pub output: u64,
    /// Its counters of what the user typed, and of the interrupts among it.
    pub typed: u64,
    pub interrupts: u64,
    /// The agent's status file: when it was written and what it said.
    pub hook: Option<(std::time::SystemTime, AgentState)>,
    /// The latest OSC 9;4 progress report of the terminal.
    pub progress: Option<term::Report>,
}

/// An agent's state, and "unseen" once a run the hooks reported ended while the tab was not
/// shown, until it is shown. Only a new reported run can set it again: output never does (a
/// redraw from switching tabs, resizing or focus looks like activity, then quiet), so agents
/// on the output rule, and interrupted ones, never get it.
///
/// Once the agent has reported through its hooks, those are what count. Before that, and for
/// agents without hooks, it is running while output arrives and idle after `IDLE` of none
/// (which can't say waiting).
#[derive(Debug, Default)]
pub(super) struct Activity {
    pub state: AgentState,
    pub unseen: bool,
    output: u64,
    last: Option<Instant>,
    typed: u64,
    interrupts: u64,
    /// When the last report was written: set once the hooks speak.
    report: Option<std::time::SystemTime>,
    /// The user interrupted a running agent (Esc, ⌃C) at this time.
    interrupted: Option<Instant>,
    /// The hooks reported a run (running or waiting) that has not ended yet.
    ran: bool,
    /// The agent made at least one progress report (OSC 9;4): from then on that is what says
    /// running; the hooks are heeded for waiting only.
    progress_ever: bool,
    /// The count of the last report seen, and whether it said work was going on.
    progress_seq: u64,
    progress_on: bool,
    /// When the progress went off with no waiting hook (yet): Idle after `PROGRESS_SETTLE`.
    settle: Option<Instant>,
    /// The last hook, whatever it said: waiting after a progress start means the turn waits.
    hook_last: Option<(std::time::SystemTime, AgentState)>,
    /// Why `state` last changed, for the log.
    pub why: &'static str,
}

impl Activity {
    /// Look at what `seen` shows at `now`. Returns whether `state` or `unseen` changed.
    pub fn update(&mut self, seen: &Seen, now: Instant, shown: bool) -> bool {
        let before = (self.state, self.unseen);
        if seen.progress.is_some() {
            self.progress_ever = true;
        }
        if seen.output != self.output {
            self.output = seen.output;
            self.last = Some(now);
            if self.report.is_none() && !self.progress_ever {
                self.set(AgentState::Running, "output");
            }
        }
        // The user's keys end Waiting: the next hook is the tool's PostToolUse, after it ran.
        // Watched like an interrupt: an answer of "no" ends the turn with no Stop hook, and
        // then it goes quiet; a "yes" keeps the (focused) spinner printing until the hook.
        if seen.typed != self.typed {
            self.typed = seen.typed;
            if self.state == AgentState::Waiting {
                self.set(AgentState::Running, "keys typed");
                if self.report.is_some() && !self.progress_on {
                    self.interrupted = Some(now);
                }
            }
        }
        if seen.interrupts != self.interrupts {
            self.interrupts = seen.interrupts;
            // With progress, Claude clears it by itself when interrupted.
            if self.report.is_some() && self.state == AgentState::Running && !self.progress_ever {
                self.interrupted = Some(now);
            }
        }
        if let Some((stamp, state)) = seen.hook {
            if self.report != Some(stamp) {
                self.report = Some(stamp);
                self.hook_last = Some((stamp, state));
                let why = match state {
                    AgentState::Running => "hook running",
                    AgentState::Waiting => "hook waiting",
                    AgentState::Idle => "hook idle",
                };
                if self.progress_ever && state != AgentState::Waiting {
                    // Progress is the truth for running and idle.
                    log::info!("{why} (ignored: progress decides)");
                } else {
                    self.set(state, why);
                    self.interrupted = None;
                    if state == AgentState::Idle {
                        self.unseen |= self.ran && !shown;
                        self.ran = false;
                    } else {
                        self.ran = true;
                    }
                }
            }
        }
        if let Some(r) = seen.progress.filter(|r| r.seq != self.progress_seq) {
            self.progress_seq = r.seq;
            self.progress_on = r.progress.is_running();
            // The hooks said waiting after this run began: it waits (Claude clears its progress
            // while it asks, and some hooks come just before or after).
            let waiting = self.hook_last.is_some_and(|(stamp, state)| state == AgentState::Waiting && r.started.is_none_or(|s| stamp > s));
            if waiting {
                self.set(AgentState::Waiting, if self.progress_on { "progress on, hook waiting" } else { "progress off, hook waiting" });
                self.ran = true;
            } else if self.progress_on {
                self.set(AgentState::Running, "progress on");
                self.ran = true;
            } else if self.state == AgentState::Running {
                self.settle = Some(now);
            } else if self.state != AgentState::Idle {
                self.set(AgentState::Idle, "progress off");
                self.unseen |= self.ran && !shown;
                self.ran = false;
            }
            self.interrupted = None;
        }
        if let Some(since) = self.settle {
            if self.progress_on || self.state != AgentState::Running {
                self.settle = None;
            } else if now.saturating_duration_since(since) >= PROGRESS_SETTLE {
                // The turn ended: a finished one nobody was looking at gets its dot.
                self.settle = None;
                self.set(AgentState::Idle, "progress off");
                self.unseen |= self.ran && !shown;
                self.ran = false;
            }
        }
        if self.state == AgentState::Running && !self.progress_on && self.quiet_for(now).is_some_and(|(quiet, limit)| quiet > limit) {
            // Quiet by the output rule, or after an interrupt: nothing to see; the user was there.
            self.set(AgentState::Idle, if self.report.is_some() { "quiet after interrupt" } else { "quiet" });
            self.ran = false;
        }
        if shown {
            self.unseen = false;
        }
        (self.state, self.unseen) != before
    }

    /// How long a running agent has been quiet, and how long it may be: output for one that has
    /// no hooks; for one that has, only after an interrupt (no hook comes then).
    fn quiet_for(&self, now: Instant) -> Option<(Duration, Duration)> {
        let since = |t: Instant| now.saturating_duration_since(t);
        match (self.report, self.interrupted, self.last) {
            (None, _, Some(last)) if !self.progress_ever => Some((since(last), IDLE)),
            (Some(_), Some(at), last) => Some((since(last.map_or(at, |l| l.max(at))), INTERRUPTED)),
            _ => None,
        }
    }

    fn set(&mut self, state: AgentState, why: &'static str) {
        if state != self.state {
            self.why = why;
        }
        self.state = state;
    }

    /// The agent stopped (exited): it isn't working any more.
    pub fn stop(&mut self) {
        self.set(AgentState::Idle, "exited");
        self.interrupted = None;
        self.ran = false;
    }

    pub fn running(&self) -> bool {
        self.state == AgentState::Running
    }

    /// How long until a running agent counts as quiet.
    pub fn quiet_in(&self, now: Instant) -> Option<Duration> {
        let settle = self.settle.map(|t| (PROGRESS_SETTLE + Duration::from_millis(20)).saturating_sub(now.saturating_duration_since(t)));
        let quiet = self.quiet_for(now).filter(|_| self.running()).map(|(quiet, limit)| (limit + Duration::from_millis(20)).saturating_sub(quiet));
        [settle, quiet].into_iter().flatten().min()
    }
}

/// The panel's smallest, first and largest width in points, given the `window`'s width and the
/// room left of it (`available`, without the side bar): 20 columns of its font at least;
/// `[agent] width` columns at first, at most 40% of the window;
/// at most what leaves the editor 20 columns (a dragged width may pass the 40%).
pub(super) fn widths(window: f32, available: f32, cols: u32, agent_cell: f32, editor_cell: f32) -> (f32, f32, f32) {
    let margins = 2.0 * style::GAP;
    let min = (20.0 * agent_cell + margins).min(available);
    let max = (available - 20.0 * editor_cell).max(min);
    let first = (cols as f32 * agent_cell + margins).min(0.4 * window).clamp(min, max);
    (min, first, max)
}

/// What changes whether the panel fills the editor's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Maximize {
    /// `:EshviAgent maximize`.
    On,
    /// `:EshviAgent restore`, the strip's button while maximized.
    Off,
    /// The strip's button, a double click on the strip, the View menu, `toggle_maximize`.
    Toggle,
    /// A file opened, the diff view opened, ⌃h to the editor: the editor is needed.
    EditorNeeded,
    /// The panel was hidden: showing it again is the normal column.
    Hidden,
}

/// Whether the panel is maximized after `ev`.
pub(super) fn maximized_after(was: bool, ev: Maximize) -> bool {
    match ev {
        Maximize::On => true,
        Maximize::Toggle => !was,
        Maximize::Off | Maximize::EditorNeeded | Maximize::Hidden => false,
    }
}

/// A second press close to the first in time and place: a double click (egui's events carry
/// no count).
#[derive(Default)]
pub(super) struct DoubleClick {
    last: Option<(Instant, Pos2)>,
}

impl DoubleClick {
    /// A primary press at `pos`: whether it is the second of a double click.
    pub fn press(&mut self, now: Instant, pos: Pos2) -> bool {
        let double = self.last.is_some_and(|(t, p)| now.duration_since(t) <= Duration::from_millis(400) && p.distance(pos) <= 6.0);
        self.last = if double { None } else { Some((now, pos)) };
        double
    }
}

/// A tab: an agent and what the strip says of it.
pub(super) struct AgentTab {
    /// The tool as configured: a restart runs this, also for a tab that was resumed.
    pub tool: Tool,
    /// "Claude 2".
    pub title: String,
    /// The title the agent set, once it is a real one.
    pub label: Option<String>,
    /// The terminal title that `label` was made from.
    seen_title: Option<String>,
    /// Where it was started: relative paths in its output are from here.
    pub cwd: PathBuf,
    pub exited: bool,
    pub activity: Activity,
    /// Where its hooks report (`ESHVI_AGENT_STATUS`); removed with the tab.
    status: Option<PathBuf>,
    /// Claude Code's conversation in it, for a session to resume.
    conversation: Option<Conversation>,
}

impl Drop for AgentTab {
    fn drop(&mut self) {
        if let Some(file) = &self.status {
            agent_status::remove(file);
        }
    }
}

impl AgentTab {
    /// The tab as a session has it.
    fn session(&self) -> AgentTabSession {
        AgentTabSession {
            tool: self.tool.name.clone(),
            cwd: self.cwd.to_string_lossy().into_owned(),
            conversation: self.conversation.as_ref().map(|c| c.id.clone()).unwrap_or_default(),
            transcript: self.conversation.as_ref().map(|c| c.transcript.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }

    /// What the tab says: the agent's title, else "Claude 2".
    pub fn shown_title(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.title)
    }

    /// The terminal's title now: a changed one is looked at again.
    fn follow_title(&mut self, title: Option<String>) {
        if title != self.seen_title {
            self.label = title.as_deref().and_then(|t| tab_label(t, &self.tool));
            self.seen_title = title;
        }
    }
}

/// The "+" menu, open at a place.
struct Chooser {
    pos: Pos2,
    opened: bool,
}

/// What the chooser's entries start.
#[derive(Clone, Copy)]
enum Choice {
    Tool(usize),
    Resume,
}

/// Everything the agent panel holds.
pub(super) struct NativeAgents {
    pub shown: bool,
    pub tools: Vec<Tool>,
    /// Their order, which is shown and what closing shows next (shared with the bottom panel).
    pub tabs: TabSet,
    pub data: HashMap<u64, AgentTab>,
    pub views: HashMap<u64, TerminalView>,
    /// Agents started per tool, for "Claude 3".
    count: HashMap<String, usize>,
    /// What agents get in their environment (Claude Code's IDE connection).
    pub env: Vec<(String, String)>,
    /// The panel as last drawn, the width it had (kept while hidden), and a width to give it
    /// when next drawn (a loaded session's).
    pub rect: Option<Rect>,
    pub last_width: Option<f32>,
    pub force_width: Option<f32>,
    /// The strip's buttons, from the last frame.
    pub buttons: Vec<(Rect, AgentButton)>,
    /// The panel fills the editor's place (not kept across restarts); `last_width` is the width
    /// it goes back to.
    pub maximized: bool,
    strip_click: DoubleClick,
    /// A press began in the panel: its release is the panel's too.
    pub pressed: bool,
    chooser: Option<Chooser>,
    /// The folder of Claude Code's status files, once one was started.
    status: Option<StatusFiles>,
    /// The shown agent's process and folder as `ide.lua` was last told.
    told: Option<Option<(u32, String)>>,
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

impl NativeAgents {
    pub fn new(tools: Vec<Tool>) -> Self {
        Self {
            shown: false,
            tools,
            tabs: TabSet::default(),
            data: HashMap::new(),
            views: HashMap::new(),
            count: HashMap::new(),
            env: Vec::new(),
            rect: None,
            last_width: None,
            force_width: None,
            buttons: Vec::new(),
            maximized: false,
            strip_click: DoubleClick::default(),
            pressed: false,
            chooser: None,
            status: None,
            told: None,
        }
    }

    /// What the title bar's agent toggle shows while the panel is hidden: the most urgent state.
    pub fn signal(&self) -> Option<Signal> {
        most_urgent(self.data.values().map(|t| (t.activity.state, t.activity.unseen)))
    }

    /// The strip's button under `pos` (a tab's "×" before the tab).
    pub fn button_at(&self, pos: Pos2) -> Option<AgentButton> {
        self.buttons.iter().find(|(r, _)| r.contains(pos)).map(|&(_, b)| b)
    }

    /// The tool named `name`.
    fn tool_named(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// The default tool is Claude: the strip has the history button, and "resume" works.
    pub fn can_resume(&self) -> bool {
        self.tools.first().is_some_and(|t| t.name == "claude")
    }

    /// The agent shown (or last shown) when it still runs: its process and folder, which
    /// `ide.lua` sends files to.
    fn shown_process(&self) -> Option<(u32, String)> {
        let id = self.tabs.current?;
        let tab = self.data.get(&id).filter(|t| !t.exited)?;
        Some((self.views.get(&id)?.pid(), tab.cwd.to_string_lossy().into_owned()))
    }

    /// The agents that run as a session has them, and the place of the shown one among them.
    fn session(&self) -> (Vec<AgentTabSession>, Option<usize>) {
        let live: Vec<(u64, &AgentTab)> = self.tabs.tabs.iter().filter_map(|t| Some((t.id, self.data.get(&t.id).filter(|d| !d.exited)?))).collect();
        let current = self.tabs.current.and_then(|id| live.iter().position(|(l, _)| *l == id));
        (live.iter().map(|(_, tab)| tab.session()).collect(), current)
    }

    fn next_title(&mut self, tool: &Tool) -> String {
        let n = self.count.entry(tool.name.clone()).or_insert(0);
        *n += 1;
        default_title(&tool.name, *n)
    }
}

impl VimApp {
    /// The agent panel is on screen.
    pub(super) fn agent_shown(&self) -> bool {
        self.config.agent.enabled && self.agents.shown
    }

    /// The panel is on screen with an agent in it: a region ⌃l can go to.
    pub(super) fn agent_on_screen(&self) -> bool {
        self.config.agent.enabled && self.agents.shown && self.agents.tabs.current.is_some()
    }

    /// The panel fills everything right of the side bar: the editor, its tab pages and the
    /// bottom panel are not drawn (they keep their state and Neovim its size).
    pub(super) fn agent_maximized(&self) -> bool {
        self.config.agent.enabled && self.agents.shown && self.agents.maximized && self.agents.rect.is_some()
    }

    /// Apply `ev` to the maximized state; going back gives the panel the width it had.
    pub(super) fn maximize_event(&mut self, ev: Maximize) {
        let was = self.agents.maximized;
        let now = maximized_after(was, ev);
        if was && !now {
            self.agents.force_width = self.agents.last_width;
        }
        self.agents.maximized = now;
    }

    /// The editor is needed (a file opened, the diff view, ⌃h): the panel goes back to its
    /// column, and the keyboard to the editor when the panel had it.
    pub(super) fn reveal_editor(&mut self) {
        if !self.agents.maximized {
            return;
        }
        self.maximize_event(Maximize::EditorNeeded);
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
        self.maximize_event(ev);
    }

    /// The pointer is over the panel.
    pub(super) fn over_agent(&self, pos: Pos2) -> bool {
        self.config.agent.enabled && self.agents.shown && self.agents.rect.is_some_and(|r| r.contains(pos))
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
        self.agents.shown = false;
        self.maximize_event(Maximize::Hidden);
        self.agents.chooser = None;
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
            let pos = at.unwrap_or_else(|| self.agents.rect.map_or_else(|| ctx.content_rect().right_top() + Vec2::new(-200.0, 60.0), |r| r.left_top() + Vec2::new(20.0, 30.0)));
            self.agents.chooser = Some(Chooser { pos, opened: false });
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
        self.agents.tabs.add(id, false);
        self.agents.data.insert(id, tab);
        self.agents.shown = true;
        if focus {
            self.set_focus(Focus::Agent(id));
        }
        Some(id)
    }

    /// The folder of Claude Code's status files, made when first needed.
    fn status_files(&mut self, ctx: &egui::Context) -> Option<&mut StatusFiles> {
        if self.agents.status.is_none() {
            let wake = ctx.clone();
            self.agents.status = StatusFiles::new(move || wake.request_repaint());
        }
        self.agents.status.as_mut()
    }

    /// The terminal of an agent and its tab (`title`: kept by a restart; `cwd`: a session's,
    /// else the explorer's folder).
    fn spawn_agent(&mut self, ctx: &egui::Context, tool: &Tool, extra: &[String], title: Option<String>, cwd: Option<PathBuf>) -> Option<(u64, AgentTab)> {
        // (Claude Code lists the Eshvi-n processes it can connect to from their lock files.)
        nvim_bridge::remove_stale_ide_locks();
        // Through the terminals' shell, so the agent gets what the user's startup files set
        // (PATH from .bashrc, as in a terminal they'd start it from), not only Eshvi-n's own
        // environment.
        let shell = term::shell_argv(self.config.terminal.shell.as_deref(), &self.config.terminal.shell_args);
        // Claude Code reports its state through hooks (`agent_status`): its settings, and the
        // file it writes to for this agent. The others keep the output rule.
        let status = if has_hooks(tool) { self.status_files(ctx).map(|f| (f.settings().to_path_buf(), f.new_file())) } else { None };
        let cwd = cwd.or_else(|| Some(self.start_folder()));
        let others: Vec<PathBuf> = self.explorer.folders().into_iter().map(|(_, dir)| dir).filter(|dir| cwd.as_ref() != Some(dir)).collect();
        let argv = term::in_shell(shell, &start_argv(tool, extra, status.as_ref().map(|(settings, _)| settings.as_path()), &others));
        let env = agent_env(&self.agents.env, status.as_ref().map(|(_, file)| file.as_path()));
        // The size it will have, roughly: it is set again at the first frame.
        let (cols, rows) = match self.agents.rect {
            Some(r) => (((r.width() / 8.0) as u16).max(20), ((r.height() / 16.0) as u16).max(10)),
            None => (self.config.agent.width.clamp(20, 400) as u16, 40),
        };
        let size = term::Size { cols, rows, cell_w: 8, cell_h: 16 };
        match self.spawn_terminal(ctx, argv.clone(), cwd.clone(), env, size, None) {
            Ok(t) => {
                let view = TerminalView::new(t);
                let id = view.id();
                self.agents.views.insert(id, view);
                let title = title.unwrap_or_else(|| self.agents.next_title(tool));
                let tab = AgentTab {
                    tool: tool.clone(),
                    title,
                    label: None,
                    seen_title: None,
                    cwd: cwd.unwrap_or_default(),
                    exited: false,
                    activity: Activity::default(),
                    status: status.map(|(_, file)| file),
                    conversation: None,
                };
                Some((id, tab))
            }
            Err(e) => {
                // The shell didn't start (an agent missing from PATH is the shell's to say,
                // in the tab). Usually not on the PATH the app got (opened from the Finder).
                let program = argv.first().cloned().unwrap_or_default();
                let why = if on_path(&program) {
                    format!("{program} did not start: {e}")
                } else {
                    format!("{program} is not on PATH ({})", std::env::var("PATH").unwrap_or_default())
                };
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
        let left = self.agents.tabs.remove(id);
        self.agents.views.remove(&id);
        self.agents.data.remove(&id);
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
        self.agents.tabs.replace(old, id);
        self.agents.views.remove(&old);
        self.agents.data.remove(&old);
        self.agents.data.insert(id, tab);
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
        let now = Instant::now();
        let current = self.agents.shown.then_some(self.agents.tabs.current).flatten();
        let mut done = Vec::new();
        let mut next: Option<Duration> = None;
        // The hooks wrote something: their files are read again.
        let reports = self.agents.status.as_mut().is_some_and(StatusFiles::changed);
        for (&id, view) in &self.agents.views {
            let Some(tab) = self.agents.data.get_mut(&id) else { continue };
            let term = view.terminal();
            tab.follow_title(term.title());
            if let Some((code, _)) = term.exit_status() {
                if !tab.exited {
                    tab.exited = true;
                    tab.activity.stop();
                }
                // A clean exit (`/exit`) closes the tab; an error stays readable.
                if code == Some(0) {
                    done.push(id);
                }
            }
            if let Some(c) = tab.status.as_deref().filter(|_| reports).and_then(agent_status::conversation) {
                tab.conversation = Some(c);
            }
            if !tab.exited {
                let hook = tab.status.as_deref().filter(|_| reports).and_then(agent_status::read);
                let seen = Seen { output: term.output_count(), typed: term.typed_count(), interrupts: term.interrupt_count(), hook, progress: term.progress() };
                let was = tab.activity.state;
                tab.activity.update(&seen, now, current == Some(id));
                if tab.activity.state != was {
                    log::info!("agent {id} \"{}\": {was:?} -> {:?} ({})", tab.title, tab.activity.state, tab.activity.why);
                }
                next = [next, tab.activity.quiet_in(now)].into_iter().flatten().min();
            }
            if current != Some(id) {
                crate::terminal_view::drain_hidden(ctx, term);
            }
        }
        for id in done {
            self.close_agent(id);
        }
        if let Some(wait) = next {
            ctx.request_repaint_after(wait);
        }
        self.tell_ide_about_the_shown_agent();
        let agents = self.agents_for_changes();
        self.changes.on_agents(&agents);
        // The hooks wrote (their edit logs too): who changed what is looked at again.
        if reports {
            self.changes.hooks_wrote();
        }
    }

    /// The agents' folders and activity, for the Changes list.
    fn agents_for_changes(&self) -> Vec<crate::changes::AgentInfo> {
        self.agents
            .tabs
            .tabs
            .iter()
            .filter_map(|t| {
                let d = self.agents.data.get(&t.id)?;
                Some(crate::changes::AgentInfo {
                    id: t.id,
                    cwd: d.cwd.to_string_lossy().into_owned(),
                    active: d.activity.running(),
                    title: d.shown_title().to_owned(),
                    status: d.status.clone(),
                })
            })
            .collect()
    }

    /// `Eshvi.agent_pid` (what "send to the agent" goes by: `ide_connected`'s pid is the
    /// agent's process) and the folder its relative paths are in: pushed to Neovim when they
    /// change.
    fn tell_ide_about_the_shown_agent(&mut self) {
        let now = self.agents.shown_process();
        if self.agents.told.as_ref() == Some(&now) || (self.agents.told.is_none() && now.is_none()) {
            return;
        }
        let (pid, cwd) = now.clone().unwrap_or((0, String::new()));
        self.bridge.send(UiCommand::Lua {
            code: "return Eshvi.agent_set_shown and Eshvi.agent_set_shown(...)".into(),
            args: vec![RpcValue::from(pid as i64), RpcValue::from(cwd.as_str())],
        });
        self.agents.told = Some(now);
    }

    // Drawing.

    /// The panel as a column at the window's right, if shown: the strip, then the shown agent's
    /// terminal. Before the editor's area is worked out, so Neovim's size is what is left.
    pub(super) fn show_agent_column(&mut self, ui: &mut egui::Ui) {
        self.agents.buttons.clear();
        if !self.config.agent.enabled || !self.agents.shown || !self.grid_fonts.is_live(ui.ctx()) {
            self.agents.rect = None;
            return;
        }
        let ctx = ui.ctx().clone();
        let chrome = Chrome::from_editor(&self.editor);
        let row = self.tab_height();
        let fonts = self.grid_fonts.agent.as_deref().unwrap_or_else(|| self.grid_fonts.terminal());
        let agent_cell = crate::renderer::EguiGridRenderer::measure(&ctx, fonts, self.linespace).width;
        let available = ui.available_width();
        let (min, first, max) = widths(ctx.content_rect().width(), available, self.config.agent.width.clamp(20, 400), agent_cell, self.renderer.metrics().width);
        let maximized = self.agents.maximized;
        let mut panel = egui::Panel::right("eshvi-agent")
            .resizable(!maximized)
            .default_size(first)
            .size_range(min..=max)
            .frame(egui::Frame::new().fill(chrome.panel));
        if maximized {
            // Everything right of the side bar (past the usual largest width).
            panel = panel.exact_size(available);
        } else if let Some(width) = self.agents.force_width.take() {
            panel = panel.exact_size(width.clamp(min, max));
        }
        let shown = panel.show(ui, |ui| {
            // Fill what the panel is given (else it keeps to its content's minimum, and the
            // width it was asked for is lost).
            ui.set_min_size(ui.available_size());
            let rect = ui.max_rect();
            let strip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), row));
            let content = Rect::from_min_max(Pos2::new(rect.min.x, strip.max.y), rect.max);
            let painter = ui.painter_at(rect);
            let tabs: Vec<StripTab> = self
                .agents
                .tabs
                .tabs
                .iter()
                .filter_map(|t| {
                    let d = self.agents.data.get(&t.id)?;
                    Some(StripTab {
                        id: t.id as i64,
                        title: d.shown_title().to_owned(),
                        current: self.agents.tabs.current == Some(t.id),
                        exited: d.exited,
                        state: d.activity.state,
                        unseen: d.activity.unseen,
                    })
                })
                .collect();
            let mut font = self.grid_fonts.sidebar_font_id(false);
            font.size = self.status_font_size + 1.0;
            let model = Strip {
                tabs: &tabs,
                focused: self.focus.in_agent(),
                content_bg: chrome.panel,
                resume: self.agents.can_resume(),
                changes: self.changes_chip(),
                warning: crate::decorations::DecoColors::from_editor(&self.editor).warning,
                maximized,
            };
            let out = paint_strip(&painter, strip, &model, &chrome, &font, &mut self.icons);
            self.agents.buttons = out.buttons;
            self.hits.agent_strip = Some(strip);
            if out.animating {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            // The shown agent's terminal below it.
            let Some(id) = self.agents.tabs.current else { return };
            let look = Look {
                fonts: self.grid_fonts.agent.as_deref().unwrap_or_else(|| self.grid_fonts.terminal()),
                linespace: self.linespace,
                fg: rgb(self.editor.default_colors.fg),
                bg: chrome.panel,
                accent: chrome.accent,
                ansi: self.editor.term_colors,
                option_as_meta: self.config.terminal.option_as_meta,
                blink: self.blink.enabled,
                copy_on_select: self.config.terminal.copy_on_select,
                middle_click_paste: self.config.terminal.middle_click_paste,
            };
            let hold = self.dragging_edge(&ctx);
            let Some(view) = self.agents.views.get_mut(&id) else { return };
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
            child.set_clip_rect(content.intersect(ui.clip_rect()));
            view.bar_drag = self.scrollbars.dragging();
            view.hold_size = hold;
            view.covered.clone_from(&self.popup_rects);
            // The panel's resize handle reaches into the terminal: a press there resizes,
            // it doesn't start a selection.
            let grab = ctx.global_style().interaction.resize_grab_radius_side;
            view.covered.push(Rect::from_min_max(Pos2::new(rect.min.x - grab, rect.min.y), Pos2::new(rect.min.x + grab, rect.max.y)));
            // (Not while the quit dialog is up: it has the keyboard, and its Esc isn't the agent's.)
            let o = view.show(&mut child, &look, self.focus == Focus::Agent(id) && self.quit_question.is_none());
            let dir = view.link_dir();
            self.term_bars.extend(view.scrollbar_target(&look));
            if o.pressed {
                self.set_focus(Focus::Agent(id));
            }
            if let Some(target) = o.link {
                let dir = dir.or_else(|| self.agents.data.get(&id).map(|t| t.cwd.clone()));
                self.open_term_link(&ctx, target, dir);
            }
        });
        let rect = shown.response.rect;
        self.agents.rect = Some(rect);
        // (Maximized, the width to go back to stays.)
        if !maximized {
            self.agents.last_width = Some(rect.width());
        }
        self.show_agent_chooser(&ctx);
    }

    /// "+"'s menu of tools (and Resume Conversation… for Claude), at the button.
    fn show_agent_chooser(&mut self, ctx: &egui::Context) {
        let Some(chooser) = &mut self.agents.chooser else { return };
        let id = egui::Id::unique("eshvi-agent-chooser");
        let first = !chooser.opened;
        let open = first.then_some(egui::SetOpenCommand::Bool(true));
        let mut chosen = None;
        let names: Vec<String> = self.agents.tools.iter().map(|t| t.name.clone()).collect();
        let resume = self.agents.tools.first().is_some_and(|t| t.name == "claude");
        let shown = egui::Popup::new(id, ctx.clone(), egui::PopupAnchor::Position(chooser.pos), egui::LayerId::new(egui::Order::Foreground, id))
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(egui::containers::menu::menu_style)
            .gap(0.0)
            .open_memory(open)
            .show(|ui| {
                for (i, name) in names.iter().enumerate() {
                    if ui.button(name).clicked() {
                        chosen = Some(Choice::Tool(i));
                    }
                }
                if resume {
                    ui.separator();
                    if ui.button("Resume Conversation…").clicked() {
                        chosen = Some(Choice::Resume);
                    }
                }
            });
        chooser.opened = true;
        if shown.is_none() && !first {
            self.agents.chooser = None;
        }
        if let Some(choice) = chosen {
            self.agents.chooser = None;
            egui::Popup::close_id(ctx, id);
            match choice {
                Choice::Tool(i) => {
                    let tool = self.agents.tools[i].clone();
                    self.start_agent(ctx, &tool, &[], true);
                }
                Choice::Resume => self.resume_agent(ctx),
            }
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
        let Some(rect) = self.agents.rect else { return };
        if pos.x < rect.min.x + 4.0 {
            return;
        }
        let primary = button == PointerButton::Primary;
        match (self.agents.button_at(pos), button) {
            (Some(AgentButton::Tab(id)), PointerButton::Middle) | (Some(AgentButton::CloseTab(id)), PointerButton::Primary) => self.close_agent(id as u64),
            (Some(AgentButton::Tab(id)), PointerButton::Primary) => self.select_agent(id as u64, true),
            (Some(AgentButton::Changes), PointerButton::Primary) => {
                if self.changes.popup {
                    self.changes.popup = false;
                } else {
                    self.changes.open();
                }
            }
            (Some(AgentButton::New), PointerButton::Primary) => {
                let at = self.agents.buttons.iter().find(|(_, b)| *b == AgentButton::New).map(|(r, _)| r.left_bottom());
                self.new_from_button(ctx, at);
            }
            (Some(AgentButton::Resume), PointerButton::Primary) => self.resume_agent(ctx),
            (Some(AgentButton::Maximize), PointerButton::Primary) => self.maximize_agents(ctx, Maximize::Toggle),
            (Some(AgentButton::Hide), PointerButton::Primary) => self.hide_agents(),
            (Some(_), _) => {}
            // The rest of the strip, and the terminal: the keyboard goes to the shown agent.
            (None, _) if primary || button == PointerButton::Secondary => {
                // A double click on the strip's empty part maximizes or restores.
                if primary && self.hits.agent_strip.is_some_and(|s| s.contains(pos)) && self.agents.strip_click.press(Instant::now(), pos) {
                    return self.maximize_agents(ctx, Maximize::Toggle);
                }
                if let Some(id) = self.agents.tabs.current {
                    self.set_focus(Focus::Agent(id));
                }
            }
            (None, _) => {}
        }
    }

    // Sessions.

    /// The panel's part of a session.
    pub(super) fn agent_session(&self) -> Option<AgentSession> {
        if !self.config.agent.enabled {
            return None;
        }
        let (tabs, current) = self.agents.session();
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
            self.agents.tabs.tabs.iter().filter_map(|t| Some((t.id, self.agents.data.get(&t.id).filter(|d| !d.exited)?.session()))).collect();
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
                if self.status_files(ctx).is_some_and(|f| f.open_elsewhere(&c.id)) {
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
            self.agents.tabs.add(id, false);
            self.agents.data.insert(id, tab);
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

/// Whether `program` is found as a command: a path that exists, or a file on `PATH`.
fn on_path(program: &str) -> bool {
    if program.contains('/') {
        return std::path::Path::new(program).exists();
    }
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude() -> Tool {
        Tool { name: "claude".into(), cmd: vec!["claude".into()] }
    }

    #[test]
    fn maximize_follows_its_events() {
        use Maximize::*;
        assert!(maximized_after(false, On) && maximized_after(true, On));
        assert!(maximized_after(false, Toggle) && !maximized_after(true, Toggle));
        // Restore, hiding the panel and every need of the editor end it, from either state.
        for ev in [Off, EditorNeeded, Hidden] {
            assert!(!maximized_after(true, ev) && !maximized_after(false, ev), "{ev:?}");
        }
    }

    #[test]
    fn a_double_click_is_two_presses_close_in_time_and_place() {
        let t0 = Instant::now();
        let at = |x: f32| Pos2::new(x, 10.0);
        let mut c = DoubleClick::default();
        assert!(!c.press(t0, at(100.0)));
        assert!(c.press(t0 + Duration::from_millis(200), at(103.0)));
        // A third press starts again.
        assert!(!c.press(t0 + Duration::from_millis(300), at(103.0)));
        // Too slow, or too far.
        let mut c = DoubleClick::default();
        assert!(!c.press(t0, at(100.0)));
        assert!(!c.press(t0 + Duration::from_millis(900), at(100.0)));
        let mut c = DoubleClick::default();
        assert!(!c.press(t0, at(100.0)));
        assert!(!c.press(t0 + Duration::from_millis(100), at(140.0)));
    }

    #[test]
    fn the_maximize_button_says_what_it_does() {
        assert_eq!(super::super::agent::maximize_label(false), "Maximize Agent Panel");
        assert_eq!(super::super::agent::maximize_label(true), "Restore Agent Panel");
        // Its icons are in the bundled set.
        assert!(crate::icons::codicon("screen-full").is_some() && crate::icons::codicon("screen-normal").is_some());
    }

    #[test]
    fn a_title_loses_its_status_glyph_and_keeps_its_text() {
        let t = claude();
        // Claude Code's spinner while it works, and its idle mark, before the session's topic.
        assert_eq!(tab_label("◐ Fix the bug", &t).as_deref(), Some("Fix the bug"));
        assert_eq!(tab_label("◑ Fix the bug", &t).as_deref(), Some("Fix the bug"));
        assert_eq!(tab_label("✳ Fix the bug", &t).as_deref(), Some("Fix the bug"));
        // So the spinner doesn't change the tab.
        assert_eq!(tab_label("◐ Fix the bug", &t), tab_label("✳ Fix the bug", &t));
        assert_eq!(tab_label("Fix the bug", &t).as_deref(), Some("Fix the bug"));
        // Asterisks, middle dots, emoji, variation selectors and spaces before it go too.
        assert_eq!(tab_label("* Refactor", &t).as_deref(), Some("Refactor"));
        assert_eq!(tab_label("· · Refactor", &t).as_deref(), Some("Refactor"));
        assert_eq!(tab_label("🚀 Deploy it", &t).as_deref(), Some("Deploy it"));
        assert_eq!(tab_label("\u{2699}\u{FE0F} Settings", &t).as_deref(), Some("Settings"));
        assert_eq!(tab_label("   padded   ", &t).as_deref(), Some("padded"));
        // Letters of any script stay.
        assert_eq!(tab_label("✳ שלום עולם", &t).as_deref(), Some("שלום עולם"));
        assert_eq!(tab_label("✳ 修复错误", &t).as_deref(), Some("修复错误"));
        assert_eq!(tab_label("✳ Ünïcode", &t).as_deref(), Some("Ünïcode"));
        // Only the leading glyphs: the rest of the text is kept as it is.
        assert_eq!(tab_label("✳ a ✳ b", &t).as_deref(), Some("a ✳ b"));
    }

    #[test]
    fn a_title_that_is_not_one_leaves_the_tab_as_it_was_named() {
        let t = claude();
        for raw in [
            "",
            "   ",
            // Only glyphs.
            "✳",
            "✳ ",
            "◐ ",
            // Claude Code's own default, whatever the case.
            "Claude Code",
            "✳ Claude Code",
            "claude code",
            // The tool's name and command.
            "claude",
            "Claude",
            "term://~/work//123:claude",
            // Paths.
            "~/work/repo",
            "/usr/local/bin/claude",
            "C:\\Users\\me",
            "d:/work",
        ] {
            assert_eq!(tab_label(raw, &t), None, "{raw:?}");
        }
        // The command with its arguments, and the program's base name.
        let tool = Tool { name: "codex".into(), cmd: vec!["/opt/bin/codex".into(), "--full-auto".into()] };
        assert_eq!(tab_label("/opt/bin/codex --full-auto", &tool), None);
        assert_eq!(tab_label("codex", &tool), None);
        assert_eq!(tab_label("Codex", &tool), None);
        assert_eq!(tab_label("codex --full-auto", &tool).as_deref(), Some("codex --full-auto"));
        // A letter and a colon isn't a drive.
        assert_eq!(tab_label("a: b", &claude()).as_deref(), Some("a: b"));
    }

    #[test]
    fn a_tab_is_named_after_its_tool_until_the_agent_sets_a_title() {
        assert_eq!(default_title("claude", 1), "Claude 1");
        assert_eq!(default_title("claude", 12), "Claude 12");
        assert_eq!(default_title("codex", 2), "Codex 2");
        assert_eq!(default_title("sh", 1), "Sh 1");
        let mut tab = AgentTab {
            tool: claude(),
            title: "Claude 2".into(),
            label: None,
            seen_title: None,
            cwd: PathBuf::new(),
            exited: false,
            activity: Activity::default(),
            status: None,
            conversation: None,
        };
        assert_eq!(tab.shown_title(), "Claude 2");
        tab.follow_title(Some("◐ Fix the bug".into()));
        assert_eq!(tab.shown_title(), "Fix the bug");
        // The agent's default title, a path, then no title: the tab keeps its name again.
        tab.follow_title(Some("✳ Claude Code".into()));
        assert_eq!(tab.shown_title(), "Claude 2");
        tab.follow_title(Some("✳ Second topic".into()));
        assert_eq!(tab.shown_title(), "Second topic");
        tab.follow_title(None);
        assert_eq!(tab.shown_title(), "Claude 2");
    }

    #[test]
    fn the_default_tool_is_first_then_the_others_by_name() {
        let commands: BTreeMap<String, Vec<String>> = [
            ("codex".to_owned(), vec!["codex".to_owned(), "--full-auto".to_owned()]),
            ("aider".to_owned(), vec!["aider".to_owned()]),
            ("claude".to_owned(), vec!["/other/claude".to_owned()]),
        ]
        .into();
        let t = tools(&["/opt/bin/claude".to_owned(), "--continue".to_owned()], &commands);
        // Named after the program; a tool of the same name in `[agent.commands]` is the default.
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["claude", "aider", "codex"]);
        assert_eq!(t[0].cmd, ["/opt/bin/claude", "--continue"]);
        assert_eq!(t[2].cmd, ["codex", "--full-auto"]);
        // No command: claude.
        assert_eq!(tools(&[], &BTreeMap::new()), [claude()]);
    }

    #[test]
    fn a_resumed_agent_runs_the_picker_and_restarts_as_the_plain_command() {
        let mut app_tools = NativeAgents::new(tools(&["claude".to_owned()], &BTreeMap::new()));
        assert!(app_tools.can_resume());
        let tool = app_tools.tools[0].clone();
        // The argv of a resume: the command and `--resume`, for this start only; of a start,
        // a restart, or "+" with an argument-taking tool: as configured.
        assert_eq!(start_argv(&tool, &["--resume".to_owned()], None, &[]), ["claude", "--resume"]);
        assert_eq!(start_argv(&tool, &[], None, &[]), ["claude"]);
        // The window's other folders, before anything that could be taken for one.
        let others = [PathBuf::from("/w/two"), PathBuf::from("/w/a b")];
        let settings = std::path::Path::new("/s.json");
        assert_eq!(
            start_argv(&tool, &["--resume".to_owned()], Some(settings), &others),
            ["claude", "--add-dir=/w/two", "--add-dir=/w/a b", "--settings", "/s.json", "--resume"]
        );
        let codex = Tool { name: "codex".into(), cmd: vec!["codex".into()] };
        assert_eq!(start_argv(&codex, &[], None, &others), ["codex"]);
        let continued = Tool { name: "claude".into(), cmd: vec!["claude".into(), "--continue".into()] };
        // (`--continue` would win over `--resume`.)
        assert_eq!(start_argv(&continued, &["--resume".to_owned()], None, &[]), ["claude", "--resume"]);
        assert_eq!(start_argv(&continued, &["--resume".to_owned(), "1-2".to_owned()], None, &[]), ["claude", "--resume", "1-2"]);
        assert_eq!(without_continue(&continued).cmd, ["claude"]);
        // (Another tool's `-c` is its own.)
        let codex = Tool { name: "codex".into(), cmd: vec!["codex".into(), "-c".into(), "a=b".into()] };
        assert_eq!(without_continue(&codex), codex);
        // The tab keeps the plain tool, so its restart is `claude`.
        assert_eq!(tool.cmd, ["claude"]);
        // Titles count per tool and go on after one is closed.
        assert_eq!(app_tools.next_title(&tool), "Claude 1");
        assert_eq!(app_tools.next_title(&tool), "Claude 2");
        // Only for Claude.
        assert!(!NativeAgents::new(tools(&["codex".to_owned()], &BTreeMap::new())).can_resume());
    }

    #[test]
    fn a_session_has_the_agents_that_run_and_the_conversations_they_are_in() {
        let mut agents = NativeAgents::new(tools(&["claude".to_owned()], &BTreeMap::from([("codex".to_owned(), vec!["codex".to_owned()])])));
        for (id, n, conversation) in [(10, 0, None), (20, 0, Conversation::new("1-2", "/t/1-2.jsonl")), (30, 1, None)] {
            let tool = agents.tools[n].clone();
            let title = agents.next_title(&tool);
            agents.tabs.add(id, false);
            let tab = AgentTab {
                tool,
                title,
                label: None,
                seen_title: None,
                cwd: format!("/p/{id}").into(),
                exited: id == 10,
                activity: Activity::default(),
                status: None,
                conversation,
            };
            agents.data.insert(id, tab);
        }
        agents.tabs.select(20);
        let claude = AgentTabSession { tool: "claude".into(), cwd: "/p/20".into(), conversation: "1-2".into(), transcript: "/t/1-2.jsonl".into() };
        let codex = AgentTabSession { tool: "codex".into(), cwd: "/p/30".into(), ..Default::default() };
        assert_eq!(agents.session(), (vec![claude.clone(), codex.clone()], Some(0)));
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

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    fn output(n: u64) -> Seen {
        Seen { output: n, ..Seen::default() }
    }

    /// A hook's report written at `ms`.
    fn hook(ms: u64, state: AgentState) -> Option<(std::time::SystemTime, AgentState)> {
        Some((std::time::UNIX_EPOCH + Duration::from_millis(ms), state))
    }

    #[test]
    fn an_agent_is_running_while_output_arrives_and_idle_after_a_second_and_a_half() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        // Nothing printed: nothing.
        assert!(!a.update(&output(0), at(t0, 0), true));
        // Output: running, at once.
        assert!(a.update(&output(3), at(t0, 100), true));
        assert!(a.running() && !a.unseen);
        // More output keeps it so, and moves the quiet moment.
        assert!(!a.update(&output(4), at(t0, 1200), true));
        assert!(!a.update(&output(4), at(t0, 2600), true));
        assert!(a.running());
        // Quiet for more than 1.5 s since the last output: idle, and nothing to see.
        assert!(a.update(&output(4), at(t0, 2800), true));
        assert_eq!(a.state, AgentState::Idle);
        assert!(!a.unseen);
    }

    #[test]
    fn the_output_rule_never_sets_unseen() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        assert!(a.update(&output(1), at(t0, 0), false));
        assert!(a.running());
        assert_eq!(a.quiet_in(at(t0, 1000)), Some(Duration::from_millis(520)));
        assert!(!a.update(&output(1), at(t0, 1500), false), "1.5 s exactly is not yet quiet");
        // Quiet out of sight: idle, with nothing to see.
        assert!(a.update(&output(1), at(t0, 1501), false));
        assert_eq!(a.state, AgentState::Idle);
        assert!(!a.unseen);
        assert_eq!(a.quiet_in(at(t0, 1600)), None);
        // Again, hidden while it works and quiet there.
        a.update(&output(2), at(t0, 9000), true);
        a.update(&output(2), at(t0, 9100), false);
        a.update(&output(2), at(t0, 10_700), false);
        assert!(!a.unseen && !a.running());
        // An exited agent stops working at once.
        a.update(&output(4), at(t0, 11_000), true);
        a.stop();
        assert_eq!(a.state, AgentState::Idle);
    }

    #[test]
    fn a_finished_run_is_unseen_until_shown_and_redraws_do_not_bring_it_back() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        let report = |ms, state| Seen { hook: hook(ms, state), ..Seen::default() };
        // The first idle report (a session start) is nothing to see.
        a.update(&report(1, AgentState::Idle), at(t0, 0), false);
        assert!(!a.unseen);
        // A run, out of sight, then its Stop: unseen.
        a.update(&report(2, AgentState::Running), at(t0, 10), false);
        assert!(!a.unseen);
        assert!(a.update(&report(3, AgentState::Idle), at(t0, 20), false));
        assert!(a.unseen);
        // Still unseen while out of sight, also with output.
        a.update(&Seen { output: 5, hook: hook(3, AgentState::Idle), ..Seen::default() }, at(t0, 30), false);
        assert!(a.unseen);
        // Selected: cleared at once.
        assert!(a.update(&Seen { output: 5, ..Seen::default() }, at(t0, 40), true));
        assert!(!a.unseen);
        // Switching away and back redraws it (output, then quiet): no dot, ever.
        for (i, shown) in [false, false, true, true, false, true].into_iter().enumerate() {
            let ms = 100 + i as u64 * 3000;
            a.update(&Seen { output: 6 + i as u64, ..Seen::default() }, at(t0, ms), shown);
            a.update(&Seen { output: 6 + i as u64, ..Seen::default() }, at(t0, ms + 2500), shown);
            assert!(!a.unseen && a.state == AgentState::Idle);
        }
        // Only a new reported run, ended out of sight, sets it again.
        a.update(&report(4, AgentState::Running), at(t0, 30_000), false);
        a.update(&report(5, AgentState::Idle), at(t0, 30_100), false);
        assert!(a.unseen);
        // A run that ended while shown, or that the user interrupted, is not unseen.
        a.update(&Seen::default(), at(t0, 30_200), true);
        a.update(&report(6, AgentState::Running), at(t0, 31_000), true);
        a.update(&report(7, AgentState::Idle), at(t0, 31_100), true);
        a.update(&report(8, AgentState::Running), at(t0, 32_000), true);
        a.update(&Seen { interrupts: 1, ..Seen::default() }, at(t0, 32_100), false);
        a.update(&Seen { interrupts: 1, ..Seen::default() }, at(t0, 35_000), false);
        assert_eq!(a.state, AgentState::Idle);
        assert!(!a.unseen);
    }

    #[test]
    fn each_report_of_the_hooks_is_the_agents_state() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        for (ms, state) in [(1, AgentState::Idle), (2, AgentState::Running), (3, AgentState::Waiting), (4, AgentState::Running), (5, AgentState::Idle)] {
            a.update(&Seen { hook: hook(ms, state), ..Seen::default() }, at(t0, ms), true);
            assert_eq!(a.state, state);
        }
        // The same report seen again changes nothing; a new report of the same state is one too.
        let s = Seen { hook: hook(6, AgentState::Waiting), ..Seen::default() };
        assert!(a.update(&s, at(t0, 6), true));
        assert!(!a.update(&s, at(t0, 7), true));
        // (Kept Waiting through all the quiet there is.)
        assert!(!a.update(&s, at(t0, 60_000), true));
        assert_eq!(a.state, AgentState::Waiting);
    }

    #[test]
    fn the_hooks_win_over_the_output_once_they_have_spoken() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        // Before any report: the output rule.
        a.update(&output(1), at(t0, 0), true);
        assert!(a.running());
        // The first report is idle, and output (an unfocused spinner's, a keystroke's echo)
        // doesn't make it running again.
        a.update(&Seen { output: 1, hook: hook(1, AgentState::Idle), ..Seen::default() }, at(t0, 100), true);
        assert_eq!(a.state, AgentState::Idle);
        a.update(&Seen { output: 9, hook: hook(1, AgentState::Idle), ..Seen::default() }, at(t0, 200), true);
        assert_eq!(a.state, AgentState::Idle);
        // Running by the hook stays so with no output at all: the spinner of an unfocused
        // terminal doesn't move, and subagents print little.
        a.update(&Seen { output: 9, hook: hook(2, AgentState::Running), ..Seen::default() }, at(t0, 300), true);
        a.update(&Seen { output: 9, ..Seen::default() }, at(t0, 600_000), true);
        assert_eq!(a.state, AgentState::Running);
        assert_eq!(a.quiet_in(at(t0, 600_000)), None);
    }

    #[test]
    fn a_key_ends_waiting_but_only_waiting() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Waiting), ..Seen::default() }, at(t0, 0), true);
        assert_eq!(a.state, AgentState::Waiting);
        // Output doesn't end it; the user's keys do (the next hook is a tool's PostToolUse).
        a.update(&Seen { output: 5, hook: None, ..Seen::default() }, at(t0, 100), true);
        assert_eq!(a.state, AgentState::Waiting);
        assert!(a.update(&Seen { output: 5, typed: 1, ..Seen::default() }, at(t0, 200), true));
        assert_eq!(a.state, AgentState::Running);
        // Typing into an idle agent doesn't make it run.
        a.update(&Seen { hook: hook(2, AgentState::Idle), typed: 1, ..Seen::default() }, at(t0, 300), true);
        a.update(&Seen { typed: 9, ..Seen::default() }, at(t0, 400), true);
        assert_eq!(a.state, AgentState::Idle);
        // A new Waiting report afterwards is Waiting again (the old key was an old key).
        a.update(&Seen { typed: 9, hook: hook(3, AgentState::Waiting), ..Seen::default() }, at(t0, 500), true);
        assert_eq!(a.state, AgentState::Waiting);
    }

    #[test]
    fn an_answer_that_ends_the_turn_is_idle_once_quiet_and_one_that_goes_on_stays_running() {
        let t0 = Instant::now();
        // "No": the turn ends with no Stop hook, nothing more is printed: Idle after 2 s.
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Waiting), ..Seen::default() }, at(t0, 0), true);
        a.update(&Seen { typed: 1, ..Seen::default() }, at(t0, 100), true);
        assert_eq!(a.state, AgentState::Running);
        a.update(&Seen { typed: 1, ..Seen::default() }, at(t0, 2000), true);
        assert_eq!(a.state, AgentState::Running);
        a.update(&Seen { typed: 1, ..Seen::default() }, at(t0, 2200), true);
        assert_eq!(a.state, AgentState::Idle);
        assert!(!a.unseen);
        // "Yes": the spinner prints until the tool's hook, which then counts again.
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Waiting), ..Seen::default() }, at(t0, 0), true);
        a.update(&Seen { typed: 1, ..Seen::default() }, at(t0, 100), true);
        a.update(&Seen { typed: 1, output: 1, ..Seen::default() }, at(t0, 1500), true);
        a.update(&Seen { typed: 1, output: 2, ..Seen::default() }, at(t0, 3000), true);
        assert_eq!(a.state, AgentState::Running);
        a.update(&Seen { typed: 1, output: 2, hook: hook(2, AgentState::Running), ..Seen::default() }, at(t0, 3100), false);
        a.update(&Seen { typed: 1, output: 2, ..Seen::default() }, at(t0, 60_000), false);
        assert_eq!(a.state, AgentState::Running, "after a hook, quiet is no reason to stop");
    }

    /// A look at a terminal whose latest progress report is the `seq`th, `state`, made at
    /// `at` milliseconds after the epoch and having begun the work at `started`.
    fn report(seq: u64, progress: term::Progress, at: u64, started: Option<u64>) -> Seen {
        let time = |s: u64| std::time::UNIX_EPOCH + Duration::from_millis(s);
        Seen { progress: Some(term::Report { seq, progress, at: time(at), started: started.map(time) }), ..Seen::default() }
    }

    fn look(hook: Option<(std::time::SystemTime, AgentState)>, progress: Seen) -> Seen {
        Seen { hook, ..progress }
    }

    use term::Progress as P;

    #[test]
    fn agents_get_the_conemu_variable_and_their_status_file() {
        let env = agent_env(&[("A".into(), "1".into())], Some(std::path::Path::new("/tmp/s")));
        let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        assert_eq!(env, [("A".into(), "1".into()), (agent_status::ENV.into(), "/tmp/s".into()), (agent_status::HOOK_ENV.into(), exe), ("ConEmuANSI".into(), "ON".into())]);
        assert_eq!(agent_env(&[], None), [("ConEmuANSI".to_owned(), "ON".to_owned())], "also without hooks");
        // The bottom panel's terminals are spawned without it: nothing there names it.
        let bottom = include_str!("bottom_panel.rs");
        assert!(!bottom.contains("ConEmu"));
    }

    #[test]
    fn progress_on_is_running_and_off_is_idle() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        assert!(a.update(&report(1, P::Indeterminate, 100, Some(100)), at(t0, 0), true));
        assert_eq!((a.state, a.why), (AgentState::Running, "progress on"));
        // Repeats of the same report, or a percentage, change nothing.
        assert!(!a.update(&report(2, P::Normal(30), 101, Some(100)), at(t0, 1000), true));
        assert_eq!(a.state, AgentState::Running);
        assert!(!a.update(&report(3, P::None, 110, Some(100)), at(t0, 2000), true));
        assert!(a.update(&report(3, P::None, 110, Some(100)), at(t0, 2400), true));
        assert_eq!((a.state, a.why, a.unseen), (AgentState::Idle, "progress off", false));
        // No quiet rule for it: long silence does not end a running one.
        a.update(&report(4, P::Indeterminate, 120, Some(120)), at(t0, 3000), true);
        a.update(&report(4, P::Indeterminate, 120, Some(120)), at(t0, 600_000), true);
        assert_eq!(a.state, AgentState::Running);
        assert_eq!(a.quiet_in(at(t0, 600_000)), None);
    }

    /// Progress off at `ms`, the settle waiting; returns the agent.
    fn off_at(t0: Instant, shown: bool) -> Activity {
        let mut a = Activity::default();
        a.update(&report(1, P::Indeterminate, 100, Some(100)), at(t0, 0), shown);
        a.update(&report(2, P::None, 150, Some(100)), at(t0, 1000), shown);
        a
    }

    #[test]
    fn progress_off_waits_400_ms_for_a_waiting_hook() {
        let t0 = Instant::now();
        let mut a = off_at(t0, false);
        assert_eq!(a.state, AgentState::Running);
        assert_eq!(a.quiet_in(at(t0, 1000)), Some(Duration::from_millis(420)));
        a.update(&look(hook(160, AgentState::Waiting), report(2, P::None, 150, Some(100))), at(t0, 1200), false);
        assert_eq!((a.state, a.unseen), (AgentState::Waiting, false));
        a.update(&look(hook(160, AgentState::Waiting), report(2, P::None, 150, Some(100))), at(t0, 3000), false);
        assert_eq!((a.state, a.unseen), (AgentState::Waiting, false), "never Idle");
        assert_eq!(a.quiet_in(at(t0, 3000)), None);
    }

    #[test]
    fn progress_off_with_no_hook_is_idle_after_400_ms_and_not_before() {
        let t0 = Instant::now();
        let mut a = off_at(t0, false);
        assert!(!a.update(&report(2, P::None, 150, Some(100)), at(t0, 1399), false));
        assert_eq!(a.state, AgentState::Running);
        assert!(a.update(&report(2, P::None, 150, Some(100)), at(t0, 1400), false));
        assert_eq!((a.state, a.unseen, a.why), (AgentState::Idle, true, "progress off"));
    }

    #[test]
    fn progress_back_on_within_the_grace_stays_running() {
        let t0 = Instant::now();
        let mut a = off_at(t0, false);
        a.update(&report(3, P::Indeterminate, 160, Some(160)), at(t0, 1200), false);
        a.update(&report(3, P::Indeterminate, 160, Some(160)), at(t0, 5000), false);
        assert_eq!((a.state, a.unseen), (AgentState::Running, false));
    }

    #[test]
    fn a_turn_that_ended_unseen_gets_its_dot() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&report(1, P::Indeterminate, 100, Some(100)), at(t0, 0), false);
        a.update(&report(2, P::None, 110, Some(100)), at(t0, 1000), false);
        a.update(&report(2, P::None, 110, Some(100)), at(t0, 1400), false);
        assert_eq!((a.state, a.unseen), (AgentState::Idle, true));
        a.update(&report(2, P::None, 110, Some(100)), at(t0, 2000), true);
        assert!(!a.unseen, "shown clears it");
        // Shown while it ended: none. Output alone never gives one.
        a.update(&report(3, P::Indeterminate, 120, Some(120)), at(t0, 3000), true);
        a.update(&report(4, P::None, 130, Some(120)), at(t0, 4000), true);
        a.update(&report(4, P::None, 130, Some(120)), at(t0, 4400), true);
        assert!(!a.unseen);
        a.update(&Seen { output: 9, ..report(4, P::None, 130, Some(120)) }, at(t0, 5000), false);
        assert_eq!((a.state, a.unseen), (AgentState::Idle, false));
    }

    #[test]
    fn progress_off_after_a_waiting_hook_is_waiting() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&report(1, P::Indeterminate, 100, Some(100)), at(t0, 0), false);
        // The permission prompt: the hook, then the progress cleared.
        a.update(&look(hook(200, AgentState::Waiting), report(1, P::Indeterminate, 100, Some(100))), at(t0, 1000), false);
        assert_eq!((a.state, a.why), (AgentState::Waiting, "hook waiting"));
        a.update(&look(hook(200, AgentState::Waiting), report(2, P::None, 201, Some(100))), at(t0, 1100), false);
        assert_eq!((a.state, a.why, a.unseen), (AgentState::Waiting, "hook waiting", false));
        // The answer: work again, then done.
        a.update(&look(hook(200, AgentState::Waiting), report(3, P::Indeterminate, 300, Some(300))), at(t0, 2000), false);
        assert_eq!(a.state, AgentState::Running);
        a.update(&look(hook(200, AgentState::Waiting), report(4, P::None, 400, Some(300))), at(t0, 3000), false);
        a.update(&look(hook(200, AgentState::Waiting), report(4, P::None, 400, Some(300))), at(t0, 3400), false);
        assert_eq!((a.state, a.unseen), (AgentState::Idle, true), "a waiting hook before the start is stale");
    }

    #[test]
    fn a_waiting_hook_after_the_progress_cleared_still_waits() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&report(1, P::Indeterminate, 100, Some(100)), at(t0, 0), true);
        a.update(&report(2, P::None, 150, Some(100)), at(t0, 100), true);
        a.update(&report(2, P::None, 150, Some(100)), at(t0, 500), true);
        assert_eq!(a.state, AgentState::Idle);
        a.update(&look(hook(160, AgentState::Waiting), report(2, P::None, 150, Some(100))), at(t0, 600), true);
        assert_eq!(a.state, AgentState::Waiting);
        // Keys typed (the answer) end it: running until the progress says otherwise.
        a.update(&Seen { typed: 1, ..look(hook(160, AgentState::Waiting), report(2, P::None, 150, Some(100))) }, at(t0, 700), true);
        assert_eq!((a.state, a.why), (AgentState::Running, "keys typed"));
        // A "no" ends the turn with no report: quiet after two seconds ends it.
        a.update(&Seen { typed: 1, ..look(hook(160, AgentState::Waiting), report(2, P::None, 150, Some(100))) }, at(t0, 3000), true);
        assert_eq!(a.state, AgentState::Idle);
    }

    #[test]
    fn once_progress_is_seen_hooks_do_not_set_running_or_idle() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&report(1, P::Indeterminate, 100, Some(100)), at(t0, 0), true);
        a.update(&look(hook(1, AgentState::Idle), report(1, P::Indeterminate, 100, Some(100))), at(t0, 10), true);
        assert_eq!(a.state, AgentState::Running, "a Stop hook while progress is on");
        a.update(&report(2, P::None, 110, Some(100)), at(t0, 20), true);
        a.update(&look(hook(2, AgentState::Running), report(2, P::None, 110, Some(100))), at(t0, 500), true);
        assert_eq!(a.state, AgentState::Idle, "the stuck case: a running hook and no Stop");
        // Output does not make it run either.
        a.update(&Seen { output: 5, ..look(hook(2, AgentState::Running), report(2, P::None, 110, Some(100))) }, at(t0, 40), true);
        assert_eq!(a.state, AgentState::Idle);
    }

    #[test]
    fn without_progress_ever_seen_the_hooks_and_output_rules_apply() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Running), ..Seen::default() }, at(t0, 0), true);
        a.update(&Seen::default(), at(t0, 600_000), true);
        assert_eq!((a.state, a.why), (AgentState::Running, "hook running"));
        a.update(&Seen { hook: hook(2, AgentState::Idle), ..Seen::default() }, at(t0, 600_100), true);
        assert_eq!(a.state, AgentState::Idle);
        let mut b = Activity::default();
        b.update(&Seen { output: 1, ..Seen::default() }, at(t0, 0), true);
        assert_eq!((b.state, b.why), (AgentState::Running, "output"));
        b.update(&Seen { output: 1, ..Seen::default() }, at(t0, 2000), true);
        assert_eq!((b.state, b.why), (AgentState::Idle, "quiet"));
    }

    #[test]
    fn the_reason_of_a_change_is_kept() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Running), ..Seen::default() }, at(t0, 0), true);
        assert_eq!(a.why, "hook running");
        a.update(&Seen { interrupts: 1, ..Seen::default() }, at(t0, 10), true);
        a.update(&Seen { interrupts: 1, ..Seen::default() }, at(t0, 3000), true);
        assert_eq!((a.state, a.why), (AgentState::Idle, "quiet after interrupt"));
        a.stop();
        assert_eq!(a.why, "quiet after interrupt", "no change, no new reason");
        a.update(&Seen { hook: hook(2, AgentState::Running), ..Seen::default() }, at(t0, 2600), true);
        a.stop();
        assert_eq!(a.why, "exited");
    }

    #[test]
    fn an_interrupted_agent_with_no_hook_and_no_output_is_idle_after_two_seconds() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Running), ..Seen::default() }, at(t0, 0), true);
        // Esc: no Stop hook will come.
        assert!(!a.update(&Seen { interrupts: 1, typed: 1, hook: None, output: 0, progress: None }, at(t0, 1000), true));
        assert_eq!(a.quiet_in(at(t0, 1000)), Some(Duration::from_millis(2020)));
        assert!(!a.update(&Seen { interrupts: 1, typed: 1, ..Seen::default() }, at(t0, 3000), true), "2 s exactly is not yet");
        // Output after it moves the moment.
        a.update(&Seen { interrupts: 1, typed: 1, output: 3, ..Seen::default() }, at(t0, 3500), true);
        assert!(!a.update(&Seen { interrupts: 1, typed: 1, output: 3, ..Seen::default() }, at(t0, 5400), true));
        assert!(a.update(&Seen { interrupts: 1, typed: 1, output: 3, ..Seen::default() }, at(t0, 5501), true));
        assert_eq!(a.state, AgentState::Idle);
        // A hook after the interrupt means it carried on: no idle.
        a.update(&Seen { hook: hook(2, AgentState::Running), interrupts: 1, typed: 1, output: 3, progress: None }, at(t0, 6000), true);
        a.update(&Seen { interrupts: 2, typed: 2, output: 3, ..Seen::default() }, at(t0, 7000), true);
        a.update(&Seen { hook: hook(3, AgentState::Running), interrupts: 2, typed: 2, output: 3, progress: None }, at(t0, 7500), true);
        a.update(&Seen { interrupts: 2, typed: 2, output: 3, ..Seen::default() }, at(t0, 60_000), true);
        assert_eq!(a.state, AgentState::Running);
        // An interrupt of an agent that isn't running does nothing; nor for one with no hooks.
        let mut b = Activity::default();
        b.update(&Seen { interrupts: 1, ..Seen::default() }, at(t0, 0), true);
        assert_eq!(b.state, AgentState::Idle);
        b.update(&Seen { output: 1, interrupts: 2, ..Seen::default() }, at(t0, 100), true);
        assert!(b.update(&Seen { output: 1, interrupts: 2, ..Seen::default() }, at(t0, 1700), true));
        assert_eq!(b.state, AgentState::Idle, "the output rule, 1.5 s");
    }

    #[test]
    fn waiting_needs_no_unseen_and_going_idle_out_of_sight_does() {
        let t0 = Instant::now();
        let mut a = Activity::default();
        a.update(&Seen { hook: hook(1, AgentState::Running), ..Seen::default() }, at(t0, 0), false);
        a.update(&Seen { hook: hook(2, AgentState::Waiting), ..Seen::default() }, at(t0, 10), false);
        assert!(!a.unseen);
        a.update(&Seen { hook: hook(3, AgentState::Running), ..Seen::default() }, at(t0, 20), false);
        assert!(a.update(&Seen { hook: hook(4, AgentState::Idle), ..Seen::default() }, at(t0, 30), false));
        assert!(a.unseen);
        // Shown: seen. Idle while shown: not unseen.
        a.update(&Seen::default(), at(t0, 40), true);
        assert!(!a.unseen);
        a.update(&Seen { hook: hook(5, AgentState::Running), ..Seen::default() }, at(t0, 50), true);
        a.update(&Seen { hook: hook(6, AgentState::Idle), ..Seen::default() }, at(t0, 60), true);
        assert!(!a.unseen);
        // An exit is not unseen either.
        a.update(&Seen { hook: hook(7, AgentState::Running), ..Seen::default() }, at(t0, 70), false);
        a.stop();
        assert!(!a.unseen);
    }

    #[test]
    fn only_claude_gets_the_hooks_settings_and_extra_arguments_still_come_last() {
        let settings = std::path::Path::new("/c/eshvi-n/agent/claude-hooks.json");
        let claude = Tool { name: "claude".into(), cmd: vec!["claude".into(), "--continue".into()] };
        let resume = ["--resume".to_owned()];
        assert_eq!(start_argv(&claude, &[], Some(settings), &[]), ["claude", "--settings", "/c/eshvi-n/agent/claude-hooks.json", "--continue"]);
        assert_eq!(start_argv(&claude, &resume, Some(settings), &[]), ["claude", "--settings", "/c/eshvi-n/agent/claude-hooks.json", "--resume"]);
        // A full path is still Claude; without the file, no settings.
        let full = Tool { name: "claude".into(), cmd: vec!["/opt/bin/claude".into()] };
        assert!(has_hooks(&full));
        assert_eq!(start_argv(&full, &[], None, &[]), ["/opt/bin/claude"]);
        // Other agents get nothing, whatever they are given.
        let codex = Tool { name: "codex".into(), cmd: vec!["codex".into(), "--full-auto".into()] };
        assert!(!has_hooks(&codex));
        assert_eq!(start_argv(&codex, &resume, Some(settings), &[]), ["codex", "--full-auto", "--resume"]);
        // And through the shell, the path is one quoted word.
        let argv = term::in_shell(vec!["/bin/sh".into()], &start_argv(&claude, &[], Some(std::path::Path::new("/a b/c.json")), &[]));
        assert!(argv.last().unwrap().contains("'--settings' '/a b/c.json'"));
    }

    #[test]
    fn the_panel_starts_at_its_width_but_no_wider_than_four_tenths_of_the_window() {
        // 1000 points of room, cells of 8 (the agent's) and 7 (the editor's): 80 columns and
        // margins fit under 40%? No: 400 is the cap.
        let (min, first, max) = widths(1000.0, 1000.0, 80, 8.0, 7.0);
        assert_eq!(first, 400.0);
        // 40% of the window, not of what the side bar leaves.
        assert_eq!(widths(1000.0, 700.0, 80, 8.0, 7.0).1, 400.0);
        // A narrower request is kept.
        let (_, first, _) = widths(1000.0, 1000.0, 40, 8.0, 7.0);
        assert_eq!(first, 40.0 * 8.0 + 12.0);
        // Never under 20 columns, and the editor keeps 20 columns of its own; a dragged width
        // may pass the 40%.
        assert_eq!(min, 20.0 * 8.0 + 12.0);
        assert_eq!(max, 1000.0 - 20.0 * 7.0);
        assert!(max > first);
        // A request under the minimum is raised to it.
        assert_eq!(widths(1000.0, 1000.0, 5, 8.0, 7.0).1, min);
        // A small window: the cap, but the minimum when the cap is under it; and nothing
        // wider than the room.
        let (min, first, max) = widths(300.0, 300.0, 80, 8.0, 7.0);
        assert_eq!((min, first), (172.0, 172.0));
        assert_eq!(max, 172.0_f32.max(300.0 - 140.0));
        let (min, _, max) = widths(100.0, 100.0, 80, 8.0, 7.0);
        assert_eq!((min, max), (100.0, 100.0));
    }

    #[test]
    fn a_program_is_found_on_the_path_or_by_its_own() {
        assert!(on_path("/bin/sh"));
        assert!(on_path("sh"));
        assert!(!on_path("/no/such/agent"));
        assert!(!on_path("surely-not-an-agent-here"));
    }
}
