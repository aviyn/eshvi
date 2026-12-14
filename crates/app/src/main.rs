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
mod file_dialog;
mod focus;
mod fonts;
mod git;
mod host;
mod html;
mod icons;
mod images;
mod input;
mod launch_args;
mod links;
mod login_path;
mod lsp_popups;
mod markdown;
mod math;
mod mermaid;
mod menu;
mod messages;
mod open_windows;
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
    env_logger::init();
    login_path::adopt();

    let here = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let mut first = open_windows::Request {
        folder: here.clone(),
        nvim: "nvim".into(),
        nvim_args: vec![],
        font_size: None,
        size: open_windows::SIZE,
        pos: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--nvim" => first.nvim = args.next().unwrap_or_else(|| usage()),
            "--font-size" => first.font_size = Some(args.next().and_then(|s| s.parse().ok()).unwrap_or_else(|| usage())),
            "--geometry" => {
                let g = args.next().unwrap_or_else(|| usage());
                let (w, h) = g.split_once('x').unwrap_or_else(|| usage());
                first.size = [w.parse().unwrap_or_else(|_| usage()), h.parse().unwrap_or_else(|_| usage())];
            }
            "-h" | "--help" => usage(),
            "--" => {
                first.nvim_args.extend(args.by_ref());
            }
            _ => first.nvim_args.push(a),
        }
    }

    // A relative `--nvim` is from where Eshvi was started: made absolute, so it holds in a
    // window on another folder too.
    first.nvim = launch_args::absolute_program(&first.nvim, &here);

    // `eshvi <folder>`: the window is on that folder, as if run from there.
    if let Some(folder) = launch_args::folder_arg(&first.nvim_args).and_then(|f| f.canonicalize().ok()) {
        first = first.on_folder(folder);
    }
    host::run(first)
}

/// What every window's egui needs before its first frame.
fn prepare_egui(ctx: &egui::Context) {
    // Cmd/Ctrl +/- are for Neovim (and our own zoom), not egui's.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    // Images in Markdown previews (local files and https).
    egui_extras::install_image_loaders(ctx);
    // (After theirs, so asked first: an `<img width>` is drawn at its size.)
    ctx.add_image_loader(std::sync::Arc::new(preview::ImageSizer::default()));
    // (Ahead of its file loader: regular files of a sane size only.)
    ctx.add_bytes_loader(std::sync::Arc::new(preview::ImageFileGuard));
    // (After the guard, so first: it takes https and `[preview] web_images` switches it.)
    ctx.add_bytes_loader(std::sync::Arc::new(web_images::WebImageLoader::new()));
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
