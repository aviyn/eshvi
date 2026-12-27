//! Eshvi: an editor with an engine of its own, and no Neovim (the `ed-*` crates). For
//! now it opens a window and says what it found.

mod app;
mod folders;
mod page;
mod setup;
mod theme;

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
    let folders = folders::Folders::from_env().ok_or_else(|| anyhow::anyhow!("there is no home folder: HOME is not set"))?;
    let options = eframe::NativeOptions {
        // (An empty icon: without one, eframe puts egui's in the Dock.)
        viewport: egui::ViewportBuilder::default().with_title("Eshvi").with_inner_size([900.0, 600.0]).with_icon(egui::IconData::default()),
        ..Default::default()
    };
    eframe::run_native("Eshvi", options, Box::new(move |cc| Ok(Box::new(app::App::new(&cc.egui_ctx, &folders, folders.eshvi_ns()))))).map_err(|e| anyhow::anyhow!("{e}"))
}
