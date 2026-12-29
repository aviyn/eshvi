//! The line that `:`, `/` and `?` are typed in.

use ed_proto::Key;
use vimlet::{ByteOffset, CommandLine, HostOperation, PromptDirection, PromptKind, PromptOutcome};

use crate::keys::Did;
use crate::search::Pattern;
use crate::{ops, Core, Search};

pub struct Line {
    pub sign: char,
    pub edit: CommandLine,
    /// How many lines back in the history it is, and what was typed before going there.
    back: usize,
    typed: String,
    /// The first line that was shown, to go back to.
    top: usize,
}

const HISTORY: usize = 200;

impl Core {
    pub(crate) fn open_line(&mut self, sign: char, text: &str) {
        let kind = match sign {
            ':' => PromptKind::Ex,
            '/' => PromptKind::SearchForward,
            _ => PromptKind::SearchBackward,
        };
        let edit = CommandLine::new(kind, text).expect("one line of text");
        self.line = Some(Line { sign, edit, back: 0, typed: String::new(), top: self.view().top });
    }

    fn history(&mut self, sign: char) -> &mut Vec<String> {
        &mut self.lines[usize::from(sign != ':')]
    }

    pub(crate) fn line_key(&mut self, key: Key) -> Did {
        let Some(line) = &mut self.line else { return Did::Failed };
        let sign = line.sign;
        let key = match key {
            // (It is one line.)
            Key::Text(text) | Key::Snippet(text) => Key::Text(text.trim_end_matches(['\n', '\r']).replace(['\n', '\r'], " ")),
            key => key,
        };
        match line.edit.handle(ops::key(key)) {
            PromptOutcome::Accepted(text) => {
                self.line = None;
                self.keys.note_line(sign, &text);
                if !text.is_empty() {
                    let history = self.history(sign);
                    history.retain(|h| *h != text);
                    history.push(text.clone());
                    if history.len() > HISTORY {
                        history.remove(0);
                    }
                }
                match self.keys.waiting.take() {
                    None => match self.execute(&text) {
                        Ok(()) => return Did::Done,
                        Err(error) => {
                            self.complain(error);
                            return Did::Failed;
                        }
                    },
                    Some(op) => return self.search_typed(op, text, sign == '?'),
                }
            }
            PromptOutcome::Cancelled => {
                let top = self.line.take().map_or(0, |l| l.top);
                self.view_mut().top = top;
                if let Some(op) = self.keys.waiting.take() {
                    self.answer_vimlet(&op, vimlet::HostOutcome::Rejected);
                }
                // (That it was given up is no failure.)
                return Did::Done;
            }
            PromptOutcome::History(direction) => self.recall(direction == PromptDirection::Previous),
            PromptOutcome::Edited => line.back = 0,
            _ => return Did::More,
        }
        if sign != ':' {
            self.preview();
        }
        Did::More
    }

    /// The line typed before this one (or after) that starts the same.
    fn recall(&mut self, older: bool) {
        let Some(line) = &mut self.line else { return };
        if line.back == 0 {
            line.typed = line.edit.text().to_owned();
        }
        let lines: Vec<&String> = self.lines[usize::from(line.sign != ':')].iter().rev().filter(|l| l.starts_with(&line.typed)).collect();
        let back = if older { line.back + 1 } else { line.back.saturating_sub(1) };
        let text = match back {
            0 => line.typed.clone(),
            _ => match lines.get(back - 1) {
                Some(text) => (*text).clone(),
                None => return,
            },
        };
        line.back = back;
        let caret = ByteOffset(text.len());
        line.edit.replace(text, caret).expect("the line is open");
    }

    /// The pattern being typed, if it is one yet.
    pub(crate) fn typed_pattern(&self) -> Option<Pattern> {
        let line = self.line.as_ref().filter(|l| l.sign != ':' && !l.edit.text().is_empty())?;
        self.pattern(&Search { source: line.edit.text().to_owned(), backward: line.sign == '?', typed: true }).ok()
    }

    /// Where the cursor would go for what is typed after `/` so far.
    pub fn preview_at(&self) -> Option<ed_proto::Pos> {
        let pattern = self.typed_pattern()?;
        let backward = self.line.as_ref()?.sign == '?';
        let text = &self.file().text;
        let (found, _) = pattern.next(text, self.view().cursor, backward, false)?;
        Some(text.pos(found.start))
    }

    /// Show the match for what is typed so far.
    fn preview(&mut self) {
        let Some(top) = self.line.as_ref().map(|l| l.top) else { return };
        self.view_mut().top = top;
        if let Some(pos) = self.preview_at() {
            // Scroll as if the cursor were there.
            let at = self.file().text.at(pos);
            let cursor = std::mem::replace(&mut self.view_mut().cursor, at);
            self.reveal(self.active);
            self.view_mut().cursor = cursor;
        }
    }

    /// `/`'s line is complete: go on with the operation that waited for it.
    fn search_typed(&mut self, op: HostOperation, text: String, backward: bool) -> Did {
        let last = self.search.clone();
        self.search = match (text.is_empty(), last) {
            (true, last) => last.map(|l| Search { backward, ..l }),
            (false, _) => Some(Search { source: text, backward, typed: true }),
        };
        let vimlet::OperationKind::Resolve { count, .. } = op.kind else { return Did::Failed };
        let outcome = match self.search_from_cursor(count, false) {
            Some(at) => self.found_by_typing(at),
            None => vimlet::HostOutcome::Rejected,
        };
        let version = self.file().version;
        let did = self.answer_vimlet(&op, outcome);
        self.go_nowhere(did, version)
    }

    /// Go on with an operation that waited.
    fn answer_vimlet(&mut self, op: &HostOperation, outcome: vimlet::HostOutcome) -> Did {
        self.keys.failed = outcome == vimlet::HostOutcome::Rejected;
        let written = self.registers_before();
        let result = self.result(op, outcome);
        let step = self.with_vimlet(|session, state, view| session.resume(state, result, view));
        let did = self.carry_out(step, true);
        self.take_registers(written);
        did
    }
}
