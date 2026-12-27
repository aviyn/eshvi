//! Eshvi: an editor with an engine of its own, and no Neovim (PLAN: `ed-*` crates to come). For
//! now it opens a window and says what it found.

mod app;
mod folders;
mod page;

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version") => {
            println!("eshvi {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some(other) => {
            eprintln!("eshvi: unknown argument {other}\nusage: eshvi [--version]");
            std::process::exit(2);
        }
    }
    env_logger::init();
    let in_the_way = folders::Folders::from_env().and_then(|f| f.eshvi_ns());
    let options = eframe::NativeOptions {
        // (An empty icon: without one, eframe puts egui's in the Dock.)
        viewport: egui::ViewportBuilder::default().with_title("Eshvi").with_inner_size([900.0, 600.0]).with_icon(egui::IconData::default()),
        ..Default::default()
    };
    eframe::run_native("Eshvi", options, Box::new(|cc| Ok(Box::new(app::App::new(&cc.egui_ctx, in_the_way))))).map_err(|e| anyhow::anyhow!("{e}"))
}
