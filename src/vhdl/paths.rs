//! IEEE 1800-2023 §23.6, §23.8: hierarchical names from SystemVerilog into
//! VHDL instances. VHDL's basic identifiers do not distinguish case (IEEE
//! 1076-2008 §15.4.2), so `u_hub.Bus_Enable` names the port that the lowered
//! module calls `bus_enable`.

use std::collections::{BTreeMap, BTreeSet};

use super::foreign::lowered_name;
use crate::ast::binding::{DeclId, DeclKind, ScopeId};
use crate::ast::{Description, Identifier};
use crate::scope_tree::ScopeTree;

#[derive(Clone, Copy)]
struct Definition<'t> {
    tree: &'t ScopeTree,
    /// Lowered from VHDL.
    vhdl: bool,
}

/// The definitions of a design with VHDL in it, by their trees' names.
pub(crate) struct Paths<'t> {
    definitions: BTreeMap<&'t str, Definition<'t>>,
    /// Where each definition is instantiated.
    parents: BTreeMap<&'t str, Vec<(Definition<'t>, ScopeId)>>,
    /// The definition that the user named to elaborate.
    top: Option<&'t str>,
}

/// The spellings of a path after its head, one for each scope that the head
/// can name.
type Found = BTreeSet<Vec<String>>;

impl<'t> Paths<'t> {
    /// `trees` has those of each description: its nested definitions' and
    /// then its own. `None` for a design without VHDL.
    pub(crate) fn collect(
        descs: &[Description],
        trees: &'t [Vec<ScopeTree>],
        top: Option<&'t str>,
    ) -> Option<Self> {
        let lowered = |d: &Description| matches!(d, Description::Module(m) if super::is_generated_span(m.name.span));
        if !descs.iter().any(lowered) {
            return None;
        }
        let mut definitions = BTreeMap::new();
        for (d, trees) in descs.iter().zip(trees) {
            let vhdl = lowered(d);
            definitions.extend(
                trees
                    .iter()
                    .map(|t| (t.def.as_str(), Definition { tree: t, vhdl })),
            );
        }
        let mut paths = Paths {
            definitions,
            parents: BTreeMap::new(),
            top,
        };
        let mut parents: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for &d in paths.definitions.values() {
            for &i in d.tree.instances.keys() {
                if let Some(child) = paths.instantiated(d.tree, i) {
                    let scope = d.tree.decls[i.0 as usize].scope;
                    parents
                        .entry(child.tree.def.as_str())
                        .or_default()
                        .push((d, scope));
                }
            }
        }
        paths.parents = parents;
        Some(paths)
    }

    /// The definition of the instance `i` of `tree`. §23.4: a definition
    /// nested in a scope around the instance hides one of the design.
    fn instantiated(&self, tree: &ScopeTree, i: DeclId) -> Option<Definition<'t>> {
        let name = tree.instances.get(&i)?;
        let scope = tree.decls[i.0 as usize].scope;
        let mut around = format!("{}.{}", tree.def, tree.path(scope));
        loop {
            if let Some(d) = self.definitions.get(format!("{around}.{name}").as_str()) {
                return Some(*d);
            }
            match around.rfind('.') {
                Some(dot) => around.truncate(dot),
                None => return self.definitions.get(name.as_str()).copied(),
            }
        }
    }

    /// Give the segments of `path` the spelling of the lowered modules that
    /// they lead through. Its head is the declaration `d` of `tree`, whose
    /// own names are as they should be, also where it is a lowered module.
    pub(crate) fn spell_from(&self, tree: &ScopeTree, d: DeclId, path: &mut [&mut Identifier]) {
        let from = Definition { tree, vhdl: false };
        self.spell(path, |_, rest, found| {
            self.follow(from, d, rest, Vec::new(), found);
        });
    }

    /// The same for a path from `$root` (§23.6), which begins at a top.
    pub(crate) fn spell_from_top(&self, path: &mut [&mut Identifier]) {
        self.spell(path, |head, rest, found| self.enter(head, rest, found));
    }

    /// §23.8: the same for a path in `tree` whose head it does not declare:
    /// its own name, a name around an instance of it, or a top.
    pub(crate) fn spell_upward(&self, tree: &ScopeTree, path: &mut [&mut Identifier]) {
        self.spell(path, |head, rest, found| {
            self.upward(&tree.def, head, rest, &mut BTreeSet::new(), found);
            if found.is_empty() && self.is_top(head) {
                self.enter(head, rest, found);
            }
        });
    }

    /// Several named tops are instances of a wrapper. Without a name, each
    /// definition that nothing instantiates is a top (§23.3.1).
    fn is_top(&self, name: &str) -> bool {
        let mut parents = self.parents.get(name).into_iter().flatten();
        match self.top {
            Some(crate::MULTI_TOP_WRAPPER) => {
                parents.any(|(p, _)| p.tree.def == crate::MULTI_TOP_WRAPPER)
            }
            Some(top) => top == name,
            None => parents.next().is_none(),
        }
    }

    fn enter(&self, name: &str, rest: &[&str], found: &mut Found) {
        if let Some(d) = self.definitions.get(name) {
            self.walk(*d, d.tree.root, rest, Vec::new(), found);
        }
    }

    /// Left as it is where the scopes that the head can name do not agree.
    fn spell(&self, path: &mut [&mut Identifier], find: impl FnOnce(&str, &[&str], &mut Found)) {
        let Some((head, rest)) = path.split_first_mut() else {
            return;
        };
        if rest.iter().all(|s| lowered_name(&s.name) == s.name) {
            return;
        }
        let written: Vec<&str> = rest.iter().map(|s| s.name.as_str()).collect();
        let mut found = Found::new();
        find(&head.name, &written, &mut found);
        if found.len() == 1
            && let Some(names) = found.pop_first()
        {
            for (segment, name) in rest.iter_mut().zip(names) {
                segment.name = name;
            }
        }
    }

    /// §23.8: look for `head` in the scopes around each instance of the
    /// definition `from`, then around the instances of the one that holds it.
    /// `seen` ends the search in a definition that instantiates itself.
    fn upward<'a>(
        &'a self,
        from: &'a str,
        head: &str,
        rest: &[&str],
        seen: &mut BTreeSet<&'a str>,
        found: &mut Found,
    ) {
        if !seen.insert(from) {
            return;
        }
        if from == head
            && let Some(d) = self.definitions.get(from)
        {
            return self.walk(*d, d.tree.root, rest, Vec::new(), found);
        }
        for &(parent, scope) in self.parents.get(from).into_iter().flatten() {
            match parent.tree.lookup(scope, head) {
                Some(d) => self.follow(parent, d, rest, Vec::new(), found),
                None => self.upward(&parent.tree.def, head, rest, seen, found),
            }
        }
    }

    /// Add to `found` the spellings of `rest` from the declaration `d` of
    /// `from`, after the segments in `done`.
    fn follow(
        &self,
        from: Definition,
        d: DeclId,
        rest: &[&str],
        mut done: Vec<String>,
        found: &mut Found,
    ) {
        let decl = &from.tree.decls[d.0 as usize];
        if decl.kind == DeclKind::Instance
            && let Some(of) = self.instantiated(from.tree, d)
        {
            return self.walk(of, of.tree.root, rest, done, found);
        }
        // §27.5: the branches of a conditional generate may share a label.
        let mut blocks = Vec::new();
        if decl.kind == DeclKind::Label {
            blocks.clone_from(&from.tree.scopes[decl.scope.0 as usize].children);
            blocks.retain(|b| from.tree.scopes[b.0 as usize].seg.as_deref() == Some(&*decl.name));
        }
        if blocks.is_empty() {
            // An object, whose elements follow, or a procedure's block.
            done.extend(rest.iter().map(|s| from.spelling(s)));
            found.insert(done);
            return;
        }
        for block in blocks {
            self.walk(from, block, rest, done.clone(), found);
        }
    }

    /// The same from a scope of `from`.
    fn walk(
        &self,
        from: Definition,
        scope: ScopeId,
        rest: &[&str],
        mut done: Vec<String>,
        found: &mut Found,
    ) {
        let Some((segment, rest)) = rest.split_first() else {
            found.insert(done);
            return;
        };
        let name = from.spelling(segment);
        // The path does not lead through a scope without the name.
        let names = &from.tree.scopes[scope.0 as usize].by_name;
        if let Some(d) = names.get(name.as_str()) {
            done.push(name);
            self.follow(from, *d, rest, done, found);
        }
    }
}

impl Definition<'_> {
    /// The name in it for what a path calls `segment`.
    fn spelling(&self, segment: &str) -> String {
        if self.vhdl {
            lowered_name(segment)
        } else {
            segment.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::decl::ModuleItem;
    use crate::ast::expr::{ExprKind, Expression};

    fn dotted(e: &Expression) -> String {
        match &e.kind {
            ExprKind::Ident(h) => {
                let path: Vec<_> = h.path.iter().map(|s| s.name.name.as_str()).collect();
                path.join(".")
            }
            ExprKind::MemberAccess(m) => format!("{}.{}", dotted(&m.expr), m.member.name),
            ExprKind::Index { expr, .. } => dotted(expr),
            ExprKind::RangeSelect(r) => dotted(&r.expr),
            _ => panic!("not a name: {e:?}"),
        }
    }

    /// The right sides of the continuous assignments in `items`, in order.
    fn assigned(items: &[ModuleItem], out: &mut Vec<String>) {
        for item in items {
            match item {
                ModuleItem::ContinuousAssign(a) => out.push(dotted(&a.assignments[0].1)),
                ModuleItem::GenerateIf(g) => g.branches.iter().for_each(|b| assigned(&b.1, out)),
                ModuleItem::NestedModule(m) => assigned(&m.items, out),
                _ => {}
            }
        }
    }

    /// IEEE 1800-2023 §23.6, §23.8, IEEE 1076-2008 §15.4.2: the segments of a
    /// path below a VHDL instance take the spelling of its lowered module,
    /// those below a SystemVerilog instance keep theirs, and so does a path
    /// whose head names one or the other.
    #[test]
    fn paths_into_vhdl_take_its_spelling() {
        let written = |names: &[&str]| -> String {
            let assign = |(i, name): (usize, &&str)| format!("assign w[{i}] = {name};\n");
            names.iter().enumerate().map(assign).collect()
        };
        let tb = [
            ("dut.u_hub.Bus_Data.High", "dut.u_hub.bus_data.high"),
            ("dut.u_hub.Bus_Data[K]", "dut.u_hub.bus_data"),
            ("dut.u_hub.Bus_Data[K][3:0]", "dut.u_hub.bus_data"),
            ("g[1].w.u_hub.Bus_Data", "g.w.u_hub.bus_data"),
            ("g[0].w.u_hub.Bus_Data[0]", "g.w.u_hub.bus_data"),
            ("U_Hub.Bus_Data", "U_Hub.bus_data"),
            (r"dut.u_hub.\\Data\  ", "dut.u_hub._Data_"),
            ("dut.u_hub._Data_", "dut.u_hub._Data_"),
            ("dut.u_hub._Data_.High", "dut.u_hub._Data_.high"),
            (r"dut.u_hub.\Reg .\Logic ", "dut.u_hub.reg.logic"),
            ("dut.u_hub.U_Leaf.Sig", "dut.u_hub.u_leaf.Sig"),
            ("tb.dut.u_hub.Bus_Data", "tb.dut.u_hub.bus_data"),
            ("$root.tb.dut.u_hub.Bus_Data", "$root.tb.dut.u_hub.bus_data"),
            ("dut.U_Hub.Bus_Data", "dut.U_Hub.Bus_Data"),
            ("s.Bus_Data", "s.Bus_Data"),
            ("r.Bus_Data", "r.Bus_Data"),
        ];
        let monitor = [
            ("u_hub.Bus_Data", "u_hub.bus_data"),
            ("wrap.u_hub.Bus_Data", "wrap.u_hub.bus_data"),
            ("tb.dut.u_hub.Bus_Data", "tb.dut.u_hub.bus_data"),
        ];
        let probe = [
            ("tb.dut.u_hub.Bus_Data", "tb.dut.u_hub.bus_data"),
            ("x.Bus_Data", "x.Bus_Data"),
            ("unknown.Bus_Data", "unknown.Bus_Data"),
        ];
        let sources = |cases: &[(&'static str, &'static str)]| {
            written(&cases.iter().map(|c| c.0).collect::<Vec<_>>())
        };
        let sv = format!(
            "module leaf; wire Sig, Bus_Data; endmodule
            module wrap; hub u_hub (); monitor m (); endmodule
            module monitor; wire [31:0] w; {} endmodule
            module tb;
                localparam K = 1; wire [31:0] w; struct {{ bit Bus_Data; }} r;
                wrap dut (); leaf s ();
                for (genvar i = 0; i < 2; i++) begin : g wrap w (); end
                hub U_Hub ();
                {}
            endmodule
            module other; hub x (); probe p (); endmodule
            module another; leaf x (); probe p (); endmodule
            module probe; wire [31:0] w; {} endmodule",
            sources(&monitor),
            sources(&tb),
            sources(&probe)
        );
        let tokens = crate::sv_parser::lexer::Lexer::new(&sv).tokenize();
        let mut parser = crate::sv_parser::parse::Parser::new(tokens);
        let mut descs = parser.parse_source_text().descriptions;
        let hub = r"module hub; wire _Data_, _data_, bus_data, \reg ; leaf u_leaf ();
            struct packed { logic _F_; } r;
            assign q = u_leaf.Sig; assign q = r._F_; endmodule";
        descs.extend(super::super::parse_generated(hub).unwrap());
        crate::scope_tree::build_design(&mut descs, None);
        let mut checked = 0;
        for d in &descs {
            let Description::Module(m) = d else { continue };
            let cases: &[_] = match m.name.name.as_str() {
                "tb" => &tb,
                "monitor" => &monitor,
                "probe" => &probe,
                "hub" => &[("u_leaf.Sig", "u_leaf.Sig"), ("r._F_", "r._F_")],
                _ => continue,
            };
            let mut got = Vec::new();
            assigned(&m.items, &mut got);
            let expected: Vec<_> = cases.iter().map(|c| c.1).collect();
            assert_eq!(got, expected, "in {}", m.name.name);
            checked += got.len();
        }
        assert_eq!(checked, 24);
    }

    /// IEEE 1800-2023 §23.8, §23.9, §27.5, §23.4: the head of a path names
    /// what the scopes around it declare first, also a block that holds no
    /// instance, and a VHDL instance only where it can see it.
    #[test]
    fn a_head_names_the_innermost_declaration() {
        let sv = "module leaf; wire Bus_Data; endmodule
            module tb; top_of_mid t (); endmodule
            module top_of_mid; leaf z (); mid m (); endmodule
            module mid;
                hub u_hub (); process p (); blocks b (); arms a (); outer o (); below l ();
                if (1) begin : y hub z (); end
            endmodule
            module process;
                initial begin : u_hub int Bus_Data; Bus_Data = 1; end
                assign q = u_hub.Bus_Data;
                if (1) begin : x hub u_hub (); assign q = u_hub.Bus_Data; end
            endmodule
            module blocks;
                if (1) begin : u_hub wire Bus_Data; end
                assign q = u_hub.Bus_Data;
                if (1) begin : b hub u (); assign q = u.Bus_Data; end
                if (1) begin : c leaf u (); assign q = u.Bus_Data; end
                assign q = b.u.Bus_Data; assign q = c.u.Bus_Data;
            endmodule
            module arms #(parameter K = 1);
                if (K) begin : a hub u (); end else begin : a leaf u (); end
                assign q = a.u.Bus_Data;
                if (K) begin : e hub u (); end else begin : e leaf v (); end
                assign q = e.u.Bus_Data;
            endmodule
            module outer;
                module inner; leaf hub (); assign q = hub.Bus_Data; endmodule
                module leaf; hub u (); assign q = u.Bus_Data; assign q = h.Bus_Data; endmodule
                hub h ();
                inner i (); leaf l ();
                assign q = l.u.Bus_Data; assign q = i.hub.Bus_Data;
            endmodule
            module below; assign q = u_hub.Bus_Data; assign q = z.Bus_Data; endmodule";
        let tokens = crate::sv_parser::lexer::Lexer::new(sv).tokenize();
        let mut parser = crate::sv_parser::parse::Parser::new(tokens);
        let mut descs = parser.parse_source_text().descriptions;
        descs
            .extend(super::super::parse_generated("module hub; wire bus_data; endmodule").unwrap());
        crate::scope_tree::build_design(&mut descs, None);
        let mut got = Vec::new();
        for d in &descs {
            if let Description::Module(m) = d {
                assigned(&m.items, &mut got);
            }
        }
        let expected = [
            "u_hub.Bus_Data",
            "u_hub.bus_data",
            "u_hub.Bus_Data",
            "u.bus_data",
            "u.Bus_Data",
            "b.u.bus_data",
            "c.u.Bus_Data",
            "a.u.Bus_Data",
            "e.u.bus_data",
            "hub.Bus_Data",
            "u.bus_data",
            "h.bus_data",
            "l.u.bus_data",
            "i.hub.Bus_Data",
            "u_hub.bus_data",
            "z.Bus_Data",
        ];
        assert_eq!(got, expected);
    }

    /// IEEE 1800-2023 §23.6, §23.8: a path from `$root` or from a top finds
    /// it also where an unused module instantiates it, and a VHDL entity that
    /// is no top is not one.
    #[test]
    fn a_top_may_have_an_unused_wrapper() {
        let sv = "module tb; hub u_hub (); assign q = $root.tb.u_hub.Bus_Data; endmodule
            module checks;
                assign q = tb.u_hub.Bus_Data; assign q = $root.tb.u_hub.Bus_Data;
                assign q = hub.Bus_Data;
            endmodule
            module unused; tb t (); endmodule";
        let wrapper = crate::MULTI_TOP_WRAPPER;
        let both = format!("{sv} module {wrapper}; tb tb (); checks checks (); endmodule");
        for (sv, top) in [(sv, "tb"), (both.as_str(), wrapper)] {
            let tokens = crate::sv_parser::lexer::Lexer::new(sv).tokenize();
            let mut parser = crate::sv_parser::parse::Parser::new(tokens);
            let mut descs = parser.parse_source_text().descriptions;
            let hub = "module hub; wire bus_data; endmodule";
            descs.extend(super::super::parse_generated(hub).unwrap());
            crate::scope_tree::build_design(&mut descs, Some(top));
            let mut got = Vec::new();
            for d in &descs {
                if let Description::Module(m) = d {
                    assigned(&m.items, &mut got);
                }
            }
            let expected = [
                "$root.tb.u_hub.bus_data",
                "tb.u_hub.bus_data",
                "$root.tb.u_hub.bus_data",
                "hub.Bus_Data",
            ];
            assert_eq!(got, expected, "with top {top}");
        }
    }
}
