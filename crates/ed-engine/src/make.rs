//! What a build says that is wrong, as places in files: `file:line:col: message` as most write
//! it, and what Rust, Python, Verilator, Questa, VCS and Xcelium write instead.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use ed_proto::{FoundPlace, Pos, Severity};
use regex::{Captures, Regex};

/// More aren't listed.
const MOST: usize = 10_000;

/// What stands for itself in a line.
struct Form {
    /// With the groups `file`, `line`, and maybe `col`, `kind` and `text`.
    pattern: Regex,
    /// What is wrong was said in a line above (`error[E0308]: mismatched types`).
    after: bool,
}

static FORMS: LazyLock<Vec<Form>> = LazyLock::new(|| {
    let form = |pattern: &str, after| Form { pattern: Regex::new(pattern).expect("a pattern"), after };
    vec![
        // %Error-PINMISSING: top.sv:5:3: Cell has a missing pin
        form(r"^%(?P<kind>Error|Warning)(?:-\w+)?: (?P<file>[^:]+):(?P<line>\d+):(?:(?P<col>\d+):)? ?(?P<text>.*)$", false),
        //   --> src/main.rs:5:3
        form(r"^\s*--> (?P<file>.+?):(?P<line>\d+):(?P<col>\d+)$", true),
        //   File "x.py", line 5, in f
        form(r#"^\s*(?P<text>File "(?P<file>.+?)", line (?P<line>\d+).*)$"#, false),
        // xmvlog: *E,EXPSMC (top.sv,5|3): expecting a semicolon
        form(r"^\w+: \*(?P<kind>[EFWN]),(?P<text>\w+ \((?P<file>[^,()]+),(?P<line>\d+)(?:\|(?P<col>\d+))?\): .*)$", false),
        // ** Error: (vlog-13069) top.sv(5): near "x": syntax error, and main.ts(5,3): error TS1005: ';' expected
        form(r"^(?:\*\* )?(?:(?P<kind>Error|Warning|Note|Fatal)\b[^:]*: )?(?:\([\w-]+\) )?(?P<file>[^\s:()]+)\((?P<line>\d+)(?:,(?P<col>\d+))?\): (?P<text>.*)$", false),
        // Error-[SE] Syntax error, and below it: "top.sv", 5: token is 'x'
        form(r#"^\s*"(?P<file>[^"]+)", (?P<line>\d+)(?:[:,. ].*)?$"#, true),
        // main.c:5:3: error: expected ';'
        form(r"^\s*(?P<file>[^\s:][^:]*):(?P<line>\d+):(?:(?P<col>\d+):)? ?(?P<text>.*)$", false),
    ]
});

static HEADLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?P<kind>[Ee]rror|[Ww]arning|note|help|Lint)\b(?:-?\[[\w:.-]+\])?:? (?P<text>.+)$").expect("a pattern"));
static FOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\S*make(?:\[\d+\])?: (?P<how>Entering|Leaving) directory [`'](?P<folder>.+)'$").expect("a pattern"));
/// Colors, for a terminal.
static ESCAPES: LazyLock<Regex> = LazyLock::new(|| Regex::new("\x1b\\[[0-9;:?]*[ -/]*[@-~]").expect("a pattern"));

fn kind(word: &str) -> Option<Severity> {
    let word = word.trim_start().to_ascii_lowercase();
    let is = |names: &[&str]| names.iter().any(|n| word.starts_with(n));
    match word.as_str() {
        "e" | "f" => Some(Severity::Error),
        "w" => Some(Severity::Warning),
        "n" => Some(Severity::Info),
        _ if is(&["error", "fatal", "syntax error", "undefined reference"]) => Some(Severity::Error),
        _ if is(&["warning", "lint"]) => Some(Severity::Warning),
        _ if is(&["note", "info", "remark", "help"]) => Some(Severity::Info),
        _ => None,
    }
}

/// The places in what a build in `folder` said. Only files that are there count, so that a time
/// (`12:30:05`) is none.
pub fn places(said: &str, folder: &Path) -> Vec<FoundPlace> {
    let mut all: Vec<FoundPlace> = Vec::new();
    let mut folders = vec![folder.to_owned()];
    let mut there: HashMap<PathBuf, bool> = HashMap::new();
    let mut headline: Option<(Option<Severity>, String)> = None;
    for line in said.lines() {
        let line = ESCAPES.replace_all(line.trim_end(), "");
        if let Some(found) = FOLDER.captures(&line) {
            if &found["how"] == "Entering" {
                folders.push(found["folder"].into());
            } else if folders.len() > 1 {
                folders.pop();
            }
            continue;
        }
        let mut place = |form: &Form, c: &Captures| {
            let path = folders.last().expect("the first stays").join(c["file"].trim_start_matches("./"));
            if !*there.entry(path.clone()).or_insert_with(|| path.is_file()) {
                return None;
            }
            let number = |name| c.name(name).and_then(|m| m.as_str().parse::<u32>().ok()).map_or(0, |n| n.saturating_sub(1));
            let own = c.name("text").map_or("", |m| m.as_str());
            let (severity, text) = match headline.take_if(|_| form.after) {
                Some(headline) => headline,
                None => (c.name("kind").and_then(|k| kind(k.as_str())).or_else(|| kind(own)), if own.is_empty() { line.trim().to_owned() } else { own.to_owned() }),
            };
            Some(FoundPlace { path, pos: Pos::new(number("line"), number("col")), text, severity })
        };
        let found = FORMS.iter().find_map(|form| place(form, &form.pattern.captures(&line)?));
        match found {
            // (Cargo says the same again for a crate's tests.)
            Some(found) if all.contains(&found) => {}
            Some(found) => all.push(found),
            None => {
                if let Some(found) = HEADLINE.captures(&line) {
                    headline = Some((kind(&found["kind"]), found["text"].to_owned()));
                }
            }
        }
        if all.len() == MOST {
            break;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_builds_say() {
        let folder = std::env::temp_dir().join(format!("eshvi-make-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("src/deep")).unwrap();
        for name in ["main.c", "top.sv", "src/main.rs", "src/deep/x.c", "a b.py", "main.ts"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        let said = "make: Entering directory 'nowhere'\nmake: Leaving directory 'nowhere'\n\
            12:30:05: starting\n\
            gcc -c main.c\n\
            main.c: In function 'f':\n\
            main.c:5:3: error: expected ';'\n\
            main.c:5:3: error: expected ';'\n\
            \x1b[1mmain.c:7:\x1b[0m warning: unused\n\
            gone.c:1:1: error: not there\n\
            make[1]: Entering directory 'FOLDER/src/deep'\n\
            x.c:2:1: note: here\n\
            make[1]: Leaving directory 'FOLDER/src/deep'\n\
            error[E0308]: mismatched types\n   --> src/main.rs:9:17\n    |\n\
            warning: unused variable: `x`\n  --> src/main.rs:3:1\n\
            \x20 File \"a b.py\", line 4, in f\n\
            %Error-PINMISSING: top.sv:5:3: Cell has a missing pin\n\
            %Warning-WIDTH: top.sv:6: Too wide\n\
            ** Error: (vlog-13069) top.sv(8): near \"x\": syntax error\n\
            ** Warning: top.sv(9): odd\n\
            xmvlog: *E,EXPSMC (top.sv,10|3): expecting a semicolon\n\
            Error-[SE] Syntax error\n  Following verilog source has syntax error :\n  \"top.sv\", 11: token is 'x'\n\
            main.ts(5,3): error TS1005: ';' expected\n";
        let said = said.replace("FOLDER", folder.to_str().unwrap());
        let of = |p: &FoundPlace| format!("{}:{}:{} {:?} {}", p.path.strip_prefix(&folder).unwrap().display(), p.pos.line + 1, p.pos.byte + 1, p.severity, p.text);
        let all: Vec<String> = places(&said, &folder).iter().map(of).collect();
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(
            all,
            [
                "main.c:5:3 Some(Error) error: expected ';'",
                "main.c:7:1 Some(Warning) warning: unused",
                "src/deep/x.c:2:1 Some(Info) note: here",
                "src/main.rs:9:17 Some(Error) mismatched types",
                "src/main.rs:3:1 Some(Warning) unused variable: `x`",
                "a b.py:4:1 None File \"a b.py\", line 4, in f",
                "top.sv:5:3 Some(Error) Cell has a missing pin",
                "top.sv:6:1 Some(Warning) Too wide",
                "top.sv:8:1 Some(Error) near \"x\": syntax error",
                "top.sv:9:1 Some(Warning) odd",
                "top.sv:10:3 Some(Error) EXPSMC (top.sv,10|3): expecting a semicolon",
                "top.sv:11:1 Some(Error) Syntax error",
                "main.ts:5:3 Some(Error) error TS1005: ';' expected",
            ]
        );
    }
}
