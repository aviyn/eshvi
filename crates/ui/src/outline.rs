//! How the Outline is shown and hidden, and who has the keyboard then.

use crate::explorer_view::ExplorerView;
use crate::side_bar::SideView;

/// The side bar as the Outline's commands see it: whether it is shown, its view, the Outline
/// unfolded, and who has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutlineState {
    pub visible: bool,
    pub view: SideView,
    pub open: bool,
    /// The side bar has the keyboard.
    pub focused: bool,
    /// ...and it is the Outline that has it.
    pub in_outline: bool,
}

impl OutlineState {
    pub fn of(e: &ExplorerView, side: SideView) -> Self {
        Self { visible: e.visible, view: side, open: e.outline_open, focused: e.focused, in_outline: e.outline_has_keyboard() }
    }

    /// Have the side bar so. Whether it has the keyboard; else that is the editor's.
    pub fn set(self, e: &mut ExplorerView, side: &mut SideView) -> bool {
        (e.visible, *side, e.outline_open) = (self.visible, self.view, self.open);
        if self.in_outline {
            e.focus_outline();
        }
        self.in_outline || self.focused
    }

    fn shown(self) -> bool {
        self.visible && self.view == SideView::Explorer
    }

    /// The Outline can be seen.
    pub fn is_open(self) -> bool {
        self.shown() && self.open
    }

    /// Unfolded in the Explorer.
    pub fn show(self) -> Self {
        Self { visible: true, view: SideView::Explorer, open: true, ..self }
    }

    /// Folded: it has no keyboard either.
    pub fn hide(self) -> Self {
        Self { open: false, focused: self.focused && !self.in_outline, in_outline: false, ..self }
    }

    /// With the keyboard; again: back to the editor.
    pub fn focus(self) -> Self {
        if self.shown() && self.in_outline {
            return Self { focused: false, in_outline: false, ..self };
        }
        Self { focused: true, in_outline: true, ..self.show() }
    }

    /// Folded if it is showing, else shown.
    pub fn toggle(self) -> Self {
        if self.is_open() { self.hide() } else { self.show() }
    }

    pub fn command(self, action: &str) -> Self {
        match action {
            "show" => self.show(),
            "hide" => self.hide(),
            "focus" => self.focus(),
            _ => self.toggle(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIDDEN: OutlineState = OutlineState { visible: false, view: SideView::Explorer, open: true, focused: false, in_outline: false };

    #[test]
    fn focus_shows_the_explorer_unfolds_the_pane_and_takes_the_keyboard_and_again_gives_it_back() {
        // From Source Control with the side bar hidden and the pane folded.
        let s = OutlineState { view: SideView::Git, open: false, ..HIDDEN };
        let on = s.command("focus");
        assert_eq!(on, OutlineState { visible: true, view: SideView::Explorer, open: true, focused: true, in_outline: true });
        let back = on.command("focus");
        assert_eq!((back.visible, back.focused, back.in_outline, back.open), (true, false, false, true));
        // The files list having the keyboard: focus moves it to the Outline.
        let files = OutlineState { visible: true, focused: true, ..HIDDEN };
        assert!(files.command("focus").in_outline);
    }

    #[test]
    fn toggle_hide_and_show_fold_and_unfold_without_taking_the_keyboard() {
        let shown = OutlineState { visible: true, ..HIDDEN };
        let folded = shown.command("toggle");
        assert!(!folded.open && folded.visible);
        assert_eq!(folded.command("toggle"), shown, "again: back");
        assert_eq!(shown.command("hide"), folded);
        assert_eq!(folded.command("show"), shown);
        // Not showing (the side bar hidden): toggle shows it, open.
        assert_eq!(HIDDEN.command("toggle"), OutlineState { visible: true, ..HIDDEN });
        // Folding it while it has the keyboard gives the keyboard back.
        let held = OutlineState { visible: true, focused: true, in_outline: true, ..HIDDEN };
        let folded = held.command("hide");
        assert!(!folded.focused && !folded.in_outline);
        // (The files having it stay having it.)
        let files = OutlineState { visible: true, focused: true, ..HIDDEN };
        assert!(files.command("hide").focused);
    }
}
