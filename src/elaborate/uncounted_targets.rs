//! The drivers that the resolution of a net (§6.6.1) does not count, as it finds
//! a driver by the name and the constant bits of its target: a select in a member
//! of a struct net (`s.m[0]`), a variable index, and a name from the top scope or
//! from `$root` (§23.6). They write their net beside the resolved value, so a
//! pass that adds a net to the resolution must leave theirs as they are.

use super::*;

/// The identifier a target selects from.
fn base(target: &mut Expression) -> Option<&mut HierarchicalIdentifier> {
    match &mut target.kind {
        ExprKind::Ident(h) => Some(h),
        ExprKind::Index { expr, .. } => base(expr),
        ExprKind::RangeSelect(select) => base(&mut select.expr),
        ExprKind::MemberAccess(member) => base(&mut member.expr),
        _ => None,
    }
}

/// `name` below `scope`, for `scope.name`.
fn below<'a>(name: &'a str, scope: &str) -> Option<&'a str> {
    name.strip_prefix(scope)?.strip_prefix('.')
}

/// Does `name` start at the top scope or at `$root`?
pub(super) fn starts_at_the_top(elab: &ElaboratedModule, name: &str) -> bool {
    below(name, &elab.name).is_some() || below(name, "$root").is_some()
}

/// The net that `name` names, or names a member of.
pub(super) fn net_of_member<'a>(elab: &ElaboratedModule, name: &'a str) -> Option<&'a str> {
    let mut net = name;
    while !elab.nets.contains(net) && !elab.alias_canon.contains_key(net) {
        net = net.rsplit_once('.')?.0;
    }
    Some(net)
}

/// The nets of `target`, which is no concatenation, as it is written.
fn nets_as_written(elab: &ElaboratedModule, target: &Expression) -> Vec<String> {
    let mut names = Vec::new();
    lvalue_nets(target, &|n: &str| elab.nets.contains(n), &mut names);
    names
        .iter()
        .filter_map(|(n, _)| net_of_member(elab, n))
        .map(|n| alias_canonical(&elab.alias_canon, n.to_string()))
        .collect()
}

/// The nets that the target `lhs`, which has no constant bits of a net, drives.
pub(super) fn nets_of_uncounted_target(elab: &ElaboratedModule, lhs: &Expression) -> Vec<String> {
    let mut nets = nets_as_written(elab, lhs);
    let mut local = lhs.clone();
    let Some(h) = base(&mut local).filter(|_| nets.is_empty()) else {
        return nets;
    };
    let top = elab.name.as_str();
    let path: Vec<&str> = h.path.iter().map(|s| s.name.name.as_str()).collect();
    let mut name = path.join(".");
    let rooted = h.root.is_some() || below(&name, "$root").is_some();
    // `$root` is a mark on the name or the first part of its path (§23.6).
    if let Some(rest) = below(&name, "$root") {
        name = rest.to_string();
    }
    let selects = h.path.pop().map_or_else(Vec::new, |s| s.selects);
    // An instance may have the name of the top scope, and then hides it from
    // all names but those from `$root`.
    let is_twin = |path: &str| path == top || below(path, top).is_some();
    let hidden = is_twin(&name) && elab.instances.iter().any(|i| is_twin(&i.path));
    let in_top = below(&name, top).filter(|_| rooted || !hidden);
    // The path from the root, then the one below the top scope, whose nets
    // have no prefix in the tables.
    for name in [Some(name.as_str()).filter(|_| rooted), in_top] {
        let Some(name) = name else { continue };
        let ExprKind::Ident(mut h) = make_ident_expr(name).kind else {
            continue;
        };
        // The selects of `top.v[0]` go back to the net that was found.
        if let Some(last) = h.path.last_mut() {
            last.selects = selects.clone();
        }
        if let Some(b) = base(&mut local) {
            *b = *h;
        }
        nets.extend(nets_as_written(elab, &local));
    }
    nets
}

/// The nets with a driver in `lhs` that the resolution does not count: also the
/// parts of a concatenation that is still one driver.
pub(super) fn uncounted_nets(elab: &ElaboratedModule, lhs: &Expression, out: &mut Vec<String>) {
    match &lhs.kind {
        ExprKind::Paren(inner) => uncounted_nets(elab, inner, out),
        ExprKind::Concatenation(parts) => {
            // A concatenation that reaches this pass is one driver still, so no
            // part of it is counted, even where its bits are known.
            for part in parts {
                match cont_assign_driver_span(part, elab) {
                    Some((net, ..)) => out.push(net),
                    None => uncounted_nets(elab, part, out),
                }
            }
        }
        _ if cont_assign_driver_span(lhs, elab).is_none() => {
            out.extend(nets_of_uncounted_target(elab, lhs));
        }
        _ => {}
    }
}
