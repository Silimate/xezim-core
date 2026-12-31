//! IEEE 1800-2023 §23.6, §23.8: hierarchical names from SystemVerilog into
//! VHDL instances. VHDL's basic identifiers do not distinguish case (IEEE
//! 1076-2008 §15.4.2), so `u_hub.USB_Enable` names the port that the lowered
//! module calls `usb_enable`.

use std::collections::{BTreeMap, BTreeSet};

use super::foreign::lowered_name;
use crate::ast::decl::ModuleItem;
use crate::ast::{Description, Identifier};

/// What a name of a definition leads to.
enum Child {
    /// An instance of the definition named.
    Instance(String),
    /// A generate block.
    Block(Names),
}

/// The instances and generate blocks of a scope. A name has several where
/// the branches of a conditional generate share a label (§27.5); blocks
/// without a label are under the empty name.
#[derive(Default)]
struct Names(BTreeMap<String, Vec<Child>>);

struct Definition {
    names: Names,
    /// Lowered from VHDL.
    vhdl: bool,
}

/// The definitions of a design with VHDL in it and what they instantiate.
#[derive(Default)]
pub(crate) struct Paths {
    definitions: BTreeMap<String, Definition>,
    /// The definitions that instantiate each one.
    parents: BTreeMap<String, BTreeSet<String>>,
}

impl Names {
    fn add(&mut self, name: &str, child: Child) {
        self.0.entry(name.to_string()).or_default().push(child);
    }

    fn block(&mut self, label: Option<&str>, items: &[ModuleItem]) {
        let mut names = Names::default();
        names.items(items);
        if !names.0.is_empty() {
            self.add(label.unwrap_or_default(), Child::Block(names));
        }
    }

    fn items(&mut self, items: &[ModuleItem]) {
        for item in items {
            match item {
                ModuleItem::ModuleInstantiation(mi) => {
                    for i in &mi.instances {
                        self.add(&i.name.name, Child::Instance(mi.module_name.name.clone()));
                    }
                }
                ModuleItem::GenerateRegion(g) => self.items(&g.items),
                ModuleItem::GenerateIf(g) => {
                    for (i, (_, items)) in g.branches.iter().enumerate() {
                        let label = g.branch_labels.get(i).and_then(|l| l.as_deref());
                        self.block(label, items);
                    }
                }
                ModuleItem::GenerateFor(g) => self.block(g.name.as_deref(), &g.items),
                ModuleItem::GenerateCase(g) => {
                    for arm in &g.arms {
                        self.block(arm.label.as_deref(), &arm.items);
                    }
                }
                _ => {}
            }
        }
    }

    fn instantiated<'a>(&'a self, out: &mut BTreeSet<&'a str>) {
        for child in self.0.values().flatten() {
            match child {
                Child::Instance(definition) => {
                    out.insert(definition);
                }
                Child::Block(names) => names.instantiated(out),
            }
        }
    }

    /// What `name` leads to here or in a block inside.
    fn find<'a>(&'a self, name: &str, out: &mut Vec<&'a Child>) {
        out.extend(self.0.get(name).into_iter().flatten());
        for child in self.0.values().flatten() {
            if let Child::Block(names) = child {
                names.find(name, out);
            }
        }
    }
}

impl Paths {
    /// `None` for a design without VHDL.
    pub(crate) fn collect(descs: &[Description]) -> Option<Paths> {
        let lowered = |name: &Identifier| super::is_generated_span(name.span);
        let vhdl = |d: &Description| matches!(d, Description::Module(m) if lowered(&m.name));
        if !descs.iter().any(vhdl) {
            return None;
        }
        let mut paths = Paths::default();
        for d in descs {
            let (name, items) = match d {
                Description::Module(m) => (&m.name, &m.items),
                Description::Interface(m) => (&m.name, &m.items),
                Description::Program(m) => (&m.name, &m.items),
                _ => continue,
            };
            let mut names = Names::default();
            names.items(items);
            let mut children = BTreeSet::new();
            names.instantiated(&mut children);
            for child in children {
                let parents = paths.parents.entry(child.to_string()).or_default();
                parents.insert(name.name.clone());
            }
            let vhdl = lowered(name);
            let definition = Definition { names, vhdl };
            paths.definitions.insert(name.name.clone(), definition);
        }
        Some(paths)
    }

    /// Give the segments of `path`, a name written in the definition `from`,
    /// the spelling of the lowered modules that they lead through. Left as
    /// it is where the scopes its head can name (§23.8) do not agree.
    pub(crate) fn spell(&self, from: &str, rooted: bool, path: &mut [&mut Identifier]) {
        // A lowered module's own names have it already.
        if self.definitions.get(from).is_some_and(|d| d.vhdl) {
            return;
        }
        let Some((head, rest)) = path.split_first_mut() else {
            return;
        };
        if rest.iter().all(|s| lowered_name(&s.name) == s.name) {
            return;
        }
        let head = head.name.as_str();
        let written: Vec<&str> = rest.iter().map(|s| s.name.as_str()).collect();
        let mut found = BTreeSet::new();
        if rooted || !self.search(from, head, &written, &mut BTreeSet::new(), &mut found) {
            self.enter(head, &written, Vec::new(), &mut found);
        }
        if found.len() == 1
            && let Some(names) = found.pop_first()
        {
            for (segment, name) in rest.iter_mut().zip(names) {
                segment.name = name;
            }
        }
    }

    /// §23.8: look `head` up in `from`, as the name of `from` itself, then in
    /// the definitions that instantiate it. Whether any has it.
    fn search(
        &self,
        from: &str,
        head: &str,
        rest: &[&str],
        seen: &mut BTreeSet<String>,
        found: &mut BTreeSet<Vec<String>>,
    ) -> bool {
        if !seen.insert(from.to_string()) {
            return false;
        }
        let Some(definition) = self.definitions.get(from) else {
            return false;
        };
        let mut children = Vec::new();
        definition.names.find(head, &mut children);
        if !children.is_empty() {
            for child in children {
                self.follow(child, definition.vhdl, rest, Vec::new(), found);
            }
            return true;
        }
        if from == head {
            self.enter(from, rest, Vec::new(), found);
            return true;
        }
        let mut any = false;
        for parent in self.parents.get(from).into_iter().flatten() {
            any |= self.search(parent, head, rest, seen, found);
        }
        any
    }

    fn enter(
        &self,
        definition: &str,
        rest: &[&str],
        done: Vec<String>,
        found: &mut BTreeSet<Vec<String>>,
    ) {
        match self.definitions.get(definition) {
            Some(d) => self.walk(&d.names, d.vhdl, rest, done, found),
            // A definition the design does not have: nothing to follow.
            None => self.walk(&Names::default(), false, rest, done, found),
        }
    }

    fn follow(
        &self,
        child: &Child,
        vhdl: bool,
        rest: &[&str],
        done: Vec<String>,
        found: &mut BTreeSet<Vec<String>>,
    ) {
        match child {
            Child::Instance(definition) => self.enter(definition, rest, done, found),
            Child::Block(names) => self.walk(names, vhdl, rest, done, found),
        }
    }

    /// Add to `found` the spellings of `rest` from the scope that has
    /// `names`, after the segments in `done`.
    fn walk(
        &self,
        names: &Names,
        vhdl: bool,
        rest: &[&str],
        mut done: Vec<String>,
        found: &mut BTreeSet<Vec<String>>,
    ) {
        let Some((segment, rest)) = rest.split_first() else {
            found.insert(done);
            return;
        };
        let name = if vhdl {
            lowered_name(segment)
        } else {
            segment.to_string()
        };
        let children = names.0.get(&name);
        done.push(name);
        match children {
            Some(children) => {
                for child in children {
                    self.follow(child, vhdl, rest, done.clone(), found);
                }
            }
            // An object: what follows selects elements of its record type.
            None => self.walk(&Names::default(), vhdl, rest, done, found),
        }
    }
}
