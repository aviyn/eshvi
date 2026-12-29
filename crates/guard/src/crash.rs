//! A note of what the app was at when it crashed, for the next start. Each app that runs has a
//! file of its own that it holds a lock on, and removes when it ends as it should. The system
//! drops the lock however it ends: a file whose lock can be had is what a crash left.
//!
//! What a crash was in is said by whoever calls native code that nothing can check (`at`).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

/// How an app ended that didn't end as it should.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crash {
    /// The signal that ended it; `None`: it was killed, or the computer went off.
    pub signal: Option<i32>,
    /// What it was at (`at`), if that is known.
    pub at: Option<String>,
}

/// This app's note. It is kept open: a crash is no time to open one.
static NOTE: Mutex<Option<(PathBuf, File)>> = Mutex::new(None);

/// Make this app's note in `dir`, and take what those that crashed left there. It is removed when
/// the app ends as it should, by whatever way that is.
pub fn watch(dir: &Path) -> std::io::Result<Vec<Crash>> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.running", std::process::id()));
    let notes = std::fs::read_dir(dir)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "running"));
    let crashes = notes.filter_map(|note| left(&note)).collect();
    let file = OpenOptions::new().create(true).append(true).open(&path)?;
    file.try_lock().map_err(std::io::Error::from)?;
    #[cfg(unix)]
    signals::watch(&file);
    *NOTE.lock().unwrap_or_else(PoisonError::into_inner) = Some((path, file));
    // (macOS ends an app by `exit`, and `main` never returns.)
    #[cfg(unix)]
    // SAFETY: it is there as long as the program is.
    unsafe {
        libc::atexit(at_exit);
    }
    Ok(crashes)
}

#[cfg(unix)]
extern "C" fn at_exit() {
    ended();
}

/// The app ends as it should.
pub fn ended() {
    if let Ok(Some((path, _))) = NOTE.try_lock().map(|mut note| note.take()) {
        let _ = std::fs::remove_file(path);
    }
}

/// What the app of this file left, which is removed; `None`: it runs.
fn left(path: &Path) -> Option<Crash> {
    let file = File::open(path).ok()?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return None,
        Err(TryLockError::Error(e)) => {
            log::warn!("{}: {e}", path.display());
            return None;
        }
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    std::fs::remove_file(path).ok()?;
    Some(read(&text))
}

/// `signal 11 in verilog`
fn read(text: &str) -> Crash {
    let line = text.lines().next().unwrap_or_default();
    let (signal, at) = line.split_once(" in ").map_or((line, None), |(signal, at)| (signal, Some(at.to_owned())));
    Crash { signal: signal.strip_prefix("signal ").and_then(|n| n.trim().parse().ok()), at }
}

/// What a thread is at. (A fixed table, as nothing can be made or locked in a crash.)
struct Place {
    thread: AtomicUsize,
    name: AtomicPtr<&'static str>,
}

static PLACES: [Place; 128] = [const { Place { thread: AtomicUsize::new(0), name: AtomicPtr::new(std::ptr::null_mut()) } }; 128];

/// This thread is at something until it is dropped.
pub struct At {
    /// `None`: there was no room to say it.
    place: Option<&'static Place>,
    /// What it was at before, which this is a part of.
    before: *mut &'static str,
}

#[cfg(unix)]
fn this_thread() -> usize {
    // SAFETY: it only says which one this is, also in a signal's handler.
    unsafe { libc::pthread_self() as usize }
}

#[cfg(not(unix))]
fn this_thread() -> usize {
    0
}

/// Say that this thread is at `name` now. It costs next to nothing.
pub fn at(name: &'static &'static str) -> At {
    let name = std::ptr::from_ref(name).cast_mut();
    let this = this_thread();
    let own = PLACES.iter().find(|p| p.thread.load(Ordering::Relaxed) == this);
    let place = own.or_else(|| PLACES.iter().find(|p| p.thread.load(Ordering::Relaxed) == 0 && p.thread.compare_exchange(0, this, Ordering::Relaxed, Ordering::Relaxed).is_ok()));
    At { place, before: place.map_or(std::ptr::null_mut(), |p| p.name.swap(name, Ordering::Relaxed)) }
}

impl Drop for At {
    fn drop(&mut self) {
        let Some(place) = self.place else { return };
        place.name.store(self.before, Ordering::Relaxed);
        if self.before.is_null() {
            place.thread.store(0, Ordering::Relaxed);
        }
    }
}

/// A name for `at`. It is kept for good, so not for one that is different each time.
pub fn name(name: &str) -> &'static &'static str {
    static NAMES: Mutex<Vec<&'static &'static str>> = Mutex::new(Vec::new());
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = names.iter().find(|n| ***n == name) {
        return known;
    }
    names.push(Box::leak(Box::new(&*Box::leak(name.to_owned().into_boxed_str()))));
    names[names.len() - 1]
}

#[cfg(unix)]
mod signals {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::sync::atomic::AtomicI32;
    use std::sync::Once;

    const DEADLY: [i32; 5] = [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGABRT, libc::SIGFPE];

    static FD: AtomicI32 = AtomicI32::new(-1);
    /// What was done about each before: Rust says that way when the stack was too small.
    static BEFORE: [AtomicPtr<libc::sigaction>; DEADLY.len()] = [const { AtomicPtr::new(std::ptr::null_mut()) }; DEADLY.len()];

    pub fn watch(note: &File) {
        FD.store(note.as_raw_fd(), Ordering::SeqCst);
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            for (signal, before) in DEADLY.into_iter().zip(&BEFORE) {
                // SAFETY: both are valid, and the handler does only what one may do.
                unsafe {
                    let mut old: libc::sigaction = std::mem::zeroed();
                    let mut new: libc::sigaction = std::mem::zeroed();
                    new.sa_sigaction = note_it as extern "C" fn(i32) as usize;
                    // (On the stack that Rust has for it: the usual one can be what is full.)
                    new.sa_flags = libc::SA_ONSTACK;
                    libc::sigemptyset(&mut new.sa_mask);
                    if libc::sigaction(signal, std::ptr::null(), &mut old) == 0 {
                        before.store(Box::into_raw(Box::new(old)), Ordering::SeqCst);
                        libc::sigaction(signal, &new, std::ptr::null_mut());
                    }
                }
            }
        });
    }

    /// Only what is safe in a signal's handler: atomics, `write` and `sigaction`.
    extern "C" fn note_it(signal: i32) {
        let note = FD.swap(-1, Ordering::SeqCst);
        let write = |bytes: &[u8]| {
            // SAFETY: the bytes are there, and a note that was closed is an error.
            unsafe { libc::write(note, bytes.as_ptr().cast(), bytes.len()) };
        };
        if note >= 0 {
            write(b"signal ");
            write(&[b'0' + (signal / 10) as u8, b'0' + (signal % 10) as u8]);
            let this = this_thread();
            let name = PLACES.iter().find(|p| p.thread.load(Ordering::Relaxed) == this).map(|p| p.name.load(Ordering::Relaxed));
            if let Some(name) = name.filter(|n| !n.is_null()) {
                write(b" in ");
                // SAFETY: it is from a `&'static &'static str` (`at`).
                write(unsafe { *name }.as_bytes());
            }
            write(b"\n");
        }
        // As if this had never been here: what went wrong happens again when it returns.
        let before = DEADLY.iter().position(|s| *s == signal).map(|i| BEFORE[i].load(Ordering::SeqCst));
        // SAFETY: one that was filled in by `watch`, and is never freed.
        unsafe {
            match before.filter(|b| !b.is_null()) {
                Some(before) => libc::sigaction(signal, before, std::ptr::null_mut()),
                None => libc::signal(signal, libc::SIG_DFL) as i32,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_read() {
        assert_eq!(read("signal 11 in the grammar of verilog\n"), Crash { signal: Some(11), at: Some("the grammar of verilog".into()) });
        assert_eq!(read("signal 06\n"), Crash { signal: Some(6), at: None });
        assert_eq!(read(""), Crash { signal: None, at: None });
    }

    #[test]
    fn a_thread_is_at_one_thing_in_another() {
        let here = || {
            let this = this_thread();
            let name = PLACES.iter().find(|p| p.thread.load(Ordering::Relaxed) == this)?.name.load(Ordering::Relaxed);
            (!name.is_null()).then(|| unsafe { *name })
        };
        assert_eq!(here(), None);
        let outer = at(name("html"));
        {
            let _inner = at(name("css"));
            assert_eq!(here(), Some("css"));
            std::thread::spawn(move || assert_eq!(here(), None)).join().unwrap();
        }
        assert_eq!(here(), Some("html"));
        drop(outer);
        assert_eq!(here(), None);
    }

    /// In a program of its own: this test, started again.
    #[cfg(unix)]
    #[test]
    fn a_crash_leaves_a_note() {
        let test = "crash::tests::a_crash_leaves_a_note";
        if let Some(dir) = std::env::var_os("GUARD_TEST_CRASH") {
            watch(Path::new(&dir)).unwrap();
            assert!(std::env::var_os("GUARD_TEST_END").is_none(), "a panic (expected in this test)");
            std::thread::spawn(|| {
                let _at = at(name("a test"));
                // SAFETY: this is to go wrong.
                unsafe { std::ptr::null_mut::<u8>().add(8).write_volatile(1) };
            })
            .join()
            .unwrap();
            return;
        }
        let dir = std::env::temp_dir().join(format!("eshvi-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let run = |end: bool| {
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command.args([test, "--exact"]).env("GUARD_TEST_CRASH", &dir);
            if end {
                command.env("GUARD_TEST_END", "1");
            }
            let out = command.output().unwrap();
            assert!(!out.status.success(), "{out:?}");
        };
        // (The second would take what the first left.)
        run(true);
        run(false);
        let crashes = watch(&dir).unwrap();
        let left = crashes.iter().filter(|c| c.at.as_deref() == Some("a test")).collect::<Vec<_>>();
        assert!(matches!(left[..], [Crash { signal: Some(11 | 10 | 6), .. }]), "{crashes:?}");
        assert_eq!(crashes.len(), 1, "what only panicked removed its note: {crashes:?}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only the one that runs");
        ended();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
