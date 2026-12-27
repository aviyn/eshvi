//! Who has the keyboard (`ui::focus`), and what that is for Neovim.

pub use ui::focus::*;

/// What Neovim runs to put the cursor in the window at the edge the GUI's
/// ⌃`dir` came in from: going up from the panel enters the bottom-most
/// window, going right from the side bar the left-most.
pub fn enter_editor(dir: Dir) -> String {
    format!("999wincmd {}", dir.opposite().letter())
}

/// What a question from Neovim does to the keyboard, given whether Neovim `asks` now, who
/// has the keyboard, and who had it when the question came (`back`). Returns the focus
/// to move to, if any, and the new `back`. The question takes the keyboard for the
/// editor and remembers who had it; once answered, that one gets it back, unless the
/// keyboard was moved meanwhile.
pub fn lend_to_prompt(asks: bool, focus: Focus, back: Option<Focus>) -> (Option<Focus>, Option<Focus>) {
    match back {
        None if asks && focus != Focus::Editor => (Some(Focus::Editor), Some(focus)),
        Some(back) if !asks => ((focus == Focus::Editor).then_some(back), None),
        _ => (None, back),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_from_neovim_borrows_the_keyboard() {
        // The agent had it: the question takes it, and the agent gets it back.
        let (to, back) = lend_to_prompt(true, Focus::Agent(2), None);
        assert_eq!((to, back), (Some(Focus::Editor), Some(Focus::Agent(2))));
        assert_eq!(lend_to_prompt(true, Focus::Editor, back), (None, back), "still asking: nothing moves");
        assert_eq!(lend_to_prompt(false, Focus::Editor, back), (Some(Focus::Agent(2)), None));
        // Every region, the diff view too.
        for f in [Focus::Side, Focus::Problems, Focus::Terminal(1), Focus::Diff] {
            assert_eq!(lend_to_prompt(true, f, None), (Some(Focus::Editor), Some(f)));
        }
        // The editor had it: nothing to give back.
        assert_eq!(lend_to_prompt(true, Focus::Editor, None), (None, None));
        assert_eq!(lend_to_prompt(false, Focus::Editor, None), (None, None));
        // Moved by hand while asked (a click on a terminal): it stays there.
        assert_eq!(lend_to_prompt(false, Focus::Terminal(1), Some(Focus::Agent(2))), (None, None));
    }

    #[test]
    fn entering_the_editor_picks_the_window_at_the_edge_it_came_from() {
        // Up from the panel: the bottom-most window; right from the side bar: the left-most.
        assert_eq!(enter_editor(Dir::Up), "999wincmd j");
        assert_eq!(enter_editor(Dir::Right), "999wincmd h");
        assert_eq!(enter_editor(Dir::Left), "999wincmd l");
        assert_eq!(enter_editor(Dir::Down), "999wincmd k");
    }
}
