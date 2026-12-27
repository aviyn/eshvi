//! The agent panel's parts that eshvi-n and eshvi share: a column on the window's right, full
//! height, with a tab per agent. Each agent is a process on a PTY (`crates/term`) drawn by a
//! `TerminalView`. Here is what the agents are and how they are started, what each is doing
//! (`Activity`), and the drawing. What keys, clicks and commands do is each app's.
//!
//! The strip (tabs, "+", the history button, the Changes chip, "×") is `agent_strip::paint_strip`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::{Color32, Context, FontId, PointerButton, Pos2, Rect, Vec2};

use crate::agent_status::{self, AgentState, Conversation, StatusFiles};
use crate::agent_strip::{most_urgent, paint_strip, AgentButton, ChangesChip, Signal, Strip, StripTab};
use crate::bottom_panel::TabSet;
use crate::changes::AgentInfo;
use crate::focus::Focus;
use crate::icons::IconTextures;
use crate::links::Target;
use crate::scrollbar;
use crate::style::{self, Chrome};
use crate::terminal_view::{self, TerminalView};

/// How long an agent must print nothing to stop being "running", where the output is all there is.
pub const IDLE: Duration = Duration::from_millis(1500);

/// How long after the user interrupted a running agent, with no hook and no output, it counts
/// as idle (Claude Code runs no Stop hook then).
pub const INTERRUPTED: Duration = Duration::from_secs(2);

/// The environment of an agent's terminal: the configured `base`, where its hooks report, and
/// `ConEmuANSI=ON`: Claude Code sends OSC 9;4 progress reports only to a terminal it knows
/// takes them, by this variable (or by TERM_PROGRAM, which the app sets to its own name, and
/// nothing else in Claude keys off ConEmuANSI while that is set). Only agents get it; the
/// bottom panel's terminals do not.
pub fn agent_env(base: &[(String, String)], status: Option<&Path>) -> Vec<(String, String)> {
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
pub const PROGRESS_SETTLE: Duration = Duration::from_millis(400);

/// An agent "+" can start: the default tool (`[agent] command`) first, then `[agent.commands]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub name: String,
    pub cmd: Vec<String>,
}

fn basename(program: &str) -> String {
    Path::new(program).file_name().map_or_else(|| program.to_owned(), |n| n.to_string_lossy().into_owned())
}

/// The tools: the default one (named after its program), then the others by name.
pub fn tools(default: &[String], commands: &BTreeMap<String, Vec<String>>) -> Vec<Tool> {
    let default = if default.is_empty() { vec!["claude".to_owned()] } else { default.to_vec() };
    let default_name = basename(&default[0]);
    let mut out = vec![Tool { name: default_name.clone(), cmd: default }];
    out.extend(commands.iter().filter(|(name, _)| **name != default_name).map(|(name, cmd)| Tool { name: name.clone(), cmd: cmd.clone() }));
    out
}

/// Whether the tool is Claude Code, which reports its state through hooks.
pub fn has_hooks(tool: &Tool) -> bool {
    tool.cmd.first().is_some_and(|p| agent_status::is_claude(p))
}

/// The tool without Claude's `--continue` (the folder's latest conversation).
pub fn without_continue(tool: &Tool) -> Tool {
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
pub fn start_argv(tool: &Tool, extra: &[String], settings: Option<&Path>, others: &[PathBuf]) -> Vec<String> {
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
pub fn default_title(tool: &str, n: usize) -> String {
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
pub fn tab_label(raw: &str, tool: &Tool) -> Option<String> {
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
pub struct Seen {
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
pub struct Activity {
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
pub fn widths(window: f32, available: f32, cols: u32, agent_cell: f32, editor_cell: f32) -> (f32, f32, f32) {
    let margins = 2.0 * style::GAP;
    let min = (20.0 * agent_cell + margins).min(available);
    let max = (available - 20.0 * editor_cell).max(min);
    let first = (cols as f32 * agent_cell + margins).min(0.4 * window).clamp(min, max);
    (min, first, max)
}

/// What changes whether the panel fills the editor's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maximize {
    /// A command that says so.
    On,
    /// A command that says so.
    Off,
    /// The strip's button, a double click on the strip, the View menu.
    Toggle,
    /// A file opened, the diff view opened, ⌃h to the editor: the editor is needed.
    EditorNeeded,
    /// The panel was hidden: showing it again is the normal column.
    Hidden,
}

/// Whether the panel is maximized after `ev`.
pub fn maximized_after(was: bool, ev: Maximize) -> bool {
    match ev {
        Maximize::On => true,
        Maximize::Toggle => !was,
        Maximize::Off | Maximize::EditorNeeded | Maximize::Hidden => false,
    }
}

/// A second press close to the first in time and place: a double click (egui's events carry
/// no count).
#[derive(Default)]
pub struct DoubleClick {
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
pub struct AgentTab {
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
    pub status: Option<PathBuf>,
    /// Claude Code's conversation in it, for a session to resume.
    pub conversation: Option<Conversation>,
}

impl Drop for AgentTab {
    fn drop(&mut self) {
        if let Some(file) = &self.status {
            agent_status::remove(file);
        }
    }
}

impl AgentTab {
    pub fn new(tool: Tool, title: String, cwd: PathBuf) -> Self {
        Self { tool, title, label: None, seen_title: None, cwd, exited: false, activity: Activity::default(), status: None, conversation: None }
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

/// What an entry of the "+" menu starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// A new agent of this one of the `tools`.
    Tool(usize),
    /// Claude Code's own picker of past conversations.
    Resume,
}

/// Everything the agent panel holds.
pub struct AgentPanel {
    pub shown: bool,
    pub tools: Vec<Tool>,
    /// Their order, which is shown and what closing shows next (shared with the bottom panel).
    pub tabs: TabSet,
    pub data: HashMap<u64, AgentTab>,
    pub views: HashMap<u64, TerminalView>,
    /// Agents started per tool, for "Claude 3".
    count: HashMap<String, usize>,
    /// What agents get in their environment besides (Claude Code's IDE connection).
    pub env: Vec<(String, String)>,
    /// The panel as last drawn, the width it had (kept while hidden), and a width to give it
    /// when next drawn (a loaded session's).
    pub rect: Option<Rect>,
    pub last_width: Option<f32>,
    pub force_width: Option<f32>,
    /// The strip and its buttons, from the last frame.
    pub strip: Option<Rect>,
    pub buttons: Vec<(Rect, AgentButton)>,
    /// The panel fills the editor's place (not kept across restarts); `last_width` is the width
    /// it goes back to.
    pub maximized: bool,
    pub strip_click: DoubleClick,
    /// A press began in the panel: its release is the panel's too.
    pub pressed: bool,
    chooser: Option<Chooser>,
    /// The folder of Claude Code's status files, once one was started.
    status: Option<StatusFiles>,
}

/// What starts an agent (`AgentPanel::prepare`).
pub struct Start {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub size: term::Size,
    status: Option<PathBuf>,
}

impl Start {
    /// Why it didn't start. (The shell didn't: an agent missing from PATH is the shell's to say,
    /// in the tab. Usually not on the PATH the app got, opened from the Finder.)
    pub fn why_not(&self, e: &std::io::Error) -> String {
        let program = self.argv.first().map_or("", String::as_str);
        if on_path(program) {
            format!("{program} did not start: {e}")
        } else {
            format!("{program} is not on PATH ({})", std::env::var("PATH").unwrap_or_default())
        }
    }
}

/// What a look at the agents found (`AgentPanel::tick`).
#[derive(Default)]
pub struct Ticked {
    /// Agents that ended well: their tabs are to be closed.
    pub done: Vec<u64>,
    /// The hooks wrote something.
    pub reports: bool,
}

impl AgentPanel {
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
            strip: None,
            buttons: Vec::new(),
            maximized: false,
            strip_click: DoubleClick::default(),
            pressed: false,
            chooser: None,
            status: None,
        }
    }

    /// It is on screen with an agent in it: a region ⌃l can go to.
    pub fn on_screen(&self) -> bool {
        self.shown && self.tabs.current.is_some()
    }

    /// It fills everything right of the side bar.
    pub fn fills(&self) -> bool {
        self.shown && self.maximized && self.rect.is_some()
    }

    /// Apply `ev` to the maximized state; going back gives the panel the width it had.
    pub fn maximize_event(&mut self, ev: Maximize) {
        let was = self.maximized;
        let now = maximized_after(was, ev);
        if was && !now {
            self.force_width = self.last_width;
        }
        self.maximized = now;
    }

    pub fn hide(&mut self) {
        self.shown = false;
        self.maximize_event(Maximize::Hidden);
        self.chooser = None;
    }

    /// The pointer is over the panel.
    pub fn over(&self, pos: Pos2) -> bool {
        self.shown && self.rect.is_some_and(|r| r.contains(pos))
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
    pub fn tool_named(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// The default tool is Claude: the strip has the history button, and "resume" works.
    pub fn can_resume(&self) -> bool {
        self.tools.first().is_some_and(|t| t.name == "claude")
    }

    /// The agent shown (or last shown) when it still runs: its process and folder.
    pub fn shown_process(&self) -> Option<(u32, String)> {
        let id = self.tabs.current?;
        let tab = self.data.get(&id).filter(|t| !t.exited)?;
        Some((self.views.get(&id)?.pid(), tab.cwd.to_string_lossy().into_owned()))
    }

    /// The agents that run, by name, and what each is doing: what quitting would end.
    pub fn busy(&self) -> Vec<(String, AgentState)> {
        self.data.values().filter(|t| !t.exited).map(|t| (t.shown_title().to_owned(), t.activity.state)).collect()
    }

    /// The name of the next agent of `tool`.
    pub fn next_title(&mut self, tool: &Tool) -> String {
        let n = self.count.entry(tool.name.clone()).or_insert(0);
        *n += 1;
        default_title(&tool.name, *n)
    }

    /// Open the "+" menu at `at`, or near the panel's top.
    pub fn choose(&mut self, ctx: &Context, at: Option<Pos2>) {
        let pos = at.unwrap_or_else(|| self.rect.map_or_else(|| ctx.content_rect().right_top() + Vec2::new(-200.0, 60.0), |r| r.left_top() + Vec2::new(20.0, 30.0)));
        self.chooser = Some(Chooser { pos, opened: false });
    }

    // Starting and ending.

    /// The folder of Claude Code's status files (`dir`: where the app has it), made when first needed.
    pub fn status_files(&mut self, ctx: &Context, dir: &Path) -> Option<&mut StatusFiles> {
        if self.status.is_none() {
            let wake = ctx.clone();
            self.status = StatusFiles::new(dir.to_owned(), move || wake.request_repaint());
        }
        self.status.as_mut()
    }

    /// What starts `tool` in `cwd`, with `extra` arguments for this start only and the window's
    /// `others` as folders it may use too. Through `shell`, the terminals', so the agent gets what
    /// the user's startup files set (PATH from .bashrc, as in a terminal they'd start it from),
    /// not only the app's own environment. `status_dir`: `agent_status::dir`; `columns`: `[agent]
    /// width`.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(&mut self, ctx: &Context, status_dir: &Path, tool: &Tool, extra: &[String], cwd: PathBuf, others: &[PathBuf], shell: Vec<String>, columns: u32) -> Start {
        // Claude Code reports its state through hooks (`agent_status`): its settings, and the
        // file it writes to for this agent. The others keep the output rule.
        let status = if has_hooks(tool) { self.status_files(ctx, status_dir).map(|f| (f.settings().to_path_buf(), f.new_file())) } else { None };
        let others: Vec<PathBuf> = others.iter().filter(|dir| **dir != cwd).cloned().collect();
        let argv = term::in_shell(shell, &start_argv(tool, extra, status.as_ref().map(|(settings, _)| settings.as_path()), &others));
        let env = agent_env(&self.env, status.as_ref().map(|(_, file)| file.as_path()));
        // The size it will have, roughly: it is set again at the first frame.
        let (cols, rows) = match self.rect {
            Some(r) => (((r.width() / 8.0) as u16).max(20), ((r.height() / 16.0) as u16).max(10)),
            None => (columns.clamp(20, 400) as u16, 40),
        };
        Start { argv, cwd, env, size: term::Size { cols, rows, cell_w: 8, cell_h: 16 }, status: status.map(|(_, file)| file) }
    }

    /// An agent that started: its id and its tab, not among the tabs yet (`add`, `replace`).
    /// `title`: kept by a restart.
    pub fn started(&mut self, terminal: term::Terminal, tool: &Tool, start: Start, title: Option<String>) -> (u64, AgentTab) {
        let view = TerminalView::new(terminal);
        let id = view.id();
        self.views.insert(id, view);
        let title = title.unwrap_or_else(|| self.next_title(tool));
        let mut tab = AgentTab::new(tool.clone(), title, start.cwd);
        tab.status = start.status;
        (id, tab)
    }

    /// A tab of its own for a started agent, the one that shows.
    pub fn add(&mut self, id: u64, tab: AgentTab) {
        self.tabs.add(id, false);
        self.data.insert(id, tab);
    }

    /// Put a started agent where `old` is, which ends.
    pub fn replace(&mut self, old: u64, id: u64, tab: AgentTab) {
        self.tabs.replace(old, id);
        self.views.remove(&old);
        self.data.remove(&old);
        self.data.insert(id, tab);
    }

    /// End agent `id` (hanging up its process); a neighbour shows. Whether any is left.
    pub fn remove(&mut self, id: u64) -> bool {
        let left = self.tabs.remove(id);
        self.views.remove(&id);
        self.data.remove(&id);
        left
    }

    // Time.

    /// Once a frame: titles, exits and activity of every agent (hidden ones too).
    pub fn tick(&mut self, ctx: &Context) -> Ticked {
        let now = Instant::now();
        let current = self.shown.then_some(self.tabs.current).flatten();
        let mut done = Vec::new();
        let mut next: Option<Duration> = None;
        // The hooks wrote something: their files are read again.
        let reports = self.status.as_mut().is_some_and(StatusFiles::changed);
        for (&id, view) in &self.views {
            let Some(tab) = self.data.get_mut(&id) else { continue };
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
                terminal_view::drain_hidden(ctx, term);
            }
        }
        if let Some(wait) = next {
            ctx.request_repaint_after(wait);
        }
        Ticked { done, reports }
    }

    /// The agents' folders and activity, for the Changes list.
    pub fn for_changes(&self) -> Vec<AgentInfo> {
        let info = |id: u64, d: &AgentTab| AgentInfo {
            id,
            cwd: d.cwd.to_string_lossy().into_owned(),
            active: d.activity.running(),
            title: d.shown_title().to_owned(),
            status: d.status.clone(),
        };
        self.tabs.tabs.iter().filter_map(|t| Some(info(t.id, self.data.get(&t.id)?))).collect()
    }

    // Drawing.

    /// Draw the panel as a column at the right of `ui`, if it is shown: the strip, then the
    /// shown agent's terminal. Before the editor's place is worked out, which is what is left.
    pub fn show(&mut self, ui: &mut egui::Ui, look: &AgentLook, icons: &mut IconTextures) -> AgentOut {
        self.buttons.clear();
        self.strip = None;
        let mut out = AgentOut::default();
        if !self.shown {
            self.rect = None;
            return out;
        }
        let ctx = ui.ctx().clone();
        let chrome = look.chrome;
        let available = ui.available_width();
        let (min, first, max) = widths(ctx.content_rect().width(), available, look.columns.clamp(20, 400), look.agent_cell, look.editor_cell);
        let maximized = self.maximized;
        let mut panel = egui::Panel::right("eshvi-agent")
            .resizable(!maximized)
            .default_size(first)
            .size_range(min..=max)
            .frame(egui::Frame::new().fill(chrome.panel));
        if maximized {
            // Everything right of the side bar (past the usual largest width).
            panel = panel.exact_size(available);
        } else if let Some(width) = self.force_width.take() {
            panel = panel.exact_size(width.clamp(min, max));
        }
        let shown = panel.show(ui, |ui| {
            // Fill what the panel is given (else it keeps to its content's minimum, and the
            // width it was asked for is lost).
            ui.set_min_size(ui.available_size());
            self.show_inside(ui, look, icons, &mut out);
        });
        let rect = shown.response.rect;
        self.rect = Some(rect);
        // (Maximized, the width to go back to stays.)
        if !maximized {
            self.last_width = Some(rect.width());
        }
        out.chosen = self.show_chooser(&ctx);
        out
    }

    fn show_inside(&mut self, ui: &mut egui::Ui, look: &AgentLook, icons: &mut IconTextures, out: &mut AgentOut) {
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        let strip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), look.strip_height));
        let content = Rect::from_min_max(Pos2::new(rect.min.x, strip.max.y), rect.max);
        let tab = |id: u64, d: &AgentTab| StripTab {
            id: id as i64,
            title: d.shown_title().to_owned(),
            current: self.tabs.current == Some(id),
            exited: d.exited,
            state: d.activity.state,
            unseen: d.activity.unseen,
        };
        let tabs: Vec<StripTab> = self.tabs.tabs.iter().filter_map(|t| Some(tab(t.id, self.data.get(&t.id)?))).collect();
        let model = Strip {
            tabs: &tabs,
            focused: look.focus.in_agent(),
            content_bg: look.chrome.panel,
            resume: self.can_resume(),
            changes: look.changes.clone(),
            warning: look.warning,
            maximized: self.maximized,
        };
        let drawn = paint_strip(&ui.painter_at(rect), strip, &model, look.chrome, &look.font, icons);
        self.buttons = drawn.buttons;
        self.strip = Some(strip);
        if drawn.animating {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        // The shown agent's terminal below it.
        let Some(id) = self.tabs.current else { return };
        let Some(view) = self.views.get_mut(&id) else { return };
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
        child.set_clip_rect(content.intersect(ui.clip_rect()));
        view.bar_drag = look.bar_drag;
        view.hold_size = look.hold_size;
        view.covered = look.covered.to_vec();
        // The panel's resize handle reaches into the terminal: a press there resizes,
        // it doesn't start a selection.
        let grab = ctx.global_style().interaction.resize_grab_radius_side;
        view.covered.push(Rect::from_min_max(Pos2::new(rect.min.x - grab, rect.min.y), Pos2::new(rect.min.x + grab, rect.max.y)));
        let o = view.show(&mut child, &look.terminal, look.focus == Focus::Agent(id) && look.keys);
        out.bars.extend(view.scrollbar_target(&look.terminal));
        if o.pressed {
            out.pressed = Some(id);
        }
        let dir = view.link_dir();
        out.link = o.link.map(|target| (target, dir.or_else(|| self.data.get(&id).map(|t| t.cwd.clone()))));
    }

    /// "+"'s menu of tools (and Resume Conversation… for Claude), at the button. What was chosen.
    fn show_chooser(&mut self, ctx: &Context) -> Option<Choice> {
        let chooser = self.chooser.as_mut()?;
        let id = egui::Id::unique("eshvi-agent-chooser");
        let first = !chooser.opened;
        let open = first.then_some(egui::SetOpenCommand::Bool(true));
        let mut chosen = None;
        let resume = self.tools.first().is_some_and(|t| t.name == "claude");
        let shown = egui::Popup::new(id, ctx.clone(), egui::PopupAnchor::Position(chooser.pos), egui::LayerId::new(egui::Order::Foreground, id))
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(egui::containers::menu::menu_style)
            .gap(0.0)
            .open_memory(open)
            .show(|ui| {
                for (i, tool) in self.tools.iter().enumerate() {
                    if ui.button(&tool.name).clicked() {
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
        if chosen.is_some() {
            egui::Popup::close_id(ctx, id);
        }
        if chosen.is_some() || (shown.is_none() && !first) {
            self.chooser = None;
        }
        chosen
    }

    /// What a press at `pos` in the panel is for. (`None`: the edge, which egui drags, or a
    /// button that has nothing for this one.)
    pub fn press(&mut self, pos: Pos2, button: PointerButton) -> Option<Press> {
        let rect = self.rect?;
        if pos.x < rect.min.x + 4.0 {
            return None;
        }
        let primary = button == PointerButton::Primary;
        match self.button_at(pos) {
            Some(AgentButton::Tab(id)) if button == PointerButton::Middle => Some(Press::Close(id as u64)),
            Some(_) if !primary => None,
            Some(AgentButton::Tab(id)) => Some(Press::Select(id as u64)),
            Some(AgentButton::CloseTab(id)) => Some(Press::Close(id as u64)),
            Some(AgentButton::Changes) => Some(Press::Changes),
            Some(AgentButton::New) => Some(Press::New(self.buttons.iter().find(|(_, b)| *b == AgentButton::New).map(|(r, _)| r.left_bottom()))),
            Some(AgentButton::Resume) => Some(Press::Resume),
            Some(AgentButton::Maximize) => Some(Press::Maximize),
            Some(AgentButton::Hide) => Some(Press::Hide),
            // The rest of the strip, and the terminal: the keyboard goes to the shown agent. A
            // double click on the strip's empty part maximizes or restores.
            None if primary && self.strip.is_some_and(|s| s.contains(pos)) && self.strip_click.press(Instant::now(), pos) => Some(Press::Maximize),
            None if primary || button == PointerButton::Secondary => self.tabs.current.map(Press::Select),
            None => None,
        }
    }
}

/// How the panel is drawn.
pub struct AgentLook<'a> {
    pub chrome: &'a Chrome,
    /// The strip's font and height.
    pub font: FontId,
    pub strip_height: f32,
    /// The dot of an agent that waits for the user.
    pub warning: Color32,
    pub changes: Option<ChangesChip>,
    pub terminal: terminal_view::Look<'a>,
    /// `[agent] width`, and how wide a column of the agent's font and of the editor's is.
    pub columns: u32,
    pub agent_cell: f32,
    pub editor_cell: f32,
    pub focus: Focus,
    /// Keys go to what has the focus (not to a dialog).
    pub keys: bool,
    /// An edge is being dragged: the terminal keeps its size until it ends.
    pub hold_size: bool,
    /// A scroll bar is being dragged.
    pub bar_drag: bool,
    /// What is drawn over the panel.
    pub covered: &'a [Rect],
}

/// What drawing the panel gave.
#[derive(Default)]
pub struct AgentOut {
    /// The agent whose terminal was pressed: it gets the keyboard.
    pub pressed: Option<u64>,
    /// What was ⌘-clicked, and the folder it is looked for in.
    pub link: Option<(Target, Option<PathBuf>)>,
    /// The scroll bar of the terminal.
    pub bars: Vec<scrollbar::Target>,
    /// What the "+" menu was clicked for.
    pub chosen: Option<Choice>,
}

/// What a press in the panel is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// Show this agent, with the keyboard.
    Select(u64),
    Close(u64),
    /// The Changes popup, open or closed.
    Changes,
    /// A new agent; where a menu to pick one goes.
    New(Option<Pos2>),
    Resume,
    /// Maximize or restore.
    Maximize,
    Hide,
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
        assert_eq!(crate::agent_strip::maximize_label(false), "Maximize Agent Panel");
        assert_eq!(crate::agent_strip::maximize_label(true), "Restore Agent Panel");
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
        let mut app_tools = AgentPanel::new(tools(&["claude".to_owned()], &BTreeMap::new()));
        assert!(app_tools.can_resume());
        let tool = app_tools.tools[0].clone();
        // The argv of a resume: the command and `--resume`, for this start only; of a start,
        // a restart, or "+" with an argument-taking tool: as configured.
        assert_eq!(start_argv(&tool, &["--resume".to_owned()], None, &[]), ["claude", "--resume"]);
        assert_eq!(start_argv(&tool, &[], None, &[]), ["claude"]);
        // The window's other folders, before anything that could be taken for one.
        let others = [PathBuf::from("/w/two"), PathBuf::from("/w/a b")];
        let settings = Path::new("/s.json");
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
        assert!(!AgentPanel::new(tools(&["codex".to_owned()], &BTreeMap::new())).can_resume());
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
        let env = agent_env(&[("A".into(), "1".into())], Some(Path::new("/tmp/s")));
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
        let settings = Path::new("/c/eshvi-n/agent/claude-hooks.json");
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
        let argv = term::in_shell(vec!["/bin/sh".into()], &start_argv(&claude, &[], Some(Path::new("/a b/c.json")), &[]));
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
