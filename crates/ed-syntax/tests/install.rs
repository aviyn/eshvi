//! Installing grammars, from an archive made here out of a compiled-in language's source; and,
//! when asked for, every listed one from where it is published.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use ed_syntax::{Languages, State};

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ed-syntax-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn languages(&self, list: &str) -> Languages {
        Languages::with_list(self.0.join("grammars"), self.0.join("languages"), list, &format!("file://{}", self.0.join("from").display()))
    }

    /// The published tree-sitter-json, as "notes", a language of the list this returns.
    fn publish(&self, version: &str) -> String {
        // (For this platform alone: the other platforms' packages would all be downloaded.)
        let rustc = String::from_utf8(Command::new("rustc").arg("-vV").output().unwrap().stdout).unwrap();
        let host = rustc.lines().find_map(|l| l.strip_prefix("host: ")).unwrap();
        let mut cargo = Command::new(env!("CARGO"));
        cargo.args(["metadata", "--format-version", "1", "--filter-platform", host, "--manifest-path", concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")]);
        let meta = cargo.output().unwrap();
        let meta: serde_json::Value = serde_json::from_slice(&meta.stdout).expect("cargo metadata");
        let package = meta["packages"].as_array().unwrap().iter().find(|p| p["name"] == "tree-sitter-json").unwrap();
        let source = Path::new(package["manifest_path"].as_str().unwrap()).parent().unwrap();
        let to = self.0.join("from/notes");
        std::fs::create_dir_all(&to).unwrap();
        let file = to.join(format!("notes-{version}.crate"));
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(std::fs::File::create(&file).unwrap(), flate2::Compression::fast()));
        for dir in ["src", "queries"] {
            tar.append_dir_all(format!("notes-{version}/{dir}"), source.join(dir)).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        use sha2::Digest;
        let sha: String = sha2::Sha256::digest(std::fs::read(&file).unwrap()).iter().map(|b| format!("{b:02x}")).collect();
        format!("[[language]]\nname = \"notes\"\nalso = [\"nt\"]\ncrate = \"notes\"\nversion = \"{version}\"\nsha256 = \"{sha}\"\nsymbol = \"tree_sitter_json\"\n")
    }

    fn unpublish(&self) {
        std::fs::remove_dir_all(self.0.join("from")).unwrap();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn want(languages: &Languages, names: &[&str], again: bool) -> Vec<(String, State)> {
    let said = Mutex::new(Vec::new());
    let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    languages.want(&names, again, &|name, state| said.lock().unwrap().push((name.to_owned(), state)));
    said.into_inner().unwrap()
}

fn states(languages: &Languages, again: bool) -> Vec<State> {
    want(languages, &["notes"], again).into_iter().map(|(_, s)| s).collect()
}

fn colored(languages: &Languages, lang: &str) -> bool {
    languages.highlight(r#"{"a": 1}"#, lang).is_some_and(|spans| spans.iter().any(|s| &*s.name == "number"))
}

#[test]
fn a_grammar_is_compiled_once_and_used_after_a_restart() {
    let p = Place::new("once");
    let list = p.publish("1.0.0");
    let first = p.languages(&list);
    assert!(first.highlight("{}", "notes").is_none(), "not before it is wanted");
    assert_eq!(states(&first, false), [State::Downloading, State::Compiling, State::Ready]);
    assert!(colored(&first, "notes") && colored(&first, "nt"));
    // The next start has nothing to download it from, and needs nothing.
    p.unpublish();
    let next = p.languages(&list);
    assert_eq!(states(&next, false), [State::Ready]);
    assert!(colored(&next, "notes"));
    // Nor when a newer app lists another version.
    let newer = p.languages(&list.replace("1.0.0", "2.0.0"));
    assert_eq!(states(&newer, false), [State::Ready]);
    // Nothing is left but the grammar.
    let mut left: Vec<String> = std::fs::read_dir(p.0.join("grammars/notes")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert!(left.len() == 4 && left[2].starts_with("parser-1.0.0-"), "{left:?}");
    assert_eq!(std::fs::read_dir(p.0.join("grammars")).unwrap().count(), 1);
}

#[test]
fn a_newer_version_is_installed_when_asked_and_a_language_removed() {
    let p = Place::new("update");
    let old = p.languages(&p.publish("1.0.0"));
    want(&old, &["notes"], false);
    let update = |languages: &Languages, names: &[String]| {
        let said = Mutex::new(Vec::new());
        languages.update(names, &|_, state| said.lock().unwrap().push(state));
        said.into_inner().unwrap()
    };
    assert_eq!(update(&old, &[]), [State::Ready], "there is no newer one");
    let new = p.languages(&p.publish("2.0.0"));
    assert_eq!(states(&new, false), [State::Ready]);
    assert_eq!(update(&new, &[]), [State::Downloading, State::Compiling, State::Ready]);
    assert_eq!(std::fs::read_to_string(p.0.join("grammars/notes/version")).unwrap(), "2.0.0");
    assert!(colored(&new, "notes"));
    assert_eq!((new.name("NT"), new.name("rs"), new.name("x")), (Some("notes"), Some("rust"), None));
    assert_eq!(new.uninstall("nt"), Ok(()));
    assert!(!colored(&new, "notes") && !p.0.join("grammars/notes").exists());
    assert_eq!(new.uninstall("nt"), Err("nt isn't installed".into()));
    assert_eq!(new.uninstall("rust"), Err("rust is part of Eshvi".into()));
    assert!(matches!(&update(&new, &["klingon".into()])[..], [State::Failed { .. }]));
}

#[test]
fn a_library_that_is_gone_is_made_again() {
    let p = Place::new("gone");
    let list = p.publish("1.0.0");
    want(&p.languages(&list), &["notes"], false);
    let library = std::fs::read_dir(p.0.join("grammars/notes")).unwrap().map(|e| e.unwrap().path()).find(|f| f.to_string_lossy().contains("parser-")).unwrap();
    // As one compiled for another processor would be.
    std::fs::rename(&library, library.with_file_name("parser-1.0.0-other.so")).unwrap();
    let next = p.languages(&list);
    assert_eq!(states(&next, false), [State::Downloading, State::Compiling, State::Ready]);
    assert!(colored(&next, "notes"));
}

#[test]
fn a_failure_is_said_once_and_tried_again_only_when_asked() {
    let p = Place::new("failure");
    let list = p.publish("1.0.0");
    let wrong = list.replace("sha256 = \"", "sha256 = \"0").replacen("0\"\nsymbol", "\"\nsymbol", 1);
    let said = states(&p.languages(&wrong), false);
    assert!(matches!(&said[..], [State::Downloading, State::Failed { why, before: false }] if why.contains("checksum")), "{said:?}");
    let said = states(&p.languages(&wrong), false);
    assert!(matches!(&said[..], [State::Failed { why, before: true }] if why.contains("checksum")), "{said:?}");
    // Asked for, and right this time.
    assert_eq!(states(&p.languages(&list), true), [State::Downloading, State::Compiling, State::Ready]);
    assert_eq!(states(&p.languages(&list), false), [State::Ready]);
    assert!(!p.0.join("grammars/notes.failed").exists());
    // One there is nothing of.
    let p = Place::new("nothing");
    let said = states(&p.languages(&list), false);
    assert!(matches!(&said[..], [State::Downloading, State::Failed { why, .. }] if why.contains("can't be downloaded")), "{said:?}");
}

#[test]
fn names_that_need_no_installing_and_names_that_are_none() {
    let p = Place::new("names");
    let said = want(&p.languages(&p.publish("1.0.0")), &["rust", "py", "klingon"], false);
    assert_eq!(said[..2], [("rust".into(), State::Ready), ("py".into(), State::Ready)]);
    assert!(matches!(&said[2], (name, State::Failed { before: false, .. }) if name == "klingon"));
    assert!(!p.0.join("grammars").exists(), "nothing was written");
}

#[test]
fn the_users_own_query_is_used_when_it_works() {
    let p = Place::new("own");
    let list = p.publish("1.0.0");
    let own = p.0.join("languages/notes/highlights.scm");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, "(number) @constant.mine").unwrap();
    let l = p.languages(&list);
    assert_eq!(states(&l, false).last(), Some(&State::Ready));
    let spans = l.highlight(r#"{"a": 1}"#, "notes").unwrap();
    assert_eq!(spans.iter().map(|s| (s.start, s.end, &*s.name)).collect::<Vec<_>>(), [(6, 7, "constant.mine")]);
    std::fs::write(&own, "(no_such_node) @x").unwrap();
    let l = p.languages(&list);
    assert!(matches!(&states(&l, false)[..], [State::OwnQuery { why }, State::Ready] if why.contains("highlights.scm")));
    assert!(colored(&l, "notes"), "the grammar's own query is kept");
}

/// Every listed language, from crates.io: `cargo test -p ed-syntax --test install -- --ignored --nocapture`
#[test]
#[ignore = "downloads and compiles every listed grammar"]
fn every_listed_language_installs_and_colors() {
    let p = Place::new("all");
    let l = Languages::new(p.0.join("grammars"), p.0.join("languages"));
    let names: Vec<String> = l.installable().map(str::to_owned).collect();
    let start = std::time::Instant::now();
    l.want(&names, false, &|name, state| println!("{:6.1} s  {name}: {state:?}", start.elapsed().as_secs_f32()));
    let samples: &[(&str, &str, &[&str])] = &[
        ("bash", "# hi\nif [ -f a ]; then echo \"$HOME\"; fi", &["comment", "keyword", "string"]),
        ("c_sharp", "// hi\nclass A { int F() { return 1; } }", &["comment", "keyword", "number"]),
        ("cmake", "# hi\nif(A)\nset(X \"y\")\nendif()", &["comment", "keyword", "string"]),
        ("cpp", "// hi\nclass A { virtual int f() { return 1; } };", &["comment", "keyword", "number", "type"]),
        ("css", "/* hi */\na { color: #fff; width: 1px }", &["comment", "property"]),
        ("diff", "--- a\n+++ b\n@@ -1 +1 @@\n-x\n+y\n", &[]),
        ("go", "// hi\nfunc f() int { return 1 }", &["comment", "keyword", "number", "function"]),
        ("html", "<!-- hi --><p class=\"a\">x</p><script>let a = 1;</script>", &["comment", "tag", "keyword"]),
        ("java", "// hi\nclass A { int f() { return 1; } }", &["comment", "keyword", "number"]),
        ("make", "# hi\nall: a\n\tcc $<\nifeq (a,b)\nendif\n", &["comment", "keyword"]),
        ("markdown", "# Title\n\nSome *text* and `code`.\n\n> ```rust\n> fn f() {}\n> ```\n", &["markup.heading", "markup.italic", "markup.raw", "keyword", "function"]),
        ("php", "<?php // hi\nfunction f() { return 1; }", &["comment", "keyword"]),
        ("regex", "^a[bc]+$", &["operator"]),
        ("ruby", "# hi\ndef f\n  \"a\"\nend", &["comment", "keyword", "string"]),
        ("swift", "// hi\nfunc f() -> Int { return 1 }", &["comment", "keyword"]),
        ("systemverilog", "// hi\nmodule m(input logic a); assign b = 1; endmodule", &["comment", "keyword"]),
        ("toml", "# hi\na = \"b\"\n[t]\nn = 1", &["comment", "string", "number"]),
        ("tsx", "// hi\nconst a: number = 1; const b = <p>x</p>;", &["comment", "keyword", "number", "type.builtin", "tag"]),
        ("typescript", "// hi\ninterface A { b: number } const c = 1;", &["comment", "keyword", "number", "type"]),
        ("xml", "<!-- hi --><a b=\"c\">d</a>", &["comment"]),
        ("yaml", "# hi\na: \"b\"\nn: 1", &["comment", "string", "number"]),
        ("zig", "// hi\nfn f() u8 { return 1; }", &["comment", "keyword", "number"]),
    ];
    let mut wrong = Vec::new();
    for (lang, text, names) in samples {
        let spans = l.highlight(text, lang).unwrap_or_default();
        let shown: Vec<String> = spans.iter().map(|s| format!("{}={:?}", s.name, &text[s.start..s.end])).collect();
        println!("{lang}: {}", shown.join(" "));
        for name in *names {
            if !spans.iter().any(|s| *s.name == **name || s.name.starts_with(&format!("{name}."))) {
                wrong.push(format!("{lang} has no {name}"));
            }
        }
        if spans.is_empty() {
            wrong.push(format!("{lang} has no color"));
        }
    }
    for name in &names {
        assert!(name == "markdown_inline" || samples.iter().any(|(l, ..)| l == name), "no sample for {name}");
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
