//! Eshvi: an editor with an engine of its own, and no Neovim (the `ed-*` crates).

mod app;
mod config;
mod design;
mod folders;
mod menu;
mod outside;
mod page;
mod preview;
mod setup;
mod splits;
mod text;
mod theme;

use std::path::PathBuf;

const USAGE: &str = "usage: eshvi [--version] [folder] [file ...]";

/// What the window opens with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opening {
    /// The window's folder; `None`: it has none of its own yet.
    pub folder: Option<PathBuf>,
    pub files: Vec<PathBuf>,
}

impl Opening {
    /// From the arguments, for a start in the folder `cwd`. A window that isn't started from a
    /// terminal is in `/` (or the home folder), which isn't a folder to work in.
    fn from_args(args: &[PathBuf], cwd: Option<PathBuf>, home: &std::path::Path) -> Result<Self, String> {
        let base = cwd.clone().unwrap_or_else(|| home.to_owned());
        let paths = args.iter().map(|a| base.join(a));
        let (mut folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.partition(|p| p.is_dir());
        if folders.len() > 1 {
            return Err(format!("eshvi: one folder at a time\n{USAGE}"));
        }
        let here = cwd.filter(|c| c.parent().is_some() && c != home);
        let real = |p: PathBuf| p.canonicalize().unwrap_or(p);
        Ok(Self { folder: folders.pop().or(here).map(real), files })
    }
}

impl Opening {
    /// With what it was opened with from the Finder.
    fn with(mut self, paths: Vec<PathBuf>) -> Self {
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| p.is_dir());
        self.folder = folders.into_iter().next().or(self.folder);
        self.files.extend(files);
        self
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // (Claude Code's hook, whatever else is there. It says nothing, and never fails.)
    if args.first().is_some_and(|a| a == "--agent-hook") {
        ui::agent_edits::hook_main();
        return Ok(());
    }
    match args.first().and_then(|a| a.to_str()) {
        Some("--version") => {
            println!("eshvi {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some(flag) if flag.starts_with('-') => {
            eprintln!("eshvi: unknown argument {flag}\n{USAGE}");
            std::process::exit(2);
        }
        _ => {}
    }
    env_logger::init();
    // (For language servers, and the compiler of grammars.)
    ui::login_path::adopt();
    let folders = folders::Folders::from_env().ok_or_else(|| anyhow::anyhow!("there is no home folder: HOME is not set"))?;
    let args: Vec<PathBuf> = args.into_iter().map(PathBuf::from).collect();
    let opening = Opening::from_args(&args, std::env::current_dir().ok(), folders.home()).unwrap_or_else(|why| {
        eprintln!("{why}");
        std::process::exit(2);
    });
    let options = eframe::NativeOptions {
        // (An empty icon: without one, eframe puts egui's in the Dock.)
        viewport: egui::ViewportBuilder::default()
            .with_title("Eshvi")
            .with_inner_size([1200.0, 800.0])
            .with_icon(egui::IconData::default())
            .with_drag_and_drop(true)
            // (The app paints the title bar, under the system's own buttons.)
            .with_fullsize_content_view(app::title::OURS)
            .with_titlebar_shown(!app::title::OURS)
            .with_title_shown(!app::title::OURS),
        ..Default::default()
    };
    let event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event().build()?;
    let outside = outside::Outside::default();
    outside.listen();
    let creator = move |cc: &eframe::CreationContext| -> Result<Box<dyn eframe::App>, _> { Ok(Box::new(app::App::new(&cc.egui_ctx, folders, opening, outside))) };
    let mut app = eframe::create_native("Eshvi", options, Box::new(creator), &event_loop);
    Ok(event_loop.run_app(&mut app)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_a_folder_and_files() {
        let home = std::env::temp_dir().join(format!("eshvi-args-{}", std::process::id()));
        std::fs::create_dir_all(home.join("work/src")).unwrap();
        let home = home.canonicalize().unwrap();
        let work = home.join("work");
        let of = |args: &[&str], cwd: &PathBuf| Opening::from_args(&args.iter().map(PathBuf::from).collect::<Vec<_>>(), Some(cwd.clone()), &home);
        assert_eq!(of(&[], &work), Ok(Opening { folder: Some(work.clone()), files: vec![] }));
        assert_eq!(of(&["src", "new.rs"], &work), Ok(Opening { folder: Some(work.join("src")), files: vec![work.join("new.rs")] }));
        assert_eq!(of(&["."], &home), Ok(Opening { folder: Some(home.clone()), files: vec![] }), "asked for by name");
        for nowhere in [&home, &PathBuf::from("/")] {
            assert_eq!(of(&[], nowhere), Ok(Opening::default()));
        }
        assert!(of(&["src", "."], &work).is_err());
        std::fs::remove_dir_all(home).unwrap();
    }
}
