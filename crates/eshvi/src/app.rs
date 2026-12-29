//! The window: what the engine says is on it, and what the user does goes to the engine.

mod agent_panel;
mod bottom_panel;
mod claude;
mod design;
mod dialogs;
mod diff;
mod editing;
mod help;
mod history;
mod input;
mod markdown;
mod next_keys;
mod notice;
mod outline;
mod pace;
mod panels;
mod pickers;
mod replace;
mod session;
mod source_control;
pub mod title;
mod windows;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_engine::{Cells, Clipboard, Engine, Start, System};
use ed_proto::{Command, Do, Event, FileId, Frame, List, Mode, Pane, Panel, Pos, Tab, Unsaved, ViewFrame, ViewId};
use ed_syntax::Languages;
use egui::{Rect, Vec2};
use host::open_windows::Task;
use grid::{ChunkStyle, Cmdline, Editor, StyledChunk};
use ui::blink::Blink;
use ui::bottom_panel::View;
use ui::decorations::{DecoColors, Decorations, Problems};
use ui::explorer_view::ExplorerView;
use ui::file_dialog::{FileDialog, Purpose};
use ui::focus::Focus;
use ui::fonts::{self, GridFonts};
use ui::icons::IconTextures;
use ui::input::KeyTranslator;
use ui::messages::MessageView;
use ui::outline::OutlineState;
use ui::picker::PickerView;
use ui::popup::PopupTheme;
use ui::renderer::{rgb, EguiGridRenderer, GridRenderer};
use ui::scrollbar::Scrollbars;
use ui::side_bar::{SideView, SideViews};
use ui::style::{self, Chrome};
use ui::title_bar::LayoutToggle;

use crate::config::Config;
use crate::settings::{Files, Settings};
use crate::folders::Folders;
use crate::menu::{Act, Chosen, ItemState, MenuBar};
use crate::preview::Previews;
use crate::setup::{News, Setup};
use crate::splits::Splits;
use crate::text::{self, Inks, Lit, Shown};
use crate::theme::{Colors, Theme};
use crate::windows::{Eshvi, Opening, Seat};

pub enum App {
    /// Eshvi-n's things are in the way: nothing is read there, or written.
    Notice { notice: Box<notice::Notice>, seat: Seat, menu: Box<dyn FnMut(bool) -> bool> },
    Window(Box<Window>),
}

impl App {
    pub fn new(ctx: &egui::Context, folders: Folders, opening: Opening, seat: Seat) -> Self {
        match folders.eshvi_ns() {
            Some(found) => App::Notice { notice: Box::new(notice::Notice::new(ctx, found)), menu: host::App::menu(&Eshvi { folders, name: None }, ctx, seat.no()), seat },
            None => {
                let menu = MenuBar::new(ctx, seat.no());
                let mut window = Window::new(ctx, folders, opening, Box::new(System::default()), seat);
                window.menu = Some(menu);
                App::Window(Box::new(window))
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        match self {
            App::Notice { seat, menu, .. } => {
                seat.follow(ctx);
                let quit = menu(seat.is_front()) | seat.take_quit_wanted();
                // (Nothing here is worth asking about.)
                if seat.turn().is_some() || (quit && !seat.quit_elsewhere()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            App::Window(window) => window.logic(ctx),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        match self {
            App::Notice { notice, .. } => {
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
    /// Its place among the app's windows.
    seat: Seat,
    /// The folders that were open last, as of when the window came to the front.
    recent: windows::Recent,
    /// Programs in its terminals that wait until files are closed.
    callers: Vec<windows::Waiting>,

    config: Config,
    /// What the files say, as it was last read. (`config` is what is in use.)
    settings: Settings,
    files: Files,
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
    pace: pace::Pace,
    blink: Blink,
    scrollbars: Scrollbars,

    // The mouse and the keys.
    drag: Option<editing::Drag>,
    clicks: input::Clicks,
    wheel: Option<(ViewId, Vec2)>,
    keys: KeyTranslator,
    /// The window has the keyboard.
    focused: bool,
    /// And what in it.
    focus: Focus,

    // What is around the text.
    messages: MessageView,
    explorer: ExplorerView,
    /// What the side bar shows: the explorer, Source Control, or one of the trees.
    side: SideView,
    side_views: SideViews,
    outline: outline::Outline,
    pages: markdown::Pages,
    design: crate::design::Design,
    scm: source_control::SourceControl,
    diff: Option<diff::Diff>,
    /// What `:Replace` looks for in the files.
    to_replace: Option<replace::Search>,
    /// How the next one is laid out, and what of its width the left side has.
    diff_layout: ui::diff_view::Layout,
    diff_split: f32,
    diff_colors: Option<Arc<Colors>>,
    /// It was opened by the click that is being done.
    diff_opened: bool,
    bottom: bottom_panel::Bottom,
    agents: agent_panel::Agents,
    claude: claude::Claude,
    session: session::Keeper,
    /// The side bar's, as it was drawn last. It is to be this, once.
    side_width: f32,
    force_side_width: bool,
    /// The files with problems and changes, in the explorer.
    decos: Decorations,
    help: help::Help,
    /// What can be typed next.
    next_keys: Option<ed_proto::NextKeys>,
    icons: IconTextures,
    held: Held,
    picker: PickerView,
    picker_id: i64,
    pickers: pickers::Pickers,
    /// What git was asked for them.
    history: Option<history::Asked>,
    /// The files that the picker was given.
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
    /// It ended by itself, by an error in Eshvi; that was said.
    lost_engine: bool,
    /// It hangs; that was said.
    stuck_engine: bool,
    /// Keys that the engine gave back (`Event::TypedAhead`).
    typed_ahead: String,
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

/// Something is over the panels and the text at `pos`.
fn popup_at(ctx: &egui::Context, pos: egui::Pos2) -> bool {
    ctx.layer_id_at(pos).is_some_and(|l| l.order != egui::Order::Background)
}

/// Draws the window again, from any thread.
fn repaint(ctx: &egui::Context) -> impl Fn() + Clone + Send + Sync + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

impl Window {
    pub fn new(ctx: &egui::Context, folders: Folders, mut opening: Opening, clipboard: Box<dyn Clipboard>, seat: Seat) -> Self {
        let files = Files::read(&folders);
        let read = Settings::of(&files);
        let config = read.settings.config.clone();
        // (Another window can have that one.)
        if opening.folder.is_none() && opening.files.is_empty() && seat.alone() && config.session.auto {
            opening.folder = session::recent(&folders).next();
        }
        let (theme, no_theme) = load_theme(&folders, &config);
        let languages = Arc::new(Languages::new(folders.grammars(), folders.languages()));
        let engine = Engine::start(Start {
            folder: opening.folder.clone().unwrap_or_else(|| folders.home().to_owned()),
            recovery: folders.recovery(),
            files: folders.files(),
            logs: folders.logs(),
            shipped: crate::config::PLUGINS,
            plugins: folders.plugins(),
            macros: folders.macros(),
            snippets: folders.snippets(),
            clipboard,
            layout: Box::new(Cells),
            languages: languages.clone(),
            wake: Box::new(repaint(ctx)),
        });
        let setup = Setup::new(folders.settings().to_owned(), folders.home().to_owned(), languages.clone(), repaint(ctx));
        preview::install(ctx);
        preview::web_images::set_enabled(config.preview.web_images);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let fonts = install_fonts(ctx, &config, 0.0);
        let mut explorer = ExplorerView::new(config.explorer.visible && opening.folder.is_some(), config.explorer.show_ignored, 13.0);
        explorer.nesting = config.explorer.nesting;
        explorer.folder_tabs = false;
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
            seat,
            recent: windows::Recent::default(),
            callers: Vec::new(),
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
            pace: pace::Pace::default(),
            blink: Blink::new(config.editor.cursor_blink),
            scrollbars: Scrollbars::new(config.editor.scrollbar),
            drag: None,
            clicks: input::Clicks::default(),
            wheel: None,
            keys: KeyTranslator::default(),
            focused: true,
            focus: Focus::Editor,
            messages: MessageView::default(),
            explorer,
            side: SideView::Explorer,
            side_views: SideViews::default(),
            outline: outline::Outline::default(),
            pages: markdown::Pages::default(),
            design: Default::default(),
            scm: source_control::SourceControl::new(repaint(ctx)),
            diff: None,
            to_replace: None,
            diff_layout: config.diff.layout,
            diff_split: ui::diff_view::Options::default().split,
            diff_colors: None,
            diff_opened: false,
            bottom: bottom_panel::Bottom::new(),
            agents: agent_panel::Agents::new(&config.agent, repaint(ctx)),
            claude: claude::Claude::default(),
            session: session::Keeper::new(!opening.files.is_empty()),
            side_width: config.explorer.width,
            force_side_width: false,
            decos: Decorations::default(),
            help: help::Help::default(),
            next_keys: None,
            icons: IconTextures::default(),
            held: (None, [0.0; 2]),
            picker: PickerView::default(),
            picker_id: 0,
            pickers: pickers::Pickers::default(),
            history: None,
            offered: Vec::new(),
            egui_theme: None,
            title: String::new(),
            dialog: None,
            wanted: None,
            questions: VecDeque::new(),
            saving: None,
            leaving: false,
            lost_engine: false,
            stuck_engine: false,
            typed_ahead: String::new(),
            folder: None,
            theme: Arc::new(theme),
            config,
            settings: Settings::default(),
            files,
            folders,
        };
        window.keys.alt_is_meta = window.config.alt_is_meta;
        window.apply_theme();
        window.size_panels();
        window.set_outline();
        window.offer_agents(ctx);
        read.wrong.into_iter().chain(no_theme).chain(note).for_each(|w| window.complain(&w));
        window.use_settings(read.settings, true);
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

    /// What agents there are, by the config, and whether files can be sent to one.
    fn offer_agents(&mut self, ctx: &egui::Context) {
        let config = &self.config.agent;
        self.agents.panel.tools = ui::agent_panel::tools(&config.command, &config.commands);
        (self.explorer.agent, self.scm.view.agent) = (config.enabled, config.enabled);
        self.offer_claude(ctx);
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

    /// Read the settings and the theme again, and take over what is different, or with `all` also
    /// what isn't.
    fn read_settings(&mut self, ctx: &egui::Context, all: bool) {
        let files = Files::read(&self.folders);
        if files != self.files || all {
            let read = Settings::of(&files);
            self.files = files;
            read.wrong.iter().for_each(|w| self.complain(w));
            // (What there was stays, while half of it is written.)
            if !read.broken {
                self.use_settings(read.settings, all);
            } else if all {
                self.load_plugins();
            }
            if all {
                self.editor.push_message("echo", if read.broken { "The plugins were read again. The settings are as before, until config.toml is right" } else { "The settings and plugins were read again" });
            }
        }
        self.read_config(ctx, self.settings.config.clone());
    }

    /// What the engine and the languages have to do with. (Only what is different: `:set` is for
    /// as long as nothing else is said.)
    fn use_settings(&mut self, new: Settings, all: bool) {
        let old = std::mem::replace(&mut self.settings, new);
        let new = &self.settings;
        let set: Vec<String> = new.set.iter().filter(|arg| all || !old.set.contains(arg)).cloned().collect();
        if all || !set.is_empty() || old.keymaps != new.keymaps {
            self.send(Command::Configure { set, keymaps: new.keymaps.clone() });
        }
        if all || (&old.disabled, &old.programs, &old.init) != (&new.disabled, &new.programs, &new.init) {
            self.load_plugins();
        }
        if all || old.servers != new.servers {
            self.send(Command::Servers(design::with_svtrace(new.servers.clone())));
        }
        if all || (&old.languages, &old.grammars, old.auto_install) != (&new.languages, &new.grammars, new.auto_install) {
            self.setup.use_settings(new);
        }
    }

    fn load_plugins(&self) {
        self.send(Command::Plugins { disabled: self.settings.disabled.clone(), programs: self.settings.programs.clone(), init: self.settings.init.clone() });
    }

    fn read_config(&mut self, ctx: &egui::Context, config: Config) {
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
        self.blink.enabled = self.config.editor.cursor_blink;
        self.scrollbars.mode = self.config.editor.scrollbar;
        if old.diff != self.config.diff {
            self.diff_layout = self.config.diff.layout;
        }
        self.explorer.set_filters(self.config.explorer.show_ignored, self.config.explorer.nesting);
        preview::web_images::set_enabled(self.config.preview.web_images);
        if old.outline != self.config.outline {
            self.set_outline();
        }
        if old.agent != self.config.agent {
            self.offer_agents(ctx);
        }
        let fonts = |c: &Config| [&c.font, &c.ui_font, &c.terminal.font, &c.agent.font].map(Clone::clone);
        if fonts(&old) != fonts(&self.config) {
            self.pending_fonts = Some(install_fonts(ctx, &self.config, self.zoom));
        }
        self.size_panels();
    }

    fn open_settings(&mut self) {
        match self.folders.make_settings() {
            Ok(()) => self.open_file(self.folders.config_toml(), None),
            Err(e) => self.complain(&format!("The settings can't be made: {e}")),
        }
    }

    // What the engine and the others say.

    fn hear(&mut self, ctx: &egui::Context) {
        for event in self.engine.events() {
            self.event(ctx, event);
        }
        self.give_typed_ahead(ctx);
        self.follow_engine(ctx);
        if self.engine.is_gone() && !self.leaving && !self.lost_engine {
            self.lost_engine = true;
            self.saving = None;
            self.complain("Something went wrong in Eshvi itself, and this window can't edit any more. There are copies of what wasn't saved: close the window, and open its files again to restore them.");
        }
        for news in self.setup.hear() {
            match news {
                News::Languages => {
                    self.send(Command::LanguagesChanged);
                    self.diff_colors = None;
                }
                News::Wrong(what) => self.complain(&what),
                News::Note(what) => self.editor.push_message("echo", &what),
            }
        }
        for what in guard::said() {
            self.complain(&what);
        }
        self.setup.opened(self.tabs.iter().filter_map(|t| t.language.as_deref()));
        for answer in self.previews.answers() {
            self.picker.set_preview(answer);
        }
        let changed = self.explorer.poll(ctx) | std::mem::take(&mut self.scm.saved);
        if let Some(diff) = self.diff.as_mut().filter(|_| changed) {
            diff.view.on_disk_changed(Instant::now());
        }
        // (An agent or a program in a terminal can have changed what is open.)
        if changed {
            self.send(Command::CheckFiles);
        }
        self.follow_diff();
        self.follow_terminals(ctx);
        self.follow_agents(ctx, changed);
        self.follow_claude(ctx);
        self.follow_git(ctx, changed);
        self.follow_session(ctx);
        self.follow_design(ctx);
        self.follow_history(ctx);
        self.follow_replace();
    }

    /// Wait a moment for what the keys did, so that this frame shows it and not the next one.
    fn hear_soon(&mut self, ctx: &egui::Context) {
        let until = Instant::now() + SOON;
        let mut shown = false;
        while !shown && !self.engine.is_gone() && Instant::now() < until {
            for event in self.engine.wait(until.saturating_duration_since(Instant::now())) {
                shown |= matches!(event, Event::Frame(_));
                self.event(ctx, event);
            }
        }
        self.give_typed_ahead(ctx);
    }

    /// Say so when the engine hangs.
    fn follow_engine(&mut self, ctx: &egui::Context) {
        let busy = self.engine.busy_for();
        if busy > Duration::from_millis(200) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let stuck = busy >= STUCK;
        if stuck && !self.stuck_engine {
            self.complain("The editor doesn't answer: maybe a file is on a disk that doesn't. What you type now is done when it goes on.");
        }
        self.stuck_engine = stuck;
    }

    fn event(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::Frame(frame) => {
                let before = self.active().map(|v| v.file);
                self.frame = Some(frame);
                self.stale = true;
                self.follow_outline();
                self.follow_pages();
                // (`:e` in a file, and whatever else shows another one.)
                if before.is_some_and(|file| self.active().is_some_and(|v| v.file != file)) {
                    self.reveal_text();
                }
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
                let kind = if error {
                    "emsg"
                } else if text.contains('\n') {
                    "list_cmd"
                } else {
                    "echo"
                };
                self.editor.push_message(kind, &text);
            }
            Event::Place(text) => {
                self.editor.messages.retain(|m| m.kind != "place");
                self.editor.push_message("place", &text);
            }
            Event::Saved(path) => {
                if self.setting_saved(ctx, &path) {
                    self.seat.tell_others(&Task::Saved(path.clone()));
                }
                self.saved(ctx, &path);
            }
            Event::NotSaved { path, why } => {
                // (What was to be closed after saving stays open.)
                self.stop_saving();
                self.claude.not_saved(path.as_deref(), &why);
            }
            Event::TypedAhead(keys) => self.typed_ahead += &keys,
            Event::Staged(_) => self.scm.again = true,
            Event::Unsaved { files, closing } => self.ask(dialogs::Question::Unsaved { files, closing }),
            Event::RecoveryFound { file, name, time, changed } => self.ask(dialogs::Question::Recover { file, name, time, changed }),
            Event::Languages { what, names } => self.setup.languages(what, names),
            Event::PickFiles { recent, query } => self.pick_files(ctx, recent, query),
            Event::OpenLink(link) => ctx.open_url(egui::OpenUrl::new_tab(link)),
            Event::PickRecent(recent) => self.pick_recent(ctx, recent),
            Event::List(list) => self.list(ctx, list),
            Event::Choose(choices) => self.choose(ctx, choices),
            Event::Grep(what) => self.grep(ctx, what),
            Event::Panel(panel) => self.toggle_panel(ctx, panel),
            Event::Design(what) => self.design_command(ctx, what),
            Event::Servers(running) => self.design.servers(running),
            Event::ServerAnswer { id, answer } => self.design.answered(id, answer),
            Event::ServerSaid { method, params, .. } => self.design.said(&method, &params),
            Event::Leave(side) => self.leave_text(side),
            Event::ProblemList(files) => self.set_problems(&files),
            Event::Found(found) => self.set_found(found),
            Event::Build(news) => self.follow_build(ctx, news),
            Event::Replace { old, new } => self.look_to_replace(ctx, old, new),
            Event::Replacing { old, new, files, places } => self.show_replacing(ctx, &old, &new, files, places),
            Event::ConfigReload => self.read_settings(ctx, true),
            Event::MacroExists { from, to } => self.ask(dialogs::Question::Macro { from, to }),
            Event::Pick(picker) => self.pick(ctx, picker),
            Event::PickerItems { id, items } => self.found(id, items),
            Event::Actions { id, all } => self.offer(ctx, id, all),
            Event::NextKeys(next) => self.next_keys = next,
            Event::Popup(popup) => self.help.set_popup(popup),
            Event::Signatures(signatures) => self.help.set_signatures(signatures),
            Event::Completion(completion) => self.help.set_completion(completion),
            Event::Problems(files) => {
                self.help.counts = true;
                self.decos.set_problems(files.into_iter().map(|p| (p.path, Problems { errors: p.errors, warnings: p.warnings })));
            }
            Event::Names(names) => self.set_names(names),
            Event::Text { file, text } => self.pages.shown.set_text(file.0.into(), &text),
            Event::Arranged(text) => self.session.text = text,
            Event::Selected(selected) => self.claude.set_selected(selected),
            Event::Progress(progress) => self.help.progress = progress,
            Event::Exited => self.leave(ctx),
        }
    }

    /// Nothing is left to be asked.
    fn leave(&mut self, ctx: &egui::Context) {
        self.leaving = true;
        self.keep_session(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn saved(&mut self, ctx: &egui::Context, path: &Path) {
        self.scm.saved = true;
        self.claude.saved(path);
        self.agents.changes.saved(path);
        self.saved_one(ctx);
    }

    /// If this file says how windows are, go by what is in it now. (It can have been saved in
    /// another window.)
    fn setting_saved(&mut self, ctx: &egui::Context, path: &Path) -> bool {
        let is = |p: PathBuf| p == path || p.canonicalize().is_ok_and(|p| path.canonicalize().is_ok_and(|q| p == q));
        if path.starts_with(self.folders.plugins()) {
            self.load_plugins();
        } else if is(self.folders.init_lua()) || is(self.folders.config_toml()) || path.starts_with(self.folders.themes()) {
            self.read_settings(ctx, false);
        } else if let Ok(query) = path.strip_prefix(self.folders.languages()) {
            // (`<name>/highlights.scm`)
            let name = query.parent().and_then(Path::to_str).filter(|n| !n.is_empty());
            name.into_iter().for_each(|n| self.setup.queries_changed(n));
        } else {
            return false;
        }
        true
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
        let another = self.folder.as_ref() != Some(&dir);
        if another {
            self.keep_session(ctx, true);
        }
        self.explorer.set_folder(dir.clone(), false, Some(dir.clone()), ctx);
        self.folder = Some(dir);
        self.tell_folders();
        if another {
            self.take_up_session(ctx);
        }
    }

    fn tell_folders(&self) {
        let others = self.explorer.folders().into_iter().map(|(_, dir)| dir).filter(|d| Some(d) != self.folder.as_ref());
        self.claude.set_workspace(&self.folder.iter().cloned().chain(others.clone()).collect::<Vec<_>>());
        // (Without a folder of its own, the engine stays where it started.)
        let own = self.folder.clone().unwrap_or_else(|| self.folders.home().to_owned());
        self.send(Command::Workspace(std::iter::once(own).chain(others).collect()));
    }

    fn act(&mut self, ctx: &egui::Context, act: Act) {
        // (As any key does.)
        self.messages.on_input(&mut self.editor);
        if self.act_in_diff(ctx, act) || self.act_in_panel(act) {
            return;
        }
        let doing = |what| Command::Do(what);
        match act {
            Act::Open => self.wanted = Some(Purpose::OpenFile),
            Act::OpenFolder => self.wanted = Some(Purpose::OpenFolder),
            Act::RecentFolders => self.list(ctx, List::RecentFolders),
            Act::Do(what) => self.send(doing(what)),
            Act::Panel(what) => self.toggle_panel(ctx, what),
            Act::NewWindow => self.wanted = Some(Purpose::NewWindow),
            Act::CloseWindow => self.quit(ctx, false),
            Act::AddFolder => self.wanted = Some(Purpose::AddFolder),
            // (A file without a name gets one first.)
            Act::Save if self.active_tab().is_some_and(|t| t.path.is_none()) => self.wanted = Some(Purpose::SaveAs),
            Act::Save => self.send(doing(Do::Save)),
            Act::SaveAs => self.wanted = Some(Purpose::SaveAs),
            Act::Close => self.close_editor(),
            Act::Paste => {
                if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                    self.send(Command::Paste(text));
                }
            }
            Act::SideBar => {
                self.explorer.visible = !self.explorer.visible;
                if self.focus == Focus::Side && !self.explorer.visible {
                    self.set_focus(Focus::Editor);
                }
            }
            Act::Explorer => self.toggle_side(SideView::Explorer),
            Act::SourceControl => self.toggle_side(SideView::Git),
            Act::NextTerminal => self.step_terminal(1),
            Act::PreviousTerminal => self.step_terminal(-1),
            Act::CloseTerminal => self.close_current_terminal(),
            Act::ZoomIn => self.set_zoom(ctx, self.zoom + 1.0),
            Act::ZoomOut => self.set_zoom(ctx, self.zoom - 1.0),
            Act::ActualSize => self.set_zoom(ctx, 0.0),
            Act::FileHistory => self.list(ctx, List::FileHistory),
            Act::LineHistory => self.list(ctx, List::LineHistory),
            Act::ReplaceInFiles => self.type_replace(None),
            Act::Themes => self.list(ctx, List::Themes),
            // (The keys are the text's.)
            Act::NextKeys if self.diff.is_some() || self.agent_maximized() => {}
            Act::NextKeys => {
                self.set_focus(Focus::Editor);
                self.send(doing(Do::NextKeys));
            }
            Act::EqualSplits => self.send(Command::BalanceSplits(None)),
            Act::CloseOtherSplits => {
                let Some(frame) = &self.frame else { return };
                frame.views.iter().filter(|v| v.view != frame.active).for_each(|v| self.send(Command::CloseView(v.view)));
            }
            Act::Settings => self.open_settings(),
            Act::Quit => self.quit(ctx, true),
        }
    }

    /// Whether a menu's item can be chosen now.
    fn item_state(&self, ctx: &egui::Context, act: Act) -> ItemState {
        let selecting = matches!(self.mode(), Mode::Visual | Mode::VisualLine | Mode::VisualBlock);
        let enabled = match act {
            Act::Do(Do::Copy) if self.copies_message(ctx) => true,
            Act::Do(Do::Copy) if self.page_has_selection(ctx) => true,
            Act::Panel(Panel::Preview { beside: false }) | Act::Panel(Panel::Preview { beside: true }) => self.active().is_some_and(|v| self.pages.get(v.view).is_some() || self.is_markdown(v.file)),
            Act::Do(Do::Copy) if self.focus == Focus::Diff || self.focus.in_terminal() => true,
            Act::Do(Do::Cut | Do::Copy) => selecting || self.focus == Focus::Side || self.field_has_keyboard(ctx),
            Act::EqualSplits | Act::CloseOtherSplits => self.frame.as_ref().is_some_and(|f| f.views.len() > 1),
            Act::Do(Do::NextTab | Do::PreviousTab) => self.tabs.len() > 1,
            Act::Do(Do::NextFound | Do::PreviousFound) => !self.bottom.panel.found.model.items().is_empty(),
            Act::NextKeys => self.diff.is_none() && !self.agent_maximized(),
            Act::NextTerminal | Act::PreviousTerminal => self.bottom.panel.tabs.tabs.len() > 1,
            Act::CloseTerminal => !self.bottom.panel.tabs.tabs.is_empty(),
            Act::Panel(Panel::Agent) | Act::Panel(Panel::MaximizeAgent) | Act::Panel(Panel::SendToAgent(None)) => self.config.agent.enabled,
            Act::Panel(Panel::Outline(Pane::Toggle)) => self.config.outline.enabled,
            _ => true,
        };
        let shows = |side| Some(self.explorer.visible && self.side == side);
        let panel = |view| Some(self.bottom.panel.shown && self.bottom.panel.view == view);
        let checked = match act {
            Act::SideBar => Some(self.explorer.visible),
            Act::Explorer => shows(SideView::Explorer),
            Act::SourceControl => shows(SideView::Git),
            Act::Panel(Panel::Preview { beside: false }) => Some(self.active().is_some_and(|v| self.pages.get(v.view).is_some())),
            Act::Panel(Panel::Outline(Pane::Toggle)) => Some(self.explorer.outline_enabled && OutlineState::of(&self.explorer, self.side).is_open()),
            Act::Do(Do::Hints) => Some(self.frame.as_ref().is_some_and(|f| f.inlay_hints)),
            Act::Panel(Panel::Bottom) => Some(self.bottom.panel.shown),
            Act::Panel(Panel::Problems) => panel(View::Problems),
            Act::Panel(Panel::Found(Pane::Toggle)) => panel(View::Found),
            Act::Panel(Panel::BuildOutput(Pane::Toggle)) => panel(View::Build),
            Act::Panel(Panel::GitOutput) => panel(View::Git),
            Act::Panel(Panel::Terminal) => panel(View::Terminals),
            Act::Panel(Panel::Agent) => Some(self.config.agent.enabled && self.agents.panel.shown),
            Act::Panel(Panel::MaximizeAgent) => Some(self.agent_maximized()),
            _ => None,
        };
        ItemState { enabled, checked }
    }

    fn run_menu(&mut self, ctx: &egui::Context) {
        let Some(mut menu) = self.menu.take() else { return };
        if self.seat.is_front() {
            menu.keep_installed();
        }
        menu.set_recent(self.recent_folders());
        for chosen in menu.poll() {
            match chosen {
                Chosen::Act(act) => self.chosen_in_menu(ctx, act),
                // (A question is answered first.)
                Chosen::Folder(folder) if self.questions.is_empty() && self.dialog.is_none() => self.open_folder(ctx, folder),
                Chosen::Folder(_) => {}
            }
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
        } else if self.field_has_keyboard(ctx) || self.focus.in_terminal() || (act == Act::Do(Do::Copy) && ((self.focus == Focus::Side && self.side == SideView::Explorer) || self.copies_message(ctx) || self.page_has_selection(ctx))) {
            // The field gets it as it would the keys.
            let key = |key, shift| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers { mac_cmd: true, command: true, shift, ..Default::default() } };
            let event = match act {
                Act::Do(Do::Copy) => egui::Event::Copy,
                Act::Do(Do::Cut) => egui::Event::Cut,
                Act::Paste => {
                    let Ok(mut clipboard) = arboard::Clipboard::new() else { return };
                    // (A terminal gets the names of copied files. An image is an empty paste, which
                    // tells the program in it to look for itself.)
                    let files = self.focus.in_terminal().then(ui::file_clipboard::pasted_paths).flatten();
                    match (files, clipboard.get_text()) {
                        (Some(names), _) => egui::Event::Paste(names),
                        (_, Ok(text)) if !text.is_empty() => egui::Event::Paste(text),
                        _ if self.focus.in_terminal() && clipboard.get_image().is_ok() => egui::Event::Paste(String::new()),
                        _ => return,
                    }
                }
                Act::Do(Do::SelectAll) => key(egui::Key::A, false),
                Act::Do(Do::Undo) => key(egui::Key::Z, false),
                _ => key(egui::Key::Z, true),
            };
            ctx.input_mut(|i| i.events.push(event));
        } else {
            self.act(ctx, act);
        }
    }

    // Who has the keyboard.

    fn set_focus(&mut self, focus: Focus) {
        // (The view of changes is in the text's place.)
        self.focus = if focus == Focus::Editor && self.diff.is_some() { Focus::Diff } else { focus };
        self.explorer.focused = self.focus == Focus::Side;
    }

    /// Show this in the side bar, with the keyboard; hide the bar if it has that already.
    fn toggle_side(&mut self, side: SideView) {
        let away = self.explorer.visible && self.side == side && self.focus == Focus::Side;
        self.explorer.visible = !away;
        self.side = side;
        self.set_focus(if away { Focus::Editor } else { Focus::Side });
        if side == SideView::Git && !away {
            self.scm.view.focus_message();
        }
    }

    /// The text shows and has the keyboard, as when a file opens: no diff or large agent panel
    /// is over it.
    fn go_to_text(&mut self) {
        if !self.typing_done() {
            return;
        }
        self.close_diff();
        self.reveal_text();
        self.set_focus(Focus::Editor);
    }

    /// `:Log`
    fn open_log(&mut self) {
        match self.folders.log() {
            log if log.is_file() => self.open_file(log, None),
            log => self.complain(&format!("There is nothing in {} yet", self.folders.show(&log))),
        }
    }

    /// Open a file in the active split, with the keyboard.
    fn open_file(&mut self, path: PathBuf, at: Option<Pos>) {
        self.go_to_text();
        self.send(Command::Open { path, at, beside: None });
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

    /// Before it is drawn, and also while it isn't: it can be behind others, or in the Dock.
    pub fn logic(&mut self, ctx: &egui::Context) {
        self.hear(ctx);
        self.follow_close(ctx);
        self.follow_windows(ctx);
        self.run_menu(ctx);
    }

    /// Draw the window. `os` is what the system's dialogs are shown on (there is none in tests).
    pub fn show(&mut self, ui: &mut egui::Ui, os: Option<&eframe::Frame>) {
        let ctx = ui.ctx().clone();
        self.sync_focus(&ctx);
        self.keep_focus(&ctx);
        self.follow_panel_edge(&ctx);
        self.follow_bars(&ctx);
        self.follow_focus(&ctx);
        self.poll_dialog(&ctx);
        if self.take_keys(&ctx) {
            self.hear_soon(&ctx);
        }
        let theme = PopupTheme::from_editor(&self.editor);
        if self.egui_theme != Some(theme) {
            // (Whatever the system's appearance is.)
            ctx.set_theme(style::egui_theme(self.editor.default_colors.bg));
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
        self.show_title(ui, os);
        self.show_explorer(ui);
        self.show_agent_panel(ui);
        if self.agent_maximized() {
            // (The text, the tabs and the panel below them are as they were when it is small again.)
            self.room = self.agents.panel.rect.unwrap_or(self.room);
            self.bottom.bars.clear();
            self.paint_bars(ui);
            self.show_popups(&ctx, self.room.max.y);
            return self.finish(&ctx, os);
        }
        self.show_tabs(ui);
        let area = ui.available_rect_before_wrap();
        let bar = self.strip_height() * 0.8;
        let foot = area.max.y - self.bottom_height(area.height() - bar);
        let status = Rect::from_min_max(egui::Pos2::new(area.min.x, foot - bar), egui::Pos2::new(area.max.x, foot));
        self.room = Rect::from_min_max(area.min, egui::Pos2::new(area.max.x, status.min.y));
        match self.diff {
            Some(_) => self.show_diff(ui),
            None => self.show_splits(ui),
        }
        self.show_status(ui, status);
        self.show_bottom_panel(ui, Rect::from_min_max(status.left_bottom(), area.max));
        self.paint_bars(ui);
        self.show_popups(&ctx, status.min.y);
        self.finish(&ctx, os);
    }

    /// What is over everything.
    fn finish(&mut self, ctx: &egui::Context, os: Option<&eframe::Frame>) {
        // (Without a title bar the agents' dot is at the end of the tabs. The splits have buttons
        // of their own below them.)
        let full = ctx.input(|i| i.viewport().fullscreen).unwrap_or(false);
        let chrome = Chrome::from_editor(&self.editor);
        if let Some(dot) = self.agent_dot(ctx, &chrome).filter(|_| full) {
            if ui::title_bar::agent_toggle_over(ctx, self.room.right_top() - Vec2::new(0.0, self.strip_height()), self.strip_height(), dot, &chrome) {
                self.toggle_agents(ctx);
            }
        }
        self.show_changes(ctx);
        self.open_links(ctx, None);
        self.show_question(ctx);
        self.show_dialog(ctx, os);
        self.name_window(ctx);
    }

    /// The dot that says how the agents of a hidden panel are.
    fn agent_dot(&self, ctx: &egui::Context, chrome: &Chrome) -> Option<egui::Color32> {
        let signal = self.agents.panel.signal().filter(|_| self.config.agent.enabled && !self.agents.panel.shown)?;
        Some(signal.color(ctx, chrome.accent, DecoColors::from_editor(&self.editor).warning))
    }

    /// The bar with the window's name and what shows and hides the panels.
    fn show_title(&mut self, ui: &mut egui::Ui, os: Option<&eframe::Frame>) {
        let chrome = Chrome::from_editor(&self.editor);
        let agents = self.config.agent.enabled.then_some((LayoutToggle::Agent, self.agents.panel.shown));
        let toggles: Vec<(LayoutToggle, bool)> = [(LayoutToggle::Explorer, self.explorer.visible), (LayoutToggle::Panel, self.bottom.panel.shown)].into_iter().chain(agents).collect();
        let dot = self.agent_dot(ui.ctx(), &chrome);
        let clicked = title::show(ui, os, &chrome, self.panel_font(false).family, &self.title, &toggles, dot);
        match clicked {
            Some(LayoutToggle::Explorer) => self.act(&ui.ctx().clone(), Act::SideBar),
            Some(LayoutToggle::Panel) => self.toggle_panel(ui.ctx(), Panel::Bottom),
            Some(LayoutToggle::Agent) => self.toggle_agents(ui.ctx()),
            None => {}
        }
    }

    /// What is over the text: the command line, the picker and messages.
    fn show_popups(&mut self, ctx: &egui::Context, bottom: f32) {
        let chunk = |text: Option<String>| text.map(|text| StyledChunk { style: ChunkStyle::Id(0), text }).into_iter().collect();
        self.editor.showmode = chunk(self.frame.as_ref().and_then(|f| f.recording).map(|r| format!("recording @{r}")));
        self.editor.ruler = chunk(self.setup.busy());
        let m = self.renderer.metrics();
        if !self.agent_maximized() {
            self.show_help(ctx);
        }
        let line = ui::cmdline::show(ctx, &self.editor, &self.fonts, m, self.room, self.focused, Default::default(), Some(bottom));
        if !self.agent_maximized() {
            self.show_next_keys(ctx, line.as_ref().map_or(bottom, |l| l.rect.min.y));
        }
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

/// How long a frame waits for what was typed in it to be done. (The engine needs under a
/// millisecond, but in a large file; a frame has 8 at the least.)
const SOON: Duration = Duration::from_millis(4);

/// How long the engine may be at one thing until it counts as hanging.
const STUCK: Duration = Duration::from_secs(5);

/// The config's theme, or Eshvi's own and what is wrong with that one.
fn load_theme(folders: &Folders, config: &Config) -> (Theme, Option<String>) {
    match Theme::load(&folders.themes(), &config.theme) {
        Ok(theme) => (theme, None),
        Err(e) => (Theme::own(), Some(e)),
    }
}

fn install_fonts(ctx: &egui::Context, config: &Config, zoom: f32) -> GridFonts {
    let font = config.font();
    let fonts = fonts::install(ctx, &font, config.ui_font().as_ref(), None, config.agent_font().as_ref(), config.terminal_font().as_ref());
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
