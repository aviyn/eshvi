//! What is asked of slang-server and svtrace, and what is made of the answers. (With the real
//! svtrace: `app/tests/design.rs`.)

use super::*;

/// A design with these servers, and what it asked and did since it was looked at.
struct Test {
    design: Design,
    did: Vec<Do>,
}

fn server(name: &str, commands: &[&str]) -> Running {
    Running { name: name.into(), root: "/w".into(), commands: commands.iter().map(|c| (*c).into()).collect(), utf8: false }
}

const SCOPES: [&str; 2] = ["slang.getScope", "slang.getScopes"];

fn slang(more: &[&str]) -> Running {
    server(SLANG, &[&SCOPES, more].concat())
}

impl Test {
    fn new(servers: Vec<Running>) -> Test {
        let mut test = Test { design: Design::default(), did: Vec::new() };
        test.design.servers(servers);
        test.did = test.design.take();
        test
    }

    /// The last question for `name`: who was asked it, and with what.
    fn asked(&mut self, name: &str) -> (u64, &'static str, Value) {
        self.did.extend(self.design.take());
        let of = |d: &Do| match d {
            Do::Ask { id, server, method, params, .. } if params["command"] == name || *method == name => Some((*id, *server, params["arguments"].clone())),
            _ => None,
        };
        self.did.iter().rev().find_map(of).unwrap_or_else(|| panic!("{name} wasn't asked: {:?}", self.did))
    }

    fn answer(&mut self, name: &str, answer: Answer) {
        let (id, ..) = self.asked(name);
        self.did.clear();
        self.design.answered(id, answer);
        self.did.extend(self.design.take());
    }

    fn command(&mut self, what: ed_proto::Design) {
        let here = Place { path: "/w/a.sv".into(), start: (4, 0), end: (4, 0), utf8: false };
        self.design.command(what, Some(here), Path::new("/home/x"));
        self.did.extend(self.design.take());
    }
}

fn part(name: &str, kind: &str) -> Value {
    let at = |line| json!({ "uri": "file:///w/a.sv", "range": { "start": { "line": line, "character": 2 }, "end": { "line": line, "character": 4 } } });
    json!({ "instName": name, "kind": kind, "declName": "m", "type": "logic", "instLoc": at(1), "declLoc": at(9) })
}

fn steps(all: &[&[Value]]) -> Value {
    all.iter().map(|children| json!({ "children": children })).collect()
}

#[test]
fn svtrace_is_asked_first_and_slang_server_when_that_has_no_design() {
    let mut t = Test::new(vec![slang(&[]), server(SVTRACE, &SCOPES)]);
    assert_eq!(t.asked("slang.getScopes").1, SVTRACE);
    t.answer("slang.getScopes", Err("svtrace: no design: x.f".into()));
    assert_eq!(t.asked("slang.getScopes").1, SLANG);
    t.answer("slang.getScopes", Ok(steps(&[&[part("top", "Instance"), part("p", "Package")]])));
    let Some(Do::Tree(set)) = t.did.first() else { panic!("{:?}", t.did) };
    let rows: Vec<_> = set.nodes.iter().map(|n| (&*n.id, &*n.hint, n.expandable)).collect();
    assert_eq!(rows, [("top", "m", true), ("p", "logic", true)]);
}

#[test]
fn a_design_that_is_not_there_yet_is_asked_for_again() {
    let mut t = Test::new(vec![slang(&[])]);
    t.answer("slang.getScopes", Err("not yet".into()));
    assert!(matches!(&t.did[..], [Do::Tree(set)] if set.message.as_deref() == Some("No design: not yet")));
    let next = t.design.next().unwrap();
    t.design.tick(next);
    t.answer("slang.getScopes", Ok(steps(&[&[part("top", "Instance")]])));
    assert!(matches!(&t.did[..], [Do::Tree(set)] if set.nodes.len() == 1) && t.design.next().is_none());
    // Without the servers the views go.
    t.design.servers(Vec::new());
    assert_eq!(t.design.take(), [Do::Views(false)]);
}

#[test]
fn an_instance_that_slang_server_names_is_selected() {
    let mut t = Test::new(vec![slang(&["slang.setActiveInstance"])]);
    t.answer("slang.getScopes", Ok(steps(&[&[part("top", "Instance")]])));
    t.design.said("slang/activeInstanceChanged", &json!({ "hierPath": "top.g[1].u" }));
    let all = steps(&[&[part("top", "Instance")], &[part("g", "ScopeArray")], &[part("[1]", "Scope")], &[part("u", "Instance")], &[part("x", "Logic")]]);
    t.answer("slang.getScopes", Ok(all.clone()));
    let select = |id: &str, path: &[&str]| Do::Select { view: HIERARCHY, id: id.into(), path: path.iter().map(|p| (*p).into()).collect() };
    assert_eq!(t.did.last(), Some(&select("top.g[1].u", &["top", "top.g", "top.g[1]"])));
    // A signal is where it is defined, and what is looked at is the instance that it is in.
    t.design.accept(HIERARCHY, "top.g[1].u.x", false);
    assert_eq!(t.asked("slang.setActiveInstance").2, json!(["top.g[1].u"]));
    assert!(t.did.iter().any(|d| matches!(d, Do::Open { place, stay: false } if place.start == (1, 2))));
    // Up from there: to the instance in `top`, which is a row further out than the array.
    t.command(ed_proto::Design::Up);
    t.answer("slang.getScopes", Ok(all.clone()));
    t.answer("slang.getScopes", Ok(all));
    assert_eq!(t.asked("slang.setActiveInstance").2, json!(["top"]));
    assert!(t.did.iter().any(|d| matches!(d, Do::Open { place, .. } if place.start == (1, 2))));
}

#[test]
fn what_is_typed_is_looked_for() {
    let mut t = Test::new(vec![slang(&["slang.searchHierarchy"])]);
    t.command(ed_proto::Design::Search);
    assert!(matches!(t.did.last(), Some(Do::Choose { live: Some(_), .. })));
    let found = |path: &str| Ok(json!({ "matches": [{ "path": path, "description": "logic" }] }));
    t.design.query(1, "a");
    let first = t.asked("slang.searchHierarchy").0;
    t.design.query(2, "ab");
    t.answer("slang.searchHierarchy", found("top.ab"));
    // (One that comes too late.)
    t.design.answered(first, found("top.a"));
    assert_eq!(t.design.take(), []);
    t.design.chosen(Some(0));
    assert_eq!(t.asked("slang.getScopes").2, json!(["top.ab"]));
    assert!(t.did.contains(&Do::Show(HIERARCHY)));
}

#[test]
fn svtrace_hears_which_files_the_design_is_made_of() {
    let dir = std::env::temp_dir().join(format!("eshvi-design-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("x.f"), "").unwrap();
    let mut slang = slang(&["slang.setBuildFile", "slang.setTopLevel"]);
    slang.root = dir.clone();
    let mut t = Test::new(vec![slang, server(SVTRACE, &["svtrace.useBuild"])]);
    let file = dir.join("x.f").to_string_lossy().into_owned();
    t.command(ed_proto::Design::Build("x.f".into()));
    assert_eq!(t.asked("slang.setBuildFile").2, json!([file]));
    t.answer("slang.setBuildFile", Ok(Value::Null));
    assert_eq!(t.asked("svtrace.useBuild").2, json!([{ "file": file }]));
    // A top file is slang-server's alone.
    t.command(ed_proto::Design::Top(Some("x.f".into())));
    t.answer("slang.setTopLevel", Ok(Value::Null));
    assert_eq!(t.asked("svtrace.useBuild").2, json!([{ "file": null }]));
    t.command(ed_proto::Design::Build("gone.f".into()));
    assert!(matches!(t.did.last(), Some(Do::Complain(why)) if why.contains("gone.f")));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn signals_go_to_the_waveforms() {
    let mut t = Test::new(vec![slang(&["slang.addToWaveform", "slang.getInstances"])]);
    t.command(ed_proto::Design::AddToWaves { all: true });
    t.answer("slang.getInstances", Ok(json!(["top.a", { "path": "top.b" }])));
    t.design.chosen(Some(1));
    assert_eq!(t.asked("slang.addToWaveform").2, json!([{ "path": "top.b", "recursive": true }]));
    // What only svtrace knows isn't there without it.
    t.command(ed_proto::Design::Trace(Signal::Loads));
    assert!(matches!(t.did.last(), Some(Do::Complain(why)) if why.contains("svtrace")));
}

fn step(path: &str, more: Value) -> Value {
    let mut out = json!({ "path": path, "signal": path, "constant": false, "loop": false, "count": 0, "total": 0 });
    more.as_object().unwrap().iter().for_each(|(k, v)| out[k] = v.clone());
    out
}

fn traced(t: &mut Test, answer: Value) -> TreeSet {
    t.command(ed_proto::Design::Trace(Signal::Drivers));
    t.answer("svtrace.atCursor", Ok(json!([{ "path": "top.u1.x[3:0]", "signal": "top.u1.x" }, { "path": "top.u2.x[3:0]", "signal": "top.u2.x" }])));
    t.answer("svtrace.step", Ok(answer));
    let set = t.did.iter().find_map(|d| if let Do::Tree(set) = d { Some(set.clone()) } else { None });
    set.unwrap_or_else(|| panic!("{:?}", t.did))
}

#[test]
fn a_trace_says_which_instances_and_how_many_there_are() {
    let mut t = Test::new(vec![server(SVTRACE, &["svtrace.step", "svtrace.atCursor"])]);
    t.design.active = Some("top.u2".into());
    let answer = json!([
        step("top.y", json!({ "from": ["top.u1.x[3:0]"], "count": 2, "total": 3 })),
        step("top.k", json!({ "constant": true })),
        step("top.u2.z", json!({ "paths": ["top.u2.z", "top.u1.z"], "total": 1, "count": 1, "next": [step("top.w", json!({ "loop": true, "count": 4, "total": 4 }))] })),
        step("top.clk", json!({ "sites": [{ "kind": "clock" }] })),
    ]);
    let set = traced(&mut t, answer);
    let root = &set.nodes[0];
    assert_eq!((&*root.id, &*root.label, &*root.hint), ("top.u2.x[3:0]", "x[3:0]", "Drivers · 2 · 2 instances"));
    let rows: Vec<_> = root.children.iter().map(|n| (&*n.label, &*n.hint, n.expandable, &*n.group, n.open)).collect();
    assert_eq!(rows, [("clk", "top", false, "clock", false), ("k", "top", false, "constant", false), ("z", "1", true, "", true), ("y", "2 · u1 · top", true, "", false)]);
    assert_eq!((&*root.children[2].children[0].hint, root.children[2].children[0].expandable), ("loop · top", false));
    // A step further asks with all that is above it.
    t.design.expand(TRACE, "top.u2.x[3:0]>top.y", set.gen);
    let asked = t.asked("svtrace.step").2;
    assert_eq!(asked[0]["path"], "top.y");
    assert_eq!(asked[0]["ancestors"], json!(["top.u2.x[3:0]", "top.u1.x[3:0]", "top.y"]));
    // The other way keeps what is asked about.
    t.design.key(TRACE, None, "s");
    let asked = t.asked("svtrace.step").2;
    assert_eq!((&asked[0]["direction"], &asked[0]["prefer"], &asked[0]["paths"]), (&json!("loads"), &json!("top.u2"), &json!(["top.u2.x[3:0]", "top.u1.x[3:0]"])));
}

#[test]
fn many_steps_are_by_instance() {
    let mut t = Test::new(vec![server(SVTRACE, &["svtrace.step", "svtrace.atCursor"])]);
    let answer: Vec<Value> = (0..9).map(|i| step(&format!("top.v{}.s{i}", i % 2), json!({}))).collect();
    let set = traced(&mut t, answer.into());
    let rows: Vec<_> = set.nodes[0].children.iter().map(|n| (&*n.label, &*n.hint, n.folder, n.children.len())).collect();
    assert_eq!(rows, [("v0", "5", true, 5), ("v1", "4", true, 4)]);
    t.design.open_menu(TRACE, "top.u1.x[3:0]>@top.v0");
    assert_eq!(t.design.take(), [Do::Menu { view: TRACE, id: "top.u1.x[3:0]>@top.v0".into(), items: vec![] }]);
}

#[test]
fn only_what_came_with_eshvi_is_started() {
    let dir = std::env::temp_dir().join(format!("eshvi-shipped-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("svtrace"), "").unwrap();
    assert_eq!(shipped(&dir), None);
    std::fs::write(dir.join("slang"), "").unwrap();
    let server = shipped(&dir).unwrap();
    assert!(server.needs_root && server.cmd[2].ends_with("/slang"));
    std::fs::remove_dir_all(&dir).unwrap();
}
