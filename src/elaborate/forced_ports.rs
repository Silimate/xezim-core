//! §10.6.2, §23.3.3: an input port that a `force` or `release` names keeps
//! its own storage. A port connection is a continuous assignment from the
//! actual to the formal, so a force on the formal overrides that assignment
//! alone. Merging the formal into the actual's storage, or reading the
//! actual in its place inside the instance, let the force freeze the actual
//! too.

use super::*;

/// The names that `force` and `release` statements give, as written.
#[derive(Default)]
pub(super) struct ForcedPorts {
    /// Hierarchical names (`u.c`, `top.u.c`). A flat name leaves out the
    /// top module, so a name matches a formal when either ends with the
    /// other. It may match ports of several instances; keeping a port's
    /// storage that no force reaches only costs a copy.
    dotted: Vec<String>,
    /// Plain names, by the definition that forces them: there they may name
    /// the definition's own port.
    local: HashMap<String, HashSet<String>>,
}

impl ForcedPorts {
    pub(super) fn collect(definitions: &HashMap<String, Definition>) -> Self {
        let mut out = Self::default();
        for (name, def) in definitions {
            if matches!(
                def,
                Definition::Module(_) | Definition::Interface(_) | Definition::Program(_)
            ) {
                out.items(name, def.items());
            }
        }
        out
    }

    fn items(&mut self, definition: &str, items: &[ModuleItem]) {
        for it in items {
            match it {
                ModuleItem::InitialConstruct(i) => self.stmt(definition, &i.stmt),
                ModuleItem::AlwaysConstruct(a) => self.stmt(definition, &a.stmt),
                ModuleItem::FinalConstruct(f) => self.stmt(definition, &f.stmt),
                ModuleItem::FunctionDeclaration(f) => {
                    f.items.iter().for_each(|s| self.stmt(definition, s))
                }
                ModuleItem::TaskDeclaration(t) => {
                    t.items.iter().for_each(|s| self.stmt(definition, s))
                }
                ModuleItem::GenerateRegion(g) => self.items(definition, &g.items),
                ModuleItem::GenerateIf(g) => {
                    for (_, items) in &g.branches {
                        self.items(definition, items);
                    }
                }
                ModuleItem::GenerateFor(g) => self.items(definition, &g.items),
                ModuleItem::GenerateCase(g) => {
                    for arm in &g.arms {
                        self.items(definition, &arm.items);
                    }
                }
                _ => {}
            }
        }
    }

    fn stmt(&mut self, definition: &str, stmt: &Statement) {
        use crate::ast::stmt::ProceduralContinuous as PC;
        if let StatementKind::ProceduralContinuous(PC::Force { lvalue: e, .. } | PC::Release(e)) =
            &stmt.kind
        {
            self.target(definition, e);
        }
        super::walkers::for_each_stmt_expr_with_children(stmt, &mut |_| {}, &mut |s, _| {
            self.stmt(definition, s)
        });
    }

    fn target(&mut self, definition: &str, e: &Expression) {
        match &e.kind {
            ExprKind::Index { expr, .. } | ExprKind::RangeSelect { expr, .. } => {
                self.target(definition, expr)
            }
            ExprKind::Concatenation(parts) => parts.iter().for_each(|p| self.target(definition, p)),
            _ => match dotted_name(e) {
                Some(name) if name.contains('.') => self.dotted.push(name),
                Some(name) => {
                    let ports = self.local.entry(definition.to_string()).or_default();
                    ports.insert(name);
                }
                None => {}
            },
        }
    }

    /// Whether a force may name input `port` of an instance of `definition`,
    /// whose flat name is `formal`.
    pub(super) fn names(&self, definition: &str, formal: &str, port: &str) -> bool {
        if self.dotted.is_empty() && self.local.is_empty() {
            return false;
        }
        let ends_with = |name: &str, tail: &str| {
            name.strip_suffix(tail)
                .is_some_and(|head| head.is_empty() || head.ends_with('.'))
        };
        self.local
            .get(definition)
            .is_some_and(|ports| ports.contains(port))
            || self
                .dotted
                .iter()
                .any(|d| ends_with(formal, d) || ends_with(d, formal))
    }
}

/// `a.b.c` for an identifier or member chain without selects.
fn dotted_name(e: &Expression) -> Option<String> {
    match &e.kind {
        ExprKind::Ident(h) if h.path.iter().all(|s| s.selects.is_empty()) => Some(
            h.path
                .iter()
                .map(|s| s.name.name.as_str())
                .collect::<Vec<_>>()
                .join("."),
        ),
        ExprKind::MemberAccess { expr, member } => {
            Some(format!("{}.{}", dotted_name(expr)?, member.name))
        }
        _ => None,
    }
}

impl InlineCache {
    /// Whether the formal `formal` of `port` on an instance of `definition`
    /// keeps its own storage instead of taking its actual's: across a UPF
    /// isolation boundary, or as an input port that a force may name.
    pub(super) fn own_storage(
        &self,
        definition: &str,
        formal: &str,
        port: &str,
        direction: Option<&PortDirection>,
    ) -> bool {
        self.isolated_ports.contains(formal)
            || (direction == Some(&PortDirection::Input)
                && self.forced_ports.names(definition, formal, port))
    }
}
