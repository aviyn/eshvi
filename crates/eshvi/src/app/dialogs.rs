//! Questions (what isn't saved, what was left by a crash) and the system's open and save
//! dialogs.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ed_proto::{Command, FileId, Tab, Unsaved};
use ui::file_dialog::{FileDialog, Purpose};
use ui::popup::PopupTheme;
use ui::style::{dialog, dialog_button, dialog_title};

use super::{Window, NO_NAME};

pub enum Question {
    /// These files have changes: close `closing` (or everything) all the same?
    Unsaved { files: Vec<Tab>, closing: Option<FileId> },
    /// Unsaved text of `file` was left by an Eshvi that ended without saving.
    Recover { file: FileId, name: String, time: SystemTime, changed: bool },
    /// There is a macro `to`: write the one of the letter `from` over it?
    Macro { from: char, to: String },
    /// Agents work, or programs run in terminals, as `ends` says: close the window, or `all`,
    /// all the same?
    Quit { ends: String, all: bool },
    /// The engine hangs, so it can't say what isn't saved: close the window all the same?
    Stuck,
}

/// Files that are saved so that something can close.
pub struct Saving {
    /// The file to close; `None`: everything.
    closing: Option<FileId>,
    /// Those that need a name first, each asked for in turn.
    nameless: VecDeque<FileId>,
}

/// What a question's buttons mean.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Yes,
    No,
    Cancel,
}

/// How long ago, in words.
fn ago(time: SystemTime, now: SystemTime) -> String {
    let past = now.duration_since(time).unwrap_or(Duration::ZERO).as_secs();
    let some = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match past {
        0..60 => "less than a minute ago".into(),
        60..3600 => some(past / 60, "minute"),
        3600..86400 => some(past / 3600, "hour"),
        _ => some(past / 86400, "day"),
    }
}

impl Window {
    pub(super) fn ask(&mut self, question: Question) {
        // (Asked again, by a second click on "×": it is one question.)
        match question {
            Question::Unsaved { .. } => self.questions.retain(|q| !matches!(q, Question::Unsaved { .. })),
            Question::Quit { .. } => self.questions.retain(|q| !matches!(q, Question::Quit { .. })),
            Question::Stuck => self.questions.retain(|q| !matches!(q, Question::Stuck)),
            _ => {}
        }
        self.questions.push_back(question);
        // (It may be about the text that a message offers.)
        self.messages.on_input(&mut self.editor);
    }

    pub(super) fn show_question(&mut self, ctx: &egui::Context) {
        let Some(question) = self.questions.front() else { return };
        let theme = PopupTheme::from_editor(&self.editor);
        let name = |t: &Tab| t.path.as_deref().and_then(Path::file_name).map_or_else(|| NO_NAME.to_owned(), |n| n.to_string_lossy().into_owned());
        // The title, what is said below it, and the buttons.
        let (title, text, yes, no, cancel) = match question {
            Question::Unsaved { files, .. } => {
                let title = match &files[..] {
                    [one] => format!("Save the changes to {}?", name(one)),
                    more => format!("Save the changes to {} files?", more.len()),
                };
                let mut text = String::new();
                if files.len() > 1 {
                    // (A window isn't endless.)
                    text = files.iter().take(8).map(|f| format!("{}\n", name(f))).collect();
                    if files.len() > 8 {
                        text += &format!("and {} more\n", files.len() - 8);
                    }
                    text.push('\n');
                }
                text += "They are lost if you don't save them.";
                (title, text, "Save", "Don't Save", true)
            }
            Question::Recover { name, time, changed, .. } => {
                let mut text = format!("Eshvi ended without saving it. The text is from {}.", ago(*time, SystemTime::now()));
                if *changed {
                    text += "\n\nThe file itself was changed after that. Restoring shows the unsaved text; the file stays as it is until you save.";
                }
                (format!("Restore the unsaved text of {}?", Path::new(name).file_name().map_or(name.clone(), |n| n.to_string_lossy().into_owned())), text, "Restore", "Discard", false)
            }
            Question::Macro { from, to } => (format!("Replace the macro {to}?"), format!("The macro {from} is stored in its place."), "Replace", "Keep", false),
            Question::Quit { ends, all } if *all || self.seat.alone() => ("Quit Eshvi?".into(), ends.clone(), "Quit", "Cancel", false),
            Question::Quit { ends, .. } => ("Close the window?".into(), ends.clone(), "Close", "Cancel", false),
            Question::Stuck => (
                "Close the window without saving?".into(),
                "The editor doesn't answer. What you typed until a few seconds before that is offered again when you open the files.".into(),
                "Close",
                "Cancel",
                false,
            ),
        };
        // (Each question has its own: egui keeps a dialog as high as it once was.)
        let shown = dialog(ctx, egui::Id::unique(("eshvi-question", &title, &text)), &theme, 380.0, |ui| {
            dialog_title(ui, &theme, &title);
            ui.add_space(6.0);
            ui.label(egui::RichText::new(text).color(theme.fg));
            ui.add_space(12.0);
            let mut answer = None;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if dialog_button(ui, &theme, yes, true).clicked() {
                    answer = Some(Answer::Yes);
                }
                if cancel && dialog_button(ui, &theme, "Cancel", false).clicked() {
                    answer = Some(Answer::Cancel);
                }
                if dialog_button(ui, &theme, no, false).clicked() {
                    answer = Some(Answer::No);
                }
            });
            answer
        });
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let answer = match shown.inner {
            Some(answer) => answer,
            None if pressed(egui::Key::Enter) => Answer::Yes,
            // (Unsaved text isn't thrown away by a key that closes things.)
            None if (cancel || matches!(question, Question::Macro { .. } | Question::Quit { .. } | Question::Stuck)) && pressed(egui::Key::Escape) => Answer::Cancel,
            None => return,
        };
        let question = self.questions.pop_front().expect("it was shown");
        self.answer(ctx, question, answer);
        ctx.request_repaint();
    }

    fn close(&mut self, ctx: &egui::Context, closing: Option<FileId>, unsaved: Unsaved) {
        match closing {
            Some(file) => self.send(Command::CloseTab { file, unsaved }),
            None => self.end(ctx, unsaved),
        }
    }

    fn answer(&mut self, ctx: &egui::Context, question: Question, answer: Answer) {
        match (question, answer) {
            (Question::Recover { file, .. }, answer) => self.send(Command::Recover { file, restore: answer == Answer::Yes }),
            (Question::Macro { from, to }, Answer::Yes) => self.send(Command::SaveMacro { from, to }),
            (Question::Macro { .. }, _) => {}
            // (The other windows stay too, if they were to close with it.)
            (Question::Unsaved { closing, .. }, Answer::Cancel) => {
                if closing.is_none() {
                    self.seat.stop_quit();
                }
            }
            (Question::Quit { all, .. }, Answer::Yes) => self.close_windows(ctx, all),
            (Question::Quit { .. }, _) => {}
            (Question::Stuck, Answer::Yes) => self.leave(ctx),
            (Question::Stuck, _) => self.seat.stop_quit(),
            (Question::Unsaved { closing, .. }, Answer::No) => self.close(ctx, closing, Unsaved::Discard),
            (Question::Unsaved { files, closing }, Answer::Yes) => {
                let nameless = files.iter().filter(|t| t.path.is_none()).map(|t| t.file).collect();
                self.saving = Some(Saving { closing, nameless });
                self.save_next(ctx);
            }
        }
    }

    /// Ask for the next name; with all named, save and close.
    fn save_next(&mut self, ctx: &egui::Context) {
        let Some(saving) = &self.saving else { return };
        match saving.nameless.front() {
            Some(file) => {
                self.send(Command::SelectTab(*file));
                self.wanted = Some(Purpose::SaveAs);
            }
            None => {
                let closing = saving.closing;
                self.saving = None;
                self.close(ctx, closing, Unsaved::Save);
            }
        }
    }

    /// What was to be closed after saving stays, and so do the other windows if that was to quit.
    pub(super) fn stop_saving(&mut self) {
        if self.saving.take().is_some_and(|s| s.closing.is_none()) {
            self.seat.stop_quit();
        }
    }

    /// A file was saved: on to the next that needs a name.
    pub(super) fn saved_one(&mut self, ctx: &egui::Context) {
        if let Some(saving) = &mut self.saving {
            saving.nameless.pop_front();
            self.save_next(ctx);
        }
    }

    /// Show the open or save dialog that was asked for.
    pub(super) fn show_dialog(&mut self, ctx: &egui::Context, os: Option<&eframe::Frame>) {
        // (Without a window there is nothing to show it on: tests answer by themselves.)
        if self.dialog.is_some() || os.is_none() {
            return;
        }
        let Some(purpose) = self.wanted.take() else { return };
        let root = self.explorer.active().map(Path::to_path_buf);
        // (While saving to close, this can be another file than the one shown.)
        let file = if self.saving.is_some() { None } else { self.active_tab().and_then(|t| t.path.clone()) };
        let dir = match purpose {
            // (The folders beside it.)
            Purpose::AddFolder | Purpose::NewWindow => root.and_then(|r| r.parent().map(Path::to_path_buf)),
            Purpose::OpenFile | Purpose::SaveAs => file.as_ref().and_then(|f| f.parent().map(Path::to_path_buf)).or(root),
            _ => root,
        };
        let name = file.filter(|_| purpose == Purpose::SaveAs).and_then(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()));
        self.dialog = Some(FileDialog::open(purpose, ctx, os, dir.as_deref(), name.as_deref()));
    }

    pub(super) fn poll_dialog(&mut self, ctx: &egui::Context) {
        let Some(answer) = self.dialog.as_ref().and_then(FileDialog::poll) else { return };
        let purpose = self.dialog.take().expect("it answered").purpose;
        self.chosen(ctx, purpose, answer);
    }

    /// Act on what was chosen in a dialog, if anything was.
    pub(super) fn chosen(&mut self, ctx: &egui::Context, purpose: Purpose, path: Option<PathBuf>) {
        let Some(path) = path else {
            if purpose == Purpose::SaveAs {
                self.stop_saving();
            }
            return;
        };
        match purpose {
            Purpose::OpenFile => self.open_file(path, None),
            Purpose::SaveAs => self.send(Command::SaveAs(path)),
            Purpose::AddFolder => self.add_folder(ctx, &path),
            _ => self.open_folder(ctx, path),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_said_in_words() {
        let now = SystemTime::now();
        for (secs, text) in [(5, "less than a minute ago"), (60, "1 minute ago"), (3599, "59 minutes ago"), (7200, "2 hours ago"), (86400 * 3, "3 days ago")] {
            assert_eq!(ago(now - Duration::from_secs(secs), now), text);
        }
        assert_eq!(ago(now + Duration::from_secs(9), now), "less than a minute ago");
    }
}
