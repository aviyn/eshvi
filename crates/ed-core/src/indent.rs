//! Where lines should start (`=`): by the brackets and words that they are between, such as
//! `begin` and `end`. Nothing else is known of a language here; its server's `:Format` knows more.

use std::ops::Range;

use crate::options::Indent;
use crate::text::Text;

/// What a language has.
#[derive(Clone, Copy, Debug)]
pub struct Kind {
    family: Family,
    /// A comment to the line's end.
    comment: &'static [&'static str],
    /// `/* */`
    block_comments: bool,
    /// `'` goes around texts, not only single characters.
    single: bool,
    /// Texts that can go over several lines are between these.
    long: &'static [(&'static str, &'static str)],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// `if (a) b;` can go on in the next line.
    C,
    /// Only brackets count.
    Brackets,
    Verilog,
    Lua,
    Shell,
    /// The blanks are the program: lines keep their places to each other.
    Python,
    /// Not known. The same.
    Other,
    /// Tabs mean something.
    Untouched,
}

impl Kind {
    pub fn of(path: Option<&str>) -> Kind {
        let name = path.map_or("", |p| p.rsplit('/').next().unwrap_or(p));
        let ending = name.rsplit_once('.').map_or(name, |(_, e)| e);
        let c = Kind { family: Family::C, comment: &["//"], block_comments: true, single: false, long: &[] };
        match ending {
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" | "java" | "cs" | "glsl" | "php" => c,
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "dart" => Kind { single: true, long: &[("`", "`")], ..c },
            "rs" | "swift" | "kt" | "zig" | "json" | "jsonc" | "proto" => Kind { family: Family::Brackets, ..c },
            "go" => Kind { family: Family::Brackets, long: &[("`", "`")], ..c },
            "css" | "scss" | "less" => Kind { family: Family::Brackets, single: true, ..c },
            "tcl" | "sdc" | "xdc" | "toml" | "nix" | "tf" => Kind { family: Family::Brackets, comment: &["#"], block_comments: false, ..c },
            "sv" | "svh" | "v" | "vh" | "sva" => Kind { family: Family::Verilog, ..c },
            "lua" => Kind { family: Family::Lua, comment: &["--"], block_comments: false, single: true, long: &[("--[[", "]]"), ("[[", "]]")] },
            "sh" | "bash" | "zsh" | "bashrc" | "zshrc" => Kind { family: Family::Shell, comment: &["#"], block_comments: false, single: true, long: &[] },
            "py" | "pyi" => Kind { family: Family::Python, comment: &["#"], block_comments: false, single: true, long: &[("\"\"\"", "\"\"\""), ("'''", "'''")] },
            "mk" | "Makefile" | "makefile" | "GNUmakefile" => Kind { family: Family::Untouched, ..c },
            _ => Kind { family: Family::Other, comment: &[], block_comments: false, ..c },
        }
    }
}

/// What counts in a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    /// By its closing one.
    Open(&'static str),
    Close(&'static str),
}

/// What a line is made of, for this.
#[derive(Default)]
struct Read {
    signs: Vec<Sign>,
    /// How many of them are closing ones that it starts with.
    leading: usize,
    /// It starts with an opening one (after those).
    opens: bool,
    /// Its first word, after the closing ones and `else`.
    first: String,
    /// The last sign or word that is no comment.
    last: String,
    /// It has something that isn't a comment.
    code: bool,
}

/// What is around the place that was read to.
struct Around {
    closed_by: &'static str,
    /// The cells that the line it was opened in starts with.
    of: usize,
    /// What the lines in it start with, once there was one.
    inner: Option<usize>,
    /// It was opened in a line that begins as `if` does.
    control: bool,
    /// There was a `case x:` in it.
    labels: bool,
}

/// The cells that each of `lines` should start with; `None` for one that stays as it is.
pub fn cells(text: &Text, lines: Range<usize>, of: Indent, kind: Kind) -> Vec<Option<usize>> {
    match kind.family {
        Family::Untouched => return vec![None; lines.len()],
        Family::Python | Family::Other => return together(text, lines, of, kind),
        _ => {}
    }
    let width = of.width();
    let mut new = Vec::with_capacity(lines.len());
    let mut around: Vec<Around> = Vec::new();
    let (mut top, mut within) = (None, None);
    // How many levels the next line is further in, as after `if (a)`, and what it is that.
    let mut hangs = 0;
    for line in 0..lines.end {
        let content = text.line(line);
        let old = of.cells(&content);
        let inside = within.is_some();
        let read = read(&content, kind, &mut within);
        let mut now = old;
        let trimmed = content.trim();
        if !trimmed.is_empty() && !inside {
            let closed = (0..read.leading).filter_map(|i| close(&mut around, read.signs[i])).last();
            let place = match (&closed, around.last()) {
                (Some(one), _) => one.of,
                (None, Some(one)) => one.inner.unwrap_or(one.of + width) + if one.labels && !is_label(trimmed, kind) { width } else { 0 },
                (None, None) => top.unwrap_or(0),
            };
            // (`{` below `if (a)` is where that is.)
            let hanging = closed.is_none() && (hangs > 0 && !read.opens || goes_on(trimmed, kind, in_round(&around)));
            let place = place + if hanging { width * hangs.max(1) } else { 0 };
            let kept = trimmed.starts_with('#') && kind.family == Family::C;
            if lines.contains(&line) && !kept {
                now = place;
            }
            // (Those before the first line to change say how it is done here.)
            if closed.is_none() && !hanging && read.code && !kept {
                match around.last_mut() {
                    Some(one) => {
                        one.inner.get_or_insert(now);
                        one.labels |= is_label(trimmed, kind);
                    }
                    None => drop(top.get_or_insert(now)),
                }
            }
        }
        if lines.contains(&line) {
            new.push((!inside && !trimmed.is_empty()).then_some(now));
        }
        if !read.code {
            continue;
        }
        let control = is_control(&read.first, kind);
        let mut ended_control = false;
        for sign in &read.signs[if inside { 0 } else { read.leading }..] {
            match sign {
                Sign::Open(closed_by) => around.push(Around { closed_by, of: now, inner: None, control, labels: false }),
                sign => ended_control = close(&mut around, *sign).is_some_and(|one| one.control && one.closed_by == ")"),
            }
        }
        let alone = matches!(read.last.as_str(), "else" | "do" | "always_comb" | "always_latch" | "initial" | "final" | "always") && matches!(kind.family, Family::C | Family::Verilog);
        let goes_on = matches!(read.last.as_str(), "=" | "+" | "-" | "*" | "/" | "|" | "&" | "?" | "<" | "^") && kind.family != Family::Shell && !in_round(&around);
        hangs = if (read.last == ")" && ended_control) || alone {
            hangs + 1
        } else {
            usize::from(goes_on)
        };
    }
    new
}

/// Close what `sign` does. What was opened in it and not closed is no more either.
fn close(around: &mut Vec<Around>, sign: Sign) -> Option<Around> {
    let Sign::Close(name) = sign else { return None };
    let at = around.iter().rposition(|one| one.closed_by == name)?;
    around.truncate(at + 1);
    around.pop()
}

/// Whether what it begins can go on with one more line, without a bracket.
fn is_control(word: &str, kind: Kind) -> bool {
    match kind.family {
        Family::C => matches!(word, "if" | "for" | "while" | "foreach" | "switch"),
        Family::Verilog => matches!(word, "if" | "for" | "while" | "foreach" | "repeat" | "always" | "always_ff" | "always_latch" | "forever"),
        _ => false,
    }
}

/// `case x:` and `default:`, after which lines are further in.
fn is_label(line: &str, kind: Kind) -> bool {
    let word = |word: &str| line.strip_prefix(word).is_some_and(|rest| rest.starts_with([' ', ':', '\t', '(', '\'']));
    kind.family == Family::C && line.contains(':') && (word("case") || word("default"))
}

/// Whether it is between brackets that have only a part of a line in them.
fn in_round(around: &[Around]) -> bool {
    around.last().is_some_and(|one| matches!(one.closed_by, ")" | "]"))
}

/// Whether a line that starts so goes on with the one before. (`round`: in brackets there are
/// only such lines.)
fn goes_on(line: &str, kind: Kind, round: bool) -> bool {
    let call = line.starts_with('.') && !line.starts_with("..") && kind.family != Family::Verilog;
    call || !round && ["&&", "||", "? "].iter().any(|sign| line.starts_with(sign))
}

/// The same for a language where only its writer knows: the lines move together, to where the one
/// before them is.
fn together(text: &Text, lines: Range<usize>, of: Indent, kind: Kind) -> Vec<Option<usize>> {
    let blank = |line: &usize| text.first_non_blank(*line) >= text.end(*line);
    let start = |line: usize| of.cells(&text.line(line));
    let first = lines.clone().find(|l| !blank(l));
    let before = (0..lines.start).rev().find(|l| !blank(l));
    let (Some(first), Some(before)) = (first, before) else { return vec![None; lines.len()] };
    let opened = kind.family == Family::Python && read(&text.line(before), kind, &mut None).last == ":";
    let to = start(before) + if opened { of.width() } else { 0 };
    let is = start(first);
    // (Further out is as good: a block has ended there.)
    if is <= to && is.is_multiple_of(of.width()) && !opened {
        return vec![None; lines.len()];
    }
    lines.map(|l| (!blank(&l)).then(|| (start(l) + to).saturating_sub(is))).collect()
}

/// Read a line. `within`: what ends the text or comment that the last one left open.
fn read(line: &str, kind: Kind, within: &mut Option<&'static str>) -> Read {
    let mut read = Read::default();
    let mut rest = line;
    let mut before = String::new();
    while !rest.is_empty() {
        if let Some(end) = *within {
            let Some(at) = rest.find(end) else { return read };
            rest = &rest[at + end.len()..];
            *within = None;
            continue;
        }
        if let Some(&(start, end)) = kind.long.iter().find(|(start, _)| rest.starts_with(start)) {
            (*within, rest) = (Some(end), &rest[start.len()..]);
            read.word("\"");
            continue;
        }
        if kind.comment.iter().any(|c| rest.starts_with(c)) && (kind.family != Family::Shell || rest.len() == line.len() || line[..line.len() - rest.len()].ends_with([' ', '\t', ';'])) {
            return read;
        }
        if kind.block_comments && rest.starts_with("/*") {
            (*within, rest) = (Some("*/"), &rest[2..]);
            continue;
        }
        let c = rest.chars().next().expect("there is one");
        if c == '"' || (c == '\'' && (kind.single || kind.family != Family::Verilog && is_character(rest))) {
            rest = after_text(rest, c);
            read.word("\"");
            continue;
        }
        if c.is_alphanumeric() || matches!(c, '_' | '$' | '`') {
            let end = rest[c.len_utf8()..].find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).map_or(rest.len(), |i| i + c.len_utf8());
            let word = &rest[..end];
            for sign in signs(word, &before, &read, kind, line) {
                read.sign(sign);
            }
            read.word(word);
            (before, rest) = (word.to_owned(), &rest[end..]);
            continue;
        }
        match c {
            '(' => read.sign(Sign::Open(")")),
            '[' => read.sign(Sign::Open("]")),
            '{' => read.sign(Sign::Open("}")),
            ')' => read.sign(Sign::Close(")")),
            ']' => read.sign(Sign::Close("]")),
            '}' => read.sign(Sign::Close("}")),
            _ => {}
        }
        if !c.is_whitespace() {
            // (`++`, `=>` and `<=` of a line's end don't matter here: it is their last sign.)
            let twice = read.last == c.to_string() && matches!(c, '+' | '-' | '*' | '/');
            read.last = if twice { String::new() } else { c.to_string() };
            read.code = true;
        }
        rest = &rest[c.len_utf8()..];
    }
    read
}

impl Read {
    fn sign(&mut self, sign: Sign) {
        if self.first.is_empty() || self.first == "else" {
            match sign {
                Sign::Close(_) if !self.opens && self.leading == self.signs.len() && self.first.is_empty() && (!self.code || self.leading > 0) => self.leading += 1,
                Sign::Open(_) if self.leading == self.signs.len() && (!self.code || self.leading > 0) => self.opens = true,
                _ => {}
            }
        }
        self.signs.push(sign);
        self.code = true;
    }

    fn word(&mut self, word: &str) {
        // (After `} else` and `end` comes what counts.)
        if self.first.is_empty() && self.signs.len() == self.leading && !word.starts_with("end") || self.first == "else" {
            self.first = word.to_owned();
        }
        self.last = word.to_owned();
        self.code = true;
    }
}

/// `'x'` or `'\n'`, and not what `'a` is in Rust.
fn is_character(text: &str) -> bool {
    let mut chars = text.chars().skip(1);
    match chars.next() {
        Some('\\') => true,
        Some(_) => chars.next() == Some('\''),
        None => false,
    }
}

/// What comes after the text between two `quote`s that `text` starts with, in this line.
fn after_text(text: &str, quote: char) -> &str {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        if c == quote && !escaped {
            return &text[i + 1..];
        }
        escaped = c == '\\' && !escaped;
    }
    ""
}

/// What a word opens and closes. `before` is the one before it.
fn signs(word: &str, before: &str, read: &Read, kind: Kind, line: &str) -> Vec<Sign> {
    use Sign::{Close, Open};
    match kind.family {
        Family::Verilog => {
            // (`extern function` and the like have only a head.)
            let only_named = || ["extern", "import", "export", "pure", "typedef"].iter().any(|w| line.trim_start().starts_with(w));
            let modifiers = ["virtual", "static", "protected", "local", "automatic", "forkjoin"];
            let first = read.signs.is_empty() && (read.last.is_empty() || modifiers.contains(&before));
            let ends = match word {
                "begin" => "end",
                "case" | "casex" | "casez" | "randcase" => "endcase",
                "fork" if !matches!(before, "disable" | "wait") => "join",
                "generate" => "endgenerate",
                "module" | "macromodule" if first => "endmodule",
                "class" if first && !only_named() => "endclass",
                "package" if first => "endpackage",
                "interface" if first && before != "virtual" => "endinterface",
                "program" if first => "endprogram",
                "function" if first && !only_named() => "endfunction",
                "task" if first && !only_named() => "endtask",
                "covergroup" if first => "endgroup",
                "property" if first => "endproperty",
                "sequence" if first => "endsequence",
                "clocking" if first => "endclocking",
                "checker" if first => "endchecker",
                "specify" if first => "endspecify",
                "end" => return vec![Close("end")],
                "endcase" => return vec![Close("endcase")],
                "join" | "join_any" | "join_none" => return vec![Close("join")],
                "endgenerate" => return vec![Close("endgenerate")],
                "endmodule" => return vec![Close("endmodule")],
                "endclass" => return vec![Close("endclass")],
                "endpackage" => return vec![Close("endpackage")],
                "endinterface" => return vec![Close("endinterface")],
                "endprogram" => return vec![Close("endprogram")],
                "endfunction" => return vec![Close("endfunction")],
                "endtask" => return vec![Close("endtask")],
                "endgroup" => return vec![Close("endgroup")],
                "endproperty" => return vec![Close("endproperty")],
                "endsequence" => return vec![Close("endsequence")],
                "endclocking" => return vec![Close("endclocking")],
                "endchecker" => return vec![Close("endchecker")],
                "endspecify" => return vec![Close("endspecify")],
                _ => return Vec::new(),
            };
            vec![Open(ends)]
        }
        Family::Lua => match word {
            "function" | "then" | "do" => vec![Open("end")],
            "repeat" => vec![Open("until")],
            "end" => vec![Close("end")],
            "until" => vec![Close("until")],
            "elseif" => vec![Close("end")],
            "else" => vec![Close("end"), Open("end")],
            _ => Vec::new(),
        },
        Family::Shell => match word {
            "then" => vec![Open("fi")],
            "do" => vec![Open("done")],
            "case" => vec![Open("esac")],
            "fi" => vec![Close("fi")],
            "done" => vec![Close("done")],
            "esac" => vec![Close("esac")],
            "elif" => vec![Close("fi")],
            "else" => vec![Close("fi"), Open("fi")],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `right`, with all of its blanks taken away and put there again.
    fn stays(path: &str, right: &str) {
        let flat: Vec<&str> = right.lines().map(str::trim).collect();
        assert_eq!(indented(path, &flat.join("\n"), 0..flat.len()), right);
    }

    fn indented(path: &str, text: &str, lines: Range<usize>) -> String {
        let text = Text::new(text);
        let of = Indent { tabstop: 2, shiftwidth: 2, expandtab: true };
        let mut new = cells(&text, lines.clone(), of, Kind::of(Some(path))).into_iter();
        let line = |l: usize| {
            let old = text.line(l).into_owned();
            match lines.contains(&l).then(|| new.next().unwrap()).flatten() {
                Some(cells) => format!("{}{}", " ".repeat(cells), old.trim_start()),
                None => old,
            }
        };
        (0..text.lines()).map(line).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn brackets() {
        stays("a.rs", "fn a() {\n  b(c, |d| {\n    e('{', '\\'');\n    // }\n    \"{\";\n  });\n  let x: &'a T = y\n    .z()\n    .w(|v| {\n      v\n    });\n  if a\n    && b\n  {\n    c\n  } else {\n    d\n  }\n}\n\nfn f() {}");
        stays("a.json", "{\n  \"a\": [\n    1,\n    [\n      2\n    ]\n  ],\n  \"b\": {}\n}");
        stays("a.rs", "foo(\n  a,\n  bar(\n    b,\n    c),\n  d);\ne");
    }

    #[test]
    fn c() {
        stays("a.c", "int f(int a) {\n  if (a)\n    b();\n  else if (c &&\n      d)\n    e();\n  else\n    g();\n  for (;;) {\n    if (a)\n      if (b)\n        c;\n    d;\n  }\n  if (a)\n  {\n    b;\n  }\n  int x = a +\n    b;\n  return 0;\n}".replace("\n      d)", "\n    d)").as_str());
        stays("a.c", "switch (a) {\n  case 1:\n    b;\n    break;\n  case 2: {\n    c;\n  }\n  default:\n    d;\n}\ne;");
        let text = "#if A\nx {\n    #define B\ny\n}\n#endif";
        assert_eq!(indented("a.h", text, 0..6), "#if A\nx {\n    #define B\n  y\n}\n#endif");
    }

    #[test]
    fn verilog() {
        stays(
            "a.sv",
            "`include \"x.svh\"\nmodule m #(\n  parameter int W = 4\n) (\n  input logic a,\n  output logic b\n);\n  always_ff @(posedge clk or negedge rst_n) begin\n    if (!rst_n) begin\n      q <= '0;\n    end else if (a)\n      q <= 4'b0;\n    else\n      q <= d;\n  end\n  always_comb\n    x = y;\n  always_comb begin\n    unique case (s)\n      A: b = 1;\n      default: begin\n        b = 0;\n      end\n    endcase\n  end\n  sub u_sub (\n    .a (a),\n    .b (b)\n  );\n  function automatic int f(int x);\n    return x;\n  endfunction\nendmodule",
        );
        stays("a.sv", "class c;\n  extern function void f();\n  virtual interface i vif;\n  virtual function void g();\n    fork\n      a();\n    join_none\n    disable fork;\n  endfunction\nendclass\ntypedef class d;\nmodule n;\nendmodule");
    }

    #[test]
    fn words() {
        stays("a.lua", "local function f(a)\n  if a then\n    return 1\n  elseif b then\n    x()\n  else\n    y()\n  end\n  for _, v in ipairs(t) do\n    repeat\n      z()\n    until v\n  end\n  g(function()\n    h()\n  end)\nend");
        stays("a.sh", "if [ a ]; then\n  b\nelif c; then\n  d\nelse\n  e # then\nfi\nwhile x; do\n  y\ndone\nf() {\n  g\n}");
    }

    #[test]
    fn lines_before_say_how() {
        let text = "module m;\nwire a;\n    wire b;\nif (x) begin\ny;\nend\nendmodule";
        assert_eq!(indented("a.v", text, 2..6), "module m;\nwire a;\nwire b;\nif (x) begin\n  y;\nend\nendmodule");
        assert_eq!(indented("a.rs", "    a {\nb\n    }", 1..2), "    a {\n      b\n    }");
    }

    #[test]
    fn what_only_its_writer_knows_moves_together() {
        assert_eq!(indented("a.py", "def f():\nif a:\n  b\nc", 1..4), "def f():\n  if a:\n    b\n  c");
        assert_eq!(indented("a.py", "if a:\n  b\nc", 2..3), "if a:\n  b\nc");
        assert_eq!(indented("a.txt", "a\n     b\n       c", 1..3), "a\nb\n  c");
        assert_eq!(indented("Makefile", "a:\n\tb\n   c", 0..3), "a:\n\tb\n   c");
    }

    #[test]
    fn comments_and_long_texts_stay() {
        assert_eq!(indented("a.c", "a {\n/* x {\n        y\n  */\nb\n}", 0..6), "a {\n  /* x {\n        y\n  */\n  b\n}");
        assert_eq!(indented("a.js", "f(`{\n   x\n`)\ng", 0..4), "f(`{\n   x\n`)\ng");
    }
}
