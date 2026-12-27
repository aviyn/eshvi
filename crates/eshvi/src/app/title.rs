//! The window's name, on a bar in the theme's color under macOS's buttons (elsewhere the
//! system has its own).

use egui::{Pos2, Rect, Sense};
use ui::style::Chrome;
use ui::title_bar::{self, LayoutToggle};

/// The app paints the bar.
pub const OURS: bool = cfg!(target_os = "macos");
const HEIGHT: f32 = 32.0;

/// The bar, with `toggles` (and whether what each is for shows) at its right end, and the agents'
/// `dot` on theirs. The toggle that was clicked.
pub fn show(ui: &mut egui::Ui, os: Option<&eframe::Frame>, chrome: &Chrome, font: egui::FontFamily, name: &str, toggles: &[(LayoutToggle, bool)], dot: Option<egui::Color32>) -> Option<LayoutToggle> {
    if !OURS || ui.ctx().input(|i| i.viewport().fullscreen).unwrap_or(false) {
        return None;
    }
    let middle = os.and_then(|w| title_bar::center_traffic_lights(w, HEIGHT / 2.0)).unwrap_or(HEIGHT / 2.0);
    egui::Panel::top("eshvi-title").exact_size(HEIGHT).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(chrome.panel)).show(ui, |ui| {
        let rect = ui.max_rect();
        let bar = ui.interact(rect, ui.scope_id().with("drag"), Sense::CLICK | Sense::DRAG);
        title_bar::move_window(ui.ctx(), &bar);
        let middle = rect.min.y + middle;
        let half = (middle - rect.min.y).min(rect.max.y - middle);
        // (Beside the buttons.)
        let area = Rect::from_min_max(Pos2::new(rect.min.x + 78.0, middle - half), Pos2::new(rect.max.x - 12.0 - title_bar::toggles_width(HEIGHT, toggles.len()), middle + half));
        title_bar::text(ui.painter(), rect.center().x, area, name, &egui::FontId::new(14.0, font), chrome.text(false));
        title_bar::show_toggles(ui, rect, middle, toggles, dot, chrome)
    })
    .inner
}
