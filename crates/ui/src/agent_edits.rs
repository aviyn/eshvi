//! Which files an agent's tools change, from Claude Code's hooks.
//!
//! Eshvi-n's own binary is the hook (`eshvi-n --agent-hook`, see `agent_status::EDIT_HOOK_COMMAND`):
//! it reads the hook's JSON from stdin and appends one line to `<agent>.edits`, beside the
//! agent's status file. Before an edit tool runs, the file as it is goes to
//! `<agent>.before/<id>`. `EditLog` reads the lines back. What changed is for a comparison with
//! git to say; this only says who touched which file, where, and when.
//!
//! The hook must never disturb Claude Code: it prints nothing, never panics and exits 0.

use std::io::{Read, Seek, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// The most of a hook's input that is read: a Write of a huge file carries all of it.
const MAX_INPUT: u64 = 16 << 20;
/// The largest file that gets a before copy.
const MAX_BEFORE: u64 = 10 << 20;

/// When in a tool's life the hook ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Before it runs.
    Pre,
    /// After it succeeded.
    Post,
    /// After it failed.
    Fail,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
            Self::Fail => "fail",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        match word {
            "pre" => Some(Self::Pre),
            "post" => Some(Self::Post),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }

    /// From Claude Code's `hook_event_name`.
    fn from_event(name: &str) -> Option<Self> {
        match name {
            "PreToolUse" => Some(Self::Pre),
            "PostToolUse" => Some(Self::Post),
            "PostToolUseFailure" => Some(Self::Fail),
            _ => None,
        }
    }
}

/// The tools that are logged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Edit,
    Write,
    MultiEdit,
    NotebookEdit,
    Bash,
    EnterWorktree,
    ExitWorktree,
}

impl Tool {
    /// The tool's name in Claude Code.
    fn name(self) -> &'static str {
        match self {
            Self::Edit => "Edit",
            Self::Write => "Write",
            Self::MultiEdit => "MultiEdit",
            Self::NotebookEdit => "NotebookEdit",
            Self::Bash => "Bash",
            Self::EnterWorktree => "EnterWorktree",
            Self::ExitWorktree => "ExitWorktree",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Edit, Self::Write, Self::MultiEdit, Self::NotebookEdit, Self::Bash, Self::EnterWorktree, Self::ExitWorktree].into_iter().find(|t| t.name() == name)
    }

    /// Whether it writes one named file (these get a before copy).
    pub fn is_edit(self) -> bool {
        matches!(self, Self::Edit | Self::Write | Self::MultiEdit | Self::NotebookEdit)
    }
}

/// What became of a file's before copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Before {
    /// It is at `EditLog::before_path`.
    Copy,
    /// There was no file.
    Absent,
    /// Over 10 MB, not a plain file, or the copy failed.
    Skipped,
}

impl Before {
    fn word(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Absent => "absent",
            Self::Skipped => "skipped",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        match word {
            "copy" => Some(Self::Copy),
            "absent" => Some(Self::Absent),
            "skipped" => Some(Self::Skipped),
            _ => None,
        }
    }
}

/// One line of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditEvent {
    /// Milliseconds since the epoch.
    pub time: u64,
    pub phase: Phase,
    pub tool: Tool,
    /// The tool call's id: pairs a Pre with its Post.
    pub id: String,
    /// The agent's working folder at the time (a worktree's, from EnterWorktree on).
    pub cwd: PathBuf,
    /// The file an edit tool writes, absolute when `cwd` was known.
    pub path: Option<PathBuf>,
    /// On the Pre of an edit tool.
    pub before: Option<Before>,
    /// On the Pre of an edit tool: the file's modification time then (milliseconds since the
    /// epoch), taken before its copy; none when there was no file.
    pub mtime: Option<u64>,
}

/// Whether `id` can be a file name.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The log of the agent whose status file is `status`.
fn edits_file(status: &Path) -> PathBuf {
    status.with_extension("edits")
}

/// The folder of before copies of the agent whose status file is `status`.
fn before_dir(status: &Path) -> PathBuf {
    status.with_extension("before")
}

/// The hook program: read the event from stdin and log it. Always returns, silently; the caller
/// exits 0.
pub fn hook_main() {
    // A panic would print to stderr, which Claude Code shows.
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(|| {
        let Some(status) = std::env::var_os(crate::agent_status::ENV).filter(|v| !v.is_empty()) else { return };
        let mut input = Vec::new();
        if std::io::stdin().lock().take(MAX_INPUT + 1).read_to_end(&mut input).is_err() || input.len() as u64 > MAX_INPUT {
            return;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        record(&input, Path::new(&status), now);
    });
}

/// Log the hook event `input` (JSON) for the agent of status file `status`; `now` is in
/// milliseconds. Anything that isn't a logged event, or can't be logged, is dropped.
pub fn record(input: &[u8], status: &Path, now: u64) {
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(input) else { return };
    let Some(phase) = json["hook_event_name"].as_str().and_then(Phase::from_event) else { return };
    let Some(tool) = json["tool_name"].as_str().and_then(Tool::parse) else { return };
    let id = json["tool_use_id"].as_str().unwrap_or("");
    let cwd = json["cwd"].as_str().filter(|c| Path::new(c).is_absolute());
    let input = &json["tool_input"];
    let path = if tool.is_edit() { input["file_path"].as_str().or_else(|| input["notebook_path"].as_str()).filter(|p| !p.is_empty()) } else { None };
    let path = path.and_then(|p| match (Path::new(p).is_absolute(), cwd) {
        (true, _) => Some(PathBuf::from(p)),
        (false, Some(cwd)) => Some(Path::new(cwd).join(p)),
        (false, None) => None,
    });
    // (The modification time first: the copy must be of what that time says.)
    let mtime = match (&path, phase) {
        (Some(path), Phase::Pre) if tool.is_edit() => std::fs::metadata(path).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64),
        _ => None,
    };
    let before = match (&path, phase) {
        (Some(path), Phase::Pre) if tool.is_edit() => Some(copy_before(path, status, id)),
        _ => None,
    };
    let mut line = serde_json::json!({ "t": now, "phase": phase.word(), "tool": tool.name(), "id": id, "cwd": cwd.unwrap_or("") });
    if let Some(path) = &path {
        line["path"] = path.to_string_lossy().into();
    }
    if let Some(before) = before {
        line["before"] = before.word().into();
    }
    if let Some(mtime) = mtime {
        line["m"] = mtime.into();
    }
    let mut text = line.to_string();
    text.push('\n');
    // One `write` on an append-only file: agents' hooks in parallel don't mix their lines.
    let _ = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(edits_file(status)).and_then(|mut f| f.write_all(text.as_bytes()));
}

/// Keep `path` as it is now in the agent's before folder, under `id`.
fn copy_before(path: &Path, status: &Path, id: &str) -> Before {
    use std::os::unix::fs::MetadataExt;
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Before::Absent,
        Err(_) => return Before::Skipped,
    };
    if !meta.is_file() || meta.size() > MAX_BEFORE || !safe_id(id) {
        return Before::Skipped;
    }
    let dir = before_dir(status);
    let made = match std::fs::symlink_metadata(&dir) {
        Ok(m) => m.is_dir(),
        Err(_) => std::fs::DirBuilder::new().mode(0o700).create(&dir).is_ok(),
    };
    if !made {
        return Before::Skipped;
    }
    let copy = dir.join(id);
    // (Not blocking on a pipe that was swapped in since the check above.)
    let Ok(source) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) else { return Before::Skipped };
    let mut bytes = Vec::new();
    if source.take(MAX_BEFORE + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_BEFORE {
        return Before::Skipped;
    }
    let written = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&copy).and_then(|mut f| f.write_all(&bytes));
    if written.is_err() {
        let _ = std::fs::remove_file(&copy);
        return Before::Skipped;
    }
    Before::Copy
}

/// An agent's log, read as it grows.
pub struct EditLog {
    status: PathBuf,
    /// Bytes of the log that were read, up to the end of the last whole line.
    offset: u64,
}

impl EditLog {
    /// The log of the agent whose status file is `status`, from its start.
    pub fn new(status: &Path) -> Self {
        Self { status: status.to_owned(), offset: 0 }
    }

    /// The events appended since the last call, in order. A last line that is still being
    /// written waits for the next call; lines that don't parse are skipped.
    pub fn read_new(&mut self) -> Vec<EditEvent> {
        let Ok(mut file) = std::fs::File::open(edits_file(&self.status)) else { return Vec::new() };
        let len = file.metadata().map_or(0, |m| m.len());
        if len < self.offset {
            // Replaced by a shorter file: from its start.
            self.offset = 0;
        }
        let mut bytes = Vec::new();
        if file.seek(std::io::SeekFrom::Start(self.offset)).is_err() || file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else { return Vec::new() };
        self.offset += end as u64 + 1;
        bytes[..end].split(|&b| b == b'\n').filter_map(parse_line).collect()
    }

    /// Where the before copy of tool call `id` is, if the id can name one. It is there when an
    /// event said `Before::Copy`.
    pub fn before_path(&self, id: &str) -> Option<PathBuf> {
        safe_id(id).then(|| before_dir(&self.status).join(id))
    }

    /// Remove the before copy of tool call `id`, once it has been used.
    pub fn remove_before(&self, id: &str) {
        if let Some(path) = self.before_path(id) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn parse_line(line: &[u8]) -> Option<EditEvent> {
    let json: serde_json::Value = serde_json::from_slice(line).ok()?;
    Some(EditEvent {
        time: json["t"].as_u64()?,
        phase: Phase::parse(json["phase"].as_str()?)?,
        tool: Tool::parse(json["tool"].as_str()?)?,
        id: json["id"].as_str()?.to_owned(),
        cwd: json["cwd"].as_str()?.into(),
        path: json["path"].as_str().map(PathBuf::from),
        before: json["before"].as_str().and_then(Before::parse),
        mtime: json["m"].as_u64(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eshvi-edits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn event(phase: &str, tool: &str, id: &str, cwd: &str, input: serde_json::Value) -> Vec<u8> {
        let name = match phase {
            "pre" => "PreToolUse",
            "post" => "PostToolUse",
            _ => "PostToolUseFailure",
        };
        serde_json::json!({ "session_id": "s1", "cwd": cwd, "hook_event_name": name, "tool_name": tool, "tool_use_id": id, "tool_input": input }).to_string().into_bytes()
    }

    #[test]
    fn each_phase_and_tool_is_logged() {
        let dir = folder("phases");
        let status = dir.join("agent-1-1.status");
        let mut log = EditLog::new(&status);
        let file = dir.join("a.txt");
        std::fs::write(&file, "old").unwrap();
        let path = file.to_str().unwrap();
        let cwd = dir.to_str().unwrap();
        record(&event("pre", "Edit", "toolu_01", cwd, serde_json::json!({ "file_path": path })), &status, 10);
        record(&event("post", "Edit", "toolu_01", cwd, serde_json::json!({ "file_path": path })), &status, 11);
        record(&event("fail", "Write", "toolu_02", cwd, serde_json::json!({ "file_path": path })), &status, 12);
        record(&event("pre", "MultiEdit", "toolu_03", cwd, serde_json::json!({ "file_path": path })), &status, 13);
        record(&event("pre", "NotebookEdit", "toolu_04", cwd, serde_json::json!({ "notebook_path": path })), &status, 14);
        record(&event("pre", "Bash", "toolu_05", cwd, serde_json::json!({ "command": "ls" })), &status, 15);
        record(&event("post", "EnterWorktree", "toolu_06", cwd, serde_json::json!({ "name": "w" })), &status, 16);
        record(&event("post", "ExitWorktree", "toolu_07", cwd, serde_json::json!({})), &status, 17);
        // Not logged: another tool, another event, no event.
        record(&event("pre", "Read", "toolu_08", cwd, serde_json::json!({ "file_path": path })), &status, 18);
        record(br#"{"hook_event_name":"Stop","tool_name":"Edit","cwd":"/p"}"#, &status, 19);
        record(br#"{"tool_name":"Edit"}"#, &status, 20);
        let events = log.read_new();
        let got: Vec<_> = events.iter().map(|e| (e.time, e.phase, e.tool, e.id.as_str(), e.path.is_some(), e.before)).collect();
        assert_eq!(
            got,
            [
                (10, Phase::Pre, Tool::Edit, "toolu_01", true, Some(Before::Copy)),
                (11, Phase::Post, Tool::Edit, "toolu_01", true, None),
                (12, Phase::Fail, Tool::Write, "toolu_02", true, None),
                (13, Phase::Pre, Tool::MultiEdit, "toolu_03", true, Some(Before::Copy)),
                (14, Phase::Pre, Tool::NotebookEdit, "toolu_04", true, Some(Before::Copy)),
                (15, Phase::Pre, Tool::Bash, "toolu_05", false, None),
                (16, Phase::Post, Tool::EnterWorktree, "toolu_06", false, None),
                (17, Phase::Post, Tool::ExitWorktree, "toolu_07", false, None),
            ]
        );
        assert_eq!(events[0].path.as_deref(), Some(file.as_path()));
        assert_eq!(events[0].cwd, dir);
        assert!(log.read_new().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_relative_path_is_from_the_cwd() {
        let dir = folder("relative");
        let status = dir.join("agent-1-1.status");
        let cwd = dir.to_str().unwrap();
        record(&event("post", "Edit", "t1", cwd, serde_json::json!({ "file_path": "src/a.rs" })), &status, 1);
        // No cwd to resolve it against: no path.
        record(&event("post", "Edit", "t2", "", serde_json::json!({ "file_path": "src/a.rs" })), &status, 2);
        let events = EditLog::new(&status).read_new();
        assert_eq!(events[0].path, Some(dir.join("src/a.rs")));
        assert_eq!(events[1].path, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pre_logs_the_modification_time_the_file_had() {
        let dir = folder("mtime");
        let status = dir.join("agent-1-1.status");
        let cwd = dir.to_str().unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let want = std::fs::metadata(&file).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        record(&event("pre", "Edit", "m1", cwd, serde_json::json!({ "file_path": file })), &status, 1);
        record(&event("pre", "Edit", "m2", cwd, serde_json::json!({ "file_path": dir.join("nope") })), &status, 2);
        record(&event("post", "Edit", "m1", cwd, serde_json::json!({ "file_path": file })), &status, 3);
        let events = EditLog::new(&status).read_new();
        assert_eq!(events.iter().map(|e| e.mtime).collect::<Vec<_>>(), [Some(want), None, None]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_before_copy_is_made_absent_or_skipped() {
        let dir = folder("before");
        let status = dir.join("agent-1-1.status");
        let cwd = dir.to_str().unwrap();
        let log = EditLog::new(&status);
        let pre = |id: &str, path: &Path| record(&event("pre", "Edit", id, cwd, serde_json::json!({ "file_path": path })), &status, 1);
        // A file: copied, with its bytes (not UTF-8 too), privately.
        let file = dir.join("a.bin");
        std::fs::write(&file, [0xff, 0xfe, b'x']).unwrap();
        pre("copy_1", &file);
        assert_eq!(std::fs::read(log.before_path("copy_1").unwrap()).unwrap(), [0xff, 0xfe, b'x']);
        // No file: absent, and no copy.
        pre("absent-1", &dir.join("nope"));
        assert!(!log.before_path("absent-1").unwrap().exists());
        // Over 10 MB, a folder: skipped.
        let big = dir.join("big");
        std::fs::File::create(&big).unwrap().set_len(MAX_BEFORE + 1).unwrap();
        pre("big", &big);
        pre("folder", &dir);
        assert!(!log.before_path("big").unwrap().exists() && !log.before_path("folder").unwrap().exists());
        // Exactly 10 MB is kept.
        let edge = dir.join("edge");
        std::fs::File::create(&edge).unwrap().set_len(MAX_BEFORE).unwrap();
        pre("edge", &edge);
        assert!(log.before_path("edge").unwrap().exists());
        // An id that can't be a file name: skipped, and the log line says so.
        pre("../evil", &file);
        pre("a/b", &file);
        pre("", &file);
        assert!(log.before_path("../evil").is_none() && log.before_path("a/b").is_none() && log.before_path("").is_none());
        assert!(!dir.join("agent-1-1.evil").exists() && !dir.join("evil").exists());
        let events = EditLog::new(&status).read_new();
        let befores: Vec<_> = events.iter().map(|e| e.before).collect();
        use Before::*;
        assert_eq!(befores, [Some(Copy), Some(Absent), Some(Skipped), Some(Skipped), Some(Copy), Some(Skipped), Some(Skipped), Some(Skipped)]);
        // Private files and folder.
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(dir.join("agent-1-1.edits")), 0o600);
        assert_eq!(mode(dir.join("agent-1-1.before")), 0o700);
        assert_eq!(mode(log.before_path("copy_1").unwrap()), 0o600);
        // A repeated id replaces its copy; `remove_before` takes it away.
        std::fs::write(&file, "newer").unwrap();
        pre("copy_1", &file);
        assert_eq!(std::fs::read(log.before_path("copy_1").unwrap()).unwrap(), b"newer");
        log.remove_before("copy_1");
        assert!(!log.before_path("copy_1").unwrap().exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bad_input_is_dropped() {
        let dir = folder("bad");
        let status = dir.join("agent-1-1.status");
        record(b"", &status, 1);
        record(b"{not json", &status, 1);
        record(&[0xff, 0xfe, 0x00], &status, 1);
        record(b"[]", &status, 1);
        record(br#"{"hook_event_name":5,"tool_name":null,"tool_input":7}"#, &status, 1);
        record(br#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_use_id":3,"tool_input":{"file_path":4}}"#, &status, 1);
        // The folder of the log isn't there: nothing happens.
        record(&event("post", "Bash", "t", "/", serde_json::json!({})), &dir.join("no/such/agent-1-1.status"), 1);
        // The odd ones that are events still give a line, without a path.
        let events = EditLog::new(&status).read_new();
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].id.as_str(), events[0].path.clone(), events[0].before), ("", None, None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_reader_reads_on_from_where_it_was_and_keeps_a_half_line() {
        let dir = folder("reader");
        let status = dir.join("agent-1-1.status");
        let mut log = EditLog::new(&status);
        assert!(log.read_new().is_empty(), "no file yet");
        let line = |id: &str| format!("{{\"t\":1,\"phase\":\"post\",\"tool\":\"Bash\",\"id\":\"{id}\",\"cwd\":\"/p\"}}\n");
        let edits = dir.join("agent-1-1.edits");
        let append = |bytes: &[u8]| std::fs::OpenOptions::new().append(true).create(true).open(&edits).unwrap().write_all(bytes).unwrap();
        append(line("a").as_bytes());
        let first = log.read_new();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0], EditEvent { time: 1, phase: Phase::Post, tool: Tool::Bash, id: "a".into(), cwd: "/p".into(), path: None, before: None, mtime: None });
        // A half line waits, even when it ends inside a multi-byte character.
        let b = line("b\u{e9}");
        let cut = b.find('\u{e9}').unwrap() + 1;
        append(&b.as_bytes()[..cut]);
        assert!(log.read_new().is_empty());
        append(&b.as_bytes()[cut..]);
        append(b"not json\n\xff\xfe\n{\"t\":1}\n");
        append(line("c").as_bytes());
        let ids: Vec<_> = log.read_new().into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["b\u{e9}", "c"]);
        assert!(log.read_new().is_empty());
        // A log that was replaced by a shorter one is read from its start.
        std::fs::write(&edits, line("d")).unwrap();
        assert_eq!(log.read_new().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn appends_in_parallel_keep_their_lines_whole() {
        let dir = folder("parallel");
        let status = dir.join("agent-1-1.status");
        let cwd = dir.to_str().unwrap().to_owned();
        // Long lines (a long path), so a mixed write would show.
        let path = format!("{cwd}/{}", "p".repeat(3000));
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let (status, cwd, path) = (status.clone(), cwd.clone(), path.clone());
                std::thread::spawn(move || {
                    for i in 0..50 {
                        record(&event("post", "Edit", &format!("t{t}_{i}"), &cwd, serde_json::json!({ "file_path": path })), &status, 1);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let text = std::fs::read(dir.join("agent-1-1.edits")).unwrap();
        assert_eq!(text.split(|&b| b == b'\n').filter(|l| !l.is_empty()).count(), 400);
        let events = EditLog::new(&status).read_new();
        assert_eq!(events.len(), 400, "every line parses");
        let mut ids: Vec<_> = events.into_iter().map(|e| e.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 400);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_hook_command_does_nothing_without_the_program() {
        let command = crate::agent_status::EDIT_HOOK_COMMAND;
        let run = |program: Option<&str>| {
            let mut sh = std::process::Command::new("/bin/sh");
            sh.args(["-c", command]).env_remove(crate::agent_status::HOOK_ENV).stdin(std::process::Stdio::null());
            if let Some(p) = program {
                sh.env(crate::agent_status::HOOK_ENV, p);
            }
            let out = sh.output().unwrap();
            assert!(out.status.success(), "{program:?}");
            assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{program:?}");
        };
        run(None);
        run(Some(""));
        run(Some("/no/such/program"));
        // A folder isn't executable as a program either.
        run(Some(std::env::temp_dir().to_str().unwrap()));
    }

    #[test]
    fn the_hook_command_runs_the_program_with_the_flag_and_succeeds_whatever_it_does() {
        let dir = folder("command");
        let script = dir.join("hook.sh");
        std::fs::write(&script, "#!/bin/sh\necho \"$1\" > \"$(dirname \"$0\")/args\"\nexit 3\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = std::process::Command::new("/bin/sh").args(["-c", crate::agent_status::EDIT_HOOK_COMMAND]).env(crate::agent_status::HOOK_ENV, &script).output().unwrap();
        assert!(out.status.success());
        assert_eq!(std::fs::read_to_string(dir.join("args")).unwrap().trim(), "--agent-hook");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
