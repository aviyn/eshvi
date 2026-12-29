//! `=`, `gq` and `gw`: operators on lines that put them in order.

use std::ops::Range;

use ed_proto::Pos;

use crate::keys::Did;
use crate::scripts::Call;
use crate::{fill, indent, Core};

/// What they have in their numbers for `.`, as `surround::SURROUND` is.
pub const LINES: u64 = 1 << 60;
/// `=`
pub const INDENT: u64 = LINES | 1;
/// `gq`, and `gw`, which leaves the cursor where it is.
pub const FILL: u64 = LINES | 2;
pub const FILL_HERE: u64 = LINES | 3;

impl Core {
    /// Do it, once vimlet is through with the operator and its motion.
    pub(crate) fn tidy(&mut self, call: &Call) -> Did {
        let Call::Operator { id, on } = call else { return Did::Failed };
        let lines = on.from.line as usize..on.last as usize + 1;
        let was = self.file().text.pos(self.keys.was_at.min(self.file().text.len()));
        if *id == INDENT { self.indent_lines(lines) } else { self.fill_lines(lines, was, *id == FILL_HERE) }
        Did::Done
    }

    fn indent_lines(&mut self, lines: Range<usize>) {
        let file = self.file();
        let (id, text, of) = (file.id, &file.text, file.indent);
        let new = indent::cells(text, lines.clone(), of, indent::Kind::of(file.path.as_deref()));
        let changes = lines.clone().zip(new).filter_map(|(line, cells)| Some((text.start(line)..text.first_non_blank(line), of.blanks(cells?)))).collect();
        self.change(id, changes);
        self.move_to(self.on_character(self.file().text.first_non_blank(lines.start)));
    }

    fn fill_lines(&mut self, lines: Range<usize>, was: Pos, stay: bool) {
        let file = self.file();
        let (id, text) = (file.id, &file.text);
        let width = if self.options.textwidth == 0 { 79 } else { self.options.textwidth as usize };
        let old: Vec<String> = lines.clone().map(|line| text.line(line).into_owned()).collect();
        let new = fill::fill(&old, width, file.indent, file.path.as_deref());
        // The cursor stays with its character, however the blanks around that are now.
        let start = text.start(lines.start);
        let at = text.at(was).clamp(start, text.end(lines.end - 1));
        let inked = text.slice(start..at).chars().filter(|c| !c.is_whitespace()).count();
        let whole = start..text.end(lines.end - 1);
        let last = lines.start + new.len().max(1) - 1;
        let new = new.join("\n");
        self.change(id, vec![(whole, new.clone())]);
        let to = if stay {
            let (mut left, mut found) = (inked, new.len());
            for (i, c) in new.char_indices().filter(|(_, c)| !c.is_whitespace()) {
                if left == 0 {
                    found = i;
                    break;
                }
                left -= usize::from(!c.is_whitespace());
            }
            start + found
        } else {
            self.file().text.first_non_blank(last)
        };
        self.move_to(self.on_character(to.min(self.file().text.len())));
    }
}
