// Release builds on Windows are GUI apps: no console window beside them.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// (Shared with eshvi. Here, so they are `crate::fonts` and so on in the modules below.)
use ui::{cmdline, fonts, markdown, messages, popup, popupmenu, renderer, scrollbar, style, tty};

mod agent_edits;
mod agent_status;
mod app;
mod bookmarks;
mod changes;
mod changes_popup;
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
mod folders;
mod git;
mod host;
mod html;
mod icons;
mod input;
mod join;
mod last_windows;
mod launch_args;
mod links;
mod login_path;
mod lsp_popups;
mod math;
mod mermaid;
mod menu;
mod old_folders;
mod open_windows;
mod picker;
mod preview;
mod problems;
mod quit_confirm;
mod scm_view;
mod side_bar;
mod state_file;
#[cfg(test)]
mod style_check;
mod syntect_colors;
mod terminal_view;
mod trash_can;
mod tree_view;
mod web_images;

fn usage() -> ! {
    eprintln!("usage: eshvi-n [--nvim PATH] [--font-size N] [--geometry WxH] [--new-instance] [--] [folder | nvim args...]");
    std::process::exit(2);
}

fn main() -> anyhow::Result<()> {
    // Claude Code's hook: before anything else, and whatever else is on the command line (an
    // argument this program doesn't know opens a window). It prints nothing and exits 0.
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--agent-hook")) {
        agent_edits::hook_main();
        std::process::exit(0);
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(old_folders::FLAG)) {
        std::process::exit(old_folders::main());
    }
    env_logger::init();
    if std::env::args().nth(1).as_deref() == Some(join::APP) {
        return app_for_terminals();
    }
    login_path::go_home();

    let here = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let mut first = plain_request(here.clone());
    let mut own = debug::wants_screenshot();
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
            "--new-instance" => own = true,
            "-h" | "--help" => usage(),
            "--" => {
                first.nvim_args.extend(args.by_ref());
            }
            _ => first.nvim_args.push(a),
        }
    }

    // A relative `--nvim` is from where Eshvi-n was started: made absolute, so it holds in a
    // window on another folder too.
    first.nvim = launch_args::absolute_program(&first.nvim, &here);

    // `eshvi-n <folder>`: the window is on that folder, as if run from there.
    if let Some(folder) = launch_args::folder_arg(&first.nvim_args).and_then(|f| f.canonicalize().ok()) {
        first = first.on_folder(folder);
    } else {
        first.with_args = !first.nvim_args.is_empty();
    }

    let named = first.with_args || !first.nvim_args.is_empty();
    // Opened from the Finder or the Dock, not by a program (a terminal, or git for its editor).
    let from_finder = login_path::from_finder(named);
    if !from_finder {
        login_path::adopt();
    }

    let door = join::Door::default();
    // (Kept while Eshvi-n runs.)
    let _listener = match (join::run_dir(), join::identity()) {
        (Some(dir), Some(name)) if !own => {
            let message = join_message(&first, from_finder);
            if from_finder {
                match join::join(&dir, &name, &message, false, &door) {
                    join::Joined::Done(status) => std::process::exit(status),
                    join::Joined::Own(listener) => listener,
                }
            } else {
                // (If it can't be had, its window is this one's.)
                if let Some(status) = join::through_app(&dir, &name, &message, join::start_app) {
                    std::process::exit(status);
                }
                None
            }
        }
        _ => None,
    };
    if from_finder {
        login_path::adopt();
    }
    // The windows of the last time, for a start that says nothing of which.
    let again = from_finder && !named;
    host::run(first, door, if own { None } else { last_windows() }, again)
}

/// Where the open windows are noted (`[session] auto`).
fn last_windows() -> Option<last_windows::LastWindows> {
    config::load().0.session.auto.then(last_windows::LastWindows::load)?
}

/// `eshvi-n --app`, which an `eshvi-n` in a terminal started (with its environment) and now asks for
/// its window.
fn app_for_terminals() -> anyhow::Result<()> {
    let door = join::Door::default();
    let (Some(dir), Some(name)) = (join::run_dir(), join::identity()) else { return Ok(()) };
    let Some(_listener) = join::serve(&dir, &name, &door) else { return Ok(()) };
    // (Not the folder it was started in: that may be removed, or on a disk to be ejected.)
    let home = std::env::var_os("HOME").map_or_else(|| "/".into(), std::path::PathBuf::from);
    let _ = std::env::set_current_dir(&home);
    host::run(plain_request(home), door, last_windows(), false)
}

/// A window on `folder`, with nothing said about it.
fn plain_request(folder: std::path::PathBuf) -> open_windows::Request {
    open_windows::Request {
        folder,
        nvim: "nvim".into(),
        nvim_args: vec![],
        with_args: false,
        font_size: None,
        size: open_windows::SIZE,
        pos: None,
        fullscreen: false,
        env: None,
        session: None,
    }
}

/// What to ask of an Eshvi-n that runs already.
fn join_message(first: &open_windows::Request, from_finder: bool) -> join::Message {
    let named = first.with_args || !first.nvim_args.is_empty();
    // (From a terminal the folder it is in is meant, also the home folder.)
    let mut request = if first.with_args { first.clone() } else { first.clone().on_folder(first.folder.clone()) };
    // The Finder's environment is nothing to go by; a terminal's is (a virtualenv, say).
    request.env = (!from_finder).then(|| {
        let text = |v: std::ffi::OsString| v.into_string().ok();
        std::env::vars_os().filter_map(|(n, v)| Some((text(n)?, text(v)?))).collect()
    });
    join::Message { request, only_show: from_finder && !named }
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
    let mut decoder = png::Decoder::new(std::io::Cursor::new(include_bytes!("../../../assets/icon/eshvi-n-512.png")));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    (info.color_type == png::ColorType::Rgba).then(|| {
        rgba.truncate(info.buffer_size());
        egui::IconData { rgba, width: info.width, height: info.height }
    })
}
