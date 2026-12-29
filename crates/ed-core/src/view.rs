//! A split: which file it shows, and its cursor there.

use ed_proto::FileId;
use vimlet::{Capabilities, EditingState, Mode};

use crate::folds::Closed;
use crate::marks::Jumps;
use crate::options::Look;
use crate::text::Text;

pub struct View {
    pub file: FileId,
    /// In bytes from the text's start.
    pub cursor: usize,
    pub selection: Option<vimlet::Selection>,
    /// The mode, and the command being typed.
    pub state: EditingState,
    pub closed: Closed,
    /// The first line that is shown.
    pub top: usize,
    /// How many of that line's rows are above the first that is shown. Only a line that is
    /// longer than the split is high has any.
    pub skip: u32,
    /// The first column that is shown, where lines aren't wrapped.
    pub left: u32,
    pub rows: u32,
    pub columns: u32,
    pub look: Look,
    pub jumps: Jumps,
    /// The column that `j` and `k` keep to, as long as the cursor is still at that byte. After
    /// `$` it is past every line's end.
    pub want: Option<(f32, usize)>,
    /// Where `gj` and `gk` stay, until another command.
    pub x: Option<f32>,
    /// How many lines `Ctrl-d` goes, once a count said.
    pub scroll: Option<u32>,
}

impl View {
    pub fn new(file: FileId, look: Look) -> View {
        let mut jumps = Jumps::default();
        jumps.shows(file);
        View {
            file,
            cursor: 0,
            selection: None,
            state: normal(),
            closed: Closed::default(),
            top: 0,
            skip: 0,
            left: 0,
            rows: 24,
            columns: 80,
            look,
            jumps,
            want: None,
            x: None,
            scroll: None,
        }
    }

    /// The cursor and what is selected aren't inside of a character of its file's text. Where
    /// something is typed, that goes on after it.
    pub fn settle(&mut self, text: &Text) {
        let inserting = matches!(self.state.mode(), Mode::Insert | Mode::Replace);
        let at = text.between_characters(self.cursor, inserting);
        self.want.iter_mut().filter(|(_, of)| *of == self.cursor).for_each(|(_, of)| *of = at);
        self.cursor = at;
        if let Some(selection) = &mut self.selection {
            for at in [&mut selection.anchor.0, &mut selection.cursor.0] {
                *at = text.between_characters(*at, false);
            }
        }
    }
}

pub fn normal() -> EditingState {
    EditingState::new(Mode::Normal, Capabilities::default())
}
