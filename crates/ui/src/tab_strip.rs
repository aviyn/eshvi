//! What strips of tabs are drawn with: one tab, its width, and its tooltip.

use egui::{Pos2, Rect, Vec2};

use crate::style::{self, Chrome, Glyph};

/// What the strips' tabs are drawn with (the agent panel's, the bottom panel's and the tab
/// pages'): the theme, the color of what the current tab joins, whether the strip's
/// owner has the keyboard (the accent), and the strip's height.
pub struct TabLook<'a> {
    pub chrome: &'a Chrome,
    pub content_bg: egui::Color32,
    pub focused: bool,
    pub height: f32,
}

/// Where a painted tab's "×" slot is, and whether the pointer is on the tab.
pub struct TabHit {
    pub slot: Rect,
    pub hovered: bool,
}

/// A tab's width: its padding, icon, gap, title and the slot after it (the dot, or the
/// "×" while hovered).
pub fn tab_width(icon_w: f32, title_w: f32, slot_w: f32) -> f32 {
    (style::TAB_PAD + icon_w + style::GAP + 4.0 + slot_w + style::TAB_PAD * 0.5 + title_w).round()
}

/// `text` as one line in `color`, ending in "…" where it would pass `max`.
pub fn cut_title(painter: &egui::Painter, text: &str, font: &egui::FontId, color: egui::Color32, max: f32) -> std::sync::Arc<egui::Galley> {
    let mut title = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    let mut keep = text.chars().count();
    while title.size().x > max && keep > 1 {
        keep -= 1;
        title = painter.layout_no_wrap(truncate_chars(text, keep), font.clone(), color);
    }
    title
}

/// One tab of a strip, in `rect`: the current one joined to the content below (the accent
/// while `look.focused`), a divider after it, the icon (`draw_icon`, given its square and
/// the text color), the title, and at the end "×" while the pointer is on the tab, else
/// `dot` if there is one. `hover` is the pointer, if over the strip.
#[allow(clippy::too_many_arguments)]
pub fn paint_tab(
    painter: &egui::Painter,
    look: &TabLook,
    rect: Rect,
    current: bool,
    title: std::sync::Arc<egui::Galley>,
    color: egui::Color32,
    icon_w: f32,
    hover: Option<Pos2>,
    dot: Option<egui::Color32>,
    draw_icon: &mut dyn FnMut(&egui::Painter, Rect, egui::Color32),
) -> TabHit {
    let chrome = look.chrome;
    let pad = style::TAB_PAD;
    if current {
        style::paint_current_tab(painter, rect, look.focused, chrome, look.content_bg);
    }
    style::paint_tab_divider(painter, rect, chrome);
    let icon = Rect::from_min_size(Pos2::new(rect.min.x + pad, rect.center().y - icon_w / 2.0), Vec2::splat(icon_w));
    draw_icon(painter, icon, color);
    painter.galley(Pos2::new(icon.max.x + style::GAP, rect.center().y - title.size().y / 2.0), title, color);
    let close_w = style::button_size(look.height);
    let slot = Rect::from_center_size(Pos2::new(rect.max.x - pad * 0.5 - close_w / 2.0, rect.center().y), Vec2::splat(close_w));
    let hovered = hover.is_some_and(|p| rect.contains(p));
    if hovered {
        let on = hover.is_some_and(|p| slot.contains(p));
        let surface = style::tab_fill(chrome, look.content_bg, current, look.focused);
        style::glyph_button(painter, Glyph::Cross, slot.center(), look.height, chrome, surface, on);
    } else if let Some(c) = dot {
        painter.circle_filled(slot.center(), TAB_DOT, c);
    }
    TabHit { slot, hovered }
}

/// The radius of the dot a tab shows in place of its "×".
const TAB_DOT: f32 = 3.0;

/// A tooltip under a button painted on a strip (no egui widget to hang
/// it on), after the pointer rested on it as long as egui's own wait.
pub fn show_strip_tooltip(ctx: &egui::Context, button: Rect, text: &str) {
    let delay = ctx.global_style().interaction.tooltip_delay as f64;
    if ctx.input(|i| i.pointer.time_since_last_movement() as f64) < delay {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay));
        return;
    }
    let id = egui::Id::unique(("eshvi-strip-tip", button.min.x as i32));
    egui::Tooltip::always_open(ctx.clone(), egui::LayerId::background(), id, egui::PopupAnchor::Position(button.center_bottom()))
        .show(|ui| ui.add(egui::Label::new(text).wrap_mode(egui::TextWrapMode::Extend)));
}

/// `text` cut to `max` characters, with "…" when cut.
pub fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}
