//! What the file picker shows of a file, read and colored on a thread.

use std::path::Path;
use std::sync::{mpsc, Arc};

use ed_syntax::Languages;
use lists::{PickerPreview, PreviewSpan};

use crate::theme::Theme;

/// Files with more bytes or lines aren't shown.
const BYTES: u64 = 2 << 20;
const LINES: usize = 200_000;
/// How many lines are shown, around the one asked for.
const WINDOW: usize = 1000;

struct Ask {
    req: i64,
    path: String,
    /// Its text, where that isn't as on disk.
    text: Option<String>,
    lnum: usize,
    theme: Arc<Theme>,
}

pub struct Previews {
    asks: mpsc::Sender<Ask>,
    answers: mpsc::Receiver<PickerPreview>,
}

impl Previews {
    /// `changed` is called when there is an answer.
    pub fn new(languages: Arc<Languages>, changed: impl Fn() + Send + 'static) -> Self {
        let (asks, inbox) = mpsc::channel::<Ask>();
        let (outbox, answers) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(mut ask) = inbox.recv() {
                // (Only the last one is still wanted.)
                while let Ok(newer) = inbox.try_recv() {
                    ask = newer;
                }
                let failed = || PickerPreview { req: ask.req, path: ask.path.clone(), first_line: 1, note: "Can't show this file".into(), ..PickerPreview::default() };
                if outbox.send(guard::job("a preview", || preview(&languages, &ask)).unwrap_or_else(failed)).is_err() {
                    return;
                }
                changed();
            }
        });
        Self { asks, answers }
    }

    pub fn ask(&self, req: i64, path: String, text: Option<String>, lnum: usize, theme: Arc<Theme>) {
        let _ = self.asks.send(Ask { req, path, text, lnum, theme });
    }

    pub fn answers(&self) -> Vec<PickerPreview> {
        self.answers.try_iter().collect()
    }
}

fn read(path: &Path) -> Result<Vec<String>, &'static str> {
    let cant = "Can't read this file";
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file()).ok_or(cant)?;
    if meta.len() > BYTES {
        return Err("Too large to preview");
    }
    let bytes = std::fs::read(path).map_err(|_| cant)?;
    if bytes.contains(&0) {
        return Err("Binary file");
    }
    lines_of(&String::from_utf8_lossy(&bytes))
}

fn lines_of(text: &str) -> Result<Vec<String>, &'static str> {
    if text.len() as u64 > BYTES {
        return Err("Too large to preview");
    }
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.len() > LINES {
        return Err("Too large to preview");
    }
    Ok(lines)
}

fn preview(languages: &Languages, ask: &Ask) -> PickerPreview {
    let answer = PickerPreview { req: ask.req, path: ask.path.clone(), first_line: 1, ..PickerPreview::default() };
    let read = match &ask.text {
        Some(text) => lines_of(text),
        None => read(Path::new(&ask.path)),
    };
    let mut lines = match read {
        Ok(lines) => lines,
        Err(note) => return PickerPreview { note: note.to_owned(), lnum: ask.lnum, ..answer },
    };
    let total = lines.len();
    let lnum = ask.lnum.clamp(1, total.max(1));
    let end = (lnum.saturating_sub(WINDOW / 2).max(1) - 1 + WINDOW).min(total);
    let first = end.saturating_sub(WINDOW);
    // (A grammar needs what is before them too.)
    let lang = languages.of_file(&ask.path, lines.first().map_or("", String::as_str)).unwrap_or_default();
    let spans = spans(languages, &ask.theme, &lines[..end], first, &lang);
    lines.truncate(end);
    PickerPreview { first_line: first + 1, lines: lines.split_off(first), spans, lnum, total, ..answer }
}

/// The colors of the lines from `first` on.
fn spans(languages: &Languages, theme: &Theme, lines: &[String], first: usize, lang: &str) -> Vec<PreviewSpan> {
    let text = lines.join("\n");
    let mut spans = Vec::new();
    let found = languages.highlight(&text, lang).unwrap_or_default();
    let mut found = found.iter().peekable();
    let mut start = 0;
    for (i, line) in lines.iter().enumerate() {
        let end = start + line.len();
        while let Some(span) = found.peek().filter(|s| s.start < end) {
            if let Some(style) = theme.syntax(&span.name).filter(|_| i >= first && span.end > start) {
                let (from, to) = (span.start.max(start) - start, span.end.min(end) - start);
                // (Nothing of it on an empty line.)
                if from < to {
                    spans.push(PreviewSpan { line: i - first, start: from, end: to, fg: style.fg, bold: style.bold, italic: style.italic });
                }
            }
            // (One that goes on is on the next line too.)
            if span.end > end {
                break;
            }
            found.next();
        }
        start = end + 1;
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_shown_around_a_line_in_its_colors() {
        let dir = std::env::temp_dir().join(format!("eshvi-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let languages = Languages::new(dir.join("grammars"), dir.join("languages"));
        let of = |name: &str, bytes: &[u8], lnum: usize| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            preview(&languages, &Ask { req: 7, path: path.to_str().unwrap().into(), text: None, lnum, theme: Arc::new(Theme::own()) })
        };
        let a = of("a.rs", "/* é\n\nb */ fn f() {}\r\n".as_bytes(), 1);
        assert_eq!((a.req, a.first_line, a.total, a.lnum, a.note.as_str()), (7, 1, 3, 1, ""));
        assert_eq!(a.lines, ["/* é", "", "b */ fn f() {}"]);
        let on = |line: usize| a.spans.iter().filter(|s| s.line == line).map(|s| (&a.lines[line][s.start..s.end], s.fg, s.italic)).collect::<Vec<_>>();
        assert_eq!(on(0), [("/* é", Some(0x738091), true)]);
        assert_eq!(on(1), []);
        assert_eq!(on(2)[..2], [("b */", Some(0x738091), true), ("fn", Some(0x9d79d6), false)]);
        // A long one, near its middle and at its end.
        let long = "let x;\n".repeat(3000);
        let b = of("b.rs", long.as_bytes(), 1500);
        assert_eq!((b.first_line, b.lines.len(), b.total, b.lnum), (1000, 1000, 3000, 1500));
        assert!(b.spans.iter().any(|s| s.line == 0) && b.spans.iter().any(|s| s.line == 999));
        assert_eq!(of("b.rs", long.as_bytes(), 9999).first_line, 2001);
        for (bytes, note) in [(&b"a\0b"[..], "Binary file"), (&vec![b'a'; 3 << 20], "Too large to preview")] {
            assert_eq!(of("c", bytes, 1).note, note);
        }
        let gone = Ask { req: 1, path: dir.join("none").to_str().unwrap().into(), text: None, lnum: 1, theme: Arc::new(Theme::own()) };
        assert_eq!(preview(&languages, &gone).note, "Can't read this file");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
