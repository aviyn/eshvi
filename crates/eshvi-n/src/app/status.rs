//! The native status bar: drawn from the app's own data (the mode and file
//! `status.lua` reports, the repository, the problem counts, the cursor's
//! place) instead of from what Neovim drew on the statusline row. Used with
//! the own config and `[statusline] gui = true`; otherwise `paint_bar` restyles
//! the statusline as before.
//!
//! Left: mode pill, branch, file, problem counts. Right: file type, progress
//! (Top, Bot, n%), line:col. `fit` decides what room each gets.

use egui::{Painter, Pos2, Rect};
use nvim_bridge::gui::Status;

use super::*;
use crate::config::StatusColors;
use crate::git::Repo;
use crate::icons::IconTheme;
use ui::status_bar::{file_label, mode_color, paint, progress_text, Bar, Palette};

/// Whether the bar is drawn by the app: with the own config (whose
/// `gui_status` the bar needs) and the GUI statusline on.
pub(super) fn use_native(own_config: bool, gui: bool) -> bool {
    own_config && gui
}

/// The mode's name on the pill, from `nvim_get_mode().mode`.
pub(super) fn mode_label(mode: &str) -> &'static str {
    let mut chars = mode.chars();
    match chars.next() {
        Some('n') if mode.starts_with("no") => "O-PENDING",
        Some('v') => "VISUAL",
        Some('V') => "V-LINE",
        Some('\x16') => "V-BLOCK",
        Some('s') => "SELECT",
        Some('S') => "S-LINE",
        Some('\x13') => "S-BLOCK",
        Some('i') => "INSERT",
        Some('R') if mode.starts_with("Rv") => "V-REPLACE",
        Some('R') => "REPLACE",
        Some('c') => "COMMAND",
        Some('t') => "TERMINAL",
        _ => "NORMAL",
    }
}

/// The name `mode_color` knows the mode by (the UI's `mode_change` names).
pub(super) fn mode_kind(mode: &str) -> &'static str {
    match mode_label(mode) {
        "INSERT" => "insert",
        "VISUAL" | "V-LINE" | "V-BLOCK" => "visual",
        "SELECT" | "S-LINE" | "S-BLOCK" => "select",
        "REPLACE" | "V-REPLACE" => "replace",
        "COMMAND" => "cmdline",
        "TERMINAL" => "terminal",
        _ => "normal",
    }
}

/// Where the cursor is in the file, as lualine's progress shows it: Top on
/// the first line (so in a one-line file), Bot on the last, else the percent.
/// `line:col`, the column in characters as Neovim reports it (`viewport_col`, in
/// bytes, is only for a terminal, where the cursor moves without telling).
pub(super) fn position_text(line: i64, viewport_col: i64, status: &nvim_bridge::gui::Status) -> String {
    let col = if status.col > 0 && status.buftype != "terminal" { status.col } else { viewport_col };
    format!("{line}:{col}")
}

/// The branch for a file whose repository is at `top` with HEAD `label` on
/// disk: Source Control's own reading if it is that repository.
pub(super) fn branch_of(scm: Option<&Repo>, top: Option<&std::path::Path>, label: Option<&str>) -> Option<String> {
    match (scm, top) {
        (Some(repo), Some(top)) if repo.top == top => branch_label(repo),
        (_, Some(_)) => label.map(str::to_owned),
        _ => None,
    }
}

/// What the bar calls a repository's HEAD: the branch, else the short hash
/// when detached; `None` with neither.
pub(super) fn branch_label(repo: &Repo) -> Option<String> {
    repo.branch.clone().or_else(|| repo.head.as_ref().map(|h| h.chars().take(7).collect()))
}

/// The bar's colors: the statusline's, else the panels'.
fn palette(colors: Option<StatusColors>, chrome: Chrome) -> Palette {
    match colors {
        Some(c) => Palette { bg: c.active.0, fg: c.active.1, border: c.border, chrome },
        None => Palette::of(chrome),
    }
}

impl VimApp {
    /// Whether the status bar is drawn from the app's own data.
    pub(super) fn native_status(&self) -> bool {
        use_native(self.own_config, self.statusline_gui)
    }

    /// What `status.lua` last reported, applied.
    pub(super) fn set_status(&mut self, status: Status) {
        self.status = status;
    }

    /// The view of the window the cursor is in, or the last such window's
    /// while it is in a float or the command line.
    fn status_viewport(&mut self) -> Option<grid::Viewport> {
        let current = self.editor.windows.get(&self.editor.cursor.grid).filter(|w| w.kind == WindowKind::Normal);
        if let Some(view) = current.and_then(|w| w.viewport) {
            self.status_view = Some(view);
        }
        self.status_view
    }

    /// The file's name as the bar shows it: a panel terminal has its tab's title (`focus_label`);
    /// a `:terminal` buffer and the quickfix list have their kind.
    fn status_file(&self) -> String {
        if let Some(label) = self.focus_label() {
            return label;
        }
        let s = &self.status;
        let name = match s.buftype.as_str() {
            "terminal" => "Terminal".into(),
            "quickfix" => "Quickfix List".into(),
            _ => s.name.clone(),
        };
        if matches!(s.buftype.as_str(), "terminal" | "quickfix") {
            return name;
        }
        file_label(&name, s.modified, s.readonly)
    }

    /// The branch of the shown file's own repository (Source Control's, when
    /// that is the one; with no file, Source Control's).
    fn status_branch(&self) -> Option<String> {
        let scm = self.scm.repo();
        let head = self.file_head.as_ref().filter(|h| h.file == std::path::Path::new(&self.status.path));
        let Some(head) = head.filter(|h| h.file.is_absolute()) else { return scm.and_then(branch_label) };
        branch_of(scm, head.top.as_deref(), head.label.as_deref())
    }

    pub(super) fn paint_native_bar(&mut self, painter: &Painter, bar_rect: Rect) {
        let chrome = Chrome::from_editor(&self.editor);
        let pal = palette(self.status_bar_colors(), chrome);
        let mut font = self.grid_fonts.sidebar_font_id(false);
        font.size = self.status_font_size;
        let view = self.status_viewport();
        let totals = self.decos.totals();
        let colors = self.problem_colors();
        let filetype = {
            let s = &self.status;
            let shown = !s.filetype.is_empty() && !matches!(s.buftype.as_str(), "terminal" | "quickfix") && !self.focus.in_panel() && !self.focus.in_agent();
            shown.then(|| {
                let file = std::path::Path::new(&s.path).file_name().map(|n| n.to_string_lossy().into_owned());
                let icon = IconTheme::get().file_icon(&file.unwrap_or_else(|| format!("x.{}", s.filetype))).to_owned();
                (s.filetype.clone(), icon)
            })
        };
        // A panel terminal with the keyboard is a terminal mode, whatever Neovim is in.
        let terminal = self.terminal_focused();
        let bar = Bar {
            mode: if terminal { "TERMINAL" } else { mode_label(&self.status.mode) },
            mode_color: self.highlight_mode.then(|| mode_color(if terminal { "terminal" } else { mode_kind(&self.status.mode) })),
            branch: self.status_branch(),
            file: self.status_file(),
            problems: Some((totals.errors, totals.warnings)),
            problem_colors: [colors[0], colors[1]],
            filetype,
            progress: view.map_or_else(String::new, |v| progress_text(v.curline + 1, v.line_count)),
            position: view.map_or_else(String::new, |v| position_text(v.curline + 1, v.curcol + 1, &self.status)),
            held: {
                // Held per file and font size; another one starts over.
                let key = (self.status.path.clone(), font.size.to_bits());
                if self.status_held.0 != key {
                    self.status_held = (key, [0.0; 2]);
                }
                self.status_held.1
            },
        };
        let hits = paint(painter, bar_rect, &bar, &pal, &font, &mut self.icons);
        self.status_held.1 = hits.held;
        self.native_bar_rect = Some(bar_rect);
        self.branch_rect = hits.branch;
        self.problems_rect = hits.counts;
        if hits.right_start - hits.left_end > 100.0 {
            let at = Pos2::new(hits.left_end + 18.0, bar_rect.center().y);
            self.paint_progress(painter, at, hits.right_start - 18.0, pal.fg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_branch_is_the_files_own_repositorys() {
        let repo = Repo { top: "/work/a".into(), branch: Some("main".into()), ..Default::default() };
        let top = std::path::Path::new("/work/b");
        // Another repository than Source Control's: read from disk.
        assert_eq!(branch_of(Some(&repo), Some(top), Some("dev")).as_deref(), Some("dev"));
        assert_eq!(branch_of(None, Some(top), Some("dev")).as_deref(), Some("dev"));
        // Source Control's own: its status.
        assert_eq!(branch_of(Some(&repo), Some(std::path::Path::new("/work/a")), Some("stale")).as_deref(), Some("main"));
        // No repository for the file: no branch.
        assert_eq!(branch_of(Some(&repo), None, None), None);
    }

    #[test]
    fn every_mode_has_its_name() {
        for (mode, label) in [
            ("n", "NORMAL"),
            ("nt", "NORMAL"),
            ("niI", "NORMAL"),
            ("no", "O-PENDING"),
            ("nov", "O-PENDING"),
            ("noV", "O-PENDING"),
            ("no\x16", "O-PENDING"),
            ("v", "VISUAL"),
            ("V", "V-LINE"),
            ("\x16", "V-BLOCK"),
            ("s", "SELECT"),
            ("S", "S-LINE"),
            ("\x13", "S-BLOCK"),
            ("i", "INSERT"),
            ("ic", "INSERT"),
            ("ix", "INSERT"),
            ("R", "REPLACE"),
            ("Rc", "REPLACE"),
            ("Rx", "REPLACE"),
            ("Rv", "V-REPLACE"),
            ("Rvc", "V-REPLACE"),
            ("c", "COMMAND"),
            ("cv", "COMMAND"),
            ("t", "TERMINAL"),
            ("", "NORMAL"),
        ] {
            assert_eq!(mode_label(mode), label, "mode {mode:?}");
        }
    }

    #[test]
    fn pill_colors_follow_the_mode() {
        for (mode, kind) in [("n", "normal"), ("no", "normal"), ("i", "insert"), ("V", "visual"), ("\x13", "select"), ("Rv", "replace"), ("c", "cmdline"), ("t", "terminal")] {
            assert_eq!(mode_kind(mode), kind);
        }
        assert_ne!(mode_color(mode_kind("i")), mode_color(mode_kind("n")));
    }

    #[test]
    fn the_column_is_in_characters_except_in_a_terminal() {
        let status = |col, buftype: &str| nvim_bridge::gui::Status { col, buftype: buftype.into(), ..Default::default() };
        // "ééé x": x is the fifth character, at byte 8.
        assert_eq!(position_text(3, 8, &status(5, "")), "3:5");
        assert_eq!(position_text(3, 8, &status(0, "")), "3:8", "not known yet");
        assert_eq!(position_text(1, 9, &status(1, "terminal")), "1:9");
    }

    #[test]
    fn the_bar_is_the_apps_own_only_with_the_own_config_and_gui() {
        assert!(use_native(true, true));
        assert!(!use_native(true, false));
        assert!(!use_native(false, true));
        assert!(!use_native(false, false));
    }

    #[test]
    fn a_detached_head_shows_its_short_hash() {
        let repo = |branch: Option<&str>, head: Option<&str>| Repo {
            branch: branch.map(str::to_owned),
            head: head.map(str::to_owned),
            ..crate::git::parse_status(std::path::Path::new("/r"), b"")
        };
        assert_eq!(branch_label(&repo(Some("main"), Some("abcdef0123"))).as_deref(), Some("main"));
        assert_eq!(branch_label(&repo(None, Some("abcdef0123"))).as_deref(), Some("abcdef0"));
        assert_eq!(branch_label(&repo(None, None)), None);
    }

}
