//! The fake svtrace the editor's tests use (crates/nvim-bridge/tests/fake_slang.lua, `fake_svtrace`) against
//! the real one: the same commands, answers of the same shape (keys, types), the same errors. The real one
//! runs in this process on the checked-in dump of cone_test.sv, so this needs no slang; the fake runs in a
//! headless Neovim, and the test is skipped without one (CI has it). When svtrace's answers change, this
//! fails until the fake follows.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use common::{data_dir, fixture};
use serde_json::{json, Value};

/// What a JSON value looks like: per path (`[]` for list items, `.key` for keys, a chain of `next` as one
/// step), the types seen there, and the keys every object at a path has.
#[derive(Default)]
struct Shape {
    types: BTreeMap<String, BTreeSet<&'static str>>,
    always: BTreeMap<String, BTreeSet<String>>,
}

fn walk(value: &Value, path: &str, shape: &mut Shape, keys: &mut BTreeMap<String, Vec<Vec<String>>>) {
    let kind = match value {
        Value::Object(map) => {
            keys.entry(path.to_string()).or_default().push(map.keys().cloned().collect());
            for (key, item) in map {
                // (`next` inside `next` is the same place: how deep a chain goes is the graph's, not the shape's.)
                let child = if key == "next" && path.ends_with(".next[]") { path.to_string() } else { format!("{path}.{key}") };
                match item {
                    Value::Array(list) if key == "next" => {
                        shape.types.entry(format!("{path}.next")).or_default().insert("array");
                        for entry in list {
                            let entry_path = if child.ends_with(".next[]") { child.clone() } else { format!("{child}[]") };
                            walk(entry, &entry_path, shape, keys);
                        }
                    }
                    _ => walk(item, &child, shape, keys),
                }
            }
            "object"
        }
        Value::Array(list) => {
            for item in list {
                walk(item, &format!("{path}[]"), shape, keys);
            }
            "array"
        }
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "bool",
        Value::Null => "null",
    };
    shape.types.entry(path.to_string()).or_default().insert(kind);
}

fn shape_of(value: &Value) -> Shape {
    let mut shape = Shape::default();
    let mut keys = BTreeMap::new();
    walk(value, "", &mut shape, &mut keys);
    for (path, objects) in keys {
        let mut common: BTreeSet<String> = objects[0].iter().cloned().collect();
        for object in &objects[1..] {
            common.retain(|key| object.contains(key));
        }
        shape.always.insert(path, common);
    }
    shape
}

/// What differs between the fake's answer and the real one: a place the fake has that the real one doesn't,
/// a type the fake gives that the real one never does, a key every real object has that the fake leaves out.
fn differences(what: &str, fake: &Value, real: &Value) -> Vec<String> {
    let (fake, real) = (shape_of(fake), shape_of(real));
    let mut out = Vec::new();
    for (path, types) in &fake.types {
        match real.types.get(path) {
            None => out.push(format!("{what}: the fake has {path:?} ({types:?}), the real one doesn't")),
            Some(real_types) if !types.is_subset(real_types) => out.push(format!("{what}: {path:?} is {types:?} in the fake, {real_types:?} in the real one")),
            Some(_) => {}
        }
    }
    for (path, keys) in &real.always {
        for key in keys {
            let child = format!("{path}.{key}");
            if !fake.types.contains_key(&child) {
                out.push(format!("{what}: every real object at {path:?} has {key:?}, the fake leaves it out"));
            }
        }
    }
    out
}

fn has_entries(value: &Value) -> bool {
    match value {
        Value::Array(list) => !list.is_empty(),
        Value::Object(map) => map.values().any(has_entries),
        _ => false,
    }
}

/// The fake's answer (or `{ "error": message }`) to each of `calls` (command, argument as JSON), run in a
/// headless Neovim with the fake loaded; the fake's graph is given sites, as real entries have.
fn ask_the_fake(dir: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("../nvim-bridge/tests");
    fs::write(dir.join("top.sv"), "// a\n// b\n// c\n").unwrap();
    fs::write(dir.join("calls.json"), serde_json::to_string(&calls.iter().map(|(c, a)| json!([c, a])).collect::<Vec<_>>()).unwrap()).unwrap();
    let script = format!(
        r#"
dofile('{tests}/fake_picker_lsp.lua')
dofile('{tests}/fake_slang.lua')
vim.cmd('edit {dir}/top.sv')
fake_svtrace({{ scopes = true }})
vim.wait(5000, function() return #vim.lsp.get_clients({{ name = 'svtrace' }}) == 1 end, 20)
local client = vim.lsp.get_clients({{ name = 'svtrace' }})[1]
SLANG.sites = {{
  ['top.a'] = {{ {{ line = 3, kind = 'data' }} }}, ['top.b'] = {{ {{ line = 4, kind = 'port' }} }}, ['top.c'] = {{ {{ line = 5, kind = 'wire' }} }},
  ['top.x'] = {{ {{ line = 6, kind = 'data' }} }}, ['top.y'] = {{ {{ line = 7, kind = 'data' }} }}, ['top.q'] = {{ {{ line = 8, kind = 'data' }} }},
  ['top.out0'] = {{ {{ line = 9, kind = 'data' }} }}, ['top.out1'] = {{ {{ line = 9, kind = 'data' }} }},
}}
local calls = vim.json.decode(table.concat(vim.fn.readfile('{dir}/calls.json'), '\n'))
local out = {{ advertised = client.server_capabilities.executeCommandProvider.commands, paths = client.server_capabilities.experimental.svtrace.paths, answers = {{}} }}
for i, call in ipairs(calls) do
  local r = client:request_sync('workspace/executeCommand', {{ command = call[1], arguments = {{ call[2] }} }}, 5000)
  out.answers[i] = r.err and {{ error = r.err.message }} or r.result
end
vim.fn.writefile({{ vim.json.encode(out) }}, '{dir}/out.json')
vim.cmd('qa!')
"#,
        tests = tests.display(),
        dir = dir.display()
    );
    fs::write(dir.join("run.lua"), script).unwrap();
    let status = Command::new("nvim")
        .args(["--headless", "--clean", "-n", "-S"])
        .arg(dir.join("run.lua"))
        .current_dir(dir)
        .output()
        .expect("nvim runs");
    let text = fs::read_to_string(dir.join("out.json")).unwrap_or_else(|_| panic!("the fake wrote no answers: {}", String::from_utf8_lossy(&status.stderr)));
    let mut out: Value = serde_json::from_str(&text).unwrap();
    // The commands it says it answers: the real server's, all of them.
    let mut advertised: Vec<String> = serde_json::from_value(out["advertised"].take()).unwrap();
    let mut real: Vec<String> = svtrace::lsp::commands().into_iter().map(String::from).collect();
    advertised.sort();
    real.sort();
    assert_eq!(advertised, real, "the fake svtrace advertises other commands than the real one (`fake_svtrace` in fake_slang.lua)");
    assert_eq!(out["paths"], json!(true), "the real one says it takes `paths` (experimental.svtrace)");
    out["answers"].as_array().unwrap().clone()
}

#[test]
fn the_fake_svtrace_answers_in_the_shape_of_the_real_one() {
    if Command::new("nvim").arg("--version").output().is_err() {
        eprintln!("skipped: no nvim (the fake svtrace runs in Neovim)");
        return;
    }
    let f = fixture("cone_test");
    let data = data_dir();
    let uri = svtrace::source::file_uri(&data.canonicalize().unwrap().join("cone_test.sv"));
    let line = f.text.lines().position(|l| l.contains("logic [31:0] x1;")).unwrap();
    let column = f.text.lines().nth(line).unwrap().find("x1").unwrap();

    // Each question: the command, what the real one is asked, what the fake is asked (a signal each has).
    let cases = [
        ("slang.getDriversWithLocation", json!("test.the_sub_2.x"), json!("top.c")),
        ("slang.getLoadsWithLocation", json!("test.a"), json!("top.q")),
        ("slang.getDriversWithConstants", json!("test.the_sub_2.x"), json!("top.c")),
        ("svtrace.step", json!({ "path": "test.the_sub_2.x", "direction": "drivers" }), json!({ "path": "top.q", "direction": "drivers" })),
        (
            "svtrace.step",
            json!({ "path": "test.a", "direction": "loads", "follow": false }),
            json!({ "path": "top.a", "direction": "loads", "follow": false }),
        ),
        ("svtrace.endpoints", json!({ "path": "test.the_sub_2.x", "direction": "drivers" }), json!({ "path": "top.q", "direction": "drivers" })),
        (
            "svtrace.atCursor",
            json!({ "textDocument": { "uri": uri }, "position": { "line": line, "character": column } }),
            json!({ "textDocument": { "uri": "file:///top.sv" }, "position": { "line": 2, "character": 0 } }),
        ),
    ];
    // The errors: the same message for a path that isn't in the design.
    let errors = [
        ("slang.getDriversWithLocation", json!("test.nope"), json!("test.nope")),
        ("slang.getLoadsWithLocation", json!("test.nope"), json!("test.nope")),
        ("svtrace.step", json!({ "path": "test.nope", "direction": "drivers" }), json!({ "path": "test.nope", "direction": "drivers" })),
        ("svtrace.endpoints", json!({ "path": "test.nope", "direction": "drivers" }), json!({ "path": "test.nope", "direction": "drivers" })),
    ];
    let dir = std::env::temp_dir().join(format!("svtrace-fake-shape-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let fake_calls: Vec<(&str, Value)> = cases.iter().chain(errors.iter()).map(|(c, _, fake)| (*c, fake.clone())).collect();
    let answers = ask_the_fake(&dir, &fake_calls);

    let mut problems = Vec::new();
    for (i, (command, real_argument, _)) in cases.iter().enumerate() {
        let real = svtrace::trace::run(&f.graph, command, std::slice::from_ref(real_argument)).unwrap_or_else(|error| panic!("{command}: {error}"));
        assert!(has_entries(&real), "{command}: the real answer has nothing to compare: {real}");
        assert!(has_entries(&answers[i]), "{command}: the fake's answer has nothing to compare: {}", answers[i]);
        problems.extend(differences(command, &answers[i], &real));
    }
    for (j, (command, real_argument, _)) in errors.iter().enumerate() {
        let message = svtrace::trace::run(&f.graph, command, std::slice::from_ref(real_argument)).expect_err("an error");
        let fake = &answers[cases.len() + j];
        if fake["error"].as_str() != Some(message.as_str()) {
            problems.push(format!("{command}: the real error is {message:?}, the fake gives {fake}"));
        }
    }
    let _ = fs::remove_dir_all(&dir);
    assert!(problems.is_empty(), "the fake svtrace and the real one differ:\n{}", problems.join("\n"));
}
