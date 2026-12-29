//! The pickers: of files and what is in them, of what the engine knows, and of the menus' items.
//! (`help.rs` has the rows of names and problems, and `history.rs` those of git's commits.)

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed_proto::{Choice, Choices, Command, Do, FoundPlace, Grep, List, Pos, Side};
use host::open_windows::Task;
use lists::{PickerItem, PickerOpen, PickerState};
use ui::decorations::DecoColors;
use ui::picker::{self, CodeTheme, Look, Subject};
use ui::popup::PopupTheme;
use ui::renderer::CellMetrics;
use ui::style::Chrome;

use super::help::query_id;
use super::history::Commit;
use super::{replace, Window};
use crate::menu::{Act, Item, MENUS, QUIT, SETTINGS};
use crate::settings::Files;
use crate::theme::{self, Theme};

/// How many of the files that were open before are offered with the others.
const RECENT: usize = 20;
/// What was run from the list of commands is first there: so many.
const RUN: usize = 20;

/// What the rows of the picker that shows are, if they aren't files or places in them.
pub enum Chosen {
    /// The engine does what is chosen, but for places in files with a name.
    Engine { id: u64, places: Vec<Option<(PathBuf, Pos)>> },
    Commands { id: u64, rows: Vec<(String, Run)> },
    Themes { names: Vec<String>, before: Arc<Theme> },
    Folders(Vec<PathBuf>),
    Commits { top: PathBuf, commits: Vec<Commit> },
    /// What a language server can do, by the number of that offer.
    Actions(u64),
    Design,
}

#[derive(Clone, Copy)]
pub enum Run {
    Act(Act),
    /// The engine's, by its place in what that sent.
    Command(usize),
}

/// The last picker, for `:PickAgain`.
pub struct Last {
    state: PickerState,
    how: How,
}

enum How {
    /// As it was.
    Same { open: Box<PickerOpen>, offered: Vec<PathBuf>, unsaved: Vec<(PathBuf, String)> },
    /// What is known now.
    List(List),
}

#[derive(Default)]
pub struct Pickers {
    /// Of the one that shows.
    pub chosen: Option<Chosen>,
    /// How to show it again.
    how: Option<How>,
    last: Option<Last>,
    /// This list is to be as it was left.
    again: Option<(List, PickerState)>,
    /// What was run from the list of commands, the last first.
    run: Vec<String>,
}

fn title(list: List) -> &'static str {
    match list {
        List::Commands => "Commands",
        List::OpenFiles => "Open files",
        List::RecentFiles => "Recent files",
        List::GitFiles => "Git files",
        List::RecentFolders => "Recent folders",
        List::FileHistory => "History of the file",
        List::LineHistory => "History of the line",
        List::Lines => "Lines",
        List::Marks => "Marks",
        List::Jumps => "Jumps",
        List::Registers => "Registers",
        List::Keymaps => "Keymaps",
        List::Undo => "Changes",
        List::CommandHistory => "Command history",
        List::SearchHistory => "Search history",
        List::Themes => "Themes",
        List::Again => "",
    }
}

impl Window {
    /// Show a picker. `how` it is shown again: not at all, without one.
    pub(super) fn open_picker(&mut self, ctx: &egui::Context, open: PickerOpen, chosen: Option<Chosen>, list: Option<List>) {
        self.leave_picker();
        self.pickers.how = match (&chosen, list) {
            (_, Some(list)) => Some(How::List(list)),
            (None, None) => Some(How::Same { open: Box::new(open.clone()), offered: self.offered.clone(), unsaved: self.help.unsaved.clone() }),
            _ => None,
        };
        self.pickers.chosen = chosen;
        self.picker_id += 1;
        self.picker.open_gated(ctx, PickerOpen { id: self.picker_id, ..open }, &|_| true);
    }

    /// The one that shows goes, and nothing of it is chosen.
    fn leave_picker(&mut self) {
        if !self.picker.is_open() {
            return;
        }
        self.keep_picker();
        self.picker.close();
        if let Some(Chosen::Themes { before, .. }) = self.pickers.chosen.take() {
            self.put_on(before);
        }
    }

    fn keep_picker(&mut self) {
        if let Some(how) = self.pickers.how.take() {
            self.pickers.last = Some(Last { state: self.picker.state(), how });
        }
    }

    /// The last picker, as it was left.
    fn pick_again(&mut self, ctx: &egui::Context) {
        let Some(last) = self.pickers.last.take() else { return self.editor.push_message("echo", "There was no list yet") };
        match last.how {
            How::List(list) => {
                self.pickers.again = Some((list, last.state));
                match list {
                    List::RecentFiles | List::OpenFiles | List::GitFiles | List::RecentFolders => self.list(ctx, list),
                    _ => self.send(Command::Do(Do::List(list))),
                }
            }
            How::Same { mut open, offered, unsaved } => {
                (open.query, open.want) = (last.state.query, last.state.row);
                (self.offered, self.help.unsaved) = (offered, unsaved);
                self.open_picker(ctx, *open, None, None);
            }
        }
    }

    /// `open` as it was left, if that is wanted.
    fn as_left(&mut self, list: List, mut open: PickerOpen) -> PickerOpen {
        if let Some((_, state)) = self.pickers.again.take_if(|(l, _)| *l == list) {
            (open.query, open.want) = (state.query, state.row);
        }
        self.pickers.again = None;
        open
    }

    fn cwd(&self) -> String {
        self.folder.as_deref().unwrap_or(self.folders.home()).to_string_lossy().into_owned()
    }

    // Files.

    /// A file as a row. (What is chosen is known by its place in `offered`.)
    fn file_row(&self, path: &Path, group: &str) -> PickerItem {
        PickerItem { text: self.name_of(path), path: Some(path.to_string_lossy().into_owned()), group: Some(group.into()), ..PickerItem::default() }
    }

    pub(super) fn pick_files(&mut self, ctx: &egui::Context, recent: Vec<PathBuf>, query: String) {
        let Some(cwd) = self.folder_to_search() else { return };
        self.help.unsaved.clear();
        let folders = self.explorer.folders();
        // The open files come first, but not the one that shows, and then those that were open.
        let current = self.active_tab().and_then(|t| t.path.clone());
        self.offered = self.tabs.iter().filter_map(|t| t.path.clone()).filter(|p| Some(p) != current.as_ref()).collect();
        let open = self.offered.len();
        let inside = |p: &PathBuf| p.starts_with(&cwd) || folders.iter().any(|(_, f)| p.starts_with(f));
        let recent = recent.into_iter().filter(|p| inside(p) && Some(p) != current.as_ref() && !self.offered.contains(p) && p.is_file()).take(RECENT);
        let recent: Vec<PathBuf> = recent.collect();
        self.offered.extend(recent);
        let items = self.offered.iter().enumerate().map(|(i, p)| self.file_row(p, if i < open { "buffer" } else { "recent" })).collect();
        let open = PickerOpen {
            title: "Go to file".into(),
            query,
            source: "smart".into(),
            items,
            folders: folders.into_iter().filter(|(_, f)| *f != cwd).collect(),
            cwd: cwd.to_string_lossy().into_owned(),
            files: true,
            multi: true,
            exclude: current.map(|p| p.to_string_lossy().into_owned()),
            preview: true,
            ..PickerOpen::default()
        };
        self.open_picker(ctx, open, None, None);
    }

    /// The files that were open before, in any folder.
    pub(super) fn pick_recent(&mut self, ctx: &egui::Context, recent: Vec<PathBuf>) {
        let current = self.active_tab().and_then(|t| t.path.clone());
        self.offered = recent.into_iter().filter(|p| Some(p) != current.as_ref() && p.is_file()).collect();
        self.pick_known(ctx, List::RecentFiles, "No other file was open yet");
    }

    /// Choose one of the files in `offered`.
    fn pick_known(&mut self, ctx: &egui::Context, list: List, none: &str) {
        if self.offered.is_empty() {
            return self.editor.push_message("echo", none);
        }
        self.help.unsaved.clear();
        let open = PickerOpen {
            title: title(list).into(),
            source: "items".into(),
            items: self.offered.iter().map(|p| self.file_row(p, "")).collect(),
            cwd: self.cwd(),
            files: true,
            multi: true,
            preview: true,
            ..PickerOpen::default()
        };
        let open = self.as_left(list, open);
        self.open_picker(ctx, open, None, Some(list));
    }

    /// The folder that the pickers look in; without one, that is said.
    pub(super) fn folder_to_search(&mut self) -> Option<PathBuf> {
        let cwd = self.folder.clone().or_else(|| self.explorer.active().map(Path::to_path_buf));
        if cwd.is_none() {
            self.editor.push_message("wmsg", "There is no folder to look for files in. File › Open Folder… opens one.");
        }
        cwd
    }

    /// Search in files. (What is unsaved in them isn't searched.)
    pub(super) fn grep(&mut self, ctx: &egui::Context, what: Grep) {
        let (title, query, literal, open_only) = match what {
            Grep::Pattern(pattern) => ("Grep", pattern, false, false),
            Grep::Text(text) => ("Grep word", text, true, false),
            Grep::OpenFiles => ("Grep open files", String::new(), false, true),
        };
        let only: Option<Vec<String>> = open_only.then(|| self.tabs.iter().filter_map(|t| t.path.as_ref()).map(|p| p.to_string_lossy().into_owned()).collect());
        let cwd = match &only {
            Some(files) if files.is_empty() => return self.editor.push_message("wmsg", "No open file has a name yet"),
            // (They are known without a folder.)
            Some(_) => self.folder.clone().unwrap_or_else(|| self.folders.home().to_owned()),
            None => match self.folder_to_search() {
                Some(cwd) => cwd,
                None => return,
            },
        };
        self.help.unsaved.clear();
        self.offered.clear();
        let open = PickerOpen {
            title: title.into(),
            source: "grep".into(),
            folders: self.explorer.folders().into_iter().filter(|(_, f)| *f != cwd).collect(),
            cwd: cwd.to_string_lossy().into_owned(),
            multi: true,
            preview: true,
            query,
            literal,
            grep_files: only,
            ..PickerOpen::default()
        };
        self.open_picker(ctx, open, None, None);
    }

    // The other lists.

    /// Those that the engine leaves to the window.
    pub(super) fn list(&mut self, ctx: &egui::Context, list: List) {
        match list {
            List::OpenFiles => {
                self.offered = self.tabs.iter().filter_map(|t| t.path.clone()).collect();
                self.pick_known(ctx, list, "No open file has a name yet");
            }
            List::RecentFiles => self.send(Command::Do(Do::List(list))),
            List::GitFiles => {
                let Some(cwd) = self.folder_to_search() else { return };
                self.help.unsaved.clear();
                self.offered.clear();
                let open = PickerOpen {
                    title: title(list).into(),
                    source: "git_files".into(),
                    folders: self.explorer.folders().into_iter().filter(|(_, f)| *f != cwd).collect(),
                    cwd: cwd.to_string_lossy().into_owned(),
                    files: true,
                    multi: true,
                    preview: true,
                    ..PickerOpen::default()
                };
                let open = self.as_left(list, open);
                self.open_picker(ctx, open, None, Some(list));
            }
            List::FileHistory => self.ask_history(ctx, None),
            List::LineHistory => {
                let line = self.active().and_then(|v| v.cursors.first()).map_or(0, |c| c.pos.line);
                self.ask_history(ctx, Some(line + 1));
            }
            List::Themes => self.pick_theme(ctx),
            List::RecentFolders => self.pick_folder(ctx),
            List::Again => self.pick_again(ctx),
            _ => {}
        }
    }

    /// What the engine knows.
    pub(super) fn choose(&mut self, ctx: &egui::Context, choices: Choices) {
        let Choices { id, list, rows, selected, unsaved } = choices;
        self.help.unsaved = unsaved;
        self.offered.clear();
        let open = PickerOpen { title: title(list).into(), source: "items".into(), cwd: self.cwd(), ..PickerOpen::default() };
        if list == List::Commands {
            return self.pick_command(ctx, id, rows, open);
        }
        let places: Vec<Option<(PathBuf, Pos)>> = rows.iter().map(|r| r.place.clone()).collect();
        let open = PickerOpen {
            multi: places.iter().any(Option::is_some),
            preview: matches!(list, List::Lines | List::Marks | List::Jumps) && places.iter().any(Option::is_some),
            items: rows.into_iter().enumerate().map(|(i, r)| self.choice_row(list, i, r)).collect(),
            numbered: list == List::Lines,
            selected: selected + 1,
            ..open
        };
        let open = self.as_left(list, open);
        self.open_picker(ctx, open, Some(Chosen::Engine { id, places }), Some(list));
    }

    fn choice_row(&self, list: List, index: usize, row: Choice) -> PickerItem {
        let Choice { name, text, about, place } = row;
        let file = place.as_ref().map_or_else(|| super::NO_NAME.to_owned(), |(p, _)| self.name_of(p));
        let at = place.map(|(path, pos)| PickerItem {
            path: Some(path.to_string_lossy().into_owned()),
            lnum: Some(pos.line as usize + 1),
            col: Some(pos.byte as usize + 1),
            ..PickerItem::default()
        });
        let line = at.as_ref().and_then(|a| a.lnum);
        let at = at.unwrap_or_default();
        let place = line.map_or(file.clone(), |l| format!("{file}:{l}"));
        match list {
            List::Lines => PickerItem { text, lnum: Some(index + 1), ..at },
            List::Marks => PickerItem { search: Some(format!("'{name} {place} {text}")), text: format!("'{name}"), desc: format!("{place}  {text}"), ..at },
            List::Jumps => PickerItem { search: Some(format!("{place} {text}")), text: place, desc: text, ..at },
            List::Registers => PickerItem { search: Some(format!("\"{name} {text}")), text: format!("\"{name}"), desc: text, mono: true, ..at },
            _ => PickerItem { search: (!about.is_empty()).then(|| format!("{text} {about}")), text, desc: about, prefix: name, ..at },
        }
    }

    /// The menus' items that can be chosen now, and the `:` commands.
    fn pick_command(&mut self, ctx: &egui::Context, id: u64, commands: Vec<Choice>, open: PickerOpen) {
        let of = |menu: &str, item: &Item| match item {
            Item::Of(name, keys, act) if self.item_state(ctx, *act).enabled => Some((PickerItem { text: format!("{menu}: {name}"), hint: (*keys).into(), ..PickerItem::default() }, Run::Act(*act))),
            _ => None,
        };
        let own = [("Eshvi: Settings…", SETTINGS), ("Eshvi: Quit", QUIT)].map(|(name, (keys, act))| (PickerItem { text: name.into(), hint: keys.into(), ..PickerItem::default() }, Run::Act(act)));
        let mut rows: Vec<(PickerItem, Run)> = MENUS.iter().flat_map(|(menu, items)| items.iter().filter_map(move |i| of(menu, i))).filter(|(_, run)| !matches!(run, Run::Act(Act::Do(Do::List(List::Commands))))).collect();
        rows.extend(own);
        rows.extend(commands.into_iter().enumerate().map(|(i, c)| (self.choice_row(List::Commands, i, c), Run::Command(i))));
        let run = &self.pickers.run;
        rows.sort_by_key(|(row, _)| run.iter().position(|r| *r == row.text).unwrap_or(RUN));
        let (items, runs): (Vec<PickerItem>, Vec<Run>) = rows.into_iter().unzip();
        let rows = items.iter().map(|i| i.text.clone()).zip(runs).collect();
        let open = self.as_left(List::Commands, PickerOpen { items, ..open });
        self.open_picker(ctx, open, Some(Chosen::Commands { id, rows }), Some(List::Commands));
    }

    // Folders.

    /// Those that were open before, but not the window's own.
    fn pick_folder(&mut self, ctx: &egui::Context) {
        let folders: Vec<PathBuf> = super::session::recent(&self.folders).filter(|f| self.folder.as_ref() != Some(f)).collect();
        if folders.is_empty() {
            return self.editor.push_message("echo", "No other folder was open yet");
        }
        self.offered.clear();
        let row = |f: &PathBuf| {
            let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let path = self.folders.show(f);
            PickerItem { search: Some(format!("{name} {path}")), text: name, desc: path, ..PickerItem::default() }
        };
        let open = PickerOpen { title: title(List::RecentFolders).into(), source: "items".into(), cwd: self.cwd(), items: folders.iter().map(row).collect(), ..PickerOpen::default() };
        let open = self.as_left(List::RecentFolders, open);
        self.open_picker(ctx, open, Some(Chosen::Folders(folders)), Some(List::RecentFolders));
    }

    // Themes.

    fn pick_theme(&mut self, ctx: &egui::Context) {
        let names = theme::names(&self.folders.themes());
        self.offered.clear();
        let open = PickerOpen {
            title: title(List::Themes).into(),
            source: "items".into(),
            cwd: self.cwd(),
            items: names.iter().map(|n| PickerItem { text: n.clone(), ..PickerItem::default() }).collect(),
            selected: names.iter().position(|n| *n == self.config.theme).map_or(0, |i| i + 1),
            on_select: true,
            ..PickerOpen::default()
        };
        let before = self.theme.clone();
        self.open_picker(ctx, open, Some(Chosen::Themes { names, before }), None);
    }

    fn put_on(&mut self, theme: Arc<Theme>) {
        if *theme != *self.theme {
            self.theme = theme;
            self.apply_theme();
        }
    }

    /// Use the theme of this name from now on.
    pub(super) fn choose_theme(&mut self, name: &str) {
        match Theme::load(&self.folders.themes(), name) {
            Ok(theme) => self.put_on(Arc::new(theme)),
            Err(why) => return self.complain(&why),
        }
        if self.config.theme == name {
            return;
        }
        // (So that it stays when the settings are looked at again.)
        self.config.theme = name.to_owned();
        self.settings.config.theme = name.to_owned();
        let files = Files::read(&self.folders);
        if let Some(theme) = files.theme_instead(name) {
            return self.complain(&format!("init.lua sets the theme {theme}, so {name} is for now only"));
        }
        if let Err(why) = self.folders.make_settings().and_then(|()| crate::config::keep_theme(&self.folders.config_toml(), name)) {
            self.complain(&format!("config.toml can't be written, so the theme is for now only: {why}"));
        }
        // (What else is new in them is still to be read.)
        if files == self.files {
            self.files = Files::read(&self.folders);
        }
        self.seat.tell_others(&Task::Saved(self.folders.config_toml()));
        // (It can be open.)
        self.send(Command::CheckFiles);
    }

    // What the picker says.

    pub(super) fn show_picker(&mut self, ctx: &egui::Context, metrics: CellMetrics) {
        // (A question comes first.)
        if !self.picker.is_open() || !self.questions.is_empty() {
            return;
        }
        // What is looked for in the files can be replaced there.
        let search = match &self.pickers.how {
            Some(How::Same { open, .. }) if open.source == "grep" && open.grep_files.is_none() => Some(open.literal),
            _ => None,
        };
        if let Some(literal) = search.filter(|_| ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::R))) {
            let query = self.picker.state().query;
            self.leave_picker();
            return self.type_replace((!query.is_empty()).then(|| replace::as_pattern(&query, literal)));
        }
        let theme = PopupTheme::from_editor(&self.editor);
        let deco = DecoColors::from_editor(&self.editor);
        let colors = self.colors();
        let look = Look {
            theme: &theme,
            chrome: &Chrome::from_editor(&self.editor),
            fonts: &self.fonts,
            metrics,
            area: self.room,
            code: &CodeTheme::from_editor(&self.editor, theme.accent),
            problems: [deco.error, deco.warning, deco.info],
            preview: self.config.picker.preview,
            syntax: Some(&colors),
        };
        for action in self.picker.show(ctx, &look, &mut self.icons) {
            self.picked(ctx, action);
        }
    }

    fn picked(&mut self, ctx: &egui::Context, action: picker::Action) {
        use picker::Action;
        match action {
            Action::Opened(id) => self.picker.typed(ctx, id, &[]),
            Action::Preview { request, .. } => {
                if let Subject::Path(path) = request.key {
                    let text = self.help.unsaved.iter().find(|(p, _)| p.as_os_str() == path.as_str()).map(|(_, text)| text.clone());
                    self.previews.ask(request.req, path, text, request.lnum, self.theme.clone());
                }
            }
            Action::Cancel(_) => self.leave_picker(),
            Action::Accept { id, chosen, how } if self.picker.id() == Some(id) => {
                let title = self.picked_title();
                self.keep_picker();
                self.picker.close();
                let first = chosen.first().and_then(|c| c.idx?.checked_sub(1));
                match self.pickers.chosen.take() {
                    None => {
                        self.go_to_text();
                        let places = chosen.into_iter().filter_map(|c| {
                            let own = c.idx.and_then(|i| self.offered.get(i.checked_sub(1)?).cloned());
                            let at = c.lnum.map(|l| Pos::new(l.saturating_sub(1) as u32, c.col.unwrap_or(1).saturating_sub(1) as u32));
                            Some((c.path.map(Into::into).or(own)?, at, c.text.unwrap_or_default()))
                        });
                        let places = places.collect();
                        self.open_places(title, places, how);
                    }
                    Some(what) => self.do_chosen(ctx, what, chosen.iter().filter_map(|c| c.idx?.checked_sub(1)).collect(), first, how),
                }
            }
            Action::Query { id, gen, text } if self.picker.id() == Some(id) && matches!(self.pickers.chosen, Some(Chosen::Design)) => self.design.query(gen, &text),
            Action::Query { id, gen, text } => self.send(Command::PickerQuery { id: query_id(id, gen), text }),
            Action::Selected { id, idx } if self.picker.id() == Some(id) => {
                // (A theme is tried on.)
                let Some(Chosen::Themes { names, .. }) = &self.pickers.chosen else { return };
                let Some(name) = idx.checked_sub(1).and_then(|i| names.get(i)) else { return };
                if let Ok(theme) = Theme::load(&self.folders.themes(), name) {
                    self.put_on(Arc::new(theme));
                }
            }
            Action::Accept { .. } | Action::Selected { .. } => {}
        }
    }

    /// What was chosen from, for the list of places found.
    fn picked_title(&self) -> String {
        let query = self.picker.state().query;
        match self.picker.title() {
            title if query.is_empty() => title.to_owned(),
            title => format!("{title}: {query}"),
        }
    }

    /// Open the files. Several places in them ("quickfix") are a list to go through instead.
    fn open_places(&mut self, title: String, places: Vec<(PathBuf, Option<Pos>, String)>, how: &str) {
        if how == "quickfix" && places.iter().any(|(_, at, _)| at.is_some()) {
            let place = |(path, at, text): (PathBuf, Option<Pos>, String)| FoundPlace { path, pos: at.unwrap_or_default(), text, severity: None };
            return self.send(Command::Found { title, places: places.into_iter().map(place).collect() });
        }
        for (path, at, _) in places {
            self.open_chosen(path, at, how);
        }
    }

    fn open_chosen(&mut self, path: PathBuf, at: Option<Pos>, how: &str) {
        let beside = match how {
            "vsplit" => Some(Side::Right),
            "split" => Some(Side::Down),
            _ => None,
        };
        let beside = beside.zip(self.frame.as_ref()).map(|(side, f)| (f.active, side));
        self.send(Command::Open { path, at, beside });
    }

    /// `all`: the rows that are marked, or the one that is selected, which is `first`.
    fn do_chosen(&mut self, ctx: &egui::Context, what: Chosen, all: Vec<usize>, first: Option<usize>, how: &str) {
        match what {
            Chosen::Design => return self.design.chosen(first),
            Chosen::Commands { id, rows } => {
                let Some((name, run)) = first.and_then(|i| rows.into_iter().nth(i)) else { return };
                self.pickers.run.retain(|r| *r != name);
                self.pickers.run.insert(0, name);
                self.pickers.run.truncate(RUN);
                match run {
                    Run::Act(act) => self.act(ctx, act),
                    Run::Command(index) => {
                        self.go_to_text();
                        self.send(Command::Choose { id, index });
                    }
                }
                return;
            }
            _ => self.go_to_text(),
        }
        match what {
            Chosen::Engine { id, places } => {
                for index in all {
                    match places.get(index).cloned().flatten() {
                        Some((path, at)) => self.open_chosen(path, Some(at), how),
                        None => self.send(Command::Choose { id, index }),
                    }
                }
            }
            Chosen::Actions(id) => {
                if let Some(index) = first {
                    self.send(Command::RunAction { id, index });
                }
            }
            Chosen::Themes { names, before } => match first.and_then(|i| names.get(i)) {
                Some(name) => self.choose_theme(name),
                None => self.put_on(before),
            },
            Chosen::Folders(folders) => {
                if let Some(folder) = first.and_then(|i| folders.into_iter().nth(i)) {
                    self.open_folder(ctx, folder);
                }
            }
            Chosen::Commits { top, commits } => {
                if let Some(commit) = first.and_then(|i| commits.get(i)) {
                    self.open_diff(ctx, commit.request(&top));
                }
            }
            Chosen::Design | Chosen::Commands { .. } => {}
        }
    }
}
