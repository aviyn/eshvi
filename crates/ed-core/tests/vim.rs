//! The core does what Vim does.
//!
//! `vim/cases.txt` has a case per line: a text, `|`, and the keys typed in it. `vim/answers.txt`
//! has what Vim made of each: the text, the cursor's line and column (from 1), and the unnamed
//! register. Searches are in Rust's patterns here, so the cases have only such as mean the same
//! in both. To ask Vim again, after adding cases:
//!
//!     cargo test -p ed-core --test vim -- --ignored ask_vim
//!
//! `random_keys` compares keys nobody thought of; `CASES` and `SEED` in the environment say
//! how many, and which.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ed_core::Core;

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vim")
}

/// What the core makes of a case, written as Vim's answer is.
fn answer(case: &str) -> String {
    let (done, answer) = std::sync::mpsc::channel();
    let of = case.to_owned();
    std::thread::spawn(move || done.send(make(&of)));
    answer.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|e| format!("Eshvi: {e}"))
}

fn make(case: &str) -> String {
    let (text, keys) = case.split_once('|').unwrap();
    let mut core = Core::new();
    let file = core.open("/a", &(text.replace("\\n", "\n").replace("\\t", "\t") + "\n"), None, None);
    // (Vim has neither.)
    core.configure("noautopairs").unwrap();
    core.configure("nojumplabels").unwrap();
    core.keys("i<Esc>\"ayy\"byyyy");
    core.keys(keys);
    // (As `feedkeys` does at the end.)
    for _ in 0..3 {
        if core.mode() != ed_proto::Mode::Normal {
            core.keys("<Esc>");
        }
    }
    let shown = core.file_of(core.active()).unwrap_or(file);
    let pos = core.cursors(core.active())[0].pos;
    let (register, lines) = core.register('"').unwrap_or_default();
    let written = |text: &str| text.replace('\n', "\\n").replace('\t', "\\t");
    format!("{}|{},{}|{}:{}", written(&core.text(shown)), pos.line + 1, pos.byte + 1, if lines { "V" } else { "v" }, written(&register))
}

/// Vim's answers. One that it takes too long for is empty: it waits for more keys, or shows an
/// error for a while.
fn ask(cases: &[String]) -> Vec<String> {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!("eshvi-vim-{}-{}", std::process::id(), CALLS.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let mut answers: Vec<String> = Vec::new();
    while answers.len() < cases.len() {
        std::fs::write(dir.join("cases.txt"), cases[answers.len()..].join("\n") + "\n").unwrap();
        std::fs::write(dir.join("vim.out"), "").unwrap();
        let mut vim = Command::new("script")
            .args(["-q", "/dev/null", "vim", "-Nu", "NONE", "-i", "NONE", "-n", "-S"])
            .arg(folder().join("run.vim"))
            .current_dir(&dir)
            .env("TERM", "dumb")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let (mut size, mut since) = (0, Instant::now());
        while vim.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(2));
            let now = std::fs::metadata(dir.join("vim.out")).unwrap().len();
            if now != size {
                (size, since) = (now, Instant::now());
            }
            if since.elapsed().as_secs() >= 3 {
                vim.kill().unwrap();
            }
        }
        // (A block's register has its width after its type.)
        let out = String::from_utf8_lossy(&std::fs::read(dir.join("vim.out")).unwrap()).replace("|\u{16}:", "|v:");
        answers.extend(out.lines().map(str::to_owned));
        if answers.len() < cases.len() {
            answers.push(String::new());
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    answers
}

fn lines(name: &str) -> Vec<String> {
    std::fs::read_to_string(folder().join(name)).unwrap_or_default().lines().map(str::to_owned).collect()
}

#[test]
fn as_vim() {
    let (cases, answers) = (lines("cases.txt"), lines("answers.txt"));
    assert!(cases.len() >= 84 && cases.len() == answers.len(), "{} cases, {} answers", cases.len(), answers.len());
    let wrong: Vec<String> = cases
        .iter()
        .zip(&answers)
        .filter_map(|(case, vim)| {
            let core = answer(case);
            (core != *vim).then(|| format!("{case}\n    Vim:   {vim}\n    Eshvi: {core}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{} of {} are different:\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

#[test]
#[ignore = "needs Vim, and writes vim/answers.txt"]
fn ask_vim() {
    let answers = ask(&lines("cases.txt"));
    assert!(answers.iter().all(|a| !a.is_empty()), "Vim got stuck");
    std::fs::write(folder().join("answers.txt"), answers.join("\n") + "\n").unwrap();
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n
    }

    fn of<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

#[test]
#[ignore = "needs Vim; compares random keys"]
fn random_keys() {
    let number = |name: &str, or: u64| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let mut random = Random(number("SEED", 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (texts, commands) = (lines("random_texts.txt"), lines("random_keys.txt"));
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let only = std::env::var("ONLY").ok();
    let commands: Vec<&str> = commands.iter().map(String::as_str).filter(|c| !c.is_empty()).collect();
    let cases: Vec<Case> = (0..number("CASES", 2000))
        .map(|_| {
            let count = 1 + random.below(6);
            let mut keys: Vec<&str> = (0..count).map(|_| random.of(&commands)).collect();
            if let Some(only) = &only {
                keys.insert(random.below(count + 1), Box::leak(only.clone().into_boxed_str()));
            }
            (random.of(&texts).to_owned(), keys)
        })
        .collect();
    let found = Mutex::new(BTreeMap::new());
    let next = AtomicUsize::new(0);
    let parts: Vec<_> = cases.chunks(20).collect();
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            scope.spawn(|| {
                while let Some(part) = parts.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let answers = ask(&part.iter().map(write).collect::<Vec<_>>());
                    for (case, _) in part.iter().zip(answers).filter(|(case, vim)| differ(&write(case), vim)) {
                        let case = write(&shortest(case.clone()));
                        let vim = ask(std::slice::from_ref(&case)).concat();
                        let keys = case.split_once('|').unwrap().1.to_owned();
                        let shown = format!("{case}\n    Vim:   {vim:?}\n    Eshvi: {:?}", answer(&case));
                        found.lock().unwrap().entry(keys).or_insert(shown);
                    }
                }
            });
        }
    });
    let shown: Vec<String> = found.into_inner().unwrap().into_values().collect();
    assert!(shown.is_empty(), "{} are different:\n{}", shown.len(), shown.join("\n"));
}

type Case<'a> = (String, Vec<&'a str>);

fn write((text, keys): &Case) -> String {
    format!("{text}|{}", keys.concat())
}

fn differ(case: &str, vim: &str) -> bool {
    // (Yanking nothing empties the register in Vim, and leaves it alone here; so does deleting
    // the only line of an empty text.)
    let core = answer(case);
    let nothing = vim.strip_suffix("|v:").or(vim.strip_suffix("|V:\\n")).is_some_and(|vim| core.rsplit_once('|').is_some_and(|(core, _)| core == vim));
    !vim.is_empty() && core != vim && !nothing
}

/// The fewest of its keys that are still different.
fn shortest(mut case: Case) -> Case {
    loop {
        let shorter: Vec<Case> = (0..case.1.len())
            .map(|i| {
                let mut keys = case.1.clone();
                keys.remove(i);
                (case.0.clone(), keys)
            })
            .collect();
        let answers = ask(&shorter.iter().map(write).collect::<Vec<_>>());
        match shorter.into_iter().zip(answers).find(|(c, vim)| differ(&write(c), vim)) {
            Some((shorter, _)) => case = shorter,
            None => return case,
        }
    }
}
