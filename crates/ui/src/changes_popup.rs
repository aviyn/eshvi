//! The Changes popup, from the agent panel's Changes tab: the files the
//! agents changed since they started (or since "Accept all"), in the UI
//! font, with +/− lines; a click opens a file's diff, "Accept all" counts
//! from here (the changes stay on disk). With several agents, or a worktree,
//! the files are in sections, one for each agent in each place.

use egui::{Align2, Color32, FontId, Id, Order, Pos2, Rect, Sense, Stroke, Vec2};
use grid::Editor;

use std::path::{Path, PathBuf};

use crate::changes::{ChangedFile, Changes, Section};
use crate::decorations::DecoColors;
use crate::popup::{mix, PopupTheme};
use crate::style::{self, Chrome};

pub enum Action {
    /// Show this file's diff against the snapshot (its place, and its path in it).
    Diff(PathBuf, String),
    /// Keep this file's changes.
    Accept(PathBuf, String),
    /// Undo this file's latest turn: the first click asks, the second does.
    Reject(PathBuf, String),
    /// Keep all the files of one section (its place, their paths).
    AcceptSection(PathBuf, Vec<String>),
    /// Show exactly these files of a section in the diff view (its place, their paths).
    ReviewSection(PathBuf, Vec<String>),
    AcceptAll,
    /// All the changed files in the diff view, stacked (only offered when they are in one place).
    ReviewAll,
}

/// What the popup is drawn with.
struct Look {
    theme: PopupTheme,
    chrome: Chrome,
    deco: DecoColors,
    font: FontId,
    small: FontId,
    width: f32,
    row_h: f32,
}

/// Whether the sections get headings: not one section of an ordinary repository, which looks as
/// the list always did.
fn headed(sections: &[Section]) -> bool {
    sections.len() > 1 || sections.first().is_some_and(|s| s.worktree)
}

/// Whether all the sections are in one place (the diff view has a single top).
fn one_place(sections: &[Section]) -> bool {
    sections.windows(2).all(|w| w[0].top == w[1].top)
}

/// Whether "Review All" is offered: there are files, in one place.
fn review_all(sections: &[Section]) -> bool {
    !sections.is_empty() && one_place(sections)
}

/// The name of a place's folder.
fn folder(top: &Path) -> Option<String> {
    top.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// What a heading says after the title: a worktree's branch (or its folder when detached), an
/// ordinary repository's folder when the sections are in more than one place.
fn detail(section: &Section, several_places: bool) -> Option<String> {
    if section.worktree {
        section.branch.clone().or_else(|| folder(&section.top))
    } else if several_places {
        folder(&section.top)
    } else {
        None
    }
}

/// The header's "since": the time the first place was followed; "since it branched off" when
/// the sections are all one worktree's, from its branch point; nothing when places of both
/// kinds are mixed (the branch name in a heading says enough). `fallback`: the time when there
/// are no sections.
fn since_text(sections: &[Section], fallback: &str) -> Option<String> {
    let from_branch = sections.iter().filter(|s| s.from_branch_point).count();
    if from_branch == 0 {
        Some(format!("since {}", sections.first().map_or(fallback, |s| s.since.as_str())))
    } else if from_branch == sections.len() && one_place(sections) {
        Some("since it branched off".into())
    } else {
        None
    }
}

/// Every file of the sections once: (place, file). A file two agents changed counts once.
fn unique_files(sections: &[Section]) -> Vec<(&Path, &ChangedFile)> {
    let mut files: Vec<(&Path, &ChangedFile)> = Vec::new();
    for s in sections {
        for f in &s.files {
            if !files.iter().any(|(top, g)| *top == s.top.as_path() && g.path == f.path) {
                files.push((&s.top, f));
            }
        }
    }
    files
}

/// How a heading's left part divides its `room`: the title keeps what it needs (cut when it
/// doesn't fit), the detail gets what is left, and none when that is too little to read.
fn heading_widths(room: f32, title: f32, detail: Option<f32>) -> (f32, Option<f32>) {
    const GAP: f32 = 8.0;
    const LEAST: f32 = 24.0;
    let title_w = title.min(room.max(0.0));
    let left = room - title_w - GAP;
    (title_w, detail.filter(|_| left >= LEAST).map(|d| d.min(left)))
}

/// Show the popup below `anchor` (the agent panel's tab strip). `current`: the agent shown, whose
/// files come first. Returns its rect and what was clicked.
pub fn show(ctx: &egui::Context, editor: &Editor, changes: &Changes, current: Option<u64>, anchor: Rect, font_size: f32) -> (Rect, Option<Action>) {
    let git = changes.following();
    let sections = changes.sections(current);
    let count = unique_files(&sections).len();
    let (added, removed) = changes.totals();
    let theme = PopupTheme::from_editor(editor);
    let chrome = Chrome { fg: theme.fg, ..Chrome::from_editor(editor) };
    let screen = ctx.content_rect();
    let width = (anchor.width() - 16.0).clamp(280.0_f32.min(screen.width() - 16.0), 560.0);
    let font = FontId::proportional(font_size);
    let small = style::scaled(&font, style::SMALL);
    let look = Look { theme, chrome, deco: DecoColors::from_editor(editor), font, small, width, row_h: (font_size * 1.9).round() };
    #[cfg(test)]
    ctx.data_mut(|d| d.insert_temp(Id::unique("eshvi-changes-notes"), Vec::<(String, Rect)>::new()));
    let mut action = None;
    let resp = egui::Area::new(Id::unique("eshvi-changes"))
        .order(Order::Foreground)
        .fixed_pos(Pos2::new((anchor.max.x - 8.0 - width).max(screen.min.x + 8.0), anchor.max.y + 4.0))
        .show(ctx, |ui| {
            look.theme.frame().inner_margin(style::DIALOG_PAD).show(ui, |ui| {
                ui.set_width(width);
                let title = if !git {
                    "Not a git repository".to_owned()
                } else if count == 0 {
                    "No changes".to_owned()
                } else {
                    format!("{count} file{} changed", if count == 1 { "" } else { "s" })
                };
                let since = if git { since_text(&sections, changes.since().unwrap_or("")) } else { Some("changes are tracked with git".into()) };
                header(ui, &look, &title, since.as_deref(), (count > 0).then_some((added, removed)));
                ui.add_space(6.0);
                if count == 0 {
                    return;
                }
                let line = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover()).0;
                ui.painter().hline(line.x_range(), line.center().y, Stroke::new(style::HAIRLINE, look.theme.border));
                ui.add_space(4.0);
                // The whole list scrolls, headings and all.
                egui::ScrollArea::vertical().max_height(screen.height() * 0.55).show(ui, |ui| {
                    let headings = headed(&sections);
                    let places = !one_place(&sections);
                    for (index, section) in sections.iter().enumerate() {
                        if headings {
                            if index > 0 {
                                ui.add_space(4.0);
                            }
                            action = heading(ui, &look, index, section, places).or(action.take());
                        }
                        for f in &section.files {
                            let confirming = changes.confirm_reject.as_ref().is_some_and(|(t, p)| *t == section.top && *p == f.path);
                            action = file_row(ui, &look, index, &section.top, f, confirming).or(action.take());
                        }
                    }
                });
                ui.add_space(8.0);
                action = footer(ui, &look, review_all(&sections)).or(action.take());
            });
        })
        .response;
    (resp.rect, action)
}

/// Record where something was drawn, for the tests to find it.
#[cfg(test)]
fn note(ctx: &egui::Context, what: String, rect: Rect) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<(String, Rect)>>(Id::unique("eshvi-changes-notes")).push((what, rect)));
}

/// How much changed since when, and the totals.
fn header(ui: &mut egui::Ui, look: &Look, title: &str, since: Option<&str>, totals: Option<(usize, usize)>) {
    let theme = &look.theme;
    let painter = ui.painter().clone();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(look.width, look.font.size * 1.5), Sense::hover());
    let title = painter.layout_no_wrap(title.to_owned(), FontId::proportional(look.font.size + 1.0), theme.fg);
    let y = rect.center().y - title.size().y / 2.0;
    let title_w = title.size().x;
    painter.galley(Pos2::new(rect.min.x, y), title, theme.fg);
    if let Some(since) = since {
        let since = painter.layout_no_wrap(since.to_owned(), look.small.clone(), theme.dim_fg);
        painter.galley(Pos2::new(rect.min.x + title_w + 8.0, rect.center().y - since.size().y / 2.0), since, theme.dim_fg);
    }
    if let Some((added, removed)) = totals {
        counts(&painter, rect.right_center() - Vec2::new(8.0, 0.0), added, removed, &look.font, &look.deco, false);
    }
}

/// A small text button in a row: placed left of `right`, which moves to its left. Returns
/// whether it was clicked and whether the pointer is over it.
fn row_button(ui: &egui::Ui, look: &Look, row: Rect, right: &mut f32, (label, color): (&str, Color32), fill: &dyn Fn(bool) -> Color32, id: Id) -> (bool, bool) {
    let painter = ui.painter();
    let g = painter.layout_no_wrap(label.to_owned(), look.small.clone(), color);
    let r = Rect::from_min_max(Pos2::new(*right - g.size().x - 16.0, row.min.y + 4.0), Pos2::new(*right, row.max.y - 4.0));
    let b = ui.interact(r, id, Sense::click());
    painter.rect_filled(r, style::RADIUS, fill(b.hovered()));
    painter.galley(r.center() - g.size() / 2.0, g, color);
    *right = r.min.x - 6.0;
    #[cfg(test)]
    note(ui.ctx(), format!("button {label} {:.0}", row.min.y), r);
    (b.clicked(), b.hovered())
}

/// Text on one line, cut with an ellipsis when it is wider than `room`.
fn fit(painter: &egui::Painter, text: &str, font: &FontId, color: Color32, natural: f32, room: f32) -> std::sync::Arc<egui::Galley> {
    if natural <= room {
        painter.layout_no_wrap(text.to_owned(), font.clone(), color)
    } else {
        crate::explorer_view::truncated(painter, text, font, color, room)
    }
}

/// A section's heading: the agent's title and where it is, then its counts, or "Accept" and
/// "Review" while the pointer is over it. `places`: the sections are in more than one place.
fn heading(ui: &mut egui::Ui, look: &Look, index: usize, section: &Section, places: bool) -> Option<Action> {
    let theme = &look.theme;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(look.width, look.row_h), Sense::hover());
    let hovered = ui.rect_contains_pointer(rect);
    let painter = ui.painter().clone();
    let mut action = None;
    let right_edge = if hovered {
        let paths = || section.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        let mut right = rect.max.x - 6.0;
        let fill = |h| style::text_button_fill(&look.chrome, theme.bg, h);
        let (review, _) = row_button(ui, look, rect, &mut right, ("Review", theme.fg), &fill, Id::unique(("eshvi-changes-review-section", index)));
        let (accept, _) = row_button(ui, look, rect, &mut right, ("Accept", theme.fg), &fill, Id::unique(("eshvi-changes-accept-section", index)));
        if review {
            action = Some(Action::ReviewSection(section.top.clone(), paths()));
        } else if accept {
            action = Some(Action::AcceptSection(section.top.clone(), paths()));
        }
        right + 6.0
    } else {
        let (added, removed) = section.files.iter().fold((0, 0), |(a, r), f| (a + f.added, r + f.removed));
        let right_w = counts(&painter, rect.right_center() - Vec2::new(8.0, 0.0), added, removed, &look.font, &look.deco, false);
        rect.max.x - 8.0 - right_w
    };
    let x = rect.min.x + 6.0;
    let room = right_edge - 12.0 - x;
    let title = section.title.as_deref().unwrap_or("Other changes");
    let natural_title = painter.layout_no_wrap(title.to_owned(), look.font.clone(), theme.fg).size().x;
    let detail = detail(section, places);
    let natural_detail = detail.as_ref().map(|d| painter.layout_no_wrap(d.clone(), look.small.clone(), theme.dim_fg).size().x);
    let (title_w, detail_w) = heading_widths(room, natural_title, natural_detail);
    let g = fit(&painter, title, &look.font, theme.fg, natural_title, title_w);
    let title_rect = Rect::from_min_size(Pos2::new(x, rect.center().y - g.size().y / 2.0), g.size());
    painter.galley(title_rect.min, g, theme.fg);
    #[cfg(test)]
    note(ui.ctx(), format!("title {index}"), title_rect);
    if let (Some(d), Some(w)) = (detail, detail_w) {
        let g = fit(&painter, &d, &look.small, theme.dim_fg, natural_detail.unwrap_or(0.0), w);
        let r = Rect::from_min_size(Pos2::new(x + title_w + 8.0, rect.center().y - g.size().y / 2.0), g.size());
        painter.galley(r.min, g, theme.dim_fg);
        #[cfg(test)]
        note(ui.ctx(), format!("detail {index}"), r);
    }
    #[cfg(test)]
    {
        note(ui.ctx(), format!("heading {index}"), rect);
        note(ui.ctx(), format!("right {index}"), Rect::from_min_max(Pos2::new(right_edge, rect.min.y), rect.max));
    }
    action
}

/// A file row's text and dimmed text: on the selection's color while hovered.
fn row_text(theme: &PopupTheme, hovered: bool) -> (Color32, Color32) {
    if hovered { (theme.sel_fg, theme.sel_fg.gamma_multiply(0.7)) } else { (theme.fg, theme.dim_fg) }
}

/// A file's row: its badge, name and folder; counts, or "Accept" and "Reject" while hovered (or
/// asked to confirm). `index`: its section, for the ids (a file can be in two).
fn file_row(ui: &mut egui::Ui, look: &Look, index: usize, top: &Path, f: &ChangedFile, confirming: bool) -> Option<Action> {
    let theme = &look.theme;
    let (small, font) = (&look.small, &look.font);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(look.width, look.row_h), Sense::click());
    #[cfg(test)]
    note(ui.ctx(), format!("row {index} {}", f.path), rect);
    let hovered = resp.hovered() || ui.rect_contains_pointer(rect);
    let (fg, dim) = row_text(theme, hovered);
    let painter = ui.painter().clone();
    let painter = &painter;
    if hovered {
        painter.rect_filled(rect, style::RADIUS, theme.sel_bg);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // Status badge.
    let color = match f.status {
        'A' => look.deco.added,
        'D' => look.deco.deleted,
        _ => look.deco.modified,
    };
    let badge = Rect::from_center_size(Pos2::new(rect.min.x + 6.0 + 9.0, rect.center().y), Vec2::splat(18.0));
    painter.rect_filled(badge, style::RADIUS, mix(theme.bg, color, style::WASH));
    painter.text(badge.center(), Align2::CENTER_CENTER, f.status.to_string(), small.clone(), color);
    // File name, then its folder, dimmed.
    let (dir, name) = match f.path.rsplit_once('/') {
        Some((dir, name)) => (dir, name),
        None => ("", f.path.as_str()),
    };
    let name_color = if f.status == 'D' { dim } else { fg };
    let x = badge.max.x + 10.0;
    let name_g = painter.layout_no_wrap(name.to_owned(), font.clone(), name_color);
    let name_w = name_g.size().x;
    painter.galley(Pos2::new(x, rect.center().y - name_g.size().y / 2.0), name_g, name_color);
    let mut action = None;
    let mut on_button = false;
    let counts_w = if hovered || confirming {
        let mut right = rect.max.x - 6.0;
        let id = |what: &str| Id::unique((what, index, f.path.as_str()));
        let (reject, over_reject) = if confirming {
            row_button(ui, look, rect, &mut right, ("Undo latest changes?", Color32::WHITE), &|h| style::primary_fill(look.deco.deleted, h), id("eshvi-changes-reject"))
        } else {
            row_button(ui, look, rect, &mut right, ("Reject", theme.fg), &|h| style::text_button_fill(&look.chrome, theme.bg, h), id("eshvi-changes-reject"))
        };
        let (accept, over_accept) =
            row_button(ui, look, rect, &mut right, ("Accept", theme.fg), &|h| style::text_button_fill(&look.chrome, theme.bg, h), id("eshvi-changes-accept"));
        on_button = over_reject || over_accept;
        if reject {
            action = Some(Action::Reject(top.to_path_buf(), f.path.clone()));
        } else if accept {
            action = Some(Action::Accept(top.to_path_buf(), f.path.clone()));
        }
        rect.max.x - (right + 6.0)
    } else {
        counts(painter, rect.right_center() - Vec2::new(8.0, 0.0), f.added, f.removed, font, &look.deco, f.binary)
    };
    if !dir.is_empty() {
        let room = (rect.max.x - 8.0 - counts_w - 12.0) - (x + name_w + 8.0);
        let mut job = egui::text::LayoutJob::single_section(dir.to_owned(), egui::TextFormat::simple(small.clone(), dim));
        job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.0));
        let g = painter.layout_job(job);
        painter.galley(Pos2::new(x + name_w + 8.0, rect.center().y - g.size().y / 2.0), g, dim);
    }
    if resp.clicked() && !on_button && action.is_none() {
        action = Some(Action::Diff(top.to_path_buf(), f.path.clone()));
    }
    action
}

/// A hint, "Review All" (when the files are in one place) and "Accept all".
fn footer(ui: &mut egui::Ui, look: &Look, review: bool) -> Option<Action> {
    let theme = &look.theme;
    let mut action = None;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(look.width, look.font.size * 2.2), Sense::hover());
    let label = ui.painter().layout_no_wrap("Accept all".into(), look.font.clone(), Color32::WHITE);
    let button = Rect::from_min_max(Pos2::new(rect.max.x - label.size().x - 28.0, rect.min.y), rect.max);
    let resp = ui.interact(button, Id::unique("eshvi-changes-accept-all"), Sense::click());
    ui.painter().rect_filled(button, style::RADIUS, style::primary_fill(theme.accent, resp.hovered()));
    ui.painter().galley(button.center() - label.size() / 2.0, label, Color32::WHITE);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        action = Some(Action::AcceptAll);
    }
    if review {
        // Every file, stacked, in the diff view.
        let label = ui.painter().layout_no_wrap("Review All".into(), look.font.clone(), theme.fg);
        let button = Rect::from_min_max(Pos2::new(button.min.x - label.size().x - 28.0 - 6.0, rect.min.y), Pos2::new(button.min.x - 6.0, rect.max.y));
        let resp = ui.interact(button, Id::unique("eshvi-changes-review-all"), Sense::click());
        ui.painter().rect_filled(button, style::RADIUS, style::text_button_fill(&look.chrome, theme.bg, resp.hovered()));
        ui.painter().galley(button.center() - label.size() / 2.0, label, theme.fg);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            action = Some(Action::ReviewAll);
        }
    }
    let hint = ui.painter().layout_no_wrap("Click a file to see its diff".into(), look.small.clone(), theme.dim_fg);
    ui.painter().galley(Pos2::new(rect.min.x, rect.center().y - hint.size().y / 2.0), hint, theme.dim_fg);
    action
}

/// "+12 −3" ending at `right` (or "binary"); returns its width.
fn counts(painter: &egui::Painter, right: Pos2, added: usize, removed: usize, font: &FontId, deco: &DecoColors, binary: bool) -> f32 {
    if binary {
        let g = painter.layout_no_wrap("binary".into(), font.clone(), deco.modified);
        let w = g.size().x;
        painter.galley(Pos2::new(right.x - w, right.y - g.size().y / 2.0), g, deco.modified);
        return w;
    }
    let minus = painter.layout_no_wrap(format!("−{removed}"), font.clone(), deco.deleted);
    let plus = painter.layout_no_wrap(format!("+{added}"), font.clone(), deco.added);
    let (mw, pw) = (minus.size().x, plus.size().x);
    painter.galley(Pos2::new(right.x - mw, right.y - minus.size().y / 2.0), minus, deco.deleted);
    painter.galley(Pos2::new(right.x - mw - 8.0 - pw, right.y - plus.size().y / 2.0), plus, deco.added);
    mw + 8.0 + pw
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;

    fn file(path: &str) -> ChangedFile {
        ChangedFile { path: path.into(), status: 'M', added: 3, removed: 1, binary: false }
    }

    fn section(agent: Option<u64>, title: Option<&str>, top: &str, files: &[&str]) -> Section {
        Section {
            agent,
            title: title.map(Into::into),
            top: PathBuf::from(top),
            since: "14:05".into(),
            worktree: false,
            branch: None,
            from_branch_point: false,
            files: files.iter().map(|p| file(p)).collect(),
        }
    }

    fn worktree(mut s: Section, branch: Option<&str>) -> Section {
        s.worktree = true;
        s.branch = branch.map(Into::into);
        s.from_branch_point = true;
        s
    }

    #[test]
    fn one_ordinary_section_has_no_heading_and_a_worktree_has() {
        let one = [section(Some(1), Some("Fix"), "/r", &["a"])];
        assert!(!headed(&one));
        assert!(headed(&[worktree(one[0].clone(), Some("x"))]));
        assert!(headed(&[one[0].clone(), section(None, None, "/r", &["b"])]));
        assert!(!headed(&[]));
    }

    #[test]
    fn the_detail_is_the_branch_the_folder_or_nothing() {
        let plain = section(Some(1), Some("Fix"), "/work/app", &["a"]);
        assert_eq!(detail(&plain, false), None);
        assert_eq!(detail(&plain, true).as_deref(), Some("app"));
        let wt = worktree(section(Some(1), Some("Fix"), "/work/app/.claude/worktrees/t", &["a"]), Some("feat/t"));
        assert_eq!(detail(&wt, false).as_deref(), Some("feat/t"));
        let detached = worktree(wt.clone(), None);
        assert_eq!(detail(&detached, false).as_deref(), Some("t"));
    }

    #[test]
    fn the_since_text_follows_what_starts_where() {
        let plain = section(Some(1), Some("Fix"), "/r", &["a"]);
        let other = section(None, None, "/r", &["b"]);
        let wt = worktree(section(Some(2), Some("Wt"), "/r/wt", &["c"]), Some("b"));
        let wt_other = worktree(section(None, None, "/r/wt", &["d"]), Some("b"));
        assert_eq!(since_text(&[plain.clone(), other.clone()], "9:00").as_deref(), Some("since 14:05"));
        assert_eq!(since_text(&[], "9:00").as_deref(), Some("since 9:00"));
        assert_eq!(since_text(std::slice::from_ref(&wt), "").as_deref(), Some("since it branched off"));
        assert_eq!(since_text(&[wt.clone(), wt_other], "").as_deref(), Some("since it branched off"));
        assert_eq!(since_text(&[plain, wt], ""), None);
    }

    #[test]
    fn review_all_needs_one_place() {
        let a = section(Some(1), Some("A"), "/r", &["a"]);
        let b = section(None, None, "/r", &["b"]);
        let c = section(Some(2), Some("C"), "/r/wt", &["c"]);
        assert!(review_all(&[a.clone(), b.clone()]));
        assert!(!review_all(&[a, b, c]));
        assert!(!review_all(&[]));
    }

    #[test]
    fn a_file_two_agents_changed_counts_once_per_place() {
        let a = section(Some(1), Some("A"), "/r", &["x", "y"]);
        let b = section(Some(2), Some("B"), "/r", &["x"]);
        let c = section(Some(3), Some("C"), "/r/wt", &["x"]);
        assert_eq!(unique_files(&[a, b, c]).len(), 3);
    }

    #[test]
    fn the_title_keeps_its_room_and_the_detail_gets_the_rest() {
        assert_eq!(heading_widths(200.0, 50.0, Some(40.0)), (50.0, Some(40.0)));
        assert_eq!(heading_widths(100.0, 50.0, Some(80.0)), (50.0, Some(42.0)));
        // A long title leaves nothing for the detail.
        assert_eq!(heading_widths(100.0, 300.0, Some(80.0)), (100.0, None));
        // Too little to read.
        assert_eq!(heading_widths(70.0, 50.0, Some(80.0)), (50.0, None));
        assert_eq!(heading_widths(-5.0, 50.0, None), (0.0, None));
    }

    struct State {
        changes: Changes,
        editor: Editor,
        action: Option<Action>,
        anchor_width: f32,
    }

    fn harness(sections: Vec<Section>, anchor_width: f32) -> Harness<'static, State> {
        let state = State { changes: Changes::with_sections(sections), editor: Editor::new(), action: None, anchor_width };
        let mut h = Harness::builder().with_size(Vec2::new(900.0, 700.0)).build_ui_state(
            |ui, st: &mut State| {
                let anchor = Rect::from_min_size(Pos2::new(900.0 - st.anchor_width, 20.0), Vec2::new(st.anchor_width, 28.0));
                let (_, action) = show(ui.ctx(), &st.editor, &st.changes, None, anchor, 14.0);
                if action.is_some() {
                    st.action = action;
                }
            },
            state,
        );
        h.run();
        h
    }

    /// Where things were drawn in the last frame.
    fn notes(h: &Harness<'static, State>) -> Vec<(String, Rect)> {
        h.ctx.data(|d| d.get_temp::<Vec<(String, Rect)>>(Id::unique("eshvi-changes-notes"))).unwrap_or_default()
    }

    fn at(h: &Harness<'static, State>, what: &str) -> Rect {
        notes(h).into_iter().find(|(n, _)| n == what).unwrap_or_else(|| panic!("{what} not drawn")).1
    }

    fn has(h: &Harness<'static, State>, prefix: &str) -> bool {
        notes(h).iter().any(|(n, _)| n.starts_with(prefix))
    }

    fn click(h: &mut Harness<'static, State>, pos: Pos2) {
        h.hover_at(pos);
        h.step();
        h.drag_at(pos);
        h.step();
        h.drop_at(pos);
        h.step();
    }

    #[test]
    fn one_ordinary_section_draws_no_heading() {
        let h = harness(vec![section(Some(1), Some("Fix"), "/r", &["a", "b"])], 400.0);
        assert!(!has(&h, "heading"));
        assert!(has(&h, "row 0 a") && has(&h, "row 0 b"));
    }

    /// The colors `text` was painted in, in the last frame.
    fn colors(h: &Harness<'static, State>, text: &str) -> Vec<Color32> {
        let texts = h.output().shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t) } else { None });
        texts.filter(|t| t.galley.text() == text).map(|t| t.galley.job.sections[0].format.color).collect()
    }

    #[test]
    fn a_hovered_rows_text_is_in_the_selections_color() {
        // Neovim's default colorscheme: the selection is light, its text dark.
        let (dark, light) = (0x07080d, 0xe0e2ea);
        let mut h = harness(vec![section(Some(1), Some("Fix"), "/r", &["src/a", "b"])], 400.0);
        let editor = &mut h.state_mut().editor;
        editor.hl_groups.insert("PmenuSel".into(), 7);
        editor.hl.insert(7, grid::HlAttr { foreground: Some(dark), background: Some(light), ..Default::default() });
        h.hover_at(at(&h, "row 0 src/a").center());
        h.step();
        let theme = PopupTheme::from_editor(&h.state().editor);
        assert_ne!(theme.sel_fg, theme.fg);
        assert_eq!(colors(&h, "a"), [theme.sel_fg]);
        assert_eq!(colors(&h, "src"), [theme.sel_fg.gamma_multiply(0.7)]);
        assert_eq!(colors(&h, "b"), [theme.fg]);
    }

    #[test]
    fn an_agent_and_other_changes_have_headings_in_order() {
        let h = harness(vec![section(Some(1), Some("Fix"), "/r", &["a"]), section(None, None, "/r", &["b"])], 400.0);
        let (first, second) = (at(&h, "heading 0"), at(&h, "heading 1"));
        assert!(first.max.y <= second.min.y);
        assert!(at(&h, "row 0 a").min.y >= first.max.y && at(&h, "row 0 a").max.y <= second.min.y);
        assert!(at(&h, "row 1 b").min.y >= second.max.y);
    }

    #[test]
    fn a_headings_buttons_act_on_its_section() {
        let sections = || vec![section(Some(1), Some("Fix"), "/r", &["a", "b"]), section(None, None, "/r", &["c"])];
        for (label, accept) in [("Accept", true), ("Review", false)] {
            let mut h = harness(sections(), 400.0);
            // Hover the second heading: its buttons take the counts' place.
            h.hover_at(at(&h, "heading 1").center());
            h.step();
            let button = at(&h, &format!("button {label} {:.0}", at(&h, "heading 1").min.y));
            click(&mut h, button.center());
            match h.state_mut().action.take() {
                Some(Action::AcceptSection(top, paths)) if accept => assert_eq!((top, paths), (PathBuf::from("/r"), vec!["c".to_owned()])),
                Some(Action::ReviewSection(top, paths)) if !accept => assert_eq!((top, paths), (PathBuf::from("/r"), vec!["c".to_owned()])),
                _ => panic!("{label} did not act on its section"),
            }
        }
        // The first one has two files.
        let mut h = harness(sections(), 400.0);
        h.hover_at(at(&h, "heading 0").center());
        h.step();
        let button = at(&h, &format!("button Accept {:.0}", at(&h, "heading 0").min.y));
        click(&mut h, button.center());
        assert!(matches!(h.state_mut().action.take(), Some(Action::AcceptSection(_, paths)) if paths == ["a", "b"]));
    }

    #[test]
    fn the_same_file_in_two_sections_has_two_clickable_rows() {
        let mut h = harness(vec![section(Some(1), Some("One"), "/r", &["x"]), section(Some(2), Some("Two"), "/r", &["x"])], 400.0);
        assert_eq!(notes(&h).iter().filter(|(n, _)| n.ends_with(" x") && n.starts_with("row")).count(), 2);
        for index in 0..2 {
            let row = at(&h, &format!("row {index} x"));
            click(&mut h, Pos2::new(row.min.x + 40.0, row.center().y));
            assert!(matches!(h.state_mut().action.take(), Some(Action::Diff(_, p)) if p == "x"), "row {index}");
            // Its own Accept.
            h.hover_at(row.center());
            h.step();
            let button = at(&h, &format!("button Accept {:.0}", row.min.y));
            click(&mut h, button.center());
            assert!(matches!(h.state_mut().action.take(), Some(Action::Accept(_, p)) if p == "x"), "accept {index}");
        }
    }

    #[test]
    fn a_long_title_and_branch_stay_clear_of_the_counts_and_the_buttons() {
        let long = "An extremely long title of a task that goes on and on and on and on";
        let wt = worktree(section(Some(1), Some(long), "/r/wt", &["a"]), Some("feature/an-equally-long-branch-name-for-it"));
        // The narrowest popup: the anchor is 16 wider than it.
        let mut h = harness(vec![wt, section(None, None, "/r/wt", &["b"])], 296.0);
        let check = |h: &Harness<'static, State>| {
            let (heading, title, right) = (at(h, "heading 0"), at(h, "title 0"), at(h, "right 0"));
            assert!(title.max.x <= right.min.x, "{title:?} reaches {right:?}");
            assert!(right.min.x >= heading.min.x);
            if has(h, "detail 0") {
                let detail = at(h, "detail 0");
                assert!(title.max.x <= detail.min.x && detail.max.x <= right.min.x, "{title:?} {detail:?} {right:?}");
            }
            assert!(title.min.x >= heading.min.x);
        };
        check(&h);
        h.hover_at(at(&h, "heading 0").center());
        h.step();
        check(&h);
    }

    #[test]
    fn a_popup_of_many_sections_stays_on_the_screen() {
        let sections: Vec<Section> = (0..40).map(|i| section(Some(i), Some("Agent"), "/r", &["a", "b", "c"])).collect();
        let h = harness(sections, 400.0);
        let screen = h.ctx.content_rect();
        let area = h.ctx.memory(|m| m.area_rect(Id::unique("eshvi-changes"))).unwrap();
        assert!(area.max.y <= screen.max.y, "{area:?} in {screen:?}");
    }
}
