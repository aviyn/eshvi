//! Random keys, with clicks, the wheel, language servers and other programs in between: nothing
//! may panic, the cursor stays in the text and between its characters, Esc always ends what is
//! going on, and undoing everything gives the first text again. (`vim.rs` asks whether the text
//! is right.)
//!
//!     FROM=1 COUNT=100000 cargo test --release -p ed-core --test random -- --nocapture

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};

use ed_core::{Core, Out};
use ed_proto::{Fold, Hint, Key, Mode, Pos, Press, ViewId};
use unicode_segmentation::UnicodeSegmentation;

struct Random(u64);

impl Random {
    fn new(seed: u64) -> Random {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..5 {
            random.below(2);
        }
        random
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }

    fn of<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.below(all.len())]
    }
}

const TEXTS: [&str; 10] = [
    "",
    "\n",
    "a",
    "one two three\nfour (five) \"six\"\n\n  seven {\n    eight\n  }\n",
    "日本語 テスト\n\tx\ty\n👨‍👩‍👧 family\n",
    "a\u{301}e\u{301}\n\u{301}x 🇸🇺🇸\n\u{915}\u{93e}\u{92e} 👍🏽\n",
    "a\r\nb\r\nc\r\n",
    "fn main() {\n    if a {\n        b(1, 2);\n    } else {\n        c[3];\n    }\n}\n",
    "<a><b>x</b></a>\n0x1f -7 009\nfoo.bar_baz-qux",
    "a\r\nb\n\nc",
];

const KEYS: &str = "h j k l w b e ge W B E 0 ^ $ gg G { } ( ) % H M L f t F T ; , x X dd D d c y yy p P u u <C-r> . i a I A o O s S r R ~ g~ gu gU J gJ \
    v V <C-v> <Esc> <Esc> <Esc> <Esc> > >> <lt> <lt><lt> q qa @a @@ m ma `a 'a '' `` <C-o> <Tab> <C-d> <C-u> <C-f> <C-b> zz zt zb za zc zo zR zM \
    n N * # /a<CR> ?o<CR> /\\w\\+<CR> iw aw i( a( i\" a\" i{ a{ it at ip ap 2 3 10 \"a \"_ \"A <C-a> <C-x> gv gi gsa gsaiw) gsd gsd( gsr gsr(] <CR> <BS> <Del> \
    <Left> <Right> <Up> <Down> <Home> <End> <C-w> <C-w>v <C-w>s <C-w>c <C-w>h <C-w>l <C-w>= <C-w>z <C-n> <C-n> <C-p> <C-h> <C-r>a x y 日 \u{301} 🇸 🇺 🏽 \u{93e} ( ) \" ' { } [ ] \
    gj gk gn gN sa So se 99999999sx <CR> <Tab> <Tab> <Tab> <S-Tab> <C-Up> <C-Down> mI : / y y n a q l";

const LINES: [&str; 34] = [
    "%s/a/b/g", "s/o/x", r"%s/\(\w\)/\1\1/g", "%s/$/;/", "%s/^/  /", r"%s/e/\r/g", "%s/a/b/gc", "%s/./xy/gc", r"%s/\w\+/日/gc", "d", "1,$d", "m0", "m$", "t.", "1t$",
    "2,3m0", "sort", "sort! u", "%norm Ax", "norm dd", "noh", "set nowrap", "set wrap", "set ts=3", "vs", "sp", "only", "5", "'<,'>d", "'<,'>s/a/b", "e /other", "-1", "set jumplabels", "set nojumplabels noautopairs",
];

const SNIPPETS: [&str; 9] = [
    "f(${1:a}, ${2:b})", "$1$1.${1:x}$1", "${1:a ${2:b}} $1 $2$0", "<$1>\n\t$0\n</$1>", "${1|日本,x|}${2:\u{301}}${0:end}", "$2${1:\n}$2${2/(.)/$1$1/g}", "\u{301}$1\u{301}", "x", "",
];

/// What happens, and how it is written down.
#[derive(Clone, Debug)]
enum Do {
    Keys(String),
    /// Something else, by a number for what it is and one for the rest.
    Other(usize, u64),
}

fn cursor_is_right(core: &Core, view: ViewId) {
    let file = core.file_of(view).unwrap();
    for cursor in core.cursors(view) {
        let selected = cursor.selection.map(|s| s.anchor);
        for pos in std::iter::once(cursor.pos).chain(selected) {
            assert!((pos.line as usize) < core.line_count(file), "{pos:?} is after the text");
            // (A line break of Windows', where not all are, is one character with its line feed.)
            let line = core.text_of_line(file, pos.line as usize) + if pos.line as usize + 1 < core.line_count(file) { "\n" } else { "" };
            assert!(line.grapheme_indices(true).any(|(at, _)| at == pos.byte as usize) || pos.byte as usize == line.len(), "{pos:?} is inside a character of {line:?}");
        }
    }
}

fn other(core: &mut Core, what: usize, seed: u64) -> String {
    let random = &mut Random::new(seed);
    let (view, _) = *random.of(&core.areas());
    let file = core.file_of(view).unwrap();
    let count = core.line_count(file);
    let pos = |random: &mut Random, core: &Core| {
        let line = random.below(count + 1);
        Pos::new(line as u32, random.below(core.text_of_line(file, line).len() + 2) as u32)
    };
    match what {
        0 | 1 => {
            let at = pos(random, core);
            let press = *random.of(&[Press::Down(1), Press::Down(1), Press::Down(2), Press::Down(3), Press::Extend, Press::Drag, Press::Drag, Press::Add]);
            core.pointer(view, at, press);
            format!("{press:?} at {at:?}")
        }
        2 => {
            let mut folds: Vec<Fold> = (0..random.below(4)).map(|_| (random.below(count), 1 + random.below(4))).filter(|(a, n)| a + n < count).map(|(a, n)| Fold { first: a as u32, last: (a + n) as u32, closes: false }).collect();
            folds.sort_by_key(|f| (f.first, std::cmp::Reverse(f.last)));
            core.set_folds(file, Some(folds.clone()));
            format!("{folds:?}")
        }
        3 => {
            let mut hints: Vec<Hint> = (0..random.below(5))
                .map(|_| {
                    let line = random.below(count);
                    let places: Vec<usize> = core.text_of_line(file, line).char_indices().map(|(at, _)| at).chain([0]).collect();
                    Hint { at: Pos::new(line as u32, *random.of(&places) as u32), text: ": i32".into(), of_next: random.below(2) == 0 }
                })
                .collect();
            hints.sort_by_key(|h| h.at);
            core.set_hints(file, hints.clone());
            format!("{hints:?}")
        }
        4 | 5 => {
            let changes: Vec<_> = (0..1 + random.below(3))
                .map(|_| {
                    let (a, b) = (pos(random, core), pos(random, core));
                    (a.min(b)..a.max(b), random.of(&["", "x", "a\nb", "\r\n", "日", "\u{301}", "🇺"]).to_string())
                })
                .collect();
            let result = core.apply(file, changes.clone());
            format!("a server: {changes:?} {result:?}")
        }
        6 => {
            let (lines, columns) = (random.below(20) as i32 - 10, random.below(20) as i32 - 10);
            core.scroll(view, lines, columns);
            format!("the wheel: {lines} {columns}")
        }
        7 => {
            let line = random.below(12);
            core.scroll_to(view, line);
            format!("scrolled to {line}")
        }
        8 => {
            let line = random.below(12);
            core.toggle_fold(view, line);
            format!("a fold at {line}")
        }
        9 => {
            core.focus(view);
            format!("split {view:?}")
        }
        10 => {
            let text = *random.of(&TEXTS);
            if !core.modified(file) {
                core.reload(file, text);
                assert_eq!((core.contents(file).as_str(), core.modified(file)), (text, false));
            }
            format!("read again: {text:?}")
        }
        11..=13 => {
            let snippet = *random.of(&SNIPPETS);
            if core.mode() != Mode::Insert {
                core.keys(random.of(&["<Esc><Esc>i", "<Esc><Esc>A", "<Esc><Esc>o", "<Esc><Esc>viwc"]));
            }
            core.key(Key::Snippet(snippet.into()));
            format!("a snippet: {snippet:?}")
        }
        _ => {
            let (rows, columns) = (random.below(12) as u32, random.below(40) as u32);
            core.resize(view, rows, columns);
            format!("{rows} rows of {columns}")
        }
    }
}

/// Do all of it. What was done is in `DONE`.
fn play(text: &str, all: &[Do]) {
    DONE.with(|d| d.borrow_mut().clear());
    let note = |what: String| DONE.with(|d| d.borrow_mut().push(what));
    let mut core = Core::new();
    let file = core.open("/a", text, None, None);
    core.resize(core.active(), 10, 30);
    if text.len().is_multiple_of(2) {
        core.keys(":set jumplabels autopairs<CR>");
    }
    // (Reading it again is no change to undo everything of, as its line breaks are others then.)
    let mut start = Some(core.contents(file));
    for one in all {
        match one {
            Do::Keys(keys) => {
                note(keys.clone());
                core.keys(keys);
            }
            Do::Other(what, seed) => {
                // (For when it panics.)
                note(format!("[{what} {seed}]"));
                let said = other(&mut core, *what, *seed);
                DONE.with(|d| *d.borrow_mut().last_mut().unwrap() = format!("[{said}]"));
                if *what == 10 {
                    start = None;
                }
            }
        }
        for out in core.take() {
            match out {
                Out::Open { path, split, at } => {
                    core.open(&path, "other\ntext\n", split, at);
                }
                Out::Write { file, path, .. } => {
                    let path = path.or(core.path(file).map(str::to_owned)).unwrap_or_default();
                    core.written(file, Ok(&path));
                }
                Out::Read { file: of } => {
                    core.reload(of, "read\nagain");
                    start = start.filter(|_| of != file);
                }
                _ => {}
            }
        }
        for (view, _) in core.areas() {
            cursor_is_right(&core, view);
            core.shown(view);
            let lines = core.line_count(core.file_of(view).unwrap());
            core.matches(view, 0..lines);
            let _ = (core.scopes(view), core.brackets(view), core.leaping(view));
            (0..lines).for_each(|l| drop(core.folding(view, l)));
        }
        let _ = (core.begun(), core.preview_at(), core.marks(), core.undoable(), core.arrangement());
        core.selected_on(0..core.line_count(core.file_of(core.active()).unwrap()));
        core.asked();
        let _ = (core.field(), core.choices().len());
    }
    core.keys("<Esc><Esc><Esc><Esc>");
    assert_eq!(core.mode(), Mode::Normal, "it is stuck");
    if let Some(start) = start.filter(|_| core.files().contains(&file)) {
        core.select(file);
        core.keys("999u");
        assert_eq!(core.contents(file), start, "undone");
        core.keys("999<C-r>999u");
        assert_eq!(core.contents(file), start, "undone again");
    }
}

thread_local! {
    static DONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static WHY: RefCell<String> = const { RefCell::new(String::new()) };
}

#[test]
fn random_keys_and_the_rest() {
    let number = |name: &str, or: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let (from, count) = (number("FROM", 1), number("COUNT", 1500));
    // (Only for this thread: the hook is all threads'.)
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| WHY.with(|w| *w.borrow_mut() = info.to_string())));
    let mut wrong = Vec::new();
    let keys: Vec<&str> = KEYS.split_whitespace().collect();
    for seed in from..from + count {
        let mut random = Random::new(seed);
        let text = *random.of(&TEXTS);
        let mut all: Vec<Do> = (0..1 + random.below(40))
            .map(|_| match random.below(12) {
                0..3 => Do::Other(random.below(15), random.below(1 << 40) as u64),
                3 => Do::Keys(format!("<Esc>:{}<CR>", random.of(&LINES))),
                _ => Do::Keys(random.of(&keys).to_string()),
            })
            .collect();
        let fails = |all: &[Do]| catch_unwind(AssertUnwindSafe(|| play(text, all))).is_err();
        if !fails(&all) {
            continue;
        }
        // Without what isn't needed for it.
        let place = |why: &str| why.lines().next().unwrap_or_default().to_owned();
        let why = WHY.with(|w| place(&w.borrow()));
        let mut at = 0;
        while at < all.len() {
            let one = all.remove(at);
            if !fails(&all) || WHY.with(|w| place(&w.borrow())) != why {
                all.insert(at, one);
                at += 1;
            }
        }
        fails(&all);
        wrong.push(format!("{seed}: {text:?} {}\n    {}", DONE.with(|d| d.borrow().join(" ")), WHY.with(|w| w.borrow().replace('\n', " "))));
        if wrong.len() == 12 {
            break;
        }
    }
    std::panic::set_hook(before);
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
