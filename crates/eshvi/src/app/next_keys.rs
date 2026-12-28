//! The panel with what can be typed next, after a pause within a command.

use ed_proto::{keys, notation, Command, Key, NextKeys};
use egui::{Align2, Id, Order, Pos2, Rect, Sense, Vec2};
use ui::focus::Focus;
use ui::popup::{truncate_to_width, PopupTheme};
use ui::renderer::GridRenderer;

use super::Window;

/// Around the panel, and inside it.
const MARGIN: f32 = 8.0;
const PAD: f32 = 10.0;
/// Between a key and what it does, and between two columns.
const GAP: f32 = 10.0;
const BETWEEN: f32 = 28.0;
/// The room for what a key does, in the text's size: at most, and where there are many keys.
const LONGEST: f32 = 20.0;
const SHORTEST: f32 = 9.0;
/// How much of the text's height it takes at most.
const SHARE: f32 = 0.6;

/// Keys as one says them: `Space s`, `Ctrl-w`.
fn said(of: &str) -> String {
    let one = |key: &Key| match key {
        Key::Char(' ') => "Space".to_owned(),
        Key::Char(c) => c.to_string(),
        key => {
            let name = notation(std::slice::from_ref(key));
            name.trim_start_matches('<').trim_end_matches('>').replace("C-", "Ctrl-")
        }
    };
    keys(of).iter().map(one).collect::<Vec<_>>().join(" ")
}

impl Window {
    /// Above `bottom`. A click on a key types it.
    pub(super) fn show_next_keys(&mut self, ctx: &egui::Context, bottom: f32) {
        let hidden = self.picker.is_open() || self.focus != Focus::Editor || self.diff.is_some() || !self.questions.is_empty() || self.dialog.is_some();
        let Some(NextKeys { typed, keys }) = self.next_keys.as_ref().filter(|_| !hidden) else { return };
        let theme = PopupTheme::from_editor(&self.editor);
        let font = self.panel_font(false);
        let (mono, bold) = (egui::FontId::new(font.size, self.fonts.font_id(false, false).0.family), self.panel_font(true));
        let width_of = |text: &str, font: &egui::FontId| ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font.clone(), theme.fg).size().x);
        let mut rows: Vec<(String, String)> = keys.iter().map(|k| (said(&k.key), if k.more { format!("{}…", k.what) } else { k.what.clone() })).collect();
        let widest = |of: &dyn Fn(&(String, String)) -> f32| rows.iter().map(of).fold(0.0, f32::max);
        let key_width = widest(&|r| width_of(&r.0, &mono));
        let before = key_width + GAP;
        let row = (font.size * 1.6).round();
        let width = self.room.width() - 2.0 * MARGIN;
        let room = width - 2.0 * PAD;
        let (longest, shortest) = (before + widest(&|r| width_of(&r.1, &font)).min(LONGEST * font.size), before + SHORTEST * font.size);
        // As many columns as have room, or more of them that are narrower where it would be too
        // high.
        let fit = |column: f32| (((room + BETWEEN) / (column + BETWEEN)) as usize).max(1);
        let lines_in = |height: f32| ((height / row) as usize).max(2) - 1;
        let needed = rows.len().div_ceil(lines_in(self.room.height() * SHARE));
        let columns = fit(longest).max(needed.min(fit(shortest)));
        let column = longest.min((room - (columns - 1) as f32 * BETWEEN) / columns as f32);
        for (_, what) in &mut rows {
            *what = truncate_to_width(what, column - before, &|t| width_of(t, &font)).0;
        }
        // (In a very small window there isn't room for all.)
        let lines = rows.len().div_ceil(columns).min(lines_in(self.room.height() - 2.0 * (PAD + MARGIN)));
        let size = Vec2::new(width, (lines + 1) as f32 * row + 2.0 * PAD);
        // The cursor stays in sight.
        let cursor = self.frame.as_ref().map(|f| f.active).and_then(|view| {
            let (row, _) = self.shown.get(&view)?.shown.cursor?;
            Some(self.splits.get(view)?.text.min.y + row as f32 * self.renderer.metrics().height)
        });
        let low = bottom - MARGIN - size.y;
        let covered = cursor.is_some_and(|y| y + self.renderer.metrics().height > low);
        let min = Pos2::new(self.room.min.x + MARGIN, if covered && self.room.min.y + MARGIN + size.y < cursor.unwrap_or(0.0) { self.room.min.y + MARGIN } else { low });

        let mut clicked = None;
        egui::Area::new(Id::unique("eshvi-next-keys")).order(Order::Foreground).fixed_pos(min).constrain(false).show(ctx, |ui| {
            let (all, _) = ui.allocate_exact_size(size, Sense::click());
            let painter = ui.painter();
            painter.add(theme.shadow().as_shape(all, theme.radius()));
            painter.rect(all, theme.radius(), theme.bg, egui::Stroke::new(ui::style::HAIRLINE, theme.border), egui::StrokeKind::Inside);
            let inner = all.shrink(PAD);
            painter.text(Pos2::new(inner.min.x, inner.min.y + row / 2.0 - 2.0), Align2::LEFT_CENTER, if typed.is_empty() { "Keys".into() } else { said(typed) }, bold, theme.fg);
            for (i, ((key, what), next)) in rows.iter().zip(keys).enumerate().take(lines * columns) {
                let at = Pos2::new(inner.min.x + (i / lines) as f32 * (column + BETWEEN), inner.min.y + (1 + i % lines) as f32 * row);
                let rect = Rect::from_min_size(at, Vec2::new(column, row));
                let response = ui.interact(rect, Id::unique(("eshvi-next-key", i)), Sense::click());
                if response.hovered() {
                    painter.rect_filled(rect.expand2(Vec2::new(4.0, 0.0)), 4.0, theme.sel_bg);
                }
                if response.clicked() {
                    clicked = Some(next.key.clone());
                }
                let middle = rect.center().y;
                painter.text(Pos2::new(at.x + key_width, middle), Align2::RIGHT_CENTER, key, mono.clone(), theme.accent);
                painter.text(Pos2::new(at.x + key_width + GAP, middle), Align2::LEFT_CENTER, what, font.clone(), theme.fg);
            }
        });
        if let Some(key) = clicked {
            self.send(Command::Keys(key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::said;

    #[test]
    fn keys_as_one_says_them() {
        assert_eq!(["<Space>s", "<C-w>", "<lt>", "g~", "<Space>", "<Left>"].map(said), ["Space s", "Ctrl-w", "<", "g ~", "Space", "Left"]);
    }
}
