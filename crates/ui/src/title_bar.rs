//! A title bar in the theme's color, under macOS's own buttons.

use egui::{Pos2, Rect, Vec2, ViewportCommand};

use crate::style::{self, Chrome};

/// The bar moves its window, and a double click makes it as large as the screen and back.
pub fn move_window(ctx: &egui::Context, bar: &egui::Response) {
    if bar.drag_started() {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if bar.double_clicked() {
        let maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
}

/// The window's title as plain text on the bar: centered on `center_x` (the window's
/// middle) where it fits in `area`, else moved into it, and cut with "…" when even
/// `area` is too narrow.
pub fn text(painter: &egui::Painter, center_x: f32, area: Rect, title: &str, font: &egui::FontId, color: egui::Color32) {
    let galley = crate::tab_strip::cut_title(painter, title, font, color, area.width().max(0.0));
    let w = galley.size().x;
    let left = (center_x - w / 2.0).min(area.max.x - w).max(area.min.x);
    let y = area.center().y - galley.size().y / 2.0;
    painter.with_clip_rect(area).galley(Pos2::new(left, y), galley, color);
}

/// Move the traffic-light buttons so their middle is `want` points below
/// the window's top (macOS puts them where its own, 28pt, title bar would
/// have them). AppKit lays them out again on some changes (resizing, full
/// screen), so this runs every frame and moves them only when they're off.
/// Returns where their middle is now (`None` elsewhere or if AppKit
/// doesn't say).
pub fn center_traffic_lights(window: &impl raw_window_handle::HasWindowHandle, want: f32) -> Option<f32> {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSView, NSWindowButton};
        use raw_window_handle::RawWindowHandle;
        let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return None };
        // SAFETY: the window's content view, alive for this frame, on the main thread.
        let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let window = view.window()?;
        let height = window.contentView()?.frame().size.height;
        // In the window's coordinates, from its bottom as AppKit counts.
        let middle = |b: &NSView| {
            let r = b.convertRect_toView(b.bounds(), None);
            (height - (r.origin.y + r.size.height / 2.0)) as f32
        };
        let close = window.standardWindowButton(NSWindowButton::CloseButton)?;
        let now = middle(&close);
        if (now - want).abs() < 0.25 {
            return Some(now);
        }
        let down = (want - now) as f64;
        for kind in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
            let Some(button) = window.standardWindowButton(kind) else { continue };
            let Some(parent) = (unsafe { button.superview() }) else { continue };
            let mut r = button.convertRect_toView(button.bounds(), None);
            r.origin.y -= down;
            let r = parent.convertRect_fromView(r, None);
            button.setFrameOrigin(r.origin);
        }
        Some(middle(&close))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (window, want);
        None
    }
}

/// The title bar's layout toggles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutToggle {
    Explorer,
    Panel,
    Agent,
}

impl LayoutToggle {
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Explorer => "Toggle Side Bar (⌘B)",
            Self::Panel => "Toggle Panel (⌘J)",
            Self::Agent => "Toggle Agent (⌥⌘B)",
        }
    }
}

/// The agents' dot on the agent toggle's icon (`s` its size, centred on `c`): at its top
/// right corner, ringed in `ring` (what it's drawn on) to stand off it.
fn paint_agent_dot(p: &egui::Painter, c: Pos2, s: f32, ring: egui::Color32, dot: egui::Color32) {
    let at = c + Vec2::new(s * 0.575, -s * 0.5);
    p.circle_filled(at, 4.0, ring);
    p.circle_filled(at, 3.0, dot);
}

/// A layout toggle's icon, `s` points tall, around `c`: the window with its
/// sidebar, bottom panel or right panel, filled while shown (VS Code's
/// layout icons).
pub fn paint_layout_toggle(p: &egui::Painter, toggle: LayoutToggle, c: Pos2, s: f32, on: bool, color: egui::Color32) {
    let stroke = egui::Stroke::new(style::STROKE, color);
    let frame = Rect::from_center_size(c, Vec2::new(s * 1.15, s)).shrink(0.5);
    p.rect_stroke(frame, style::BAR_RADIUS, stroke, egui::StrokeKind::Inside);
    let part = match toggle {
        LayoutToggle::Explorer => Rect::from_min_max(frame.min, Pos2::new(frame.min.x + frame.width() * 0.36, frame.max.y)),
        LayoutToggle::Panel => Rect::from_min_max(Pos2::new(frame.min.x, frame.min.y + frame.height() * 0.5), frame.max),
        LayoutToggle::Agent => Rect::from_min_max(Pos2::new(frame.max.x - frame.width() * 0.36, frame.min.y), frame.max),
    };
    if on {
        p.rect_filled(part, style::BAR_RADIUS, color);
    } else {
        // The divider ends inside the frame's stroke: drawn to the frame's
        // outer edge, its anti-aliased ends stuck out past the rounded frame.
        let inner = frame.shrink(style::STROKE);
        match toggle {
            LayoutToggle::Explorer => p.vline(part.max.x, inner.y_range(), stroke),
            LayoutToggle::Panel => p.hline(inner.x_range(), part.min.y, stroke),
            LayoutToggle::Agent => p.vline(part.min.x, inner.y_range(), stroke),
        };
    }
}

/// The layout toggles at the right of the bar `rect`, on its line `middle`: those given, lit
/// while what they are for shows, and the agents' `dot` on theirs. The one that was clicked.
pub fn show_toggles(ui: &egui::Ui, rect: Rect, middle: f32, toggles: &[(LayoutToggle, bool)], dot: Option<egui::Color32>, chrome: &Chrome) -> Option<LayoutToggle> {
    let height = rect.height();
    let size = toggle_size(height);
    let mut clicked = None;
    let mut x = rect.max.x - 8.0;
    for &(toggle, on) in toggles.iter().rev() {
        let r = Rect::from_center_size(Pos2::new(x - size.x / 2.0, middle), size);
        x -= size.x + 2.0;
        let resp = ui.interact(r, ui.scope_id().with(("toggle", toggle as u8)), egui::Sense::CLICK).on_hover_text(toggle.tooltip());
        style::paint_button_fill(ui.painter(), r, chrome, chrome.panel, resp.hovered(), false);
        let color = chrome.text(on || resp.hovered());
        let s = (height * 0.5).round();
        paint_layout_toggle(ui.painter(), toggle, r.center(), s, on, color);
        if let (LayoutToggle::Agent, Some(dot)) = (toggle, dot) {
            paint_agent_dot(ui.painter(), r.center(), s, chrome.panel, dot);
        }
        if resp.clicked() {
            clicked = Some(toggle);
        }
    }
    clicked
}

/// In full screen there is no title bar: the agent panel's toggle with the agents' `dot`, over
/// what has its top right corner at `corner`. Whether it was clicked.
pub fn agent_toggle_over(ctx: &egui::Context, corner: Pos2, height: f32, dot: egui::Color32, chrome: &Chrome) -> bool {
    let size = toggle_size(height);
    egui::Area::new(egui::Id::unique("eshvi-fullscreen-agent"))
        .order(egui::Order::Foreground)
        .fixed_pos(corner + Vec2::new(-size.x - 6.0, 4.0))
        .show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(size, egui::Sense::CLICK);
            let resp = resp.on_hover_text(LayoutToggle::Agent.tooltip());
            let p = ui.painter();
            p.rect_filled(r, style::RADIUS, chrome.panel);
            style::paint_button_fill(p, r, chrome, chrome.panel, resp.hovered(), false);
            let s = (height * 0.5).round();
            paint_layout_toggle(p, LayoutToggle::Agent, r.center(), s, false, chrome.text(resp.hovered()));
            paint_agent_dot(p, r.center(), s, chrome.panel, dot);
            resp.clicked()
        })
        .inner
}

/// A toggle's button in a bar of this height.
fn toggle_size(height: f32) -> Vec2 {
    Vec2::new((height * 0.85).round(), style::button_size(height))
}

/// How much of the bar's right end `n` toggles take.
pub fn toggles_width(height: f32, n: usize) -> f32 {
    8.0 + n as f32 * (toggle_size(height).x + 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;

    /// With the tab pages in their strip, the title bar's title is plain text: on the
    /// window's middle while it fits, moved clear of the traffic lights when not, cut
    /// with "…" when the bar is too narrow.
    #[test]
    fn a_title_is_in_the_middle_where_there_is_room() {
        let chrome = Chrome::new(egui::Color32::from_rgb(0x28, 0x2c, 0x34), egui::Color32::from_rgb(0xab, 0xb2, 0xbf), egui::Color32::from_rgb(0x4f, 0xa6, 0xed));
        let mut results = egui_kittest::SnapshotResults::new();
        for (name, width, title) in [("centered", 600.0, "main.rs — eshvi"), ("moved", 300.0, "a_long_file_name.rs — eshvi"), ("cut", 220.0, "a_long_file_name.rs — eshvi")] {
            let mut harness = Harness::builder().with_size(Vec2::new(width, 32.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
                let rect = ui.max_rect();
                ui.painter().rect_filled(rect, 0.0, chrome.panel);
                let area = Rect::from_min_max(Pos2::new(rect.min.x + 78.0, rect.min.y), Pos2::new(rect.max.x - 40.0, rect.max.y));
                text(ui.painter(), rect.center().x, area, title, &egui::FontId::proportional(13.0), chrome.text(false));
            });
            harness.run();
            harness.snapshot(format!("title_text_{name}"));
            results.extend_harness(&mut harness);
        }
        results.unwrap();
    }
}
