//! Folding: what `z` and another key hide, and what other commands do with hidden lines.

use ed_core::{Core, Side};
use ed_proto::{FileId, Fold, Folding, Pos, Press};

const TEXT: &str = "\
use a;

fn one() {
    if x {
        y();
    } else {
        z();
    }

    w();
}

fn two() {
    v();
}
end
";

fn with(text: &str) -> (Core, FileId) {
    let mut core = Core::new();
    let file = core.open("/a", text, None, None);
    core.configure("sw=4").unwrap();
    core.configure("et").unwrap();
    core.take();
    (core, file)
}

fn at(core: &Core) -> (u32, u32) {
    let pos = core.cursors(core.active())[0].pos;
    (pos.line, pos.byte)
}

/// The lines that show, each with what is said of its fold.
fn shown(core: &Core) -> Vec<String> {
    let (view, file) = (core.active(), core.file_of(core.active()).unwrap());
    let sign = |line: usize| match core.folding(view, line) {
        None => String::new(),
        Some(Folding::Open) => " v".into(),
        Some(Folding::Closed(end)) => format!(" > {end}"),
    };
    core.shown(view).into_iter().flatten().map(|l| core.text_of_line(file, l).trim().to_owned() + &sign(l)).collect()
}

#[test]
fn lines_are_folded_by_their_indentation() {
    let (mut core, _) = with(TEXT);
    let all = shown(&core);
    assert_eq!((all.len(), &*all[2], &*all[3], &*all[4], &*all[5]), (16, "fn one() { v", "if x { v", "y();", "} else { v"));
    // From inside, the innermost first; then those around it.
    core.keys("5Gzc");
    assert_eq!((at(&core).0, &shown(&core)[2..5]), (3, &["fn one() { v".into(), "if x { >".to_owned() + " ", "} else { v".into()][..]));
    core.keys("zc");
    assert_eq!((at(&core).0, &shown(&core)[..]), (2, &["use a;", "", "fn one() { > }", "", "fn two() { v", "v();", "}", "end"].map(str::to_owned)[..]));
    // Opened, what was closed inside still is.
    core.keys("zo");
    assert_eq!(shown(&core)[3], "if x { > ");
    core.keys("zczO");
    assert_eq!(shown(&core), all);
    core.keys("zaza");
    assert_eq!(shown(&core), all);
    core.keys("7GzC");
    assert_eq!((at(&core).0, shown(&core).len()), (2, 8));
    core.keys("zA7G2zc");
    assert_eq!((at(&core).0, shown(&core).len()), (2, 8));
    core.keys("zRzM");
    assert_eq!(shown(&core), ["use a;", "", "fn one() { > }", "", "fn two() { > }", "end"]);
    core.keys("zR");
    assert_eq!(shown(&core), all);
    core.keys("ggzc");
    assert_eq!(shown(&core), all);
    assert!(!core.take().is_empty());
}

#[test]
fn a_grammar_says_it_better() {
    let (mut core, file) = with("a\nb\nc\nd\ne\n");
    assert_eq!(core.folding(core.active(), 1), None);
    core.set_folds(file, Some(vec![Fold { first: 1, last: 3, closes: false }]));
    assert_eq!(core.folding(core.active(), 1), Some(Folding::Open));
    core.keys("4Gzc");
    assert_eq!((shown(&core), at(&core).0), (vec!["a".to_owned(), "b > ".into(), "e".into()], 1));
    // It goes along with its lines, also in a split and while another file is shown.
    core.split_view(core.active(), Side::Right);
    core.keys("ggOx<Esc>");
    assert_eq!(shown(&core), ["x", "a", "b > ", "e"]);
    core.keys("<C-w>h");
    assert_eq!(shown(&core), ["x", "a", "b > ", "e"]);
    core.open("/b", "1\n", None, None);
    core.select(file);
    assert_eq!(shown(&core), ["x", "a", "b > ", "e"]);
    // Each split has its own.
    core.keys("3Gzo<C-w>l");
    assert_eq!(shown(&core), ["x", "a", "b > ", "e"]);
    core.keys("<C-w>h");
    assert_eq!(shown(&core).len(), 6);
}

#[test]
fn up_and_down_a_fold_is_one_line() {
    let (mut core, _) = with(TEXT);
    core.keys("zM3Gj");
    assert_eq!(at(&core).0, 11);
    core.keys("k");
    assert_eq!(at(&core).0, 2);
    core.keys("2j");
    assert_eq!(at(&core).0, 12);
    core.keys("gkgk");
    assert_eq!(at(&core).0, 2);
    core.keys("L");
    assert_eq!(at(&core).0, 15);
    core.keys("3H");
    assert_eq!(at(&core).0, 2);
    core.keys("i<Down><Down><Up><Esc>");
    assert_eq!((at(&core).0, shown(&core).len()), (11, 6));
}

#[test]
fn what_goes_to_a_hidden_line_shows_it() {
    for keys in ["/z()<CR>", ":7<CR>", "7G", "gg4w5w4w4w", "3G}"] {
        let (mut core, _) = with(TEXT);
        core.keys("zM");
        core.keys(keys);
        assert!(!shown(&core).contains(&"fn one() { > }".to_owned()), "{keys} {:?}", shown(&core));
        assert!(shown(&core).contains(&"fn two() { > }".to_owned()), "{keys} {:?}", shown(&core));
    }
    let (mut core, _) = with(TEXT);
    core.keys("zM");
    core.open("/a", "", None, Some(Pos::new(13, 4)));
    assert_eq!((at(&core), shown(&core).len()), ((13, 4), 8));
}

#[test]
fn operators_take_hidden_lines_too() {
    let after = |keys: &str| {
        let (mut core, file) = with(TEXT);
        core.keys("zM3G");
        core.keys(keys);
        (core.text(file), core)
    };
    let without_one = "use a;\n\n\nfn two() {\n    v();\n}\nend";
    for keys in ["dd", "Vd", "VX", ":d<CR>", "\"add", "jkddu<C-r>"] {
        assert_eq!(after(keys).0, without_one, "{keys}");
    }
    for keys in ["2dd", "dj", "Vjd", "jdk", "d1j", "ddggjj."] {
        assert_eq!(after(keys).0, "use a;\n\nfn two() {\n    v();\n}\nend", "{keys}");
    }
    assert_eq!(after("d2j").0, "use a;\n\nend");
    assert_eq!(after("dk").0, "use a;\n\nfn two() {\n    v();\n}\nend");
    // `.` counts what shows, wherever it is.
    assert_eq!(after("ddj.").0, "use a;\n\n\nend");
    assert_eq!(after("ddzRG.").0, "use a;\n\n\nfn two() {\n    v();\n}");
    let (_, mut core) = after("yy");
    assert_eq!(core.register('"').unwrap().0.lines().count(), 9);
    assert_eq!((at(&core).0, shown(&core).len()), (2, 6));
    assert_eq!(after("Vy").1.register('"').unwrap().0.lines().count(), 9);
    assert_eq!(after("Y").1.register('"').unwrap().0.lines().count(), 9);
    // They stay folded where they are still there.
    let (text, core) = after(">>");
    assert!(text.contains("\n            y();\n") && text.contains("\nfn two"), "{text}");
    assert_eq!(shown(&core).len(), 6);
    assert!(after("gUU").0.contains("\n        Y();\n"));
    assert_eq!(after("ccq<Esc>").0, "use a;\n\nq\n\nfn two() {\n    v();\n}\nend");
    assert_eq!(after(":set nojumplabels<CR>Sq<Esc>").0, "use a;\n\nq\n\nfn two() {\n    v();\n}\nend");
    // Moved to after another one.
    let moved = "use a;\n\n\nfn two() {\n    v();\n}\nfn one() {\n    if x {\n        y();\n    } else {\n        z();\n    }\n\n    w();\n}\nend";
    for keys in ["ddjp", ":m 15<CR>"] {
        assert_eq!(after(keys).0, moved, "{keys}");
    }
    let (text, core) = after("onew<Esc>");
    assert_eq!((text.lines().nth(11), shown(&core).len()), (Some("new"), 7));
    // One that isn't about whole lines is as ever.
    assert_eq!(after("x").0.lines().nth(2), Some("n one() {"));
    assert_eq!(shown(&after("Ax<Esc>").1).len(), 6);
    // Undo shows what comes back, and stays where the change was.
    let (text, core) = after("ddu");
    assert_eq!((text + "\n", at(&core).0), (TEXT.to_owned(), 2));
    // There is nothing after the last one.
    let (mut core, file) = with("a\nb {\n    c\n}\n");
    core.keys("zMGdj");
    assert_eq!((core.text(file).lines().count(), shown(&core).len()), (4, 2));
    core.keys("dd");
    assert_eq!(core.text(file), "a");
}

#[test]
fn the_mouse_folds_and_scrolls_by_what_shows() {
    let (mut core, _) = with(TEXT);
    let view = core.active();
    core.keys("5G");
    core.toggle_fold(view, 2);
    assert_eq!((at(&core).0, shown(&core).len()), (2, 8));
    core.toggle_fold(view, 2);
    assert_eq!(shown(&core).len(), 16);
    core.toggle_fold(view, 1);
    assert_eq!(shown(&core).len(), 16);
    core.keys("zM");
    core.resize(view, 3, 40);
    core.scroll(view, 2, 0);
    assert_eq!((core.top(view), at(&core).0), (2, 2));
    core.scroll(view, 1, 0);
    assert_eq!((core.top(view), at(&core).0), (11, 11));
    core.scroll(view, -1, 0);
    assert_eq!(core.top(view), 2);
    core.scroll_to(view, 5);
    assert_eq!(core.top(view), 2);
    core.pointer(view, Pos::new(12, 3), Press::Down(1));
    core.pointer(view, Pos::new(2, 1), Press::Drag);
    assert_eq!((at(&core), shown(&core).len()), ((2, 1), 4));
}

#[test]
fn hidden_lines_are_not_scrolled_over() {
    let block = |n: usize| format!("fn f{n}() {{\n{}}}\n", "    x\n".repeat(200));
    let (mut core, _) = with(&(0..50).map(block).collect::<String>());
    let view = core.active();
    core.resize(view, 10, 40);
    core.keys("zM");
    let of = |core: &Core| (core.top(view) / 202, at(core).0 as usize / 202);
    core.keys("10j");
    assert_eq!(of(&core), (1, 10));
    core.keys("30j");
    assert_eq!(of(&core), (36, 40));
    core.keys("zt");
    assert_eq!(of(&core), (40, 40));
    core.keys("zb");
    assert_eq!(of(&core), (31, 40));
    core.keys("zz");
    assert_eq!(of(&core), (36, 40));
    core.keys("<C-d>");
    assert_eq!(of(&core), (40, 45));
    core.keys("<C-u><C-b>");
    assert_eq!(of(&core), (27, 36));
    core.keys("M");
    assert_eq!(of(&core), (27, 31));
    core.keys("G");
    assert_eq!((shown(&core).len(), of(&core)), (10, (40, 49)));
}

/// Whatever is typed: the cursor's line and the first one show, and so many as there is room for.
#[test]
fn the_cursor_is_never_hidden() {
    let keys: Vec<&str> = "zc zo za zC zO zA zM zR j k 3j 2k G gg } { w b e ge dd 2dd dj dk yy p P o<Esc> O<Esc> ix<CR>y<Esc> V v <Esc> d y > < >> J u <C-r> . 5G 12G ma 'a `a <C-o> /y<CR> n N x D cc<Esc> :m0<CR> :t.<CR> <C-d> <C-u> <C-f> <C-b> zz zt zb H L M gv o % ggVG gUU"
        .split(' ')
        .collect();
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 11) as usize % n
    };
    for _ in 0..1500 {
        let (mut core, file) = with(TEXT);
        let mut typed = String::new();
        core.resize(core.active(), 6, 30);
        for _ in 0..25 {
            let next = keys[below(keys.len())];
            typed.push_str(next);
            core.keys(next);
            let (view, line) = (core.active(), at(&core).0 as usize);
            let lines: Vec<usize> = core.shown(view).into_iter().flatten().collect();
            assert!(lines.contains(&line), "{typed}: {line} isn't in {lines:?}");
            assert_eq!(lines[0], core.top(view), "{typed}");
            assert!(lines.is_sorted() && *lines.last().unwrap() < core.line_count(file), "{typed}: {lines:?}");
        }
    }
}

#[test]
fn blocks_have_an_edge() {
    let (mut core, file) = with(TEXT);
    let view = core.active();
    core.resize(view, 30, 80);
    let scopes = |core: &Core| core.scopes(view).iter().map(|s| (s.first, s.last, s.column)).collect::<Vec<_>>();
    assert_eq!(scopes(&core), [(2, 10, 0), (3, 4, 4), (5, 7, 4), (12, 14, 0)]);
    // One that is folded is only a line, and what is hidden isn't there.
    core.keys("3Gzc");
    assert_eq!(scopes(&core), [(12, 14, 0)]);
    core.keys("zo4Gzc");
    assert_eq!(scopes(&core), [(2, 10, 0), (5, 7, 4), (12, 14, 0)]);
    core.keys("zR");
    // Only those that something on the screen is in.
    core.resize(view, 2, 80);
    core.scroll_to(view, 4);
    assert_eq!(scopes(&core), [(2, 10, 0), (3, 4, 4), (5, 7, 4)]);
    // Comments and the like can be folded, but have no edge. A `{` on its own line is no more
    // than the start.
    let text = "/* a\n * b */\nint f()\n{\n    x;\n}\n# One\ntext\n\ntext\n";
    let (mut core, other) = with(text);
    assert_eq!(file, other);
    let folds = [(0, 1), (2, 5), (6, 9)].map(|(first, last)| Fold { first, last, closes: false });
    core.resize(view, 30, 80);
    core.set_folds(other, Some(folds.to_vec()));
    assert_eq!(scopes(&core), [(2, 5, 0)]);
}
