//! The bottom panel's parts that eshvi-n and eshvi share: which terminals it has and what it
//! shows, its strip, and the drawing of Problems (`tree_view`), the Git output (what Source
//! Control's git commands said: a terminal with no process, fed their text) and terminals
//! (`crates/term`, drawn by `terminal_view`). What keys, clicks and commands do is each app's.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align, Color32, Context, FontId, Layout, Pos2, Rect, Vec2};

use crate::explorer_view::ExplorerColors;
use crate::focus::Focus;
use crate::icons::IconTextures;
use crate::popup::mix;
use crate::problems::{self, Severity};
use crate::status_bar::mode_color;
use crate::style::{self, digits_middle, Chrome, Glyph};
use crate::terminal_view::{self, TerminalView};
use crate::tree_view::{self, TreeView};
use crate::{links, scrollbar, status_bar, tab_strip};

/// What the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    Problems,
    /// The places found (a search's, a build's).
    Found,
    /// The Git output.
    Git,
    /// What the build said.
    Build,
    #[default]
    Terminals,
}

/// A terminal tab, as far as its name and place go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabState {
    pub id: u64,
    /// "Terminal N": the number it was opened as.
    pub seq: usize,
    pub exited: bool,
    /// What runs in it besides its shell, when something does.
    pub foreground: Option<String>,
    /// The folder its shell is in, for a session.
    pub dir: Option<PathBuf>,
    /// Its last lines, for a session.
    pub text: SavedText,
}

/// How often a terminal's lines are read again for the session while it prints.
const TEXT_EVERY: Duration = Duration::from_secs(10);

/// A terminal's last lines as they were last read, and when that was.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedText {
    pub text: Arc<str>,
    /// `text` came with the session: it stays as it is until something is typed (else every
    /// restart would add a prompt and a line saying "restored").
    restored: bool,
    /// The output there was then (`Terminal::output_count`).
    output: u64,
    read: Option<Instant>,
}

impl SavedText {
    pub fn restored(text: Arc<str>) -> Self {
        Self { restored: !text.is_empty(), text, ..Self::default() }
    }

    /// When to read it again: now (`Some(ZERO)`), later, or not before it prints more (`None`).
    pub fn due(&self, output: u64, typed: u64, now: Instant) -> Option<Duration> {
        if output == self.output || (self.restored && typed == 0) {
            return None;
        }
        Some(self.read.map_or(Duration::ZERO, |at| TEXT_EVERY.saturating_sub(now.saturating_duration_since(at))))
    }
}

impl TabState {
    /// The tab's name: what runs in it ("cargo"), else "Terminal N".
    pub fn title(&self) -> String {
        match &self.foreground {
            Some(name) if !self.exited && !name.is_empty() => name.clone(),
            _ => format!("Terminal {}", self.seq),
        }
    }
}

/// A terminal as a session has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedTerminal {
    pub dir: String,
    pub text: Arc<str>,
}

/// The terminal tabs, in the order they were opened; the one shown, and the
/// one beside it (a split).
#[derive(Debug, Default)]
pub struct TabSet {
    pub tabs: Vec<TabState>,
    pub current: Option<u64>,
    pub split: Option<u64>,
    seq: usize,
}

impl TabSet {
    pub fn get(&self, id: u64) -> Option<&TabState> {
        self.tabs.iter().find(|t| t.id == id)
    }

    #[cfg(test)]
    pub fn ids(&self) -> Vec<u64> {
        self.tabs.iter().map(|t| t.id).collect()
    }

    /// A new tab, shown (or, `as_split`, beside the shown one).
    pub fn add(&mut self, id: u64, as_split: bool) {
        self.seq += 1;
        self.tabs.push(TabState { id, seq: self.seq, exited: false, foreground: None, dir: None, text: SavedText::default() });
        if as_split && self.current.is_some() {
            self.split = Some(id);
        } else {
            self.current = Some(id);
        }
    }

    /// Show tab `id`: in the main place, or where it already is.
    pub fn select(&mut self, id: u64) {
        if self.get(id).is_none() || self.split == Some(id) || self.current == Some(id) {
            return;
        }
        self.current = Some(id);
    }

    /// The tab that takes the place of the one closed at `index` (its next
    /// neighbour, else the one before).
    fn neighbour(&self, index: usize) -> Option<u64> {
        self.tabs.get(index.min(self.tabs.len().saturating_sub(1))).map(|t| t.id)
    }

    /// Close tab `id`. A closed split just goes; the shown one is replaced by
    /// the split, else by a neighbour. Returns whether any tab is left.
    pub fn remove(&mut self, id: u64) -> bool {
        let Some(at) = self.tabs.iter().position(|t| t.id == id) else { return !self.tabs.is_empty() };
        self.tabs.remove(at);
        if self.split == Some(id) {
            self.split = None;
        }
        if self.current == Some(id) {
            self.current = self.split.take().or_else(|| self.neighbour(at));
        }
        !self.tabs.is_empty()
    }

    /// Put tab `new` where `old` is (a restart): the same place in the order and the same
    /// part of what is shown.
    pub fn replace(&mut self, old: u64, new: u64) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == old) {
            t.id = new;
        }
        for place in [&mut self.current, &mut self.split] {
            if *place == Some(old) {
                *place = Some(new);
            }
        }
    }

    /// The terminals as a session has them: those that run, and the places among them of the
    /// shown one and the split.
    pub fn session(&self) -> (Vec<SavedTerminal>, Option<usize>, Option<usize>) {
        let saved = |t: &TabState| Some(SavedTerminal { dir: t.dir.as_ref()?.to_string_lossy().into_owned(), text: t.text.text.clone() });
        let live: Vec<(u64, SavedTerminal)> = self.tabs.iter().filter(|t| !t.exited).filter_map(|t| Some((t.id, saved(t)?))).collect();
        let place = |id: Option<u64>| id.and_then(|id| live.iter().position(|(l, _)| *l == id));
        let (current, split) = (place(self.current), place(self.split));
        (live.into_iter().map(|(_, t)| t).collect(), current, split)
    }

    /// Show `current` (as it is when `None`) with `split` beside it: a loaded session's.
    pub fn show(&mut self, current: Option<u64>, split: Option<u64>) {
        self.current = current.or(self.current);
        self.split = split.filter(|_| split != self.current);
    }

    /// The tab `step` places after `from` (wrapping).
    pub fn cycle(&self, from: Option<u64>, step: isize) -> Option<u64> {
        let n = self.tabs.len() as isize;
        if n == 0 {
            return None;
        }
        let at = from.and_then(|f| self.tabs.iter().position(|t| t.id == f)).map_or(if step > 0 { -1 } else { 0 }, |i| i as isize);
        self.tabs.get((at + step).rem_euclid(n) as usize).map(|t| t.id)
    }
}

/// What stands between a restored terminal's old lines and its new shell's.
pub const RESTORED: &str = "\x1b[0;2m── restored from the last session ──\x1b[0m\r\n";

/// Places in files, by file: the problems, or what was found.
pub struct Listing {
    pub model: problems::Model,
    pub tree: TreeView,
    /// The rows as last given to the tree, by id.
    rows: HashMap<String, usize>,
    /// The tree is given them again when drawn.
    dirty: bool,
}

impl Listing {
    fn new(found: bool) -> Self {
        let mut tree = TreeView::new();
        tree.keep_hints = true;
        let mut model = problems::Model::new();
        model.found = found;
        Self { model, tree, rows: HashMap::new(), dirty: true }
    }

    /// The place that the row `id` is.
    pub fn item(&self, id: &str) -> Option<(usize, &problems::Item)> {
        let at = *self.rows.get(id)?;
        Some((at, self.model.items().get(at)?))
    }

    /// Select the place number `at`, and show its row.
    pub fn select(&mut self, at: usize, colors: [u32; 3]) {
        self.dirty = true;
        self.refresh(colors);
        let Some((id, _)) = self.rows.iter().find(|(_, i)| **i == at) else { return };
        let file = self.model.items().get(at).map(|i| format!("f:{}", i.file.display()));
        self.tree.select(&id.clone(), file.as_slice());
    }

    /// Hand the tree the rows when the places or their filters changed.
    pub fn refresh(&mut self, colors: [u32; 3]) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let rows = self.model.rows(colors);
        self.rows = rows.problems;
        self.tree.set(lists::TreeSet {
            view: "problems".into(),
            nodes: rows.nodes,
            message: self.model.empty_note().map(str::to_owned),
            merge: true,
            ..Default::default()
        });
    }
}

/// A view for the output of programs that aren't typed to, made if there isn't one: a terminal
/// with no process and no cursor.
fn output_view<'a>(slot: &mut Option<u64>, views: &'a mut HashMap<u64, TerminalView>, ctx: &Context, scrollback: usize, hint: Option<&str>) -> &'a mut TerminalView {
    let id = *slot.get_or_insert_with(|| {
        let ctx = ctx.clone();
        let wake: term::Wake = Arc::new(move || ctx.request_repaint());
        let size = term::Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 };
        let t = term::Terminal::output(size, term::Palette::default(), scrollback, Some(wake));
        // (Hide the cursor: there is nothing to type.)
        t.feed(b"\x1b[?25l");
        if let Some(hint) = hint {
            t.feed(format!("\x1b[2m{hint}\x1b[0m\r\n\r\n").as_bytes());
        }
        let view = TerminalView::new(t);
        let id = view.id();
        views.insert(id, view);
        id
    });
    views.get_mut(&id).expect("an output stays")
}

/// Everything the bottom panel holds.
pub struct BottomPanel {
    pub shown: bool,
    pub view: View,
    /// The panel's height in points, once the user dragged it (or a session
    /// set it); until then `[terminal] height` rows.
    pub height: Option<f32>,
    pub tabs: TabSet,
    /// The terminals' views, and the Git output's (`git`), which no tab has.
    pub views: HashMap<u64, TerminalView>,
    /// The Git output's view in `views`, made when first wanted.
    pub git: Option<u64>,
    /// The build output's; without it there is no button for it.
    pub build: Option<u64>,
    /// What the build said last has no end of line yet.
    build_midline: bool,
    pub problems: Listing,
    pub found: Listing,
    /// What the places found are of; without it there is no button for them.
    pub found_title: Option<String>,
    /// Give the filter field the keyboard when next drawn.
    pub focus_filter: bool,
    /// The panel as last drawn, and its strip's buttons.
    pub rect: Option<Rect>,
    pub hits: StripHits,
    /// When the terminal tabs' names were looked at last.
    polled: Instant,
    /// A drag of the panel's top edge: the pointer's y and the height then.
    pub resize: Option<(f32, f32)>,
    /// A press began in the panel: its release is the panel's too.
    pub pressed: bool,
}

impl Default for BottomPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl BottomPanel {
    pub fn new() -> Self {
        Self {
            shown: false,
            view: View::default(),
            height: None,
            tabs: TabSet::default(),
            views: HashMap::new(),
            git: None,
            build: None,
            build_midline: false,
            problems: Listing::new(false),
            found: Listing::new(true),
            found_title: None,
            focus_filter: false,
            rect: None,
            hits: StripHits::default(),
            polled: Instant::now(),
            resize: None,
            pressed: false,
        }
    }

    /// The shown terminals' ids, left to right.
    /// (The Git output is one, as far as drawing and the keyboard go.)
    pub fn shown_terminals(&self) -> Vec<u64> {
        match self.view {
            View::Terminals => [self.tabs.current, self.tabs.split].into_iter().flatten().collect(),
            View::Git => self.git.into_iter().collect(),
            View::Build => self.build.into_iter().collect(),
            View::Problems | View::Found => Vec::new(),
        }
    }

    /// The list that shows, or the problems.
    pub fn list(&mut self) -> &mut Listing {
        if self.view == View::Found { &mut self.found } else { &mut self.problems }
    }

    fn lists(&self) -> bool {
        matches!(self.view, View::Problems | View::Found)
    }

    /// What has the keyboard when the panel gets it.
    pub fn focus(&self) -> Focus {
        // (What git or a build said is a terminal to the keyboard: its keys are the terminal's, for selecting and searching.)
        let id = match self.view {
            View::Terminals => self.tabs.current,
            View::Git => self.git,
            View::Build => self.build,
            View::Problems | View::Found => None,
        };
        id.map_or(Focus::Problems, Focus::Terminal)
    }

    /// The shown terminal under `pos`.
    pub fn terminal_at(&self, pos: Pos2) -> Option<u64> {
        let rect = self.rect?;
        let ids = self.shown_terminals();
        match (ids.as_slice(), pos.x < rect.center().x) {
            ([a, _], true) => Some(*a),
            ([_, b], false) => Some(*b),
            ([a], _) => Some(*a),
            _ => None,
        }
    }

    /// The band along the strip's top edge that resizes the panel.
    pub fn resize_zone(&self) -> Option<Rect> {
        let strip = self.hits.strip.filter(|_| self.shown)?;
        Some(Rect::from_x_y_ranges(strip.x_range(), strip.min.y - 3.0..=strip.min.y + 4.0))
    }

    /// The Git output's view, made if there isn't one: a terminal with no process, no cursor,
    /// that the panel's keys and mouse treat as any terminal's. `hint` says in it what it is for.
    pub fn git_output(&mut self, ctx: &Context, scrollback: usize, hint: bool) -> &mut TerminalView {
        let hint = hint.then_some("What git says to Source Control is shown here.");
        output_view(&mut self.git, &mut self.views, ctx, scrollback, hint)
    }

    /// The build output's view, as the Git output's.
    pub fn build_output(&mut self, ctx: &Context, scrollback: usize, hint: bool) -> &mut TerminalView {
        let hint = hint.then_some("What :make runs is shown here, and what that says.");
        output_view(&mut self.build, &mut self.views, ctx, scrollback, hint)
    }

    /// A build in `folder` begins.
    pub fn build_began(&mut self, ctx: &Context, scrollback: usize, what: &str, folder: &Path) {
        let view = self.build_output(ctx, scrollback, false);
        view.folder = Some(folder.to_owned());
        let time = chrono::Local::now().format("%H:%M:%S");
        view.terminal().feed(format!("\x1b[2m[{time}]\x1b[0m \x1b[1m{what}\x1b[0m\r\n").as_bytes());
    }

    /// The next of what it says, at the end of what it said.
    pub fn build_said(&mut self, ctx: &Context, scrollback: usize, said: &[u8]) {
        // (A program ends its lines with "\n": a terminal wants "\r\n".)
        let mut text = Vec::with_capacity(said.len() + said.len() / 32);
        for byte in said {
            if *byte == b'\n' {
                text.push(b'\r');
            }
            text.push(*byte);
        }
        self.build_midline = said.last().map_or(self.build_midline, |b| *b != b'\n');
        self.build_output(ctx, scrollback, false).terminal().feed(&text);
    }

    pub fn build_ended(&mut self, ctx: &Context, scrollback: usize, ok: bool, how: &str) {
        let color = if ok { 2 } else { 31 };
        // (On a line of its own, whatever the output ended with.)
        let line = if std::mem::take(&mut self.build_midline) { "\r\n" } else { "" };
        let end = format!("\x1b[0m{line}\x1b[{color}m{how}\x1b[0m\r\n\r\n");
        self.build_output(ctx, scrollback, false).terminal().feed(end.as_bytes());
    }

    /// What git commands said: written at the end of the Git output.
    pub fn add_git_output(&mut self, ctx: &Context, scrollback: usize, ran: &[crate::git::Ran]) {
        if ran.is_empty() {
            return;
        }
        let view = self.git_output(ctx, scrollback, false);
        for r in ran {
            view.terminal().feed(r.transcript().as_bytes());
        }
    }

    /// A started terminal, in a tab of its own (`as_split`: beside the shown one), under a
    /// session's `text`.
    pub fn add_terminal(&mut self, t: term::Terminal, as_split: bool, text: Arc<str>) -> u64 {
        let view = TerminalView::new(t);
        let id = view.id();
        self.views.insert(id, view);
        self.tabs.add(id, as_split);
        if let Some(tab) = self.tabs.tabs.last_mut() {
            tab.text = SavedText::restored(text);
        }
        self.read_dirs();
        id
    }

    /// Where the terminals' shells are now, for the session (also once a second while the
    /// panel is shown, and before quitting).
    pub fn read_dirs(&mut self) {
        for tab in self.tabs.tabs.iter_mut().filter(|t| !t.exited) {
            if let Some(view) = self.views.get(&tab.id) {
                tab.dir = view.terminal().shell_dir();
            }
        }
    }

    /// The terminals' last `max` lines for the session: of those that printed something, every
    /// `TEXT_EVERY` at most (`all`: now, before quitting). While a full-screen program has
    /// the screen, the lines stay as they were read before it.
    pub fn read_texts(&mut self, ctx: &Context, max: usize, all: bool) {
        let now = Instant::now();
        for tab in self.tabs.tabs.iter_mut().filter(|t| !t.exited) {
            if max == 0 {
                tab.text = SavedText::default();
                continue;
            }
            let Some(view) = self.views.get(&tab.id) else { continue };
            let term = view.terminal();
            let output = term.output_count();
            match tab.text.due(output, term.typed_count(), now) {
                Some(wait) if all || wait.is_zero() => {
                    let text = term.styled_text(max).map_or_else(|| tab.text.text.clone(), Arc::from);
                    tab.text = SavedText { text, restored: false, output, read: Some(now) };
                }
                Some(wait) => ctx.request_repaint_after(wait),
                None => {}
            }
        }
    }

    /// Follow the terminals: those that ended are dimmed in the strip, and named here to be
    /// closed when their shell said it ended well (code 0). Names follow what runs in them.
    /// `drawn`: the panel is on screen.
    pub fn tick(&mut self, ctx: &Context, drawn: bool) -> Vec<u64> {
        if self.views.is_empty() {
            return Vec::new();
        }
        let poll = self.polled.elapsed() >= Duration::from_secs(1);
        if poll {
            self.polled = Instant::now();
            self.read_dirs();
        }
        // (Those on screen empty their own events as they draw.)
        let shown = if drawn { self.shown_terminals() } else { Vec::new() };
        for (id, view) in &self.views {
            if !shown.contains(id) {
                terminal_view::drain_hidden(ctx, view.terminal());
            }
        }
        let mut done = Vec::new();
        for tab in &mut self.tabs.tabs {
            let Some(view) = self.views.get(&tab.id) else { continue };
            let term = view.terminal();
            if let Some((code, _)) = term.exit_status() {
                tab.exited = true;
                tab.foreground = None;
                if code == Some(0) {
                    done.push(tab.id);
                }
            } else if poll {
                tab.foreground = if term.at_shell_prompt() { None } else { term.foreground_process() };
            }
        }
        if self.shown {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        done
    }

    /// Draw the panel into `rect`: the strip, then its view.
    pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, look: &PanelLook, icons: &mut IconTextures) -> PanelOut {
        let ctx = ui.ctx().clone();
        self.rect = Some(rect);
        let chrome = look.chrome;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, chrome.panel);
        let strip = Rect::from_min_size(rect.min, Vec2::new(rect.width(), look.strip_height));
        let content = Rect::from_min_max(Pos2::new(rect.min.x, strip.max.y), rect.max);
        let shown = self.shown_terminals();
        let tab = |t: &TabState| StripTab { id: t.id, title: t.title(), exited: t.exited, current: self.view == View::Terminals && shown.contains(&t.id) };
        let tabs: Vec<StripTab> = self.tabs.tabs.iter().map(tab).collect();
        let problems = if self.view == View::Found { &self.found.model } else { &self.problems.model };
        let model = Strip {
            tabs: &tabs,
            problems_current: self.view == View::Problems,
            found_current: self.view == View::Found,
            found: self.found_title.as_deref(),
            plain: problems.plain,
            git_current: self.view == View::Git,
            build_current: self.view == View::Build,
            build: self.build.is_some(),
            focused: look.focus.in_panel(),
            content_bg: chrome.panel,
            badge: look.badge,
            counts: problems.counts(),
            shown: problems.shown,
            file_scope: problems.scope == problems::Scope::File,
            showing: problems.showing(),
            colors: look.colors,
        };
        self.hits = paint_strip(&painter, strip, &model, chrome, &look.font, icons);

        let mut out = PanelOut::default();
        let mut content_ui = ui.new_child(egui::UiBuilder::new().max_rect(content).layout(Layout::top_down(Align::Min)));
        content_ui.set_clip_rect(content.intersect(ui.clip_rect()));
        match self.view {
            View::Problems | View::Found => {
                let list_of = self.list();
                list_of.refresh(numbers(look.colors));
                let colors = ExplorerColors::from_chrome(chrome);
                let (font, font_size, row_h) = look.list.clone();
                let list = tree_view::Look { colors: &colors, font, font_size, row_h };
                out.actions = list_of.tree.show(&mut content_ui, &list, look.focus == Focus::Problems, content.height());
            }
            View::Git | View::Build | View::Terminals => self.show_views(&mut content_ui, content, look, &mut out),
        }
        // The filter field over its spot in the strip, taking the keyboard when asked.
        if let Some(r) = self.hits.filter.filter(|_| self.lists()) {
            if std::mem::take(&mut self.focus_filter) {
                ctx.memory_mut(|mem| mem.request_focus(filter_id()));
            }
            let list = self.list();
            let (mut changed, escaped) = filter_field(&ctx, r, look, &mut list.model.filter);
            if escaped {
                list.model.filter.clear();
                changed = true;
                ctx.memory_mut(|mem| mem.surrender_focus(filter_id()));
            }
            list.dirty |= changed;
        }
        // The resize cursor over the top edge.
        let hover = ctx.input(|i| i.pointer.hover_pos());
        if self.resize.is_some() || hover.is_some_and(|p| self.resize_zone().is_some_and(|z| z.contains(p))) {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        out
    }

    fn show_views(&mut self, ui: &mut egui::Ui, content: Rect, look: &PanelLook, out: &mut PanelOut) {
        let ids = self.shown_terminals();
        let width = if ids.len() == 2 { ((content.width() - style::HAIRLINE) / 2.0).floor() } else { content.width() };
        for (n, id) in ids.iter().enumerate() {
            let x = content.min.x + n as f32 * (width + style::HAIRLINE);
            let r = Rect::from_min_size(Pos2::new(x, content.min.y), Vec2::new(if n == 1 { content.max.x - x } else { width }, content.height()));
            let Some(view) = self.views.get_mut(id) else { continue };
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            child.set_clip_rect(r.intersect(ui.clip_rect()));
            view.bar_drag = look.bar_drag;
            view.hold_size = look.hold_size;
            view.covered = look.covered.to_vec();
            let o = view.show(&mut child, &look.terminal, look.focus == Focus::Terminal(*id) && look.keys);
            out.bars.extend(view.scrollbar_target(&look.terminal));
            if o.pressed {
                out.pressed = Some(*id);
            }
            if let Some(target) = o.link {
                out.links.push((target, view.link_dir()));
            }
            if n == 1 {
                ui.painter().vline(x - style::HAIRLINE / 2.0, r.y_range(), egui::Stroke::new(style::HAIRLINE, look.chrome.line()));
            }
        }
    }

    /// Show the panel on the terminals, whatever it showed. The terminal that has the keyboard
    /// (the shown one, else the first), if there is one.
    pub fn show_terminals(&mut self) -> Option<u64> {
        self.shown = true;
        self.view = View::Terminals;
        let id = self.tabs.current.or_else(|| self.tabs.tabs.first().map(|t| t.id));
        self.tabs.current = id;
        id
    }

    pub fn mark_dirty(&mut self) {
        self.problems.dirty = true;
        self.found.dirty = true;
    }
}

/// Colors as the tree takes them.
pub fn numbers(colors: [Color32; 3]) -> [u32; 3] {
    colors.map(|c| u32::from_be_bytes([0, c.r(), c.g(), c.b()]))
}

/// How the panel is drawn.
pub struct PanelLook<'a> {
    pub chrome: &'a Chrome,
    /// The strip's font and height.
    pub font: FontId,
    pub strip_height: f32,
    /// The errors and warnings there are.
    pub badge: (usize, usize),
    /// The severities' colors.
    pub colors: [Color32; 3],
    /// The filter field's background, text and cursor.
    pub field: [Color32; 3],
    /// The Problems list's font, its size, and a row's height.
    pub list: (FontId, f32, f32),
    pub terminal: terminal_view::Look<'a>,
    pub focus: Focus,
    /// Keys go to what has the focus (not to a dialog).
    pub keys: bool,
    /// An edge is being dragged: the terminals keep their size until it ends.
    pub hold_size: bool,
    /// A scroll bar is being dragged.
    pub bar_drag: bool,
    /// What is drawn over the panel.
    pub covered: &'a [Rect],
}

/// The Problems filter field's egui id (it keeps keyboard focus).
pub fn filter_id() -> egui::Id {
    egui::Id::unique("eshvi-problems-filter")
}

/// The Problems filter field, over `rect`: its text edited in place. Whether the text changed,
/// and whether Esc was pressed in it.
fn filter_field(ctx: &Context, rect: Rect, look: &PanelLook, text: &mut String) -> (bool, bool) {
    let focused = ctx.memory(|m| m.has_focus(filter_id()));
    let [bg, fg, accent] = look.field;
    let mut changed = false;
    let mut escaped = false;
    // In the scope switch's and severity toggles' text size. Its frame
    // is drawn here: as tall as the text's line and a little, but never
    // past the strip (1pt short of its edges), on the buttons' middle.
    // egui's own frame grows with the line, past the strip.
    let font = style::scaled(&look.font, style::SMALL);
    let row = ctx.fonts_mut(|f| f.row_height(&font));
    let rect = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), (row + 4.0).min(rect.height() + 6.0)));
    let size = Vec2::new(rect.width(), rect.height().max(row));
    let pad = ((size.y - row) / 2.0).floor() as i8;
    let hovered = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| rect.contains(p));
    let stroke = style::field_stroke(look.chrome, focused, hovered);
    egui::Area::new(egui::Id::unique("eshvi-problems-filter-area"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(rect.min.x, rect.center().y - size.y / 2.0))
        .show(ctx, |ui| {
            ui.painter().rect(rect, style::RADIUS, bg, stroke, egui::StrokeKind::Inside);
            let v = ui.visuals_mut();
            v.override_text_color = Some(fg);
            v.selection.stroke = egui::Stroke::new(style::HAIRLINE, accent);
            // (egui's minimum control height would make it taller.)
            ui.spacing_mut().interact_size.y = 0.0;
            let resp = ui.add_sized(
                size,
                egui::TextEdit::singleline(text)
                    .id(filter_id())
                    .hint_text(egui::RichText::new("Filter").font(font.clone()))
                    .font(font)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(style::GAP as i8, pad))),
            );
            // Focus by a click only: Tab is the editor's (completion), but
            // egui gives it to the first field when none has focus, and
            // the keys after it would go here.
            if resp.gained_focus() && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
                resp.surrender_focus();
            }
            if resp.has_focus() {
                // (Else egui takes the keyboard from it at Esc, before it is seen here.)
                let keeps = egui::EventFilter { escape: true, horizontal_arrows: true, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(filter_id(), keeps));
            }
            changed = resp.changed();
            escaped = resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
    (changed, escaped)
}

/// Tab rects laid out left to right in `strip` with the given widths, and
/// a square "+" button after them (`button` wide). Tabs that don't fit are
/// clipped by the strip.
fn terminal_tab_layout(strip: Rect, widths: &[f32], button: f32) -> (Vec<Rect>, Rect) {
    let mut x = strip.min.x;
    let tabs = widths
        .iter()
        .map(|w| {
            let r = Rect::from_min_size(Pos2::new(x, strip.min.y), Vec2::new(w.round(), strip.height()));
            x += w.round();
            r
        })
        .collect();
    (tabs, Rect::from_min_size(Pos2::new(x + 2.0, strip.min.y), Vec2::new(button, strip.height())))
}

/// The height of the panel in points: what was set, else `rows` of text and the strip
/// (`strip` tall, as every strip is); never under 3 rows and the strip or over what leaves
/// 6 rows to the editor.
pub fn clamp_height(wanted: Option<f32>, rows: u32, row: f32, strip: f32, available: f32) -> f32 {
    let min = row * 3.0 + strip;
    let max = (available - row * 6.0).max(min);
    wanted.unwrap_or(rows as f32 * row + strip).clamp(min, max)
}

/// The strip's tabs.
pub struct StripTab {
    pub id: u64,
    pub title: String,
    pub exited: bool,
    pub current: bool,
}

/// What the strip draws.
pub struct Strip<'a> {
    pub tabs: &'a [StripTab],
    /// Problems is the view shown.
    pub problems_current: bool,
    /// What was found is the view shown.
    pub found_current: bool,
    /// What it is of, if there is any.
    pub found: Option<&'a str>,
    /// Nothing is said to be wrong with what the view lists.
    pub plain: bool,
    /// The Git output is the view shown.
    pub git_current: bool,
    /// What the build said is the view shown, and whether there is any.
    pub build_current: bool,
    pub build: bool,
    /// The panel has the keyboard.
    pub focused: bool,
    /// The color of the panel's content, which the current tab joins.
    pub content_bg: Color32,
    /// Errors and warnings in the workspace: the Problems button's counts.
    pub badge: (usize, usize),
    /// Errors, warnings and infos in the scope, and which are listed.
    pub counts: [usize; 3],
    pub shown: [bool; 3],
    pub file_scope: bool,
    /// The current file's errors and warnings, and the workspace's.
    pub showing: (usize, usize),
    /// The severities' colors.
    pub colors: [Color32; 3],
}

/// A button of the strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Problems,
    Found,
    Git,
    Build,
    Tab(u64),
    CloseTab(u64),
    New,
    Split,
    /// Hides the panel.
    Close,
    Scope,
    Severity(Severity),
    /// The filter field (egui handles it).
    Filter,
}

/// Where the strip's buttons were drawn.
#[derive(Clone, Debug, Default)]
pub struct StripHits {
    pub strip: Option<Rect>,
    pub tabs: Vec<(Rect, u64)>,
    pub closes: Vec<(Rect, u64)>,
    pub problems: Option<Rect>,
    pub found: Option<Rect>,
    pub git: Option<Rect>,
    pub build: Option<Rect>,
    pub new: Option<Rect>,
    pub split: Option<Rect>,
    pub close: Option<Rect>,
    pub scope: Option<Rect>,
    pub severity: Vec<(Rect, Severity)>,
    pub filter: Option<Rect>,
}

impl StripHits {
    pub fn at(&self, pos: Pos2) -> Option<Hit> {
        let on = |r: &Option<Rect>| r.is_some_and(|r| r.contains(pos));
        if on(&self.split) {
            Some(Hit::Split)
        } else if let Some(&(_, id)) = self.closes.iter().find(|(r, _)| r.contains(pos)) {
            Some(Hit::CloseTab(id))
        } else if let Some(&(_, s)) = self.severity.iter().find(|(r, _)| r.contains(pos)) {
            Some(Hit::Severity(s))
        } else if on(&self.filter) {
            Some(Hit::Filter)
        } else if on(&self.scope) {
            Some(Hit::Scope)
        } else if on(&self.close) {
            Some(Hit::Close)
        } else if on(&self.problems) {
            Some(Hit::Problems)
        } else if on(&self.found) {
            Some(Hit::Found)
        } else if on(&self.git) {
            Some(Hit::Git)
        } else if on(&self.build) {
            Some(Hit::Build)
        } else if on(&self.new) {
            Some(Hit::New)
        } else {
            self.tabs.iter().find(|(r, _)| r.contains(pos)).map(|&(_, id)| Hit::Tab(id))
        }
    }
}

/// Draw the strip: a tab per terminal (a prompt glyph and the title, dimmed once the
/// process exited, "×" while hovered), "+" and the split button; at the right end the
/// Problems button (with the error and warning counts), the Git output's and "×", and,
/// with Problems shown, its controls left of them: the current-file switch, the
/// severity toggles and room for the filter field. What was found has a button left of
/// Problems', and the same controls; the build output's is left of that.
pub fn paint_strip(
    painter: &egui::Painter,
    strip: Rect,
    model: &Strip,
    chrome: &Chrome,
    font: &FontId,
    icons: &mut IconTextures,
) -> StripHits {
    let mut hits = StripHits { strip: Some(strip), ..Default::default() };
    let (fg, panel) = (chrome.fg, chrome.panel);
    let line = egui::Stroke::new(style::HAIRLINE, chrome.line());
    let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
    painter.rect_filled(strip, 0.0, panel);
    painter.hline(strip.x_range(), strip.min.y + 0.5, line);
    painter.hline(strip.x_range(), strip.max.y - 0.5, line);
    let focused = model.focused;
    let glyph_w = (font.size * 0.9).round();
    let pad = style::TAB_PAD;
    let mut galleys: Vec<_> = model
        .tabs
        .iter()
        .map(|t| {
            let mut color = chrome.text(t.current && focused);
            if t.exited {
                color = chrome.dim(color);
            }
            (t.id, t.current, color, painter.layout_no_wrap(t.title.clone(), font.clone(), color))
        })
        .collect();
    // The buttons at the right end, left of "×": Problems (with the workspace's error
    // and warning counts, as the status bar shows them) and the Git output.
    let h = strip.height();
    let counts_font = style::scaled(font, style::SMALL);
    let counts_w = status_bar::problem_counts_width(&painter, &counts_font, (model.badge.0 as u32, model.badge.1 as u32));
    let problems_w = counts_w + 2.0 * style::GAP;
    let git_w = (h * 1.1).round();
    let close = Rect::from_min_max(Pos2::new(strip.max.x - 6.0 - h, strip.min.y), Pos2::new(strip.max.x - 6.0, strip.max.y));
    let button_h = style::button_size(h);
    let button_at = |right: f32, w: f32| Rect::from_center_size(Pos2::new(right - w / 2.0, strip.center().y), Vec2::new(w, button_h));
    let git_button = button_at(close.min.x - 2.0, git_w);
    let problems_button = button_at(git_button.min.x - 2.0, problems_w);
    let found_button = model.found.map(|_| button_at(problems_button.min.x - 2.0, git_w));
    let build_button = model.build.then(|| button_at(found_button.unwrap_or(problems_button).min.x - 2.0, git_w));
    let first_button = build_button.or(found_button).unwrap_or(problems_button).min.x;
    // (Room for a "×" shown while hovered.)
    let close_w = style::button_size(strip.height());
    let fixed = glyph_w + style::GAP + 4.0 + close_w + 1.5 * pad;
    let mut widths: Vec<f32> = galleys.iter().map(|(.., g)| fixed + g.size().x).collect();
    // Too many or too long: the titles give up room, ending in "…", so the
    // tabs end before "+", split and the buttons.
    let room = first_button - 6.0 - strip.height() * 2.0 - 10.0 - strip.min.x;
    if widths.iter().sum::<f32>() > room && !galleys.is_empty() {
        let title_max = (room / galleys.len() as f32 - fixed).max(font.size * 2.0);
        for (i, (.., color, g)) in galleys.iter_mut().enumerate() {
            if g.size().x > title_max {
                let mut job = egui::text::LayoutJob::single_section(g.text().to_owned(), egui::TextFormat::simple(font.clone(), *color));
                job.wrap = egui::text::TextWrapping::truncate_at_width(title_max);
                *g = painter.layout_job(job);
                widths[i] = fixed + g.size().x;
            }
        }
    }
    let (tabs, plus) = terminal_tab_layout(strip, &widths, strip.height());
    // Still too many (the titles shrink only so far): the tabs are cut at their room, and
    // "+" and split keep theirs before the buttons instead of being drawn over them.
    let tabs_end = strip.min.x + room;
    let plus = if plus.min.x > tabs_end + 2.0 { Rect::from_min_size(Pos2::new(tabs_end + 2.0, strip.min.y), plus.size()) } else { plus };
    let tabs_room = Rect::from_x_y_ranges(strip.min.x..=tabs_end.max(strip.min.x), strip.y_range());
    let tab_painter = painter.with_clip_rect(painter.clip_rect().intersect(tabs_room));
    let look = tab_strip::TabLook { chrome, content_bg: model.content_bg, focused, height: strip.height() };
    let hover = painter.ctx().input(|i| i.pointer.hover_pos()).filter(|p| tabs_room.contains(*p));
    for ((id, current, color, galley), rect) in galleys.into_iter().zip(tabs) {
        // The shared tab (`paint_tab`) with a prompt glyph "›_" for its icon; "×" while hovered closes it.
        let hit = tab_strip::paint_tab(&tab_painter, &look, rect, current, galley, color, glyph_w, hover, None, &mut |p, icon, color| {
            let c = Pos2::new(icon.min.x + glyph_w * 0.3, icon.center().y);
            let s = glyph_w * 0.22;
            let glyph_color = if current { mix(mode_color("terminal"), fg, style::TINT) } else { color };
            let stroke = egui::Stroke::new(style::STROKE, glyph_color);
            p.line_segment([c + Vec2::new(-s, -s), c + Vec2::new(0.0, 0.0)], stroke);
            p.line_segment([c + Vec2::new(0.0, 0.0), c + Vec2::new(-s, s)], stroke);
            p.hline(c.x + s * 0.6..=c.x + s * 2.4, c.y + s, stroke);
        });
        if hit.hovered && tabs_room.contains_rect(hit.slot) {
            hits.closes.push((hit.slot, id));
        }
        if rect.min.x < tabs_end {
            hits.tabs.push((rect.intersect(tabs_room), id));
        }
    }
    // "+" button.
    style::glyph_button(&painter, Glyph::Plus, plus.center(), h, chrome, panel, style::hovered(&painter, plus));
    hits.new = Some(plus);
    // Split: a terminal beside the shown one (a box halved).
    let split = plus.translate(Vec2::new(plus.width(), 0.0));
    let split_hovered = style::hovered(&painter, split);
    let button = Rect::from_center_size(split.center(), Vec2::splat(style::button_size(h)));
    style::paint_button_fill(&painter, button, chrome, panel, split_hovered, false);
    style::paint_halves(&painter, split.center(), (h * 0.5).round(), chrome.text(split_hovered));
    hits.split = Some(split);
    // "×" at the right end: hides the panel.
    style::glyph_button(&painter, Glyph::Cross, close.center(), h, chrome, panel, style::hovered(&painter, close));
    hits.close = Some(close);
    // Problems and the Git output: the one shown is lit, as the diff view's layout buttons are.
    for (rect, on, tip) in [(problems_button, model.problems_current, "Problems (⇧⌘M)"), (git_button, model.git_current, "Git Output (⇧⌘U)")] {
        let hovered = style::hovered(&painter, rect);
        style::paint_button_fill(&painter, rect, chrome, panel, hovered, on);
        let color = chrome.text(on || hovered);
        if rect == problems_button {
            let at = Pos2::new(rect.min.x + style::GAP, rect.center().y);
            status_bar::paint_problem_counts(&painter, icons, at, color, &counts_font, (model.badge.0 as u32, model.badge.1 as u32), [model.colors[0], model.colors[1]]);
        } else {
            style::paint_icon(&painter, style::Icon::Branch, rect.center(), style::icon_size(h), color);
        }
        if hovered {
            tab_strip::show_strip_tooltip(painter.ctx(), rect, tip);
        }
    }
    let found_tip = format!("Found: {}", model.found.unwrap_or_default());
    for (rect, on, icon, tip) in [(found_button, model.found_current, style::Icon::List, &*found_tip), (build_button, model.build_current, style::Icon::Build, "Build Output")] {
        let Some(rect) = rect else { continue };
        let hovered = style::hovered(&painter, rect);
        style::paint_button_fill(&painter, rect, chrome, panel, hovered, on);
        style::paint_icon(&painter, icon, rect.center(), style::icon_size(h), chrome.text(on || hovered));
        if hovered {
            tab_strip::show_strip_tooltip(painter.ctx(), rect, tip);
        }
    }
    hits.found = found_button;
    hits.build = build_button;
    hits.problems = Some(problems_button);
    hits.git = Some(git_button);

    // Problems' controls, right to left from its button: the current-file switch, the
    // severity toggles, the filter field. A group that would reach the tabs
    // is left out, the field shrinks first.
    if model.problems_current || model.found_current {
        let small = style::scaled(font, style::SMALL);
        let tabs_end = split.max.x + 8.0;
        let (top, bottom) = (strip.min.y + 4.0, strip.max.y - 4.0);
        let toggle = Rect::from_center_size(
            Pos2::new(first_button - 4.0 - h / 2.0, strip.center().y),
            Vec2::new((h * 1.1).round(), style::button_size(h)),
        );
        let mut x = toggle.min.x - 4.0;
        if x < tabs_end {
            return hits;
        }
        let toggle_hovered = style::hovered(&painter, toggle);
        style::paint_button_fill(&painter, toggle, chrome, panel, toggle_hovered, model.file_scope);
        style::paint_page(&painter, toggle.center(), (h * 0.5).round(), chrome.text(model.file_scope || toggle_hovered));
        hits.scope = Some(toggle);
        if toggle_hovered {
            let what = if model.found_current { "what is in the current file" } else { "the current file's problems" };
            let tip = if model.file_scope { format!("Showing {what}") } else { format!("Show only {what}") };
            tab_strip::show_strip_tooltip(painter.ctx(), toggle, &tip);
        }
        // Severity toggles: the severity's icon (VS Code's) and count, in its
        // color; dimmed while hidden.
        x -= 10.0;
        let size = (small.size * 1.05).round();
        let toggles: Vec<_> = [(Severity::Info, "info"), (Severity::Warn, "warning"), (Severity::Error, "error")]
            .into_iter()
            .filter(|_| !model.plain)
            .map(|(kind, icon)| {
                let i = kind.index();
                let on = model.shown[i];
                let color = if on { model.colors[i] } else { chrome.dim(chrome.dim(model.colors[i])) };
                let galley = painter.layout_no_wrap(model.counts[i].to_string(), small.clone(), color);
                let rect = Rect::from_min_max(Pos2::new(x - galley.size().x - size - 5.0 - 18.0, top), Pos2::new(x, bottom));
                x = rect.min.x - 3.0;
                (rect, kind, icon, on, color, galley)
            })
            .collect();
        if x < tabs_end {
            return hits;
        }
        for (rect, kind, icon, on, color, galley) in toggles {
            if on {
                painter.rect_filled(rect, style::RADIUS, chrome.shade(panel, style::SUBTLE));
            }
            // Centered on the digits (not the text's box, which is taller
            // above them than below).
            let text_pos = Pos2::new(rect.min.x + 9.0 + size + 5.0, rect.center().y - galley.size().y / 2.0);
            let middle = text_pos.y + digits_middle(&galley, small.size);
            icons.paint_codicon(&painter, icon, Pos2::new(rect.min.x + 9.0 + size / 2.0, middle), size, color);
            painter.galley(text_pos, galley, color);
            hits.severity.push((rect, kind));
        }
        // The text filter's field (drawn by egui over this spot), as wide as
        // there's room for, up to 170; with none, how much of the workspace
        // the current file is.
        let field_w = 170.0_f32.min(x - 8.0 - tabs_end);
        if field_w > 60.0 {
            hits.filter = Some(Rect::from_min_max(Pos2::new(x - 8.0 - field_w, top), Pos2::new(x - 8.0, bottom)));
        } else if model.file_scope {
            let note = format!("Showing {} of {}", model.showing.0, model.showing.1);
            let galley = painter.layout_no_wrap(note, small, chrome.faint());
            let left = x - 8.0 - galley.size().x;
            if left >= tabs_end {
                painter.galley(Pos2::new(left, strip.center().y - galley.size().y / 2.0), galley, fg);
            }
        }
    }
    hits
}

/// What a frame of the panel asks the app to do.
#[derive(Default)]
pub struct PanelOut {
    pub pressed: Option<u64>,
    pub links: Vec<(links::Target, Option<PathBuf>)>,
    pub actions: Vec<tree_view::Action>,
    /// The terminals' scroll bars.
    pub bars: Vec<scrollbar::Target>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_tabs_layout() {
        let strip = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(500.0, 20.0));
        let (tabs, plus) = terminal_tab_layout(strip, &[80.0, 60.0], 20.0);
        assert_eq!(tabs[0], Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(80.0, 20.0)));
        assert_eq!(tabs[1].min.x, 180.0);
        assert!(tabs[1].contains(Pos2::new(200.0, 60.0)) && !tabs[0].contains(Pos2::new(200.0, 60.0)));
        assert_eq!(plus, Rect::from_min_size(Pos2::new(242.0, 50.0), Vec2::new(20.0, 20.0)));
        let (none, plus) = terminal_tab_layout(strip, &[], 20.0);
        assert!(none.is_empty());
        assert_eq!(plus.min.x, 102.0);
    }

    fn tabs(n: u64) -> TabSet {
        let mut t = TabSet::default();
        for id in 1..=n {
            t.add(id * 10, false);
        }
        t
    }

    #[test]
    fn a_tab_is_named_after_what_runs_in_it_else_by_its_number() {
        let mut t = TabState { id: 1, seq: 3, exited: false, foreground: None, dir: None, text: SavedText::default() };
        assert_eq!(t.title(), "Terminal 3");
        t.foreground = Some("cargo".into());
        assert_eq!(t.title(), "cargo");
        t.exited = true;
        assert_eq!(t.title(), "Terminal 3");
        t.exited = false;
        t.foreground = Some(String::new());
        assert_eq!(t.title(), "Terminal 3");
    }

    #[test]
    fn a_session_has_the_folders_of_the_terminals_that_run() {
        let mut t = tabs(4);
        for (i, tab) in t.tabs.iter_mut().enumerate() {
            tab.dir = Some(format!("/p/{i}").into());
        }
        // The first one's shell ended: it isn't saved, and the places are among the rest.
        t.tabs[0].exited = true;
        t.show(Some(40), Some(20));
        t.tabs[2].text = SavedText::restored("$ ls".into());
        let saved = |n: u32, text: &str| SavedTerminal { dir: format!("/p/{n}"), text: text.into() };
        assert_eq!(t.session(), (vec![saved(1, ""), saved(2, "$ ls"), saved(3, "")], Some(2), Some(0)));
        t.show(Some(10), None);
        assert_eq!((t.session().1, t.session().2), (None, None));
        assert_eq!(TabSet::default().session(), (vec![], None, None));
        // Nothing to show: what was shown stays; a split is never the shown one itself.
        t.show(None, Some(30));
        assert_eq!((t.current, t.split), (Some(10), Some(30)));
        t.show(Some(30), Some(30));
        assert_eq!((t.current, t.split), (Some(30), None));
    }

    #[test]
    fn a_terminals_lines_are_read_when_it_printed_and_not_too_often() {
        let now = Instant::now();
        let mut t = SavedText::default();
        assert_eq!(t.due(0, 0, now), None, "nothing printed");
        assert_eq!(t.due(3, 0, now), Some(Duration::ZERO));
        t = SavedText { output: 3, read: Some(now), ..t };
        assert_eq!(t.due(3, 0, now + TEXT_EVERY), None);
        assert_eq!(t.due(4, 0, now + Duration::from_secs(4)), Some(TEXT_EVERY - Duration::from_secs(4)));
        assert_eq!(t.due(4, 0, now + TEXT_EVERY), Some(Duration::ZERO));
        // A restored one's stay until something is typed in it, however much its shell prints.
        let t = SavedText::restored("$ ls".into());
        assert_eq!((t.due(9, 0, now), t.due(9, 1, now)), (None, Some(Duration::ZERO)));
        // (None came with it: a new terminal's.)
        assert_eq!(SavedText::restored("".into()).due(9, 0, now), Some(Duration::ZERO));
    }

    #[test]
    fn tabs_are_numbered_as_they_are_opened_and_the_newest_is_shown() {
        let mut t = tabs(3);
        assert_eq!(t.current, Some(30));
        assert_eq!(t.tabs.iter().map(|t| t.seq).collect::<Vec<_>>(), [1, 2, 3]);
        // Closing one doesn't renumber; the next is still one more.
        t.remove(20);
        t.add(40, false);
        assert_eq!(t.get(40).unwrap().seq, 4);
        assert_eq!(t.ids(), [10, 30, 40]);
    }

    #[test]
    fn closing_the_shown_tab_shows_its_neighbour() {
        let mut t = tabs(4);
        t.select(20);
        assert!(t.remove(20));
        assert_eq!(t.current, Some(30));
        // The last one: the one before.
        t.select(40);
        t.remove(40);
        assert_eq!(t.current, Some(30));
        // A tab that isn't shown goes without changing what is.
        t.remove(10);
        assert_eq!(t.current, Some(30));
        assert!(!t.remove(30));
        assert_eq!(t.current, None);
        // (An unknown tab changes nothing.)
        assert!(!t.remove(99));
    }

    #[test]
    fn a_split_is_beside_the_shown_tab_and_closing_either_keeps_the_other() {
        let mut t = tabs(2);
        t.add(30, true);
        assert_eq!((t.current, t.split), (Some(20), Some(30)));
        assert!(t.remove(30));
        assert_eq!((t.current, t.split), (Some(20), None));
        t.add(40, true);
        // The shown one closes: the split takes its place.
        t.remove(20);
        assert_eq!((t.current, t.split), (Some(40), None));
        // With nothing shown, a "split" is just the shown one.
        let mut empty = TabSet::default();
        empty.add(1, true);
        assert_eq!((empty.current, empty.split), (Some(1), None));
    }

    #[test]
    fn selecting_a_tab_in_the_split_leaves_both_where_they_are() {
        let mut t = tabs(2);
        t.add(30, true);
        t.select(30);
        assert_eq!((t.current, t.split), (Some(20), Some(30)));
        t.select(10);
        assert_eq!((t.current, t.split), (Some(10), Some(30)));
        t.select(99);
        assert_eq!(t.current, Some(10));
    }

    #[test]
    fn a_restarted_tab_takes_the_place_of_the_old_one() {
        let mut t = tabs(3);
        t.select(20);
        t.replace(20, 99);
        assert_eq!(t.ids(), [10, 99, 30]);
        assert_eq!((t.current, t.split), (Some(99), None));
        // A split too; an unknown tab changes nothing.
        t.add(40, true);
        t.replace(40, 41);
        t.replace(7, 8);
        assert_eq!((t.current, t.split), (Some(99), Some(41)));
        assert_eq!(t.ids(), [10, 99, 30, 41]);
    }

    #[test]
    fn next_and_previous_wrap_around() {
        let t = tabs(3);
        assert_eq!(t.cycle(Some(30), 1), Some(10));
        assert_eq!(t.cycle(Some(10), -1), Some(30));
        assert_eq!(t.cycle(Some(10), 1), Some(20));
        // From nothing (Problems is shown): the first, or the last.
        assert_eq!(t.cycle(None, 1), Some(10));
        assert_eq!(t.cycle(None, -1), Some(30));
        assert_eq!(TabSet::default().cycle(None, 1), None);
    }

    #[test]
    fn the_height_is_rows_until_dragged_and_stays_between_its_limits() {
        // 12 rows of text and the strip, 20 points each.
        assert_eq!(clamp_height(None, 12, 20.0, 20.0, 800.0), 260.0);
        assert_eq!(clamp_height(Some(300.0), 12, 20.0, 20.0, 800.0), 300.0);
        // Not under 3 rows and the strip, nor so tall that the editor has under 6.
        assert_eq!(clamp_height(Some(10.0), 12, 20.0, 20.0, 800.0), 80.0);
        assert_eq!(clamp_height(Some(790.0), 12, 20.0, 20.0, 800.0), 680.0);
        // A window too short for both: the minimum.
        assert_eq!(clamp_height(None, 12, 20.0, 20.0, 100.0), 80.0);
        // A taller strip (`[layout] tab_height`) takes its own height, not a row's.
        assert_eq!(clamp_height(None, 12, 20.0, 31.0, 800.0), 271.0);
        assert_eq!(clamp_height(Some(10.0), 12, 20.0, 31.0, 800.0), 91.0);
        assert_eq!(clamp_height(None, 12, 20.0, 16.0, 800.0), 256.0);
    }

    #[test]
    fn strip_buttons_are_found_where_they_were_drawn() {
        let r = |x: f32, w: f32| Rect::from_min_size(Pos2::new(x, 0.0), Vec2::new(w, 20.0));
        let hits = StripHits {
            tabs: vec![(r(100.0, 80.0), 7)],
            closes: vec![(r(160.0, 18.0), 7)],
            problems: Some(r(360.0, 50.0)),
            git: Some(r(410.0, 24.0)),
            new: Some(r(180.0, 20.0)),
            split: Some(r(200.0, 20.0)),
            close: Some(r(440.0, 20.0)),
            scope: Some(r(334.0, 20.0)),
            severity: vec![(r(240.0, 40.0), Severity::Error)],
            filter: Some(r(290.0, 40.0)),
            ..Default::default()
        };
        let at = |x: f32| hits.at(Pos2::new(x, 10.0));
        assert_eq!(at(110.0), Some(Hit::Tab(7)));
        // The "×" over the tab wins.
        assert_eq!(at(165.0), Some(Hit::CloseTab(7)));
        assert_eq!(at(190.0), Some(Hit::New));
        assert_eq!(at(210.0), Some(Hit::Split));
        assert_eq!(at(250.0), Some(Hit::Severity(Severity::Error)));
        assert_eq!(at(300.0), Some(Hit::Filter));
        assert_eq!(at(340.0), Some(Hit::Scope));
        assert_eq!(at(450.0), Some(Hit::Close));
        assert_eq!(at(357.0), None);
    }

    #[test]
    fn the_problems_and_git_buttons_are_found_where_they_were_drawn() {
        let r = |x: f32, w: f32| Rect::from_min_size(Pos2::new(x, 0.0), Vec2::new(w, 20.0));
        let hits = StripHits { problems: Some(r(300.0, 60.0)), git: Some(r(362.0, 24.0)), close: Some(r(400.0, 20.0)), ..Default::default() };
        let at = |x: f32| hits.at(Pos2::new(x, 10.0));
        assert_eq!(at(310.0), Some(Hit::Problems));
        assert_eq!(at(350.0), Some(Hit::Problems));
        assert_eq!(at(370.0), Some(Hit::Git));
        assert_eq!(at(410.0), Some(Hit::Close));
        // Between them nothing is.
        assert_eq!(at(361.0), None);
        assert_eq!(at(390.0), None);
    }

    #[test]
    fn the_panel_shows_the_terminals_whatever_it_showed_last() {
        let mut bottom = BottomPanel::new();
        // A new panel is on the terminals.
        assert_eq!(bottom.view, View::Terminals);
        bottom.tabs.add(5, false);
        bottom.tabs.add(6, false);
        bottom.tabs.select(5);
        for last in [View::Problems, View::Git] {
            bottom.view = last;
            bottom.shown = false;
            assert_eq!(bottom.show_terminals(), Some(5));
            assert!(bottom.shown);
            assert_eq!(bottom.view, View::Terminals);
            assert_eq!(bottom.shown_terminals(), [5]);
        }
        // With none (the app starts one before this), nothing has the keyboard.
        let mut none = BottomPanel::new();
        none.view = View::Problems;
        assert_eq!(none.show_terminals(), None);
        assert_eq!(none.view, View::Terminals);
    }

    fn model<'a>(tabs: &'a [StripTab], problems_current: bool, file_scope: bool) -> Strip<'a> {
        Strip {
            tabs,
            problems_current,
            found_current: false,
            found: None,
            plain: false,
            git_current: false,
            build_current: false,
            build: false,
            focused: true,
            content_bg: Color32::TRANSPARENT,
            badge: (2, 1),
            counts: [2, 1, 4],
            shown: [true, true, false],
            file_scope,
            showing: (1, 3),
            colors: [Color32::from_rgb(0xf1, 0x4c, 0x4c), Color32::from_rgb(0xcc, 0xa7, 0x00), Color32::from_rgb(0x37, 0x94, 0xff)],
        }
    }

    fn some_tabs() -> Vec<StripTab> {
        vec![
            StripTab { id: 1, title: "Terminal 1".into(), exited: false, current: false },
            StripTab { id: 2, title: "cargo".into(), exited: false, current: true },
            StripTab { id: 3, title: "Terminal 3".into(), exited: true, current: false },
        ]
    }

    /// The strip with Problems selected, the Git output selected and with a terminal; wide and narrow; dark and light.
    #[test]
    fn the_strip() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            for (name, width, problems_current, file_scope) in [
                ("problems", 840.0, true, false),
                ("problems_file", 840.0, true, true),
                ("git", 840.0, false, false),
                ("terminals", 840.0, false, false),
                ("narrow", 420.0, true, false),
                ("build", 840.0, false, false),
            ] {
                // (Kept between frames: the icons are loaded on the first and drawn on the next.)
                let mut icons = IconTextures::default();
                let mut harness = Harness::builder().with_size(Vec2::new(width, 28.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
                    let screen = ui.ctx().content_rect();
                    ui.painter().rect_filled(screen, 0.0, chrome.bg);
                    let mut tabs = some_tabs();
                    // (The Git output is shown with no terminal tab current.)
                    tabs.iter_mut().for_each(|t| t.current &= name != "git" && name != "build");
                    let mut m = model(&tabs, problems_current, file_scope);
                    m.git_current = name == "git";
                    if name == "build" {
                        (m.build, m.build_current, m.found) = (true, true, Some("make"));
                    }
                    paint_strip(ui.painter(), screen, &m, &chrome, &FontId::proportional(12.0), &mut icons);
                });
                harness.run();
                harness.snapshot(format!("bottom_strip_{name}_{theme}"));
                results.extend_harness(&mut harness);
            }
        }
        results.unwrap();
    }

    #[test]
    fn the_strip_reports_its_buttons_and_leaves_room_for_the_filter() {
        use egui_kittest::Harness;
        let chrome = crate::style::testing::themes()[0].1;
        let hits_at = |width: f32, problems_current: bool| {
            let out = std::rc::Rc::new(std::cell::RefCell::new(StripHits::default()));
            let sink = out.clone();
            let mut harness = Harness::builder().with_size(Vec2::new(width, 28.0)).build_ui(move |ui| {
                let tabs = some_tabs();
                let mut icons = IconTextures::default();
                let m = model(&tabs, problems_current, false);
                *sink.borrow_mut() = paint_strip(ui.painter(), ui.ctx().content_rect(), &m, &chrome, &FontId::proportional(12.0), &mut icons);
            });
            harness.run();
            let hits = out.borrow().clone();
            hits
        };
        let wide = hits_at(840.0, true);
        assert_eq!(wide.tabs.len(), 3);
        assert!(wide.new.is_some() && wide.split.is_some() && wide.close.is_some());
        // The tabs start at the left; Problems, then Git, then "×" at the right end.
        assert!(wide.tabs[0].0.min.x < 1.0);
        let (problems, git, close) = (wide.problems.unwrap(), wide.git.unwrap(), wide.close.unwrap());
        assert!(wide.split.unwrap().max.x < problems.min.x && problems.max.x <= git.min.x && git.max.x <= close.min.x);
        assert_eq!(wide.severity.len(), 3);
        assert!(wide.scope.is_some() && wide.filter.is_some());
        // The controls don't overlap the tabs, "+" or split, and end before the buttons.
        let tabs_end = wide.split.unwrap().max.x;
        assert!(wide.filter.unwrap().min.x > tabs_end && wide.severity.iter().all(|(r, _)| r.min.x > tabs_end));
        assert!(wide.scope.unwrap().max.x <= problems.min.x);
        // With a terminal shown, Problems' controls aren't there.
        let term = hits_at(840.0, false);
        assert!(term.scope.is_none() && term.filter.is_none() && term.severity.is_empty());
        // The buttons are there with Problems not shown too.
        assert!(term.problems.is_some() && term.git.is_some());
        // A narrow strip drops the field, then the toggles; the buttons stay.
        let narrow = hits_at(520.0, true);
        assert!(narrow.filter.is_none());
        let tiny = hits_at(400.0, true);
        assert!(tiny.severity.is_empty() && tiny.new.is_some() && tiny.problems.is_some() && tiny.git.is_some());
        // Too narrow even for shortened titles (seen in the VM): the tabs are cut, and "+",
        // split and "×" keep their places, apart and inside the strip.
        for width in [300.0, 220.0] {
            let h = hits_at(width, false);
            let (new, split, close) = (h.new.unwrap(), h.split.unwrap(), h.close.unwrap());
            let (problems, git) = (h.problems.unwrap(), h.git.unwrap());
            assert!(new.max.x <= split.min.x + 0.5 && split.max.x <= problems.min.x && git.max.x <= close.min.x, "{width}: {new:?} {split:?} {close:?}");
            assert!(close.max.x <= width);
            assert!(h.tabs.iter().all(|(r, _)| r.max.x <= new.min.x), "{width}: tabs end before +");
        }
    }

    fn problem(file: &str, lnum: usize, severity: Severity, message: &str, source: &str, code: &str) -> problems::Item {
        problems::Item { file: file.into(), lnum, col: 5, severity, message: message.into(), source: source.into(), code: code.into() }
    }

    /// The Problems list in the panel: rows, a selected row lit while focused, a long
    /// message that keeps its place visible, and the empty note.
    #[test]
    fn the_problems_list() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            for (name, width, focused, empty) in [("wide", 640.0, true, false), ("unfocused", 640.0, false, false), ("narrow", 300.0, true, false), ("empty", 300.0, false, true)] {
                let mut model = problems::Model::new();
                model.root = Some("/p".into());
                if !empty {
                    model.set(vec![
                        problem("/p/src/main.rs", 12, Severity::Error, "mismatched types: expected `u8`, found `String` in this very long message", "rust-analyzer", "E0308"),
                        problem("/p/src/main.rs", 30, Severity::Warn, "unused variable: `x`", "rustc", ""),
                        problem("/p/lib.lua", 3, Severity::Info, "global `vim`", "", ""),
                    ]);
                }
                let mut tree = TreeView::new();
                tree.keep_hints = true;
                let rows = model.rows([0xf14c4c, 0xcca700, 0x3794ff]);
                tree.set(lists::TreeSet { nodes: rows.nodes, message: model.empty_note().map(str::to_owned), merge: true, ..Default::default() });
                if !empty {
                    tree.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
                    tree.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
                }
                let tabs = some_tabs();
                let mut harness = Harness::builder()
                    .with_size(Vec2::new(width, 150.0))
                    .with_pixels_per_point(2.0)
                    .with_accessibility_check(false)
                    .wgpu()
                    .with_context_setup(crate::style::testing::system_font)
                    .build_ui_state(
                        move |ui, tree: &mut TreeView| {
                            let colors = ExplorerColors::from_chrome(&chrome);
                            let screen = ui.ctx().content_rect();
                            ui.painter().rect_filled(screen, 0.0, chrome.panel);
                            let strip = Rect::from_min_size(screen.min, Vec2::new(screen.width(), 24.0));
                            let m = model_for(&tabs);
                            paint_strip(ui.painter(), strip, &m, &chrome, &FontId::proportional(12.0), &mut IconTextures::default());
                            let content = Rect::from_min_max(Pos2::new(screen.min.x, strip.max.y), screen.max);
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
                            let look = tree_view::Look { colors: &colors, font: FontId::proportional(13.0), font_size: 13.0, row_h: crate::side_bar::row_height(13.0) };
                            tree.show(&mut child, &look, focused, content.height());
                        },
                        tree,
                    );
                harness.run();
                harness.snapshot(format!("bottom_problems_{name}_{theme}"));
                results.extend_harness(&mut harness);
            }
        }
        results.unwrap();
    }

    fn model_for(tabs: &[StripTab]) -> Strip<'_> {
        model(tabs, true, false)
    }

    /// A git command as the operations thread would have recorded it, at 12:03:04.
    fn ran(args: &[&str], code: i32, took_ms: u64, stdout: &str, stderr: &str) -> crate::git::Ran {
        use chrono::TimeZone;
        crate::git::Ran {
            args: args.iter().map(|a| a.to_string()).collect(),
            dir: "/p".into(),
            when: chrono::Local.with_ymd_and_hms(2026, 11, 16, 12, 3, 4).unwrap(),
            took: Duration::from_millis(took_ms),
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn some_git_output() -> Vec<crate::git::Ran> {
        vec![
            ran(&["add", "-A"], 0, 40, "", ""),
            ran(&["commit", "-m", "Show the Git output"], 0, 310, "[main 1a2b3c4] Show the Git output\n 3 files changed, 120 insertions(+), 4 deletions(-)", ""),
            ran(
                &["push", "origin", "main"],
                0,
                2300,
                "",
                "remote: Create a pull request for 'main' on GitHub by visiting:\nremote:   https://github.com/o/r/pull/new/main\nTo github.com:o/r.git\n   a1b2c3d..e4f5a6b  main -> main",
            ),
            ran(&["pull", "--no-edit", "--no-rebase"], 1, 120, "", "fatal: Authentication failed for 'https://github.com/o/r.git/'"),
        ]
    }

    /// The text on a terminal's screen, a row each, with the empty rows after it cut.
    fn screen_text(t: &term::Terminal) -> Vec<String> {
        let (cols, rows) = (t.size().cols as usize, t.size().rows as usize);
        let mut out: Vec<String> = (0..rows).map(|r| t.text_between((r, 0), (r, cols - 1)).trim_end().to_owned()).collect();
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out
    }

    #[test]
    fn the_git_output_shows_each_command_and_its_output() {
        let t = term::Terminal::output(term::Size { cols: 90, rows: 30, cell_w: 8, cell_h: 16 }, term::Palette::default(), 1000, None);
        for r in some_git_output() {
            t.feed(r.transcript().as_bytes());
        }
        let rows = screen_text(&t);
        // The time, then the command; its words as they were; a blank line between entries.
        assert_eq!(rows[0], "[12:03:04] git add -A");
        assert_eq!(rows[1], "");
        assert_eq!(rows[2], "[12:03:04] git commit -m 'Show the Git output'");
        assert_eq!(rows[3], "[main 1a2b3c4] Show the Git output");
        assert_eq!(rows[6], "[12:03:04] git push origin main (2.3s)");
        assert_eq!(rows[7], "remote: Create a pull request for 'main' on GitHub by visiting:");
        // A failure ends with its exit code.
        assert_eq!(&rows[rows.len() - 2..], ["fatal: Authentication failed for 'https://github.com/o/r.git/'", "exit 1"].map(String::from));
        // The command is bold and the time dim; the exit line is red.
        let snap = t.snapshot();
        assert!(snap.row(0)[0].flags.contains(term::Flags::DIM));
        assert!(snap.row(0)[12].flags.contains(term::Flags::BOLD));
        let last = rows.len() - 1;
        assert_eq!(snap.row(last)[0].fg, term::Color::Named(term::NamedColor::Red));
    }

    #[test]
    fn the_git_output_is_a_terminal_to_the_panel_but_has_no_tab() {
        let mut bottom = BottomPanel::new();
        assert!(bottom.shown_terminals().is_empty());
        bottom.git = Some(77);
        // Problems shown: no terminal; the Git output: its view (and so the keyboard goes to it).
        assert!(bottom.shown_terminals().is_empty());
        bottom.view = View::Git;
        assert_eq!(bottom.shown_terminals(), [77]);
        assert!(bottom.tabs.tabs.is_empty());
        bottom.tabs.add(5, false);
        assert_eq!(bottom.shown_terminals(), [77]);
        bottom.view = View::Terminals;
        assert_eq!(bottom.shown_terminals(), [5]);
    }

    struct GitShot {
        view: TerminalView,
        fonts: Option<crate::fonts::GridFonts>,
    }

    /// The Git output in the panel: its tab current, the commands and what they said, and a failure.
    #[test]
    fn the_git_output_in_the_panel() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            for (name, width) in [("wide", 640.0), ("narrow", 300.0)] {
                let t = term::Terminal::output(term::Size { cols: 80, rows: 24, cell_w: 8, cell_h: 16 }, term::Palette::default(), 1000, None);
                t.feed(b"\x1b[?25l");
                for r in some_git_output() {
                    t.feed(r.transcript().as_bytes());
                }
                let state = GitShot { view: TerminalView::new(t), fonts: None };
                let mut tabs = some_tabs();
                tabs.iter_mut().for_each(|t| t.current = false);
                let mut harness = Harness::builder()
                    .with_size(Vec2::new(width, 260.0))
                    .with_pixels_per_point(2.0)
                    .with_accessibility_check(false)
                    .wgpu()
                    .with_context_setup(crate::style::testing::system_font)
                    .build_ui_state(
                        move |ui, state: &mut GitShot| {
                            let fonts = state.fonts.get_or_insert_with(|| crate::fonts::install(ui.ctx(), &crate::fonts::FontSpec::default_with_size(13.0), None, None, None, None));
                            let screen = ui.ctx().content_rect();
                            ui.painter().rect_filled(screen, 0.0, chrome.panel);
                            let strip = Rect::from_min_size(screen.min, Vec2::new(screen.width(), 24.0));
                            let mut m = model(&tabs, false, false);
                            m.git_current = true;
                            paint_strip(ui.painter(), strip, &m, &chrome, &FontId::proportional(12.0), &mut IconTextures::default());
                            let content = Rect::from_min_max(Pos2::new(screen.min.x, strip.max.y), screen.max);
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
                            let look = terminal_view::Look {
                                fonts,
                                linespace: 0.0,
                                fg: chrome.fg,
                                bg: chrome.panel,
                                accent: chrome.accent,
                                ansi: [None; 16],
                                option_as_meta: true,
                                blink: false,
                                copy_on_select: false,
                                middle_click_paste: false,
                            };
                            state.view.show(&mut child, &look, true);
                        },
                        state,
                    );
                harness.run();
                harness.snapshot(format!("bottom_git_{name}_{theme}"));
                results.extend_harness(&mut harness);
            }
        }
        results.unwrap();
    }
}
