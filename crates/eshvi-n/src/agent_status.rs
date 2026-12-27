//! What an agent reports of itself: whether it is running, waiting for the user or idle.
//!
//! For Claude Code the signal is its hooks. Eshvi-n passes `--settings <file>` (written here, in
//! the cache folder, never in the user's own settings); Claude merges that with the user's
//! settings, whose hooks still run. Each hook is a plain `sh` command that writes a state word
//! to the file named by `$ESHVI_AGENT_STATUS`, one file per agent. A watcher on the folder wakes
//! the UI when one is written (`StatusFiles::changed`), and `read` gives the state. One more
//! hook keeps what SessionStart says in a file beside it (`.session`): which conversation the
//! agent is in (`conversation`), for the session to resume.
//!
//! The events are the ones Claude Code 2.1 has (checked against the binary, as `ide.rs` was).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

/// The environment variable that names an agent's status file.
pub const ENV: &str = "ESHVI_AGENT_STATUS";

/// The environment variable that names the program the edit hooks run: this one.
pub const HOOK_ENV: &str = "ESHVI_AGENT_HOOK";

/// What an agent is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgentState {
    /// Working, also while its subagents do.
    Running,
    /// Needs the user: a permission prompt, a question.
    Waiting,
    #[default]
    Idle,
}

impl AgentState {
    /// The word a hook writes.
    fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "running" => Some(Self::Running),
            "waiting" => Some(Self::Waiting),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }

    /// What a tab's tooltip says.
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Waiting => "Waiting for you",
            Self::Idle => "Idle",
        }
    }
}

/// Which hooks write which state: the event, the matcher (what a Notification or a
/// SessionStart is about; none: all), and the word.
const HOOKS: &[(&str, Option<&str>, &str)] = &[
    // A fresh start or resume, not the compaction in the middle of a turn.
    ("SessionStart", Some("startup|resume|clear"), "idle"),
    ("UserPromptSubmit", None, "running"),
    // Tools of subagents fire these too, so a main agent waiting on them stays running.
    ("PreToolUse", None, "running"),
    ("PostToolUse", None, "running"),
    // A subagent is done; the main agent carries on.
    ("SubagentStop", None, "running"),
    ("PermissionRequest", None, "waiting"),
    ("Notification", Some("permission_prompt|elicitation_dialog"), "waiting"),
    ("Notification", Some("idle_prompt"), "idle"),
    ("Stop", None, "idle"),
    ("StopFailure", None, "idle"),
];

/// The hook that says which conversation the agent is in: the event's own JSON, kept beside
/// the status file. On every SessionStart: a start, a resume, `/clear`, a compaction. (It must
/// print nothing: Claude would read that as context.)
const SESSION_HOOK: &str = "cat > \"${ESHVI_AGENT_STATUS%.status}.session\"";

/// The tools whose calls `agent_edits` logs, at every phase.
const EDIT_TOOLS: &str = "Edit|Write|MultiEdit|NotebookEdit|Bash";

/// The tools that move the agent's folder (a worktree), logged after they ran.
const WORKTREE_TOOLS: &str = "EnterWorktree|ExitWorktree";

/// The command of the edit hooks. Nothing happens if the program is gone (an Eshvi-n that was
/// replaced or removed while Claude runs), and the status is always 0: a failing hook shows in
/// Claude. (`-f` too: `-x` alone is true for a folder.)
pub const EDIT_HOOK_COMMAND: &str = "[ -f \"$ESHVI_AGENT_HOOK\" ] && [ -x \"$ESHVI_AGENT_HOOK\" ] && \"$ESHVI_AGENT_HOOK\" --agent-hook; true";

/// The settings file's name. Changed when the hooks change: an older Eshvi-n running beside this
/// one rewrites its own file, not this.
const SETTINGS_FILE: &str = "claude-hooks-2.json";

/// The settings Eshvi-n passes to Claude Code: only hooks.
pub fn hooks_json() -> String {
    let mut hooks = serde_json::Map::new();
    for &(event, matcher, state) in HOOKS {
        let mut entry = serde_json::json!({ "hooks": [{ "type": "command", "command": format!("printf {state} > \"${ENV}\"") }] });
        if let Some(m) = matcher {
            entry["matcher"] = m.into();
        }
        hooks.entry(event).or_insert_with(|| serde_json::json!([])).as_array_mut().unwrap().push(entry);
    }
    let entry = serde_json::json!({ "hooks": [{ "type": "command", "command": SESSION_HOOK }] });
    hooks["SessionStart"].as_array_mut().unwrap().push(entry);
    // After the state hooks: those keep their places.
    for (event, matcher) in [("PreToolUse", EDIT_TOOLS.to_owned()), ("PostToolUse", EDIT_TOOLS.to_owned()), ("PostToolUseFailure", EDIT_TOOLS.to_owned()), ("PostToolUse", WORKTREE_TOOLS.to_owned())] {
        let entry = serde_json::json!({ "matcher": matcher, "hooks": [{ "type": "command", "command": EDIT_HOOK_COMMAND }] });
        hooks.entry(event).or_insert_with(|| serde_json::json!([])).as_array_mut().unwrap().push(entry);
    }
    serde_json::json!({ "hooks": hooks }).to_string()
}

/// Whether `program` is Claude Code: the only agent that has hooks.
pub fn is_claude(program: &str) -> bool {
    Path::new(program).file_name().is_some_and(|n| n == "claude")
}

/// Where the status files and the settings go: `$XDG_CACHE_HOME/eshvi-n/agent`, else `~/.cache/…`.
fn dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("eshvi-n").join("agent")
}

/// The folder of status files, watched.
pub struct StatusFiles {
    dir: PathBuf,
    settings: PathBuf,
    /// Bumped by the watcher when something in the folder changed.
    generation: Arc<AtomicU64>,
    seen: u64,
    /// The files of this window's agents.
    mine: std::collections::HashSet<PathBuf>,
    _watcher: Option<notify::RecommendedWatcher>,
}

impl StatusFiles {
    /// Make the folder, remove what dead instances left in it, write the settings and watch;
    /// `wake` is called when a file changes. `None` when the folder can't be made (the agents
    /// then keep the output rule).
    pub fn new(wake: impl Fn() + Send + 'static) -> Option<Self> {
        Self::in_dir(dir(), wake)
    }

    fn in_dir(dir: PathBuf, wake: impl Fn() + Send + 'static) -> Option<Self> {
        use notify::Watcher;
        std::fs::create_dir_all(&dir).ok()?;
        remove_stale(&dir);
        let settings = dir.join(SETTINGS_FILE);
        let json = hooks_json();
        if std::fs::read_to_string(&settings).ok().as_deref() != Some(&json) {
            // Beside it, then renamed: another instance may be starting Claude with it now.
            crate::state_file::write_atomic(&settings, &json).ok()?;
        }
        let generation = Arc::new(AtomicU64::new(0));
        let bump = generation.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if res.is_ok_and(|e| e.paths.iter().any(|p| p.extension().is_some_and(|x| x == "status" || x == "session" || x == "edits"))) {
                bump.fetch_add(1, Ordering::Relaxed);
                wake();
            }
        })
        .and_then(|mut w| w.watch(&dir, notify::RecursiveMode::NonRecursive).map(|()| w));
        if let Err(e) = &watcher {
            log::warn!("agent status: can't watch {}: {e}", dir.display());
        }
        Some(Self { dir, settings, generation, seen: 0, mine: Default::default(), _watcher: watcher.ok() })
    }

    /// The settings file for `--settings`.
    pub fn settings(&self) -> &Path {
        &self.settings
    }

    /// The file for a new agent: no other window's, of this Eshvi-n or another.
    pub fn new_file(&mut self) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let file = self.dir.join(format!("agent-{}-{n}.status", std::process::id()));
        self.mine.insert(file.clone());
        file
    }

    /// Whether an agent of another window, of this Eshvi-n or another running one, is in
    /// conversation `id`: two Claudes must not write to one.
    pub fn open_elsewhere(&self, id: &str) -> bool {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return false };
        entries.flatten().any(|e| {
            let path = e.path();
            path.extension().is_some_and(|x| x == "session")
                && !self.mine.contains(&path.with_extension("status"))
                && owner(&path).is_some_and(alive)
                && conversation(&path).is_some_and(|c| c.id == id)
        })
    }

    /// Something changed since the last call.
    pub fn changed(&mut self) -> bool {
        let now = self.generation.load(Ordering::Relaxed);
        std::mem::replace(&mut self.seen, now) != now
    }
}

/// What a status file says and when it was written (what tells a new report of the same
/// state from the old one); `None` before the first report.
pub fn read(file: &Path) -> Option<(SystemTime, AgentState)> {
    let stamp = std::fs::metadata(file).ok()?.modified().ok()?;
    let state = AgentState::parse(&std::fs::read_to_string(file).ok()?)?;
    Some((stamp, state))
}

/// A conversation of Claude Code's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    /// What `--resume` takes.
    pub id: String,
    /// Its file, which is there once something was said in it.
    pub transcript: PathBuf,
}

impl Conversation {
    /// `None` for an id that isn't one (it goes on a command line).
    pub fn new(id: &str, transcript: &str) -> Option<Self> {
        let valid = !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        valid.then(|| Self { id: id.to_owned(), transcript: transcript.into() })
    }
}

/// The conversation the agent of status file `file` is in, as its last SessionStart said;
/// `None` before the first (or for a half-written file: its next write is seen too).
pub fn conversation(file: &Path) -> Option<Conversation> {
    let text = std::fs::read_to_string(file.with_extension("session")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    Conversation::new(json["session_id"].as_str()?, json["transcript_path"].as_str()?)
}

/// Remove an agent's files.
pub fn remove(file: &Path) {
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(file.with_extension("session"));
    let _ = std::fs::remove_file(file.with_extension("edits"));
    remove_before(&file.with_extension("before"));
}

/// Remove a folder of before copies: only one named `agent-<pid>-<n>.before`, and a symlink
/// by that name is removed, not followed.
fn remove_before(dir: &Path) {
    let named = dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".before")).and_then(|n| n.strip_prefix("agent-")).is_some_and(|n| {
        let mut parts = n.split('-');
        let digits = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        digits(parts.next()) && digits(parts.next()) && parts.next().is_none()
    });
    if !named {
        return;
    }
    match std::fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() => {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(dir);
        }
        Err(_) => {}
    }
}

/// The Eshvi-n whose agent's file this is (`agent-<pid>-<n>`).
fn owner(file: &Path) -> Option<i32> {
    file.file_name()?.to_str()?.strip_prefix("agent-")?.split('-').next()?.parse().ok()
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// Remove status files of Eshvi-n processes that no longer run (they exit without cleaning up
/// when killed).
fn remove_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if owner(&entry.path()).is_some_and(|pid| !alive(pid)) {
            if entry.path().extension().is_some_and(|x| x == "before") {
                remove_before(&entry.path());
            } else {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hooks_json_has_the_events_and_a_plain_command_per_state() {
        let json: serde_json::Value = serde_json::from_str(&hooks_json()).unwrap();
        let hooks = json["hooks"].as_object().unwrap();
        for event in ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "SubagentStop", "PermissionRequest", "Notification", "Stop", "StopFailure"] {
            assert!(hooks.contains_key(event), "{event}");
        }
        let command = |event: &str, i: usize| hooks[event][i]["hooks"][0]["command"].as_str().unwrap().to_owned();
        assert_eq!(command("UserPromptSubmit", 0), "printf running > \"$ESHVI_AGENT_STATUS\"");
        assert_eq!(command("Stop", 0), "printf idle > \"$ESHVI_AGENT_STATUS\"");
        assert_eq!(command("PermissionRequest", 0), "printf waiting > \"$ESHVI_AGENT_STATUS\"");
        // The notifications: the prompts wait, the idle prompt is idle.
        assert_eq!(hooks["Notification"].as_array().unwrap().len(), 2);
        assert_eq!(hooks["Notification"][0]["matcher"], "permission_prompt|elicitation_dialog");
        assert!(command("Notification", 0).contains("waiting"));
        assert_eq!(hooks["Notification"][1]["matcher"], "idle_prompt");
        assert!(command("Notification", 1).contains("idle"));
        // Tools of every kind: no matcher.
        assert!(hooks["PreToolUse"][0].get("matcher").is_none());
        // The conversation is kept on every SessionStart, a compaction's too.
        assert!(hooks["SessionStart"][1].get("matcher").is_none());
        assert_eq!(command("SessionStart", 1), SESSION_HOOK);
        // Every other command is a type "command" and writes a known word.
        for entries in hooks.values() {
            for e in entries.as_array().unwrap() {
                assert_eq!(e["hooks"][0]["type"], "command");
                let c = e["hooks"][0]["command"].as_str().unwrap();
                if c == SESSION_HOOK || c == EDIT_HOOK_COMMAND {
                    continue;
                }
                assert!(["running", "waiting", "idle"].iter().any(|w| c.starts_with(&format!("printf {w} > "))), "{c}");
            }
        }
    }

    #[test]
    fn the_edit_hooks_follow_the_state_hooks_for_the_edit_tools() {
        let json: serde_json::Value = serde_json::from_str(&hooks_json()).unwrap();
        let hooks = json["hooks"].as_object().unwrap();
        let edit_entries = |event: &str| -> Vec<(String, String)> {
            hooks[event].as_array().unwrap().iter().filter(|e| e["hooks"][0]["command"] == EDIT_HOOK_COMMAND).map(|e| (e["matcher"].as_str().unwrap().to_owned(), e["hooks"][0]["type"].as_str().unwrap().to_owned())).collect()
        };
        let tools = "Edit|Write|MultiEdit|NotebookEdit|Bash".to_owned();
        assert_eq!(edit_entries("PreToolUse"), [(tools.clone(), "command".to_owned())]);
        assert_eq!(edit_entries("PostToolUse"), [(tools.clone(), "command".to_owned()), ("EnterWorktree|ExitWorktree".to_owned(), "command".to_owned())]);
        assert_eq!(edit_entries("PostToolUseFailure"), [(tools, "command".to_owned())]);
        // The state hooks keep their places, first.
        assert_eq!(hooks["PreToolUse"][0]["hooks"][0]["command"], "printf running > \"$ESHVI_AGENT_STATUS\"");
        assert!(hooks["PreToolUse"][0].get("matcher").is_none());
        assert!(!hooks.contains_key("PostToolUseFailure") || hooks["PostToolUseFailure"].as_array().unwrap().len() == 1);
        assert!(EDIT_HOOK_COMMAND.contains(HOOK_ENV) && EDIT_HOOK_COMMAND.contains("--agent-hook"));
    }

    #[test]
    fn the_settings_have_their_own_file_name() {
        let dir = std::env::temp_dir().join(format!("eshvi-status-settings-{}", std::process::id()));
        let files = StatusFiles::in_dir(dir.clone(), || {}).unwrap();
        assert_eq!(files.settings().file_name().unwrap(), "claude-hooks-2.json");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn removing_an_agent_takes_its_edit_log_and_before_copies() {
        let dir = std::env::temp_dir().join(format!("eshvi-status-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("agent-77-1.status");
        let other = dir.join("agent-77-2.status");
        for f in [&file, &other] {
            std::fs::write(f, "idle").unwrap();
            std::fs::write(f.with_extension("edits"), "{}\n").unwrap();
            std::fs::create_dir_all(f.with_extension("before")).unwrap();
            std::fs::write(f.with_extension("before").join("toolu_1"), "x").unwrap();
        }
        remove(&file);
        assert!(!file.exists() && !file.with_extension("edits").exists() && !file.with_extension("before").exists());
        assert!(other.exists() && other.with_extension("edits").exists() && other.with_extension("before").join("toolu_1").exists());
        // Only names of the form `agent-<pid>-<n>.before`.
        for name in ["notes.before", "agent-x-1.before", "agent-1.before", "agent-1-2-3.before", "agent--1.before"] {
            let odd = dir.join(name);
            std::fs::create_dir_all(&odd).unwrap();
            remove_before(&odd);
            assert!(odd.exists(), "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_symlink_named_like_a_before_folder_is_not_followed() {
        let dir = std::env::temp_dir().join(format!("eshvi-status-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let precious = dir.join("precious");
        std::fs::create_dir_all(&precious).unwrap();
        std::fs::write(precious.join("keep"), "x").unwrap();
        let file = dir.join("agent-77-1.status");
        std::os::unix::fs::symlink(&precious, file.with_extension("before")).unwrap();
        remove(&file);
        assert!(precious.join("keep").exists(), "the target is left alone");
        // The same for the files of a dead instance.
        let dead = dir.join("agent-4194303-1.before");
        std::os::unix::fs::symlink(&precious, &dead).unwrap();
        remove_stale(&dir);
        assert!(precious.join("keep").exists());
        assert!(dead.symlink_metadata().is_err(), "the link itself goes");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_edit_files_and_before_folders_of_dead_instances_go() {
        let dir = std::env::temp_dir().join(format!("eshvi-status-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("agent-4194303-1.before")).unwrap();
        std::fs::write(dir.join("agent-4194303-1.before").join("toolu_1"), "x").unwrap();
        std::fs::write(dir.join("agent-4194303-1.edits"), "{}\n").unwrap();
        // A live one's (this process) stays.
        let mine = dir.join(format!("agent-{}-1.before", std::process::id()));
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(dir.join(format!("agent-{}-1.edits", std::process::id())), "{}\n").unwrap();
        remove_stale(&dir);
        assert!(!dir.join("agent-4194303-1.before").exists() && !dir.join("agent-4194303-1.edits").exists());
        assert!(mine.exists() && dir.join(format!("agent-{}-1.edits", std::process::id())).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_session_hook_keeps_the_conversation_beside_the_status_file() {
        let dir = std::env::temp_dir().join(format!("eshvi-n status session {}", std::process::id()));
        let mut files = StatusFiles::in_dir(dir.clone(), || {}).unwrap();
        let file = files.new_file();
        assert_eq!(conversation(&file), None);
        // The hook as Claude Code runs it: by `sh`, with the event on its input.
        let hook = |json: &str| {
            use std::io::Write;
            let mut sh = std::process::Command::new("/bin/sh")
                .args(["-c", SESSION_HOOK])
                .env(ENV, &file)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            sh.stdin.take().unwrap().write_all(json.as_bytes()).unwrap();
            let out = sh.wait_with_output().unwrap();
            assert!(out.status.success() && out.stdout.is_empty());
        };
        hook(r#"{"session_id":"60c65eb4-a6b2","transcript_path":"/t/60c65eb4-a6b2.jsonl","cwd":"/p","hook_event_name":"SessionStart","source":"startup"}"#);
        let first = Conversation { id: "60c65eb4-a6b2".into(), transcript: "/t/60c65eb4-a6b2.jsonl".into() };
        assert_eq!(conversation(&file), Some(first));
        // `/clear` starts another.
        hook(r#"{"session_id":"265b1b13","transcript_path":"/t/265b1b13.jsonl","source":"clear"}"#);
        assert_eq!(conversation(&file).unwrap().id, "265b1b13");
        // Half-written, or an id that could be an option: none.
        hook(r#"{"session_id":"265b"#);
        assert_eq!(conversation(&file), None);
        hook(r#"{"session_id":"--dangerous","transcript_path":"/t/x"}"#);
        assert_eq!(conversation(&file), None);
        remove(&file);
        assert!(!file.with_extension("session").exists());
        // Another running Eshvi-n's agent (this test's parent stands in for it) is in one.
        let other = dir.join(format!("agent-{}-1.session", std::os::unix::process::parent_id()));
        std::fs::write(&other, r#"{"session_id":"abc","transcript_path":"/t/abc.jsonl"}"#).unwrap();
        assert!(files.open_elsewhere("abc") && !files.open_elsewhere("abd"));
        // Another window's of this Eshvi-n too; this window's own don't count, nor those of an
        // Eshvi-n that is gone.
        let mut window = StatusFiles::in_dir(dir.clone(), || {}).unwrap();
        let (theirs, mine) = (window.new_file(), files.new_file());
        assert_ne!(theirs, mine);
        std::fs::rename(&other, theirs.with_extension("session")).unwrap();
        assert!(files.open_elsewhere("abc") && !window.open_elsewhere("abc"));
        std::fs::rename(theirs.with_extension("session"), mine.with_extension("session")).unwrap();
        assert!(!files.open_elsewhere("abc"));
        std::fs::remove_file(mine.with_extension("session")).unwrap();
        std::fs::write(dir.join("agent-4194303-1.session"), r#"{"session_id":"abc","transcript_path":"/t/abc.jsonl"}"#).unwrap();
        assert!(!files.open_elsewhere("abc"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_claude_has_hooks() {
        assert!(is_claude("claude"));
        assert!(is_claude("/Users/me/.local/bin/claude"));
        assert!(!is_claude("codex"));
        assert!(!is_claude("claude-code-acp"));
        assert!(!is_claude(""));
    }

    #[test]
    fn a_status_file_is_read_as_the_state_it_says() {
        let dir = std::env::temp_dir().join(format!("eshvi-status-{}", std::process::id()));
        let mut files = StatusFiles::in_dir(dir.clone(), || {}).unwrap();
        let file = files.new_file();
        assert_eq!(read(&file), None, "nothing reported yet");
        std::fs::write(&file, "waiting").unwrap();
        assert_eq!(read(&file).map(|r| r.1), Some(AgentState::Waiting));
        std::fs::write(&file, "running\n").unwrap();
        assert_eq!(read(&file).map(|r| r.1), Some(AgentState::Running));
        // Half-written or unknown: no report.
        std::fs::write(&file, "").unwrap();
        assert_eq!(read(&file), None);
        std::fs::write(&file, "dancing").unwrap();
        assert_eq!(read(&file), None);
        // The settings are the hooks.
        assert_eq!(std::fs::read_to_string(files.settings()).unwrap(), hooks_json());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_write_wakes_the_ui_once_and_files_of_dead_instances_go() {
        let dir = std::env::temp_dir().join(format!("eshvi-status-watch-{}", std::process::id()));
        // A file of a process that doesn't exist (pid 2^22 - 1 is past the usual maximum on macOS).
        std::fs::create_dir_all(&dir).unwrap();
        let dead = dir.join("agent-4194303-1.status");
        std::fs::write(&dead, "running").unwrap();
        let woke = Arc::new(AtomicU64::new(0));
        let w = woke.clone();
        let mut files = StatusFiles::in_dir(dir.clone(), move || {
            w.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
        assert!(!dead.exists());
        assert!(!files.changed());
        std::fs::write(files.new_file(), "running").unwrap();
        for _ in 0..100 {
            if woke.load(Ordering::Relaxed) > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(woke.load(Ordering::Relaxed) > 0, "the watcher woke the UI");
        assert!(files.changed());
        assert!(!files.changed());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
