//! One app however it is started: a second start hands what it was asked for to the one that
//! runs, which opens the window, and waits until that window closes (`EDITOR=eshvi`).
//!
//! The first one holds a lock in a folder of the app's (`dir`) and listens on a socket beside it. Both are
//! named by the program file and the folders it uses (`identity`), so another build, or one with
//! another config, has its own. Talk is a line of JSON one way and a word a line the other (below).
//!
//! From a terminal it is never the first itself, which would end with the terminal, and would have
//! `git commit` wait for every window: it starts the app (`--app`, in a session of its own)
//! if none runs, and is a second one to it.
//!
//! From a terminal in one of the app's windows (`WINDOW`) files open in that window, and `closed`
//! is once their tabs are.
//!
//! - `opening`: the window is about to open. Before that the caller may give up (then nothing
//!   opens, as this can't be sent); after that it waits as long as it takes.
//! - `shown`: nothing to wait for (the folder was open: its window came forward).
//! - `closed`: the window is gone. The connection ending without it: the app is.
//! - `refused`: no.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::open_windows::No;
use crate::Request;

/// What a second start asks for.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Message<R> {
    pub request: R,
    /// Started without a folder or a file, and not from a terminal (the Finder): only show the app.
    pub only_show: bool,
    /// The window whose terminal it was started in.
    #[serde(default)]
    pub window: Option<No>,
}

/// What says to a program in a terminal which window that is in.
pub const WINDOW: &str = "ESHVI_WINDOW";

/// Its value, for window `no` of the app `name`.
pub fn window_env(name: &str, no: No) -> String {
    format!("{name}:{no}")
}

/// The window that `env` is of, if that is this app's.
pub fn window_of(env: &str, name: &str) -> Option<No> {
    env.strip_prefix(name)?.strip_prefix(':')?.parse().ok()
}

/// Whether someone typed this start at a shell's prompt: that gives each its own group of
/// processes. (One that git or a script starts is in theirs.)
pub fn typed() -> bool {
    use std::io::IsTerminal;
    #[cfg(unix)]
    // SAFETY: both only return a number.
    let own = unsafe { libc::getpgrp() == libc::getpid() };
    #[cfg(not(unix))]
    let own = false;
    own && std::io::stderr().is_terminal()
}

/// A start that waits for several things: it hears that they are over when the last of these
/// is gone.
#[derive(Clone)]
pub struct Caller(Rc<Ticket>);

impl Caller {
    pub fn new(ticket: Ticket) -> Self {
        Self(Rc::new(ticket))
    }
}

impl PartialEq for Caller {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Caller")
    }
}

/// Something asked for from outside the windows.
pub enum Asked<R> {
    /// By a second start.
    Joined(Message<R>, Ticket),
    /// By macOS: folders and files dropped on the icon, or opened with the app.
    Paths(Vec<PathBuf>),
    /// The Dock menu's New Window.
    NewWindow,
}

type Wake = Box<dyn Fn() + Send>;

/// And how to wake that.
type Waiting<R> = (Vec<Asked<R>>, Option<Wake>);

/// Where what is asked for waits for the event loop.
pub struct Door<R>(Arc<Mutex<Waiting<R>>>);

impl<R> Default for Door<R> {
    fn default() -> Self {
        Self(Arc::new(Mutex::new((Vec::new(), None))))
    }
}

impl<R> Clone for Door<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R> Door<R> {
    pub fn ask(&self, asked: Asked<R>) {
        let mut inner = self.0.lock().unwrap_or_else(|e| e.into_inner());
        inner.0.push(asked);
        if let Some(wake) = &inner.1 {
            wake();
        }
    }

    pub fn take(&self) -> Vec<Asked<R>> {
        std::mem::take(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()).0)
    }

    /// Whether something is asked for within `limit`.
    pub fn wait(&self, limit: Duration) -> bool {
        let started = Instant::now();
        while self.0.lock().unwrap_or_else(|e| e.into_inner()).0.is_empty() {
            if started.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    /// How to wake the event loop, once there is one.
    pub fn set_wake(&self, wake: Wake) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).1 = Some(wake);
    }
}

/// The argument that makes it the app for a start from a terminal: it has no window of its own,
/// only those asked for.
pub const APP: &str = "--app";

/// What became of joining.
pub enum Joined {
    /// The one that runs did it; exit with this status.
    Done(i32),
    /// This is the one that runs (and listens, while this is kept), or is on its own (`None`).
    Own(Option<Listener>),
}

/// Says which app this is: the program file, as it is now, and the folders that it uses.
pub fn identity(folders: impl std::hash::Hash) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let meta = exe.metadata().ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (exe, meta.len(), meta.modified().ok()?, folders).hash(&mut h);
    Some(format!("{:016x}", h.finish()))
}

#[cfg(unix)]
pub use unix::{join, serve, start_app, through_app, Listener, Ticket};

#[cfg(unix)]
mod unix {
    use super::*;
    use std::fs::File;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    /// How long the running app may take to say that it opens the window. (A menu that is open
    /// there holds it up.)
    const PATIENCE: Duration = Duration::from_secs(10);
    /// How long it may take to connect to one that runs, and to one just started.
    const CONNECT: Duration = Duration::from_secs(1);
    const START: Duration = Duration::from_secs(5);
    /// What git says to the programs that it starts of the repository it is in (`git rev-parse
    /// --local-env-vars`).
    const GITS_OWN: [&str; 15] = [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_OBJECT_DIRECTORY",
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_GRAFT_FILE",
        "GIT_INDEX_FILE",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_REPLACE_REF_BASE",
        "GIT_PREFIX",
        "GIT_SHALLOW_FILE",
        "GIT_COMMON_DIR",
    ];
    /// A message is an environment and some arguments.
    const MAX: u64 = 8 << 20;

    /// The caller's end of a window: told when it is gone.
    pub struct Ticket(Option<UnixStream>);

    impl Ticket {
        fn say(&mut self, word: &str) -> bool {
            self.0.as_mut().is_some_and(|s| s.write_all(word.as_bytes()).is_ok())
        }

        /// Whether the caller has ended the talk: it says nothing after its message. (macOS lets
        /// one go on writing to it.)
        fn gave_up(&self) -> bool {
            let Some(mut s) = self.0.as_ref() else { return true };
            let _ = s.set_nonblocking(true);
            let ended = matches!(s.read(&mut [0]), Ok(0));
            let _ = s.set_nonblocking(false);
            ended
        }

        /// Whether the caller still wants its window. From here on it waits.
        pub fn opening(&mut self) -> bool {
            let there = !self.gave_up() && self.say("opening\n");
            if !there {
                self.0 = None;
            }
            there
        }

        pub fn shown(mut self) {
            self.say("shown\n");
            self.0 = None;
        }

        pub fn refused(mut self) {
            self.say("refused\n");
            self.0 = None;
        }
    }

    impl Drop for Ticket {
        fn drop(&mut self) {
            self.say("closed\n");
        }
    }

    /// Listens for as long as it is kept.
    pub struct Listener {
        socket: PathBuf,
        _lock: File,
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.socket);
        }
    }

    /// Hand `message` to the app `name` that runs, or be it (then `door` gets what others ask
    /// for). `wait`: until the window closes.
    pub fn join<R: Request>(dir: &Path, name: &str, message: &Message<R>, wait: bool, door: &Door<R>) -> Joined {
        // (Twice: the one that runs may be quitting just now.)
        for _ in 0..2 {
            match listen(dir, name, door) {
                Ok(Some(listener)) => return Joined::Own(Some(listener)),
                Ok(None) => {}
                Err(e) => {
                    log::warn!("other starts can't join this one: {e}");
                    return Joined::Own(None);
                }
            }
            // (It may have the lock, and not listen yet.)
            let taken = connect(&dir.join(format!("{name}.sock")), CONNECT).and_then(|s| hand_over(s, message, wait, PATIENCE));
            match taken {
                Ok(status) => return Joined::Done(status),
                Err(e) => log::info!("the one that runs didn't take it: {e}"),
            }
        }
        Joined::Own(None)
    }

    /// From a terminal: hand `message` to the app `name`, which `start` starts if none runs, and
    /// wait until the window closes. The status to exit with; `None`: it didn't work out.
    pub fn through_app<R: Request>(dir: &Path, name: &str, message: &Message<R>, start: impl Fn() -> std::io::Result<()>) -> Option<i32> {
        let socket = dir.join(format!("{name}.sock"));
        // (Twice: the one that runs may be quitting just now.)
        for _ in 0..2 {
            let stream = connect(&socket, Duration::ZERO).or_else(|_| {
                start()?;
                connect(&socket, START)
            });
            match stream.and_then(|s| hand_over(s, message, true, PATIENCE)) {
                Ok(status) => return Some(status),
                Err(e) => log::warn!("the app didn't open the window: {e}"),
            }
        }
        None
    }

    /// Start the app for `through_app`: not a part of the terminal, whose Ctrl-C and end are for
    /// the one that waits there.
    pub fn start_app() -> std::io::Result<()> {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        // (Where it really is, which is in its bundle: a link to it on PATH has no icon.)
        let mut app = Command::new(std::env::current_exe()?.canonicalize()?);
        app.arg(APP).stdin(Stdio::null()).stdout(Stdio::null());
        // (Started as git's editor, it isn't for that repository only.)
        for var in GITS_OWN {
            app.env_remove(var);
        }
        // (Its log, if one is asked for.)
        if std::env::var_os("RUST_LOG").is_none() {
            app.stderr(Stdio::null());
        }
        // SAFETY: setsid is safe to call between fork and exec.
        unsafe {
            app.pre_exec(|| match libc::setsid() {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        app.spawn().map(drop)
    }

    /// Be the app that `through_app` started: listen, and have something asked for. `None`:
    /// another is it, or nobody asks.
    pub fn serve<R: Request>(dir: &Path, name: &str, door: &Door<R>) -> Option<Listener> {
        let started = Instant::now();
        loop {
            match listen(dir, name, door) {
                Ok(Some(listener)) => return door.wait(PATIENCE).then_some(listener),
                // (One that is quitting has the lock until it is gone.)
                Ok(None) if started.elapsed() < START / 2 => std::thread::sleep(Duration::from_millis(30)),
                Ok(None) => return None,
                Err(e) => {
                    log::error!("can't listen: {e}");
                    return None;
                }
            }
        }
    }

    fn connect(socket: &Path, within: Duration) -> std::io::Result<UnixStream> {
        let started = Instant::now();
        loop {
            match UnixStream::connect(socket) {
                Err(_) if started.elapsed() < within => std::thread::sleep(Duration::from_millis(30)),
                done => return done,
            }
        }
    }

    /// Be the one that listens; `None`: another is.
    fn listen<R: Request>(dir: &Path, name: &str, door: &Door<R>) -> std::io::Result<Option<Listener>> {
        std::fs::create_dir_all(dir)?;
        // Only this user's: who can connect gets to run things.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        let lock = File::options().create(true).truncate(false).write(true).open(dir.join(format!("{name}.lock")))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        clean(dir, name);
        let socket = dir.join(format!("{name}.sock"));
        // (With the lock ours, a socket that is there is a dead one's.)
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let door = door.clone();
        std::thread::Builder::new().name("join".into()).spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                // (Each on its own: one that says nothing doesn't hold up the next.)
                let door = door.clone();
                let _ = std::thread::Builder::new().name("join".into()).spawn(move || match receive(&stream) {
                    Ok(message) => door.ask(Asked::Joined(message, Ticket(Some(stream)))),
                    Err(e) => log::warn!("join: {e}"),
                });
            }
        })?;
        Ok(Some(Listener { socket, _lock: lock }))
    }

    /// Remove what other builds' processes left when they ended.
    fn clean(dir: &Path, name: &str) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let ours = path.file_stem().is_some_and(|s| s == name);
            if ours || path.extension().is_none_or(|e| e != "lock") {
                continue;
            }
            let Ok(lock) = File::options().write(true).open(&path) else { continue };
            if lock.try_lock().is_ok() {
                let _ = std::fs::remove_file(path.with_extension("sock"));
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    fn receive<R: Request>(stream: &UnixStream) -> std::io::Result<Message<R>> {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        let mut line = String::new();
        BufReader::new(stream).take(MAX).read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    }

    /// Give `message` to the app at the other end. `Ok`: it took it, and this is the status to exit
    /// with; `Err`: it didn't, and won't.
    pub(super) fn hand_over<R: Request>(stream: UnixStream, message: &Message<R>, wait: bool, patience: Duration) -> std::io::Result<i32> {
        let done = talk(&stream, message, wait, patience);
        if done.is_err() {
            // (Closing it is not enough: a program started at this moment may have a copy of it, and
            // the other end would take this one for still there.)
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        done
    }

    fn talk<R: Request>(mut stream: &UnixStream, message: &Message<R>, wait: bool, patience: Duration) -> std::io::Result<i32> {
        use std::io::{Error, ErrorKind};
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        stream.set_read_timeout(Some(patience))?;
        stream.write_all(line.as_bytes())?;
        let mut answers = BufReader::new(stream.try_clone()?);
        let mut answer = || {
            let mut word = String::new();
            answers.read_line(&mut word).map(|_| word.trim_end().to_owned())
        };
        match answer()?.as_str() {
            "opening" => {}
            "shown" => return Ok(0),
            "" => return Err(Error::new(ErrorKind::UnexpectedEof, "it ended")),
            other => return Err(Error::other(other.to_owned())),
        }
        if !wait {
            return Ok(0);
        }
        // (macOS refuses this once the other end is gone: what it said can still be read.)
        let _ = stream.set_read_timeout(None);
        Ok(match answer().as_deref() {
            Ok("closed" | "shown") => 0,
            _ => {
                let program = std::env::args().next().unwrap_or_default();
                eprintln!("{}: the app ended before the window was closed", program.rsplit('/').next().unwrap_or_default());
                1
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::testing::{request, Req};

        fn dir(name: &str) -> PathBuf {
            // (Short: a socket's path has a limit of 104 bytes.)
            let dir = Path::new("/tmp").join(format!("eshvi-join-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            dir
        }

        fn message(folder: &str) -> Message<Req> {
            let request = request(folder).on_files(&["a b.txt".into(), "line
break \"é\"".into()]).with_session("mine");
            Message { request, only_show: false, window: Some(3) }
        }

        fn first(door: &Door<Req>) -> (Message<Req>, Ticket) {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(Asked::Joined(m, t)) = door.take().pop() {
                    return (m, t);
                }
                assert!(Instant::now() < deadline, "nothing came");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        #[test]
        fn a_second_start_hands_its_window_over_and_waits_for_it() {
            let dir = dir("wait");
            let door = Door::<Req>::default();
            let Joined::Own(Some(listener)) = join(&dir, "me", &message("/a"), true, &door) else { panic!("the first is it") };
            let second = {
                let dir = dir.clone();
                std::thread::spawn(move || match join(&dir, "me", &message("/b"), true, &Door::<Req>::default()) {
                    Joined::Done(status) => status,
                    Joined::Own(_) => -1,
                })
            };
            let (got, mut ticket) = first(&door);
            assert_eq!(got, message("/b"));
            assert!(ticket.opening());
            std::thread::sleep(Duration::from_millis(200));
            assert!(!second.is_finished(), "its window is open");
            drop(ticket);
            assert_eq!(second.join().unwrap(), 0);
            // Another build has its own.
            assert!(matches!(join(&dir, "other", &message("/c"), true, &Door::<Req>::default()), Joined::Own(Some(_))));
            let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&dir), mode(&dir.join("me.sock"))), (0o700, 0o600));
            // Once it has ended, the next start is the one.
            drop(listener);
            assert!(matches!(join(&dir, "me", &message("/d"), true, &Door::<Req>::default()), Joined::Own(Some(_))));
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn files_that_open_in_a_window_are_waited_for_until_the_last_is_closed() {
            let dir = dir("caller");
            let door = Door::<Req>::default();
            let _me = listen(&dir, "me", &door).unwrap().unwrap();
            let socket = dir.join("me.sock");
            let caller = std::thread::spawn(move || hand_over(connect(&socket, CONNECT).unwrap(), &message("/b"), true, PATIENCE).ok());
            let (_, mut ticket) = first(&door);
            assert!(ticket.opening());
            let one = Caller::new(ticket);
            let other = one.clone();
            assert_eq!(one, other);
            drop(one);
            std::thread::sleep(Duration::from_millis(200));
            assert!(!caller.is_finished());
            drop(other);
            assert_eq!(caller.join().unwrap(), Some(0));
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_terminal_says_whose_it_is() {
            assert_eq!(window_of(&window_env("ab12", 7), "ab12"), Some(7));
            assert_eq!((window_of("ab12:7", "ab1"), window_of("ab12:", "ab12"), window_of("", "ab12")), (None, None, None));
        }

        #[test]
        fn a_folder_that_was_open_is_not_waited_for_and_a_refusal_is_one() {
            let dir = dir("shown");
            let door = Door::<Req>::default();
            let _me = listen(&dir, "me", &door).unwrap().unwrap();
            let socket = dir.join("me.sock");
            let ask = |wait| {
                let socket = socket.clone();
                std::thread::spawn(move || hand_over(connect(&socket, CONNECT).unwrap(), &message("/b"), wait, PATIENCE).ok())
            };
            let caller = ask(true);
            first(&door).1.shown();
            assert_eq!(caller.join().unwrap(), Some(0));
            let caller = ask(true);
            first(&door).1.refused();
            assert_eq!(caller.join().unwrap(), None);
            // Not to wait: over once the window opens.
            let caller = ask(false);
            let mut ticket = first(&door).1;
            assert!(ticket.opening());
            assert_eq!(caller.join().unwrap(), Some(0));
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn an_app_that_doesnt_answer_is_given_up_and_opens_nothing_later() {
            let dir = dir("hung");
            let door = Door::<Req>::default();
            let _me = listen(&dir, "me", &door).unwrap().unwrap();
            assert!(hand_over(connect(&dir.join("me.sock"), CONNECT).unwrap(), &message("/b"), true, Duration::from_millis(200)).is_err());
            // Its event loop comes back, and finds the request: too late.
            assert!(!first(&door).1.opening());
            // Also when a program started at that moment still has a copy of the caller's socket.
            let stream = connect(&dir.join("me.sock"), CONNECT).unwrap();
            let copy = stream.try_clone().unwrap();
            assert!(hand_over(stream, &message("/b"), true, Duration::from_millis(200)).is_err());
            assert!(!first(&door).1.opening());
            drop(copy);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn from_a_terminal_the_app_is_started_once_and_handed_the_window() {
            let dir = dir("app");
            let door = Door::<Req>::default();
            let app = Mutex::new(None);
            let starts = std::sync::atomic::AtomicUsize::new(0);
            // (Two ask at once, and each may start one: only one is the app.)
            let start = || {
                starts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if let Some(l) = listen(&dir, "me", &door)? {
                    *app.lock().unwrap() = Some(l);
                }
                Ok(())
            };
            std::thread::scope(|s| {
                let a = s.spawn(|| through_app(&dir, "me", &message("/a"), start));
                let b = s.spawn(|| through_app(&dir, "me", &message("/b"), start));
                let mut folders = vec![];
                while folders.len() < 2 {
                    assert!(door.wait(Duration::from_secs(5)));
                    for asked in door.take() {
                        let Asked::Joined(m, mut ticket) = asked else { panic!("a window") };
                        assert!(ticket.opening());
                        folders.push(m.request.folder);
                    }
                }
                folders.sort();
                assert_eq!(folders, [PathBuf::from("/a"), "/b".into()]);
                assert_eq!((a.join().unwrap(), b.join().unwrap()), (Some(0), Some(0)));
            });
            // It runs: no other is started.
            let before = starts.load(std::sync::atomic::Ordering::Relaxed);
            std::thread::scope(|s| {
                let c = s.spawn(|| through_app(&dir, "me", &message("/c"), start));
                first(&door).1.shown();
                assert_eq!(c.join().unwrap(), Some(0));
            });
            assert_eq!(starts.load(std::sync::atomic::Ordering::Relaxed), before);
            // One that can't be started is given up.
            let none = through_app(&dir, "other", &message("/d"), || Err(std::io::Error::other("no")));
            assert_eq!(none, None);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn what_dead_ones_left_is_cleaned_up() {
            let dir = dir("stale");
            std::fs::create_dir_all(&dir).unwrap();
            for name in ["me.sock", "me.lock", "old.sock", "old.lock"] {
                std::fs::write(dir.join(name), "").unwrap();
            }
            let running = listen(&dir, "other", &Door::<Req>::default()).unwrap().unwrap();
            let door = Door::<Req>::default();
            let _me = listen(&dir, "me", &door).unwrap().expect("no one has the lock");
            assert!(!dir.join("old.sock").exists() && !dir.join("old.lock").exists());
            assert!(dir.join("other.sock").exists() && dir.join("other.lock").exists(), "that one runs");
            drop(running);
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(not(unix))]
pub struct Listener;
#[cfg(not(unix))]
pub struct Ticket;

#[cfg(not(unix))]
impl Ticket {
    pub fn opening(&mut self) -> bool {
        true
    }
    pub fn shown(self) {}
    pub fn refused(self) {}
}

#[cfg(not(unix))]
pub fn through_app<R>(_dir: &Path, _name: &str, _message: &Message<R>, _start: impl Fn() -> std::io::Result<()>) -> Option<i32> {
    None
}

#[cfg(not(unix))]
pub fn start_app() -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
pub fn serve<R>(_dir: &Path, _name: &str, _door: &Door<R>) -> Option<Listener> {
    None
}

#[cfg(not(unix))]
pub fn join<R>(_dir: &Path, _name: &str, _message: &Message<R>, _wait: bool, _door: &Door<R>) -> Joined {
    Joined::Own(None)
}
