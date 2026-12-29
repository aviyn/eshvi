//! The window with a real engine behind it, used with keys and the mouse.

use std::sync::atomic::{AtomicUsize, Ordering};

use ed_engine::Private;
use egui::{Event as Ev, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use host::open_windows::Shared;
use host::Request as _;

use super::*;
use crate::splits::Placed;

mod agent;
mod claude;
mod design;
mod git;
mod markdown;
mod outline;
mod panel;
mod pickers;
mod replace;
mod scripts;
mod servers;
mod session;
mod windows;

/// A home folder of its own, with a folder to work in.
struct Home(PathBuf);

impl Home {
    fn new(files: &[(&str, &str)]) -> Self {
        static HOMES: AtomicUsize = AtomicUsize::new(0);
        let home = std::env::temp_dir().join(format!("eshvi-window-{}-{}", HOMES.fetch_add(1, Ordering::Relaxed), std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("work")).unwrap();
        let home = Self(home.canonicalize().unwrap());
        // (Without one, the servers of this machine would run, and grammars be downloaded.)
        for (path, text) in [(".config/eshvi/init.lua", "treesitter.auto_install = false")].iter().chain(files) {
            home.write(path, text);
        }
        home
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn open(&self, files: &[&str]) -> Win {
        self.start(Opening { folder: Some(self.0.join("work")), files: files.iter().map(|f| self.0.join("work").join(f)).collect(), ..Opening::default() })
    }

    /// One in an app of its own.
    fn start(&self, opening: Opening) -> Win {
        self.among(&Shared::default(), opening)
    }

    fn among(&self, app: &Shared<Opening>, opening: Opening) -> Win {
        self.with_clipboard(app, opening, Private::default)
    }

    fn with_clipboard<C: Clipboard + 'static>(&self, app: &Shared<Opening>, opening: Opening, clipboard: impl Fn() -> C + 'static) -> Win {
        let app = app.clone();
        let n = opening.files.len();
        let folders = self.0.clone();
        let h = Harness::builder().with_size(Vec2::new(900.0, 500.0)).build_ui_state(
            move |ui, window: &mut Option<Window>| {
                let ctx = ui.ctx().clone();
                let window = window.get_or_insert_with(|| Window::new(&ctx, Folders::under(&folders), opening.clone(), Box::new(clipboard()), app.add(&ctx, opening.on())));
                // (A picture taken while it is off would differ.)
                window.blink.enabled = false;
                window.logic(&ctx);
                window.show(ui, None);
            },
            None,
        );
        let mut win = Win { h };
        win.until("the fonts and the text are there", |w| w.pending_fonts.is_none() && !w.shown.is_empty() && !w.tabs.is_empty());
        if n > 0 {
            win.until("the files are open", |w| w.tabs.len() == n && w.tabs.iter().all(|t| t.path.is_some()));
        }
        win.settle();
        win
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Win {
    h: Harness<'static, Option<Window>>,
}

impl Win {
    fn w(&self) -> &Window {
        self.h.state().as_ref().unwrap()
    }

    /// Draw frames until `is` holds.
    #[track_caller]
    fn until(&mut self, what: &str, is: impl Fn(&Window) -> bool) {
        let end = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            self.h.step();
            if is(self.w()) {
                return;
            }
            assert!(Instant::now() < end, "not so after 10 seconds: {what}\n{}", self.all());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Read the settings that another program changed.
    fn reload(&mut self) {
        let ctx = self.h.ctx.clone();
        self.h.state_mut().as_mut().unwrap().read_settings(&ctx, false);
    }

    /// Let the engine answer whatever it was sent.
    fn settle(&mut self) {
        for _ in 0..12 {
            self.h.step();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn event(&mut self, event: Ev) {
        self.h.input_mut().events.push(event);
    }

    fn typed(&mut self, text: &str) {
        self.event(Ev::Text(text.into()));
        self.h.step();
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            self.event(Ev::Key { key, physical_key: None, pressed, repeat: false, modifiers });
            self.h.step();
        }
    }

    /// A key with the text that it types, both in one frame, as a keyboard's come.
    fn press(&mut self, key: Key, text: &str) {
        let modifiers = if text.chars().all(char::is_lowercase) { Modifiers::NONE } else { Modifiers::SHIFT };
        self.event(Ev::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
        self.event(Ev::Text(text.into()));
        self.h.step();
        self.event(Ev::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
        self.h.step();
    }

    fn cmd(&mut self, key: Key, more: Modifiers) {
        self.key(key, Modifiers { mac_cmd: true, command: true, ..more });
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
        self.event(Ev::PointerMoved(pos));
        self.event(Ev::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        self.h.step();
    }

    fn to(&mut self, pos: Pos2) {
        self.event(Ev::PointerMoved(pos));
        self.h.step();
    }

    fn click(&mut self, pos: Pos2) {
        // (What is under the pointer is known from the frame before.)
        self.to(pos);
        self.button(pos, true);
        self.button(pos, false);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.to(from);
        self.button(from, true);
        self.to(from.lerp(to, 0.5));
        self.to(to);
        self.button(to, false);
    }

    /// The first split that is the active one, or that isn't.
    fn split(&self, active: bool) -> Placed {
        let now = self.w().frame.as_ref().unwrap().active;
        self.placed().iter().find(|p| (p.view == now) == active).copied().unwrap()
    }

    fn click_button(&mut self, active: bool) {
        let at = self.split(active).header.right_center() - Vec2::new(ui::style::TAB_PAD * 0.5 + 8.0, 0.0);
        self.click(at);
    }

    fn placed(&self) -> &[Placed] {
        &self.w().splits.placed
    }

    /// The middle of a cell of a split's text.
    fn cell(&self, split: usize, row: usize, col: usize) -> Pos2 {
        let m = self.w().renderer.metrics();
        let gutter = self.w().shown[&self.placed()[split].view].shown.gutter;
        self.placed()[split].text.min + Vec2::new((gutter + col) as f32 * m.width + 1.0, (row as f32 + 0.5) * m.height)
    }

    /// The text that a split shows, without its numbers.
    fn text(&self, split: usize) -> String {
        let view = self.placed()[split].view;
        let skip = self.w().shown[&view].shown.gutter;
        let rows = self.w().editor.grid_text(grid_of(view));
        let rows: Vec<String> = rows.iter().map(|r| r.chars().skip(skip).collect::<String>().replace(ui::renderer::GUIDE, " ").trim_end().to_owned()).collect();
        rows.join("\n").trim_end().to_owned()
    }

    fn all(&self) -> String {
        let messages: Vec<String> = self.w().editor.messages.iter().map(|m| m.text()).collect();
        format!("{:?}\n{messages:?}", self.w().editor.grids.keys().map(|g| self.w().editor.grid_text(*g)).collect::<Vec<_>>())
    }

    fn names(&self) -> Vec<String> {
        self.w().tabs.iter().map(|t| t.path.as_deref().and_then(Path::file_name).map_or(NO_NAME.into(), |n| n.to_string_lossy().into_owned())).collect()
    }

    fn act(&mut self, act: Act) {
        let ctx = self.h.ctx.clone();
        self.h.state_mut().as_mut().unwrap().act(&ctx, act);
        self.settle();
    }

    fn chosen(&mut self, purpose: Purpose, path: Option<PathBuf>) {
        let ctx = self.h.ctx.clone();
        let w = self.h.state_mut().as_mut().unwrap();
        assert_eq!(w.wanted.take(), Some(purpose));
        w.chosen(&ctx, purpose, path);
        self.settle();
    }

    fn message(&self) -> String {
        self.w().editor.messages.last().map(|m| m.text()).unwrap_or_default()
    }
}

const CMD_SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::NONE };

#[test]
fn a_file_is_edited_and_saved() {
    let home = Home::new(&[("work/a.txt", "one\ntwo\n")]);
    let mut w = home.open(&["a.txt"]);
    assert_eq!(w.text(0), "one\ntwo");
    w.typed("A");
    w.typed(" more");
    w.until("the text shows", |w| w.mode() == Mode::Insert && w.tabs[0].modified);
    assert_eq!(w.text(0), "one more\ntwo");
    w.key(Key::Escape, Modifiers::NONE);
    w.typed(":w");
    w.until("the command line shows", |w| w.editor.cmdline.first().is_some_and(|l| l.firstc == ":" && l.text() == "w"));
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is saved", |w| !w.tabs[0].modified && w.editor.cmdline.is_empty());
    assert_eq!(home.read("work/a.txt"), "one more\ntwo\n");
    assert_eq!(w.w().title, "a.txt — work");
}

#[test]
fn two_files_side_by_side_are_resized_and_moved_with_the_mouse() {
    let home = Home::new(&[("work/a.txt", "aaa\n"), ("work/b.txt", "bbb\n")]);
    let mut w = home.open(&["a.txt", "b.txt"]);
    w.cmd(Key::Backslash, Modifiers::NONE);
    w.until("there are two", |w| w.splits.placed.len() == 2);
    w.typed(":e a.txt");
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    assert_eq!((w.text(0), w.text(1)), ("bbb".into(), "aaa".into()));

    // The line between them.
    let line = w.w().splits.lines[0];
    let from = line.from.lerp(line.to, 0.5);
    let before = w.placed()[0].text.width();
    w.drag(from, from + Vec2::new(-100.0, 0.0));
    w.settle();
    assert!((before - w.placed()[0].text.width() - 100.0).abs() < 3.0, "{} {}", before, w.placed()[0].text.width());
    // Twice: the same room for both.
    let line = w.w().splits.lines[0];
    let at = line.from.lerp(line.to, 0.5);
    w.click(at);
    w.click(at);
    w.settle();
    // (The line takes half a column from the left one.)
    assert!((w.placed()[0].text.width() - w.placed()[1].text.width()).abs() < 8.0);
    // Esc: as it was.
    let line = w.w().splits.lines[0];
    let at = line.from.lerp(line.to, 0.5);
    w.to(at);
    w.button(at, true);
    w.to(at + Vec2::new(80.0, 0.0));
    w.settle();
    assert!((w.w().splits.lines[0].from.x - line.from.x - 80.0).abs() < 3.0);
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    assert!((w.w().splits.lines[0].from.x - line.from.x).abs() < 2.0);
    w.button(at, false);

    // A header onto the middle of the other: they change places.
    let (from, to) = (w.placed()[0].header.center(), w.placed()[1].all().center());
    w.drag(from, to);
    w.settle();
    assert_eq!((w.text(0), w.text(1)), ("aaa".into(), "bbb".into()));
    // Onto its lower edge: below it.
    let (from, to) = (w.placed()[0].header.center(), w.placed()[1].text.center_bottom() - Vec2::new(0.0, 10.0));
    w.drag(from, to);
    w.settle();
    let mut rows: Vec<(f32, String)> = (0..2).map(|i| (w.placed()[i].text.min.y, w.text(i))).collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!([&rows[0].1, &rows[1].1], ["bbb", "aaa"]);
    assert_eq!(w.placed()[0].text.width(), w.placed()[1].text.width());
    // The other split's button closes it, and its file stays open.
    let kept = w.w().active().unwrap().file;
    w.click_button(false);
    w.until("there is one", |w| w.splits.placed.len() == 1);
    assert_eq!((w.names(), w.w().active().unwrap().file), (vec!["a.txt".into(), "b.txt".into()], kept));
    // The one whose tab is selected can't be closed so: it makes another beside it.
    let text = w.text(0);
    for splits in [2, 3] {
        w.click_button(true);
        w.until("there is one more", |w| w.splits.placed.len() == splits);
        w.settle();
        assert!((0..splits).all(|i| w.text(i) == text && w.placed()[i].text.min.y == w.placed()[0].text.min.y));
    }
    // With ⌥ there is another one below.
    w.event(Ev::ModifiersChanged(Modifiers::ALT));
    w.click_button(true);
    w.event(Ev::ModifiersChanged(Modifiers::NONE));
    w.until("there are four", |w| w.splits.placed.len() == 4);
    let top = w.placed().iter().map(|p| p.text.min.y).fold(f32::MAX, f32::min);
    assert_eq!(w.placed().iter().filter(|p| p.text.min.y == top).count(), 3);
    let active = w.w().frame.as_ref().unwrap().active;
    for left in [3, 2, 1] {
        w.click_button(false);
        w.until("one less", |w| w.splits.placed.len() == left);
        w.settle();
    }
    assert_eq!((w.names(), w.w().frame.as_ref().unwrap().active), (vec!["a.txt".into(), "b.txt".into()], active));
}

#[test]
fn a_file_goes_to_a_split_by_its_tab() {
    let home = Home::new(&[("work/a.txt", "aaa\n"), ("work/b.txt", "bbb\n")]);
    let mut w = home.open(&["a.txt", "b.txt"]);
    // (The first tab, over its name.)
    let tab = |w: &Win| Pos2::new(w.w().room.min.x + 50.0, w.w().room.min.y - 15.0);
    assert_eq!(w.text(0), "bbb");
    // To the right edge: a split beside the one there.
    let to = w.placed()[0].text.right_center() - Vec2::new(20.0, 0.0);
    let from = tab(&w);
    w.drag(from, to);
    w.until("there are two", |w| w.splits.placed.len() == 2);
    w.settle();
    assert_eq!((w.text(0), w.text(1), w.split(true).view), ("bbb".into(), "aaa".into(), w.placed()[1].view));
    // Into the middle: that split shows it.
    let to = w.placed()[0].text.center();
    w.drag(from, to);
    w.settle();
    assert_eq!((w.text(0), w.text(1), w.split(true).view), ("aaa".into(), "aaa".into(), w.placed()[0].view));
    // Esc, and somewhere else: nothing.
    w.act(Act::Do(Do::NextTab));
    w.settle();
    let before = (w.text(0), w.text(1));
    w.to(from);
    w.button(from, true);
    w.to(to);
    w.key(Key::Escape, Modifiers::NONE);
    w.button(to, false);
    w.drag(from, from + Vec2::new(60.0, 0.0));
    w.settle();
    assert_eq!(((w.text(0), w.text(1)), w.placed().len()), (before, 2));
    // A click is still a click.
    w.click(from);
    w.settle();
    assert_eq!((w.text(0).as_str(), w.placed().len()), ("aaa", 2));
}

#[test]
fn a_split_of_the_same_file_closes_without_the_file() {
    let home = Home::new(&[("work/a.txt", "one\n")]);
    let mut w = home.open(&["a.txt"]);
    w.typed("x");
    w.settle();
    let middle = |w: &mut Win, active: bool| {
        let pos = w.split(active).header.center();
        w.to(pos);
        for pressed in [true, false] {
            w.event(Ev::PointerButton { pos, button: PointerButton::Middle, pressed, modifiers: Modifiers::NONE });
            w.h.step();
        }
    };
    type Way<'a> = (&'a str, &'a dyn Fn(&mut Win));
    let ways: [Way; 7] = [
        ("button", &|w| w.click_button(false)),
        ("middle click", &|w| middle(w, false)),
        ("menu", &|w| w.act(Act::CloseOtherSplits)),
        ("⌘W", &|w| w.act(Act::Close)),
        (":q", &|w| {
            w.typed(":q");
            w.key(Key::Enter, Modifiers::NONE);
        }),
        (":close", &|w| {
            w.typed(":close");
            w.key(Key::Enter, Modifiers::NONE);
        }),
        ("Ctrl-w c", &|w| {
            w.key(Key::W, Modifiers::CTRL);
            w.typed("c");
        }),
    ];
    for (name, close) in ways {
        w.act(Act::Do(Do::SplitRight));
        w.until("there are two", |w| w.splits.placed.len() == 2);
        w.settle();
        close(&mut w);
        w.settle();
        // (Unsaved as it is, and nothing is asked.)
        assert_eq!((w.placed().len(), w.names(), w.text(0).as_str(), w.w().questions.len()), (1, vec!["a.txt".into()], "ne", 0), "{name}");
        assert!(w.w().tabs[0].modified, "{name}");
    }
    // The mouse doesn't close the split whose tab is selected.
    w.act(Act::Do(Do::SplitRight));
    w.until("there are two", |w| w.splits.placed.len() == 2);
    middle(&mut w, true);
    w.settle();
    assert_eq!(w.placed().len(), 2);
}

#[test]
fn the_mouse_puts_the_cursor_and_selects() {
    let home = Home::new(&[("work/a.txt", "one two three\nfour five\n")]);
    let mut w = home.open(&["a.txt"]);
    let at = |w: &Win| w.w().active().unwrap().cursors[0];
    let place = w.cell(0, 1, 5);
    w.click(place);
    w.settle();
    assert_eq!(at(&w).pos, ed_proto::Pos::new(1, 5));
    // From the first line's second word into the next line.
    let (from, to) = (w.cell(0, 0, 4), w.cell(0, 1, 3));
    w.drag(from, to);
    w.settle();
    assert_eq!((w.w().mode(), at(&w).pos, at(&w).selection.unwrap().anchor), (Mode::Visual, ed_proto::Pos::new(1, 3), ed_proto::Pos::new(0, 4)));
    // Twice: a word.
    w.key(Key::Escape, Modifiers::NONE);
    let place = w.cell(0, 0, 5);
    std::thread::sleep(std::time::Duration::from_millis(450));
    w.click(place);
    w.click(place);
    w.settle();
    assert_eq!((at(&w).selection.unwrap().anchor.byte, at(&w).pos.byte), (4, 6));
}

#[test]
fn the_wheel_and_the_bar_scroll() {
    let text: String = (1..=300).map(|n| format!("line {n}\n")).collect();
    let home = Home::new(&[("work/a.txt", &text)]);
    let mut w = home.open(&["a.txt"]);
    let at = w.placed()[0].text.center();
    w.to(at);
    w.event(Ev::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, -2.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE });
    w.until("the text glides", |w| w.scroll_clock.is_some());
    w.until("six lines", |w| w.active().unwrap().top_line == 6);
    w.until("it is there", |w| w.scroll_clock.is_none());
    assert!(w.text(0).starts_with("line 7\n"), "{}", w.text(0));
    // A click on the bar's track, at its end.
    let end = w.placed()[0].text.right_bottom() - Vec2::new(5.0, 2.0);
    w.click(end);
    w.until("the last line", |w| w.active().unwrap().lines.last().unwrap().number == 299);
}

/// While the wheel turns, frames have rows that aren't on the grid any more.
#[test]
fn the_wheel_leaves_no_holes_and_never_two_lines_of_the_cursor() {
    let text: String = (1..=2000).map(|n| format!("line {n}\n")).collect();
    let home = Home::new(&[("work/a.txt", &text)]);
    let mut w = home.open(&["a.txt"]);
    // (Another split stands still meanwhile.)
    w.command("vs");
    w.typed(":set cursorline scrolloff=3");
    w.key(Key::Enter, Modifiers::NONE);
    w.typed("1000Gzt");
    w.until("the line shows", |w| w.active().unwrap().top_line > 900 && w.scroll_clock.is_none());
    let area = w.placed()[0].text;
    let height = w.w().renderer.metrics().height;
    let (behind, current) = (rgb(w.w().theme.cursor_line()), rgb(w.w().theme.ui("line_number.current").fg.unwrap()));
    w.to(area.center());
    for (notches, wait) in [(-0.3, 25), (0.3, 25), (-1.0, 8), (1.0, 8)] {
        let (mut rows, mut without) = (0, 0);
        for _ in 0..40 {
            w.event(Ev::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, notches), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE });
            let top = w.w().active().unwrap().top_line;
            w.h.step();
            std::thread::sleep(std::time::Duration::from_millis(wait));
            rows = rows.max(w.w().active().unwrap().top_line.abs_diff(top));
            let (mut lines, mut numbers, mut backgrounds) = (Vec::new(), Vec::new(), Vec::new());
            for shape in w.h.output().shapes.iter() {
                match &shape.shape {
                    egui::Shape::Text(t) if area.contains(t.pos + Vec2::new(1.0, 0.0)) || t.pos.y < area.min.y && t.pos.y > area.min.y - height => {
                        if t.galley.text().trim_start().starts_with("line") {
                            lines.push(t.pos.y);
                        } else if t.galley.job.sections.iter().any(|s| s.format.color == current) {
                            numbers.push(t.galley.text().to_owned());
                        }
                    }
                    egui::Shape::Rect(r) if r.fill == behind && r.rect.intersects(area) => backgrounds.push(r.rect.min.y),
                    _ => {}
                }
            }
            backgrounds.dedup();
            without += usize::from(numbers.is_empty() && backgrounds.is_empty());
            assert!(numbers.len() <= 1 && backgrounds.len() <= 1, "numbers {numbers:?}, lines at {backgrounds:?}");
            lines.sort_by(f32::total_cmp);
            assert!(lines[0] < area.min.y + height && *lines.last().unwrap() > area.max.y - 2.0 * height, "{} to {} of {area}", lines[0], lines.last().unwrap());
            assert!(lines.windows(2).all(|l| l[1] - l[0] < 1.5 * height), "{lines:?}");
        }
        // The cursor can't be followed while it is fast.
        if wait == 8 {
            assert!(rows > 1 && without > 20, "{rows} {without}");
        }
        w.until("it stands still, and the cursor is there", |w| w.scroll_clock.is_none() && !w.shown.values().any(|s| s.lit.fast));
    }
}

#[test]
fn folding_with_the_mouse() {
    let code = "// What it does,\n// and why.\nfn main() {\n    if a {\n        b();\n    } else {\n        c();\n    }\n}\n\nstruct A {\n    b: u32,\n}\n";
    let home = Home::new(&[("work/a.rs", code)]);
    let mut w = home.open(&["a.rs"]);
    let view = w.placed()[0].view;
    w.until("the folds are known", |w| w.active().unwrap().lines[0].fold.is_some());
    let arrow = |w: &Win, row: usize| {
        w.cell(0, row, 0) - Vec2::new(2.0 * w.w().renderer.metrics().width, 0.0)
    };
    let arrows = |w: &Win| w.w().editor.grid_text(grid_of(view)).iter().filter(|r| ui::renderer::CHEVRONS.iter().any(|c| r.contains(c))).count();
    assert_eq!(arrows(&w), 0);
    let place = arrow(&w, 0);
    w.to(place);
    w.settle();
    assert_eq!(arrows(&w), 5);
    w.click(place);
    w.until("the comment is folded", |w| w.active().unwrap().lines[1].number == 2);
    let place = arrow(&w, 2);
    w.click(place);
    w.until("the `if` is folded", |w| w.active().unwrap().lines[3].number == 5);
    w.settle();
    assert_eq!(w.text(0).lines().take(4).collect::<Vec<_>>(), ["// What it does,  ⋯", "fn main() {", "    if a {  ⋯", "    } else {"]);
    w.h.snapshot("folds");
    // A click on the dots opens it, and one elsewhere in that line puts the cursor there.
    let place = w.cell(0, 0, 17);
    w.click(place);
    w.until("the comment is open", |w| w.active().unwrap().lines[1].number == 1);
    let place = w.cell(0, 4, 4);
    w.click(place);
    w.settle();
    assert_eq!(w.w().active().unwrap().cursors[0].pos, ed_proto::Pos::new(5, 4));
    w.act(Act::Do(Do::FoldAll));
    assert_eq!(w.text(0), "// What it does,  ⋯\nfn main() {  ⋯  }\n\nstruct A {  ⋯  }");
    let place = w.cell(0, 3, 0);
    w.to(place);
    w.settle();
    assert_eq!(arrows(&w), 3);
    w.act(Act::Do(Do::UnfoldAll));
    assert_eq!((w.text(0).lines().count(), arrows(&w)), (13, 0));
    w.key(Key::OpenBracket, Modifiers { alt: true, mac_cmd: true, command: true, ..Modifiers::NONE });
    w.settle();
    assert_eq!(w.text(0).lines().nth(2), Some("fn main() {  ⋯  }"));
}

#[test]
fn what_can_be_typed_next() {
    let home = Home::new(&[("work/a.rs", "fn main() {\n    let old = older();\n}\n"), ("work/b.rs", "\n")]);
    let mut w = home.open(&["a.rs", "b.rs"]);
    w.typed(":bp");
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    w.typed(" ");
    w.until("the panel is there", |w| w.next_keys.is_some());
    servers::quiet(&mut w);
    w.h.snapshot("next_keys");
    w.typed("s");
    w.until("the next keys are there", |w| w.next_keys.as_ref().is_some_and(|n| n.typed == "<Space>s"));
    w.settle();
    // A click on a key types it.
    let i = w.w().next_keys.as_ref().unwrap().keys.iter().position(|k| k.key == "k").unwrap();
    let place = w.h.ctx.read_response(egui::Id::unique(("eshvi-next-key", i))).unwrap().rect.center();
    w.click(place);
    w.until("the list is open", |w| w.picker.is_open() && w.next_keys.is_none());
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    // Esc ends it.
    w.typed("g");
    w.until("the panel is there", |w| w.next_keys.is_some());
    w.settle();
    w.h.snapshot("next_keys_g");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is gone", |w| w.next_keys.is_none());
    // The button in the status bar, and the shortcut.
    let button = w.h.ctx.read_response(egui::Id::unique("eshvi-next-keys-button")).unwrap().rect.center();
    w.click(button);
    w.until("it starts from the start", |w| w.next_keys.as_ref().is_some_and(|n| n.typed.is_empty()));
    w.to(Pos2::new(300.0, 300.0));
    w.settle();
    w.h.snapshot("next_keys_first");
    w.cmd(Key::K, Modifiers::SHIFT);
    w.until("it is gone", |w| w.next_keys.is_none());
}

#[test]
fn a_jump_by_letters() {
    let home = Home::new(&[("work/a.rs", "fn main() {\n    let old = older();\n    if old > 1 {\n        println!(\"{old}\");\n    }\n}\n")]);
    let mut w = home.open(&["a.rs"]);
    w.typed("sol");
    w.until("there are letters", |w| w.active().unwrap().jump.as_ref().is_some_and(|j| j.len() == 4));
    servers::quiet(&mut w);
    w.h.snapshot("jump");
    let (at, letter) = w.w().active().unwrap().jump.as_ref().unwrap()[2];
    w.typed(&letter.to_string());
    w.until("it is there", |w| w.active().unwrap().jump.is_none());
    assert_eq!(w.w().active().unwrap().cursors[0].pos, ed_proto::Pos::new(at.line, at.byte - 2));
    // Brackets close by themselves.
    w.typed("if(");
    w.settle();
    assert_eq!(w.text(0).lines().nth(2), Some("    if f()old > 1 {"));
}

#[test]
fn several_cursors() {
    let home = Home::new(&[("work/a.rs", "let old = 1;\nlet b = old + old;\nprintln!(\"{old}\");\n\nfn older() {}\n")]);
    let mut w = home.open(&["a.rs"]);
    let option = Modifiers { alt: true, mac_cmd: true, command: true, ..Modifiers::NONE };
    let count = |w: &Win| w.w().active().unwrap().cursors.len();
    w.typed("w");
    w.cmd(Key::D, Modifiers::NONE);
    w.cmd(Key::D, Modifiers::NONE);
    w.key(Key::N, Modifiers::CTRL);
    w.until("two more are added", |w| w.active().unwrap().cursors.len() == 3);
    w.cmd(Key::D, Modifiers::NONE);
    w.until("all are", |w| w.active().unwrap().cursors.len() == 4);
    w.settle();
    let selected = |w: &Win| w.w().active().unwrap().lines.iter().flat_map(|l| &l.spans).filter(|s| &*s.name == ed_proto::SELECTION).count();
    assert_eq!(selected(&w), 4);
    w.typed("cnew");
    w.settle();
    assert_eq!(w.text(0), "let new = 1;\nlet b = new + new;\nprintln!(\"{new}\");\n\nfn older() {}");
    w.w().shown.values().for_each(|s| assert_eq!(s.shown.others.len(), 3));
    servers::quiet(&mut w);
    w.h.snapshot("several_cursors");
    w.key(Key::Escape, Modifiers::NONE);
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    assert_eq!(count(&w), 1);
    // In the next lines, and where it is clicked with ⌥.
    w.typed("gg0");
    w.key(Key::ArrowDown, option);
    w.settle();
    assert_eq!(count(&w), 2);
    let place = w.cell(0, 4, 3);
    w.to(place);
    w.event(Ev::ModifiersChanged(Modifiers::ALT));
    w.click(place);
    w.event(Ev::ModifiersChanged(Modifiers::NONE));
    w.typed("x");
    w.settle();
    assert_eq!((count(&w), w.text(0)), (3, "et new = 1;\net b = new + new;\nprintln!(\"{new}\");\n\nfn lder() {}".to_owned()));
}

#[test]
fn the_block_that_the_mouse_or_the_cursor_is_in_has_an_edge() {
    let home = Home::new(&[("work/a.rs", "fn one() {\n    if a {\n        b();\n\n        c();\n    }\n    d();\n}\n\nfn two() {\n    e();\n}\n"), ("work/b.rs", "fn b() {\n    x();\n}\n")]);
    let mut w = home.open(&["b.rs", "a.rs"]);
    let view = w.placed()[0].view;
    w.until("the folds are known", |w| w.active().unwrap().scopes.len() == 3);
    w.settle();
    // The rows with a line, and the column of the text that it is at.
    let edges = |w: &Win| {
        let gutter = w.w().shown[&view].shown.gutter;
        let rows = w.w().editor.grid_text(grid_of(view));
        let at = |(row, text): (usize, String)| text.chars().enumerate().filter(|(_, c)| ui::renderer::GUIDE.contains(*c)).map(|(col, _)| (row, col - gutter)).collect::<Vec<_>>();
        rows.into_iter().enumerate().flat_map(at).collect::<Vec<_>>()
    };
    let (one, inner, two) = ((1..7).map(|r| (r, 0)).collect::<Vec<_>>(), [(2, 4), (3, 4), (4, 4)], [(10, 0)]);
    // The cursor is on the first line of a function, then in the `if`, and on no block's line.
    assert_eq!(edges(&w), one);
    w.typed("jj");
    w.settle();
    assert_eq!(edges(&w), inner);
    // The mouse is in the other function, until something is typed.
    let place = w.cell(0, 10, 6);
    w.to(place);
    w.settle();
    assert_eq!(edges(&w), [&inner[..], &two[..]].concat());
    w.h.snapshot("scopes");
    w.typed("j");
    w.settle();
    assert_eq!(edges(&w), inner);
    let place = w.cell(0, 8, 0);
    w.to(place);
    w.typed("5j");
    w.settle();
    assert_eq!(edges(&w), []);
    // On the line numbers too.
    let place = w.cell(0, 6, 0) - Vec2::new(3.0 * w.w().renderer.metrics().width, 0.0);
    w.to(place);
    w.settle();
    assert_eq!(edges(&w), one);
    // A split without the keyboard has none for its cursor.
    w.typed("gg");
    w.act(Act::Do(Do::SplitRight));
    w.settle();
    assert_eq!(edges(&w), []);
}

#[test]
fn a_window_whose_engine_is_gone_says_so_and_closes() {
    let home = Home::new(&[("work/a.txt", "one\n")]);
    let mut w = home.open(&["a.txt"]);
    // (An error where the engine can't go on.)
    let start = ed_engine::Start {
        folder: home.0.join("work"),
        recovery: home.0.join("recovery"),
        files: home.0.join("files.json"),
        logs: home.0.join("logs"),
        shipped: &[],
        plugins: home.0.join("plugins"),
        macros: home.0.join("macros"),
        snippets: home.0.join("snippets"),
        clipboard: Box::new(Private::default()),
        layout: Box::new(ed_engine::Cells),
        languages: w.w().languages.clone(),
        wake: Box::new(|| panic!("the test wants it")),
    };
    w.h.state_mut().as_mut().unwrap().engine = Engine::start(start);
    let said = |w: &Window| w.editor.messages.iter().filter(|m| m.text().contains("this window can't edit any more")).count();
    w.until("it says so", |w| said(w) > 0);
    w.typed("x");
    w.settle();
    assert_eq!((said(w.w()), w.w().leaving), (1, false));
    w.act(Act::Quit);
    w.until("it closes", |w| w.leaving);
}

#[test]
fn closing_asks_about_what_is_not_saved() {
    let home = Home::new(&[("work/a.txt", "one\n"), ("work/b.txt", "two\n")]);
    let mut w = home.open(&["a.txt", "b.txt"]);
    w.typed("x");
    w.act(Act::Do(Do::New));
    w.typed("inew");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("both have changes", |w| w.tabs.iter().filter(|t| t.modified).count() == 2);
    w.act(Act::Quit);
    assert_eq!(w.w().questions.len(), 1);
    // The keys are the question's.
    w.typed("dd");
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    assert!(w.w().questions.is_empty() && !w.w().leaving);
    assert_eq!(w.text(0), "new");
    // Save: the one without a name asks for one, then all is closed.
    w.act(Act::Quit);
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    // (Not after all.)
    w.chosen(Purpose::SaveAs, None);
    assert!(!w.w().leaving && w.w().saving.is_none());
    w.act(Act::Quit);
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    w.chosen(Purpose::SaveAs, Some(home.0.join("work/c.txt")));
    w.until("the window closes", |w| w.leaving);
    assert_eq!((home.read("work/b.txt").as_str(), home.read("work/c.txt").trim_end()), ("wo\n", "new"));
    assert_eq!(std::fs::read_dir(home.0.join(".local/state/eshvi/recovery")).map_or(0, |d| d.count()), 0);
}

#[test]
fn unsaved_text_comes_back_after_a_crash() {
    let home = Home::new(&[("work/a.txt", "one\n")]);
    let mut w = home.open(&["a.txt"]);
    w.typed("cwunsaved");
    w.until("it is changed", |w| w.tabs[0].modified);
    // (The engine is dropped without `Quit`, as when the window is gone.)
    drop(w);
    assert_eq!(home.read("work/a.txt"), "one\n");
    let mut w = home.open(&["a.txt"]);
    w.until("it is asked", |w| !w.questions.is_empty());
    assert_eq!(w.text(0), "one");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is back", |w| w.tabs[0].modified);
    assert_eq!(w.text(0), "unsaved");
}

#[test]
fn a_file_without_a_name_asks_for_one() {
    let home = Home::new(&[]);
    let mut w = home.open(&[]);
    w.typed("ihello");
    w.cmd(Key::S, Modifiers::NONE);
    w.settle();
    w.chosen(Purpose::SaveAs, Some(home.0.join("work/new.txt")));
    w.until("it has its name", |w| w.tabs[0].path.is_some() && !w.tabs[0].modified);
    assert_eq!(home.read("work/new.txt").trim_end(), "hello");
}

#[test]
fn the_picker_opens_files() {
    let home = Home::new(&[("work/src/main.rs", "fn main() {}\n"), ("work/src/other.rs", ""), ("work/a.txt", "a\n"), ("work/b.txt", "b\n")]);
    let mut w = home.open(&["a.txt", "b.txt"]);
    w.cmd(Key::P, Modifiers::NONE);
    let selected = |w: &Window, name: &str| w.picker.state().row.is_some_and(|r| r.text.ends_with(name));
    w.until("there are files", |w| w.picker.state().row.is_some());
    w.typed("main");
    w.until("it is found", |w| selected(w, "main.rs"));
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is open", |w| w.tabs.len() == 3);
    assert_eq!((w.text(0).as_str(), w.w().picker.is_open()), ("fn main() {}", false));
    // One that is open already.
    w.typed(":PickFiles");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the picker is open", |w| w.picker.is_open());
    w.settle();
    w.typed("a.txt");
    w.until("it is found", |w| selected(w, "a.txt"));
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    assert_eq!((w.text(0).as_str(), w.w().tabs.len()), ("a", 3));
}

#[test]
fn searching_in_files() {
    let home = Home::new(&[("work/a.txt", "one needle\ntwo\n"), ("work/b.txt", "x\nneedles\n"), ("work/c.txt", "Needle.\n")]);
    let mut w = home.open(&["b.txt", "a.txt"]);
    let at = |w: &Window| w.picker.state().row.map(|r| (r.text, r.lnum.unwrap_or(0)));
    let is = |w: &Window, file: &str, line: usize| at(w).is_some_and(|(f, l)| f == file && l == line);
    // From the menu, for a pattern.
    w.cmd(Key::F, CMD_SHIFT);
    w.until("the picker is open", |w| w.picker.is_open());
    w.typed("needle\\W");
    w.until("it is found", |w| is(w, "c.txt", 1));
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    // For the word under the cursor, and for what is selected.
    w.typed(":e a.txt");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it shows", |w| w.active_tab().and_then(|t| t.path.as_deref()).is_some_and(|p| p.ends_with("a.txt")));
    w.typed("ggw sw");
    w.until("the word is found", |w| is(w, "a.txt", 1));
    assert_eq!(w.w().picker.state().query, "needle");
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    w.typed("vl");
    w.cmd(Key::F, CMD_SHIFT);
    w.until("the text is found", |w| is(w, "a.txt", 1));
    assert_eq!((w.w().picker.state().query.as_str(), w.w().mode()), ("ne", Mode::Normal));
    w.key(Key::Escape, Modifiers::NONE);
    w.settle();
    // In the open files only.
    w.typed(" sB");
    w.until("the picker is open", |w| w.picker.is_open());
    w.typed("needles|Needle\\.");
    w.until("it is found", |w| is(w, "b.txt", 2));
    w.key(Key::Enter, Modifiers::NONE);
    w.until("its file shows", |w| w.active_tab().and_then(|t| t.path.as_deref()).is_some_and(|p| p.ends_with("b.txt")));
    w.settle();
    assert_eq!((w.w().tabs.len(), w.w().active().expect("a split").cursors[0].pos), (2, ed_proto::Pos::new(1, 0)));
}

#[test]
fn keys_go_to_the_explorer_while_it_has_the_keyboard() {
    let home = Home::new(&[("work/a.txt", "one\n"), ("work/b.txt", "two\n")]);
    let mut w = home.open(&["a.txt"]);
    w.cmd(Key::E, CMD_SHIFT);
    assert!(w.w().explorer.focused);
    w.key(Key::ArrowDown, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the next file is open", |w| w.tabs.len() == 2);
    w.settle();
    assert_eq!((w.text(0).as_str(), w.w().explorer.focused), ("two", false));
    w.cmd(Key::B, Modifiers::NONE);
    assert!(!w.w().explorer.visible);
}

#[test]
fn settings_are_followed_when_they_are_saved() {
    let home = Home::new(&[("work/a.txt", "one\n"), (".config/eshvi/init.lua", "treesitter.auto_install = false\nkeymap('n', 'Q', ':sp')\n")]);
    let mut w = home.open(&["a.txt"]);
    w.typed("Q");
    w.until("the key does what init.lua says", |w| w.splits.placed.len() == 2);
    w.act(Act::Settings);
    w.until("the settings are open", |w| w.tabs.iter().any(|t| t.path.as_ref().is_some_and(|p| p.ends_with("config.toml"))));
    w.settle();
    let night = w.w().theme.background;
    w.typed("ggOtheme = \"day\"");
    w.key(Key::Escape, Modifiers::NONE);
    w.typed(":w");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the theme is another", |w| w.theme.background != night);
    // A mistake is said, and nothing changes.
    let day = w.w().theme.background;
    w.typed("ggI= ");
    w.key(Key::Escape, Modifiers::NONE);
    w.act(Act::Save);
    assert!(w.message().starts_with("config.toml:1: ") && w.w().theme.background == day, "{}", w.message());
    // One that isn't known, or isn't right, is the only one that doesn't count.
    w.typed("ggdGitheme = \"night\"\nfonts = 1\n[editor]\nwrap = 1\nnumber = false\n[keys.normal]\nQ = \":vs\"");
    w.key(Key::Escape, Modifiers::NONE);
    w.act(Act::Save);
    let said = |w: &Window, text: &str| w.editor.messages.iter().any(|m| m.text() == text);
    w.until("the others count", |w| w.theme.background == night && !w.active().unwrap().number);
    assert!(said(w.w(), "config.toml:2: fonts: there is no such setting") && said(w.w(), "config.toml:4: editor.wrap: it is true or false"));
    // And init.lua, which comes after it.
    w.typed(":e ~/x");
    w.key(Key::Escape, Modifiers::NONE);
    home.write(".config/eshvi/init.lua", "treesitter.auto_install = false\nconfig.theme = 'day' nonsense()");
    w.reload();
    w.until("it is wrong", |w| w.editor.messages.iter().any(|m| m.text().starts_with("init.lua:2:")));
    assert!(w.w().theme.background == day, "what came before the mistake counts");
}

/// What was set in the meantime stays, unless the files say something else about that.
#[test]
fn only_what_is_different_in_the_settings_is_taken_over() {
    let home = Home::new(&[("work/a.rs", "fn a() {}\n"), (".config/eshvi/config.toml", "[languages.rust]\nindent = 2\n"), (".config/eshvi/init.lua", "treesitter.auto_install = false\nset.tabstop = 4\nset.shiftwidth = 4")]);
    let mut w = home.open(&["a.rs"]);
    let look = |w: &Win| w.w().active().map(|v| (v.wrap, v.relative_number, v.number, v.tab)).unwrap();
    w.command("set nowrap relativenumber");
    assert_eq!(look(&w), (false, true, true, 2));
    home.write(".config/eshvi/config.toml", "[languages.rust]\nindent = 2\n[keys.normal]\nQ = \":vs\"");
    w.reload();
    w.typed("Q");
    w.until("the key is known", |w| w.splits.placed.len() == 2);
    assert_eq!(look(&w), (false, true, true, 2));
    home.write(".config/eshvi/config.toml", "[languages.rust]\nindent = 2\n[editor]\nautopairs = false");
    w.reload();
    w.settle();
    assert_eq!(look(&w), (false, true, true, 2));
    // All of it, when that is asked for. (The language's indent is still its own.)
    w.command("ConfigReload");
    assert_eq!(look(&w), (true, false, true, 2));
}

#[test]
fn a_chosen_theme_stays() {
    // While there is a mistake in the file, too.
    let home = Home::new(&[("work/a.txt", "one\n"), (".config/eshvi/config.toml", "theme = \"night\"\nfont = = 1\n")]);
    let mut w = home.open(&["a.txt"]);
    let choose = |w: &mut Win| {
        w.h.state_mut().as_mut().unwrap().choose_theme("day");
        let day = w.w().theme.background;
        w.reload();
        assert_eq!((w.w().theme.background, w.w().config.theme.as_str()), (day, "day"));
    };
    choose(&mut w);
    assert!(home.read(".config/eshvi/config.toml").starts_with("theme = \"day\""));
    // Where init.lua has another it is said that this one is for now.
    let home = Home::new(&[("work/a.txt", "one\n"), (".config/eshvi/init.lua", "treesitter.auto_install = false\nconfig.theme = 'night'")]);
    let mut w = home.open(&["a.txt"]);
    choose(&mut w);
    assert!(w.message().starts_with("init.lua sets the theme night"), "{}", w.message());
}

#[test]
fn plugins_are_read_again_also_with_a_mistake_in_the_settings() {
    let home = Home::new(&[("work/a.txt", "one\n"), (".config/eshvi/plugins/mine.lua", "command('Mine', function(ed) ed.message('old') end)")]);
    let mut w = home.open(&["a.txt"]);
    home.write(".config/eshvi/plugins/mine.lua", "command('Mine', function(ed) ed.message('new') end)");
    home.write(".config/eshvi/config.toml", "font = = 1");
    w.command("ConfigReload");
    let said: Vec<String> = w.w().editor.messages.iter().map(|m| m.text()).collect();
    assert!(said.len() == 2 && said[0].starts_with("config.toml:1: ") && said[1] == "The plugins were read again. The settings are as before, until config.toml is right", "{said:?}");
    w.command("Mine");
    assert_eq!(w.message(), "new");
}

/// A folder with a grammar: the published one for JSON.
fn grammar() -> PathBuf {
    let host = env!("CARGO_MANIFEST_DIR");
    let run = |program: &str, args: &[&str]| String::from_utf8(std::process::Command::new(program).args(args).current_dir(host).output().unwrap().stdout).unwrap();
    // (For this platform alone: the other platforms' packages would all be downloaded.)
    let rustc = run("rustc", &["-vV"]);
    let host = rustc.lines().find_map(|l| l.strip_prefix("host: ")).unwrap();
    let meta: serde_json::Value = serde_json::from_str(&run(env!("CARGO"), &["metadata", "--format-version", "1", "--filter-platform", host])).unwrap();
    let package = meta["packages"].as_array().unwrap().iter().find(|p| p["name"] == "tree-sitter-json").unwrap();
    Path::new(package["manifest_path"].as_str().unwrap()).parent().unwrap().to_owned()
}

#[test]
fn a_language_that_only_init_lua_knows_is_colored() {
    let init = |more: &str| format!("language.add('mylang', {{ extensions = {{ 'ml1' }}, comment = '#', indent = 2, grammar = {{ path = '{}' }}{more} }})\n", grammar().display());
    let home = Home::new(&[("work/a.ml1", "{ \"a\": 1 }\n"), (".config/eshvi/init.lua", &init(""))]);
    let mut w = home.open(&["a.ml1"]);
    let called = |w: &Window, text: &str, name: &str| {
        let line = &w.active().unwrap().lines[0];
        line.spans.iter().any(|s| &line.text[s.start as usize..s.end as usize] == text && &*s.name == name)
    };
    w.until("it is compiled and colored", |w| called(w, "1", "number"));
    assert_eq!((w.w().active_tab().unwrap().language.as_deref(), w.w().active().unwrap().tab), (Some("mylang"), 2));
    assert!(w.message().contains("mylang is ready"), "{}", w.message());
    // As it is typed.
    w.typed("f1a23");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("what is typed is colored too", |w| called(w, "123", "number"));
    // Queries of one's own are used as soon as they are saved.
    home.write(".config/eshvi/languages/mylang/highlights.scm", "(number) @constant.mine");
    w.h.state_mut().as_mut().unwrap().setup.queries_changed("mylang");
    w.until("the numbers have another name", |w| called(w, "123", "constant.mine"));
    // And without it in init.lua the file is plain.
    home.write(".config/eshvi/init.lua", "");
    w.reload();
    w.until("it is plain", |w| w.active().unwrap().lines[0].spans.is_empty());
}

#[test]
fn a_key_closes_a_list_and_typing_in_a_name_field_is_not_the_texts() {
    let home = Home::new(&[("work/a.txt", "one\n")]);
    let mut w = home.open(&["a.txt"]);
    // (No command of the engine lists anything yet.)
    w.h.state_mut().as_mut().unwrap().editor.push_message("list_cmd", "one\ntwo");
    w.settle();
    // ⌘C copies it and leaves it there.
    w.h.input_mut().events.push(Ev::Copy);
    w.settle();
    assert!(MessageView::dialog_open(&w.w().editor));
    w.typed("l");
    w.settle();
    assert!(!MessageView::dialog_open(&w.w().editor));
    w.typed(":nosuch");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the error shows", |w| w.editor.messages.iter().any(|m| m.is_error()));
}

#[test]
fn pictures() {
    let rust = "//! A file to look at.\n\nuse std::path::Path;\n\n/// Adds up what is in `items`, and says so when there is nothing to add up, which makes this a long line.\npub fn sum(items: &[u32]) -> u32 {\n\titems.iter().sum()\n}\n\nfn main() {\n    let items = [1, 2, 3];\n    println!(\"{}\", sum(&items));\n}\n";
    let home = Home::new(&[("work/src/main.rs", rust), ("work/src/lib.rs", "pub mod a;\npub mod b;\n"), ("work/README.md", "# Eshvi\n\nSome text.\n"), ("work/Cargo.toml", "[package]\nname = \"work\"\n")]);
    let mut w = home.open(&["src/main.rs", "README.md"]);
    let quiet = |w: &mut Win| {
        // (The bars are gone.)
        let window = w.h.state_mut().as_mut().unwrap();
        window.scrollbars.mode = ui::scrollbar::Mode::Never;
        w.h.input_mut().events.push(Ev::PointerGone);
        w.settle();
        std::thread::sleep(std::time::Duration::from_millis(200));
        w.settle();
    };
    w.act(Act::Do(Do::SplitRight));
    w.typed(":e src/main.rs");
    w.key(Key::Enter, Modifiers::NONE);
    w.settle();
    w.typed("Gkkkwvjj");
    w.until("the colors are there", |w| w.active().unwrap().lines.iter().all(|l| l.text.is_empty() || !l.spans.is_empty()));
    quiet(&mut w);
    w.h.snapshot("two_splits");
    // The bar and the cursor's line go up to the line between the splits, and to the window's edge.
    w.key(Key::Escape, Modifiers::NONE);
    w.typed(":set cursorline");
    w.key(Key::Enter, Modifiers::NONE);
    w.h.state_mut().as_mut().unwrap().config.editor.split_bar = true;
    quiet(&mut w);
    w.h.snapshot("split_bar_right");
    w.key(Key::W, Modifiers::CTRL);
    w.typed("h:set cursorline");
    w.key(Key::Enter, Modifiers::NONE);
    quiet(&mut w);
    w.h.snapshot("split_bar_left");
    w.key(Key::W, Modifiers::CTRL);
    w.typed("l");
    w.settle();
    w.typed(":set nocursorline");
    w.key(Key::Enter, Modifiers::NONE);
    w.h.state_mut().as_mut().unwrap().config.editor.split_bar = false;
    w.key(Key::Escape, Modifiers::NONE);
    w.typed("/items");
    w.settle();
    quiet(&mut w);
    w.h.snapshot("searching");
    w.key(Key::Escape, Modifiers::NONE);
    w.typed("x");
    w.act(Act::Close);
    w.act(Act::Close);
    w.act(Act::Quit);
    quiet(&mut w);
    w.h.snapshot("asking");
}
