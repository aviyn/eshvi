//! What the window says while Eshvi-n's things are in Eshvi's folders.

use egui::{Sense, Vec2};
use grid::Editor;
use ui::fonts::{self, FontSpec, GridFonts};
use ui::renderer::{rgb, EguiGridRenderer, GridRenderer, LayerStyle};
use ui::style::Chrome;

use crate::folders::InTheWay;
use crate::page::{self, Look};

pub struct Notice {
    found: InTheWay,
    editor: Editor,
    renderer: EguiGridRenderer,
    fonts: GridFonts,
    fonts_live: bool,
    /// The size of the grid that the page is on.
    size: Option<(usize, usize)>,
}

impl Notice {
    pub fn new(ctx: &egui::Context, found: InTheWay) -> Self {
        let fonts = fonts::install(ctx, &FontSpec::default_with_size(14.0), None, None, None, None);
        Self { found, editor: page::editor(), renderer: EguiGridRenderer::new(fonts.clone()), fonts, fonts_live: false, size: None }
    }

    fn lines(&self) -> Vec<(Look, String)> {
        let plain = |s: &str| (Look::Plain, s.to_owned());
        let mut lines = vec![(Look::Title, format!("Eshvi {}", env!("CARGO_PKG_VERSION"))), plain("")];
        lines.push(plain(&format!("{} still has the settings of Eshvi-n, which was called Eshvi before. Eshvi changes nothing there.", self.found.folder)));
        lines.push(plain(""));
        match &self.found.command {
            Some(command) => {
                lines.push(plain("To move them, quit both apps and run this in a terminal:"));
                lines.push(plain(""));
                lines.push(plain(command));
                lines.push(plain(""));
                lines.push((Look::Faint, "⌘C copies the command.".into()));
            }
            None => lines.push(plain("To move them, install Eshvi-n from github.com/aviyn/eshvi/releases, open it and do what it says.")),
        }
        lines
    }

    pub fn show(&mut self, ui: &mut egui::Ui, os: Option<&eframe::Frame>) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            if let Some(command) = &self.found.command {
                ctx.copy_text(command.clone());
            }
        }
        if self.fonts_live {
            super::title::show(ui, os, &Chrome::from_editor(&self.editor), self.fonts.sidebar_font_id(false).family, "Eshvi", &[], None);
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, rgb(self.editor.default_colors.bg));
        if !self.fonts_live {
            if !self.fonts.is_live(&ctx) {
                // (The next frame has them.)
                ctx.request_repaint();
                return;
            }
            self.fonts_live = true;
            self.renderer.set_fonts(self.fonts.clone(), 0.0);
        }
        self.renderer.begin_frame(&ctx, &self.editor);
        let m = self.renderer.metrics();
        let Vec2 { x, y } = rect.size();
        let size = (((x / m.width) as usize).max(1), ((y / m.height) as usize).max(1));
        if self.size != Some(size) {
            self.size = Some(size);
            let lines = self.lines();
            page::fill(&mut self.editor, size.0, size.1, &lines);
        }
        self.renderer.paint_grid(ui.painter(), &self.editor, page::GRID, rect.min, LayerStyle::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(command: Option<&str>) -> egui_kittest::Harness<'static, Option<Notice>> {
        let found = InTheWay { folder: "~/.config/eshvi".into(), command: command.map(str::to_owned) };
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(700.0, 400.0)).build_ui_state(
            move |ui, notice: &mut Option<Notice>| notice.get_or_insert_with(|| Notice::new(ui.ctx(), found.clone())).show(ui, None),
            None,
        );
        h.run();
        h
    }

    fn text(h: &egui_kittest::Harness<'static, Option<Notice>>) -> String {
        let rows = h.state().as_ref().unwrap().editor.grid_text(page::GRID);
        rows.iter().map(|r| r.trim()).filter(|r| !r.is_empty()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn eshvi_ns_settings_are_said_and_the_command_can_be_copied() {
        let command = "/Applications/Eshvi-n.app/Contents/MacOS/eshvi-n --move-old-folders";
        let mut h = window(Some(command));
        assert!(text(&h).contains("~/.config/eshvi still has the settings of Eshvi-n") && text(&h).contains(command), "{}", text(&h));
        h.set_size(Vec2::new(300.0, 300.0));
        h.run();
        assert!(text(&h).contains("changes nothing there"), "it follows the window's size: {}", text(&h));
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == command));
        assert!(copied);
    }

    #[test]
    fn without_eshvi_n_it_says_where_to_get_it() {
        assert!(text(&window(None)).contains("install Eshvi-n from github.com/aviyn/eshvi/releases"));
    }
}
