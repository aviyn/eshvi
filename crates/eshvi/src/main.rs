//! Eshvi: an editor with an engine of its own, and no Neovim (the `ed-*` crates).

mod app;
mod config;
mod design;
mod folders;
mod log_file;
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
    let folders = Folders::from_env().ok_or_else(|| anyhow::anyhow!("there is no home folder: HOME is not set"))?;
    // (While Eshvi-n's things are in the folders, nothing is written there: `App::Notice`.)
    let notice = folders.eshvi_ns().is_some();
    log_file::start((!notice).then(|| folders.log()));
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
    own |= notice;
    // (Kept while Eshvi runs.)
    let listener = if own { None } else { find_app(&folders, &opening, named, from_finder, &door) };
    let name = listener.as_ref().and_then(|_| join::identity(&folders));
    if from_finder {
        ui::login_path::adopt();
    }
    let last = if own { None } else { last_windows(&folders) };
    if !notice {
        watch(&folders);
    }
    // The windows of the last time, for a start that says nothing of which.
    host::run(Eshvi { folders, name }, opening, door, last, from_finder && !named)
}

/// Hand the window to the Eshvi that runs, and end with it; or be the one that later starts find.
/// From a terminal it is never this one: that would end with the terminal, and `git commit`
/// would wait for every window.
fn find_app(folders: &Folders, opening: &Opening, named: bool, from_finder: bool, door: &Door<Opening>) -> Option<Listener> {
    let (dir, name) = (folders.run(), join::identity(folders)?);
    // (With a folder, it is to be the window of that.)
    let window = std::env::var(join::WINDOW).ok().filter(|_| !from_finder && !folder_named()).and_then(|env| join::window_of(&env, &name));
    let message = Message { request: opening.clone(), only_show: from_finder && !named, window };
    if from_finder {
        match join::join(&dir, &name, &message, false, door) {
            Joined::Done(status) => std::process::exit(status),
            Joined::Own(listener) => listener,
        }
    } else {
        if window.is_some() && !opening.files.is_empty() {
            say_that_it_waits(opening.files.len());
        }
        // (If it can't be had, the window is this one's.)
        if let Some(status) = join::through_app(&dir, &name, &message, join::start_app) {
            std::process::exit(status);
        }
        None
    }
}

/// Whether an argument is a folder.
fn folder_named() -> bool {
    std::env::args_os().skip(1).any(|a| std::path::Path::new(&a).is_dir())
}

/// To someone who typed it in one of Eshvi's terminals (not git, which says so itself): their
/// shell doesn't come back at once.
fn say_that_it_waits(files: usize) {
    if join::typed() {
        let what = if files == 1 { "the file's tab is" } else { "the files' tabs are" };
        eprintln!("eshvi: waiting until {what} closed (Ctrl-C: don't wait)");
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
    if folders.eshvi_ns().is_none() {
        watch(&folders);
    }
    host::run(Eshvi { folders, name: Some(name) }, Opening::default(), door, last, false)
}

/// Note a crash for the next start, and say what the last one left.
fn watch(folders: &Folders) {
    log::info!("Eshvi {} runs", env!("CARGO_PKG_VERSION"));
    let crashes = guard::crash::watch(&folders.run()).unwrap_or_else(|e| {
        log::warn!("a crash can't be noted in {}: {e}", folders.run().display());
        Vec::new()
    });
    let languages = ed_syntax::Languages::new(folders.grammars(), folders.languages());
    for crash in crashes {
        log::error!("an earlier Eshvi didn't end as it should: {crash:?}");
        if let Some(what) = crashed(&crash, |language| languages.turn_off(language)) {
            guard::say(what);
        }
    }
}

/// What to say of a crash. `turn_off` turns the grammar of a language off, if that can be.
fn crashed(crash: &guard::crash::Crash, turn_off: impl Fn(&str) -> bool) -> Option<String> {
    // (One that was killed, or whose computer went off, is nothing to look for in the log. What
    // wasn't saved then is said by the engine.)
    crash.signal?;
    let at = crash.at.as_deref();
    let off = at.and_then(ed_syntax::crashed).filter(|l| turn_off(l));
    let place = at.map(|at| format!(", in {at}")).unwrap_or_default();
    let off = off.map(|l| format!(" It is off now: :TSInstall {l} turns it on again.")).unwrap_or_default();
    Some(format!("Eshvi closed unexpectedly the last time{place}.{off} :Log has what it wrote down."))
}

/// Where the open windows are noted (`[session] auto`).
fn last_windows(folders: &Folders) -> Option<LastWindows> {
    settings::Settings::of(&settings::Files::read(folders)).settings.config.session.auto.then(|| LastWindows::load_from(folders.windows()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use guard::crash::Crash;

    #[test]
    fn a_crash_is_said() {
        let of = |signal, at: Option<&str>, off: bool| crashed(&Crash { signal, at: at.map(str::to_owned) }, |_| off);
        assert_eq!(of(None, None, true), None, "it was killed");
        assert_eq!(of(Some(6), None, true).unwrap(), "Eshvi closed unexpectedly the last time. :Log has what it wrote down.");
        assert_eq!(
            of(Some(11), Some("the grammar of verilog"), true).unwrap(),
            "Eshvi closed unexpectedly the last time, in the grammar of verilog. It is off now: :TSInstall verilog turns it on again. :Log has what it wrote down."
        );
        assert_eq!(of(Some(11), Some("the grammar of rust"), false).unwrap(), "Eshvi closed unexpectedly the last time, in the grammar of rust. :Log has what it wrote down.");
    }
}
