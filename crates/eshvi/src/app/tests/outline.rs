//! The Outline below the explorer.

use ed_proto::Pos;

use super::servers::{drawn, home, quiet};
use super::*;

/// The middle of a text that is drawn, the lowest of those that say this.
fn place(w: &Win, text: &str) -> Pos2 {
    fn look(shape: &egui::Shape, text: &str, out: &mut Vec<Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => out.push(t.visual_bounding_rect().center()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| look(s, text, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    w.h.output().shapes.iter().for_each(|s| look(&s.shape, text, &mut out));
    out.into_iter().max_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or_else(|| panic!("{text} isn't there: {:?}", drawn(w)))
}

fn selected(w: &Window) -> Option<String> {
    Some(w.explorer.trees.get("outline")?.selected()?.rsplit('\x1f').next()?.to_owned())
}

fn cursor(w: &Window) -> Pos {
    w.active().unwrap().cursors[0].pos
}

#[test]
fn the_names_of_the_file_follow_the_cursor_and_are_gone_to() {
    let home = home("x\ndef one\na\nb\ndef two\nc\n");
    let mut w = home.open(&["a.fake"]);
    w.until("the last before the cursor, or none", |w| w.outline_lines() == [1, 4] && selected(w).is_none());
    w.typed("3G");
    w.until("the cursor's is selected", |w| selected(w).as_deref() == Some("one"));
    let two = place(&w, "two");
    w.click(two);
    w.until("it is gone to", |w| cursor(w) == Pos::new(4, 4) && w.focus == Focus::Editor);
    assert_eq!(selected(w.w()).as_deref(), Some("two"));
    // With the keyboard: there and back.
    w.typed(":Outline focus");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("it has the keyboard", |w| w.focus == Focus::Side && w.explorer.outline_has_keyboard());
    w.key(Key::ArrowUp, Modifiers::NONE);
    w.key(Key::Space, Modifiers::NONE);
    w.until("looked at", |w| cursor(w) == Pos::new(1, 4));
    assert!(w.w().focus == Focus::Side);
    w.key(Key::Escape, Modifiers::NONE);
    assert!(w.w().focus == Focus::Editor);
    // What is typed above moves them.
    w.typed("ggO");
    w.typed("new");
    w.key(Key::Escape, Modifiers::NONE);
    w.until("they moved", |w| w.outline_lines() == [2, 5]);
    // Another file has others, and one without a server says so.
    home.write("work/c.txt", "");
    w.typed(":e c.txt");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("no names", |w| w.outline_lines().is_empty() && w.names()[1] == "c.txt");
    assert!(drawn(&w).iter().any(|t| t.starts_with("There is no language server for")), "{:?}", drawn(&w));
    w.act(Act::Panel(Panel::Outline(Pane::Toggle)));
    assert!(!w.w().explorer.outline_open);
    w.act(Act::Panel(Panel::Outline(Pane::Toggle)));
    assert!(w.w().explorer.outline_open);
}

impl Window {
    pub(super) fn outline_lines(&self) -> Vec<u32> {
        self.outline.names.iter().filter_map(|n| n.list.as_ref().ok()).flat_map(|l| l.iter().map(|s| s.start.line)).collect()
    }

    fn names(&self) -> Vec<String> {
        self.tabs.iter().map(|t| t.path.as_deref().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned()).collect()
    }
}

#[test]
fn markdown_has_its_headings() {
    let home = Home::new(&[("work/a.md", "---\ntitle: x\n---\n# One\n\n```sh\n# no\n```\n\n## Two `b`\ntext\n\n### Three\n\n# Four\n"), ("work/b.txt", "")]);
    let mut w = home.open(&["a.md"]);
    w.until("they are there", |w| w.outline_lines() == [3, 9, 12, 14]);
    w.typed("11G");
    w.until("the cursor's is selected", |w| selected(w).as_deref() == Some("Two b"));
    w.until("the header has it", |w| w.active().unwrap().within == ["One", "Two b"]);
    quiet(&mut w);
    w.h.snapshot("outline");
    w.act(Act::Do(Do::Symbols));
    w.until("the list has them too", |w| w.picker.is_open());
}
