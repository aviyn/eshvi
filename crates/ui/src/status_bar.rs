//! The status bar's drawing: what goes where, in a bar of any width.
//!
//! Left: mode pill, branch, file, problem counts. Right: file type, progress
//! (Top, Bot, n%), line:col. `fit` decides what room each gets.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2};

use crate::icons::IconTextures;
use crate::style::{self, digits_middle, Chrome};

/// Space before the first and after the last item.
const EDGE: f32 = style::TAB_PAD;

/// Space between items.
const GAP: f32 = style::GAP * 2.0;

/// Space inside the mode pill, each side.
const PILL_PAD: f32 = style::GAP;

/// How far a hovered item's fill reaches beyond its content, each side.
const HOVER_PAD: f32 = style::GAP - 1.0;

/// Characters a shrunk name keeps room for ("…" and a couple of letters).
const MIN_CHARS: f32 = 2.5;

pub fn progress_text(line: i64, total: i64) -> String {
    if line <= 1 {
        "Top".into()
    } else if line >= total {
        "Bot".into()
    } else {
        format!("{}%", line * 100 / total)
    }
}

/// The file's name with its flags: ` [+]` modified, ` [-]` readonly or not
/// modifiable. `[No Name]` for none.
pub fn file_label(name: &str, modified: bool, readonly: bool) -> String {
    let mut out = if name.is_empty() { "[No Name]".to_owned() } else { name.to_owned() };
    if modified {
        out.push_str(" [+]");
    }
    if readonly {
        out.push_str(" [-]");
    }
    out
}

/// The bar's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Mode,
    Branch,
    File,
    Counts,
    Filetype,
    Progress,
    Position,
}

/// An item and the room it'd like; it can give up room down to `min`.
#[derive(Clone, Copy, Debug)]
pub struct Want {
    pub slot: Slot,
    pub width: f32,
    pub min: f32,
}

/// Where an item goes, and how wide it is allowed to be (less than it
/// wanted: it is cut with "…").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub slot: Slot,
    pub x: f32,
    pub width: f32,
}

fn run(items: &[Want]) -> f32 {
    items.iter().map(|w| w.width).sum::<f32>() + GAP * items.len().saturating_sub(1) as f32
}

/// Lay the items out in a bar `width` wide, left items from the left edge,
/// right ones from the right, never overlapping. The right items stay as
/// long as they fit (the file type goes first, then the progress); the left
/// ones give room in the order file name (cut with "…", then gone), branch,
/// problem counts, mode.
pub fn fit(left: &[Want], right: &[Want], width: f32) -> Vec<Placed> {
    let mut right = right.to_vec();
    while right.len() > 1 && run(&right) > width - 2.0 * EDGE {
        right.remove(0);
    }
    let right_start = width - EDGE - run(&right);
    let room = if right.is_empty() { width - 2.0 * EDGE } else { right_start - GAP - EDGE };
    let mut left = left.to_vec();
    while run(&left) > room {
        let over = run(&left) - room;
        let Some(i) = [Slot::File, Slot::Branch, Slot::Counts, Slot::Mode].iter().find_map(|s| left.iter().position(|w| w.slot == *s))
        else {
            break;
        };
        if left[i].width - over >= left[i].min {
            left[i].width -= over;
        } else {
            left.remove(i);
        }
    }
    let mut out = Vec::new();
    for (items, start) in [(&left, EDGE), (&right, right_start)] {
        let mut x = start;
        for w in items {
            out.push(Placed { slot: w.slot, x, width: w.width });
            x += w.width + GAP;
        }
    }
    out
}

/// What the bar shows.
pub struct Bar {
    pub mode: std::borrow::Cow<'static, str>,
    /// The pill's color; `None`: the mode in plain text.
    pub mode_color: Option<Color32>,
    pub branch: Option<String>,
    pub file: String,
    /// Errors and warnings; `None`: nothing looks for any.
    pub problems: Option<(u32, u32)>,
    pub problem_colors: [Color32; 2],
    /// The file type's name and its icon.
    pub filetype: Option<(String, String)>,
    pub progress: String,
    pub position: String,
    /// The widths the progress and the position have had (for this file): they
    /// don't shrink, so the items before them stay put as the numbers change.
    pub held: [f32; 2],
}

/// The bar's colors.
pub struct Palette {
    pub bg: Color32,
    pub fg: Color32,
    pub border: Color32,
    pub chrome: Chrome,
}

impl Palette {
    /// In the panels' colors.
    pub fn of(chrome: Chrome) -> Self {
        Self { bg: chrome.panel, fg: chrome.fg, border: chrome.line(), chrome }
    }
}

/// What the painted bar offers the app.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hits {
    /// Clickable: the branch (shows Source Control), the problem counts.
    pub branch: Option<Rect>,
    pub counts: Option<Rect>,
    /// Where the left items end and the right ones begin (the room between
    /// them is free).
    pub left_end: f32,
    pub right_start: f32,
    /// The widths the progress and the position were given (`Bar::held` next time).
    pub held: [f32; 2],
}

/// The error and warning counts' size: an icon, the number, and the next.
fn counts_icon_size(font: &FontId) -> f32 {
    (font.size * 1.05).round()
}

/// The width of what `paint_problem_counts` draws.
pub fn problem_counts_width(p: &Painter, font: &FontId, counts: (u32, u32)) -> f32 {
    let size = counts_icon_size(font);
    let widths: Vec<f32> =
        [counts.0, counts.1].iter().map(|n| size + style::GAP / 1.5 + p.layout_no_wrap(n.to_string(), font.clone(), Color32::WHITE).size().x).collect();
    widths.iter().sum::<f32>() + style::TAB_PAD * (widths.len() - 1) as f32
}

/// The error and warning icons with their counts, the icons and numbers
/// colored when above zero (the Problems list's colors), from `left_center`.
/// Returns the rect that takes the click.
pub fn paint_problem_counts(
    p: &Painter,
    icons: &mut IconTextures,
    left_center: Pos2,
    fg: Color32,
    font: &FontId,
    counts: (u32, u32),
    colors: [Color32; 2],
) -> Rect {
    let size = counts_icon_size(font);
    let mut x = left_center.x;
    let y = left_center.y;
    let mut right = x;
    for (icon, count, color) in [("error", counts.0, colors[0]), ("warning", counts.1, colors[1])] {
        let color = if count > 0 { color } else { fg };
        let galley = p.layout_no_wrap(count.to_string(), font.clone(), color);
        let text_pos = Pos2::new(x + size + style::GAP / 1.5, y - galley.size().y / 2.0);
        let middle = text_pos.y + digits_middle(&galley, font.size);
        icons.paint_codicon(p, icon, Pos2::new(x + size / 2.0, middle), size, color);
        right = text_pos.x + galley.size().x;
        p.galley(text_pos, galley, color);
        x = right + style::TAB_PAD;
    }
    let pad = style::GAP / 1.5;
    Rect::from_min_max(Pos2::new(left_center.x - pad, y - size / 2.0 - pad), Pos2::new(right + pad, y + size / 2.0 + pad))
}

/// Work in progress: a small bar (filled to the percentage, or a moving segment when there is
/// none), and what it is. The text is cut to end before `max_x`, but for its first few letters.
#[allow(clippy::too_many_arguments)]
pub fn paint_work(p: &Painter, left_center: Pos2, max_x: f32, fg: Color32, chrome: &Chrome, font: FontId, percent: Option<u32>, text: &str) {
    let (w, h) = (font.size * 3.5, 4.0);
    let track = Rect::from_min_size(Pos2::new(left_center.x, left_center.y - h / 2.0), Vec2::new(w, h));
    p.rect_filled(track, style::round(h), chrome.shade(chrome.panel, style::ON));
    let fill = match percent {
        Some(n) => Rect::from_min_size(track.min, Vec2::new(w * n.min(100) as f32 / 100.0, h)),
        None => {
            // A third of the track sliding across, over and over.
            let t = (p.ctx().input(|i| i.time) * 0.8).fract() as f32;
            let x = track.min.x + (w * 4.0 / 3.0) * t - w / 3.0;
            Rect::from_x_y_ranges(x.max(track.min.x)..=(x + w / 3.0).min(track.max.x), track.y_range())
        }
    };
    if fill.width() > 0.0 {
        p.rect_filled(fill, style::round(h), chrome.accent);
    }
    if percent.is_none() {
        p.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
    if !text.is_empty() {
        let x = track.max.x + 8.0;
        let room = ((max_x - x) / (font.size * 0.55)).max(8.0) as usize;
        let text = crate::tab_strip::truncate_chars(text, room);
        let text = percent.map_or(text.clone(), |n| format!("{text} {n}%"));
        p.text(Pos2::new(x, left_center.y), Align2::LEFT_CENTER, text, font, chrome.dim(fg));
    }
}

/// Draw the bar in `rect` (one row, at the window's bottom edge).
pub fn paint(p: &Painter, rect: Rect, bar: &Bar, pal: &Palette, font: &FontId, icons: &mut IconTextures) -> Hits {
    p.rect_filled(rect, 0.0, pal.bg);
    p.hline(rect.x_range(), rect.min.y + 0.5, Stroke::new(style::HAIRLINE, pal.border));
    let p = &p.with_clip_rect(rect.intersect(p.clip_rect()));
    let cy = rect.center().y;
    let icon = counts_icon_size(font);
    let icon_gap = style::GAP / 1.5;
    let text = |s: &str, color: Color32| p.layout_no_wrap(s.to_owned(), font.clone(), color);
    let min_text = font.size * MIN_CHARS;

    let mode_text_color = if bar.mode_color.is_some() { Color32::WHITE } else { pal.fg };
    let mode = text(&bar.mode, mode_text_color);
    // (Items that can't be cut have `min` = `width`.)
    let whole = |slot, width| Want { slot, width, min: width };
    let mut left = vec![whole(Slot::Mode, mode.size().x + 2.0 * PILL_PAD)];
    if let Some(branch) = &bar.branch {
        let w = icon + icon_gap + text(branch, pal.fg).size().x;
        left.push(Want { slot: Slot::Branch, width: w, min: (icon + icon_gap + min_text).min(w) });
    }
    let file_w = text(&bar.file, pal.fg).size().x;
    left.push(Want { slot: Slot::File, width: file_w, min: min_text.min(file_w) });
    if let Some(problems) = bar.problems {
        left.push(whole(Slot::Counts, problem_counts_width(p, font, problems)));
    }
    let mut right = Vec::new();
    if let Some((name, _)) = &bar.filetype {
        right.push(whole(Slot::Filetype, icon + icon_gap + text(name, pal.fg).size().x));
    }
    // Numbers measured in the widest digit, and never narrower than before: the
    // proportional font's digits differ in width, and "9" to "10" adds one.
    let widest = ('0'..='9').max_by(|a, b| text(&a.to_string(), pal.fg).size().x.total_cmp(&text(&b.to_string(), pal.fg).size().x)).unwrap_or('0');
    let numbers_w = |s: &str| text(&s.chars().map(|c| if c.is_ascii_digit() { widest } else { c }).collect::<String>(), pal.fg).size().x;
    let mut held = [0.0; 2];
    for (i, (slot, s)) in [(Slot::Progress, &bar.progress), (Slot::Position, &bar.position)].into_iter().enumerate() {
        if !s.is_empty() {
            held[i] = numbers_w(s).max(bar.held[i]);
            right.push(whole(slot, held[i]));
        }
    }

    let placed = fit(&left, &right, rect.width());
    let at = |slot: Slot| placed.iter().find(|pl| pl.slot == slot).map(|pl| (rect.min.x + pl.x, pl.width));
    let fill_rect = |x: f32, w: f32| {
        Rect::from_x_y_ranges((x - HOVER_PAD)..=(x + w + HOVER_PAD), (rect.min.y + style::HAIRLINE + style::GAP / 2.0)..=(rect.max.y - style::GAP / 2.0))
    };
    let mut hits = Hits { left_end: rect.min.x + EDGE, right_start: rect.max.x - EDGE, held, ..Hits::default() };
    // `text` cut to `width` with "…".
    let cut = |s: &str, width: f32, color: Color32| {
        let mut job = egui::text::LayoutJob::single_section(s.to_owned(), egui::TextFormat::simple(font.clone(), color));
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
        p.layout_job(job)
    };
    let centered = |x: f32, g: &std::sync::Arc<egui::Galley>| Pos2::new(x, cy - g.size().y / 2.0);

    if let Some((x, w)) = at(Slot::Mode) {
        let h = (font.size * 1.45).min(rect.height() - 2.0);
        let pill = Rect::from_center_size(Pos2::new(x + w / 2.0, cy), Vec2::new(w, h));
        if let Some(color) = bar.mode_color {
            p.rect_filled(pill, style::RADIUS, color);
        }
        // All capitals: centered on their height, not on the line's.
        let pos = Pos2::new(x + PILL_PAD, cy - digits_middle(&mode, font.size));
        p.galley(pos, mode, mode_text_color);
        hits.left_end = x + w;
    }
    if let (Some(branch), Some((x, w))) = (&bar.branch, at(Slot::Branch)) {
        let rect_hit = fill_rect(x, w);
        style::paint_button_fill(p, rect_hit, &pal.chrome, pal.bg, style::hovered(p, rect_hit), false);
        style::paint_icon(p, style::Icon::Branch, Pos2::new(x + icon / 2.0, cy), icon, pal.fg);
        let g = cut(branch, w - icon - icon_gap, pal.fg);
        p.galley(centered(x + icon + icon_gap, &g), g, pal.fg);
        hits.branch = Some(rect_hit);
        hits.left_end = x + w;
    }
    if let Some((x, w)) = at(Slot::File) {
        let g = cut(&bar.file, w, pal.fg);
        p.galley(centered(x, &g), g, pal.fg);
        hits.left_end = x + w;
    }
    if let (Some(problems), Some((x, w))) = (bar.problems, at(Slot::Counts)) {
        let rect_hit = fill_rect(x, w);
        style::paint_button_fill(p, rect_hit, &pal.chrome, pal.bg, style::hovered(p, rect_hit), false);
        paint_problem_counts(p, icons, Pos2::new(x, cy), pal.fg, font, problems, bar.problem_colors);
        hits.counts = Some(rect_hit);
        hits.left_end = x + w;
    }
    if let (Some((name, file_icon)), Some((x, _))) = (&bar.filetype, at(Slot::Filetype)) {
        let px = (icon * p.ctx().pixels_per_point()).round() as u32;
        if let Some(tex) = icons.get(p.ctx(), file_icon, px) {
            let r = Rect::from_center_size(Pos2::new(x + icon / 2.0, cy), Vec2::splat(icon));
            p.image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        let g = text(name, pal.fg);
        p.galley(centered(x + icon + icon_gap, &g), g, pal.fg);
        hits.right_start = hits.right_start.min(x);
    }
    // Right-aligned in their room, so their right edges stay put too.
    for (slot, s) in [(Slot::Progress, &bar.progress), (Slot::Position, &bar.position)] {
        if let Some((x, w)) = at(slot) {
            p.text(Pos2::new(x + w, cy), Align2::RIGHT_CENTER, s, font.clone(), pal.fg);
            hits.right_start = hits.right_start.min(x);
        }
    }
    hits
}

/// Fixed (theme-independent) color for the statusline mode pill, from the
/// mode name of `mode_change`. Muted to sit on a dark bar.
pub fn mode_color(mode: &str) -> egui::Color32 {
    if mode.starts_with("insert") {
        Color32::from_rgb(0x2e, 0x7d, 0x4f) // green
    } else if mode.starts_with("visual") || mode.starts_with("select") {
        Color32::from_rgb(0x7a, 0x4f, 0xb0) // purple
    } else if mode.starts_with("replace") {
        Color32::from_rgb(0xa8, 0x44, 0x34) // red
    } else if mode.starts_with("cmdline") {
        Color32::from_rgb(0x9c, 0x78, 0x26) // amber
    } else if mode.starts_with("terminal") {
        Color32::from_rgb(0x4e, 0x5d, 0x6c) // slate
    } else {
        Color32::from_rgb(0x2f, 0x5f, 0x9e) // normal / operator: blue
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::IconTheme;

    #[test]
    fn progress_is_top_percent_or_bottom() {
        assert_eq!(progress_text(1, 1), "Top");
        assert_eq!(progress_text(1, 100), "Top");
        assert_eq!(progress_text(100, 100), "Bot");
        assert_eq!(progress_text(50, 100), "50%");
        assert_eq!(progress_text(2, 3), "66%");
        assert_eq!(progress_text(2, 200), "1%");
    }

    #[test]
    fn file_names_carry_their_flags() {
        assert_eq!(file_label("main.rs", false, false), "main.rs");
        assert_eq!(file_label("main.rs", true, false), "main.rs [+]");
        assert_eq!(file_label("help.txt", false, true), "help.txt [-]");
        assert_eq!(file_label("a", true, true), "a [+] [-]");
        assert_eq!(file_label("", false, false), "[No Name]");
        assert_eq!(file_label("", true, false), "[No Name] [+]");
    }

    fn want(slot: Slot, width: f32, min: f32) -> Want {
        Want { slot, width, min }
    }

    fn items() -> (Vec<Want>, Vec<Want>) {
        (
            vec![want(Slot::Mode, 70.0, 70.0), want(Slot::Branch, 80.0, 40.0), want(Slot::File, 120.0, 30.0), want(Slot::Counts, 50.0, 50.0)],
            vec![want(Slot::Filetype, 60.0, 60.0), want(Slot::Progress, 30.0, 30.0), want(Slot::Position, 40.0, 40.0)],
        )
    }

    /// No item runs under another or past the bar, and the left ones end
    /// before the right ones begin.
    fn assert_clear(placed: &[Placed], width: f32) {
        let mut spans: Vec<(f32, f32)> = placed.iter().map(|p| (p.x, p.x + p.width)).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        for pair in spans.windows(2) {
            assert!(pair[0].1 + GAP <= pair[1].0 + 0.01, "overlap in {spans:?} at width {width}");
        }
        if let Some(first) = spans.first() {
            assert!(first.0 >= EDGE - 0.01, "{spans:?}");
        }
        if let Some(last) = spans.last() {
            assert!(last.1 <= width - EDGE + 0.01, "{spans:?} at {width}");
        }
    }

    #[test]
    fn a_wide_bar_keeps_everything_whole() {
        let (l, r) = items();
        let placed = fit(&l, &r, 1000.0);
        assert_eq!(placed.len(), 7);
        assert!(placed.iter().all(|p| p.width == l.iter().chain(&r).find(|w| w.slot == p.slot).unwrap().width));
        assert_clear(&placed, 1000.0);
        // The right items end at the right edge.
        let position = placed.iter().find(|p| p.slot == Slot::Position).unwrap();
        assert_eq!(position.x + position.width, 1000.0 - EDGE);
        assert_eq!(placed[0].x, EDGE);
    }

    #[test]
    fn a_narrower_bar_cuts_the_file_name_first() {
        let (l, r) = items();
        let full = 2.0 * EDGE + run(&l) + GAP + run(&r);
        let placed = fit(&l, &r, full - 40.0);
        let by = |s| placed.iter().find(|p| p.slot == s).copied();
        assert_eq!(by(Slot::File).unwrap().width, 80.0);
        assert_eq!(by(Slot::Branch).unwrap().width, 80.0);
        assert_eq!(placed.len(), 7);
        assert_clear(&placed, full - 40.0);
    }

    #[test]
    fn then_the_branch_and_the_right_items_stay() {
        let (l, r) = items();
        let full = 2.0 * EDGE + run(&l) + GAP + run(&r);
        // The name can't be cut enough: it goes, and the branch is cut.
        let placed = fit(&l, &r, full - 100.0);
        assert!(placed.iter().all(|p| p.slot != Slot::File));
        assert!(placed.iter().any(|p| p.slot == Slot::Branch));
        assert_clear(&placed, full - 100.0);
        // Less: the branch goes too; the counts and the mode stay for now.
        let placed = fit(&l, &r, full - 180.0);
        assert!(placed.iter().all(|p| !matches!(p.slot, Slot::File | Slot::Branch)));
        assert!(placed.iter().any(|p| p.slot == Slot::Counts) && placed.iter().any(|p| p.slot == Slot::Mode));
        assert_clear(&placed, full - 180.0);
        for slot in [Slot::Filetype, Slot::Progress, Slot::Position] {
            assert!(placed.iter().any(|p| p.slot == slot), "{slot:?}");
        }
    }

    #[test]
    fn at_every_width_nothing_overlaps() {
        let (l, r) = items();
        // (Below that not even the position fits: the bar clips it.)
        for width in (60..700).step_by(7) {
            let placed = fit(&l, &r, width as f32);
            assert_clear(&placed, width as f32);
            // The position is the last to go.
            {
                assert!(placed.iter().any(|p| p.slot == Slot::Position), "width {width}");
            }
        }
    }

    #[test]
    fn a_bar_too_narrow_for_the_right_items_drops_the_file_type_first() {
        let (l, r) = items();
        let placed = fit(&l, &r, 2.0 * EDGE + 40.0 + GAP + 30.0 + 1.0);
        assert!(placed.iter().all(|p| p.slot != Slot::Filetype));
        assert!(placed.iter().any(|p| p.slot == Slot::Progress) && placed.iter().any(|p| p.slot == Slot::Position));
    }

    fn sample() -> Bar {
        Bar {
            mode: "NORMAL".into(),
            mode_color: Some(mode_color("normal")),
            branch: Some("feature/status-bar".into()),
            file: file_label("renderer.rs", true, false),
            problems: Some((2, 1)),
            problem_colors: [Color32::from_rgb(0xf1, 0x4c, 0x4c), Color32::from_rgb(0xcc, 0xa7, 0x00)],
            filetype: Some(("rust".into(), IconTheme::get().file_icon("a.rs").to_owned())),
            progress: progress_text(40, 100),
            position: "40:13".into(),
            held: [0.0; 2],
        }
    }

    /// The items before the position stay put as its numbers change width: the
    /// widths it has had are held, and the digits are measured as the widest.
    #[test]
    fn the_right_items_stay_put_as_the_numbers_change() {
        use egui_kittest::Harness;
        let chrome = crate::style::testing::themes()[0].1;
        let hits_of = |bar: Bar| {
            let hits = std::rc::Rc::new(std::cell::Cell::new(Hits::default()));
            let out = hits.clone();
            let mut icons = IconTextures::default();
            let mut harness = Harness::builder().with_size(Vec2::new(770.0, 124.0)).build_ui(move |ui| {
                let rect = Rect::from_min_size(Pos2::new(5.0, 100.0), Vec2::new(760.0, 24.0));
                let pal = Palette::of(chrome);
                out.set(paint(ui.painter(), rect, &bar, &pal, &FontId::proportional(12.0), &mut icons));
            });
            harness.run();
            hits.get()
        };
        let at = |line: &str, held: [f32; 2]| hits_of(Bar { position: format!("{line}:1"), held, ..sample() });
        // Same number of digits: the same room, whichever digits.
        let one = at("1", [0.0; 2]);
        assert_eq!(one.right_start, at("8", [0.0; 2]).right_start);
        // One more digit: wider unless held; held, the room stays what it grew to.
        let ten = at("10", one.held);
        assert!(ten.right_start < one.right_start);
        let back = at("9", ten.held);
        assert_eq!(back.right_start, ten.right_start, "back to one digit, nothing moves");
        assert_eq!(back.held, ten.held);
    }

    /// The bar in dark and light, wide and narrow, with the pointer on the
    /// branch.
    #[test]
    fn the_bar() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            let cases = [("wide", 760.0, None), ("medium", 450.0, None), ("narrow", 330.0, None), ("tiny", 190.0, None), ("branch_hovered", 760.0, Some(Pos2::new(120.0, 12.0)))];
            for (size, width, hover) in cases {
                let mut icons = IconTextures::default();
                let mut harness = Harness::builder().with_size(Vec2::new(width, 24.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
                    let pal = Palette::of(chrome);
                    let font = FontId::proportional(12.0);
                    let screen = ui.ctx().content_rect();
                    ui.painter().rect_filled(screen, 0.0, chrome.bg);
                    paint(ui.painter(), screen, &sample(), &pal, &font, &mut icons);
                });
                if let Some(pos) = hover {
                    harness.hover_at(pos);
                }
                harness.run();
                harness.snapshot(format!("status_bar_{theme}_{size}"));
                results.extend_harness(&mut harness);
            }
        }
        results.unwrap();
    }

    /// The painted bar reports where the branch and counts are, and they
    /// stay clear of the right items.
    #[test]
    fn the_bar_reports_its_click_targets() {
        use egui_kittest::Harness;
        let chrome = crate::style::testing::themes()[0].1;
        let hits_at = |width: f32, bar: Bar| {
            let hits = std::rc::Rc::new(std::cell::Cell::new(Hits::default()));
            let out = hits.clone();
            let mut icons = IconTextures::default();
            let mut harness = Harness::builder().with_size(Vec2::new(width + 10.0, 124.0)).build_ui(move |ui| {
                let rect = Rect::from_min_size(Pos2::new(5.0, 100.0), Vec2::new(width, 24.0));
                let pal = Palette::of(chrome);
                out.set(paint(ui.painter(), rect, &bar, &pal, &FontId::proportional(12.0), &mut icons));
            });
            harness.run();
            hits.get()
        };
        for width in [760.0, 330.0, 190.0] {
            let hits = hits_at(width, sample());
            assert!(hits.left_end <= hits.right_start, "width {width}: {hits:?}");
            for r in [hits.branch, hits.counts].into_iter().flatten() {
                assert!(r.min.x >= 5.0 && r.max.x <= hits.right_start, "width {width}: {r:?} {hits:?}");
            }
        }
        // Wide: both are there; with no branch, no target for it.
        let hits = hits_at(760.0, sample());
        assert!(hits.branch.is_some() && hits.counts.is_some());
        let hits = hits_at(760.0, Bar { branch: None, ..sample() });
        assert!(hits.branch.is_none() && hits.counts.is_some());
        // Too narrow for the branch: its target is gone with it.
        assert!(hits_at(190.0, sample()).branch.is_none());
    }
}
