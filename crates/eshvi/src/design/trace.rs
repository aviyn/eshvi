//! The view TRACE: what drives a signal, or reads it, and what drives that, and so on, through
//! the ports of the instances. svtrace says a step at a time, and with it the steps after it for
//! as long as there is only one. A row's id is the paths of the rows above it and its own.

use std::collections::{BTreeMap, HashMap};

use ed_proto::Signal;
use lists::{TreeNode, TreeSet};
use serde_json::{json, Value};

use super::{hierarchy, list, name_of, text, Design, Do, Op, Place, SVTRACE, TRACE};

/// More rows than this from several instances are under the names of those.
const MANY: usize = 8;

/// What the Filter menu hides, and whether it does so at first.
pub const FILTERS: [(&str, &str, bool); 3] = [("constant", "Constants", true), ("control", "Control Signals", false), ("clock", "Clock Signals", true)];

/// What is traced.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    /// The same signal in each instance of its module, the one to show first.
    pub paths: Vec<String>,
    /// Its path without a part of it that was chosen (`top.x` for `top.x[3:0]`).
    pub signal: Option<String>,
    pub of: Signal,
    pub place: Option<Place>,
    /// The instance whose paths are to come first.
    pub prefer: Option<String>,
}

#[derive(Clone, Debug)]
struct Row {
    paths: Vec<String>,
    signal: String,
    label: String,
    place: Option<Place>,
    /// Where it is connected to the row above it.
    sites: Vec<Place>,
    constant: bool,
    /// The paths of the rows above it and its own.
    chain: Vec<String>,
}

#[derive(Default)]
pub struct Trace {
    shown: Option<Start>,
    rows: HashMap<String, Row>,
    gen: i64,
    /// The last question for a whole trace, and for endpoints.
    asked: u64,
    ends: u64,
}

impl Trace {
    pub fn path(&self, id: &str) -> Option<String> {
        self.rows.get(id).map(|r| r.paths[0].clone())
    }

    pub fn direction(&self) -> Signal {
        self.shown.as_ref().map_or(Signal::Drivers, |s| s.of)
    }

    pub fn prefer(&self) -> Option<String> {
        self.shown.as_ref()?.prefer.clone()
    }
}

/// A path without its last name, and that name: at the last `.` or `::` that isn't in brackets.
fn parts(path: &str) -> (&str, &str) {
    let (mut depth, mut at) = (0, None);
    for (i, c) in path.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            '.' if depth == 0 => at = Some((i, i + 1)),
            ':' if depth == 0 && path[i..].starts_with("::") => at = Some((i, i + 2)),
            _ => {}
        }
    }
    at.map_or(("", path), |(end, start)| (&path[..end], &path[start..]))
}

fn name(path: &str) -> &str {
    parts(path).1
}

/// The instance that a signal is in.
fn instance(path: &str) -> &str {
    parts(path).0
}

/// An instance without the design's top in its path, if it isn't that itself.
fn inside_top(instance: &str) -> &str {
    instance.split_once('.').map_or(instance, |(_, rest)| rest)
}

/// Without the part of it that was chosen.
fn plain(path: &str) -> &str {
    let from = path.len() - name(path).len();
    path[from..].find('[').map_or(path, |at| &path[..from + at])
}

fn texts(value: &Value) -> Vec<String> {
    list(value).filter_map(text).collect()
}

fn is_constant(entry: &Value) -> bool {
    entry["constant"] == true
}

/// It is connected in this way only.
fn only(entry: &Value, kind: &str) -> bool {
    let sites = &entry["sites"];
    list(sites).next().is_some() && list(sites).all(|s| s["kind"] == kind)
}

/// It counts as a step. (That there is a clock is no news.)
fn counts(entry: &Value, of: Signal) -> bool {
    !is_constant(entry) && !(of == Signal::Drivers && only(entry, "clock"))
}

/// The entries of an answer, each once, in the order of their paths.
fn entries(answer: &Value) -> Vec<&Value> {
    let mut by_path = BTreeMap::new();
    for entry in list(answer) {
        if let Some(path) = entry["path"].as_str() {
            by_path.entry(path).or_insert(entry);
        }
    }
    by_path.into_values().collect()
}

/// What says where a trace or a walk starts.
fn start(paths: &[String], prefer: Option<&String>, of: Signal) -> Value {
    let mut out = match paths {
        [one] => json!({ "path": one }),
        _ => json!({ "paths": paths }),
    };
    if let (Some(prefer), true) = (prefer, paths.len() > 1) {
        out["prefer"] = json!(prefer);
    }
    out["direction"] = json!(name_of(of));
    out
}

impl Design {
    pub(super) fn no_trace(&mut self) {
        self.trace.gen += 1;
        let message = Some("Go to a signal and type :TraceDrivers or :TraceLoads".into());
        self.did.push(Do::Tree(TreeSet { view: TRACE.into(), gen: self.trace.gen, message, menu: true, ..TreeSet::default() }));
    }

    /// Only svtrace knows this.
    fn needs_svtrace(&mut self) -> bool {
        let there = self.has(SVTRACE, "svtrace.step");
        if !there {
            self.complain("This needs svtrace, which isn't running: it starts for a project with a .slang folder in it");
        }
        there
    }

    /// The rows for `answer` under the row `above`, and what comes after each as far as that is
    /// known. `open`: the row is new, so a chain of single steps shows at once.
    fn steps(&mut self, answer: &Value, above: &str, of: Signal, open: bool) -> Vec<TreeNode> {
        let Some(Row { paths: from, chain, .. }) = self.trace.rows.get(above).cloned() else { return Vec::new() };
        let entries = entries(answer);
        let mut out = Vec::new();
        for entry in &entries {
            out.push((text(&entry["signal"]), is_constant(entry), self.step(entry, above, &from, &chain, of, open)));
        }
        // (A clock or a constant doesn't make many of a few.)
        let real: Vec<&str> = entries.iter().filter(|e| counts(e, of)).map(|e| instance(e["signal"].as_str().or(e["path"].as_str()).unwrap_or_default())).collect();
        if real.len() <= MANY || real.iter().all(|i| *i == real[0]) {
            return out.into_iter().map(|(.., node)| node).collect();
        }
        let mut groups: BTreeMap<String, Vec<TreeNode>> = BTreeMap::new();
        let mut constants = Vec::new();
        for (signal, constant, node) in out {
            if constant {
                constants.push(node);
            } else {
                let signal = signal.unwrap_or_else(|| self.trace.path(&node.id).unwrap_or_default());
                groups.entry(instance(&signal).to_owned()).or_default().push(node);
            }
        }
        let group = |(path, children): (String, Vec<TreeNode>)| {
            let (icon, color, ..) = hierarchy::look("Instance", "");
            // (What it is in tells two of the same name apart.)
            let around = instance(inside_top(&path));
            let hint = [children.len().to_string(), around.to_owned()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
            TreeNode { id: format!("{above}>@{path}"), label: name(&path).into(), hint, tooltip: path, icon: icon.into(), fg: Some(color), folder: true, children, ..TreeNode::default() }
        };
        groups.into_iter().map(group).chain(constants).collect()
    }

    fn step(&mut self, entry: &Value, above: &str, from: &[String], chain: &[String], of: Signal, open: bool) -> TreeNode {
        let path = text(&entry["path"]).unwrap_or_default();
        let signal = text(&entry["signal"]).unwrap_or_else(|| plain(&path).to_owned());
        let id = format!("{above}>{path}");
        let paths = Some(texts(&entry["paths"])).filter(|p| !p.is_empty()).unwrap_or_else(|| vec![path.clone()]);
        let constant = is_constant(entry);
        let around = entry["loop"].as_bool().unwrap_or_else(|| chain.contains(&path));
        // How many there are after it, and which of the instances above it is for: a narrow side
        // bar cuts the end.
        let mut hint = Vec::new();
        if around {
            hint.push("loop".to_owned());
        } else {
            hint.extend(entry["count"].as_u64().filter(|n| *n > 0).map(|n| n.to_string()));
        }
        let mut tooltip = paths.join("\n");
        let own = inside_top(instance(&signal));
        let mut split = None;
        let some = texts(&entry["from"]);
        if !some.is_empty() && some.len() < from.len() {
            let mut names: Vec<&str> = Vec::new();
            some.iter().map(|f| inside_top(instance(f))).for_each(|n| if !names.contains(&n) { names.push(n) });
            let which = if some.len() == 1 { name(names[0]).to_owned() } else { format!("{} of {}", some.len(), from.len()) };
            tooltip = format!("{path}\n{}", names.join(", "));
            hint.push(which.clone());
            split = Some(which);
        }
        if paths.len() == 1 && !own.is_empty() && split.as_deref() != Some(name(own)) {
            hint.push(name(own).to_owned());
        }
        let group = if constant {
            "constant"
        } else if of == Signal::Drivers && only(entry, "clock") {
            "clock"
        } else if only(entry, "control") {
            "control"
        } else {
            ""
        };
        let next = Some(entry["next"].clone()).filter(|n| n.is_array() && !around && !constant);
        let row = Row {
            label: name(&path).to_owned(),
            place: self.place(&entry["location"]),
            sites: list(&entry["sites"]).filter_map(|s| self.place(&s["location"])).collect(),
            constant,
            chain: chain.iter().chain(&paths).cloned().collect(),
            signal,
            paths,
        };
        let (icon, color, ..) = hierarchy::look(if constant { "Param" } else { "Logic" }, "");
        let mut node = TreeNode {
            id: id.clone(),
            label: row.label.clone(),
            hint: hint.join(" · "),
            tooltip,
            icon: icon.into(),
            fg: Some(color),
            expandable: !around && !constant && entry["total"].as_u64() != Some(0),
            group: group.into(),
            open: open && next.is_some(),
            ..TreeNode::default()
        };
        self.trace.rows.insert(id.clone(), row);
        if let Some(next) = next {
            node.children = self.steps(&next, &id, of, open);
        }
        node
    }

    /// Show what drives a signal, or reads it.
    pub(super) fn start_trace(&mut self, what: Start) {
        self.trace_again(what, true);
    }

    /// `new`: it isn't the one that shows, read again. That stays as open as it is.
    fn trace_again(&mut self, what: Start, new: bool) {
        if !self.needs_svtrace() {
            return;
        }
        let asked = self.newer_trace();
        let mut question = start(&what.paths, what.prefer.as_ref(), what.of);
        (question["ancestors"], question["follow"]) = (json!([]), json!(true));
        self.ask(SVTRACE, "svtrace.step", json!([question]), move |d, answer| {
            if d.trace.asked != asked {
                return;
            }
            let answer = match answer {
                Ok(answer) => answer,
                Err(why) => return d.complain(why),
            };
            let path = what.paths[0].clone();
            let row = Row {
                signal: what.signal.clone().unwrap_or_else(|| plain(&path).to_owned()),
                label: name(&path).to_owned(),
                place: what.place.clone(),
                sites: Vec::new(),
                constant: false,
                chain: what.paths.clone(),
                paths: what.paths.clone(),
            };
            let label = row.label.clone();
            d.trace.rows = HashMap::from([(path.clone(), row)]);
            let children = d.steps(&answer, &path, what.of, new);
            let count = entries(&answer).into_iter().filter(|e| counts(e, what.of)).count();
            let title = if what.of == Signal::Drivers { "Drivers" } else { "Loads" };
            let several = if what.paths.len() > 1 { format!(" · {} instances", what.paths.len()) } else { String::new() };
            let (icon, color, ..) = hierarchy::look("Logic", "");
            let root = TreeNode {
                id: path.clone(),
                label,
                hint: format!("{title} · {count}{several}"),
                tooltip: what.paths.join("\n"),
                icon: icon.into(),
                fg: Some(color),
                open: new,
                children,
                ..TreeNode::default()
            };
            d.trace.gen += 1;
            d.trace.shown = Some(what);
            d.did.push(Do::Tree(TreeSet { view: TRACE.into(), gen: d.trace.gen, nodes: vec![root], expand: Some(1), menu: true, ..TreeSet::default() }));
            if new {
                d.did.push(Do::Select { view: TRACE, id: path, path: Vec::new() });
                d.did.push(Do::Show(TRACE));
            }
        });
    }

    fn newer_trace(&mut self) -> u64 {
        self.last_id += 1;
        self.trace.asked = self.last_id;
        self.last_id
    }

    /// A row was opened.
    pub(super) fn trace_on(&mut self, id: &str, gen: i64) {
        let (id, of) = (id.to_owned(), self.trace.direction());
        let Some(row) = self.trace.rows.get(&id).filter(|_| self.trace.gen == gen) else { return };
        let mut question = start(&row.paths, self.trace.prefer().as_ref(), of);
        (question["ancestors"], question["follow"]) = (json!(row.chain), json!(true));
        self.ask(SVTRACE, "svtrace.step", json!([question]), move |d, answer| {
            if d.trace.gen != gen {
                return;
            }
            let nodes = match answer {
                Ok(answer) => d.steps(&answer, &id, of, true),
                Err(why) => {
                    d.complain(why);
                    Vec::new()
                }
            };
            d.did.push(Do::Tree(TreeSet { view: TRACE.into(), gen, parent: Some(id), nodes, ..TreeSet::default() }));
        });
    }

    /// The same signal the other way.
    pub(super) fn switch(&mut self) {
        let Some(mut shown) = self.trace.shown.clone() else { return };
        shown.of = if shown.of == Signal::Drivers { Signal::Loads } else { Signal::Drivers };
        self.trace_again(shown, false);
    }

    /// The design is read again from its files, and traced again.
    pub(super) fn refresh_trace(&mut self) {
        let Some(shown) = self.trace.shown.clone() else { return };
        self.reload(move |d| {
            if d.trace.shown.as_ref() == Some(&shown) {
                d.trace_again(shown, false);
            }
        });
    }

    /// To where a row is connected to the one above it, or where the signal is.
    pub(super) fn accept_step(&mut self, id: &str, stay: bool) {
        let Some(row) = self.trace.rows.get(id).cloned() else { return };
        let places = if row.sites.is_empty() { row.place.into_iter().collect() } else { row.sites };
        self.go_to(format!("Connections of {}", row.label), places, stay);
    }

    pub(super) fn menu_of_step(&self, id: &str) -> Vec<(&'static str, Op)> {
        // (The name of an instance has none.)
        let Some(row) = self.trace.rows.get(id) else { return Vec::new() };
        let path = &row.paths[0];
        let mut items = vec![("Copy Path", Op::Copy(path.clone()))];
        if row.signal != *path {
            items.push(("Copy Signal Path", Op::Copy(row.signal.clone())));
        }
        if !row.sites.is_empty() {
            items.extend(row.place.clone().map(|p| ("Go to Declaration", Op::Open(p))));
        }
        if !row.constant {
            for (name, of) in [("Trace Drivers", Signal::Drivers), ("Trace Loads", Signal::Loads)] {
                items.push((name, Op::Trace { path: path.clone(), signal: row.signal.clone(), of, place: row.place.clone() }));
            }
            items.push(("Endpoints…", Op::Endpoints(row.paths.clone())));
            items.push(("Show in Hierarchy", Op::Reveal(row.signal.clone())));
        }
        items
    }

    // At the cursor.

    /// The signal at the cursor, in each instance of the module: `then` has their paths, that of
    /// the instance that is looked at first, and the signal's own.
    fn signal_here(&mut self, then: impl FnOnce(&mut Design, Vec<String>, Option<String>) + 'static) {
        if !self.needs_svtrace() {
            return;
        }
        self.ask_here(SVTRACE, "svtrace.atCursor", move |d, answer| {
            let mut all: Vec<(String, Option<String>)> = list(&answer).filter_map(|i| Some((text(&i["path"])?, text(&i["signal"])))).collect();
            if all.is_empty() {
                return d.say("There is no signal of the design here");
            }
            let own = d.active.as_ref().map(|a| format!("{a}."));
            all.sort_by_key(|(path, _)| !own.as_ref().is_some_and(|own| path.starts_with(own)));
            let signal = all[0].1.clone();
            then(d, all.into_iter().map(|(path, _)| path).collect(), signal);
        });
    }

    pub(super) fn trace_here(&mut self, of: Signal, here: Option<Place>) {
        self.signal_here(move |d, paths, signal| {
            let prefer = d.active.clone().filter(|_| paths.len() > 1);
            d.start_trace(Start { paths, signal, of, place: here, prefer });
        });
    }

    pub(super) fn endpoints_here(&mut self, of: Signal) {
        self.signal_here(move |d, paths, _| {
            let prefer = d.active.clone();
            d.endpoints_of(paths, of, prefer);
        });
    }

    /// Where a signal is made or used in the end, past the wires.
    pub(super) fn endpoints_of(&mut self, paths: Vec<String>, of: Signal, prefer: Option<String>) {
        if !self.needs_svtrace() {
            return;
        }
        self.last_id += 1;
        let asked = self.last_id;
        self.trace.ends = asked;
        self.ask(SVTRACE, "svtrace.endpoints", json!([start(&paths, prefer.as_ref(), of)]), move |d, answer| {
            if d.trace.ends != asked {
                return;
            }
            let places: Vec<Place> = match answer {
                Ok(answer) => list(&answer).filter_map(|l| d.place(l)).collect(),
                Err(why) => return d.complain(why),
            };
            let (what, none) = match of {
                Signal::Drivers => ("Driver endpoints", "Nothing drives"),
                Signal::Loads => ("Load endpoints", "Nothing reads"),
            };
            let name = name(&paths[0]);
            if places.is_empty() {
                return d.say(format!("{none} {name}"));
            }
            d.go_to(format!("{what} of {name}"), places, false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_a_path() {
        assert_eq!(parts("top.u[0].x[3:0]"), ("top.u[0]", "x[3:0]"));
        assert_eq!(parts("pkg::x"), ("pkg", "x"));
        assert_eq!(parts("top"), ("", "top"));
        assert_eq!(plain("top.u[0].x[3:0]"), "top.u[0].x");
        assert_eq!(plain("top.u[0].x"), "top.u[0].x");
        assert_eq!((inside_top("top.a.b"), inside_top("top")), ("a.b", "top"));
    }
}
