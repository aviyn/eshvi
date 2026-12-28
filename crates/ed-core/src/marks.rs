//! Places that stay with their text as it is edited: marks, jumps and the last selection.

use ed_proto::{Edit, FileId, Pos};

/// Where `pos` is after `edit`, as Vim has it: a mark stays with its line, keeps its column
/// when only its own line changes, and is gone (`None`) with its line.
pub fn moved(pos: Pos, edit: &Edit) -> Option<Pos> {
    let (start, old, new) = (edit.start, edit.old_end, edit.new_end);
    if pos.line < start.line || (start.line == old.line && start.line == new.line) {
        return Some(pos);
    }
    if pos.line > old.line {
        return Some(Pos::new(pos.line - old.line + new.line, pos.byte));
    }
    // Lines were put below this one, or the ones below it were deleted.
    let below = |text: &str| text.is_empty() || text.starts_with('\n');
    if pos.line == start.line && below(&edit.removed) && below(&edit.inserted) && (start.byte > 0 || !edit.inserted.is_empty()) {
        return Some(pos);
    }
    // Whole lines were deleted: from a line's start to another's, or from one's end to another's.
    let whole = (start.byte == 0 && old.byte == 0) || (edit.removed.starts_with('\n') && pos.line > start.line);
    if whole && edit.inserted.is_empty() && pos.line < old.line + u32::from(old.byte > 0) {
        return None;
    }
    if pos < start {
        return Some(pos);
    }
    if pos >= old {
        let byte = if pos.line == old.line { pos.byte - old.byte + new.byte } else { pos.byte };
        return Some(Pos::new(new.line, byte));
    }
    if pos.line > start.line && pos.line < old.line && edit.inserted.is_empty() {
        return None;
    }
    // Lines that were replaced by others.
    if start.byte == 0 && pos.line <= new.line && pos.line > start.line {
        return Some(pos);
    }
    Some(start)
}

/// A place in some file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: FileId,
    pub pos: Pos,
}

/// Where a split's `Ctrl-o` and `Ctrl-i` go.
#[derive(Clone, Debug, Default)]
pub struct Jumps {
    places: Vec<Place>,
    /// The one it is at; `places.len()` when it isn't at any.
    at: usize,
    /// Where the last jump was from, for `''`.
    pub previous: Option<Place>,
}

const JUMPS: usize = 100;

impl Jumps {
    /// Something jumps away from `place`.
    pub fn leave(&mut self, place: Place) {
        self.previous = Some(place);
        self.places.retain(|p| (p.file, p.pos.line) != (place.file, place.pos.line));
        self.places.push(place);
        if self.places.len() > JUMPS {
            self.places.remove(0);
        }
        self.at = self.places.len();
    }

    /// The place `by` further (less than 0 is older), when now at `here`.
    pub fn go(&mut self, by: isize, here: Place) -> Option<Place> {
        let to = self.at.checked_add_signed(by).filter(|to| *to < self.places.len())?;
        let place = self.places[to];
        if (place.file, place.pos.line) == (here.file, here.pos.line) {
            // (There is one place for a line.)
            (self.at, self.previous) = (to, Some(here));
            return Some(place);
        }
        if self.at == self.places.len() {
            self.leave(here);
        }
        // (Leaving may have taken an older place on this line out.)
        self.at = self.places.iter().position(|p| *p == place).or_else(|| to.checked_sub(1))?;
        self.previous = Some(here);
        Some(self.places[self.at])
    }

    /// A split shows `file` now; until something jumps, `''` goes to its start.
    pub fn shows(&mut self, file: FileId) {
        if self.previous.is_none_or(|p| p.file != file) {
            self.previous = Some(Place { file, pos: Pos::default() });
        }
    }

    pub fn all(&self) -> &[Place] {
        &self.places
    }

    /// The places in `file`.
    pub fn places(&mut self, file: FileId) -> impl Iterator<Item = &mut Pos> {
        self.places.iter_mut().chain(&mut self.previous).filter(move |p| p.file == file).map(|p| &mut p.pos)
    }

    pub fn edited(&mut self, file: FileId, edit: &Edit) {
        self.places(file).for_each(|pos| *pos = moved(*pos, edit).unwrap_or(edit.start));
    }

    pub fn closed(&mut self, file: FileId) {
        self.places.retain(|p| p.file != file);
        self.previous = self.previous.filter(|p| p.file != file);
        self.at = self.places.len();
    }
}
