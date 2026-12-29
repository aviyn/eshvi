//! Nesting past serde_json's 128 levels (deep.sv): an expression of 300 chained operators and an
//! `else if` chain of 300. The dump reads, and the trace answers through them.

mod common;

use common::{fixture, DRIVERS, LOADS};

fn sites_of(f: &common::Fixture, command: &str, path: &str, endpoint: &str) -> Vec<String> {
    let answer = f.answer(command, path);
    let entry = answer.as_array().unwrap().iter().find(|entry| entry["path"] == endpoint).unwrap_or_else(|| panic!("{endpoint} in {path}"));
    entry["sites"].as_array().unwrap().iter().map(|site| site["kind"].as_str().unwrap().to_string()).collect()
}

#[test]
fn a_long_chain_of_operators_reads_and_traces() {
    let f = fixture("deep");
    // The 300 reads are of one signal in one statement: one site, in both directions.
    assert_eq!(sites_of(&f, DRIVERS, "top.y", "top.a"), vec!["data"]);
    assert_eq!(sites_of(&f, LOADS, "top.a", "top.y"), vec!["data"]);
}

#[test]
fn a_long_else_if_chain_reads_and_traces() {
    let f = fixture("deep");
    let controls = sites_of(&f, DRIVERS, "top.z", "top.k");
    assert_eq!(controls, vec!["control"; 300]);
    assert_eq!(sites_of(&f, DRIVERS, "top.z", "top.a"), vec!["data"; 300]);
    assert_eq!(sites_of(&f, LOADS, "top.k", "top.z"), vec!["control"; 300]);
}

#[test]
fn the_walks_and_bit_paths_go_through_it_too() {
    let f = fixture("deep");
    let entries = f.step("drivers", "top.y", serde_json::json!({}));
    assert_eq!(common::paths(&entries), ["top.a"]);
    let entries = f.step("drivers", "top.z", serde_json::json!({}));
    assert_eq!(common::paths(&entries), ["top.a", "top.k"]);
    let entries = f.step("loads", "top.a[7]", serde_json::json!({}));
    assert!(common::paths(&entries).contains(&"top.y") && common::paths(&entries).contains(&"top.z"), "{entries:?}");
    assert!(!f.endpoints("drivers", "top.y").is_empty());
}

/// Has `ask` use a build of deep.sv, whose dump slang (a script here) prints with `print`, on a thread with
/// a stack far too small for 300 levels of recursion in a debug build: everything must run on the one
/// that svtrace makes.
fn with_a_build<R: Send + 'static>(name: &str, print: &str, ask: impl FnOnce(anyhow::Result<svtrace::Built>) -> R + Send + 'static) -> R {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("svtrace-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".slang")).unwrap();
    std::fs::copy(common::data_dir().join("deep.sv"), dir.join("deep.sv")).unwrap();
    std::fs::write(dir.join("deep.f"), "deep.sv\n").unwrap();
    std::fs::write(dir.join(".slang/server.json"), r#"{ "build": "deep.f" }"#).unwrap();
    let slang = dir.join("fake-slang");
    std::fs::write(&slang, format!("#!/bin/sh\n{print}\n")).unwrap();
    std::fs::set_permissions(&slang, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspace = std::fs::canonicalize(&dir).unwrap();
    let run = move || ask(svtrace::build(&slang, &workspace));
    let said = std::thread::Builder::new().stack_size(256 * 1024).spawn(run).unwrap().join().expect("no overflow");
    let _ = std::fs::remove_dir_all(&dir);
    said
}

#[test]
fn a_build_and_its_questions_need_no_stack_of_their_own() {
    let print = format!("cat '{}'", common::data_dir().join("deep.json").display());
    let answer = with_a_build("deep", &print, |built| {
        let built = built.expect("the build");
        let ask = |path: &str| svtrace::trace::run(&built.graph, "svtrace.step", &[serde_json::json!({ "path": path, "direction": "drivers" })]).expect("an answer");
        let scopes = svtrace::hier::run(&built.hier, "slang.getScopes", &[serde_json::json!("")]).expect("scopes");
        ask("top.y");
        for (command, path) in [(DRIVERS, "top.y"), (DRIVERS, "top.z"), (LOADS, "top.a"), (LOADS, "top.k"), (common::CONSTANTS, "top.y"), (common::CONSTANTS, "top.z")] {
            svtrace::trace::run(&built.graph, command, &[serde_json::json!(path)]).expect("an answer");
        }
        (ask("top.z"), scopes)
    });
    assert_eq!(common::paths(answer.0.as_array().unwrap()), ["top.a", "top.k"]);
    assert!(!answer.1.as_array().unwrap().is_empty());
}

#[test]
fn one_too_deep_is_said_and_ends_nothing() {
    let print = "perl -e 'print \"[\" x 200000, \"]\" x 200000'";
    let error = with_a_build("deeper", print, |built| format!("{:#}", built.err().expect("no build")));
    assert!(error.contains("levels deep"), "{error}");
}
