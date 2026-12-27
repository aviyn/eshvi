use std::collections::{BTreeMap, HashMap};

use crate::event::{ChunkStyle, OptionValue, PmItem, StyledChunk};
use crate::grid::Grid;
use crate::hl::{DefaultColors, HlAttr, HlId, ModeInfo};

#[cfg(feature = "nvim")]
mod nvim;

/// The global grid in multigrid mode.
pub const DEFAULT_GRID: u64 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub grid: u64,
    pub row: usize,
    pub col: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum WindowKind {
    Normal,
    Float { anchor_grid: u64, mouse_enabled: bool, zindex: i64, compindex: i64 },
    Message { scrolled: bool, sep_char: String, compindex: i64 },
    External,
}

/// Where a grid is shown on the global grid, in cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub grid: u64,
    pub win: i64,
    pub row: i64,
    pub col: i64,
    pub width: usize,
    pub height: usize,
    pub kind: WindowKind,
    pub hidden: bool,
    pub viewport: Option<Viewport>,
    /// Rows/columns of the grid outside the text area (`top` is 1 when the
    /// window has a winbar).
    pub margins: Margins,
    /// Rows the GUI shows a float below where Neovim put it
    /// (`settle_floats`); `grid_origin` counts them.
    pub shift: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Margins {
    pub top: usize,
    pub bottom: usize,
    pub left: usize,
    pub right: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Viewport {
    pub topline: i64,
    pub botline: i64,
    pub curline: i64,
    pub curcol: i64,
    pub line_count: i64,
    pub scroll_delta: i64,
}

/// The completion menu, when shown.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupMenu {
    pub items: Vec<PmItem>,
    /// Selected index, -1 for none.
    pub selected: i64,
    /// Anchor: where the first character of the completed word is.
    pub row: i64,
    pub col: i64,
    /// Anchor grid; -1 means the external cmdline.
    pub grid: i64,
}

/// One level of the external command line.
#[derive(Clone, Debug, PartialEq)]
pub struct Cmdline {
    pub content: Vec<StyledChunk>,
    /// Cursor position, a byte offset into the concatenated content.
    pub pos: usize,
    pub firstc: String,
    pub prompt: String,
    pub indent: usize,
    pub level: u64,
    /// Pending special char shown at the cursor (`<C-v>` etc.), and
    /// whether it shifts the text after it.
    pub special: Option<(String, bool)>,
}

impl Cmdline {
    pub fn text(&self) -> String {
        self.content.iter().map(|c| c.text.as_str()).collect()
    }
}

/// A message from `msg_show` (or `:messages` history).
/// How serious a message or a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// Unique per message; changes when the message is replaced, so a UI
    /// can restart its display timer.
    pub seq: u64,
    pub id: Option<String>,
    pub kind: String,
    pub content: Vec<StyledChunk>,
}

impl Message {
    pub fn text(&self) -> String {
        self.content.iter().map(|c| c.text.as_str()).collect()
    }

    pub fn is_error(&self) -> bool {
        matches!(self.kind.as_str(), "emsg" | "echoerr" | "lua_error" | "rpc_error" | "shell_err")
    }

    pub fn is_warning(&self) -> bool {
        self.kind == "wmsg"
    }

    /// A prompt that waits for an answer (`:confirm`, `inputlist()`, ...).
    pub fn is_prompt(&self) -> bool {
        matches!(self.kind.as_str(), "confirm" | "return_prompt")
    }
}

/// A statusline on the default grid: `row`, columns `[col_start, col_end)`.
/// `win` is the window it belongs to, or `None` for the global statusline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatusSegment {
    pub row: usize,
    pub col_start: usize,
    pub col_end: usize,
    pub win: Option<i64>,
}

/// Visible messages are capped; the oldest go first.
const MAX_MESSAGES: usize = 30;

/// What the drawing code draws. eshvi-n fills it from Neovim's redraw events (`apply`, with the
/// `nvim` feature).
#[derive(Debug, Default)]
pub struct Editor {
    pub grids: BTreeMap<u64, Grid>,
    pub windows: BTreeMap<u64, Window>,
    pub hl: HashMap<HlId, HlAttr>,
    pub hl_groups: HashMap<String, HlId>,
    /// The colorscheme's colors for git status and diagnostics ("added",
    /// "modified", "deleted", "error", "warn", "info"; 0xRRGGBB), reported by
    /// the GUI plugin: `hl_groups` has only Neovim's built-in UI groups.
    pub deco_theme: HashMap<String, u32>,
    /// The colorscheme's background colors for the diff view ("add",
    /// "delete", "change", "text": `DiffAdd`, `DiffDelete`, `DiffChange`,
    /// `DiffText`; 0xRRGGBB), reported by the GUI plugin; a group with no
    /// background is missing.
    pub diff_theme: HashMap<String, u32>,
    /// The colorscheme's `g:terminal_color_0..15` (0xRRGGBB), reported by the
    /// GUI plugin; `None` where unset (terminals use their own default).
    pub term_colors: [Option<u32>; 16],
    /// Highlight group names per id (`ext_hlstate`), for UI decisions
    /// such as recognizing file-tree icons.
    pub hl_names: HashMap<HlId, Vec<String>>,
    pub default_colors: DefaultColors,
    pub cursor: Cursor,
    pub cursor_style_enabled: bool,
    pub modes: Vec<ModeInfo>,
    pub mode_idx: usize,
    pub mode: String,
    pub options: HashMap<String, OptionValue>,
    pub title: String,
    pub busy: bool,
    pub mouse_enabled: bool,
    pub popupmenu: Option<PopupMenu>,
    /// Active command lines, innermost (highest level) last.
    pub cmdline: Vec<Cmdline>,
    pub cmdline_block: Vec<Vec<StyledChunk>>,
    /// Visible `msg_show` messages, oldest first.
    pub messages: Vec<Message>,
    pub showmode: Vec<StyledChunk>,
    pub showcmd: Vec<StyledChunk>,
    pub ruler: Vec<StyledChunk>,
    /// `:messages` output, shown until dismissed.
    pub message_history: Option<Vec<Message>>,
    next_msg_seq: u64,
    /// Margins by grid; `win_viewport_margins` can arrive before `win_pos`.
    #[cfg(feature = "nvim")]
    margins: HashMap<u64, Margins>,
    /// Bumped whenever highlight definitions or default colors change, so
    /// renderers know cached colors are stale.
    pub hl_generation: u64,
    /// `ui_send` data not yet taken by the UI.
    pub tty_out: Vec<u8>,
    /// Full-width `grid_scroll`s not yet taken by the UI (for smooth
    /// scrolling).
    pub scrolled: Vec<Scrolled>,
    /// Tab pages (`ext_tabline`): handle and name; and the current one.
    pub tabs: Vec<(i64, String)>,
    pub current_tab: i64,
}

/// Rows `top..bot` of a grid scrolled by `rows` (up when positive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scrolled {
    pub grid: u64,
    pub top: usize,
    pub bot: usize,
    pub rows: i64,
}

static DEFAULT_HL: HlAttr = HlAttr {
    foreground: None,
    background: None,
    special: None,
    reverse: false,
    italic: false,
    bold: false,
    strikethrough: false,
    underline: crate::hl::Underline::None,
    blend: 0,
};

impl Editor {
    pub fn new() -> Self {
        Self { mouse_enabled: true, ..Default::default() }
    }

    pub fn hl_attr(&self, id: HlId) -> &HlAttr {
        self.hl.get(&id).unwrap_or(&DEFAULT_HL)
    }

    pub fn current_mode(&self) -> Option<&ModeInfo> {
        self.modes.get(self.mode_idx)
    }

    /// Position of a grid on the global grid, in cells.
    pub fn grid_origin(&self, grid: u64) -> (i64, i64) {
        match self.windows.get(&grid) {
            Some(w) => (w.row + w.shift, w.col),
            None => (0, 0),
        }
    }

    /// A float placed against the float it's anchored to, below it, that
    /// Neovim pushed back over it to fit the screen (blink.cmp's
    /// documentation below its menu, sized from the window's top rather
    /// than the screen's, a row too tall under a winbar): shown below it
    /// again, `shift` rows down, and the floats anchored to it (their
    /// scroll bars) with it. Call after each batch: positions are
    /// Neovim's, the shifts worked out again from them.
    pub fn settle_floats(&mut self) {
        fn shift_of(windows: &BTreeMap<u64, Window>, grid: u64, depth: usize) -> i64 {
            let Some(w) = windows.get(&grid) else { return 0 };
            let WindowKind::Float { anchor_grid, .. } = w.kind else { return 0 };
            let Some(a) = windows.get(&anchor_grid).filter(|a| anchor_grid != grid && matches!(a.kind, WindowKind::Float { .. }))
            else {
                return 0;
            };
            if depth > 8 {
                return 0;
            }
            let base = shift_of(windows, anchor_grid, depth + 1);
            let a_bottom = a.row + a.height as i64;
            let columns = w.col < a.col + a.width as i64 && a.col < w.col + w.width as i64;
            let over = w.row > a.row && w.row < a_bottom && w.row + w.height as i64 > a_bottom && columns;
            base + if over { a_bottom - w.row } else { 0 }
        }
        let shifts: Vec<(u64, i64)> = self.windows.keys().map(|&g| (g, shift_of(&self.windows, g, 0))).collect();
        for (grid, shift) in shifts {
            if let Some(w) = self.windows.get_mut(&grid) {
                w.shift = shift;
            }
        }
    }

    /// Cursor position on the global grid, in cells.
    pub fn cursor_screen_pos(&self) -> (i64, i64) {
        let (r, c) = self.grid_origin(self.cursor.grid);
        (r + self.cursor.row as i64, c + self.cursor.col as i64)
    }

    /// Grids to draw, bottom to top: the default grid, normal windows,
    /// then floats and the message grid in Neovim's composition order.
    pub fn draw_order(&self) -> Vec<u64> {
        let mut order = Vec::with_capacity(self.windows.len() + 1);
        if self.grids.contains_key(&DEFAULT_GRID) {
            order.push(DEFAULT_GRID);
        }
        let mut layered: Vec<(i64, u64)> = Vec::new();
        for (id, w) in &self.windows {
            if w.hidden || !self.grids.contains_key(id) {
                continue;
            }
            match &w.kind {
                WindowKind::Normal => order.push(*id),
                WindowKind::Float { compindex, .. } => layered.push((*compindex, *id)),
                WindowKind::Message { compindex, .. } => layered.push((*compindex, *id)),
                WindowKind::External => {}
            }
        }
        layered.sort();
        order.extend(layered.into_iter().map(|(_, id)| id));
        order
    }

    /// The topmost mouse-enabled grid at a global cell position, with the
    /// position translated into that grid's coordinates.
    pub fn grid_at(&self, row: i64, col: i64) -> Option<(u64, usize, usize)> {
        for id in self.draw_order().into_iter().rev() {
            let grid = &self.grids[&id];
            if let Some(WindowKind::Float { mouse_enabled: false, .. }) = self.windows.get(&id).map(|w| &w.kind) {
                continue;
            }
            let (r0, c0) = self.grid_origin(id);
            let (r, c) = (row - r0, col - c0);
            if r >= 0 && c >= 0 && (r as usize) < grid.height() && (c as usize) < grid.width() {
                return Some((id, r as usize, c as usize));
            }
        }
        None
    }

    /// Statuslines on the default grid. With `global` ('laststatus' 3) there
    /// is one full-width statusline below the lowest windows; otherwise
    /// each normal window has one directly below it.
    pub fn status_segments(&self, global: bool) -> Vec<StatusSegment> {
        let Some(grid1) = self.grids.get(&DEFAULT_GRID) else { return vec![] };
        let normals: Vec<&Window> =
            self.windows.values().filter(|w| w.kind == WindowKind::Normal && !w.hidden).collect();
        let covered = |row: i64, col: i64| {
            normals.iter().any(|w| row >= w.row && row < w.row + w.height as i64 && col >= w.col && col < w.col + w.width as i64)
        };
        let fits = |row: i64| row >= 0 && (row as usize) < grid1.height();
        if global {
            let Some(row) = normals.iter().map(|w| w.row + w.height as i64).max() else { return vec![] };
            if !fits(row) || covered(row, 0) {
                return vec![];
            }
            return vec![StatusSegment { row: row as usize, col_start: 0, col_end: grid1.width(), win: None }];
        }
        let mut out: Vec<StatusSegment> = normals
            .iter()
            .filter_map(|w| {
                let row = w.row + w.height as i64;
                (fits(row) && !covered(row, w.col)).then(|| StatusSegment {
                    row: row as usize,
                    col_start: w.col.max(0) as usize,
                    col_end: ((w.col + w.width as i64) as usize).min(grid1.width()),
                    win: Some(w.win),
                })
            })
            .collect();
        out.sort_by_key(|s| (s.row, s.col_start));
        out
    }

    /// Show a message from the UI itself (e.g. a failed file operation),
    /// like a `msg_show` of `kind`.
    pub fn push_message(&mut self, kind: &str, text: &str) {
        self.next_msg_seq += 1;
        let content = vec![StyledChunk { style: ChunkStyle::Id(0), text: text.to_owned() }];
        self.messages.push(Message { seq: self.next_msg_seq, id: None, kind: kind.to_owned(), content });
        // (Capped like Neovim's: they expire as toasts only while frames are drawn.)
        if self.messages.len() > MAX_MESSAGES {
            self.messages.remove(0);
        }
    }

    /// Resolve a chunk's highlight.
    pub fn chunk_attr<'a>(&'a self, style: &'a ChunkStyle) -> &'a HlAttr {
        match style {
            ChunkStyle::Id(id) => self.hl_attr(*id),
            ChunkStyle::Attr(a) => a,
        }
    }

    /// Text of a grid, for tests and debugging.
    pub fn grid_text(&self, grid: u64) -> Vec<String> {
        self.grids
            .get(&grid)
            .map(|g| (0..g.height()).map(|r| g.row_text(r)).collect())
            .unwrap_or_default()
    }
}
