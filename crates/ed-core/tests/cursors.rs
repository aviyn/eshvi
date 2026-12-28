//! Several cursors at once.

use ed_core::{Core, Out};
use ed_proto::{FileId, Mode, Pos, Press};

fn with(text: &str) -> (Core, FileId) {
    let mut core = Core::new();
    let file = core.open("/a", text, None, None);
    core.take();
    (core, file)
}

/// The text after `keys`, and where the cursors are, the main one first.
fn after(text: &str, keys: &str) -> (String, Vec<(u32, u32)>) {
    let (mut core, file) = with(text);
    core.keys(keys);
    (core.text(file), places(&core))
}

fn places(core: &Core) -> Vec<(u32, u32)> {
    core.cursors(core.active()).iter().map(|c| (c.pos.line, c.pos.byte)).collect()
}

fn text(text: &str, keys: &str) -> String {
    after(text, keys).0
}

/// What is selected at each cursor, in the text's order.
fn selected(core: &Core, file: FileId) -> Vec<String> {
    let mut all: Vec<_> = core.selected_on(0..core.line_count(file));
    all.sort_by_key(|(line, bytes)| (*line, bytes.start));
    all.into_iter().map(|(line, bytes)| core.text_of_line(file, line).get(bytes).unwrap_or("\n").to_owned()).collect()
}

const WORDS: &str = "foo a foo\nfoobar foo\nb foo";

#[test]
fn matches_are_added_one_by_one() {
    let (mut core, file) = with(WORDS);
    core.keys("l<C-n>");
    assert_eq!((selected(&core, file), core.mode(), places(&core).len()), (vec!["foo".into()], Mode::Visual, 1));
    core.keys("<C-n><C-n>");
    // (Whole words.)
    assert_eq!(places(&core), [(1, 9), (0, 2), (0, 8)]);
    assert_eq!(selected(&core, file), ["foo"; 3]);
    core.keys("<C-n>");
    assert_eq!(places(&core).len(), 4);
    core.take();
    core.keys("<C-n>");
    assert!(matches!(&core.take()[..], [Out::Message { error: false, .. }]) && places(&core).len() == 4);
    core.keys("cxy");
    assert_eq!((core.text(file).as_str(), core.mode()), ("xy a xy\nfoobar xy\nb xy", Mode::Insert));
    core.keys("<BS>z<Esc>");
    assert_eq!((core.text(file).as_str(), core.mode(), places(&core).len()), ("xz a xz\nfoobar xz\nb xz", Mode::Normal, 4));
    core.keys("<Esc>");
    assert_eq!(places(&core), [(2, 3)]);
    // It is one step.
    core.keys("u");
    assert_eq!(core.text(file), WORDS);
    core.keys("<C-r>");
    assert_eq!(core.text(file), "xz a xz\nfoobar xz\nb xz");
}

#[test]
fn a_selection_is_looked_for_anywhere() {
    assert_eq!(text(WORDS, "vll<C-n><C-n><C-n>cx<Esc>"), "x a x\nxbar x\nb foo");
    assert_eq!(text("a.b axb a.b", "vll<C-n><C-n>d"), " axb ");
    // One that was changed since.
    assert_eq!(text("ab ac ab ac", "<C-n>h<Esc>vl<C-n>d"), " ac  ac");
    assert_eq!(text("one\ntwo\none\ntwo", "vj<C-n>d"), after("one\ntwo\none\ntwo", "vj<C-n>d").0);
}

#[test]
fn matches_are_left_out() {
    // `q` goes on to the next, `Q` doesn't.
    assert_eq!(text(WORDS, "<C-n><C-n>q<C-n>cx<Esc>"), "x a foo\nfoobar x\nb x");
    assert_eq!(text(WORDS, "<C-n><C-n><C-n>Qcx<Esc>"), "x a x\nfoobar foo\nb foo");
    // `n` and `N` choose which.
    assert_eq!(text(WORDS, "<C-n><C-n><C-n>nQcx<Esc>"), "foo a x\nfoobar x\nb foo");
    assert_eq!(text(WORDS, "<C-n><C-n><C-n>NQcx<Esc>"), "x a foo\nfoobar x\nb foo");
    assert_eq!(after(WORDS, "<C-n>Q").1, [(0, 2)]);
}

#[test]
fn it_acts_at_each() {
    assert_eq!(text(WORDS, "<C-n><C-n>ix<Esc>"), "xfoo a xfoo\nfoobar foo\nb foo");
    assert_eq!(text(WORDS, "<C-n><C-n>ax<Esc>"), "foox a foox\nfoobar foo\nb foo");
    assert_eq!(text(WORDS, "<C-n><C-n>d"), " a \nfoobar foo\nb foo");
    assert_eq!(text("foo1 foo2", "vll<C-n>lrx"), "xxxx xxxx");
    let lines = "one two\nthree four\nfive six";
    assert_eq!(text(lines, "<C-Down><C-Down>x"), "ne two\nhree four\nive six");
    assert_eq!(text(lines, "<C-Down><C-Down>dw"), "two\nfour\nsix");
    assert_eq!(text(lines, "<C-Down><C-Down>wciwX<Esc>"), "one X\nthree X\nfive X");
    assert_eq!(text(lines, "<C-Down><C-Down>A;<Esc>I- <Esc>"), "- one two;\n- three four;\n- five six;");
    assert_eq!(text(lines, "<C-Down>o=<CR>-<Esc>"), "one two\n=\n-\nthree four\n=\n-\nfive six");
    assert_eq!(text(lines, "<C-Down><C-Down>x."), "e two\nree four\nve six");
    assert_eq!(text(lines, "<C-Down>gUiw"), "ONE two\nTHREE four\nfive six");
    assert_eq!(text("a 1\na 5", "<C-Down>3<C-a>"), "a 4\na 8");
    assert_eq!(text(lines, "<C-Down>dd"), "five six");
}

#[test]
fn each_puts_what_it_took() {
    let lines = "a 1\nb 2\nc 3";
    assert_eq!(text(lines, "<C-Down><C-Down>yiw$p"), "a 1a\nb 2b\nc 3c");
    assert_eq!(text(lines, "<C-Down><C-Down>\"qdiw$\"qp"), " 1a\n 2b\n 3c");
    assert_eq!(text(lines, "<C-Down><C-Down>\"+yiw$\"+p"), "a 1a\nb 2b\nc 3c");
    assert_eq!(text(lines, "<C-Down><C-Down>yiwA<C-r>\"<Esc>"), "a 1a\nb 2b\nc 3c");
    // With one again, all of it is there.
    let (mut core, _) = with(lines);
    core.keys("<C-Down><C-Down>\"+yiw");
    assert_eq!(core.register('+'), Some(("c".into(), false)));
    core.keys("<Esc>");
    assert_eq!(core.register('+'), Some(("a\nb\nc".into(), false)));
    core.keys("gg<C-Down>yy<Esc>");
    assert_eq!(core.register('"'), Some(("a 1\nb 2\n".into(), true)));
}

#[test]
fn above_and_below() {
    let lines = "one two\n\nthree four\nfive";
    assert_eq!(after(lines, "w<C-Down><C-Down><C-Down>").1, [(3, 3), (0, 4), (1, 0), (2, 4)]);
    assert_eq!(after(lines, "<C-Up>").1, [(0, 0)]);
    assert_eq!(after(lines, "G$<C-Up><C-Up><C-Up><C-Up>").1.len(), 4);
    // Back over one that is there: that is the main one.
    assert_eq!(after(lines, "<C-Down><C-Down><C-Up>").1, [(1, 0), (0, 0), (2, 0)]);
    // While something is typed.
    let (mut core, file) = with("ab\ncd\n");
    core.keys("A;<C-Down>x<Esc>");
    assert_eq!((core.text(file).as_str(), places(&core)), ("ab;x\ncdx", vec![(1, 2), (0, 3)]));
}

#[test]
fn what_is_only_for_one_ends_it() {
    let (mut core, file) = with(WORDS);
    for keys in ["gg", "zz", "/foo<CR>", "gd", "u", "G", ">>", "mm", "<C-d>", "\"a", "3"] {
        core.keys("gg0<C-Down><C-Down>");
        assert_eq!(places(&core).len(), 3, "{keys}");
        core.keys(keys);
        let several = matches!(keys, "\"a" | "3");
        assert_eq!(places(&core).len(), if several { 3 } else { 1 }, "{keys}");
        core.keys("<Esc><Esc>");
        assert_eq!((places(&core).len(), core.is_pending()), (1, false), "{keys}");
    }
    assert_eq!(core.text(file), text(WORDS, "G>>"));
    let (mut core, file) = with(WORDS);
    core.keys("<C-Down>kd/a<CR>");
    assert_eq!((core.text(file).as_str(), places(&core).len()), ("a foo\nfoobar foo\nb foo", 1));
    // Commands leave them, and what those change moves them.
    let (mut core, file) = with("a\nb\nc\nd");
    core.keys("jj<C-Down>:1d<CR>x");
    assert_eq!((core.text(file).as_str(), places(&core).len()), ("\n\nd", 2));
}

#[test]
fn those_that_meet_are_one() {
    assert_eq!(after("one two", "<C-n>").1.len(), 1);
    assert_eq!(after("one one one", "<C-n><C-n><C-n><Esc>").1, [(0, 10)]);
    assert_eq!(after("one one one", "<C-n><C-n><C-n>d0").1, [(0, 0)]);
    // Both in a line that goes.
    assert_eq!(after("one one\ntwo\nthree", "<C-n><C-n>vdd").0, "two\nthree".to_owned());
    // Where one can't, the rest go on.
    let (mut core, file) = with("(a)\nb\n(c)");
    core.keys("<C-Down><C-Down>ci(x<Esc>");
    assert_eq!((core.text(file).as_str(), places(&core).len()), ("(x)\nb\n(x)", 2));
}

#[test]
fn the_mouse() {
    let (mut core, file) = with("one\ntwo\nthree");
    let view = core.active();
    core.pointer(view, Pos::new(1, 1), Press::Add);
    core.pointer(view, Pos::new(2, 2), Press::Add);
    assert_eq!(places(&core), [(2, 2), (0, 0), (1, 1)]);
    core.pointer(view, Pos::new(1, 1), Press::Add);
    core.keys("x");
    assert_eq!(core.text(file), "ne\ntwo\nthee");
    core.pointer(view, Pos::new(1, 1), Press::Down(1));
    assert_eq!(places(&core), [(1, 1)]);
    // While something is typed.
    core.keys("i");
    core.pointer(view, Pos::new(0, 2), Press::Add);
    core.keys("x<Esc>");
    assert_eq!(core.text(file), "nex\ntxwo\nthee");
}

#[test]
fn another_split_or_file_has_one() {
    let (mut core, _) = with("one\ntwo\n");
    core.keys("<C-Down><C-w>v");
    assert_eq!(places(&core).len(), 1);
    core.keys("<C-Down>");
    core.open("/b", "x\ny\n", None, None);
    assert_eq!(places(&core).len(), 1);
    core.keys("<C-Down>x");
    assert_eq!(core.text(core.file_of(core.active()).unwrap()), "\n");
}

#[test]
fn a_change_from_elsewhere_moves_them() {
    let (mut core, file) = with("one\ntwo\nthree");
    core.keys("w<C-Down>");
    core.apply(file, vec![(Pos::new(0, 0)..Pos::new(0, 0), "zero\n".into())]).unwrap();
    assert_eq!(places(&core), [(3, 0), (2, 0)]);
    core.keys("ia");
    core.apply(file, vec![(Pos::new(0, 0)..Pos::new(1, 0), String::new())]).unwrap();
    core.keys("b<BS><BS><Esc>");
    assert_eq!(core.text(file), "one\ntwo\nthree");
}

#[test]
fn a_recording_has_them() {
    let (mut core, file) = with("a b\na b\na b\na b\n");
    core.keys("qq<C-Down>Ax<Esc><Esc>jq0@q");
    assert_eq!(core.text(file), "a bx\na bx\na bx\na bx");
}

/// Each cursor does in its line what it would do alone. (But for `.`, which does at each what the
/// last one of them did.)
#[test]
fn each_line_is_changed_as_if_alone() {
    let lines = ["one two(three, four) five", "  let x = foo.bar[1];", "", "a", "föö \"q r\" (s) 12 -7", "x,y;z  "];
    let keys = [
        "w", "b", "e", "l", "h", "3l", "0", "^", "$", "fo", "t(", ";", ",", "F ", "x", "3x", "X", "D", "dw", "db", "d2w", "de", "diw", "daw", "di(", "da(", "di\"", "ci(q<Esc>", "cwfoo<Esc>", "C;<Esc>",
        "ihi <Esc>", "ahi<Esc>", "I- <Esc>", "A.<Esc>", "s=<Esc>", "S+<Esc>", "ra", "~", "3~", "gUiw", "guw", "g~~", "yiw", "p", "P", "\"ayw", "\"ap", "<C-a>", "3<C-x>", "vey", "ved", "vlc-<Esc>", "viwp", "vllU", "v$d", "vbr*",
        "ia b<C-w>c<Esc>", "a<Left>x<Right>y<Esc>", "ix<BS><BS>y<Esc>", "i<C-r>\"<Esc>", "i\t<Esc>",
    ];
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut below = |n: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 11) as usize % n
    };
    let mut compared = 0;
    for _ in 0..1500 {
        let texts: Vec<&str> = (0..3).map(|_| lines[below(lines.len())]).collect();
        let typed: String = (0..4).map(|_| keys[below(keys.len())]).collect();
        let all = texts.join("\n");
        let alone: Option<Vec<String>> = (0..3)
            .map(|line| {
                let (mut core, file) = with(&all);
                core.keys(&"j".repeat(line));
                // (As it is typed: what a key can't do doesn't keep the next from it. And it stays
                // in its line, step by step.)
                for key in ed_proto::keys(&typed) {
                    core.key(key);
                    if core.line_count(file) != 3 || places(&core)[0].0 != line as u32 {
                        return None;
                    }
                }
                let now = core.text(file);
                let now: Vec<&str> = now.split('\n').collect();
                (0..3).all(|l| l == line || now[l] == texts[l]).then(|| now[line].to_owned())
            })
            .collect();
        let Some(alone) = alone else { continue };
        let (mut core, file) = with(&all);
        core.keys("<C-Down><C-Down>");
        core.keys(&typed);
        if places(&core).len() < 3 {
            continue;
        }
        compared += 1;
        assert_eq!(core.text(file).split('\n').collect::<Vec<_>>(), alone, "{texts:?} {typed}");
        core.keys("<Esc><Esc>99u");
        assert_eq!(core.text(file), all, "{typed}");
    }
    assert!(compared > 200, "{compared}");
}
