//! Markdown as a page.

use ed_proto::Pos;

use super::servers::{drawn, quiet};
use super::*;

const TEXT: &str = "# One\n\nSome *text* and [other](b.md), [gone](c.md).\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n## Two\n\nlast words\n";

fn home() -> Home {
    let long = format!("{TEXT}\n{}\n# End\n", "a paragraph\n\n".repeat(60));
    Home::new(&[("work/a.md", TEXT), ("work/b.md", "# Other\n"), ("work/long.md", &long), ("work/c.txt", "text\n")])
}

fn shows(w: &Win, text: &str) -> bool {
    drawn(w).iter().any(|t| t.contains(text))
}

fn pages(w: &Window) -> Vec<bool> {
    let views = w.frame.iter().flat_map(|f| &f.views);
    views.map(|v| w.pages.get(v.view).is_some()).collect()
}

fn line(w: &Window) -> u32 {
    w.active().unwrap().cursors[0].pos.line
}

/// Where a word is in what is drawn.
fn word(w: &Win, word: &str) -> Pos2 {
    fn look(shape: &egui::Shape, word: &str, out: &mut Option<Pos2>) {
        match shape {
            egui::Shape::Text(t) => {
                if let Some(at) = t.galley.text().find(word) {
                    let at = t.galley.text()[..at].chars().count() + 1;
                    let cursor = t.galley.pos_from_cursor(egui::text::CCursor::new(at));
                    *out = Some(t.pos + cursor.center().to_vec2());
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| look(s, word, out)),
            _ => {}
        }
    }
    let mut out = None;
    w.h.output().shapes.iter().for_each(|s| look(&s.shape, word, &mut out));
    out.unwrap_or_else(|| panic!("{word} isn't there: {:?}", drawn(w)))
}

#[test]
fn a_page_in_the_place_of_the_text_and_back() {
    let home = home();
    let mut w = home.open(&["a.md"]);
    w.cmd(Key::V, CMD_SHIFT);
    w.until("the page", |w| pages(w) == [true]);
    w.settle();
    assert!(drawn(&w).iter().any(|t| t == "other") && !shows(&w, "```"), "{:?}", drawn(&w));
    quiet(&mut w);
    w.h.snapshot("a_page");
    // Esc goes back; so does typing.
    w.key(Key::Escape, Modifiers::NONE);
    assert_eq!(pages(w.w()), [false]);
    w.typed(":Preview");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("again", |w| pages(w) == [true]);
    w.typed("Gi");
    w.until("the text", |w| pages(w) == [false] && w.mode() == Mode::Insert);
    // Another kind of file has none.
    w.act(Act::Panel(Panel::Preview { beside: false }));
    w.until("no longer typing", |w| pages(w) == [true] && w.mode() == Mode::Normal);
    w.typed(":e c.txt");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("no page", |w| pages(w) == [false]);
    w.act(Act::Panel(Panel::Preview { beside: false }));
    assert!(w.message().contains("Only Markdown"), "{}", w.message());
}

#[test]
fn a_page_beside_its_text_goes_along() {
    let home = home();
    let mut w = home.open(&["a.md"]);
    let alt = Modifiers { alt: true, ..CMD_SHIFT };
    w.cmd(Key::V, alt);
    w.until("the page beside", |w| pages(w) == [false, true] && w.frame.as_ref().is_some_and(|f| f.active == f.views[0].view));
    // What is typed is in it.
    w.typed("Onew words");
    // (The status bar keeps the room that "1:10" needs, once it was seen.)
    w.settle();
    w.key(Key::Escape, Modifiers::NONE);
    w.until("it is typed", |w| w.mode() == Mode::Normal && w.active().unwrap().lines[0].text.contains("new words"));
    let page = w.placed()[1].text;
    // (The text's rows are as wide as the split.)
    let in_page = |w: &Win, text: &str| drawn(w).iter().any(|t| t == text);
    let end = Instant::now() + std::time::Duration::from_secs(5);
    while !in_page(&w, "new words") || !in_page(&w, "other") {
        assert!(Instant::now() < end, "{:?}", drawn(&w));
        w.settle();
    }
    // A search is marked there too.
    w.typed("/text");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is found", |w| line(w) == 3);
    quiet(&mut w);
    w.h.snapshot("a_page_beside");
    // A click in it leaves the keyboard where it is; the wheel is its own.
    w.click(page.center());
    w.settle();
    assert_eq!((line(w.w()), w.w().frame.as_ref().unwrap().active), (3, w.placed()[0].view));
    // The same again closes it, and so does its button.
    w.cmd(Key::V, alt);
    w.until("closed", |w| pages(w) == [false]);
    w.act(Act::Panel(Panel::Preview { beside: true }));
    w.until("open", |w| pages(w) == [false, true]);
    w.click_button(false);
    w.until("closed again", |w| pages(w) == [false]);
}

#[test]
fn links_go_to_files_here() {
    let home = home();
    let mut w = home.open(&["a.md"]);
    w.act(Act::Panel(Panel::Preview { beside: false }));
    w.until("the page", |w| pages(w) == [true]);
    w.settle();
    let gone = word(&w, "gone");
    w.click(gone);
    w.settle();
    assert!(w.message().contains("File not found: c.md"), "{}", w.message());
    let other = word(&w, "other");
    w.click(other);
    w.until("the other's page", |w| w.active_tab().is_some_and(|t| t.path.as_ref().is_some_and(|p| p.ends_with("b.md"))) && pages(w) == [true]);
    w.settle();
    assert!(shows(&w, "Other"));
}

#[test]
fn a_long_page_scrolls_by_itself_and_with_the_cursor() {
    let home = home();
    let mut w = home.open(&["long.md"]);
    w.act(Act::Panel(Panel::Preview { beside: false }));
    w.until("it is there", |w| w.pages.shown.viewport(w.active().unwrap().view.0.into()).is_some_and(|(top, _, all)| top == 0 && all > 1000));
    let top = |w: &Window| w.pages.shown.viewport(w.active().unwrap().view.0.into()).unwrap().0;
    let middle = w.placed()[0].text.center();
    w.to(middle);
    w.event(Ev::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: Vec2::new(0.0, -300.0), modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel });
    w.until("scrolled", |w| top(w) > 200);
    assert_eq!(w.w().active().unwrap().cursors[0].pos, Pos::default());
    // (The engine's answer is there while the wheel still turns the page.)
    w.typed("G");
    std::thread::sleep(std::time::Duration::from_millis(100));
    w.until("at the end", |w| top(w) > 1000 && w.outline_lines().len() == 3);
    assert!(shows(&w, "End"));
}

#[test]
fn pages_come_back_with_the_folder() {
    let home = home();
    let folder = Opening { folder: Some(home.0.join("work")), ..Opening::default() };
    let mut w = home.start(folder.clone());
    w.typed(":e a.md");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it is open", |w| w.active_tab().is_some_and(|t| t.path.is_some()));
    w.act(Act::Panel(Panel::Preview { beside: true }));
    w.until("the page", |w| pages(w) == [false, true]);
    let ctx = w.h.ctx.clone();
    w.settle();
    w.h.state_mut().as_mut().unwrap().keep_session(&ctx, true);
    drop(w);
    let mut w = home.start(folder);
    w.until("as it was", |w| pages(w) == [false, true]);
}
