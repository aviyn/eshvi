//! Filling in snippets.

use ed_core::Core;
use ed_proto::{FileId, Key, Pos, Press, Step};

fn with(text: &str) -> (Core, FileId) {
    let mut core = Core::new();
    let file = core.open("/some/file.rs", text, None, None);
    (core, file)
}

/// Keys, and between them snippets in `«»`.
fn typed(core: &mut Core, keys: &str) {
    for (i, part) in keys.split(['«', '»']).enumerate() {
        if i % 2 == 1 { core.key(Key::Snippet(part.into())) } else { core.keys(part) }
    }
}

/// The text, with the cursor as a `|`, or what is selected of a snippet in `[]`.
fn shown(core: &Core, file: FileId) -> String {
    let text = core.text(file);
    let at = |pos: Pos| text.split_inclusive('\n').take(pos.line as usize).map(str::len).sum::<usize>() + pos.byte as usize;
    let cursor = at(core.cursors(core.active())[0].pos);
    match core.field() {
        Some(field) => {
            let (start, end) = (at(field.start), at(field.end));
            assert_eq!(cursor, end);
            format!("{}[{}]{}", &text[..start], &text[start..end], &text[end..])
        }
        None => format!("{}|{}", &text[..cursor], &text[cursor..]),
    }
}

#[track_caller]
fn check(text: &str, steps: &[(&str, &str)]) {
    let (mut core, file) = with(text);
    for (keys, is) in steps {
        typed(&mut core, keys);
        assert_eq!(shown(&core, file), *is, "after {keys}");
    }
}

#[test]
fn from_place_to_place() {
    check("", &[
        ("i«for ${1:x} in ${2:all} {$0}»", "for [x] in all {}"),
        ("<Tab>", "for x in [all] {}"),
        ("some", "for x in some| {}"),
        ("<S-Tab>", "for [x] in some {}"),
        ("<S-Tab>", "for [x] in some {}"),
        ("ab<BS>", "for a| in some {}"),
        ("<Tab>", "for a in [some] {}"),
        ("<Tab>", "for a in some {|}"),
        ("<Tab>", "for a in some {\t|}"),
    ]);
}

#[test]
fn what_a_key_does_with_the_text_in_a_place() {
    for (keys, is) in [("<BS>", "f(|)"), ("<Del>", "f(|)"), ("<C-w>", "f(|)"), ("<C-u>", "f(|)"), ("<Left>", "f(|one two)"), ("<Right>", "f(one two|)"), ("<Right>x", "f(one twox|)"), ("(", "f((|))"), ("<CR>", "f(\n\t|\n)"), ("<Esc>", "f(one tw|o)"), ("<End>x", "f(one two)x|")] {
        check("", &[("i«f(${1:one two})»", "f([one two])"), (keys, is)]);
    }
    // One is as good as another once it was gone to.
    check("", &[("i«f($1, ${2:b})»a<Tab><S-Tab>", "f([a], b)"), ("c<Tab>d<Tab>", "f(c, d)|")]);
}

#[test]
fn several_with_one_number() {
    check("", &[
        ("i«<$1 a=\"$1\">$0</$1> ${1/(.*)/${1:/upcase}/}»", "<| a=\"\"></> "),
        ("ab", "<ab| a=\"ab\"></ab> AB"),
        ("<BS>c", "<ac| a=\"ac\"></ac> AC"),
        ("<Tab>x", "<ac a=\"ac\">x|</ac> AC"),
    ]);
    // Right beside each other.
    check("", &[("i«$1$1.${1:x}$1»", "xx.[x]x"), ("ab", "abab.ab|ab"), ("<C-u>", ".|")]);
    check("", &[("i«$1$1$1»ab", "ab|abab"), ("<BS><BS>", "|"), ("c<Tab>!", "ccc!|")]);
    // In each other, and one goes with what is typed over it.
    check("", &[("i«${1:a ${2:b}} $1 $2»", "[a b] a b b"), ("<Tab>cd", "a cd| a cd cd"), ("<S-Tab>x", "x| x cd"), ("<Tab>", "x x cd|")]);
}

#[test]
fn one_in_another() {
    check("", &[
        ("i«f(${1:a}, ${2:b})»", "f([a], b)"),
        ("«g(${1:x})»", "f(g([x]), b)"),
        ("1<Tab>", "f(g(1)|, b)"),
        ("<Tab>", "f(g(1), [b])"),
        ("«h($1, $2)»2<Tab>3<Tab>", "f(g(1), h(2, 3)|)"),
        ("<S-Tab>", "f([g(1)], h(2, 3))"),
    ]);
}

#[test]
fn it_ends_when_the_cursor_goes_elsewhere() {
    let (mut core, file) = with("one\ntwo\n");
    typed(&mut core, "A «f(${1:a}, ${2:b})»");
    assert!(core.in_snippet());
    // In the snippet, a click is for the place there.
    core.pointer(core.active(), Pos::new(0, 10), Press::Down(1));
    assert_eq!(shown(&core, file), "one f(a, b|)\ntwo");
    typed(&mut core, "c<S-Tab>");
    assert_eq!(shown(&core, file), "one f([a], bc)\ntwo");
    core.pointer(core.active(), Pos::new(1, 1), Press::Down(1));
    assert!(!core.in_snippet());
    typed(&mut core, "<C-w>«$1($1)»x<Up>");
    assert!(!core.in_snippet());
    typed(&mut core, "<Esc>jA«a$1b$2»<Esc>i<Tab>");
    assert_eq!(core.text(file), "one f(a, bc)\nx(x)wo\tab");
}

#[test]
fn it_is_indented_as_its_line() {
    let (mut core, file) = with("  x");
    core.keys(":set et sw=4 ts=4<CR>");
    typed(&mut core, "A«if $1 {\n\t$0\n\n}»a<Tab>b");
    assert_eq!(shown(&core, file), "  xif a {\n      b|\n\n  }");
}

#[test]
fn places_move_with_changes_elsewhere() {
    let (mut core, file) = with("one\n\ntwo");
    typed(&mut core, "jA«f(${1:a}, ${2:b}) $1»");
    core.apply(file, vec![(Pos::new(0, 0)..Pos::new(0, 0), "use a;\n".into()), (Pos::new(1, 5)..Pos::new(1, 6), "zz".into())]).unwrap();
    assert_eq!(shown(&core, file), "use a;\none\nf([a], zz) a\ntwo");
    typed(&mut core, "c<Tab>d<Tab>");
    assert_eq!(shown(&core, file), "use a;\none\nf(c, d) c|\ntwo");
}

#[test]
fn undo_and_repeat() {
    let (mut core, file) = with("one\ntwo\nthree");
    typed(&mut core, "A«(x)»<Esc>j.");
    assert_eq!(core.text(file), "one(x)\ntwo(x)\nthree");
    typed(&mut core, "jA«f($1, $1)$0»ab<Tab>;<Esc>");
    assert_eq!(core.text(file), "one(x)\ntwo(x)\nthreef(ab, ab);");
    core.keys("uuuuu");
    assert_eq!(core.text(file), "one\ntwo\nthree");
    core.keys("99<C-r>");
    assert_eq!(core.text(file), "one(x)\ntwo(x)\nthreef(ab, ab);");
}

#[test]
fn where_there_are_several_it_is_text() {
    let (mut core, file) = with("a\nb\n");
    typed(&mut core, "<C-Down>A«(${1:x})»<Left>y");
    assert!(!core.in_snippet());
    assert_eq!(core.text(file), "a(yx)\nb(yx)");
    typed(&mut core, "<Esc><Esc>gg03i«${1:o}k»<Esc>");
    assert_eq!(core.text(file), "okokoka(yx)\nb(yx)");
    typed(&mut core, "j0R«$1zz»<Esc>");
    assert_eq!(core.text(file), "okokoka(yx)\nzzyx)");
}

#[test]
fn a_macro_has_it_as_a_snippet() {
    let (mut core, file) = with("a\nb");
    typed(&mut core, "qqA «f($1, ${2:x})»1<Tab>2<Tab>;<Esc>jq");
    assert_eq!(core.text(file), "a f(1, 2);\nb");
    core.keys("@q");
    assert_eq!(core.text(file), "a f(1, 2);\nb f(1, 2);");
    let mut other = with("").0;
    assert!(other.do_step(&Step::Snippet("x".into())).is_err());
}

#[test]
fn what_it_knows_of_the_file() {
    let (mut core, file) = with("a\nsome words");
    typed(&mut core, "yyjA«|$TM_FILENAME|$TM_FILENAME_BASE|$TM_DIRECTORY|$TM_LINE_NUMBER|${TM_SELECTED_TEXT:none}|$TM_CURRENT_WORD|$UNKNOWN|»");
    assert_eq!(core.text(file), "a\nsome words|file.rs|file|/some|2|none|words|UNKNOWN|");
}

#[test]
fn what_there_is_to_choose_from() {
    let (mut core, file) = with("");
    typed(&mut core, "i«${1|input,output|} x»");
    assert_eq!((core.choices(), &*shown(&core, file)), (&["input".to_owned(), "output".to_owned()][..], "[input] x"));
    core.key(Key::Text("output".into()));
    assert_eq!((core.choices().len(), &*shown(&core, file)), (0, "output| x"));
}

#[test]
fn one_in_what_goes_to_places_beside_it() {
    let (mut core, file) = with("");
    typed(&mut core, "i«$1$1.»«<$1>$1»ab<Tab>c<Tab>;");
    assert_eq!(core.text(file), "<ab>abc<ab>abc.;");
    let (mut core, file) = with("");
    typed(&mut core, "i«$1.${1:x}$1»«$1$1»ab");
    assert_eq!(core.text(file), "abab.abababab");
}
