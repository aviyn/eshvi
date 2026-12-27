//! The window: what the engine says is on it, and what the user does goes to the engine.

mod dialogs;
mod editing;
mod help;
mod input;
mod notice;
mod panels;
pub mod title;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ed_engine::{Cells, Clipboard, Engine, Start, System};
use ed_proto::{Command, Do, Event, FileId, Frame, Keymap, Mode, Tab, Unsaved, ViewFrame, ViewId};
use ed_syntax::Languages;
use egui::{Rect, Vec2};
use grid::{ChunkStyle, Cmdline, Editor, StyledChunk};
use ui::blink::Blink;
use ui::decorations::{Decorations, Problems};
use ui::explorer_view::ExplorerView;
use ui::file_dialog::{FileDialog, Purpose};
use ui::fonts::{self, GridFonts};
use ui::icons::IconTextures;
use ui::input::KeyTranslator;
use ui::messages::MessageView;
use ui::picker::PickerView;
use ui::popup::PopupTheme;
use ui::renderer::{rgb, EguiGridRenderer, GridRenderer};
use ui::scrollbar::Scrollbars;
use ui::style::{self, Chrome};

use crate::config::Config;
use crate::folders::Folders;
use crate::menu::{Act, ItemState, MenuBar};
use crate::preview::Previews;
use crate::setup::{News, Setup};
use crate::splits::Splits;
use crate::text::{self, Inks, Lit, Shown};
use crate::theme::{Colors, Theme};
use crate::Opening;

pub enum App {
    /// Eshvi-n's things are in the way: nothing is read there, or written.
    Notice(Box<notice::Notice>),
    Window(Box<Window>),
}

impl App {
    pub fn new(ctx: &egui::Context, folders: Folders, opening: Opening) -> Self {
        match folders.eshvi_ns() {
            Some(found) => App::Notice(Box::new(notice::Notice::new(ctx, found))),
            None => {
                let mut window = Window::new(ctx, folders, opening, Box::new(System::default()));
                window.menu = Some(MenuBar::new(ctx));
                App::Window(Box::new(window))
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match self {
            App::Notice(notice) => {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| notice.show(ui, Some(frame)));
            }
            App::Window(window) => window.show(ui, Some(frame)),
        }
    }
}

/// The widths and size that the status bar's numbers had, for which file.
type Held = (Option<FileId>, [f32; 2]);

pub struct Window {
    engine: Engine,
    folders: Folders,
    /// The window's folder, if it has one.
    folder: Option<PathBuf>,
    languages: Arc<Languages>,
    setup: Setup,
    previews: Previews,
    menu: Option<MenuBar>,

    config: Config,
    theme: Arc<Theme>,
    fonts: GridFonts,
    /// Installed, and usable once egui has loaded them.
    pending_fonts: Option<GridFonts>,
    /// Points more or less than the config's size.
    zoom: f32,

    // What the engine said last.
    frame: Option<Frame>,
    tabs: Vec<Tab>,

    // The text.
    editor: Editor,
    renderer: EguiGridRenderer,
    inks: Inks,
    /// The grids are to be filled again.
    stale: bool,
    /// The split whose line numbers the mouse is on.
    on_gutter: Option<ViewId>,
    /// The line that the mouse is on, from when it moves until something is typed.
    pointed: Option<(ViewId, u32)>,
    pointing: bool,
    splits: Splits,
    /// Where the splits are.
    room: Rect,
    shown: HashMap<ViewId, OnGrid>,
    /// The rows and columns that the engine was told of.
    sizes: HashMap<ViewId, (u32, u32)>,
    scroll_clock: Option<Instant>,
    /// When the mouse last scrolled.
    scrolled: Option<Instant>,
    blink: Blink,
    scrollbars: Scrollbars,

    // The mouse and the keys.
    drag: Option<editing::Drag>,
    clicks: input::Clicks,
    wheel: Option<(ViewId, Vec2)>,
    keys: KeyTranslator,
    /// The window has the keyboard.
    focused: bool,

    // What is around the text.
    messages: MessageView,
    explorer: ExplorerView,
    /// The files with problems, in the explorer.
    decos: Decorations,
    help: help::Help,
    icons: IconTextures,
    held: Held,
    picker: PickerView,
    pickers: i64,
    /// The open files that the picker was given.
    offered: Vec<PathBuf>,
    egui_theme: Option<PopupTheme>,
    title: String,

    // Questions.
    dialog: Option<FileDialog>,
    /// To be shown at the end of this frame.
    wanted: Option<Purpose>,
    questions: VecDeque<dialogs::Question>,
    saving: Option<dialogs::Saving>,
    /// The engine is through, so the window can close.
    leaving: bool,
}

/// A split's text as it is on its grid.
struct OnGrid {
    file: FileId,
    size: (usize, usize),
    lit: Lit,
    shown: Shown,
}

/// The grid of a split. (1 is the page's.)
fn grid_of(view: ViewId) -> u64 {
    u64::from(view.0) + 2
}

/// Draws the window again, from any thread.
fn repaint(ctx: &egui::Context) -> impl Fn() + Send + Sync + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

impl Window {
    pub fn new(ctx: &egui::Context, folders: Folders, opening: Opening, clipboard: Box<dyn Clipboard>) -> Self {
        let (config, wrong) = Config::load(&folders.config_toml());
        let (theme, no_theme) = load_theme(&folders, &config);
        let languages = Arc::new(Languages::new(folders.grammars(), folders.languages()));
        let engine = Engine::start(Start {
            folder: opening.folder.clone().unwrap_or_else(|| folders.home().to_owned()),
            recovery: folders.recovery(),
            logs: folders.logs(),
            shipped: crate::config::PLUGINS,
            plugins: folders.plugins(),
            macros: folders.macros(),
            clipboard,
            layout: Box::new(Cells),
            languages: languages.clone(),
            wake: Box::new(repaint(ctx)),
        });
        let setup = Setup::new(folders.init_lua(), folders.home().to_owned(), languages.clone(), repaint(ctx));
        setup.run();
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let fonts = install_fonts(ctx, &config, 0.0);
        let mut explorer = ExplorerView::new(config.explorer.visible && opening.folder.is_some(), config.explorer.show_ignored, 13.0);
        explorer.nesting = config.explorer.nesting;
        (explorer.outline_enabled, explorer.windows) = (false, false);
        let (bookmarks, note) = ui::bookmarks::Bookmarks::load_from(folders.bookmarks());
        explorer.bookmarks = bookmarks;
        let mut editor = Editor::new();
        editor.modes = text::cursor_shapes();
        editor.cursor_style_enabled = true;
        let mut window = Self {
            engine,
            previews: Previews::new(languages.clone(), repaint(ctx)),
            languages,
            setup,
            menu: None,
            renderer: EguiGridRenderer::new(fonts.clone()),
            pending_fonts: Some(fonts.clone()),
            fonts,
            zoom: 0.0,
            frame: None,
            tabs: Vec::new(),
            editor,
            inks: Inks::new(),
            stale: true,
            on_gutter: None,
            pointed: None,
            pointing: false,
            splits: Splits::default(),
            room: Rect::ZERO,
            shown: HashMap::new(),
            sizes: HashMap::new(),
            scroll_clock: None,
            scrolled: None,
            blink: Blink::new(config.cursor_blink),
            scrollbars: Scrollbars::new(config.scrollbar),
            drag: None,
            clicks: input::Clicks::default(),
            wheel: None,
            keys: KeyTranslator::default(),
            focused: true,
            messages: MessageView::default(),
            explorer,
            decos: Decorations::default(),
            help: help::Help::default(),
            icons: IconTextures::default(),
            held: (None, [0.0; 2]),
            picker: PickerView::default(),
            pickers: 0,
            offered: Vec::new(),
            egui_theme: None,
            title: String::new(),
            dialog: None,
            wanted: None,
            questions: VecDeque::new(),
            saving: None,
            leaving: false,
            folder: None,
            theme: Arc::new(theme),
            config,
            folders,
        };
        window.keys.alt_is_meta = window.config.alt_is_meta;
        window.apply_theme();
        window.size_panels();
        [wrong, no_theme, note].into_iter().flatten().for_each(|w| window.complain(&w));
        if let Some(folder) = opening.folder {
            window.show_folder(ctx, folder);
        }
        for path in opening.files {
            window.send(Command::Open { path, at: None, beside: None });
        }
        window
    }

    fn send(&self, command: Command) {
        self.engine.send(command);
    }

    fn complain(&mut self, text: &str) {
        self.editor.push_message("emsg", text);
    }

    // What the user chose.

    fn apply_theme(&mut self) {
        self.theme.apply(&mut self.editor);
        // (The ids stay those of the styles they were given to.)
        self.stale = true;
        let cursor = self.editor.hl_groups.get("Cursor").copied().unwrap_or(0);
        self.editor.modes.iter_mut().for_each(|m| m.attr_id = cursor);
    }

    /// The panels' text, by the config and the zoom.
    fn size_panels(&mut self) {
        let base = self.config.font().size;
        let factor = (base + self.zoom).max(1.0) / base;
        let size = fonts::explorer_base_size(self.config.explorer.font_size, self.config.ui_font().as_ref());
        self.explorer.font_size = (size * factor).clamp(6.0, 40.0);
    }

    fn set_zoom(&mut self, ctx: &egui::Context, zoom: f32) {
        let base = self.config.font().size;
        let size = (base + zoom).clamp(6.0, 72.0);
        self.zoom = size - base;
        self.fonts = self.fonts.with_size(size);
        if let Some(pending) = &mut self.pending_fonts {
            *pending = pending.with_size(size);
        }
        self.renderer.set_fonts(self.fonts.clone(), 0.0);
        set_text_sizes(ctx, self.fonts.ui_size);
        self.size_panels();
    }

    /// Read `config.toml` and the theme again, and take over what is different.
    fn read_config(&mut self, ctx: &egui::Context) {
        let (config, wrong) = Config::load(&self.folders.config_toml());
        if let Some(wrong) = wrong {
            // (What there was stays.)
            return self.complain(&wrong);
        }
        let (theme, wrong) = load_theme(&self.folders, &config);
        match wrong {
            Some(wrong) => self.complain(&wrong),
            None if theme != *self.theme => {
                self.theme = Arc::new(theme);
                self.apply_theme();
            }
            None => {}
        }
        if config == self.config {
            return;
        }
        let old = std::mem::replace(&mut self.config, config);
        self.keys.alt_is_meta = self.config.alt_is_meta;
        self.blink.enabled = self.config.cursor_blink;
        self.scrollbars.mode = self.config.scrollbar;
        self.explorer.set_filters(self.config.explorer.show_ignored, self.config.explorer.nesting);
        if (&old.font, &old.ui_font) != (&self.config.font, &self.config.ui_font) {
            self.pending_fonts = Some(install_fonts(ctx, &self.config, self.zoom));
        }
        self.size_panels();
    }

    fn open_settings(&mut self) {
        match self.folders.make_settings() {
            Ok(()) => self.send(Command::Open { path: self.folders.config_toml(), at: None, beside: None }),
            Err(e) => self.complain(&format!("The settings can't be made: {e}")),
        }
    }

    // What the engine and the others say.

    fn hear(&mut self, ctx: &egui::Context) {
        for event in self.engine.events() {
            self.event(ctx, event);
        }
        for news in self.setup.hear() {
            match news {
                News::Init { set, keymaps, servers, disabled } => {
                    self.configure(set, keymaps);
                    self.send(Command::Plugins { disabled });
                    self.send(Command::Servers(servers));
                }
                News::Languages => self.send(Command::LanguagesChanged),
                News::Wrong(what) => self.complain(&what),
                News::Note(what) => self.editor.push_message("echo", &what),
            }
        }
        self.setup.opened(self.tabs.iter().filter_map(|t| t.language.as_deref()));
        for answer in self.previews.answers() {
            self.picker.set_preview(answer);
        }
        self.explorer.poll(ctx);
    }

    fn configure(&self, set: Vec<String>, keymaps: Vec<Keymap>) {
        self.send(Command::Configure { set, keymaps });
    }

    fn event(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::Frame(frame) => {
                self.frame = Some(frame);
                self.stale = true;
            }
            Event::Tabs(tabs) => self.tabs = tabs,
            Event::CommandLine(line) => {
                let chunk = |text| vec![StyledChunk { style: ChunkStyle::Id(0), text }];
                let line = line.map(|l| Cmdline {
                    content: chunk(l.text),
                    pos: l.cursor as usize,
                    firstc: l.sign.to_string(),
                    prompt: String::new(),
                    indent: 0,
                    level: 1,
                    special: None,
                });
                self.editor.cmdline = line.into_iter().collect();
            }
            Event::Message { text, .. } if text.is_empty() => drop(self.editor.messages.pop()),
            Event::Message { error, text } => {
                if error {
                    // (Whatever it is, what was to be closed after saving stays open.)
                    self.saving = None;
                }
                let kind = if error {
                    "emsg"
                } else if text.contains('\n') {
                    "list_cmd"
                } else {
                    "echo"
                };
                self.editor.push_message(kind, &text);
            }
            Event::Saved(path) => self.saved(ctx, &path),
            Event::Unsaved { files, closing } => self.ask(dialogs::Question::Unsaved { files, closing }),
            Event::RecoveryFound { file, name, time, changed } => self.ask(dialogs::Question::Recover { file, name, time, changed }),
            Event::Languages { what, names } => self.setup.languages(what, names),
            Event::PickFiles => self.pick_files(ctx),
            Event::ConfigReload => {
                self.editor.push_message("echo", "The settings and plugins were read again");
                self.setup.run();
                self.read_config(ctx);
            }
            Event::MacroExists { from, to } => self.ask(dialogs::Question::Macro { from, to }),
            Event::Pick(picker) => self.pick(ctx, picker),
            Event::PickerItems { id, items } => self.found(id, items),
            Event::Popup(popup) => self.help.set_popup(popup),
            Event::Signatures(signatures) => self.help.set_signatures(signatures),
            Event::Completion(completion) => self.help.set_completion(completion),
            Event::Problems(files) => {
                self.help.counts = true;
                self.decos.set_problems(files.into_iter().map(|p| (p.path, Problems { errors: p.errors, warnings: p.warnings })));
            }
            Event::Progress(progress) => self.help.progress = progress,
            Event::Exited => {
                self.leaving = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn saved(&mut self, ctx: &egui::Context, path: &Path) {
        let is = |p: PathBuf| p == path || p.canonicalize().is_ok_and(|p| path.canonicalize().is_ok_and(|q| p == q));
        if is(self.folders.init_lua()) || path.starts_with(self.folders.plugins()) {
            self.setup.run();
        } else if is(self.folders.config_toml()) || path.starts_with(self.folders.themes()) {
            self.read_config(ctx);
        } else if let Ok(query) = path.strip_prefix(self.folders.languages()) {
            // (`<name>/highlights.scm`)
            let name = query.parent().and_then(Path::to_str).filter(|n| !n.is_empty());
            name.into_iter().for_each(|n| self.setup.queries_changed(n));
        }
        self.saved_one();
    }

    // Where things are.

    fn active(&self) -> Option<&ViewFrame> {
        let frame = self.frame.as_ref()?;
        frame.views.iter().find(|v| v.view == frame.active)
    }

    fn tab(&self, file: FileId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.file == file)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tab(self.active()?.file)
    }

    fn mode(&self) -> Mode {
        self.frame.as_ref().map_or(Mode::Normal, |f| f.mode)
    }

    /// The window's folder is `dir` from now on.
    fn show_folder(&mut self, ctx: &egui::Context, dir: PathBuf) {
        let dir = dir.canonicalize().unwrap_or(dir);
        if !dir.is_dir() {
            return self.complain(&format!("Not a folder: {}", dir.display()));
        }
        self.explorer.set_folder(dir.clone(), false, Some(dir.clone()), ctx);
        self.folder = Some(dir);
        self.tell_folders();
    }

    fn tell_folders(&self) {
        let others = self.explorer.folders().into_iter().map(|(_, dir)| dir).filter(|d| Some(d) != self.folder.as_ref());
        // (Without a folder of its own, the engine stays where it started.)
        let own = self.folder.clone().unwrap_or_else(|| self.folders.home().to_owned());
        self.send(Command::Workspace(std::iter::once(own).chain(others).collect()));
    }

    fn act(&mut self, ctx: &egui::Context, act: Act) {
        // (As any key does.)
        self.messages.on_input(&mut self.editor);
        let doing = |what| Command::Do(what);
        match act {
            Act::New => self.send(doing(Do::New)),
            Act::Open => self.wanted = Some(Purpose::OpenFile),
            Act::OpenFolder => self.wanted = Some(Purpose::OpenFolder),
            Act::AddFolder => self.wanted = Some(Purpose::AddFolder),
            // (A file without a name gets one first.)
            Act::Save if self.active_tab().is_some_and(|t| t.path.is_none()) => self.wanted = Some(Purpose::SaveAs),
            Act::Save => self.send(doing(Do::Save)),
            Act::SaveAs => self.wanted = Some(Purpose::SaveAs),
            Act::SaveAll => self.send(doing(Do::SaveAll)),
            Act::Close => self.close_editor(),
            Act::Undo => self.send(doing(Do::Undo)),
            Act::Redo => self.send(doing(Do::Redo)),
            Act::Cut => self.send(doing(Do::Cut)),
            Act::Copy => self.send(doing(Do::Copy)),
            Act::Paste => {
                if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                    self.send(Command::Paste(text));
                }
            }
            Act::SelectAll => self.send(doing(Do::SelectAll)),
            Act::Find => self.send(doing(Do::Find)),
            Act::FindNext => self.send(doing(Do::FindNext)),
            Act::FindPrevious => self.send(doing(Do::FindPrevious)),
            Act::SideBar => {
                self.explorer.visible = !self.explorer.visible;
                self.explorer.focused &= self.explorer.visible;
            }
            Act::Explorer => (self.explorer.visible, self.explorer.focused) = (true, true),
            Act::ZoomIn => self.set_zoom(ctx, self.zoom + 1.0),
            Act::ZoomOut => self.set_zoom(ctx, self.zoom - 1.0),
            Act::ActualSize => self.set_zoom(ctx, 0.0),
            Act::GoToFile => self.pick_files(ctx),
            Act::Definition => self.send(doing(Do::Definition)),
            Act::References => self.send(doing(Do::References)),
            Act::Symbols => self.send(doing(Do::Symbols)),
            Act::ProjectSymbols => self.send(doing(Do::ProjectSymbols)),
            Act::Problems => self.send(doing(Do::Problems)),
            Act::NextProblem => self.send(doing(Do::NextProblem)),
            Act::PreviousProblem => self.send(doing(Do::PreviousProblem)),
            Act::NextTab => self.send(doing(Do::NextTab)),
            Act::PreviousTab => self.send(doing(Do::PreviousTab)),
            Act::Fold => self.send(doing(Do::Fold)),
            Act::Unfold => self.send(doing(Do::Unfold)),
            Act::FoldAll => self.send(doing(Do::FoldAll)),
            Act::UnfoldAll => self.send(doing(Do::UnfoldAll)),
            Act::SplitRight => self.send(doing(Do::SplitRight)),
            Act::SplitDown => self.send(doing(Do::SplitDown)),
            Act::EqualSplits => self.send(Command::BalanceSplits(None)),
            Act::CloseOtherSplits => {
                let Some(frame) = &self.frame else { return };
                frame.views.iter().filter(|v| v.view != frame.active).for_each(|v| self.send(Command::CloseView(v.view)));
            }
            Act::Settings => self.open_settings(),
            Act::Quit => self.send(Command::Quit(Unsaved::Ask)),
        }
    }

    /// Whether a menu's item can be chosen now.
    fn item_state(&self, ctx: &egui::Context, act: Act) -> ItemState {
        let selecting = matches!(self.mode(), Mode::Visual | Mode::VisualLine | Mode::VisualBlock);
        let enabled = match act {
            Act::Copy if self.copies_message(ctx) => true,
            Act::Cut | Act::Copy => selecting || self.explorer.focused || self.field_has_keyboard(ctx),
            Act::EqualSplits | Act::CloseOtherSplits => self.frame.as_ref().is_some_and(|f| f.views.len() > 1),
            Act::NextTab | Act::PreviousTab => self.tabs.len() > 1,
            _ => true,
        };
        ItemState { enabled, checked: (act == Act::SideBar).then_some(self.explorer.visible) }
    }

    fn run_menu(&mut self, ctx: &egui::Context) {
        let Some(mut menu) = self.menu.take() else { return };
        for act in menu.poll() {
            self.chosen_in_menu(ctx, act);
        }
        menu.update(&|act| self.item_state(ctx, act));
        self.menu = Some(menu);
    }

    fn chosen_in_menu(&mut self, ctx: &egui::Context, act: Act) {
        let Some(edit) = act.text_edit() else {
            // (A question is answered first.)
            if self.questions.is_empty() && self.dialog.is_none() {
                self.act(ctx, act);
            }
            return;
        };
        if self.dialog.is_some() {
            ui::file_dialog::edit(edit);
        } else if self.field_has_keyboard(ctx) || (act == Act::Copy && (self.explorer.focused || self.copies_message(ctx))) {
            // The field gets it as it would the keys.
            let key = |key, shift| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { mac_cmd: true, command: true, shift, ..Default::default() } };
            let event = match act {
                Act::Copy => egui::Event::Copy,
                Act::Cut => egui::Event::Cut,
                Act::Paste => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                    Ok(text) => egui::Event::Paste(text),
                    Err(_) => return,
                },
                Act::SelectAll => key(egui::Key::A, false),
                Act::Undo => key(egui::Key::Z, false),
                _ => key(egui::Key::Z, true),
            };
            ctx.input_mut(|i| i.events.push(event));
        } else {
            self.act(ctx, act);
        }
    }

    /// Close a split; the only one, with its file.
    fn close_editor(&mut self) {
        let Some(frame) = &self.frame else { return };
        let command = if frame.views.len() > 1 {
            Command::CloseView(frame.active)
        } else if let Some(view) = frame.views.first() {
            Command::CloseTab { file: view.file, unsaved: Unsaved::Ask }
        } else {
            return;
        };
        self.send(command);
    }

    // A frame.

    /// Draw the window. `os` is what the system's dialogs are shown on (there is none in tests).
    pub fn show(&mut self, ui: &mut egui::Ui, os: Option<&eframe::Frame>) {
        let ctx = ui.ctx().clone();
        self.hear(&ctx);
        self.keep_focus(&ctx);
        self.follow_focus(&ctx);
        self.follow_close(&ctx);
        self.poll_dialog(&ctx);
        self.run_menu(&ctx);
        self.take_keys(&ctx);
        let theme = PopupTheme::from_editor(&self.editor);
        if self.egui_theme != Some(theme) {
            style::apply_to_egui(&ctx, &theme);
            self.egui_theme = Some(theme);
        }
        if self.pending_fonts.as_ref().is_some_and(|f| f.is_live(&ctx)) {
            let fonts = self.pending_fonts.take().expect("it was there");
            set_text_sizes(&ctx, fonts.ui_size);
            self.renderer.set_fonts(fonts.clone(), 0.0);
            self.fonts = fonts;
        }
        if !self.fonts.is_live(&ctx) {
            // (The next frame has them.)
            ui.painter().rect_filled(ui.max_rect(), 0.0, rgb(self.theme.background));
            ctx.request_repaint();
            return;
        }
        self.follow_drops(&ctx, os);
        title::show(ui, os, &Chrome::from_editor(&self.editor), self.panel_font(false).family, &self.title);
        self.show_explorer(ui);
        self.show_tabs(ui);
        let area = ui.available_rect_before_wrap();
        let status = Rect::from_min_max(egui::Pos2::new(area.min.x, area.max.y - self.strip_height() * 0.8), area.max);
        self.room = Rect::from_min_max(area.min, egui::Pos2::new(area.max.x, status.min.y));
        self.show_splits(ui);
        self.show_status(ui, status);
        self.show_popups(&ctx, status.min.y);
        self.show_question(&ctx);
        self.show_dialog(&ctx, os);
        self.name_window(&ctx);
    }

    /// What is over the text: the command line, the picker and messages.
    fn show_popups(&mut self, ctx: &egui::Context, bottom: f32) {
        let chunk = |text: Option<String>| text.map(|text| StyledChunk { style: ChunkStyle::Id(0), text }).into_iter().collect();
        self.editor.showmode = chunk(self.frame.as_ref().and_then(|f| f.recording).map(|r| format!("recording @{r}")));
        self.editor.ruler = chunk(self.setup.busy());
        let m = self.renderer.metrics();
        self.show_help(ctx);
        let line = ui::cmdline::show(ctx, &self.editor, &self.fonts, m, self.room, self.focused, Default::default(), Some(bottom));
        self.show_picker(ctx, m);
        self.messages.show(ctx, &mut self.editor, &self.fonts, m, self.room, line.map(|l| l.rect));
    }

    fn name_window(&mut self, ctx: &egui::Context) {
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        let file = self.active_tab().map(|t| t.path.as_deref().and_then(name).unwrap_or_else(|| NO_NAME.into()));
        let folder = self.folder.as_deref().and_then(name);
        let title = [file, folder].into_iter().flatten().collect::<Vec<_>>().join(" — ");
        if title != self.title && !title.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn colors(&self) -> Colors {
        Colors { languages: self.languages.clone(), theme: self.theme.clone() }
    }
}

/// What a file without a name is called.
const NO_NAME: &str = "Untitled";

/// The config's theme, or Eshvi's own and what is wrong with that one.
fn load_theme(folders: &Folders, config: &Config) -> (Theme, Option<String>) {
    match Theme::load(&folders.themes(), &config.theme) {
        Ok(theme) => (theme, None),
        Err(e) => (Theme::own(), Some(e)),
    }
}

fn install_fonts(ctx: &egui::Context, config: &Config, zoom: f32) -> GridFonts {
    let font = config.font();
    let fonts = fonts::install(ctx, &font, config.ui_font().as_ref(), None, None, None);
    if zoom == 0.0 { fonts } else { fonts.with_size((font.size + zoom).clamp(6.0, 72.0)) }
}

/// Size egui's text styles (used by popups) relative to the text's font.
fn set_text_sizes(ctx: &egui::Context, size: f32) {
    ctx.all_styles_mut(|style| {
        for (ts, font) in style.text_styles.iter_mut() {
            font.size = match ts {
                egui::TextStyle::Small => size * style::SMALL,
                egui::TextStyle::Heading => size * 1.3,
                _ => size,
            };
        }
    });
}
