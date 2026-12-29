//! Running a program until it ends: it can be stopped with all that it started, and take so long
//! at most.

use std::io::{Read, Write};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// How long it has to clean up (git its lock files) after it was told to stop.
const GRACE: Duration = Duration::from_secs(2);

/// So much of what it says is kept; it hears then that nobody listens any more.
const MOST: usize = 256 << 20;

/// Tells a program that runs, and what it started, to stop.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Run `cmd` with `input`, until it ends, `stop` says so, or it took `longest`. (The error is
/// `TimedOut` then; one that was stopped has ended by a signal.)
pub fn output(cmd: &mut Command, input: Option<Vec<u8>>, stop: &Stop, longest: Option<Duration>) -> std::io::Result<Output> {
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    on_its_own(cmd);
    let started = Instant::now();
    let mut child = cmd.spawn()?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // (From another thread: it may say something before it has read all.)
        std::thread::spawn(move || drop(stdin.write_all(&input)));
    }
    let (ended, ends) = mpsc::channel();
    let said = [reader(child.stdout.take(), &ended), reader(child.stderr.take(), &ended)];
    drop(ended);
    // How many of the two may still say something, and since when it has ended itself.
    let (mut open, mut status, mut since) = (2, None, Instant::now());
    let status = loop {
        if open > 0 {
            match ends.recv_timeout(Duration::from_millis(50)) {
                Ok(()) => open -= 1,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => open = 0,
            }
        }
        let late = longest.is_some_and(|l| started.elapsed() > l);
        // (Not once it is waited for: its number could be another program's.)
        if status.is_none() && (stop.is_stopped() || late) {
            let status = end(&mut child, &ends, open)?;
            if late && !stop.is_stopped() {
                return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "it took too long"));
            }
            break status;
        }
        if status.is_none() {
            status = child.try_wait()?;
            since = Instant::now();
        }
        match status {
            // (What a hook leaves running in the background may keep the output open for good.)
            Some(status) if open == 0 || since.elapsed() > GRACE => break status,
            None if open == 0 => std::thread::sleep(Duration::from_millis(1)),
            _ => {}
        }
    };
    let [stdout, stderr] = said.map(|s| std::mem::take(&mut *s.lock().unwrap_or_else(|e| e.into_inner())));
    Ok(Output { status, stdout, stderr })
}

/// Collect what comes `from` it, and say when that has ended.
fn reader(from: Option<impl Read + Send + 'static>, ended: &mpsc::Sender<()>) -> Arc<Mutex<Vec<u8>>> {
    let said = Arc::new(Mutex::new(Vec::new()));
    let (to, ended) = (said.clone(), ended.clone());
    std::thread::spawn(move || {
        let mut part = vec![0; 64 * 1024];
        if let Some(mut from) = from {
            loop {
                match from.read(&mut part) {
                    Ok(0) => break,
                    Ok(n) => {
                        let mut to = to.lock().unwrap_or_else(|e| e.into_inner());
                        to.extend_from_slice(&part[..n]);
                        if to.len() > MOST {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        }
        let _ = ended.send(());
    });
    said
}

/// A session of its own: what it starts (git a hook, or ssh) can be ended with it, and has no
/// terminal to ask in, whatever the app was started from.
fn on_its_own(cmd: &mut Command) {
    #[cfg(unix)]
    // SAFETY: between fork and exec, only a system call.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(cmd, || {
            libc::setsid();
            Ok(())
        });
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// End it and what it started: they are asked first, so that git removes its lock files. `open`:
/// how many of its two outputs haven't ended.
fn end(child: &mut Child, ends: &mpsc::Receiver<()>, mut open: usize) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        // SAFETY: signals to the group that was made for this child. It hasn't been waited for,
        // so its number is still its own.
        let tell = |signal| unsafe { libc::kill(-(child.id() as i32), signal) };
        tell(libc::SIGTERM);
        let until = Instant::now() + GRACE;
        while open > 0 && ends.recv_timeout(until.saturating_duration_since(Instant::now())).is_ok() {
            open -= 1;
        }
        tell(libc::SIGKILL);
    }
    #[cfg(not(unix))]
    let _ = (ends, &mut open);
    let _ = child.kill();
    child.wait()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]).stdin(Stdio::null());
        cmd
    }

    fn run(script: &str, input: Option<Vec<u8>>, stop: &Stop, longest: Option<Duration>) -> std::io::Result<Output> {
        output(&mut sh(script), input, stop, longest)
    }

    #[test]
    fn all_it_says_is_read_with_an_input_of_any_length() {
        let input = vec![b'x'; 3_000_000];
        let out = run("cat; echo no >&2; exit 3", Some(input.clone()), &Stop::default(), None).unwrap();
        assert_eq!((out.stdout == input, &out.stderr[..], out.status.code()), (true, &b"no\n"[..], Some(3)));
    }

    #[test]
    fn it_is_stopped_with_what_it_started() {
        let stop = Stop::default();
        let later = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            later.stop();
        });
        let started = Instant::now();
        // (The inner one holds the output open, as a hook does.)
        let out = run("trap 'echo cleaned; exit 1' TERM; echo $$; sleep 60 & wait", None, &stop, None).unwrap();
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        let said = String::from_utf8(out.stdout).unwrap();
        assert!(said.ends_with("cleaned\n") && !out.status.success(), "{said}");
        let group: i32 = said.lines().next().unwrap().parse().unwrap();
        // SAFETY: signal 0 only asks whether there is such a group.
        let gone = || unsafe { libc::kill(-group, 0) } == -1;
        let until = Instant::now() + Duration::from_secs(5);
        while !gone() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gone(), "something of it is left");
    }

    #[test]
    fn one_that_does_not_listen_is_ended_all_the_same() {
        let stop = Stop::default();
        stop.stop();
        let started = Instant::now();
        let out = run("trap '' TERM; while :; do sleep 0.1; done", None, &stop, None).unwrap();
        assert!(!out.status.success() && started.elapsed() < GRACE + Duration::from_secs(3));
    }

    #[test]
    fn it_does_not_take_longer_than_it_may() {
        let e = run("sleep 60", None, &Stop::default(), Some(Duration::from_millis(100))).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn what_runs_on_in_the_background_is_not_waited_for() {
        let started = Instant::now();
        let out = run("echo done; sleep 20 &", None, &Stop::default(), None).unwrap();
        assert_eq!((&out.stdout[..], out.status.success()), (&b"done\n"[..], true));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
