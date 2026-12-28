//! The view HIERARCHY: the instances of a design, and what is in each. Its rows are asked for as
//! they are opened. A row's id is its path in the design.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use ed_proto::Signal;
use lists::{TreeNode, TreeSet};
use serde_json::{json, Value};

use super::{list, text, Design, Do, Op, Place, HIERARCHY, SLANG, SVTRACE};

const SCOPE: &str = "slang.getScope";
const SCOPES: &str = "slang.getScopes";
/// The design may not be read yet when it is first asked for.
const AGAIN: Duration = Duration::from_millis(1500);

/// What the Filter menu hides, in its order.
pub const FILTERS: [(&str, &str); 7] = [
    ("instance", "Instances"),
    ("scope", "Scopes"),
    ("interface", "Interface Ports"),
    ("package", "Packages"),
    ("port", "Ports"),
    ("param", "Parameters"),
    ("signal", "Signals"),
];

/// How a kind of part is drawn, its filter, and whether there can be something in it.
pub(super) fn look(kind: &str, says: &str) -> (&'static str, u32, &'static str, bool) {
    match kind {
        "Instance" | "InstanceArray" => ("mod", 0xefbd5d, "instance", true),
        "Scope" | "ScopeArray" => ("gen", 0x41a7fc, "scope", true),
        "InterfacePort" | "InterfacePortArray" => ("int", 0x34bfd0, "interface", true),
        "Package" => ("pkg", 0xf48fb1, "package", true),
        "Port" if says.starts_with("input") => ("in", 0x8bcd5b, "port", false),
        "Port" if says.starts_with("output") => ("out", 0xf65866, "port", false),
        "Port" => ("io", 0x34bfd0, "port", false),
        "Param" => ("par", 0xc75ae8, "param", false),
        "Logic" => ("sig", 0xdd9046, "signal", false),
        "Reg" => ("reg", 0xdd9046, "signal", false),
        _ => ("?", 0x888888, "", false),
    }
}

#[derive(Clone, Debug, Default)]
struct Part {
    kind: String,
    /// The one it is in.
    parent: Option<String>,
    /// Where it is defined, and where it is put in there.
    declared: Option<Place>,
    placed: Option<Place>,
    value: Option<String>,
    /// What is in it was asked for.
    loaded: bool,
}

#[derive(Default)]
pub struct Hierarchy {
    /// By path.
    parts: HashMap<String, Part>,
    /// Which roots there are: what was asked before the last ones is of no interest.
    gen: i64,
    loading: u64,
    revealing: u64,
}

impl Hierarchy {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn path(&self, id: &str) -> Option<String> {
        self.parts.contains_key(id).then(|| id.to_owned())
    }

    fn kind(&self, path: Option<&str>) -> &str {
        path.and_then(|p| self.parts.get(p)).map_or("", |p| &p.kind)
    }

    /// The instance that `path` is, or is in.
    fn instance(&self, path: &str) -> Option<String> {
        let mut at = Some(path.to_owned());
        while let Some(path) = at {
            let part = self.parts.get(&path)?;
            if part.kind == "Instance" {
                return Some(path);
            }
            at = part.parent.clone();
        }
        None
    }

    fn above(&self, path: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = self.parts.get(path).and_then(|p| p.parent.clone());
        while let Some(path) = at {
            at = self.parts.get(&path).and_then(|p| p.parent.clone());
            out.insert(0, path);
        }
        out
    }
}

/// `x` in `top` is `top.x`, `[0]` in it `top[0]`, and in a package `x` is `pkg::x`.
fn join(parent: Option<&str>, kind: &str, name: &str) -> String {
    match parent {
        None => name.to_owned(),
        Some(parent) if name.starts_with('[') => format!("{parent}{name}"),
        Some(parent) if kind == "Package" => format!("{parent}::{name}"),
        Some(parent) => format!("{parent}.{name}"),
    }
}

/// The names in a path, with `[0]` one of its own.
fn split(path: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut name = String::new();
    let mut rest = path.chars().peekable();
    while let Some(c) = rest.next() {
        match c {
            '.' => out.push(std::mem::take(&mut name)),
            ':' if rest.next_if_eq(&':').is_some() => out.push(std::mem::take(&mut name)),
            '[' => {
                out.push(std::mem::replace(&mut name, "[".into()));
            }
            ']' => {
                name.push(']');
                out.push(std::mem::take(&mut name));
            }
            c => name.push(c),
        }
    }
    out.push(name);
    out.retain(|n| !n.is_empty());
    out
}

/// A step of what `slang.getScopes` says: what is in the scope.
fn inside(steps: &Value, at: usize) -> Option<&Value> {
    Some(&steps.get(at)?["children"]).filter(|c| c.is_array())
}

impl Design {
    /// The rows for what is in `parent`, which are known then.
    fn parts(&mut self, raw: &Value, parent: Option<&str>) -> Vec<TreeNode> {
        let mut out = Vec::new();
        let kind_of_parent = self.hierarchy.kind(parent).to_owned();
        for raw in list(raw) {
            let name = text(&raw["instName"]).unwrap_or_default();
            let path = join(parent, &kind_of_parent, &name);
            let (kind, says) = (text(&raw["kind"]).unwrap_or_default(), text(&raw["type"]));
            let (icon, color, group, expandable) = look(&kind, says.as_deref().unwrap_or_default());
            let value = text(&raw["value"]);
            let module = text(&raw["declName"]).filter(|_| matches!(&*kind, "Instance" | "InstanceArray"));
            let tooltip = match &value {
                Some(value) if kind == "Param" => format!("{name} = {value}"),
                _ => says.clone().unwrap_or_default(),
            };
            let inner = list(&raw["children"]).next().is_some();
            let part = Part {
                parent: parent.map(str::to_owned),
                declared: self.place(&raw["declLoc"]),
                placed: self.place(&raw["instLoc"]),
                loaded: inner || self.hierarchy.parts.get(&path).is_some_and(|p| p.loaded),
                value: value.filter(|_| kind == "Param"),
                kind,
            };
            self.hierarchy.parts.insert(path.clone(), part);
            let children = if inner { self.parts(&raw["children"], Some(&path)) } else { Vec::new() };
            out.push(TreeNode {
                id: path,
                label: name,
                hint: module.or(says).unwrap_or_default(),
                icon: icon.into(),
                fg: Some(color),
                tooltip,
                expandable,
                group: group.into(),
                children,
                ..TreeNode::default()
            });
        }
        out
    }

    fn merge_parts(&mut self, parent: Option<&str>, nodes: Vec<TreeNode>) {
        if let Some(part) = parent.and_then(|p| self.hierarchy.parts.get_mut(p)) {
            part.loaded = true;
        }
        self.did.push(Do::Tree(TreeSet { view: HIERARCHY.into(), gen: self.hierarchy.gen, parent: parent.map(str::to_owned), nodes, menu: true, merge: true, ..TreeSet::default() }));
    }

    fn set_roots(&mut self, nodes: Vec<TreeNode>, message: Option<String>) {
        self.hierarchy.gen += 1;
        self.did.push(Do::Tree(TreeSet { view: HIERARCHY.into(), gen: self.hierarchy.gen, nodes, message, expand: Some(1), menu: true, ..TreeSet::default() }));
    }

    fn newer(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Ask for the roots, `again` times more if there is no design yet.
    pub(super) fn load(&mut self, again: u32) {
        let loading = self.newer();
        self.hierarchy.loading = loading;
        if self.hierarchy.is_empty() {
            self.set_roots(Vec::new(), Some("Loading…".into()));
        }
        self.ask_scope(SCOPES, "", move |d, answer| {
            if d.hierarchy.loading != loading {
                return;
            }
            d.hierarchy.parts.clear();
            match answer {
                Ok(steps) => {
                    let nodes = inside(&steps, 0).cloned().map(|c| d.parts(&c, None)).unwrap_or_default();
                    let none = nodes.is_empty().then(|| "No design".into());
                    d.set_roots(nodes, none);
                }
                Err(why) => {
                    d.set_roots(Vec::new(), Some(format!("No design: {why}")));
                    if again > 0 {
                        d.after(AGAIN, move |d| if d.hierarchy.loading == loading { d.load(again - 1) });
                    }
                }
            }
        });
    }

    pub(super) fn load_children(&mut self, path: &str, gen: i64) {
        let path = path.to_owned();
        self.ask_scope(SCOPE, &path.clone(), move |d, answer| {
            let nodes = match answer {
                Ok(raw) if d.hierarchy.gen == gen => d.parts(&raw, Some(&path)),
                Ok(_) => return,
                Err(why) => {
                    d.complain(why);
                    Vec::new()
                }
            };
            if let Some(part) = d.hierarchy.parts.get_mut(&path) {
                part.loaded = true;
            }
            d.did.push(Do::Tree(TreeSet { view: HIERARCHY.into(), gen, parent: Some(path), nodes, ..TreeSet::default() }));
        });
    }

    /// The design is read again from its files, and shown again.
    pub(super) fn refresh_all(&mut self, open: Vec<String>) {
        self.reload(move |d| d.refresh(open));
    }

    /// svtrace reads the files again, if it runs.
    pub(super) fn reload(&mut self, then: impl FnOnce(&mut Design) + 'static) {
        if !self.has(SVTRACE, "svtrace.reload") {
            return then(self);
        }
        // (If they can't be read it says so itself, and goes on with what it had.)
        self.ask(SVTRACE, "svtrace.reload", json!([]), |d, _| then(d));
    }

    /// Ask for the roots again, and for what is in the rows that are open, which stay open. What
    /// is in the others is asked for when they are opened.
    pub(super) fn refresh(&mut self, open: Vec<String>) {
        if self.hierarchy.is_empty() {
            return self.load(0);
        }
        let loading = self.newer();
        self.hierarchy.loading = loading;
        self.ask_scope(SCOPES, "", move |d, answer| {
            if d.hierarchy.loading != loading {
                return;
            }
            let nodes = match &answer {
                Ok(steps) => inside(steps, 0).map(|c| d.parts(c, None)).unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            if nodes.is_empty() {
                d.hierarchy.parts.clear();
                let why = answer.err().map_or("No design".into(), |why| format!("No design: {why}"));
                return d.set_roots(Vec::new(), Some(why));
            }
            // (Those further out first: the others are in them.)
            let mut known: Vec<String> = d.hierarchy.parts.iter().filter(|(_, p)| p.loaded).map(|(path, _)| path.clone()).collect();
            known.sort_by_key(|p| (split(p).len(), p.clone()));
            d.merge_parts(None, nodes);
            let open: HashSet<String> = open.into_iter().collect();
            for path in known {
                if !open.contains(&path) {
                    if let Some(part) = d.hierarchy.parts.get_mut(&path) {
                        part.loaded = false;
                    }
                    d.did.push(Do::Tree(TreeSet { view: HIERARCHY.into(), gen: d.hierarchy.gen, parent: Some(path), merge: true, ..TreeSet::default() }));
                    continue;
                }
                d.ask_scope(SCOPE, &path.clone(), move |d, answer| {
                    if let (Ok(raw), true) = (answer, d.hierarchy.loading == loading) {
                        let nodes = d.parts(&raw, Some(&path));
                        d.merge_parts(Some(&path), nodes);
                    }
                });
            }
        });
    }

    /// The parts along a path, with what is in each of them: `None` for the roots. The path has
    /// more names than were found if the design has no such part.
    fn along(&mut self, path: &str, steps: &Value) -> (Vec<String>, bool, Vec<(Option<String>, Vec<TreeNode>)>) {
        let names = split(path);
        let (mut found, mut levels): (Vec<String>, Vec<_>) = Default::default();
        let mut at = 0;
        while at < names.len() {
            let Some(raw) = inside(steps, at) else { break };
            let parent = found.last().cloned();
            let nodes = self.parts(raw, parent.as_deref());
            let whole = names.get(at + 1).filter(|n| n.starts_with('[')).map(|n| format!("{}{n}", names[at]));
            // (An array can have one level, `x[0]`, or two.)
            let one = nodes.iter().find(|n| n.label == names[at]).map(|n| (n.id.clone(), 1));
            let next = one.or_else(|| nodes.iter().find(|n| Some(&n.label) == whole.as_ref()).map(|n| (n.id.clone(), 2)));
            levels.push((parent, nodes));
            let Some((id, count)) = next else { break };
            found.push(id);
            at += count;
        }
        let complete = at >= names.len() && !found.is_empty();
        if let (true, Some(raw)) = (complete, inside(steps, at)) {
            let nodes = self.parts(raw, found.last().map(String::as_str));
            levels.push((found.last().cloned(), nodes));
        }
        (found, complete, levels)
    }

    /// Select the row for `path`. If there is none, the last one on the way there. `asked`: the
    /// user did, so what goes wrong is said.
    pub(super) fn reveal(&mut self, path: &str, asked: bool) {
        let revealing = self.newer();
        self.hierarchy.revealing = revealing;
        let path = path.to_owned();
        self.ask_scope(SCOPES, &path.clone(), move |d, answer| {
            if d.hierarchy.revealing != revealing {
                return;
            }
            let steps = match answer {
                Ok(steps) => steps,
                Err(why) if asked => return d.complain(why),
                Err(_) => return,
            };
            let (found, complete, levels) = d.along(&path, &steps);
            for (parent, nodes) in levels {
                // (Without rows it would be asked for again.)
                if !nodes.is_empty() {
                    d.merge_parts(parent.as_deref(), nodes);
                }
            }
            if !complete && asked {
                d.say(format!("The hierarchy has no {path}"));
            }
            if let Some(id) = found.last().cloned() {
                let path = d.hierarchy.above(&id);
                d.did.push(Do::Select { view: HIERARCHY, id, path });
            }
        });
    }

    /// This instance is the one that is looked at.
    fn activate(&mut self, path: String) {
        self.active = Some(path.clone());
        if self.has(SLANG, "slang.setActiveInstance") {
            self.ask(SLANG, "slang.setActiveInstance", json!([path]), |_, _| {});
        }
    }

    /// An instance's module, or where something else is.
    pub(super) fn accept_part(&mut self, path: &str, stay: bool) {
        let Some(part) = self.hierarchy.parts.get(path).cloned() else { return };
        if let Some(instance) = self.hierarchy.instance(path) {
            self.activate(instance);
        }
        let own = part.declared.clone().filter(|_| part.kind == "Instance");
        match own.or(part.placed).or(part.declared) {
            Some(place) => self.did.push(Do::Open { place, stay }),
            None if self.has(SLANG, "slang.showHierLocation") => {
                self.ask_slang("slang.showHierLocation", json!([{ "hierPath": path, "takeFocus": !stay }]), |_, _| {});
            }
            None => self.say(format!("Where {path} is isn't known")),
        }
    }

    pub(super) fn menu_of_part(&self, path: &str) -> Vec<(&'static str, Op)> {
        let Some(part) = self.hierarchy.parts.get(path) else { return Vec::new() };
        let mut items = vec![("Copy Path", Op::Copy(path.to_owned()))];
        items.extend(part.value.clone().map(|v| ("Copy Value", Op::Copy(v))));
        items.extend(part.placed.as_ref().map(|p| ("Copy File Path", Op::Copy(p.path.to_string_lossy().into_owned()))));
        items.extend(part.declared.clone().map(|p| ("Go to Declaration", Op::Open(p))));
        if part.kind == "Instance" {
            items.extend(part.placed.clone().map(|p| ("Go to Instantiation", Op::Open(p))));
        }
        if matches!(&*part.kind, "Port" | "Logic" | "Reg") {
            for (name, of) in [("Trace Drivers", Signal::Drivers), ("Trace Loads", Signal::Loads)] {
                items.push((name, Op::Trace { path: path.to_owned(), signal: path.to_owned(), of, place: part.placed.clone() }));
            }
        }
        items
    }

    // Looking for a part.

    pub(super) fn search(&mut self) {
        const TITLE: &str = "Search the design";
        // (Which finds instances too, as it is typed.)
        if self.has(SLANG, "slang.searchHierarchy") {
            return self.choose(TITLE, Vec::new(), Some("Type to search the design"), |d, i| {
                if let Some(path) = d.found.1.get(i).cloned() {
                    d.show_part(&path);
                }
            });
        }
        self.ask(SVTRACE, "svtrace.listSignals", json!([]), |d, answer| match answer {
            Ok(all) => {
                let paths: Vec<String> = list(&all).filter_map(text).collect();
                if paths.is_empty() {
                    return d.say("The design has no signals");
                }
                let rows = paths.iter().map(|p| (p.clone(), String::new())).collect();
                d.choose(TITLE, rows, None, move |d, i| d.show_part(&paths[i]));
            }
            Err(why) => d.complain(why),
        });
    }

    fn show_part(&mut self, path: &str) {
        self.did.push(Do::Show(HIERARCHY));
        self.reveal(path, true);
    }

    /// Something else is typed in the live list.
    pub fn query(&mut self, gen: i64, typed: &str) {
        self.ask(SLANG, "slang.searchHierarchy", json!([typed]), move |d, answer| {
            if gen < d.found.0 {
                return;
            }
            let answer = answer.unwrap_or_else(|why| {
                d.complain(why);
                Value::Null
            });
            let items: Vec<(String, String)> = list(&answer["matches"]).filter_map(|m| Some((text(&m["path"])?, text(&m["description"]).unwrap_or_default()))).collect();
            d.found = (gen, items.iter().map(|(path, _)| path.clone()).collect());
            d.did.push(Do::Found { gen, items });
        });
    }

    // Up.

    /// To where the instance is that this file's module is looked at as.
    pub(super) fn up(&mut self, here: Option<Place>) {
        let Some(here) = here else { return self.complain("This file has no name yet") };
        let Some(active) = self.active.clone() else { return self.ask_which(here) };
        self.ask_scope(SCOPES, &active.clone(), move |d, answer| {
            let known = answer.is_ok_and(|steps| {
                let (found, complete, _) = d.along(&active, &steps);
                complete && found.last().and_then(|p| d.hierarchy.parts[p].declared.as_ref()).is_some_and(|p| same(&p.path, &here.path))
            });
            if known { d.climb(active, None) } else { d.ask_which(here) }
        });
    }

    /// Up from one of the instances of the module at the cursor.
    fn ask_which(&mut self, here: Place) {
        if !self.runs(SLANG) {
            return self.complain("Which instance this is isn't known: choose one in the hierarchy first");
        }
        if !self.needs_slang("slang.getInstancesOfModule") {
            return;
        }
        self.ask_slang("slang.getModulesInFile", json!([here.path]), move |d, modules| {
            let modules: Vec<String> = list(&modules).filter_map(text).collect();
            let source = std::fs::read(&here.path).map(|t| String::from_utf8_lossy(&t).into_owned()).unwrap_or_default();
            let Some(module) = module_at(&source, here.start.0 as usize, &modules) else { return d.say("There is no module in this file") };
            d.ask_slang("slang.getInstancesOfModule", json!([module]), move |d, instances| {
                let all: Vec<(String, Option<Place>)> = list(&instances).filter_map(|i| Some((text(&i["instPath"])?, d.place(&i["instLoc"])))).collect();
                match &all[..] {
                    [] => d.say(format!("There is no instance of {module}")),
                    [(path, place)] => d.climb(path.clone(), place.clone()),
                    _ => {
                        let rows = all.iter().map(|(p, _)| (p.clone(), String::new())).collect();
                        d.choose("Go up from which instance?", rows, None, move |d, i| {
                            let (path, place) = all[i].clone();
                            d.climb(path, place);
                        });
                    }
                }
            });
        });
    }

    /// Go to where the instance `path` is, in the instance around it, which is the one to look at
    /// then.
    fn climb(&mut self, path: String, place: Option<Place>) {
        self.ask_scope(SCOPES, &path.clone(), move |d, answer| {
            let steps = match answer {
                Ok(steps) => steps,
                Err(why) => return d.complain(why),
            };
            let (found, complete, _) = d.along(&path, &steps);
            if !complete {
                return d.complain(format!("The design has no {path}"));
            }
            let own = found.last().and_then(|p| d.hierarchy.parts.get(p)).cloned().unwrap_or_default();
            let Some(around) = own.parent.as_deref().and_then(|p| d.hierarchy.instance(p)) else {
                return d.say(format!("{path} is at the top: there is nothing above it"));
            };
            let Some(place) = place.or(own.placed) else { return d.complain(format!("Where {path} is isn't known")) };
            d.activate(around.clone());
            d.did.push(Do::Open { place, stay: false });
            d.reveal(&around, false);
        });
    }
}

fn same(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().is_ok_and(|a| b.canonicalize().is_ok_and(|b| a == b))
}

/// Which of the `modules` of a file `line` is in: the last that starts there or before, or else
/// the first.
fn module_at(source: &str, line: usize, modules: &[String]) -> Option<String> {
    let starts = |line: &str| {
        let mut words = line.split(|c: char| c.is_whitespace() || matches!(c, ';' | '(' | '#')).filter(|w| !w.is_empty());
        let keyword = words.next()?;
        let name = words.find(|w| !matches!(*w, "automatic" | "static"))?;
        matches!(keyword, "module" | "macromodule" | "interface" | "program").then(|| modules.iter().find(|m| *m == name))?
    };
    source.lines().take(line + 1).filter_map(starts).last().or(modules.first()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_have_names_and_indexes() {
        assert_eq!(split("top.gl[1].u.x"), ["top", "gl", "[1]", "u", "x"]);
        assert_eq!(split("pkg::x"), ["pkg", "x"]);
        assert_eq!(split("a[0][1]"), ["a", "[0]", "[1]"]);
        assert!(split("").is_empty());
        assert_eq!(join(Some("top.gl"), "ScopeArray", "[1]"), "top.gl[1]");
        assert_eq!(join(Some("pkg"), "Package", "x"), "pkg::x");
        assert_eq!(join(None, "", "top"), "top");
    }

    #[test]
    fn the_module_that_a_line_is_in() {
        let source = "// module not_this\nmodule one #(parameter W = 1) (\n);\nendmodule\n  module automatic two;\nendmodule\n";
        let modules = ["one".to_owned(), "two".to_owned()];
        let at = |line| module_at(source, line, &modules).unwrap();
        assert_eq!([0, 1, 3, 4, 9].map(at), ["one", "one", "one", "two", "two"]);
        assert_eq!(module_at(source, 0, &[]), None);
    }
}
