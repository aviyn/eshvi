//! Installing grammars, from an archive made here out of a compiled-in language's source; and,
//! when asked for, every listed one from where it is published.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use ed_syntax::{Added, Indent, Languages, Place as From, Source, State};

/// Where cargo has the published tree-sitter-json.
fn json_source() -> PathBuf {
    // (For this platform alone: the other platforms' packages would all be downloaded.)
    let rustc = String::from_utf8(Command::new("rustc").arg("-vV").output().unwrap().stdout).unwrap();
    let host = rustc.lines().find_map(|l| l.strip_prefix("host: ")).unwrap();
    let mut cargo = Command::new(env!("CARGO"));
    cargo.args(["metadata", "--format-version", "1", "--filter-platform", host, "--manifest-path", concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")]);
    let meta = cargo.output().unwrap();
    let meta: serde_json::Value = serde_json::from_slice(&meta.stdout).expect("cargo metadata");
    let package = meta["packages"].as_array().unwrap().iter().find(|p| p["name"] == "tree-sitter-json").unwrap();
    Path::new(package["manifest_path"].as_str().unwrap()).parent().unwrap().to_owned()
}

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
        let source = json_source();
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
    assert!(left.len() == 5 && left[2].starts_with("parser-1.0.0-"), "{left:?}");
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
    assert_eq!((new.name("NT").as_deref(), new.name("rs").as_deref(), new.name("x")), (Some("notes"), Some("rust"), None));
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
fn one_that_crashed_the_app_stays_off_until_asked_for() {
    let p = Place::new("crashed");
    let list = p.publish("1.0.0");
    assert!(!p.languages(&list).turn_off("notes"), "it isn't there");
    states(&p.languages(&list), false);
    assert!(p.languages(&list).turn_off("notes"));
    assert!(!p.languages(&list).turn_off("rust") && !p.languages(&list).turn_off("../notes"));
    let next = p.languages(&list);
    let why = "Eshvi crashed in its grammar (:TSInstall notes tries it again)".to_owned();
    assert_eq!(states(&next, false), [State::Failed { why, before: true }]);
    assert!(!colored(&next, "notes"));
    assert_eq!(states(&next, true), [State::Ready]);
    assert!(colored(&next, "notes"));
    assert_eq!(states(&p.languages(&list), false), [State::Ready], "from now on too");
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
    // Another one is used once it is loaded again.
    std::fs::write(&own, "(number) @constant.other").unwrap();
    l.forget("notes");
    assert_eq!(states(&l, false), [State::Ready]);
    assert_eq!(&*l.highlight("1", "notes").unwrap()[0].name, "constant.other");
    std::fs::write(&own, "(no_such_node) @x").unwrap();
    let l = p.languages(&list);
    assert!(matches!(&states(&l, false)[..], [State::OwnQuery { why }, State::Ready] if why.contains("highlights.scm")));
    assert!(colored(&l, "notes"), "the grammar's own query is kept");
}

/// A language that Eshvi doesn't list, with the grammar for JSON.
fn mylang(place: From, dir: &str) -> Added {
    Added { name: "mylang".into(), extensions: vec!["ml1".into()], comment: Some("#".into()), grammar: Some(Source { place, dir: dir.into() }), ..Added::default() }
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn mylangs(languages: &Languages) -> Vec<State> {
    want(languages, &["mylang"], false).into_iter().map(|(_, s)| s).collect()
}

#[test]
fn a_language_is_added_with_a_grammar_from_a_folder() {
    let p = Place::new("folder");
    let grammar = p.0.join("grammar");
    for dir in ["src", "queries"] {
        copy(&json_source().join(dir), &grammar.join("one").join(dir));
    }
    let added = mylang(From::Folder(grammar.clone()), "one");
    let l = p.languages("language = []");
    let before = l.generation();
    l.add(vec![added.clone()]);
    assert!(l.generation() > before);
    assert_eq!((l.of_file("/a/b.ML1", ""), l.comment("mylang"), l.indent("mylang")), (Some("mylang".into()), Some("#".into()), None));
    assert!(!colored(&l, "mylang"));
    assert_eq!(mylangs(&l), [State::Compiling, State::Ready]);
    assert!(colored(&l, "ml1") && grammar.join("one/src/parser.c").exists());
    // The same again changes nothing; without it there is no such language.
    let before = l.generation();
    l.add(vec![added.clone()]);
    assert_eq!((l.generation(), mylangs(&l)), (before, vec![State::Ready]));
    l.add(vec![]);
    assert!(!colored(&l, "mylang") && l.name("ml1").is_none());
    // The next start has it, and other names for what it names need no compiler.
    let next = p.languages("language = []");
    next.add(vec![Added { aliases: vec![("number".into(), "constant.mine".into())], ..added.clone() }]);
    assert_eq!(mylangs(&next), [State::Ready]);
    assert!(next.highlight("1", "mylang").unwrap().iter().any(|s| &*s.name == "constant.mine"));
    // `:TSUpdate` takes what the folder has now.
    std::fs::write(grammar.join("one/queries/highlights.scm"), "(number) @number.new").unwrap();
    let said = Mutex::new(Vec::new());
    next.update(&[], &|_, state| said.lock().unwrap().push(state));
    assert_eq!(said.into_inner().unwrap(), [State::Compiling, State::Ready]);
    assert_eq!(next.highlight("1", "mylang").unwrap().len(), 1);
    // Another folder is another grammar.
    next.add(vec![mylang(From::Folder(p.0.join("no-such")), "")]);
    assert!(matches!(&mylangs(&next)[..], [State::Failed { why, before: false }] if why.contains("there is no folder")));
    next.add(vec![mylang(From::Folder(grammar), "")]);
    assert!(matches!(&mylangs(&next)[..], [State::Failed { why, before: false }] if why.contains("no src/parser.c")));
}

#[test]
fn a_language_is_added_with_a_grammar_from_a_repository() {
    let p = Place::new("git");
    let repository = p.0.join("repository");
    copy(&json_source().join("src"), &repository.join("src"));
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&repository).args(["-c", "user.name=a", "-c", "user.email=a@example.org", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--quiet"]);
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "no query"]);
    let without = git(&["rev-parse", "HEAD"]);
    copy(&json_source().join("queries"), &repository.join("queries/json"));
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "a query"]);
    let with = git(&["rev-parse", "HEAD"]);
    git(&["commit", "--quiet", "--allow-empty", "-m", "more"]);
    let url = format!("file://{}", repository.display());
    let at = |revision: &str| vec![mylang(From::Git { url: url.clone(), revision: revision.into() }, "")];
    let l = p.languages("language = []");
    // The first digits of a commit, as the web shows them.
    l.add(at(&with[..7]));
    assert_eq!(mylangs(&l), [State::Downloading, State::Compiling, State::Ready]);
    assert!(colored(&l, "mylang"));
    // Another commit in `init.lua` is installed, and one that fails leaves what is there.
    l.add(at(&without));
    let said = mylangs(&l);
    assert!(matches!(&said[..], [State::Downloading, State::Failed { why, .. }] if why.contains("no queries/highlights.scm")), "{said:?}");
    l.add(at(&with));
    assert_eq!(mylangs(&l), [State::Downloading, State::Compiling, State::Ready]);
    l.add(at("abcdef1"));
    let said = mylangs(&l);
    assert!(matches!(&said[..], [State::Downloading, State::Failed { why, .. }] if why.contains("has no commit abcdef1")), "{said:?}");
    let said = mylangs(&l);
    assert!(matches!(&said[..], [State::Failed { before: true, .. }]), "{said:?}");
    l.add(at("--upload-pack=x"));
    assert!(matches!(&mylangs(&l)[..], [State::Downloading, State::Failed { .. }]));
}

#[test]
fn what_init_lua_says_of_a_language_there_is() {
    let p = Place::new("facts");
    let l = p.languages(&p.publish("1.0.0"));
    assert_eq!((l.indent("rust"), l.comment("rust").as_deref()), (Some(Indent::Spaces(4)), Some("//")));
    let of = |name: &str| Added { name: name.into(), ..Added::default() };
    l.add(vec![
        Added { indent: Some(Indent::Tab), extensions: vec![".rst".into()], ..of("rs") },
        Added { comment: Some("//!".into()), ..of("rust") },
        Added { indent: Some(Indent::Spaces(3)), extensions: vec!["Notesfile".into()], ..of("nt") },
        Added { extensions: vec!["plain".into()], ..of("plain") },
        of("../bad"),
    ]);
    assert_eq!((l.indent("rust"), l.comment("rust").as_deref(), l.of_file("a.rst", "").as_deref()), (Some(Indent::Tab), Some("//!"), Some("rust")));
    assert_eq!((l.indent("notes"), l.of_file("x/Notesfile", "").as_deref()), (Some(Indent::Spaces(3)), Some("notes")));
    assert!(l.highlight("fn f() {}", "rust").is_some() && l.name("../bad").is_none());
    // The listed one is still installed from where it is published.
    assert_eq!(states(&l, false).last(), Some(&State::Ready));
    let said = want(&l, &["plain"], false);
    assert!(matches!(&said[..], [(_, State::Failed { why, .. })] if why.contains("without a grammar")), "{said:?}");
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
