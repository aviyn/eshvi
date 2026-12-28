//! What a window of Eshvi-n is asked for with, and the crate `host` for it: several windows in
//! one app.

use std::path::{Path, PathBuf};

use host::last_windows::Place;
pub use host::open_windows::{beside, On, Task, SIZE};
use serde::{Deserialize, Serialize};

pub type Seat = host::open_windows::Seat<Request>;

/// A window to open.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub folder: PathBuf,
    pub nvim: String,
    pub nvim_args: Vec<String>,
    /// Neovim was given files or options: the window is for those, and not *the* window of its
    /// folder (it has no session either).
    pub with_args: bool,
    pub font_size: Option<f32>,
    pub size: [f32; 2],
    pub pos: Option<[f32; 2]>,
    pub fullscreen: bool,
    /// The environment of what runs in it, when it came from another `eshvi-n` (`join.rs`);
    /// `None`: this process's.
    pub env: Option<Vec<(String, String)>>,
    /// A named session of the folder to load instead of its automatic one.
    #[serde(default)]
    pub session: Option<String>,
}

impl Request {
    /// A variable of the environment of what runs in the window.
    pub fn var(&self, name: &str) -> Option<String> {
        match &self.env {
            Some(env) => env.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()),
            None => std::env::var(name).ok(),
        }
    }

    /// Load the named session of the folder (Neovim restores it instead of the automatic one).
    pub fn with_session(mut self, name: &str) -> Self {
        // (Vimscript's double-quoted string.)
        let quoted = name.replace('\\', "\\\\").replace('"', "\\\"");
        self.nvim_args.extend(["--cmd".into(), format!("let g:eshvi_session_name = \"{quoted}\"")]);
        self.session = Some(name.to_owned());
        self
    }
}

impl host::Request for Request {
    fn on(&self) -> On<'_> {
        if self.with_args { On::Files(&self.folder) } else { On::Folder(&self.folder) }
    }

    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    fn place(&self) -> Place {
        Place { size: self.size, pos: self.pos, fullscreen: self.fullscreen }
    }

    fn at(self, Place { size, pos, fullscreen }: Place) -> Self {
        Self { size, pos, fullscreen, ..self }
    }

    /// A window on a folder that was asked for by name. Neovim is told so
    /// (`g:eshvi_folder_given`): the home folder, given, isn't "started from the Dock", which
    /// restores the latest session of any folder.
    fn on_folder(self, folder: PathBuf) -> Self {
        // (One name for a folder, whatever link led there: an open one is found by it.)
        let folder = folder.canonicalize().unwrap_or(folder);
        Self { folder, nvim_args: vec!["--cmd".into(), "let g:eshvi_folder_given = 1".into()], with_args: false, session: None, ..self }
    }

    /// A window for `files`.
    fn on_files(self, files: &[PathBuf]) -> Self {
        let folder = files.first().and_then(|f| f.parent()).map_or(self.folder, Path::to_path_buf);
        let nvim_args = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
        Self { folder, nvim_args, with_args: true, ..self }
    }
}

/// The app, for `host::run`.
pub struct App;

/// A window's settings, as they are when it opens.
pub struct Ready {
    request: Request,
    config: crate::config::Config,
    config_error: Option<String>,
}

impl host::App for App {
    type Request = Request;
    type Ready = Ready;

    fn name(&self) -> &'static str {
        "Eshvi-n"
    }

    fn icon(&self) -> egui::IconData {
        crate::icon().unwrap_or_default()
    }

    fn ready(&self, request: Request) -> Ready {
        let (config, config_error) = crate::config::load();
        Ready { request, config, config_error }
    }

    fn dress(&self, viewport: egui::ViewportBuilder, ready: &Ready) -> egui::ViewportBuilder {
        if ready.config.window.titlebar().is_none() {
            return viewport;
        }
        // Content extends under a transparent title bar; the app paints its
        // own thin bar there and the traffic-light buttons stay.
        viewport.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)
    }

    fn window(&self, cc: &eframe::CreationContext<'_>, Ready { request, config, config_error }: Ready, seat: Seat) -> Box<dyn eframe::App> {
        crate::prepare_egui(&cc.egui_ctx);
        Box::new(crate::app::VimApp::new(cc, crate::app::Options { request, config, config_error }, seat))
    }

    fn menu(&self, ctx: &egui::Context, window: host::open_windows::No) -> Box<dyn FnMut(bool) -> bool> {
        let mut bar = crate::menu::MenuBar::new(ctx, window);
        Box::new(move |front| {
            if front {
                bar.keep_installed();
            }
            bar.poll().iter().any(|c| matches!(c, crate::menu::MenuCommand::Quit))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use host::{App as _, Request as _};

    fn request(folder: &str) -> Request {
        Request { folder: folder.into(), nvim: "nvim".into(), nvim_args: vec![], with_args: false, font_size: None, size: [800.0, 600.0], pos: None, fullscreen: false, env: None, session: None }
    }

    #[test]
    fn what_neovim_is_started_with() {
        let files = request("/a").on_files(&["/a/b c.txt".into(), "/a/d".into()]);
        assert_eq!((files.on(), &files.nvim_args[..]), (On::Files(Path::new("/a")), &["/a/b c.txt".to_owned(), "/a/d".to_owned()][..]));
        let new = request("/a").on_folder("/d".into()).with_session("a \"b\" c\\");
        assert_eq!((new.on(), new.session()), (On::Folder(Path::new("/d")), Some("a \"b\" c\\")));
        assert_eq!(&new.nvim_args[2..], ["--cmd", "let g:eshvi_session_name = \"a \\\"b\\\" c\\\\\""]);
    }

    #[test]
    fn a_window_has_the_environment_it_came_with() {
        let own = Request { env: Some(vec![("A".into(), "1".into())]), ..request("/a") };
        assert_eq!((own.var("A").as_deref(), own.var("PATH")), (Some("1"), None));
        assert_eq!(request("/a").var("PATH"), std::env::var("PATH").ok());
        assert_eq!(own.clone().on_folder("/b".into()).env, own.env, "a window opened from it too");
    }

    #[test]
    fn a_request_is_the_same_on_the_other_end() {
        let all = Request { env: Some(vec![("X".into(), "line\nbreak \"é\"".into())]), nvim_args: vec!["a b.txt".into()], with_args: true, session: Some("mine".into()), ..request("/a") };
        assert_eq!(serde_json::from_str::<Request>(&serde_json::to_string(&all).unwrap()).unwrap(), all);
    }

    #[test]
    fn the_app_has_an_icon() {
        assert!(App.icon().width > 0);
    }
}
