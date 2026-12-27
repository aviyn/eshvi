use super::testing::themes;
use super::*;
use egui::{Align2, Pos2, Rect, Vec2};
use egui_kittest::Harness;

/// One of each piece the chrome is made of, in every state: a strip with a
/// focused current tab, an unfocused one and one at rest; "×" and "+" at
/// rest and hovered; a lit button; a chip and badges; a popup with text
/// buttons.
fn gallery(ui: &mut egui::Ui, c: &Chrome, theme: &PopupTheme) {
    let p = ui.painter().clone();
    let full = ui.max_rect();
    p.rect_filled(full, 0.0, c.bg);
    let font = egui::FontId::proportional(13.0);
    let row_h = 26.0;

    // A strip of tabs.
    let strip = Rect::from_min_size(full.min, Vec2::new(full.width(), row_h));
    p.rect_filled(strip, 0.0, c.panel);
    p.hline(strip.x_range(), strip.max.y - 0.5, Stroke::new(HAIRLINE, c.line()));
    let mut x = strip.min.x;
    for (label, current, focused) in [("main.rs", true, true), ("lib.rs", false, false), ("notes.md", true, false)] {
        let g = p.layout_no_wrap(label.into(), font.clone(), c.text(current && focused));
        let w = TAB_PAD + g.size().x + GAP + button_size(row_h) + TAB_PAD * 0.5;
        let tab = Rect::from_min_size(Pos2::new(x, strip.min.y), Vec2::new(w.round(), row_h));
        x = tab.max.x;
        if current {
            paint_current_tab(&p, tab, focused, c, c.bg);
        }
        paint_tab_divider(&p, tab, c);
        p.galley(Pos2::new(tab.min.x + TAB_PAD, tab.center().y - g.size().y / 2.0), g, c.fg);
        if current {
            let close = Pos2::new(tab.max.x - TAB_PAD * 0.5 - button_size(row_h) / 2.0, tab.center().y);
            glyph_button(&p, Glyph::Cross, close, row_h, c, tab_fill(c, c.bg, current, focused), !focused);
        }
    }
    glyph_button(&p, Glyph::Plus, Pos2::new(x + row_h / 2.0 + 2.0, strip.center().y), row_h, c, c.panel, false);

    // Buttons on the panel: at rest, hovered, lit; a chip; badges.
    let row = Rect::from_min_size(Pos2::new(full.min.x, strip.max.y), Vec2::new(full.width(), row_h + 12.0));
    p.rect_filled(row, 0.0, c.panel);
    let cy = row.center().y;
    let mut x = row.min.x + 16.0;
    for (glyph, hovered) in [(Glyph::Plus, false), (Glyph::Plus, true), (Glyph::Cross, false), (Glyph::Cross, true)] {
        glyph_button(&p, glyph, Pos2::new(x, cy), row_h, c, c.panel, hovered);
        x += button_size(row_h) + 6.0;
    }
    let lit = Rect::from_center_size(Pos2::new(x + 10.0, cy), Vec2::new(button_size(row_h) * 1.4, button_size(row_h)));
    paint_button_fill(&p, lit, c, c.panel, false, true);
    paint_glyph(&p, Glyph::Plus, lit.center(), row_h, c.text(true));
    x = lit.max.x + 12.0;
    let small = scaled(&font, SMALL);
    for level in [SUBTLE, ON] {
        let g = p.layout_no_wrap("+8 −3".into(), small.clone(), c.fg);
        let chip = Rect::from_min_size(Pos2::new(x, cy - 9.0), Vec2::new(g.size().x + 20.0, 18.0));
        p.rect_filled(chip, round(chip.height()), c.shade(c.panel, level));
        p.galley(chip.center() - g.size() / 2.0, g, c.fg);
        x = chip.max.x + 8.0;
    }
    let red = Color32::from_rgb(0xe0, 0x6c, 0x75);
    let badge_font = scaled(&font, BADGE);
    let g = p.layout_no_wrap("12".into(), badge_font.clone(), c.fg);
    let badge = Rect::from_center_size(Pos2::new(x + 12.0, cy), Vec2::new(g.size().x + 10.0, g.size().y + 2.0));
    p.rect_filled(badge, round(badge.height()), mix(c.panel, red, TINT));
    p.galley(badge.center() - g.size() / 2.0, g, c.fg);
    let letter = Rect::from_center_size(Pos2::new(badge.max.x + 20.0, cy), Vec2::splat(18.0));
    p.rect_filled(letter, RADIUS, mix(c.panel, red, WASH));
    p.text(letter.center(), Align2::CENTER_CENTER, "M", small.clone(), red);
    p.text(Pos2::new(letter.max.x + 12.0, cy), Align2::LEFT_CENTER, "dimmed", font.clone(), c.text(false));
    p.text(Pos2::new(letter.max.x + 70.0, cy), Align2::LEFT_CENTER, "faint", font.clone(), c.faint());

    // A popup with text buttons, and a chip.
    let popup = Rect::from_min_size(Pos2::new(full.min.x + 16.0, row.max.y + 16.0), Vec2::new(300.0, 70.0));
    let child = egui::UiBuilder::new().max_rect(popup);
    ui.scope_builder(child, |ui| {
        theme.frame().inner_margin(POPUP_PAD).show(ui, |ui| {
            ui.set_width(popup.width() - 22.0);
            ui.label(egui::RichText::new("fn gallery(ui: &mut Ui)").font(font.clone()).color(theme.fg));
            ui.label(egui::RichText::new("One of each piece").font(small.clone()).color(theme.dim_fg));
            let pc = Chrome { fg: theme.fg, ..*c };
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), egui::Sense::hover());
            let mut right = r.max.x;
            for (label, fill, color) in [
                ("Accept all", primary_fill(theme.accent, false), Color32::WHITE),
                ("Accept", text_button_fill(&pc, theme.bg, true), theme.fg),
                ("Reject", text_button_fill(&pc, theme.bg, false), theme.fg),
            ] {
                let g = ui.painter().layout_no_wrap(label.into(), small.clone(), color);
                let b = Rect::from_min_max(Pos2::new(right - g.size().x - 16.0, r.min.y), Pos2::new(right, r.max.y));
                ui.painter().rect_filled(b, RADIUS, fill);
                ui.painter().galley(b.center() - g.size() / 2.0, g, color);
                right = b.min.x - 6.0;
            }
        });
    });
    let chip = Rect::from_min_size(Pos2::new(popup.max.x + 24.0, popup.min.y + 20.0), Vec2::new(120.0, 24.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(chip), |ui| {
        chip_frame(theme).show(ui, |ui| ui.label(egui::RichText::new("recording @q").font(small.clone()).color(theme.fg)));
    });

    // The icons, one hovered and one lit, then "−" beside the "+".
    let icons = Rect::from_min_size(Pos2::new(full.min.x, popup.max.y + 16.0), Vec2::new(full.width(), row_h + 8.0));
    p.rect_filled(icons, 0.0, c.panel);
    let mut x = icons.min.x + 16.0;
    for (i, icon) in [Icon::Files, Icon::Branch, Icon::Check, Icon::Refresh, Icon::Undo, Icon::OpenFile, Icon::Sync, Icon::ChevronDown]
        .into_iter()
        .enumerate()
    {
        let (hovered, on) = (i == 1, i == 0);
        let button = Rect::from_center_size(Pos2::new(x, icons.center().y), Vec2::splat(button_size(row_h)));
        paint_button_fill(&p, button, c, c.panel, hovered, on);
        paint_icon(&p, icon, button.center(), icon_size(row_h), c.text(on || hovered));
        x += button_size(row_h) + 6.0;
    }
    for glyph in [Glyph::Plus, Glyph::Minus] {
        glyph_button(&p, glyph, Pos2::new(x, icons.center().y), row_h, c, c.panel, false);
        x += button_size(row_h) + 6.0;
    }
}

#[test]
fn chrome_gallery() {
    let mut results = egui_kittest::SnapshotResults::new();
    for (name, chrome, theme) in themes() {
        let mut harness = Harness::builder()
            .with_size(Vec2::new(540.0, 236.0))
            .with_pixels_per_point(2.0)
            .wgpu()
            .build_ui(move |ui| gallery(ui, &chrome, &theme));
        harness.run();
        harness.snapshot(format!("chrome_gallery_{name}"));
        results.extend_harness(&mut harness);
    }
    results.unwrap();
}

#[test]
fn egui_menus_take_the_popup_look() {
    let (_, _, theme) = themes()[0];
    let ctx = egui::Context::default();
    apply_to_egui(&ctx, &theme);
    let v = ctx.global_style().visuals.clone();
    assert_eq!(v.window_fill, theme.bg);
    assert_eq!(v.window_stroke.color, theme.border);
    assert_eq!(v.widgets.hovered.weak_bg_fill, theme.sel_bg);
    assert_eq!(v.menu_corner_radius, theme.radius());
}

#[test]
fn text_fields_share_one_edge() {
    for (_, chrome, _) in themes() {
        let color = |focused, hovered| field_stroke(&chrome, focused, hovered).color;
        assert_eq!(color(false, false), chrome.shade(chrome.bg, HOVER));
        assert_eq!(color(false, true), chrome.shade(chrome.bg, ON));
        // The keyboard wins over the pointer.
        assert_eq!(color(true, false), chrome.accent);
        assert_eq!(color(true, true), chrome.accent);
        assert_eq!(field_stroke(&chrome, false, false).width, HAIRLINE);
    }
}

/// The button of a split's header: beside, below, close; at rest and under the pointer.
#[test]
fn split_buttons() {
    let mut results = egui_kittest::SnapshotResults::new();
    for (name, chrome, _) in testing::themes() {
        let mut harness = egui_kittest::Harness::builder().with_size(Vec2::new(104.0, 72.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, 0.0, chrome.panel);
            for (row, hovered) in [false, true].into_iter().enumerate() {
                for (i, what) in [SplitButton::Right, SplitButton::Down, SplitButton::Close].into_iter().enumerate() {
                    let c = rect.min + Vec2::new(16.0 + 28.0 * i as f32, 13.0 + 27.0 * row as f32);
                    split_button(ui.painter(), what, c, 26.0, &chrome, chrome.panel, hovered);
                }
            }
        });
        harness.run();
        harness.snapshot(format!("split_buttons_{name}"));
        results.extend_harness(&mut harness);
    }
    results.unwrap();
}
