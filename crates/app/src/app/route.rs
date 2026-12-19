//! Who takes an input event: the order `handle_input` offers it in, as a pure function of the
//! event and a snapshot of what its guards ask of the app, so the priority can be tested.
//!
//! The bodies stay in `events.rs`. Four handlers decide by acting on the event (the terminal
//! window, the scroll bars, the bottom panel and agent panel, the diff view); `route_first`
//! sends an event on to them (`Handlers`) and `route_rest` says who has it if none took it.

use egui::{Event, Key, Modifiers, PointerButton};

/// Who has an event.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Route {
    /// The quit dialog reads the keyboard and the mouse itself.
    QuitDialog,
    /// The picker keeps the keys and the mouse while it is open.
    Picker,
    /// The terminal window, the scroll bars, the panels and the diff view, each offered it in turn.
    Handlers,
    /// ⌘C or Ctrl+C with a message dialog up: copied by the dialog, not a key that closes it.
    MessageCopy,
    /// Esc with the Changes popup open: closes it.
    ChangesEsc,
    /// Esc with one of egui's menus or popups open (the explorer's right-click menu, a branch
    /// menu): egui closes it, and the key goes no further (not to a preview, nor Neovim).
    PopupEscape,
    Zoom,
    ToggleSideBar,
    FocusExplorer,
    FocusGit,
    /// An inline field or dialog in the side bar is used (egui's).
    SideField,
    /// ⌃h/j/k/l in the side bar: to the next region.
    SideNavigate,
    /// A key while the side bar's tree has focus.
    SideKey,
    SideCopy,
    /// Typed text with the side bar focused (not a field of it).
    SideText,
    /// Ctrl+F/B scrolls a completion item's documentation.
    CompletionDoc,
    /// Esc in a Markdown preview shown in place.
    PreviewEscape,
    Key,
    Text,
    ImeCommit,
    Copy,
    Cut,
    /// A paste of nothing.
    PasteEmpty,
    Paste,
    /// A press away from Neovim's right-click menu closes it.
    PopupMenuClose,
    /// The release of a press the GUI took.
    SwallowRelease,
    WinbarButton,
    /// A window file tab's "×" (or a middle click on the tab).
    WinbarClose,
    WinbarCloseRelease,
    WinbarTab,
    ProblemsPress,
    ProblemsRelease,
    BranchPress,
    BranchRelease,
    /// A press on an egui popup: its own.
    PopupPress,
    /// The mouse over a Markdown preview: egui's, and a press focuses its window.
    Preview,
    /// A press on the editor with the side bar focused takes the keyboard back.
    FocusEditor,
    Mouse,
    PointerMoved,
    Wheel,
    /// Nothing wants it.
    Ignored,
}

/// What the guards ask of the app for one event (the position ones are for this event's
/// position, or false for an event without one).
#[derive(Default, Clone, Copy)]
pub(super) struct RouteState {
    pub quit_open: bool,
    pub picker_open: bool,
    pub dialog_open: bool,
    pub changes_popup: bool,
    /// One of egui's menus or popups is open.
    pub egui_popup: bool,
    /// The native menu bar is on (it takes ⌘= ⌘- ⌘0 ⌘B and the View items).
    pub menu_bar: bool,
    pub explorer_enabled: bool,
    /// An inline field or dialog of the side bar, or its filter, has egui's focus.
    pub side_wants_keyboard: bool,
    pub focus_side: bool,
    /// The key (with its modifiers) is ⌃h/j/k/l for the focus where it is.
    pub navigation: bool,
    pub explorer_focused: bool,
    /// The side bar shows the explorer (for ⌘C).
    pub side_is_explorer: bool,
    /// A completion item's documentation is taller than its popup.
    pub completion_doc_scrolls: bool,
    pub in_place_preview_focused: bool,
    pub popup_menu_open: bool,
    pub over_popup_menu: bool,
    /// A release that ends a press the GUI took.
    pub swallowing: bool,
    pub over_winbar_button: bool,
    /// On a window tab's "×" (primary) or on the tab (middle).
    pub over_winbar_close: bool,
    pub over_any_winbar_close: bool,
    pub over_own_tab: bool,
    pub over_problems: bool,
    pub over_branch: bool,
    pub over_popup: bool,
    /// Over a preview, and not a separator's reach (a press) or the end of a drag (a release).
    pub over_preview: bool,
    pub mouse_enabled: bool,
}

/// Before the handlers.
pub(super) fn route_first(st: &RouteState, picker_takes: bool) -> Route {
    if st.quit_open {
        Route::QuitDialog
    } else if st.picker_open && picker_takes {
        Route::Picker
    } else {
        Route::Handlers
    }
}

fn zoom_key(key: Key) -> bool {
    matches!(key, Key::Equals | Key::Plus | Key::Minus | Key::Num0)
}

/// After the handlers, which didn't take it.
pub(super) fn route_rest(ev: &Event, st: &RouteState) -> Route {
    if st.dialog_open && crate::messages::is_copy(ev) {
        return Route::MessageCopy;
    }
    if st.changes_popup && matches!(ev, Event::Key { key: Key::Escape, pressed: true, .. }) {
        return Route::ChangesEsc;
    }
    if st.egui_popup && matches!(ev, Event::Key { key: Key::Escape, pressed: true, .. }) {
        return Route::PopupEscape;
    }
    let plain = |m: &Modifiers| !m.any();
    match ev {
        Event::Key { key, pressed: true, modifiers, .. }
            if (modifiers.ctrl || (modifiers.mac_cmd && !st.menu_bar)) && zoom_key(*key) =>
        {
            Route::Zoom
        }
        Event::Key { key: Key::B, pressed: true, modifiers, .. }
            if modifiers.mac_cmd && !modifiers.shift && st.explorer_enabled && !st.menu_bar =>
        {
            Route::ToggleSideBar
        }
        Event::Key { key: Key::E, pressed: true, modifiers, .. } if modifiers.mac_cmd && modifiers.shift && st.explorer_enabled => {
            Route::FocusExplorer
        }
        Event::Key { key: Key::G, pressed: true, modifiers, .. }
            if modifiers.ctrl && modifiers.shift && !modifiers.mac_cmd && !modifiers.alt && st.explorer_enabled && !st.menu_bar =>
        {
            Route::FocusGit
        }
        Event::Key { .. } | Event::Text(_) | Event::Ime(_) | Event::Paste(_) if st.side_wants_keyboard => Route::SideField,
        Event::Key { .. } if st.focus_side && st.navigation => Route::SideNavigate,
        Event::Key { pressed: true, .. } if st.explorer_focused => Route::SideKey,
        Event::Copy if st.explorer_focused && st.side_is_explorer => Route::SideCopy,
        Event::Text(_) | Event::Ime(_) | Event::Paste(_) if st.focus_side => Route::SideText,
        Event::Key { key: Key::F | Key::B, pressed: true, modifiers, .. }
            if modifiers.ctrl && !modifiers.shift && st.completion_doc_scrolls =>
        {
            Route::CompletionDoc
        }
        Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if plain(modifiers) && st.in_place_preview_focused => {
            Route::PreviewEscape
        }
        Event::Key { pressed: true, .. } => Route::Key,
        Event::Text(_) => Route::Text,
        Event::Ime(egui::ImeEvent::Commit(_)) => Route::ImeCommit,
        Event::Copy => Route::Copy,
        Event::Cut => Route::Cut,
        Event::Paste(text) if text.is_empty() => Route::PasteEmpty,
        Event::Paste(_) => Route::Paste,
        Event::PointerButton { pressed: true, .. } if st.popup_menu_open && !st.over_popup_menu => Route::PopupMenuClose,
        Event::PointerButton { pressed: false, .. } if st.swallowing => Route::SwallowRelease,
        Event::PointerButton { button: PointerButton::Primary, .. } if st.over_winbar_button => Route::WinbarButton,
        Event::PointerButton { pressed: true, .. } if st.over_winbar_close => Route::WinbarClose,
        Event::PointerButton { pressed: false, .. } if st.over_any_winbar_close => Route::WinbarCloseRelease,
        Event::PointerButton { button: PointerButton::Primary, .. } if st.over_own_tab => Route::WinbarTab,
        Event::PointerButton { pressed: true, button: PointerButton::Primary, .. } if st.over_problems => Route::ProblemsPress,
        Event::PointerButton { pressed: false, .. } if st.over_problems => Route::ProblemsRelease,
        Event::PointerButton { pressed: true, button: PointerButton::Primary, .. } if st.over_branch => Route::BranchPress,
        Event::PointerButton { pressed: false, .. } if st.over_branch => Route::BranchRelease,
        Event::PointerButton { pressed: true, .. } if st.over_popup => Route::PopupPress,
        Event::PointerButton { .. } if st.over_preview => Route::Preview,
        Event::PointerButton { pressed: true, .. } if st.focus_side => Route::FocusEditor,
        Event::PointerButton { .. } if st.mouse_enabled => Route::Mouse,
        Event::PointerMoved(_) => Route::PointerMoved,
        Event::MouseWheel { .. } if st.mouse_enabled => Route::Wheel,
        _ => Route::Ignored,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Event, Key, Modifiers, PointerButton};

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn press(button: PointerButton) -> Event {
        Event::PointerButton { pos: pos2(5.0, 5.0), button, pressed: true, modifiers: Modifiers::NONE }
    }

    fn release(button: PointerButton) -> Event {
        Event::PointerButton { pos: pos2(5.0, 5.0), button, pressed: false, modifiers: Modifiers::NONE }
    }

    #[test]
    fn the_quit_dialog_is_first_even_over_an_open_picker() {
        let st = RouteState { quit_open: true, picker_open: true, ..Default::default() };
        assert_eq!(route_first(&st, true), Route::QuitDialog);
        assert_eq!(route_first(&st, true), Route::QuitDialog);
    }

    #[test]
    fn an_open_picker_keeps_keys_and_mouse_from_everything_after() {
        let st = RouteState { picker_open: true, ..Default::default() };
        assert_eq!(route_first(&st, true), Route::Picker);
        // What it doesn't take goes on (a focus event, say).
        assert_eq!(route_first(&st, false), Route::Handlers);
        assert_eq!(route_first(&RouteState::default(), true), Route::Handlers);
    }

    #[test]
    fn a_message_dialog_copies_before_the_changes_popup_and_the_keys() {
        let st = RouteState { dialog_open: true, changes_popup: true, ..Default::default() };
        assert_eq!(route_rest(&Event::Copy, &st), Route::MessageCopy);
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::NONE), &st), Route::ChangesEsc);
        let none = RouteState::default();
        assert_eq!(route_rest(&Event::Copy, &none), Route::Copy);
    }

    #[test]
    fn esc_closes_the_changes_popup_before_it_reaches_neovim() {
        let st = RouteState { changes_popup: true, ..Default::default() };
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::NONE), &st), Route::ChangesEsc);
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::NONE), &RouteState::default()), Route::Key);
    }

    #[test]
    fn esc_closes_an_egui_menu_and_goes_no_further() {
        // (Not even to an in-place preview, which it would leave, or the explorer.)
        let st = RouteState { egui_popup: true, in_place_preview_focused: true, explorer_focused: true, ..Default::default() };
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::NONE), &st), Route::PopupEscape);
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::SHIFT), &st), Route::PopupEscape);
        assert_eq!(route_rest(&key(Key::A, Modifiers::NONE), &RouteState { egui_popup: true, ..Default::default() }), Route::Key);
        let closed = RouteState { in_place_preview_focused: true, ..Default::default() };
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::NONE), &closed), Route::PreviewEscape);
    }

    #[test]
    fn shortcuts_of_the_app_come_before_the_side_bar_and_neovim() {
        let st = RouteState { explorer_enabled: true, explorer_focused: true, ..Default::default() };
        assert_eq!(route_rest(&key(Key::Minus, Modifiers::CTRL), &st), Route::Zoom);
        let cmd = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
        assert_eq!(route_rest(&key(Key::B, cmd), &st), Route::ToggleSideBar);
        // With the menu bar its View items do these, and the key is Neovim's.
        let bar = RouteState { menu_bar: true, ..st };
        assert_eq!(route_rest(&key(Key::Minus, cmd), &bar), Route::SideKey);
        assert_eq!(route_rest(&key(Key::B, cmd), &bar), Route::SideKey);
    }

    #[test]
    fn a_field_in_the_side_bar_has_the_keys_before_its_tree_and_neovim() {
        let st = RouteState { side_wants_keyboard: true, explorer_focused: true, focus_side: true, ..Default::default() };
        assert_eq!(route_rest(&key(Key::A, Modifiers::NONE), &st), Route::SideField);
        assert_eq!(route_rest(&Event::Text("a".into()), &st), Route::SideField);
        let tree = RouteState { side_wants_keyboard: false, ..st };
        assert_eq!(route_rest(&key(Key::A, Modifiers::NONE), &tree), Route::SideKey);
        assert_eq!(route_rest(&Event::Text("a".into()), &tree), Route::SideText);
    }

    #[test]
    fn navigation_from_the_side_bar_comes_before_its_keys() {
        let st = RouteState { focus_side: true, navigation: true, explorer_focused: true, ..Default::default() };
        assert_eq!(route_rest(&key(Key::H, Modifiers::CTRL), &st), Route::SideNavigate);
    }

    #[test]
    fn keys_go_to_neovim_when_nothing_else_has_the_keyboard() {
        let st = RouteState::default();
        assert_eq!(route_rest(&key(Key::A, Modifiers::NONE), &st), Route::Key);
        assert_eq!(route_rest(&Event::Text("a".into()), &st), Route::Text);
        assert_eq!(route_rest(&Event::Paste(String::new()), &st), Route::PasteEmpty);
        assert_eq!(route_rest(&Event::Paste("x".into()), &st), Route::Paste);
        assert_eq!(route_rest(&Event::Cut, &st), Route::Cut);
        // Esc in an in-place preview leaves it, first.
        let preview = RouteState { in_place_preview_focused: true, ..st };
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::NONE), &preview), Route::PreviewEscape);
        assert_eq!(route_rest(&key(Key::Escape, Modifiers::SHIFT), &preview), Route::Key);
    }

    #[test]
    fn a_press_closes_neovims_menu_before_anything_under_the_pointer() {
        let st = RouteState { popup_menu_open: true, over_popup: true, over_problems: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&press(PointerButton::Primary), &st), Route::PopupMenuClose);
        // On the menu itself the press goes on.
        let on = RouteState { over_popup_menu: true, ..st };
        assert_eq!(route_rest(&press(PointerButton::Primary), &on), Route::ProblemsPress);
    }

    #[test]
    fn a_press_over_a_popup_is_the_popups_before_a_preview_or_the_editor() {
        let st = RouteState { over_popup: true, over_preview: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&press(PointerButton::Primary), &st), Route::PopupPress);
        let no_popup = RouteState { over_popup: false, ..st };
        assert_eq!(route_rest(&press(PointerButton::Primary), &no_popup), Route::Preview);
        let editor = RouteState { over_preview: false, ..no_popup };
        assert_eq!(route_rest(&press(PointerButton::Primary), &editor), Route::Mouse);
        assert_eq!(route_rest(&Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::Vec2::Y, modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel }, &editor), Route::Wheel);
    }

    #[test]
    fn the_winbar_and_status_bar_buttons_come_before_the_editor() {
        let st = RouteState { over_winbar_button: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&press(PointerButton::Primary), &st), Route::WinbarButton);
        assert_eq!(route_rest(&release(PointerButton::Primary), &st), Route::WinbarButton);
        // A secondary press on it isn't the button's.
        assert_eq!(route_rest(&press(PointerButton::Secondary), &st), Route::Mouse);
        let tab = RouteState { over_own_tab: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&press(PointerButton::Primary), &tab), Route::WinbarTab);
        let branch = RouteState { over_branch: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&press(PointerButton::Primary), &branch), Route::BranchPress);
        assert_eq!(route_rest(&release(PointerButton::Primary), &branch), Route::BranchRelease);
    }

    #[test]
    fn the_release_of_a_swallowed_press_is_not_neovims() {
        let st = RouteState { swallowing: true, over_winbar_button: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&release(PointerButton::Primary), &st), Route::SwallowRelease);
    }

    #[test]
    fn a_press_on_the_editor_with_the_side_bar_focused_only_takes_the_keyboard_back() {
        let st = RouteState { focus_side: true, mouse_enabled: true, ..Default::default() };
        assert_eq!(route_rest(&press(PointerButton::Primary), &st), Route::FocusEditor);
        assert_eq!(route_rest(&release(PointerButton::Primary), &st), Route::Mouse);
    }

    #[test]
    fn the_mouse_is_ignored_while_neovim_has_it_off() {
        let st = RouteState::default();
        assert_eq!(route_rest(&press(PointerButton::Primary), &st), Route::Ignored);
    }
}
