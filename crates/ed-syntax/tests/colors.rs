//! What the compiled-in languages make of code, whole and cut off.

use ed_syntax::Languages;

fn spans(text: &str, lang: &str) -> Vec<(String, String)> {
    let nowhere = std::env::temp_dir().join("ed-syntax-has-nothing-here");
    let spans = Languages::new(nowhere.clone(), nowhere).highlight(text, lang).unwrap_or_else(|| panic!("no {lang}"));
    assert!(spans.windows(2).all(|w| w[0].end <= w[1].start) && spans.iter().all(|s| s.start < s.end), "{spans:?}");
    spans.into_iter().map(|s| (text[s.start..s.end].to_owned(), s.name.to_string())).collect()
}

#[track_caller]
fn has(text: &str, lang: &str, wanted: &[(&str, &str)]) {
    let spans = spans(text, lang);
    for (t, name) in wanted {
        assert!(spans.iter().any(|(st, n)| st == t && n == name), "{lang}: no {t:?} as {name} in {spans:?}");
    }
}

#[test]
fn every_language_colors_something() {
    has("// é\nfn main() { let x: u8 = 1; }", "rust", &[("// é", "comment"), ("fn", "keyword"), ("main", "function"), ("u8", "type.builtin")]);
    has("# hi\ndef f(a):\n    return \"x\"", "py", &[("# hi", "comment"), ("def", "keyword"), ("f", "function"), ("\"x\"", "string")]);
    has("// hi\nint f(void) { return 1; }", "c", &[("// hi", "comment"), ("int", "type"), ("f", "function"), ("return", "keyword"), ("1", "number")]);
    has("// hi\nfunction f() { return <p>x</p>; }", "jsx", &[("// hi", "comment"), ("function", "keyword"), ("p", "tag")]);
    has("{\"a\": 1, \"b\": true}", "json", &[("1", "number"), ("true", "constant.builtin")]);
    has("-- hi\nlocal x = 1\nif x then f() end", "lua", &[("-- hi", "comment"), ("local", "keyword"), ("if", "keyword"), ("f", "function")]);
}

#[test]
fn a_later_pattern_and_a_smaller_node_count() {
    // `(identifier) @variable` comes first in JavaScript's query and matches all of these.
    has("let a = MAX; f(b)", "js", &[("a", "variable"), ("MAX", "constant"), ("f", "function")]);
    // An escape is inside the string.
    assert_eq!(spans(r#""a\n""#, "json")[..], [("\"a".into(), "string".into()), ("\\n".into(), "string.escape".into()), ("\"".into(), "string".into())]);
}

#[test]
fn a_macros_code_is_read_as_rust() {
    has("fn f() { println!(\"{}\", if a { 1 } else { vec![b as u8] }); }", "rust", &[("println!", "function.macro"), ("if", "keyword"), ("vec!", "function.macro"), ("as", "keyword"), ("u8", "type.builtin")]);
}

#[test]
fn a_signature_alone_is_colored() {
    has("pub fn chunk(job: &mut Job, n: usize) -> bool", "rust", &[("pub", "keyword"), ("fn", "keyword"), ("usize", "type.builtin"), ("bool", "type.builtin")]);
    has("int printf(const char *format, ...)", "c", &[("int", "type"), ("const", "keyword"), ("printf", "function")]);
    has("def split(self, sep=None)", "python", &[("def", "keyword")]);
}

#[test]
fn what_is_no_language_here_has_no_colors() {
    let nowhere = std::env::temp_dir();
    let l = Languages::new(nowhere.clone(), nowhere);
    assert!(l.highlight("x", "").is_none() && l.highlight("x", "klingon").is_none());
    assert!(l.highlight("module m; endmodule", "systemverilog").is_none(), "listed, but not installed");
    assert_eq!(l.highlight("", "rust"), Some(vec![]));
    assert!(l.highlight("fn f() {}", "RS").is_some());
}
