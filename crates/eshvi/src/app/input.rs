//! The keyboard: who gets the keys. And what the window hears of from outside: files that are
//! dropped on it, and whether it has the keyboard.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ed_proto::{Command, Do, Side};
use egui::{Event, Key, Modifiers, Pos2};
use ui::bottom_panel::View;
use ui::explorer_view;
use ui::focus::Focus;
use ui::input::escape_text;
use ui::side_bar::SideView;
use ui::{bottom_panel, picker, scm_view};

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

/// What egui says when this key is pressed.
fn as_events(key: &ed_proto::Key) -> Vec<Event> {
    use ed_proto::Key as Typed;
    let press = |key: Key, modifiers: Modifiers| [true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }).to_vec();
    let plain = |key| press(key, Modifiers::NONE);
    match key {
        Typed::Char(c) => {
            let named = if *c == ' ' { Some(Key::Space) } else { Key::from_name(&c.to_uppercase().to_string()) };
            let mut events = named.map_or_else(Vec::new, |k| press(k, if c.is_uppercase() { Modifiers::SHIFT } else { Modifiers::NONE }));
            events.insert(events.len().min(1), Event::Text(c.to_string()));
            events
        }
        Typed::Ctrl(c) => Key::from_name(&c.to_uppercase().to_string()).map_or_else(Vec::new, |k| press(k, Modifiers::CTRL)),
        Typed::Text(text) | Typed::Snippet(text) => vec![Event::Text(text.clone())],
        Typed::Esc => plain(Key::Escape),
        Typed::Enter => plain(Key::Enter),
        Typed::Tab => plain(Key::Tab),
        Typed::ShiftTab => press(Key::Tab, Modifiers::SHIFT),
        Typed::Backspace => plain(Key::Backspace),
        Typed::Delete => plain(Key::Delete),
        Typed::Left => plain(Key::ArrowLeft),
        Typed::Right => plain(Key::ArrowRight),
        Typed::Up => plain(Key::ArrowUp),
        Typed::Down => plain(Key::ArrowDown),
        Typed::Home => plain(Key::Home),
        Typed::End => plain(Key::End),
        Typed::PageUp => plain(Key::PageUp),
        Typed::PageDown => plain(Key::PageDown),
        Typed::Named(_) => Vec::new(),
    }
}

impl Window {
    /// The keys are the text's (or the explorer's): egui must not move its focus with Tab and
    /// "click" what has it with Enter. Only text fields keep it.
    pub(super) fn keep_focus(&self, ctx: &egui::Context) {
        let git = [scm_view::message_id(), scm_view::prompt_id(), scm_view::prompt_url_id()];
        let finds = |id| self.focused_terminal().is_some_and(|v| v.find_id() == id);
        let keeps = |id| id == explorer_view::edit_field_id() || id == picker::field_id() || git.contains(&id) || super::diff::has_field(id) || id == bottom_panel::filter_id() || finds(id);
        ctx.memory_mut(|m| match m.focused() {
            Some(id) if keeps(id) => {}
            other => {
                other.into_iter().for_each(|id| m.surrender_focus(id));
                // (Or a button that is drawn before the terminal gets the focus with Tab, and the
                // terminal, which sees that another has it, doesn't get the key.)
                m.move_focus(egui::FocusDirection::None);
            }
        });
    }

    /// A text field has the keyboard, or the explorer asks something.
    pub(super) fn field_has_keyboard(&self, ctx: &egui::Context) -> bool {
        self.picker.is_open() || self.explorer.wants_keyboard() || self.scm.view.wants_keyboard(ctx) || ctx.memory(|m| m.focused().is_some())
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
            self.read_settings(ctx, false);
        }
        self.focused = focused;
    }

    /// Give out what was typed. Whether the engine got any of it.
    pub(super) fn take_keys(&mut self, ctx: &egui::Context) -> bool {
        if !self.questions.is_empty() || self.dialog.is_some() {
            return false;
        }
        let events = ctx.input(|i| i.events.clone());
        let mut keys = String::new();
        let (mut typed, mut sent) = (false, false);
        self.keys.begin();
        // (What egui's fields and the terminals, which look for themselves, aren't to see.)
        let mut taken = Vec::new();
        if events.iter().any(|e| matches!(e, Event::Key { pressed: true, .. } | Event::Text(_))) {
            self.pace.stop();
        }
        // A panel had the last key, and gave the keyboard away for it.
        let mut left = false;
        for event in events {
            // (The text of that key comes right after it. It isn't for what has the keyboard now.)
            if std::mem::take(&mut left) && matches!(event, Event::Text(_)) {
                taken.push(event);
                continue;
            }
            // (The box with a list takes it.)
            if ui::messages::is_copy(&event) && self.copies_message(ctx) {
                continue;
            }
            // (The list of what the agents changed.)
            if self.agents.changes.popup && matches!(event, Event::Key { key: Key::Escape, pressed: true, .. }) {
                self.agents.changes.popup = false;
                taken.push(event);
                continue;
            }
            // What the menu bar would have taken, where there is one.
            if let Event::Key { key, pressed: true, modifiers, .. } = event {
                if let Some(act) = menu::of_key(key, modifiers).filter(|a| a.text_edit().is_none() || !self.field_has_keyboard(ctx)) {
                    self.send_keys(&mut keys);
                    self.act(ctx, act);
                    taken.push(event);
                    continue;
                }
            }
            if self.field_has_keyboard(ctx) {
                continue;
            }
            if let Event::Key { key, pressed: true, modifiers, .. } = event {
                if let Some(dir) = self.takes_navigation(key, modifiers) {
                    self.navigate(dir);
                    taken.push(event);
                    continue;
                }
            }
            let had = self.focus;
            match had {
                Focus::Side => {
                    typed |= self.side_key(ctx, &event);
                    left = self.focus != had;
                    continue;
                }
                Focus::Terminal(_) | Focus::Agent(_) => {
                    typed |= matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_));
                    continue;
                }
                Focus::Problems => {
                    if let Event::Key { key, pressed: true, modifiers, .. } = event {
                        self.problems_key(key, modifiers);
                        left = self.focus != had;
                        typed = true;
                    }
                    if matches!(event, Event::Key { .. } | Event::Text(_)) {
                        taken.push(event);
                    }
                    continue;
                }
                Focus::Diff => {
                    typed |= self.diff_key(ctx, &event);
                    left = self.focus != had;
                    continue;
                }
                Focus::Editor => {}
            }
            if matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Ime(_) | Event::Paste(_)) {
                taken.push(event.clone());
            }
            match event {
                Event::Key { key: Key::Escape, pressed: true, .. } if self.drag.is_some() || self.scrollbars.dragging() => self.end_drag(),
                Event::Key { key: Key::Escape, pressed: true, modifiers, .. } if modifiers.is_none() && keys.is_empty() && self.leaves_page() => {}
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
                    sent = true;
                }
                Event::Copy | Event::Cut => {
                    self.send_keys(&mut keys);
                    self.act(ctx, if event == Event::Copy { menu::Act::Do(Do::Copy) } else { menu::Act::Do(Do::Cut) });
                }
                _ => continue,
            }
            typed = true;
        }
        if !taken.is_empty() {
            ctx.input_mut(|i| i.events.retain(|e| !taken.contains(e)));
        }
        sent |= !keys.is_empty();
        self.send_keys(&mut keys);
        if typed {
            self.pointing = false;
            // (Lists and the like stay until a key.)
            self.messages.on_input(&mut self.editor);
        }
        sent
    }

    /// Keys that came before what they were meant for was open: it gets them now.
    pub(super) fn give_typed_ahead(&mut self, ctx: &egui::Context) {
        let ahead = std::mem::take(&mut self.typed_ahead);
        // (A question isn't answered by a key from before it was asked.)
        if ahead.is_empty() || !self.questions.is_empty() || self.dialog.is_some() || self.wanted.is_some() {
            return;
        }
        if self.focus == Focus::Editor && !self.field_has_keyboard(ctx) {
            return self.send(Command::Keys(ahead));
        }
        let keys = ed_proto::keys(&ahead);
        if self.picker.is_open() {
            let named: Vec<String> = keys.iter().map(|k| ed_proto::notation(std::slice::from_ref(k))).collect();
            return self.picker.typed(ctx, self.picker_id, &named);
        }
        let events: Vec<Event> = keys.iter().flat_map(as_events).collect();
        // (Before what was typed since.)
        ctx.input_mut(|i| drop(i.events.splice(0..0, events)));
        ctx.request_repaint();
    }

    /// What was typed so far goes before what comes next.
    fn send_keys(&self, keys: &mut String) {
        if !keys.is_empty() {
            self.send(Command::Keys(std::mem::take(keys)));
        }
    }

    /// A key while the side bar has the keyboard. Whether it was one.
    fn side_key(&mut self, ctx: &egui::Context, event: &Event) -> bool {
        match event {
            Event::Key { key, pressed: true, modifiers, .. } => {
                if *key == Key::Escape {
                    self.messages.dismiss_all(&mut self.editor);
                }
                if self.side == SideView::Git {
                    if let Some(action) = self.scm.view.key(*key, *modifiers) {
                        self.scm_action(ctx, action);
                    }
                } else if let SideView::Tree(id) = self.side {
                    self.tree_key(ctx, id, *key, *modifiers);
                } else if let Some(action) = self.explorer.key(*key, *modifiers) {
                    self.explorer_action(ctx, action);
                }
            }
            // As the Finder copies files.
            Event::Copy if self.side == SideView::Explorer => {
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
        let terminal = pos.and_then(|p| self.terminal_under(p));
        let split = pos.filter(|_| terminal.is_none() && !self.agent_maximized()).and_then(|p| self.splits.at(p)).copied();
        if let Some(rect) = terminal.map(|(_, rect)| rect).or(split.map(|s| s.all())).filter(|_| over) {
            let accent = ui::style::Chrome::from_editor(&self.editor).accent;
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("eshvi-file-drop")));
            painter.rect_filled(rect, 0.0, accent.gamma_multiply(0.15));
        }
        let paths: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_absolute()).collect());
        if let Some((focus, _)) = terminal.filter(|_| dropped) {
            // (Its program gets their names, as in other terminals.)
            self.set_focus(focus);
            if let Some(view) = self.focused_terminal_mut() {
                view.paste(&ui::file_clipboard::shell_words(&paths));
            }
            return ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        // (In a test, or when the pointer isn't known, they open where the cursor is.)
        if !dropped || (split.is_none() && pos.is_some()) {
            return;
        }
        if let Some(split) = split {
            self.send(Command::FocusView(split.view));
        }
        for path in paths {
            if path.is_file() {
                self.send(Command::Open { path, at: None, beside: None });
            } else {
                self.open_folder(ctx, path);
            }
        }
        self.go_to_text();
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// The terminal or the agent at `pos`, and where it is.
    pub(super) fn terminal_under(&self, pos: Pos2) -> Option<(Focus, egui::Rect)> {
        let agents = &self.agents.panel;
        if self.config.agent.enabled && agents.over(pos) {
            let id = agents.tabs.current?;
            return Some((Focus::Agent(id), agents.views.get(&id)?.rect()));
        }
        let panel = &self.bottom.panel;
        let on = panel.shown && !self.agent_maximized() && panel.view == View::Terminals && panel.rect.is_some_and(|r| r.contains(pos));
        let id = panel.terminal_at(pos).filter(|_| on)?;
        Some((Focus::Terminal(id), panel.views.get(&id)?.rect()))
    }

    /// Open a file beside the active split.
    pub(super) fn open_beside(&mut self, path: PathBuf, side: Side) {
        self.go_to_text();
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
