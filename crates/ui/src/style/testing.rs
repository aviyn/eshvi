//! For the tests of the crates that draw with these.

use super::*;

/// Dark and light themes as the tests draw them.
pub fn themes() -> [(&'static str, Chrome, PopupTheme); 2] {
    let accent = Color32::from_rgb(0x4f, 0xa6, 0xed);
    let popup = |bg: Color32, fg: Color32| PopupTheme {
        bg,
        fg,
        dim_fg: mix(fg, bg, DIM),
        sel_bg: mix(bg, fg, 0.18),
        sel_fg: fg,
        border: mix(bg, fg, 0.15),
        accent,
        corner_radius: 6.0,
        shadow: true,
    };
    let dark = (Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf));
    let light = (Color32::from_rgb(0xfa, 0xfa, 0xfa), Color32::from_rgb(0x38, 0x3a, 0x42));
    [
        ("dark", Chrome::new(dark.0, dark.1, accent), popup(mix(dark.0, dark.1, 0.06), dark.1)),
        ("light", Chrome::new(light.0, light.1, accent), popup(mix(light.0, Color32::BLACK, 0.04), light.1)),
    ]
}

/// The system UI font in front of egui's, which has no "⋯" or "⌘": the
/// sidebar's font, as far as these pictures go.
pub fn system_font(ctx: &egui::Context) {
    use egui::epaint::text::FontPriority;
    for (file, priority) in [("SFNS.ttf", FontPriority::Highest), ("Apple Symbols.ttf", FontPriority::Lowest)] {
        let Ok(bytes) = std::fs::read(format!("/System/Library/Fonts/{file}")) else { continue };
        let family = egui::FontFamily::Proportional;
        let insert = egui::FontInsert::new(file, egui::FontData::from_owned(bytes), vec![egui::InsertFontFamily { family, priority }]);
        ctx.add_font(insert);
    }
}
