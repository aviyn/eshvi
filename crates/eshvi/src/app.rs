//! The window.

use std::sync::Arc;

use ed_syntax::Languages;
use egui::{Sense, Vec2};
use grid::Editor;
use ui::fonts::{self, FontSpec, GridFonts};
use ui::markdown::Rendered;
use ui::popup::PopupTheme;
use ui::renderer::{rgb, EguiGridRenderer, GridRenderer, LayerStyle};

use crate::folders::{Folders, InTheWay};
use crate::page::{self, Look};
use crate::setup::Setup;
use crate::theme::Colors;

pub struct App {
    editor: Editor,
    renderer: EguiGridRenderer,
    fonts: GridFonts,
    /// Whether egui has loaded the fonts.
    fonts_live: bool,
    /// The size of the grid that the page is on; `None`: it has to be written again.
    size: Option<(usize, usize)>,
    /// The row after the page's text.
    after: usize,
    in_the_way: Option<InTheWay>,
    /// `None` while Eshvi-n's things are in the way: nothing is read there, or written.
    setup: Option<Setup>,
    /// What a new user is shown: how to list languages.
    hint: Rendered,
    colors: Colors,
}

impl App {
    pub fn new(ctx: &egui::Context, folders: &Folders, in_the_way: Option<InTheWay>) -> Self {
        let fonts = fonts::install(ctx, &FontSpec::default_with_size(14.0), None, None, None, None);
        let languages = Arc::new(Languages::new(folders.grammars(), folders.languages()));
        let setup = in_the_way.is_none().then(|| Setup::start(folders.init_lua(), languages.clone(), false, repaint(ctx)));
        let hint = format!("```lua\n-- {}\ntreesitter.install({{ \"cpp\", \"bash\", \"markdown\" }})\n```", folders.show(&folders.init_lua()));
        Self {
            editor: page::editor(),
            renderer: EguiGridRenderer::new(fonts.clone()),
            fonts,
            fonts_live: false,
            size: None,
            after: 0,
            in_the_way,
            setup,
            hint: Rendered::new(&hint),
            colors: Colors(languages),
        }
    }

    fn lines(&self) -> Vec<(Look, String)> {
        let plain = |s: &str| (Look::Plain, s.to_owned());
        let mut lines = vec![(Look::Title, format!("Eshvi {}", env!("CARGO_PKG_VERSION"))), plain("")];
        let Some(found) = &self.in_the_way else {
            lines.push(plain("There is nothing to open here yet."));
            if let Some(setup) = &self.setup {
                lines.push(plain(""));
                lines.extend(setup.lines());
                if setup.asks_for_nothing() {
                    lines.push(plain("More languages get colors when you list them:"));
                }
            }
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
        if let Some(setup) = &mut self.setup {
            if setup.can_retry() && ctx.input(|i| i.key_pressed(egui::Key::R)) {
                setup.retry(repaint(&ctx));
                self.size = None;
            }
            if setup.hear() {
                self.size = None;
            }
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
            self.after = page::fill(&mut self.editor, size.0, size.1, &lines);
        }
        self.renderer.paint_grid(ui.painter(), &self.editor, page::GRID, rect.min, LayerStyle::default());
        if self.setup.as_ref().is_some_and(Setup::asks_for_nothing) {
            let theme = PopupTheme::from_editor(&self.editor);
            let at = rect.min + Vec2::new(page::LEFT as f32 * m.width, (self.after as f32 + 0.5) * m.height);
            egui::Area::new(egui::Id::unique("eshvi-hint")).fixed_pos(at).show(&ctx, |ui| {
                theme.frame().inner_margin(ui::style::POPUP_PAD).show(ui, |ui| self.hint.show(ui, Some(&self.colors), &self.fonts, theme.fg));
            });
        }
    }
}

/// Draws the window again, from any thread.
fn repaint(ctx: &egui::Context) -> impl Fn() + Send + Sync + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.show(ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window with the `init.lua` in a home folder of its own, once it is through with it.
    fn window_with(found: Option<InTheWay>, init: Option<&str>) -> egui_kittest::Harness<'static, Option<App>> {
        static HOMES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = HOMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("eshvi-app-{n}-{}", std::process::id()));
        let folders = Folders::under(&home);
        if let Some(init) = init {
            std::fs::create_dir_all(folders.init_lua().parent().unwrap()).unwrap();
            std::fs::write(folders.init_lua(), init).unwrap();
        }
        let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(700.0, 400.0)).build_ui_state(
            move |ui, app: &mut Option<App>| app.get_or_insert_with(|| App::new(ui.ctx(), &folders, found.clone())).show(ui),
            None,
        );
        h.run();
        for _ in 0..500 {
            if h.state().as_ref().unwrap().setup.as_ref().is_none_or(Setup::done) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            h.run();
        }
        h.run();
        let _ = std::fs::remove_dir_all(home);
        h
    }

    fn window(found: Option<InTheWay>) -> egui_kittest::Harness<'static, Option<App>> {
        window_with(found, None)
    }

    fn text(h: &egui_kittest::Harness<'static, Option<App>>) -> String {
        let rows = h.state().as_ref().unwrap().editor.grid_text(page::GRID);
        rows.iter().map(|r| r.trim()).filter(|r| !r.is_empty()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn it_opens_empty() {
        let mut h = window(None);
        assert!(text(&h).ends_with("There is nothing to open here yet. More languages get colors when you list them:"), "{}", text(&h));
        h.snapshot("empty_window");
        h.set_size(Vec2::new(300.0, 200.0));
        h.run();
        assert!(text(&h).contains("nothing to open"), "it follows the window's size");
    }

    #[test]
    fn the_listed_languages_are_said() {
        let h = window_with(None, Some("treesitter.install { 'rust', 'klingon' }"));
        assert!(text(&h).ends_with("klingon has no colors: Eshvi has no grammar of this name Ready: rust R tries again."), "{}", text(&h));
        let mut h = window_with(None, Some("treesitter.instal 'rust'"));
        assert!(text(&h).contains("init.lua:1: attempt to call a nil value (field 'instal') R tries again."), "{}", text(&h));
        // (The file is gone by now, so there is nothing wrong with it any more.)
        h.key_press(egui::Key::R);
        for _ in 0..100 {
            h.run();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(text(&h).ends_with("when you list them:"), "{}", text(&h));
    }

    /// While Eshvi-n's things are there, `init.lua` beside them isn't Eshvi's to read.
    #[test]
    fn nothing_is_read_while_eshvi_ns_things_are_there() {
        let h = window_with(Some(InTheWay { folder: "~/.config/eshvi".into(), command: None }), Some("treesitter.install 'klingon'"));
        assert!(h.state().as_ref().unwrap().setup.is_none() && !text(&h).contains("klingon"));
    }

    /// Code in a popup in languages that were just installed:
    /// `cargo test -p eshvi -- --ignored installed` writes the picture to the folder `$OUT`.
    #[test]
    #[ignore = "downloads and compiles grammars"]
    fn code_in_installed_languages_has_colors_in_a_popup() {
        let mut h = window_with(None, Some("treesitter.install { 'zig', 'systemverilog', 'typescript' }"));
        assert!(text(&h).ends_with("Ready: zig, systemverilog, typescript") || text(&h).contains("Ready: "), "{}", text(&h));
        let app = h.state_mut().as_mut().unwrap();
        let doc = "```zig\n// Adds up.\npub fn sum(items: []const u8) u32 {\n    var n: u32 = 0;\n    for (items) |i| n += i;\n    return n;\n}\n```\n\n---\n\n```systemverilog\nmodule counter #(parameter int W = 8) (input logic clk, output logic [W-1:0] q);\n  always_ff @(posedge clk) q <= q + 1'b1; // up\nendmodule\n```\n\n---\n\n```ts\nexport function map<T>(xs: T[], f: (x: T) => string): string[]\n```\n";
        let (fonts, theme) = (app.fonts.clone(), PopupTheme::from_editor(&app.editor));
        let colors = Colors(app.colors.0.clone());
        let mut shown = Rendered::new(doc);
        let ctx = h.ctx.clone();
        let mut picture = egui_kittest::Harness::builder().with_size(Vec2::new(760.0, 320.0)).build_ui(move |ui| {
            if !fonts.is_live(ui.ctx()) {
                ui.ctx().set_fonts(ctx.fonts(|f| f.definitions().clone()));
                return;
            }
            theme.frame().inner_margin(ui::style::POPUP_PAD).show(ui, |ui| shown.show(ui, Some(&colors), &fonts, theme.fg));
        });
        picture.run();
        if let Some(out) = std::env::var_os("OUT") {
            picture.render().unwrap().save(std::path::Path::new(&out).join("code_popup.png")).unwrap();
        }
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
