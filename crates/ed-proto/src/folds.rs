//! Folds: lines that can be hidden under the line before them.

use crate::Edit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fold {
    /// The line that stays, and the last one that is hidden under it.
    pub first: u32,
    pub last: u32,
    /// There is nothing on the last line but the end of it (`}`), so that can be shown after
    /// the first.
    pub closes: bool,
}

impl Fold {
    /// Lines up to `last` that belong to `first`. A last line that ends them goes with them,
    /// unless there is more on it (`} else {`): that one stays. `None` if none is left.
    ///
    /// `line` gives a line's text.
    pub fn new(first: usize, mut last: usize, line: impl Fn(usize) -> String) -> Option<Fold> {
        while last > first && line(last).trim().is_empty() {
            last -= 1;
        }
        if last <= first {
            return None;
        }
        let blanks = |text: &str| text.len() - text.trim_start().len();
        let end = line(last);
        let mut closes = false;
        if blanks(&end) <= blanks(&line(first)) {
            closes = only_ends(&end);
            if !closes && end.trim_start().starts_with([')', ']', '}']) {
                last -= 1;
            }
        }
        (last > first).then_some(Fold { first: first as u32, last: last as u32, closes })
    }

    /// Where it is after `edit`, or `None` when its first line is gone, or nothing is left
    /// under it.
    pub fn moved(self, edit: &Edit) -> Option<Fold> {
        let (start, old, new) = (edit.start, edit.old_end, edit.new_end);
        let to = |line: u32| match line {
            _ if line < start.line => Some(line),
            _ if line > old.line => Some(line - old.line + new.line),
            // The change is before this line's text.
            _ if line == old.line && old.byte == 0 => Some(new.line),
            _ if line == start.line => (start.byte > 0 || line == old.line || !edit.inserted.is_empty()).then_some(line),
            _ if line == old.line => Some(new.line),
            _ => (!edit.inserted.is_empty()).then_some(line.min(new.line)),
        };
        let first = to(self.first)?;
        let last = to(self.last).unwrap_or_else(|| if start.byte == 0 { start.line.saturating_sub(1) } else { start.line });
        (last > first).then_some(Fold { first, last, ..self })
    }
}

/// A block that a split shows some of: a line, and the ones under it that are indented more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scope {
    /// The line that it belongs to, and its last one, which may be what ends it.
    pub first: u32,
    pub last: u32,
    /// Its edge: how many cells its first line is indented.
    pub column: u32,
}

/// Words that end a block, in the languages that have such.
const ENDS: [&str; 27] = [
    "end", "fi", "done", "esac", "endif", "#endif", "`endif", "endfor", "endwhile", "endcase", "endmodule", "endfunction", "endtask", "endclass", "endpackage",
    "endinterface", "endgenerate", "endprogram", "endproperty", "endsequence", "endgroup", "endclocking", "endchecker", "endprimitive", "endspecify", "endtable",
    "endforeach",
];

/// Whether there is nothing on a line but the end of a block: `});`, `end`, `</p>`.
pub fn only_ends(line: &str) -> bool {
    let line = line.trim();
    if let Some(tag) = line.strip_prefix("</") {
        return tag.find('>') == Some(tag.len().wrapping_sub(1));
    }
    let word = line.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '#' | '`' | '_')).unwrap_or(line.len());
    let rest = if ENDS.contains(&&line[..word]) {
        let rest = line[word..].trim_start();
        // (SystemVerilog's `end : name`.)
        match rest.strip_prefix(':') {
            Some(name) => name.trim_start().trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$')),
            None => rest,
        }
    } else if line.starts_with([')', ']', '}']) {
        line
    } else {
        return false;
    };
    let rest = rest.trim_start_matches(|c: char| matches!(c, ')' | ']' | '}' | ';' | ',') || c.is_whitespace());
    rest.is_empty() || ["//", "/*", "--", "#"].iter().any(|c| rest.starts_with(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pos;

    #[test]
    fn what_only_ends_a_block() {
        for line in ["}", "  });", "],", "end", "end)", "endmodule : top", "end : loop // x", "fi", "</div>", "} // namespace a", "#endif  // A_H", "`endif"] {
            assert!(only_ends(line), "{line}");
        }
        for line in ["", "} else {", "end else begin", "}).then(", "ending", "end = 5", "</a><b>", "</", "x }", "} while (x);", "#define X"] {
            assert!(!only_ends(line), "{line}");
        }
    }

    #[test]
    fn the_last_line_goes_along_or_stays() {
        let fold = |text: &str| {
            let lines: Vec<&str> = text.split('\n').collect();
            Fold::new(0, lines.len() - 1, |l| lines[l].to_owned()).map(|f| (f.last, f.closes))
        };
        assert_eq!(fold("if a {\n  b\n}"), Some((2, true)));
        assert_eq!(fold("do {\n  b\n} while (c);"), Some((1, false)));
        assert_eq!(fold("def f():\n  g(\n  )\n\n"), Some((2, false)));
        assert_eq!(fold("if a {\n} else {"), None);
        assert_eq!(fold("a\n\n"), None);
    }

    #[test]
    fn folds_move_with_their_lines() {
        let after = |start: (u32, u32), old: (u32, u32), new: (u32, u32), inserted: &str| {
            let pos = |(line, byte)| Pos::new(line, byte);
            let edit = Edit { start: pos(start), old_end: pos(old), new_end: pos(new), at: 0, removed: String::new(), inserted: inserted.into() };
            Fold { first: 3, last: 6, closes: true }.moved(&edit).map(|f| (f.first, f.last))
        };
        // Above it, right above it, on its first line, inside, at its end, and below.
        assert_eq!(after((0, 0), (0, 0), (2, 0), "\n\n"), Some((5, 8)));
        assert_eq!(after((3, 0), (3, 0), (4, 0), "x\n"), Some((4, 7)));
        assert_eq!(after((3, 0), (3, 0), (3, 1), "x"), Some((3, 6)));
        assert_eq!(after((3, 4), (3, 4), (4, 0), "\n"), Some((3, 7)));
        assert_eq!(after((4, 0), (6, 0), (4, 0), ""), Some((3, 4)));
        assert_eq!(after((6, 1), (6, 1), (7, 1), "\nx"), Some((3, 6)));
        assert_eq!(after((7, 0), (9, 0), (7, 0), ""), Some((3, 6)));
        // Deleted: all of it, its first line, its last ones, and what is under it.
        assert_eq!(after((3, 0), (7, 0), (3, 0), ""), None);
        assert_eq!(after((3, 0), (4, 0), (3, 0), ""), None);
        assert_eq!(after((5, 0), (8, 0), (5, 0), ""), Some((3, 4)));
        assert_eq!(after((2, 5), (6, 1), (2, 5), ""), None);
        assert_eq!(after((3, 5), (6, 1), (3, 5), ""), None);
        // Its lines replaced by as many or fewer others.
        assert_eq!(after((4, 0), (5, 3), (4, 3), "abc"), Some((3, 5)));
    }
}
