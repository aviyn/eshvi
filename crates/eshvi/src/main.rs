//! Eshvi: an editor with an engine of its own, and no Neovim (the `ed-*` crates).

mod app;
mod config;
mod design;
mod folders;
mod menu;
mod page;
mod preview;
mod settings;
mod setup;
mod splits;
mod text;
mod theme;
mod windows;

use std::path::PathBuf;

use host::join::{self, Door, Joined, Listener, Message};
use host::last_windows::LastWindows;

use folders::Folders;
use windows::{Eshvi, Opening, USAGE};

fn main() -> anyhow::Result<()> {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // (Claude Code's hook, whatever else is there. It says nothing, and never fails.)
    if args.first().is_some_and(|a| a == "--agent-hook") {
        ui::agent_edits::hook_main();
        return Ok(());
    }
    // One that is on its own, and hears of no later start.
    let mut own = false;
    let mut for_terminals = false;
    match args.first().and_then(|a| a.to_str()) {
        Some("--version") => {
            println!("eshvi {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--new-instance") => own = true,
        Some(join::APP) => for_terminals = true,
        Some(flag) if flag.starts_with('-') => {
            eprintln!("eshvi: unknown argument {flag}\n{USAGE}");
            std::process::exit(2);
        }
        _ => {}
    }
    if own {
        args.remove(0);
    }
    env_logger::init();
    let folders = Folders::from_env().ok_or_else(|| anyhow::anyhow!("there is no home folder: HOME is not set"))?;
    if for_terminals {
        return app_for_terminals(folders);
    }
    let args: Vec<PathBuf> = args.into_iter().map(PathBuf::from).collect();
    let opening = Opening::from_args(&args, std::env::current_dir().ok(), folders.home()).unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(2);
    });
    let named = !args.is_empty();
    // Opened from the Finder or the Dock, not by a program (a terminal, or git for its editor).
    let from_finder = ui::login_path::from_finder(named);
    // (PATH is for language servers, and the compiler of grammars.)
    if !from_finder {
        ui::login_path::adopt();
    }
    let door = Door::default();
    // (While Eshvi-n's things are in the folders, nothing is written there: `App::Notice`.)
    own |= folders.eshvi_ns().is_some();
    // (Kept while Eshvi runs.)
    let _listener = if own { None } else { find_app(&folders, &opening, named, from_finder, &door) };
    if from_finder {
        ui::login_path::adopt();
    }
    let last = if own { None } else { last_windows(&folders) };
    // The windows of the last time, for a start that says nothing of which.
    host::run(Eshvi { folders }, opening, door, last, from_finder && !named)
}

/// Hand the window to the Eshvi that runs, and end with it; or be the one that later starts find.
/// From a terminal it is never this one: that would end with the terminal, and `git commit`
/// would wait for every window.
fn find_app(folders: &Folders, opening: &Opening, named: bool, from_finder: bool, door: &Door<Opening>) -> Option<Listener> {
    let (dir, name) = (folders.run(), join::identity(folders)?);
    let message = Message { request: opening.clone(), only_show: from_finder && !named };
    if from_finder {
        match join::join(&dir, &name, &message, false, door) {
            Joined::Done(status) => std::process::exit(status),
            Joined::Own(listener) => listener,
        }
    } else {
        // (If it can't be had, the window is this one's.)
        if let Some(status) = join::through_app(&dir, &name, &message, join::start_app) {
            std::process::exit(status);
        }
        None
    }
}

/// `eshvi --app`, which an `eshvi` in a terminal started (with its environment) and now asks for
/// its window.
fn app_for_terminals(folders: Folders) -> anyhow::Result<()> {
    let door = Door::<Opening>::default();
    let Some(name) = join::identity(&folders) else { return Ok(()) };
    let Some(_listener) = join::serve(&folders.run(), &name, &door) else { return Ok(()) };
    // (Not the folder it was started in: that may be removed, or on a disk to be ejected.)
    let _ = std::env::set_current_dir(folders.home());
    let last = last_windows(&folders);
    host::run(Eshvi { folders }, Opening::default(), door, last, false)
}

/// Where the open windows are noted (`[session] auto`).
fn last_windows(folders: &Folders) -> Option<LastWindows> {
    settings::Settings::of(&settings::Files::read(folders)).settings.config.session.auto.then(|| LastWindows::load_from(folders.windows()))
}
