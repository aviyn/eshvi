//! The window.

use egui::{Sense, Vec2};
use grid::Editor;
use ui::fonts::{self, FontSpec, GridFonts};
use ui::renderer::{rgb, EguiGridRenderer, GridRenderer, LayerStyle};

use crate::folders::InTheWay;
use crate::page::{self, Look};

pub struct App {
    editor: Editor,
    renderer: EguiGridRenderer,
    /// Fonts that egui hasn't loaded yet.
    fonts: Option<GridFonts>,
    /// The size of the grid that the page is on.
    size: (usize, usize),
    in_the_way: Option<InTheWay>,
}

impl App {
    pub fn new(ctx: &egui::Context, in_the_way: Option<InTheWay>) -> Self {
        let fonts = fonts::install(ctx, &FontSpec::default_with_size(14.0), None, None, None, None);
        Self { editor: page::editor(), renderer: EguiGridRenderer::new(fonts.clone()), fonts: Some(fonts), size: (0, 0), in_the_way }
    }

    fn lines(&self) -> Vec<(Look, String)> {
        let plain = |s: &str| (Look::Plain, s.to_owned());
        let mut lines = vec![(Look::Title, format!("Eshvi {}", env!("CARGO_PKG_VERSION"))), plain("")];
        let Some(found) = &self.in_the_way else {
            lines.push(plain("There is nothing to open here yet."));
            return lines;
        };
        lines.push(plain(&format!("{} still has the settings of Eshvi-n, which was called Eshvi before. Eshvi changes nothing there.", found.folder)));
        lines.push(plain(""));
        match &found.command {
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

    fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            if let Some(command) = self.in_the_way.as_ref().and_then(|f| f.command.clone()) {
                ctx.copy_text(command);
            }
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, rgb(self.editor.default_colors.bg));
        if let Some(fonts) = self.fonts.take_if(|f| f.is_live(&ctx)) {
            self.renderer.set_fonts(fonts, 0.0);
        }
        if self.fonts.is_some() {
            // (The next frame has them.)
            ctx.request_repaint();
            return;
        }
        self.renderer.begin_frame(&ctx, &self.editor);
        let m = self.renderer.metrics();
        let Vec2 { x, y } = rect.size();
        let size = (((x / m.width) as usize).max(1), ((y / m.height) as usize).max(1));
        if size != self.size {
            self.size = size;
            let lines = self.lines();
            page::fill(&mut self.editor, size.0, size.1, &lines);
        }
        self.renderer.paint_grid(ui.painter(), &self.editor, page::GRID, rect.min, LayerStyle::default());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.show(ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(found: Option<InTheWay>) -> egui_kittest::Harness<'static, Option<App>> {
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(700.0, 400.0)).build_ui_state(
            move |ui, app: &mut Option<App>| app.get_or_insert_with(|| App::new(ui.ctx(), found.clone())).show(ui),
            None,
        );
        h.run();
        h
    }

    fn text(h: &egui_kittest::Harness<'static, Option<App>>) -> String {
        let rows = h.state().as_ref().unwrap().editor.grid_text(page::GRID);
        rows.iter().map(|r| r.trim()).filter(|r| !r.is_empty()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn it_opens_empty() {
        let mut h = window(None);
        assert!(text(&h).ends_with("There is nothing to open here yet."), "{}", text(&h));
        h.set_size(Vec2::new(300.0, 200.0));
        h.run();
        assert!(text(&h).contains("nothing to open"), "it follows the window's size");
    }

    #[test]
    fn eshvi_ns_settings_are_said_and_the_command_can_be_copied() {
        let command = "/Applications/Eshvi-n.app/Contents/MacOS/eshvi-n --move-old-folders";
        let mut h = window(Some(InTheWay { folder: "~/.config/eshvi".into(), command: Some(command.into()) }));
        assert!(text(&h).contains("~/.config/eshvi still has the settings of Eshvi-n") && text(&h).contains(command), "{}", text(&h));
        h.input_mut().events.push(egui::Event::Copy);
        h.step();
        let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == command));
        assert!(copied);
    }

    #[test]
    fn without_eshvi_n_it_says_where_to_get_it() {
        let h = window(Some(InTheWay { folder: "~/.config/eshvi".into(), command: None }));
        assert!(text(&h).contains("install Eshvi-n from github.com/aviyn/eshvi/releases"), "{}", text(&h));
    }
}
