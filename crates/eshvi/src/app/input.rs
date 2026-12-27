//! The keyboard: who gets the keys. And what the window hears of from outside: files that are
//! dropped on it, and whether it has the keyboard.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ed_proto::{Command, Side};
use egui::{Event, Key, Pos2};
use ui::explorer_view;
use ui::input::escape_text;
use ui::picker;

use super::Window;
use crate::menu;

/// Counts presses at one place: egui counts clicks, when the button goes up.
#[derive(Default)]
pub struct Clicks {
    last: Option<(Instant, Pos2, u8)>,
}

impl Clicks {
    /// The button went down at `pos`: for the first, second or third time.
    pub fn press(&mut self, now: Instant, pos: Pos2) -> u8 {
        let again = self.last.filter(|(at, place, _)| now.duration_since(*at) < Duration::from_millis(400) && place.distance(pos) < 5.0);
        let times = again.map_or(1, |(_, _, times)| times % 3 + 1);
        self.last = Some((now, pos, times));
        times
    }
}

impl Window {
    /// The keys are the text's (or the explorer's): egui must not move its focus with Tab and
    /// "click" what has it with Enter. Only text fields keep it.
    pub(super) fn keep_focus(&self, ctx: &egui::Context) {
        let keeps = |id| id == explorer_view::edit_field_id() || id == picker::field_id();
        ctx.memory_mut(|m| match m.focused() {
            Some(id) if !keeps(id) => m.surrender_focus(id),
            _ => {}
        });
    }

    /// A text field has the keyboard, or the explorer asks something.
    pub(super) fn field_has_keyboard(&self, ctx: &egui::Context) -> bool {
        self.picker.is_open() || self.explorer.wants_keyboard() || ctx.memory(|m| m.focused().is_some())
    }

    /// ⌘C is for the box with a list or a long message.
    pub(super) fn copies_message(&self, ctx: &egui::Context) -> bool {
        ui::messages::MessageView::dialog_open(&self.editor) && !self.field_has_keyboard(ctx)
    }

    pub(super) fn follow_focus(&mut self, ctx: &egui::Context) {
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        if focused && !self.focused {
            // (Others may have changed what is open here, while the user was there.)
            self.send(Command::CheckFiles);
            self.read_config(ctx);
        }
        self.focused = focused;
    }

    pub(super) fn take_keys(&mut self, ctx: &egui::Context) {
        if !self.questions.is_empty() || self.dialog.is_some() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let mut keys = String::new();
        let mut typed = false;
        self.keys.begin();
        for event in events {
            // (The box with a list takes it.)
            if ui::messages::is_copy(&event) && self.copies_message(ctx) {
                continue;
            }
            // What the menu bar would have taken, where there is one.
            if let Event::Key { key, pressed: true, modifiers, .. } = event {
                if let Some(act) = menu::of_key(key, modifiers).filter(|a| a.text_edit().is_none() || !self.field_has_keyboard(ctx)) {
                    self.send_keys(&mut keys);
                    self.act(ctx, act);
                    continue;
                }
            }
            if self.field_has_keyboard(ctx) {
                continue;
            }
            if self.explorer.focused {
                typed |= self.explorer_key(ctx, &event);
                continue;
            }
            match event {
                Event::Key { key: Key::Escape, pressed: true, .. } if self.drag.is_some() => self.end_drag(),
                Event::Key { key, physical_key, pressed: true, modifiers, .. } => {
                    if key == Key::Escape {
                        self.messages.dismiss_all(&mut self.editor);
                    }
                    let page = if key == Key::F { 1.0 } else { -1.0 };
                    if modifiers.ctrl && !modifiers.shift && matches!(key, Key::F | Key::B) && self.help.docs_scroll() {
                        self.help.view.scroll_doc(page);
                        continue;
                    }
                    if let Some(k) = self.keys.key(key, physical_key, modifiers) {
                        keys += &k;
                    }
                }
                Event::Text(text) => keys.extend(self.keys.text(&text)),
                Event::Ime(egui::ImeEvent::Commit(text)) => keys += &escape_text(&text),
                Event::Paste(text) => {
                    self.send_keys(&mut keys);
                    self.send(Command::Paste(text));
                }
                Event::Copy | Event::Cut => {
                    self.send_keys(&mut keys);
                    self.act(ctx, if event == Event::Copy { menu::Act::Copy } else { menu::Act::Cut });
                }
                _ => continue,
            }
            typed = true;
        }
        self.send_keys(&mut keys);
        if typed {
            self.pointing = false;
            // (Lists and the like stay until a key.)
            self.messages.on_input(&mut self.editor);
        }
    }

    /// What was typed so far goes before what comes next.
    fn send_keys(&self, keys: &mut String) {
        if !keys.is_empty() {
            self.send(Command::Keys(std::mem::take(keys)));
        }
    }

    /// A key while the explorer has the keyboard. Whether it was one.
    fn explorer_key(&mut self, ctx: &egui::Context, event: &Event) -> bool {
        match event {
            Event::Key { key, pressed: true, modifiers, .. } => {
                if *key == Key::Escape {
                    self.messages.dismiss_all(&mut self.editor);
                }
                if let Some(action) = self.explorer.key(*key, *modifiers) {
                    self.explorer_action(ctx, action);
                }
            }
            // As the Finder copies files.
            Event::Copy => {
                let paths = self.explorer.selection();
                if !paths.is_empty() {
                    ui::file_clipboard::set_files(&paths);
                }
            }
            _ => return false,
        }
        true
    }

    /// Files dragged onto the window: the explorer copies them into a folder, the text opens them.
    pub(super) fn follow_drops(&mut self, ctx: &egui::Context, os: Option<&eframe::Frame>) {
        let (over, dropped) = ctx.input(|i| (!i.raw.hovered_files.is_empty(), !i.raw.dropped_files.is_empty()));
        // (macOS tells nothing of the pointer meanwhile, so it is asked.)
        let pos = (over || dropped).then(|| os.map_or_else(|| ctx.pointer_hover_pos(), |os| ui::platform::drag_position(ctx, os))).flatten();
        self.explorer.drop_pos = pos;
        if over {
            // (Nothing else wakes the window while the pointer moves.)
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        let split = pos.and_then(|p| self.splits.at(p)).copied();
        if let Some(split) = split.filter(|_| over) {
            let accent = ui::style::Chrome::from_editor(&self.editor).accent;
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("eshvi-file-drop")));
            painter.rect_filled(split.all(), 0.0, accent.gamma_multiply(0.15));
        }
        // (In a test, or when the pointer isn't known, they open where the cursor is.)
        if !dropped || (split.is_none() && pos.is_some()) {
            return;
        }
        let paths: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_absolute()).collect());
        if let Some(split) = split {
            self.send(Command::FocusView(split.view));
        }
        for path in paths {
            if path.is_file() {
                self.send(Command::Open { path, at: None, beside: None });
            } else {
                self.editor.push_message("wmsg", "A folder opens with File › Open Folder…");
            }
        }
        self.explorer.focused = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Open a file beside the active split.
    pub(super) fn open_beside(&mut self, path: PathBuf, side: Side) {
        let beside = self.frame.as_ref().map(|f| (f.active, side));
        self.send(Command::Open { path, at: None, beside });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presses_at_one_place_are_counted() {
        let mut clicks = Clicks::default();
        let (t, at) = (Instant::now(), Pos2::new(10.0, 10.0));
        let after = |ms| t + Duration::from_millis(ms);
        assert_eq!([0, 100, 200, 300].map(|ms| clicks.press(after(ms), at)), [1, 2, 3, 1]);
        assert_eq!(clicks.press(after(400), Pos2::new(30.0, 10.0)), 1, "elsewhere");
        assert_eq!(clicks.press(after(900), Pos2::new(30.0, 10.0)), 1, "later");
    }
}
