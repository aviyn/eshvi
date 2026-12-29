//! What the text on the screen is called (`keyword`), and what can be folded in all of it, read
//! on a thread for each file.
//!
//! Before a frame is made, the lines it shows are asked for, and there is a short wait: mostly
//! the answer comes at once. When it doesn't, the frame has what was known before, moved along
//! with what was typed since; the answer wakes the engine then.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ed_core::Core;
use ed_proto::{Edit, FileId, Fold, Span};
use ed_syntax::{Languages, Live, Rope};

/// How long a frame waits for its colors.
const WAIT: Duration = Duration::from_millis(5);
/// Longer files have no colors: a tree takes some 35 times the room of its text.
pub const LARGEST: usize = 10 << 20;

/// The spans on each line.
pub type Lines = BTreeMap<usize, Vec<Span>>;

enum Job {
    Edited { edits: Vec<Edit>, version: u64, text: Rope },
    Show { asked: u64, lines: Vec<Range<usize>> },
}

struct Answer {
    /// Of which reader, and of which version of the text.
    reader: u64,
    version: u64,
    what: What,
}

enum What {
    /// To the question with this number.
    Colors { asked: u64, lines: Lines },
    Folds(Vec<Fold>),
}

/// Where the readers put their answers.
#[derive(Default)]
struct Answers {
    list: Vec<Answer>,
    /// The engine is waiting for them; otherwise it has to be woken.
    awaited: bool,
}

type Shared = Arc<(Mutex<Answers>, Condvar)>;

/// One file's thread. It ends when this goes away.
struct Reader {
    id: u64,
    jobs: Sender<Job>,
    stop: Arc<AtomicBool>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct File {
    language: Option<String>,
    reader: Option<Reader>,
    /// The version that the reader knows, and what was changed since.
    told: u64,
    untold: Vec<Edit>,
    /// What was asked last, of which version and generation of the languages.
    asked: u64,
    ask: Option<(u64, u64, Vec<Range<usize>>)>,
    answered: u64,
    /// What is known, moved along to the text as it is now.
    lines: Lines,
    /// The changes that an answer may not know of yet, each with the version it made.
    since: Vec<(u64, Vec<Edit>)>,
    /// What the core isn't told yet.
    folds: Option<Vec<Fold>>,
}

pub struct Colors {
    languages: Arc<Languages>,
    files: HashMap<FileId, File>,
    shared: Shared,
    /// Wakes the engine.
    wake: Arc<dyn Fn() + Send + Sync>,
    readers: u64,
}

impl Colors {
    pub fn new(languages: Arc<Languages>, wake: impl Fn() + Send + Sync + 'static) -> Colors {
        Colors { languages, files: HashMap::new(), shared: Shared::default(), wake: Arc::new(wake), readers: 0 }
    }

    /// `file` is in this language.
    pub fn set_language(&mut self, file: FileId, language: Option<String>) {
        let known = self.files.entry(file).or_default();
        if known.language != language {
            *known = File { language, ..File::default() };
        }
    }

    pub fn edited(&mut self, file: FileId, version: u64, edits: Vec<Edit>) {
        let Some(known) = self.files.get_mut(&file).filter(|f| f.reader.is_some()) else { return };
        edits.iter().for_each(|e| follow(&mut known.lines, e));
        known.untold.extend(edits.iter().cloned());
        known.since.push((version, edits));
    }

    pub fn closed(&mut self, file: FileId) {
        self.files.remove(&file);
    }

    /// Have the colors of what is on the screen, if they are to be had now. What is new of the
    /// folds goes to the core.
    pub fn look(&mut self, core: &mut Core) {
        self.look_at_screen(core);
        for (file, known) in &mut self.files {
            if let Some(folds) = known.folds.take() {
                core.set_folds(*file, Some(folds));
            }
        }
    }

    fn look_at_screen(&mut self, core: &Core) {
        let mut shown: BTreeMap<FileId, Vec<Range<usize>>> = BTreeMap::new();
        for (view, _) in core.areas() {
            let Some(file) = core.file_of(view) else { continue };
            shown.entry(file).or_default().extend(core.shown(view));
        }
        let generation = self.languages.generation();
        for (file, lines) in &mut shown {
            lines.sort_by_key(|l| (l.start, l.end));
            // (Two splits often show the same.)
            lines.dedup_by(|b, a| b.start <= a.end && { a.end = a.end.max(b.end); true });
            self.ask(core, *file, lines, generation);
        }
        let until = Instant::now() + WAIT;
        let shared = self.shared.clone();
        let (answers, more) = &*shared;
        let mut answers = answers.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            for answer in std::mem::take(&mut answers.list) {
                self.take(answer);
            }
            let left = until.saturating_duration_since(Instant::now());
            let all = shown.keys().filter_map(|f| self.files.get(f)).all(|f| f.reader.is_none() || f.answered == f.asked);
            answers.awaited = !all && !left.is_zero();
            if !answers.awaited {
                return;
            }
            answers = more.wait_timeout(answers, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn ask(&mut self, core: &Core, file: FileId, lines: &[Range<usize>], generation: u64) {
        let Some(known) = self.files.get_mut(&file) else { return };
        let Some(language) = &known.language else { return };
        let version = core.version(file);
        if !known.untold.is_empty() || known.told != version {
            let edits = std::mem::take(&mut known.untold);
            // (Every change makes a version. Were one missed, the file would be read anew.)
            if known.told + edits.len() as u64 != version {
                known.reader = None;
            }
            if let Some(reader) = &known.reader {
                let _ = reader.jobs.send(Job::Edited { edits, version, text: core.rope(file) });
            }
            known.told = version;
        }
        if known.reader.is_none() {
            let text = core.rope(file);
            if text.len_bytes() > LARGEST {
                known.lines.clear();
                return;
            }
            self.readers += 1;
            let live = Live::new(self.languages.clone(), language, text);
            known.reader = Some(read(self.readers, live, version, self.shared.clone(), self.wake.clone()));
            known.ask = None;
            known.since.clear();
        }
        let ask = Some((version, generation, lines.to_vec()));
        if known.ask == ask {
            return;
        }
        known.ask = ask;
        known.asked += 1;
        let reader = known.reader.as_ref().expect("it was just made");
        if reader.jobs.send(Job::Show { asked: known.asked, lines: lines.to_vec() }).is_err() {
            // (Something went wrong in it. The file is plain from now on.)
            log::error!("the reader for {language} is gone");
            *known = File::default();
        }
    }

    fn take(&mut self, answer: Answer) {
        // (One of a reader that isn't there any more is of no use.)
        let Some(known) = self.files.values_mut().find(|f| f.reader.as_ref().is_some_and(|r| r.id == answer.reader)) else { return };
        known.since.retain(|(version, _)| *version > answer.version);
        let since = known.since.iter().flat_map(|(_, edits)| edits);
        match answer.what {
            What::Colors { asked, lines } => {
                (known.answered, known.lines) = (asked, lines);
                since.for_each(|e| follow(&mut known.lines, e));
            }
            What::Folds(folds) => known.folds = Some(since.fold(folds, |folds, e| folds.into_iter().filter_map(|f| f.moved(e)).collect())),
        }
    }

    /// There is something for `file`.
    pub fn has(&self, file: FileId) -> bool {
        self.files.get(&file).is_some_and(|f| !f.lines.is_empty())
    }

    /// The spans on a line, as far as they are known.
    pub fn on(&self, file: FileId, line: usize) -> &[Span] {
        self.files.get(&file).and_then(|f| f.lines.get(&line)).map_or(&[], Vec::as_slice)
    }
}

fn read(id: u64, mut live: Live, mut version: u64, shared: Shared, wake: Arc<dyn Fn() + Send + Sync>) -> Reader {
    let (jobs, inbox): (Sender<Job>, Receiver<Job>) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let work = move || {
        let answer = |version: u64, what: What| {
            let (answers, more) = &*shared;
            let mut answers = answers.lock().unwrap_or_else(PoisonError::into_inner);
            answers.list.push(Answer { reader: id, version, what });
            if answers.awaited {
                more.notify_all();
            } else {
                drop(answers);
                wake();
            }
        };
        while let Ok(job) = inbox.recv() {
            let mut asking = None;
            // (A grammar's code, and what is made of it, can go wrong.)
            let done = guard::job("coloring a file", || {
                let mut wanted = None;
                // (Of several questions only the last is still one.)
                for job in std::iter::once(job).chain(inbox.try_iter()) {
                    match job {
                        Job::Edited { edits, version: new, text } => {
                            live.edit(&edits, text);
                            version = new;
                        }
                        Job::Show { asked, lines } => {
                            asking = Some(asked);
                            wanted = Some((asked, lines));
                        }
                    }
                }
                let Some((asked, lines)) = wanted else { return true };
                let Some(lines) = live.colors(&lines, &stopped) else { return false };
                let span = |s: ed_syntax::Span| Span { start: s.start as u32, end: s.end as u32, name: s.name };
                let lines = lines.into_iter().map(|(line, spans)| (line, spans.into_iter().map(span).collect())).collect();
                answer(version, What::Colors { asked, lines });
                // (Nobody waits for these.)
                if let Some(folds) = live.folds(&stopped) {
                    answer(version, What::Folds(folds));
                }
                true
            });
            // (The file is plain from now on.)
            if let (None, Some(asked)) = (done, asking) {
                answer(version, What::Colors { asked, lines: Lines::new() });
            }
            if done != Some(true) {
                return;
            }
        }
    };
    std::thread::Builder::new().name("syntax".into()).spawn(work).expect("a thread");
    Reader { id, jobs, stop }
}

/// Move the spans along with a change. What is typed in one, or right after it, is taken to be
/// more of it until it is read.
pub fn follow(lines: &mut Lines, edit: &Edit) {
    let (first, last, new) = (edit.start.line as usize, edit.old_end.line as usize, edit.new_end.line as usize);
    // (Mostly nothing goes to another line, of which there can be many.)
    if last == new && first == last {
        if let Some(spans) = lines.remove(&first) {
            let mut one = Lines::from([(first, spans)]);
            follow_lines(&mut one, edit);
            lines.append(&mut one);
        }
        return;
    }
    follow_lines(lines, edit);
}

fn follow_lines(lines: &mut Lines, edit: &Edit) {
    let (first, last, new) = (edit.start.line as usize, edit.old_end.line as usize, edit.new_end.line as usize);
    let (start, old_end, new_end) = (edit.start.byte, edit.old_end.byte, edit.new_end.byte);
    let mut changed = lines.split_off(&first);
    let below = changed.split_off(&(last + 1));
    let ends = changed.get(&last).map(|spans| {
        let after = spans.iter().filter(|s| s.end > old_end);
        after.map(|s| Span { start: s.start.max(old_end) - old_end + new_end, end: s.end - old_end + new_end, name: s.name.clone() }).collect::<Vec<_>>()
    });
    let starts = changed.remove(&first).map(|spans| {
        let before = spans.into_iter().filter(|s| s.start < start);
        before.map(|s| Span { end: if s.end < start { s.end } else if first == new { new_end } else { start }, ..s }).collect::<Vec<_>>()
    });
    for (line, spans) in [(first, starts), (new, ends)] {
        if let Some(mut spans) = spans {
            lines.entry(line).or_default().append(&mut spans);
        }
    }
    lines.extend(below.into_iter().map(|(line, spans)| (line - last + new, spans)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed_proto::Pos;

    fn lines(spans: &[(usize, u32, u32, &str)]) -> Lines {
        let mut lines = Lines::new();
        for (line, start, end, name) in spans {
            lines.entry(*line).or_default().push(Span { start: *start, end: *end, name: (*name).into() });
        }
        lines
    }

    fn after(spans: &[(usize, u32, u32, &str)], start: (u32, u32), old_end: (u32, u32), new_end: (u32, u32)) -> Lines {
        let mut lines = lines(spans);
        let pos = |(line, byte)| Pos::new(line, byte);
        follow(&mut lines, &Edit { start: pos(start), old_end: pos(old_end), new_end: pos(new_end), at: 0, removed: String::new(), inserted: String::new() });
        lines.retain(|_, spans| !spans.is_empty());
        lines
    }

    #[test]
    fn spans_move_along_with_changes() {
        let text = [(1, 0, 2, "keyword"), (1, 3, 7, "function"), (2, 4, 9, "string"), (4, 0, 5, "comment")];
        // Typed in a word, after one, and before one.
        assert_eq!(after(&text, (1, 5), (1, 5), (1, 6)), lines(&[(1, 0, 2, "keyword"), (1, 3, 6, "function"), (1, 6, 8, "function"), text[2], text[3]]));
        assert_eq!(after(&text, (1, 7), (1, 7), (1, 9)), lines(&[text[0], (1, 3, 9, "function"), text[2], text[3]]));
        assert_eq!(after(&text, (1, 3), (1, 3), (1, 4)), lines(&[text[0], (1, 4, 8, "function"), text[2], text[3]]));
        // A part taken out, over two lines, and a whole line.
        assert_eq!(after(&text, (1, 5), (2, 6), (1, 5)), lines(&[text[0], (1, 3, 5, "function"), (1, 5, 8, "string"), (3, 0, 5, "comment")]));
        assert_eq!(after(&text, (1, 0), (2, 0), (1, 0)), lines(&[(1, 4, 9, "string"), (3, 0, 5, "comment")]));
        // A line divided, and lines put in above.
        assert_eq!(after(&text, (2, 6), (2, 6), (3, 1)), lines(&[text[0], text[1], (2, 4, 6, "string"), (3, 1, 4, "string"), (5, 0, 5, "comment")]));
        assert_eq!(after(&text, (0, 0), (0, 0), (2, 0)), lines(&[(3, 0, 2, "keyword"), (3, 3, 7, "function"), (4, 4, 9, "string"), (6, 0, 5, "comment")]));
        // Below everything that is known.
        assert_eq!(after(&text, (9, 0), (9, 0), (10, 0)), lines(&text));
    }
}
