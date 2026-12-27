//! A title bar in the theme's color, under macOS's own buttons.

use egui::{Pos2, Rect, ViewportCommand};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Chrome;
    use egui::Vec2;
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
