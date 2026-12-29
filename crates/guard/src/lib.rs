//! When something goes wrong in the app itself. A thread that works for a window does each job in
//! `job`: a panic in one is logged and said, and the thread goes on with the next. What takes the
//! whole app down leaves a note for the next start (`crash`).

pub mod crash;
pub mod program;

use std::any::Any;
use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, Once, PoisonError};

thread_local!(static LAST: RefCell<Option<String>> = const { RefCell::new(None) });

/// Keep where a panic was, and log it (it is printed as before too).
pub fn remember() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let text = info.payload_as_str().unwrap_or(SILENT);
            let place = info.location().map(|l| format!("\n{}:{}", l.file(), l.line())).unwrap_or_default();
            let words = format!("{text}{place}");
            // (Before anything that could go wrong too.)
            let _ = LAST.try_with(|last| last.try_borrow_mut().map(|mut last| *last = Some(words.clone())));
            print(info);
            log::error!("a panic: {}\n{}", words.replace('\n', " at "), std::backtrace::Backtrace::force_capture());
        }));
    });
}

const SILENT: &str = "(no message)";

fn words(payload: &(dyn Any + Send)) -> String {
    let text = payload.downcast_ref::<String>().map(String::as_str).or_else(|| payload.downcast_ref::<&str>().copied());
    text.unwrap_or(SILENT).to_owned()
}

/// Run `f`; `Err` with what it said when it panics. (What it leaves half done is for the caller
/// to drop; what threads share, they lock without minding a panic.)
pub fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    // (One that was caught by somebody else before.)
    LAST.with(|last| last.borrow_mut().take());
    catch_unwind(AssertUnwindSafe(f)).map_err(|payload| LAST.with(|last| last.borrow_mut().take()).unwrap_or_else(|| words(&*payload)))
}

struct Failures {
    /// Which jobs failed since the start.
    known: Vec<&'static str>,
    new: Vec<String>,
}

static FAILURES: Mutex<Failures> = Mutex::new(Failures { known: Vec::new(), new: Vec::new() });

/// Do a piece of a thread's work. `None` when it panicked: that is logged each time, and once for
/// each `what` it is there to be said (`said`).
pub fn job<T>(what: &'static str, f: impl FnOnce() -> T) -> Option<T> {
    let why = match caught(f) {
        Ok(done) => return Some(done),
        Err(why) => why,
    };
    log::error!("{what} failed: {}", why.replace('\n', " at "));
    let mut failures = FAILURES.lock().unwrap_or_else(PoisonError::into_inner);
    if !failures.known.contains(&what) {
        failures.known.push(what);
        failures.new.push(format!("Something went wrong in Eshvi itself: {what} failed ({}). :Log has more.", why.lines().next().unwrap_or_default()));
    }
    None
}

/// Have a window say this.
pub fn say(what: String) {
    FAILURES.lock().unwrap_or_else(PoisonError::into_inner).new.push(what);
}

/// What there is to say since the last time: which jobs failed, and `say`.
pub fn said() -> Vec<String> {
    std::mem::take(&mut FAILURES.lock().unwrap_or_else(PoisonError::into_inner).new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_caught_with_its_words() {
        assert_eq!(caught(|| panic!("a panic {}", "(expected in this test)")), Err::<(), _>("a panic (expected in this test)".into()));
        remember();
        assert_eq!(caught(|| 7), Ok(7));
        let why = caught(|| panic!("a panic (expected in this test)")).unwrap_err();
        assert!(why.starts_with("a panic (expected in this test)\n") && why.contains("lib.rs:"), "{why}");
    }

    #[test]
    fn a_failed_job_is_said_once() {
        assert_eq!(job("counting", || 3), Some(3));
        for _ in 0..3 {
            assert_eq!(job("counting", || if true { panic!("a panic (expected in this test)") }), None);
        }
        let heard = said();
        assert_eq!(heard, ["Something went wrong in Eshvi itself: counting failed (a panic (expected in this test)). :Log has more."]);
        assert_eq!(said(), [""; 0]);
    }
}
