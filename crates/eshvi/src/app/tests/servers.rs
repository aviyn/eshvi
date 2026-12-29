//! What a language server knows, in the window: with the fake one (`ed-lsp/src/fake.rs`), which
//! this program is too.

use ed_lsp::fake;
use ed_proto::Pos;

use super::*;

#[test]
fn fake_server() {
    fake::serve_if_asked();
}

/// An `init.lua` with the fake server, for the files that end with `.fake`.
pub(super) fn init(env: &[(&str, &str)]) -> String {
    let quoted = |s: &str| serde_json::to_string(s).unwrap();
    let cmd: Vec<String> = fake::command().iter().map(|c| quoted(c)).collect();
    let env: Vec<String> = fake::env(env).iter().map(|(k, v)| format!("{k} = {}", quoted(v))).collect();
    format!("language.add('fake', {{ extensions = 'fake' }})\nlsp.server('fake', {{ cmd = {{ {} }}, filetypes = 'fake', env = {{ {} }} }})", cmd.join(", "), env.join(", "))
}

pub(super) fn open(home: &Home) -> Win {
    let mut w = home.open(&["a.fake"]);
    // (Its names are the last thing it is asked for at the start.)
    w.until("the server runs", |w| w.active().is_some_and(|v| v.within == ["one"]));
    w
}

pub(super) fn home(text: &str) -> Home {
    Home::new(&[("work/a.fake", text), ("work/b.fake", "x\n  y = one\ndef two\n"), (".config/eshvi/init.lua", &init(&[]))])
}

/// The texts on the screen that are drawn above the splits, or anywhere.
/// Changes since the last commit and problems have marks of their own, also on one line.
#[test]
fn changes_and_problems_are_told_apart() {
    let home = home("def one\nold\nis odd\ngone\n\nlast one\nend\n");
    let git = |args: &[&str]| {
        let mut git = std::process::Command::new("git");
        assert!(git.arg("-C").arg(home.0.join("work")).args(["-c", "user.name=t", "-c", "user.email=t@example.com"]).args(args).output().unwrap().status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "a.fake"]);
    git(&["commit", "-qm", "first"]);
    let long = "a line that is so long that it goes on in the next row, and in one more after that, ".repeat(2);
    home.write("work/a.fake", &format!("def one\nis wrong here\nnew\n{long}\nis odd\n\nlast one\n"));
    let mut w = open(&home);
    w.until("both are known", |w| {
        w.decos.totals() == Problems { errors: 1, warnings: 1 } && w.active().unwrap().lines.iter().filter(|l| l.change.is_some()).count() == 5
    });
    quiet(&mut w);
    w.h.snapshot("changes");
}

pub(super) fn drawn(w: &Win) -> Vec<String> {
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    w.h.output().shapes.iter().for_each(|s| texts(&s.shape, &mut out));
    out
}

fn shows(w: &Win, part: &str) -> bool {
    drawn(w).iter().any(|t| t.contains(part))
}

#[track_caller]
fn until_shown(w: &mut Win, part: &str) {
    let end = Instant::now() + std::time::Duration::from_secs(10);
    while !shows(w, part) {
        assert!(Instant::now() < end, "never: {part}; {:?}", drawn(w));
        w.h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// For a picture: the bars are gone.
pub(super) fn quiet(w: &mut Win) {
    let window = w.h.state_mut().as_mut().unwrap();
    window.scrollbars.mode = ui::scrollbar::Mode::Never;
    w.settle();
    std::thread::sleep(std::time::Duration::from_millis(200));
    w.settle();
}

#[test]
fn what_is_wrong_is_in_the_text_the_status_bar_and_the_explorer() {
    let home = home("def one\nis wrong here\nis odd\nfine\n");
    let mut w = open(&home);
    w.until("it is counted", |w| w.decos.totals() == Problems { errors: 1, warnings: 1 });
    w.settle();
    assert_eq!(w.w().decos.get(&home.0.join("work/a.fake"), false).problems.errors, 1);
    let sign = |w: &Win, row: usize| w.w().editor.grid_text(grid_of(w.w().active().unwrap().view))[row].starts_with(" ●");
    assert_eq!([0, 1, 2, 3].map(|r| sign(&w, r)), [false, true, true, false]);
    // F8 goes to the next one and says what it is, until the next key.
    w.key(Key::F8, Modifiers::NONE);
    until_shown(&mut w, "wrong is wrong");
    assert_eq!(w.w().active().unwrap().cursors[0].pos, Pos::new(1, 3));
    quiet(&mut w);
    w.h.snapshot("a_problem");
    w.typed("l");
    w.settle();
    assert!(!shows(&w, "wrong is wrong"));
    // The list.
    w.typed(" sd");
    w.until("the list is there", |w| w.picker.is_open());
    w.settle();
    until_shown(&mut w, "odd is odd");
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is gone to", |w| w.active().unwrap().cursors[0].pos == Pos::new(2, 3));
}

#[test]
fn a_popup_is_at_its_word_and_goes_with_the_next_key() {
    let home = home("def one\n\n\n\n\n\n\n\n\n\n    text\n");
    let mut w = open(&home);
    w.typed("Gw");
    w.typed("K");
    until_shown(&mut w, "\"def one");
    w.settle();
    quiet(&mut w);
    w.h.snapshot("a_hover");
    w.typed("j");
    w.settle();
    assert!(!shows(&w, "\"def one"));
}

#[test]
fn a_menu_completes_what_is_typed_and_a_click_does_too() {
    let home = home("def one\n\n\n");
    let mut w = open(&home);
    w.typed("jo");
    w.typed("fo");
    until_shown(&mut w, "formula");
    w.settle();
    quiet(&mut w);
    w.h.snapshot("completing");
    w.key(Key::Tab, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is typed", |w| w.active().unwrap().lines[2].text.as_ref() == "formula");
    w.settle();
    assert!(!shows(&w, "format"));
    w.key(Key::Enter, Modifiers::NONE);
    w.typed("le.");
    until_shown(&mut w, "lend()");
    w.settle();
    // (Under the cursor, two rows down in the menu.)
    let view = w.w().active().unwrap().view;
    let at = w.w().point_of(view, Pos::new(3, 3)).unwrap();
    let height = w.w().renderer.metrics().height;
    w.click(at + Vec2::new(12.0, height * 2.0 + 12.0));
    w.until("it is typed too", |w| w.active().unwrap().lines[3].text.as_ref() == "le.lend");
    // What the call wants.
    w.typed("(");
    until_shown(&mut w, "lend(one, two)");
    assert_eq!(w.w().active().unwrap().lines[3].text.as_ref(), "le.lend()");
}

#[test]
fn places_are_chosen_from_a_list() {
    let home = home("def one\none\ntwo\n");
    let mut w = open(&home);
    w.typed("jgr");
    w.until("the list is there", |w| w.picker.is_open());
    w.settle();
    until_shown(&mut w, "y = one");
    quiet(&mut w);
    w.h.snapshot("references");
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is open there", |w| w.active().unwrap().cursors[0].pos == Pos::new(1, 6) && w.tabs.len() == 2);
    // Names in the whole project, as they are typed.
    w.act(Act::Do(Do::ProjectSymbols));
    w.until("the list is there", |w| w.picker.is_open());
    w.typed("tw");
    // (Enter waits for the answer.)
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is gone to", |w| w.active().unwrap().cursors[0].pos == Pos::new(2, 4));
}

#[test]
fn hints_and_what_can_be_done_about_a_problem() {
    let home = home("def one\nlet wrong = one(1, 2)\nlet two\n");
    let mut w = open(&home);
    let hinted = |w: &Window| w.active().unwrap().lines.iter().map(|l| l.hints.len()).collect::<Vec<_>>();
    w.until("the hints are there", |w| hinted(w) == [0, 2, 1] && w.decos.totals().errors == 1);
    quiet(&mut w);
    w.h.snapshot("hints");
    // From the menu, as it says.
    let on = |w: &Win| w.w().item_state(&w.h.ctx, Act::Do(Do::Hints)).checked;
    assert_eq!(on(&w), Some(true));
    w.act(Act::Do(Do::Hints));
    w.until("they are gone", |w| hinted(w) == [0, 0, 0]);
    assert_eq!(on(&w), Some(false));
    w.typed("j");
    w.key(Key::Period, Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE });
    w.until("the list is there", |w| w.picker.is_open());
    w.settle();
    quiet(&mut w);
    w.h.snapshot("code_actions");
    w.typed("put");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is right", |w| w.active().unwrap().lines[1].text.as_ref() == "let right = one(1, 2)");
    assert!(!w.w().picker.is_open());
}
