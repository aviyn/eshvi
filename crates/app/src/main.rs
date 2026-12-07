// Release builds on Windows are GUI apps: no console window beside them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agent_status;
mod app;
mod bookmarks;
mod changes;
mod changes_popup;
mod cmdline;
mod config;
mod debug;
mod decorations;
mod diff_view;
mod doc_access;
mod explorer;
mod explorer_view;
mod file_clipboard;
mod focus;
mod fonts;
mod git;
mod html;
mod icons;
mod images;
mod input;
mod links;
mod login_path;
mod lsp_popups;
mod markdown;
mod math;
mod mermaid;
mod menu;
mod messages;
mod new_window;
mod picker;
mod popup;
mod popupmenu;
mod preview;
mod problems;
mod quit_confirm;
mod renderer;
mod scm_view;
mod scrollbar;
mod side_bar;
mod state_file;
mod style;
mod terminal_view;
mod trash_can;
mod tree_view;
mod tty;
mod web_images;

fn usage() -> ! {
    eprintln!("usage: eshvi [--nvim PATH] [--font-size N] [--geometry WxH] [--] [folder | nvim args...]");
    std::process::exit(2);
}

fn main() -> anyhow::Result<()> {
    let (launch_pos, activate) = new_window::take_launch_env();
    env_logger::init();
    login_path::adopt();

    let (config, config_error) = config::load();
    let mut opts = app::Options { nvim: "nvim".into(), nvim_args: vec![], font_size: None, config, config_error };
    let mut size = [1100.0_f32, 720.0];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--nvim" => opts.nvim = args.next().unwrap_or_else(|| usage()),
            "--font-size" => opts.font_size = Some(args.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage())),
            "--geometry" => {
                let g = args.next().unwrap_or_else(|| usage());
                let (w, h) = g.split_once('x').unwrap_or_else(|| usage());
                size = [w.parse().unwrap_or_else(|_| usage()), h.parse().unwrap_or_else(|_| usage())];
            }
            "-h" | "--help" => usage(),
            "--" => {
                opts.nvim_args.extend(args.by_ref());
            }
            _ => opts.nvim_args.push(a),
        }
    }

    // A relative `--nvim` is from where Eshvi was started: made absolute before the
    // folder argument moves it, so it holds there and in New Window's, which start
    // elsewhere too.
    if let Ok(here) = std::env::current_dir() {
        opts.nvim = new_window::absolute_program(&opts.nvim, &here);
    }

    // `eshvi <folder>`: start there, as if run from there. Neovim is told it was asked
    // for (`g:eshvi_folder_given`): the home folder, given, isn't "started from the
    // Dock", which restores the latest session of any folder.
    if let Some(folder) = new_window::folder_arg(&opts.nvim_args) {
        if std::env::set_current_dir(&folder).is_ok() {
            opts.nvim_args = vec!["--cmd".into(), "let g:eshvi_folder_given = 1".into()];
        }
    }

    let mut viewport = egui::ViewportBuilder::default().with_title("Eshvi").with_inner_size(size);
    if let Some(icon) = icon() {
        viewport = viewport.with_icon(icon);
    }
    if let Some(pos) = launch_pos {
        viewport = viewport.with_position(pos);
    }
    if opts.config.window.titlebar().is_some() {
        // Content extends under a transparent title bar; the app paints its
        // own thin bar there and the traffic-light buttons stay.
        viewport = viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false);
    }
    let native = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "eshvi",
        native,
        Box::new(|cc| {
            // Cmd/Ctrl +/- are for Neovim (and our own zoom), not egui's.
            new_window::activate_if_asked(activate);
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            // Images in Markdown previews (local files and https).
            egui_extras::install_image_loaders(&cc.egui_ctx);
            // (After theirs, so asked first: an `<img width>` is drawn at its size.)
            cc.egui_ctx.add_image_loader(std::sync::Arc::new(preview::ImageSizer::default()));
            // (Ahead of its file loader: regular files of a sane size only.)
            cc.egui_ctx.add_bytes_loader(std::sync::Arc::new(preview::ImageFileGuard));
            // (After the guard, so first: it takes https and `[preview] web_images` switches it.)
            cc.egui_ctx.add_bytes_loader(std::sync::Arc::new(web_images::WebImageLoader::new()));
            Ok(Box::new(app::VimApp::new(cc, opts)?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

/// The app icon (the window's, and the Dock's when not run from a bundle):
/// a porthole onto a prompt and cursor. `assets/icon` has the
/// SVG it is drawn from and the `.icns` for an app bundle.
pub fn icon() -> Option<egui::IconData> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!("../../../assets/icon/eshvi-512.png")));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    (info.color_type == png::ColorType::Rgba).then(|| {
        rgba.truncate(info.buffer_size());
        egui::IconData { rgba, width: info.width, height: info.height }
    })
}
