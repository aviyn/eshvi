//! What the menus do, with their shortcuts, and the menu bar (macOS).

use std::path::PathBuf;

use Item::{Line, Of};

/// Something a menu or a shortcut asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    New,
    Open,
    OpenFolder,
    /// The folders that were open last, to choose from.
    RecentFolders,
    AddFolder,
    NewWindow,
    CloseWindow,
    Save,
    SaveAs,
    SaveAll,
    Close,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    FindNext,
    FindPrevious,
    FindInFiles,
    AddMatch,
    CursorAbove,
    CursorBelow,
    SideBar,
    Explorer,
    SourceControl,
    Preview,
    PreviewBeside,
    Outline,
    Panel,
    Problems,
    GitOutput,
    Terminal,
    NewTerminal,
    NextTerminal,
    PreviousTerminal,
    CloseTerminal,
    Agent,
    MaximizeAgent,
    SendToAgent,
    ZoomIn,
    ZoomOut,
    ActualSize,
    Commands,
    Themes,
    GoToFile,
    RecentFiles,
    Marks,
    FileHistory,
    LineHistory,
    Definition,
    TypeDefinition,
    Declaration,
    References,
    Symbols,
    ProjectSymbols,
    GoToProblem,
    NextProblem,
    PreviousProblem,
    CodeActions,
    InlayHints,
    /// What can be typed next.
    NextKeys,
    NextChange,
    PreviousChange,
    StageChange,
    UndoChange,
    NextTab,
    PreviousTab,
    Fold,
    Unfold,
    FoldAll,
    UnfoldAll,
    SplitRight,
    SplitDown,
    EqualSplits,
    /// Their files stay open.
    CloseOtherSplits,
    Settings,
    Quit,
}

impl Act {
    /// Its name where it edits text: a text field that has the keyboard gets it.
    pub fn text_edit(self) -> Option<&'static str> {
        Some(match self {
            Act::Undo => "undo",
            Act::Redo => "redo",
            Act::Cut => "cut",
            Act::Copy => "copy",
            Act::Paste => "paste",
            Act::SelectAll => "select_all",
            _ => return None,
        })
    }
}

pub enum Item {
    /// The name, the shortcut, and what it does.
    Of(&'static str, &'static str, Act),
    Line,
}

/// What was chosen in the menu bar.
#[derive(Clone, Debug, PartialEq)]
pub enum Chosen {
    Act(Act),
    /// A folder in Open Recent.
    Folder(PathBuf),
}

/// The menus, as in Eshvi-n where they do the same. (The app's own menu, with Settings and
/// Quit, is apart.)
pub const MENUS: [(&str, &[Item]); 6] = [
    (
        "File",
        &[
            Of("New File", "⌘N", Act::New),
            Of("Open…", "⌘O", Act::Open),
            Of("Open Folder…", "", Act::OpenFolder),
            Of("Open Recent Folder…", "", Act::RecentFolders),
            Of("Add Folder…", "", Act::AddFolder),
            Of("New Window…", "⇧⌘N", Act::NewWindow),
            Line,
            Of("Save", "⌘S", Act::Save),
            Of("Save As…", "⇧⌘S", Act::SaveAs),
            Of("Save All", "⌥⌘S", Act::SaveAll),
            Line,
            Of("Close Editor", "⌘W", Act::Close),
            Of("Close Window", "⇧⌘W", Act::CloseWindow),
        ],
    ),
    (
        "Edit",
        &[
            Of("Undo", "⌘Z", Act::Undo),
            Of("Redo", "⇧⌘Z", Act::Redo),
            Line,
            Of("Cut", "⌘X", Act::Cut),
            Of("Copy", "⌘C", Act::Copy),
            Of("Paste", "⌘V", Act::Paste),
            Of("Select All", "⌘A", Act::SelectAll),
            Line,
            Of("Find", "⌘F", Act::Find),
            Of("Find Next", "⌘G", Act::FindNext),
            Of("Find Previous", "⇧⌘G", Act::FindPrevious),
            Of("Find in Files…", "⇧⌘F", Act::FindInFiles),
            Line,
            Of("Add Cursor at Next Match", "⌘D", Act::AddMatch),
            Of("Add Cursor Above", "⌥⌘↑", Act::CursorAbove),
            Of("Add Cursor Below", "⌥⌘↓", Act::CursorBelow),
            Line,
            Of("Code Actions…", "⌘.", Act::CodeActions),
            Line,
            Of("Stage Change", "", Act::StageChange),
            Of("Undo Change", "", Act::UndoChange),
        ],
    ),
    (
        "View",
        &[
            Of("Commands…", "⇧⌘P", Act::Commands),
            Of("Keys", "⇧⌘K", Act::NextKeys),
            Line,
            Of("Side Bar", "⌘B", Act::SideBar),
            Of("Explorer", "⇧⌘E", Act::Explorer),
            Of("Source Control", "⌃⇧G", Act::SourceControl),
            Of("Outline", "", Act::Outline),
            Line,
            Of("Markdown Preview", "⇧⌘V", Act::Preview),
            Of("Markdown Preview Beside", "⌥⇧⌘V", Act::PreviewBeside),
            Line,
            Of("Panel", "⌘J", Act::Panel),
            Of("Problems", "⇧⌘M", Act::Problems),
            Of("Git Output", "⇧⌘U", Act::GitOutput),
            Of("Terminal", "⌃`", Act::Terminal),
            Line,
            Of("Agent", "⌥⌘B", Act::Agent),
            Of("Maximize Agent Panel", "⇧⌥⌘B", Act::MaximizeAgent),
            Of("Send to Agent", "⌥⌘K", Act::SendToAgent),
            Line,
            Of("Inlay Hints", "", Act::InlayHints),
            Line,
            Of("Fold", "⌥⌘[", Act::Fold),
            Of("Unfold", "⌥⌘]", Act::Unfold),
            Of("Fold All", "", Act::FoldAll),
            Of("Unfold All", "", Act::UnfoldAll),
            Line,
            Of("Theme…", "", Act::Themes),
            Of("Zoom In", "⌘=", Act::ZoomIn),
            Of("Zoom Out", "⌘-", Act::ZoomOut),
            Of("Actual Size", "⌘0", Act::ActualSize),
        ],
    ),
    (
        "Go",
        &[
            Of("Go to File…", "⌘P", Act::GoToFile),
            Of("Go to Recent File…", "", Act::RecentFiles),
            Of("Go to Mark…", "", Act::Marks),
            Line,
            Of("Go to Definition", "F12", Act::Definition),
            Of("Go to Type Definition", "", Act::TypeDefinition),
            Of("Go to Declaration", "", Act::Declaration),
            Of("Go to References", "⇧F12", Act::References),
            Of("Go to Symbol in File…", "⇧⌘O", Act::Symbols),
            Of("Go to Symbol in Project…", "", Act::ProjectSymbols),
            Line,
            Of("Go to Problem…", "", Act::GoToProblem),
            Of("Next Problem", "F8", Act::NextProblem),
            Of("Previous Problem", "⇧F8", Act::PreviousProblem),
            Line,
            Of("Next Change", "⌥F5", Act::NextChange),
            Of("Previous Change", "⇧⌥F5", Act::PreviousChange),
            Of("History of the File…", "", Act::FileHistory),
            Of("History of the Line…", "", Act::LineHistory),
            Line,
            Of("Next Tab", "⇧⌘]", Act::NextTab),
            Of("Previous Tab", "⇧⌘[", Act::PreviousTab),
        ],
    ),
    (
        "Terminal",
        &[
            Of("New Terminal", "⌃⇧`", Act::NewTerminal),
            Line,
            Of("Next Terminal", "", Act::NextTerminal),
            Of("Previous Terminal", "", Act::PreviousTerminal),
            Line,
            Of("Close Terminal", "", Act::CloseTerminal),
        ],
    ),
    (
        "Window",
        &[
            Of("Split Right", "⌘\\", Act::SplitRight),
            Of("Split Down", "", Act::SplitDown),
            Of("Make Splits Equal", "", Act::EqualSplits),
            Line,
            Of("Close Other Splits", "", Act::CloseOtherSplits),
        ],
    ),
];

pub const SETTINGS: (&str, Act) = ("⌘,", Act::Settings);
pub const QUIT: (&str, Act) = ("⌘Q", Act::Quit);

/// What a key does by its shortcut. (On macOS the menu bar takes most of them before the window
/// hears of the key.)
pub fn of_key(key: egui::Key, m: egui::Modifiers) -> Option<Act> {
    // (F12 and its like go without ⌘.)
    let function = Some(key.name()).filter(|n| n.len() > 1 && n.starts_with('F') && n[1..].chars().all(|c| c.is_ascii_digit()));
    let name = match function {
        Some(name) => name.to_owned(),
        // (⌃ and a letter are Vim's own, but not with ⇧.)
        None if key == egui::Key::ArrowUp => "↑".into(),
        None if key == egui::Key::ArrowDown => "↓".into(),
        None if m.mac_cmd || (m.ctrl && (m.shift || key == egui::Key::Backtick)) => ui::input::key_char(key, false)?.to_ascii_uppercase().to_string(),
        None => return None,
    };
    let pressed = ui::shortcut::Shortcut { cmd: m.mac_cmd, shift: m.shift, alt: m.alt, ctrl: m.ctrl, key: name };
    let items = MENUS.iter().flat_map(|(_, items)| items.iter());
    let all = items.filter_map(|i| if let Of(_, keys, act) = i { Some((*keys, *act)) } else { None }).chain([SETTINGS, QUIT]);
    let found = |(keys, act)| (ui::shortcut::parse_shortcut(keys).as_ref() == Some(&pressed)).then_some(act);
    all.into_iter().find_map(found)
}

/// Whether an item can be chosen now, and for a panel's item whether it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemState {
    pub enabled: bool,
    pub checked: Option<bool>,
}

/// The panels' items, which have a mark while it is shown.
pub fn is_toggle(act: Act) -> bool {
    matches!(act, Act::SideBar | Act::Explorer | Act::SourceControl | Act::Outline | Act::Preview | Act::InlayHints | Act::Panel | Act::Problems | Act::GitOutput | Act::Terminal | Act::Agent | Act::MaximizeAgent)
}

#[cfg(target_os = "macos")]
pub use native::MenuBar;

/// No menu bar elsewhere (yet).
#[cfg(not(target_os = "macos"))]
pub struct MenuBar;

#[cfg(not(target_os = "macos"))]
impl MenuBar {
    pub fn new(_ctx: &egui::Context, _window: host::open_windows::No) -> Self {
        Self
    }
    pub fn keep_installed(&mut self) {}
    pub fn set_recent(&mut self, _recent: Vec<(String, PathBuf)>) {}
    pub fn update(&mut self, _state: &dyn Fn(Act) -> ItemState) {}
    pub fn poll(&mut self) -> Vec<Chosen> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod native {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use host::menus::Route;
    use muda::{AboutMetadata, CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
    use ui::shortcut::{accelerator, parse_shortcut};

    use super::{is_toggle, Act, Chosen, Item, ItemState, MENUS, QUIT, SETTINGS};

    enum Shown {
        Plain(MenuItem),
        Check(CheckMenuItem),
    }

    /// A window's menus. They are the app's while it is in front.
    pub struct MenuBar {
        route: Route,
        chosen: HashMap<String, Chosen>,
        items: Vec<(Act, Shown, Option<ItemState>)>,
        /// The folders that were open last, and what they are called.
        recent: Vec<(String, PathBuf)>,
    }

    impl MenuBar {
        /// Those of window number `window`, which is woken when something is chosen. They are
        /// the app's from now on.
        pub fn new(ctx: &egui::Context, window: host::open_windows::No) -> Self {
            let mut new = Self { route: Route::new(ctx, window), chosen: HashMap::new(), items: Vec::new(), recent: Vec::new() };
            new.install();
            new
        }

        /// The window is in front: make these the app's menus unless they are.
        pub fn keep_installed(&mut self) {
            if !self.route.is_installed() {
                self.install();
            }
        }

        /// What Open Recent offers.
        pub fn set_recent(&mut self, recent: Vec<(String, PathBuf)>) {
            if recent != self.recent {
                self.recent = recent;
                if self.route.is_installed() {
                    self.install();
                }
            }
        }

        fn id(&mut self, name: String, chosen: Chosen) -> String {
            let id = self.route.id(name);
            self.chosen.insert(id.clone(), chosen);
            id
        }

        fn plain(&mut self, name: &str, keys: &str, act: Act) -> MenuItem {
            MenuItem::with_id(self.id(format!("{act:?}"), Chosen::Act(act)), name, true, parse_shortcut(keys).and_then(|s| accelerator(&s)))
        }

        fn install(&mut self) {
            (self.chosen, self.items) = (HashMap::new(), Vec::new());
            let menu = Menu::new();
            let line = PredefinedMenuItem::separator;
            let about = AboutMetadata { name: Some("Eshvi".into()), version: Some(env!("CARGO_PKG_VERSION").into()), ..Default::default() };
            let app = Submenu::new("Eshvi", true);
            let _ = app.append_items(&[
                &PredefinedMenuItem::about(Some("About Eshvi"), Some(about)),
                &line(),
                &self.plain("Settings…", SETTINGS.0, SETTINGS.1),
                &line(),
                &PredefinedMenuItem::services(None),
                &line(),
                &PredefinedMenuItem::hide(Some("Hide Eshvi")),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &line(),
                &self.plain("Quit Eshvi", QUIT.0, QUIT.1),
            ]);
            let _ = menu.append(&app);
            let mut window = None;
            for (name, of) in MENUS {
                let sub = Submenu::new(name, true);
                if name == "Window" {
                    let _ = sub.append_items(&[&PredefinedMenuItem::minimize(None), &PredefinedMenuItem::maximize(Some("Zoom")), &PredefinedMenuItem::fullscreen(None), &line()]);
                }
                for i in of {
                    match i {
                        Item::Line => drop(sub.append(&line())),
                        Item::Of(name, keys, act) if is_toggle(*act) => {
                            let id = self.id(format!("{act:?}"), Chosen::Act(*act));
                            let check = CheckMenuItem::with_id(id, name, true, false, parse_shortcut(keys).and_then(|s| accelerator(&s)));
                            let _ = sub.append(&check);
                            self.items.push((*act, Shown::Check(check), None));
                        }
                        // (The latest are at hand.)
                        Item::Of(.., Act::RecentFolders) => drop(sub.append(&self.recent_items())),
                        Item::Of(name, keys, act) => {
                            let plain = self.plain(name, keys, *act);
                            let _ = sub.append(&plain);
                            self.items.push((*act, Shown::Plain(plain), None));
                        }
                    }
                }
                if name == "Window" {
                    let _ = sub.append_items(&[&line(), &PredefinedMenuItem::bring_all_to_front(None)]);
                    window = Some(sub.clone());
                }
                let _ = menu.append(&sub);
            }
            self.route.install(menu, &window.expect("there is one"), None);
        }

        fn recent_items(&mut self) -> Submenu {
            let sub = Submenu::new("Open Recent", true);
            for (i, (name, folder)) in self.recent.clone().into_iter().enumerate() {
                // (`&` marks a letter in muda.)
                let item = MenuItem::with_id(self.id(format!("recent{i}"), Chosen::Folder(folder)), name.replace('&', "&&"), true, None);
                let _ = sub.append(&item);
            }
            let all = self.plain("More…", "", Act::RecentFolders);
            let _ = sub.append_items(&[&PredefinedMenuItem::separator(), &all]);
            self.items.push((Act::RecentFolders, Shown::Plain(all), None));
            sub
        }

        /// Grey out and check the items as things are now.
        pub fn update(&mut self, state: &dyn Fn(Act) -> ItemState) {
            for (act, item, last) in &mut self.items {
                let now = state(*act);
                if *last == Some(now) {
                    continue;
                }
                *last = Some(now);
                match item {
                    Shown::Plain(i) => i.set_enabled(now.enabled),
                    Shown::Check(i) => {
                        i.set_enabled(now.enabled);
                        i.set_checked(now.checked.unwrap_or(false));
                    }
                }
            }
        }

        /// What was chosen since the last time.
        pub fn poll(&mut self) -> Vec<Chosen> {
            let chosen: Vec<Chosen> = self.route.chosen().filter_map(|e| self.chosen.get(&e.id.0).cloned()).collect();
            // (An item with a mark turned it itself, whatever comes of it.)
            for (act, _, last) in &mut self.items {
                if chosen.contains(&Chosen::Act(*act)) {
                    *last = None;
                }
            }
            chosen
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_is_one_and_does_one_thing() {
        let mut seen = std::collections::HashMap::new();
        for (_, items) in &MENUS {
            for item in *items {
                let Of(name, keys, act) = item else { continue };
                if !keys.is_empty() {
                    assert!(ui::shortcut::parse_shortcut(keys).is_some(), "{name}: {keys}");
                    assert_eq!(seen.insert(*keys, *act), None, "{name}: {keys}");
                }
            }
        }
        assert!(!seen.contains_key(SETTINGS.0) && !seen.contains_key(QUIT.0));
    }

    #[test]
    fn keys_find_their_item() {
        use egui::{Key, Modifiers};
        let cmd = Modifiers { mac_cmd: true, command: true, ..Default::default() };
        let shift = Modifiers { shift: true, ..cmd };
        assert_eq!(of_key(Key::S, cmd), Some(Act::Save));
        assert_eq!(of_key(Key::S, shift), Some(Act::SaveAs));
        assert_eq!(of_key(Key::CloseBracket, shift), Some(Act::NextTab));
        assert_eq!(of_key(Key::Comma, cmd), Some(Act::Settings));
        assert_eq!(of_key(Key::Equals, cmd), Some(Act::ZoomIn));
        assert_eq!(of_key(Key::K, cmd), None);
        assert_eq!(of_key(Key::G, Modifiers { ctrl: true, shift: true, ..Default::default() }), Some(Act::SourceControl));
        assert_eq!(of_key(Key::Backtick, Modifiers::CTRL), Some(Act::Terminal));
        assert_eq!(of_key(Key::Backtick, Modifiers { ctrl: true, shift: true, ..Default::default() }), Some(Act::NewTerminal));
        // Vim's own.
        assert_eq!(of_key(Key::W, Modifiers::CTRL), None);
    }
}
