//! A file's colors while it is edited are those that reading it anew gives.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use ed_proto::{Edit, Pos};
use ed_syntax::{Languages, Live, Rope, Span};

fn languages() -> Arc<Languages> {
    let nowhere = std::env::temp_dir().join("ed-syntax-has-nothing-here");
    Arc::new(Languages::new(nowhere.clone(), nowhere))
}

fn pos(text: &Rope, byte: usize) -> Pos {
    let line = text.byte_to_line(byte);
    Pos::new(line as u32, (byte - text.line_to_byte(line)) as u32)
}

fn replace(text: &mut Rope, at: usize, len: usize, new: &str) -> Edit {
    let (start, old_end) = (pos(text, at), pos(text, at + len));
    let removed = text.byte_slice(at..at + len).to_string();
    let from = text.byte_to_char(at);
    text.remove(from..text.byte_to_char(at + len));
    text.insert(from, new);
    Edit { start, old_end, new_end: pos(text, at + new.len()), at, removed, inserted: new.into() }
}

type Lines = Vec<(usize, Vec<Span>)>;

fn colors(live: &mut Live, lines: &[std::ops::Range<usize>]) -> Lines {
    live.colors(lines, &AtomicBool::new(false)).unwrap()
}

const CODE: &str = "// first\nfn main() {\n    let s = \"one\\n\";\n    println!(\"{}\", if a { 1 } else { vec![b as u8] });\n    /* more\n       than é one */\n}\n\nmacro_rules! m {\n    ($a:expr) => { $a + 1 };\n}\n";

/// The colors of all lines, of some of them, and of the same text read whole.
#[track_caller]
fn check(live: &mut Live, languages: &Arc<Languages>, text: &Rope, lang: &str) {
    let all = 0..text.len_lines();
    let now = colors(live, std::slice::from_ref(&all));
    let new = colors(&mut Live::new(languages.clone(), lang, text.clone()), std::slice::from_ref(&all));
    assert_eq!(now, new, "{text}");
    let mut whole = Vec::new();
    for (line, spans) in &now {
        let start = text.line_to_byte(*line);
        whole.extend(spans.iter().map(|s| (start + s.start, start + s.end, s.name.clone())));
    }
    // (One over several lines is in parts here.)
    let string = text.to_string();
    for (start, end, name) in whole {
        let spans = languages.highlight(&string, lang).unwrap();
        assert!(spans.iter().any(|s| s.start <= start && s.end >= end && s.name == name), "{start}..{end} {name}");
    }
}

#[test]
fn typing_gives_the_same_colors_as_reading_it_anew() {
    let languages = languages();
    let mut text = Rope::from_str(CODE);
    let mut live = Live::new(languages.clone(), "rust", text.clone());
    check(&mut live, &languages, &text, "rust");
    let find = |text: &Rope, what: &str| text.to_string().find(what).unwrap();
    // In the macro, before it, a comment opened over everything and closed again, and two
    // changes at once.
    let steps: [(&str, usize, &str); 6] = [("1 }", 1, "22"), ("// first", 0, "\n\n"), ("let s", 0, "/*"), ("/*let", 2, ""), ("b as", 1, "\"é\""), ("macro_rules", 5, "")];
    for (at, len, new) in steps {
        let at = find(&text, at);
        let edit = replace(&mut text, at, len, new);
        live.edit(&[edit], text.clone());
        check(&mut live, &languages, &text, "rust");
    }
    let first = replace(&mut text, 0, 0, "struct A;\n");
    let at = find(&text, "println");
    let second = replace(&mut text, at, 0, "x();\n    ");
    live.edit(&[first, second], text.clone());
    check(&mut live, &languages, &text, "rust");
}

/// Changes at any place, of any kind.
#[test]
fn random_changes_give_the_same_colors_as_reading_it_anew() {
    let languages = languages();
    let mut seed = 7u64;
    let mut random = |below: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    let pieces = ["", "x", "\"", "/*", "*/", "\n", "{", "}", "println!(\"{}\", 1)", "é", "// ", "fn f() {}\n", "(", ")"];
    for lang in ["rust", "javascript", "lua"] {
        let mut text = Rope::from_str(CODE);
        let mut live = Live::new(languages.clone(), lang, text.clone());
        for _ in 0..150 {
            let mut edits = Vec::new();
            for _ in 0..1 + random(2) {
                let chars = text.len_chars();
                let from = random(chars + 1);
                let to = (from + random(6)).min(chars);
                let (from, to) = (text.char_to_byte(from), text.char_to_byte(to));
                edits.push(replace(&mut text, from, to - from, pieces[random(pieces.len())]));
            }
            live.edit(&edits, text.clone());
            let all = 0..text.len_lines();
            let now = colors(&mut live, std::slice::from_ref(&all));
            let new = colors(&mut Live::new(languages.clone(), lang, text.clone()), std::slice::from_ref(&all));
            assert_eq!(now, new, "{lang}: {text}");
        }
    }
}

#[test]
fn some_lines_have_the_colors_they_have_among_all() {
    let languages = languages();
    let text = Rope::from_str(CODE);
    let all = 0..text.len_lines();
    let whole = colors(&mut Live::new(languages.clone(), "rust", text.clone()), std::slice::from_ref(&all));
    for first in all.clone() {
        let some = colors(&mut Live::new(languages.clone(), "rust", text.clone()), &[first..first + 2, 3..5]);
        for line in some {
            assert!(whole.contains(&line), "{line:?}");
        }
    }
}

#[test]
fn a_very_long_line_has_colors_at_its_start() {
    let languages = languages();
    let long = "{\"a\": 1}, ".repeat(20_000);
    let text = Rope::from_str(&format!("[\n1,\n{long}\n2]"));
    let lines = colors(&mut Live::new(languages, "json", text), std::slice::from_ref(&(0..4)));
    assert_eq!(lines.iter().map(|(l, _)| *l).collect::<Vec<_>>(), [0, 1, 2, 3]);
    assert!(lines[2].1.len() > 1000 && lines[2].1.last().unwrap().end <= 20_000);
    assert_eq!((lines[1].1.len(), lines[3].1.len()), (1, 1));
}

#[test]
fn it_can_be_stopped_and_asked_again() {
    let languages = languages();
    let text = Rope::from_str(&CODE.repeat(2000));
    let mut live = Live::new(languages, "rust", text);
    assert_eq!(live.colors(std::slice::from_ref(&(0..3)), &AtomicBool::new(true)), None);
    assert!(!colors(&mut live, std::slice::from_ref(&(0..3)))[0].1.is_empty());
}

#[test]
fn files_of_each_language() {
    let l = languages();
    let of = |path: &str, line: &str| l.of_file(path, line);
    for (path, lang) in [("/a/b.rs", "rust"), ("A.PY", "python"), ("Makefile", "make"), ("x/CMakeLists.txt", "cmake"), (".bashrc", "bash"), ("a.b.json", "json"), ("Cargo.lock", "toml"), ("a/c.d/x.h", "c")] {
        assert_eq!(of(path, "").as_deref(), Some(lang), "{path}");
    }
    for path in ["notes.txt", "c", "rust", "a.rs/b", "", "lua"] {
        assert_eq!(of(path, ""), None, "{path}");
    }
    for (line, lang) in [("#!/bin/sh", "bash"), ("#!/usr/bin/env python3", "python"), ("#!/usr/bin/env -S A=1 lua5.4 -x", "lua"), ("#! /usr/bin/python3.12", "python")] {
        assert_eq!(of("run", line).as_deref(), Some(lang), "{line}");
    }
    assert_eq!((of("run", "# no"), of("run", "#!")), (None, None));
}
