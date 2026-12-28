//! The views of a design, with svtrace, which this program is too. In the place of slang there is
//! a script that says what slang said of the design (`svtrace/tests/data`).

use std::os::unix::fs::PermissionsExt;

use ed_proto::Pos;

use super::servers::{drawn, quiet};
use super::*;

const SLANG: &str = "ESHVI_TEST_SLANG";

#[test]
fn svtrace_server() {
    if let Some(slang) = std::env::var_os(SLANG) {
        let (connection, threads) = lsp_server::Connection::stdio();
        svtrace::lsp::serve(connection, slang.into()).unwrap();
        threads.join().unwrap();
        std::process::exit(0);
    }
}

fn home() -> Home {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../svtrace/tests/data");
    let quoted = |s: String| serde_json::to_string(&s).unwrap();
    let own = quoted(std::env::current_exe().unwrap().to_string_lossy().into_owned());
    let source = std::fs::read_to_string(data.join("merged.sv")).unwrap();
    let home = Home::new(&[("work/merged.sv", &source), ("work/merged.f", "merged.sv\n"), ("work/.slang/server.json", r#"{ "build": "merged.f" }"#), ("work/other/x.sv", "module x;\nendmodule\n")]);
    let slang = home.0.join("slang");
    home.write("slang", &format!("#!/bin/sh\ncat '{}'\n", data.join("merged.json").display()));
    std::fs::set_permissions(&slang, std::fs::Permissions::from_mode(0o755)).unwrap();
    // (The tests' names are given in full: another one ends with that too.)
    let init = format!(
        "treesitter.auto_install = false\nlanguage.add('systemverilog', {{ extensions = 'sv' }})\nlsp.server('svtrace', {{ cmd = {{ {own}, 'app::tests::design::svtrace_server', '--exact', '--nocapture', '--test-threads=1' }}, filetypes = 'systemverilog', root_markers = '.slang', needs_root = true, env = {{ {SLANG} = {} }} }})\n",
        quoted(slang.to_string_lossy().into_owned()),
    );
    home.write(".config/eshvi/init.lua", &init);
    home
}

/// The rows of the tree that shows.
fn rows(w: &Window) -> Vec<String> {
    let SideView::Tree(id) = w.side else { return Vec::new() };
    let view = &w.side_views.by_id(id).unwrap().view;
    w.explorer.trees[view].visible_ids()
}

fn at(w: &Window) -> (String, Pos) {
    let name = w.active_tab().unwrap().path.as_ref().unwrap().file_name().unwrap().to_string_lossy().into_owned();
    (name, w.active().unwrap().cursors[0].pos)
}

#[test]
fn the_hierarchy_opens_what_it_lists() {
    let home = home();
    let mut w = home.open(&["merged.sv"]);
    w.until("svtrace runs", |w| !w.side_views.as_slice().is_empty());
    w.typed(":Hierarchy\r");
    w.until("the design is there", |w| rows(w).iter().any(|r| r == "merged_top.u1"));
    assert_eq!(w.w().focus, Focus::Side);
    // To an instance: its module opens.
    let down = rows(w.w()).iter().position(|r| r == "merged_top.u1").unwrap();
    (0..=down).for_each(|_| w.key(Key::J, Modifiers::NONE));
    w.settle();
    w.key(Key::L, Modifiers::NONE);
    w.until("what is in it is there", |w| rows(w).iter().any(|r| r == "merged_top.u1.m1"));
    quiet(&mut w);
    w.h.snapshot("hierarchy");
    w.key(Key::Enter, Modifiers::NONE);
    w.until("the module is gone to", |w| at(w) == ("merged.sv".into(), Pos::new(3, 0)));
    assert_eq!(w.w().focus, Focus::Editor);
    // And up again, to where that instance is.
    w.typed(":DesignUp\r");
    w.until("its instance is gone to", |w| at(w).1 == Pos::new(31, 10));
}

#[test]
fn a_signal_is_traced() {
    let home = home();
    let mut w = home.open(&["merged.sv"]);
    w.until("svtrace runs", |w| !w.side_views.as_slice().is_empty());
    // `assign m2 = m1;`, in all of its instances.
    w.typed("/m2 = m1\r");
    w.typed(":TraceDrivers\r");
    w.until("it is traced", |w| rows(w).len() > 2);
    quiet(&mut w);
    w.h.snapshot("trace");
    let all = rows(w.w());
    assert!(all[1].ends_with(".m1") && all[2].ends_with(".a"), "{all:?}");
    // To where the first is connected.
    w.key(Key::J, Modifiers::NONE);
    w.key(Key::Enter, Modifiers::NONE);
    w.until("its connection is gone to", |w| at(w).1.line == 6 && w.focus == Focus::Editor);
    // The other way.
    w.typed(":TraceLoads\r");
    w.until("its loads are there", |w| rows(w).iter().any(|r| r.ends_with(".q")));
    // Where it is used in the end, past `m2`.
    w.key(Key::Escape, Modifiers::NONE);
    w.typed(":LoadEndpoints\r");
    w.until("the flop is gone to", |w| at(w).1.line == 7);
    // Where the top's `x` is used, in several modules: a list to choose from.
    w.typed("/x, input logic y\r");
    w.typed(":LoadEndpoints\r");
    w.until("a list is there", |w| w.picker.is_open());
}

#[test]
fn a_file_without_a_design_has_no_views() {
    let home = home();
    std::fs::remove_dir_all(home.0.join("work/.slang")).unwrap();
    let mut w = home.open(&["merged.sv"]);
    w.settle();
    w.typed(":TraceDrivers\r");
    w.until("it says so", |w| w.editor.messages.iter().any(|m| m.content.iter().any(|c| c.text.contains("no design here"))));
    assert!(w.w().side_views.as_slice().is_empty() && !drawn(&w).iter().any(|t| t == "HIERARCHY"));
}
