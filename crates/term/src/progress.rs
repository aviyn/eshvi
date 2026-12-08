//! OSC 9;4 progress reports (ConEmu, Windows Terminal): `ESC ] 9 ; 4 ; <state> [; <value>]`
//! ended by BEL or `ESC \`. Alacritty's parser ignores them, so the reader thread reads them
//! from the raw bytes (`Tap`) before they go to the parser. Claude Code sends them for its turns.

use std::fs::File;
use std::io::{self, Read};
use std::sync::Arc;
use std::time::SystemTime;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use polling::{Event, PollMode, Poller};

use crate::Proxy;

/// What a program reports about its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// State 0: no progress to show (the work is over, or waits for the user).
    None,
    /// State 1: a percentage (0 to 100).
    Normal(u8),
    /// State 2: an error.
    Error,
    /// State 3: working, no end in sight.
    Indeterminate,
    /// State 4: paused (a warning).
    Paused,
}

impl Progress {
    /// Work is going on (`Normal` or `Indeterminate`).
    pub fn is_running(self) -> bool {
        matches!(self, Progress::Normal(_) | Progress::Indeterminate)
    }
}

/// The latest report of a terminal and when it came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    /// How many reports there have been (changes with each one, even a repeat).
    pub seq: u64,
    pub progress: Progress,
    pub at: SystemTime,
    /// When the work last began: a report that is running after one that is not.
    pub started: Option<SystemTime>,
}

/// Longest payload read (`9;4;3;100` is short); a longer one is not ours.
const MAX: usize = 32;

#[derive(Default)]
enum State {
    #[default]
    Ground,
    /// After ESC.
    Esc,
    /// In an OSC: its bytes so far (`None`: too long, only its end is waited for).
    Osc(Option<Vec<u8>>),
    /// After ESC in an OSC.
    OscEsc(Option<Vec<u8>>),
}

/// Finds OSC 9;4 in a byte stream that may cut a sequence anywhere.
#[derive(Default)]
pub struct Parser {
    state: State,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Progress> {
        let mut found = Vec::new();
        for &b in bytes {
            self.state = match std::mem::take(&mut self.state) {
                State::Ground | State::Esc if b == 0x1b => State::Esc,
                State::Esc if b == b']' => State::Osc(Some(Vec::new())),
                State::Ground | State::Esc => State::Ground,
                State::Osc(buf) => match b {
                    0x07 => {
                        found.extend(buf.as_deref().and_then(parse));
                        State::Ground
                    }
                    0x1b => State::OscEsc(buf),
                    _ => State::Osc(buf.and_then(|mut v| (v.len() < MAX).then(|| { v.push(b); v }))),
                },
                State::OscEsc(buf) => match b {
                    b'\\' => {
                        found.extend(buf.as_deref().and_then(parse));
                        State::Ground
                    }
                    // A new sequence cuts this one off.
                    b']' => State::Osc(Some(Vec::new())),
                    0x1b => State::OscEsc(buf),
                    _ => State::Ground,
                },
            };
        }
        found
    }
}

/// The report in an OSC's payload (`9;4;<state>[;<value>]`); other OSCs, `9;text` among them,
/// are none.
fn parse(payload: &[u8]) -> Option<Progress> {
    let text = std::str::from_utf8(payload).ok()?;
    let mut parts = text.strip_prefix("9;4;")?.split(';');
    let state: u8 = parts.next()?.parse().ok()?;
    // A missing or bad value is 0; more than 100 is 100.
    let value = parts.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0).min(100) as u8;
    match state {
        0 => Some(Progress::None),
        1 => Some(Progress::Normal(value)),
        2 => Some(Progress::Error),
        3 => Some(Progress::Indeterminate),
        4 => Some(Progress::Paused),
        _ => None,
    }
}

/// The PTY's reader: what is read goes to alacritty unchanged, after a look for progress.
pub struct Tap {
    pub file: File,
    pub parser: Parser,
    pub proxy: Proxy,
}

impl Read for Tap {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        for progress in self.parser.feed(&buf[..n]) {
            self.proxy.progress(progress);
        }
        Ok(n)
    }
}

/// A PTY whose reader is a `Tap`; all else is the PTY's own.
pub struct TappedPty {
    pty: Pty,
    tap: Tap,
}

impl TappedPty {
    pub fn new(pty: Pty, proxy: Proxy) -> io::Result<TappedPty> {
        // The copy shares the open file (and so its non-blocking mode); the poller keeps
        // watching the PTY's own.
        let file = pty.file().try_clone()?;
        Ok(TappedPty { pty, tap: Tap { file, parser: Parser::default(), proxy } })
    }
}

impl EventedReadWrite for TappedPty {
    type Reader = Tap;
    type Writer = File;

    unsafe fn register(&mut self, poll: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        // SAFETY: as the PTY's own.
        unsafe { self.pty.register(poll, event, mode) }
    }

    fn reregister(&mut self, poll: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        self.pty.reregister(poll, event, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut Tap {
        &mut self.tap
    }

    fn writer(&mut self) -> &mut File {
        self.pty.writer()
    }
}

impl EventedPty for TappedPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for TappedPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(chunks: &[&[u8]]) -> Vec<Progress> {
        let mut p = Parser::default();
        chunks.iter().flat_map(|c| p.feed(c)).collect()
    }

    #[test]
    fn states_with_both_terminators() {
        assert_eq!(all(&[b"\x1b]9;4;3;0\x07"]), [Progress::Indeterminate]);
        assert_eq!(all(&[b"\x1b]9;4;0;0\x1b\\"]), [Progress::None]);
        assert_eq!(all(&[b"\x1b]9;4;1;42\x07"]), [Progress::Normal(42)]);
        assert_eq!(all(&[b"\x1b]9;4;1;250\x07"]), [Progress::Normal(100)]);
        assert_eq!(all(&[b"\x1b]9;4;2\x07"]), [Progress::Error]);
        assert_eq!(all(&[b"\x1b]9;4;4;10\x07"]), [Progress::Paused]);
        assert_eq!(all(&[b"\x1b]9;4;1\x07"]), [Progress::Normal(0)]);
    }

    #[test]
    fn text_around_and_several_in_one_read() {
        let got = all(&[b"hi \x1b[31mred\x1b[0m\x1b]9;4;3;0\x07work\x1b]9;4;0;0\x07\r\n"]);
        assert_eq!(got, [Progress::Indeterminate, Progress::None]);
    }

    #[test]
    fn a_sequence_split_at_every_byte() {
        let seq = b"x\x1b]9;4;3;0\x1b\\y\x1b]9;4;0;0\x07";
        for cut in 1..seq.len() {
            assert_eq!(all(&[&seq[..cut], &seq[cut..]]), [Progress::Indeterminate, Progress::None], "cut at {cut}");
        }
        let bytes: Vec<&[u8]> = seq.chunks(1).collect();
        assert_eq!(all(&bytes), [Progress::Indeterminate, Progress::None]);
    }

    #[test]
    fn other_sequences_are_left_alone() {
        assert_eq!(all(&[b"\x1b]9;notification text\x07"]), []);
        assert_eq!(all(&[b"\x1b]9;4\x07"]), []);
        assert_eq!(all(&[b"\x1b]0;title\x07"]), []);
        assert_eq!(all(&[b"\x1b]9;4;9;1\x07"]), [], "an unknown state");
        assert_eq!(all(&[b"\x1b]9;4;x\x07"]), []);
        assert_eq!(all(&[b"\x1b]9;4;3;0\x07\x1b]9;hello\x07"]), [Progress::Indeterminate]);
    }

    #[test]
    fn garbage_and_cut_off_sequences() {
        assert_eq!(all(&[b"\x1b]9;4;3"]), [], "never ended");
        // A new OSC cuts an unfinished one off; a lone ESC aborts it.
        assert_eq!(all(&[b"\x1b]9;4;3\x1b]9;4;0;0\x07"]), [Progress::None]);
        assert_eq!(all(&[b"\x1b]9;4;3\x1bX9;4;0\x07"]), []);
        assert_eq!(all(&[b"\x1b[9;4;3;0\x07"]), [], "a CSI is not an OSC");
        assert_eq!(all(&[&[0xff, 0x1b, 0xff, b']', b'9', b';', 0x80, 0x07]]), []);
        // A long payload is ignored to its end, and what follows is read again.
        let mut long = b"\x1b]9;4;3;".to_vec();
        long.extend(std::iter::repeat_n(b'0', 5000));
        long.extend_from_slice(b"\x07\x1b]9;4;3;0\x07");
        assert_eq!(all(&[&long]), [Progress::Indeterminate]);
    }
}
