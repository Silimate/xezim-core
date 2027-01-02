//! A driver keeps its strength through an output port (§23.3.3, §28.12).
//!
//! The connection of an output port is a copy, `net = inst.port`, and a copy
//! drives at strong strength. A weak or pull driver behind a port therefore
//! met the drivers outside as a strong one: a weak keeper in a cell of its
//! own fought the driver it has to yield to, and the net read x.
//!
//! Where that matters, the port and the net it is connected to are made one
//! net, as an inout port and its net are (`net_port_merges`): the port's
//! drivers drive the net itself, and the port reads the net. It matters when
//! a driver behind the port carries a strength and the net has another
//! driver. Every other connection stays the copy it was.
//!
//! Only plain nets are merged, whole or one select. The nets that such ports
//! join are merged together or not at all (`Ports::refuse_groups`): one strong
//! copy beside a driver that became weak could decide a net wrongly.

use super::*;

/// Bits `lo..=hi` of a net.
#[derive(Clone)]
struct Bits {
    net: String,
    lo: u32,
    hi: u32,
}

/// One part of a target: its bits, and whether they are exact. A target whose
/// bits are not known counts as the whole net.
struct Part {
    bits: Bits,
    lvalue: Expression,
    exact: bool,
}

/// The connection of an output port, the assignment `actual = port`.
pub(super) struct Connection {
    /// What the port drives, the most significant part first.
    parts: Vec<Part>,
    /// The port is connected to a concatenation, if only of one part.
    joined: bool,
}

struct Driver {
    bits: Bits,
    exact: bool,
    /// The port, when the driver is the connection of an output port.
    port: Option<String>,
    /// A driver that keeps every port of its net a copy: a UDP (§29.3), a
    /// driver of a concatenation, one whose bits are not known, or a switch on a
    /// part of the net (§28.8).
    fixed: bool,
}

/// `{a}` is a concatenation too (§11.4.12), though it has only one part.
fn is_concatenation(lhs: &Expression) -> bool {
    match &lhs.kind {
        ExprKind::Paren(inner) => is_concatenation(inner),
        kind => matches!(kind, ExprKind::Concatenation(_)),
    }
}

/// The parts of the target `lhs`, the most significant first.
fn target_parts(elab: &ElaboratedModule, lhs: &Expression, out: &mut Vec<Part>) {
    match &lhs.kind {
        ExprKind::Concatenation(parts) => {
            for p in parts {
                target_parts(elab, p, out);
            }
            return;
        }
        ExprKind::Paren(inner) => return target_parts(elab, inner, out),
        _ => {}
    }
    let mut part = |net: String, lo, hi, exact| {
        out.push(Part {
            bits: Bits { net, lo, hi },
            lvalue: lhs.clone(),
            exact,
        });
    };
    // An element of an array of nets is a net of its own, without a name among
    // those the resolution counts by; what is left has no known bits.
    if let Some((net, lo, hi)) = cont_assign_driver_span(lhs, elab) {
        part(net, lo, hi, true);
    } else if let Some((cell, base)) = fixed_net_cell(elab, lhs) {
        let width = fixed_array_shape(elab, &base).map_or(1, |(_, w)| w.max(1));
        part(cell, 0, width - 1, true);
    } else {
        for net in nets_of_uncounted_target(elab, lhs) {
            let width = elab.signals.get(&net).map_or(1, |s| s.width.max(1));
            part(net, 0, width - 1, false);
        }
    }
}

/// The lvalue `net[hi:lo]`, in the labels the net is declared with.
fn bits_lvalue(elab: &ElaboratedModule, bits: &Bits) -> Option<Expression> {
    let width = elab.signals.get(&bits.net)?.width;
    if bits.lo == 0 && bits.hi + 1 == width {
        return Some(make_ident_expr(&bits.net));
    }
    let label = |offset| selected_port_drivers::packed_port_label(elab, &bits.net, offset);
    let (left, right) = (label(bits.hi)?, label(bits.lo)?);
    if left == right {
        return Some(make_index_expr(&bits.net, left));
    }
    Some(Expression::new(
        ExprKind::RangeSelect(Box::new(crate::ast::expr::RangeSelectData {
            expr: Box::new(make_ident_expr(&bits.net)),
            left: Box::new(make_udp_int_expr(left)),
            right: Box::new(make_udp_int_expr(right)),
            kind: RangeKind::Constant,
        })),
        Span::dummy(),
    ))
}

struct Ports<'a> {
    elab: &'a ElaboratedModule,
    connections: HashMap<String, Connection>,
    /// The drivers of every net a port with a strength reaches.
    drivers: HashMap<String, Vec<Driver>>,
    contended: HashMap<String, bool>,
    /// The ports looked at: does the port become one net with its net?
    merged: HashMap<String, bool>,
}

impl Ports<'_> {
    /// Does anything besides `port` drive the bits it is connected to, there
    /// or further out through output ports?
    fn is_contended(&mut self, port: &str) -> bool {
        if let Some(&c) = self.contended.get(port) {
            return c;
        }
        self.contended.insert(port.to_string(), false);
        let nets: Vec<Bits> = self.connections[port]
            .parts
            .iter()
            .map(|p| p.bits.clone())
            .collect();
        let contended = nets.iter().any(|b| {
            self.drivers.get(&b.net).is_some_and(|ds| {
                ds.iter().any(|d| {
                    d.port.as_deref() != Some(port) && d.bits.lo <= b.hi && b.lo <= d.bits.hi
                })
            })
        }) || nets
            .iter()
            .any(|b| self.connections.contains_key(&b.net) && self.is_contended(&b.net));
        self.contended.insert(port.to_string(), contended);
        contended
    }

    /// Is `port` one net with its net, as decided so far?
    fn is_merged(&self, port: &str) -> bool {
        self.merged.get(port) == Some(&true)
    }

    /// Decide whether `port` should be one net with its net, the ports inside
    /// first. `own` holds the ports with a strength of their own.
    fn merge(&mut self, port: &str, own: &HashSet<String>) -> bool {
        if let Some(&m) = self.merged.get(port) {
            return m;
        }
        self.merged.insert(port.to_string(), false);
        let inner: Vec<String> = self
            .drivers
            .get(port)
            .into_iter()
            .flatten()
            .filter_map(|d| d.port.clone())
            .collect();
        let mut carries = own.contains(port);
        // No early exit: each port inside needs its own decision.
        for p in &inner {
            carries |= self.merge(p, own);
        }
        let merged = carries && self.is_contended(port);
        self.merged.insert(port.to_string(), merged);
        merged
    }

    /// Leave every port of a group of joined nets the copy it is when one of
    /// them has a form that is not merged.
    fn refuse_groups(&mut self, ports: &mut Vec<String>) {
        // Union-find: nets that a port joins get one root, and what speaks
        // against one of them counts for all (§28.12).
        let mut group: HashMap<&str, usize> = HashMap::default();
        let mut root: Vec<usize> = Vec::new();
        // The root of `i`. Halving the way there keeps long chains cheap.
        fn find(root: &mut [usize], mut i: usize) -> usize {
            while root[i] != i {
                root[i] = root[root[i]];
                i = root[i];
            }
            i
        }
        // A port and all nets it is connected to are one group.
        for p in ports.iter() {
            let nets = self.connections[p].parts.iter().map(|q| &q.bits.net);
            let mut joined = None;
            for n in std::iter::once(p).chain(nets) {
                let g = *group.entry(n.as_str()).or_insert_with(|| {
                    root.push(root.len());
                    root.len() - 1
                });
                let g = find(&mut root, g);
                let to = *joined.get_or_insert(g);
                root[g] = to;
            }
        }
        let mut refused = vec![false; root.len()];
        // A force of a port reaches the rest of a net only where the port is
        // the whole net.
        let mut select = refused.clone();
        let mut forced = vec![writes_by_run_time_name(self.elab); root.len()];
        let instances = self.elab.instances.iter();
        let definitions: HashMap<&str, &str> = instances
            .map(|i| (i.path.as_str(), i.def_name.as_str()))
            .collect();
        let is_forced = |port: &str| {
            port.rsplit_once('.').is_none_or(|(instance, name)| {
                definitions
                    .get(instance)
                    .is_none_or(|d| self.elab.forced_ports.writes(d, port, name))
            })
        };
        // What speaks against a group, noted at its root.
        for (&n, &g) in &group {
            let g = find(&mut root, g);
            let mut drivers = self.drivers.get(n).into_iter().flatten();
            refused[g] |= !self.is_plain_outward(n) || drivers.any(|d| d.fixed);
            if self.is_merged(n) {
                refused[g] |= !self.can_merge(n);
                select[g] |= !names_net(self.elab, &self.connections[n].parts[0]);
                forced[g] |= is_forced(n);
            }
        }
        let keep: Vec<bool> = ports
            .iter()
            .map(|p| {
                let g = find(&mut root, group[p.as_str()]);
                !refused[g] && !(select[g] && forced[g])
            })
            .collect();
        let mut keep = keep.into_iter();
        ports.retain(|p| {
            let keep = keep.next() == Some(true);
            // `is_merged` decides the later steps, so it has to know.
            if !keep {
                self.merged.insert(p.clone(), false);
            }
            keep
        });
    }

    /// Are `net` and every net it reaches out through output ports plain? Two
    /// equal drivers that meet inside give x, where a wand outside gives 0.
    fn is_plain_outward(&self, net: &str) -> bool {
        // Ports can meet again on one net further out, so each is taken once.
        let mut seen: HashSet<&str> = HashSet::default();
        let mut work = vec![net];
        while let Some(n) = work.pop() {
            if !self.is_plain(n) {
                return false;
            }
            if seen.insert(n)
                && let Some(c) = self.connections.get(n)
            {
                work.extend(c.parts.iter().map(|p| p.bits.net.as_str()));
            }
        }
        true
    }

    /// A net without a type that adds a driver or resolves in its own way. The
    /// stage before the delay of a net isn't one: a port on a bit of it would
    /// change before the net does (§28.16).
    fn is_plain(&self, net: &str) -> bool {
        !self.elab.resolved_net_kinds.contains_key(net)
            && !self.elab.supply_nets.contains(net)
            && !is_delay_stage_net(net)
    }

    /// Can `port` and what it is connected to be one net? Only where each bit of
    /// the port is one known bit of one net and nothing acts on the port alone.
    fn can_merge(&self, port: &str) -> bool {
        let elab = self.elab;
        // §30.4: the delays of a module path act on the port, before the net
        // outside. An alias member shares the storage of its group, and an
        // isolated port has a value of its own.
        if elab.specify_delays.contains_key(port)
            || elab.module_paths.contains_key(port)
            || elab.alias_canon.iter().any(|(m, c)| m == port || c == port)
            || elab.forced_ports.isolated.contains(port)
        {
            return false;
        }
        let connection = &self.connections[port];
        let [part] = &connection.parts[..] else {
            return false;
        };
        !connection.joined
            && part.exact
            && elab
                .signals
                .get(port)
                .is_some_and(|s| s.width == part.bits.hi - part.bits.lo + 1)
            // Every driver can be written as one of the net outside.
            && self.drivers.get(port).is_none_or(|ds| {
                ds.iter()
                    .all(|d| d.exact && self.lvalue(&d.bits, None).is_some())
            })
    }

    /// Where a driver of `bits` drives once the merged ports are the nets
    /// they are connected to. `whole` is the lvalue of the bits in the source,
    /// if any.
    fn lvalue(&self, bits: &Bits, whole: Option<&Expression>) -> Option<Expression> {
        let connection = self
            .connections
            .get(&bits.net)
            .filter(|_| self.is_merged(&bits.net));
        let Some(connection) = connection else {
            return whole.cloned().or_else(|| bits_lvalue(self.elab, bits));
        };
        let [part] = &connection.parts[..] else {
            return None;
        };
        let to = Bits {
            net: part.bits.net.clone(),
            lo: part.bits.lo + bits.lo,
            hi: part.bits.lo + bits.hi,
        };
        let all = (to.lo, to.hi) == (part.bits.lo, part.bits.hi);
        self.lvalue(&to, all.then_some(&part.lvalue))
    }

    /// The target `lhs` with every merged port in it replaced by its net.
    fn retarget(&self, lhs: &Expression) -> Option<Expression> {
        let mut parts = Vec::new();
        target_parts(self.elab, lhs, &mut parts);
        // Most targets name no merged port and stay as they are written.
        if !parts.iter().any(|p| self.is_merged(&p.bits.net)) {
            return None;
        }
        let mut out = Vec::new();
        for p in &parts {
            out.push(self.lvalue(&p.bits, Some(&p.lvalue))?);
        }
        Some(match out.len() {
            1 => out.pop().expect("one part"),
            _ => Expression::new(ExprKind::Concatenation(out), lhs.span),
        })
    }
}

/// The net that `name` is an alias of (§10.11), or `name`.
fn canonical<'a>(elab: &'a ElaboratedModule, name: &'a str) -> &'a str {
    elab.alias_canon.get(name).map_or(name, String::as_str)
}

/// Is `part` its whole net, by the net's name? A member of a struct net has a
/// name too.
fn names_net(elab: &ElaboratedModule, part: &Part) -> bool {
    ident_flat_name(&part.lvalue).is_some_and(|n| canonical(elab, &n) == part.bits.net)
}

/// Can the target `lhs` be a part of one of `nets`? Says so without building
/// its parts, which a large design has too many of.
fn may_drive(elab: &ElaboratedModule, lhs: &Expression, nets: &HashSet<String>) -> bool {
    let mut base = lhs;
    loop {
        base = match &base.kind {
            ExprKind::Paren(inner) => inner,
            ExprKind::Index { expr, .. } => expr,
            ExprKind::RangeSelect(sel) => &sel.expr,
            _ => break,
        };
    }
    ContinuousAssignment::plain_ident_name(base).is_none_or(|n| {
        nets.contains(canonical(elab, n))
            || starts_at_the_top(elab, n)
            || !elab.packed_struct_fields.is_empty()
                && net_of_member(elab, n).is_some_and(|net| nets.contains(canonical(elab, net)))
            || elab.arrays.contains_key(n)
            || elab.arrays_2d.contains_key(n)
            || elab.arrays_nd.contains_key(n)
    })
}

/// May a force or deposit name a net only at run time (§38.34)? A foreign
/// library can. One that is named only when a compiled design runs shows in
/// its import: a function that uses VPI is a `context` one (§35.5.3). The UVM
/// functions need no library.
fn writes_by_run_time_name(elab: &ElaboratedModule) -> bool {
    vpi_net_drivers()
        || elab.dpi_imports.values().any(|d| {
            d.property == Some(crate::ast::decl::DPIProperty::Context)
                || matches!(d.c_name.as_str(), "uvm_hdl_force" | "uvm_hdl_deposit")
        })
}

/// The output ports that carry a strength of their own: a driver with a
/// strength, or a net type that pulls or stores a charge.
fn ports_with_strength(elab: &ElaboratedModule) -> HashSet<String> {
    let is_port = |n: &str| {
        elab.nets.contains(n)
            && !elab.arrays.contains_key(n)
            && !elab.arrays_2d.contains_key(n)
            && !elab.arrays_nd.contains_key(n)
            && elab.signals.get(n).is_some_and(|s| {
                !s.is_real && s.width > 0 && matches!(s.direction, Some(PortDirection::Output))
            })
            && user_nettype_of(elab, n).is_none()
    };
    let mut ports = HashSet::default();
    let mut add = |lhs: &Expression| {
        let mut parts = Vec::new();
        target_parts(elab, lhs, &mut parts);
        ports.extend(parts.into_iter().map(|p| p.bits.net).filter(|n| is_port(n)));
    };
    // A `PlainLink` is a copy and has no strength.
    for ca in &elab.continuous_assigns {
        if let Some(f) = ca.as_full()
            && has_strength_marker(&f.rhs)
        {
            add(&f.lhs);
        }
    }
    // A driver inside an instance may still be pending here, its strength beside it.
    for p in &elab.pending_cont_assign {
        if p.strength().is_some() || has_strength_marker(&p.rhs_source) {
            add(&p.materialize_lhs());
        }
    }
    // §29.8: a UDP instance may have a strength too.
    for u in &elab.udp_instances {
        if u.strength.is_some() {
            add(&u.output);
        }
    }
    // A tri0, tri1 or trireg port gives a weaker value than strong by its type
    // (§6.6.4, §6.6.5); the wired nets resolve values, not strengths.
    for (n, kind) in &elab.resolved_net_kinds {
        if !matches!(
            kind,
            ResolvedNetKind::Wand | ResolvedNetKind::Wor | ResolvedNetKind::RealSum
        ) && is_port(n)
        {
            ports.insert(n.clone());
        }
    }
    ports
}

/// The output port whose connection `ca` is.
fn connected_port<'a>(elab: &ElaboratedModule, ca: &'a ContinuousAssignment) -> Option<&'a str> {
    // The connection's right side is made for it and has no place in the
    // source, unlike the right side of an `assign`.
    if ca.origin().is_some() || ca.rhs_parent_scoped() || cont_assign_has_own_delay(ca) {
        return None;
    }
    let port = match ca {
        // An isolated port has no alias.
        ContinuousAssignment::PlainLink { lhs, rhs, .. } => {
            Some(rhs.as_str()).filter(|n| match elab.port_aliases.get(*n) {
                Some(net) => net == lhs,
                None => elab.forced_ports.isolated.contains(*n),
            })
        }
        // A member of a struct net is a name too, and the port's alias.
        ContinuousAssignment::Full(f) => ContinuousAssignment::plain_ident_name(&f.rhs)
            .filter(|_| f.rhs.span == Span::dummy())
            .filter(|n| {
                let alias = elab.port_aliases.get(*n);
                alias.is_none_or(|a| ident_flat_name(&f.lhs).as_deref() == Some(a.as_str()))
            }),
    }?;
    let is_output = |s: &Signal| matches!(s.direction, Some(PortDirection::Output));
    (elab.nets.contains(port) && elab.signals.get(port).is_some_and(is_output)).then_some(port)
}

/// The ports that matter to those of `own`, and nothing for the other ports: a
/// large design has very many.
struct Reached {
    connections: HashMap<String, Connection>,
    /// The nets the drivers of `own` reach, out through output ports.
    nets: HashSet<String>,
}

/// Follow the connections of the ports `own` outward. Only the nets found here
/// can change, so the later steps look at no others.
fn reached_connections(elab: &ElaboratedModule, own: &HashSet<String>) -> Reached {
    let assigns = &elab.continuous_assigns;
    let at: HashMap<&str, usize> = assigns
        .iter()
        .enumerate()
        .filter_map(|(i, ca)| Some((connected_port(elab, ca)?, i)))
        .collect();
    let connection = |port: &str| {
        let mut parts = Vec::new();
        target_parts(elab, &assigns[*at.get(port)?].lhs_expr(), &mut parts);
        let is_net =
            |p: &Part| elab.nets.contains(&p.bits.net) || fixed_net_cell(elab, &p.lvalue).is_some();
        let joined = is_concatenation(&assigns[*at.get(port)?].lhs_expr());
        (!parts.is_empty() && parts.iter().all(is_net)).then_some(Connection { parts, joined })
    };
    let mut connections = HashMap::default();
    let mut nets: HashSet<String> = HashSet::default();
    let mut work: Vec<String> = own
        .iter()
        .filter(|p| connection(p).is_some())
        .cloned()
        .collect();
    // From a port to the nets it is connected to, and on from there where such a
    // net is an output port itself.
    while let Some(n) = work.pop() {
        if nets.contains(&n) {
            continue;
        }
        if let Some(c) = connection(&n) {
            work.extend(c.parts.iter().map(|p| p.bits.net.clone()));
            connections.insert(n.clone(), c);
        }
        nets.insert(n);
    }
    Reached { connections, nets }
}

/// Merge the output ports that need it, and return them with their connections.
pub(super) fn merge_strength_output_ports(
    elab: &mut ElaboratedModule,
) -> Vec<(String, Connection)> {
    let own = ports_with_strength(elab);
    // Most designs end here or below: no strength, or none behind a port.
    if own.is_empty() {
        return Vec::new();
    }
    let Reached { connections, nets } = reached_connections(elab, &own);
    if connections.is_empty() {
        return Vec::new();
    }
    let mut drivers: HashMap<String, Vec<Driver>> = HashMap::default();
    let mut add = |lhs: &Expression, ca: Option<&ContinuousAssignment>, fixed: bool| {
        // The cheap test first: this runs for every assignment of the design.
        if !may_drive(elab, lhs, &nets) {
            return false;
        }
        let mut parts = Vec::new();
        target_parts(elab, lhs, &mut parts);
        parts.retain(|p| nets.contains(&p.bits.net));
        if parts.is_empty() {
            return false;
        }
        let joined = is_concatenation(lhs);
        let port = ca
            .and_then(|ca| connected_port(elab, ca))
            .filter(|p| connections.contains_key(*p));
        for p in parts {
            drivers.entry(p.bits.net.clone()).or_default().push(Driver {
                bits: p.bits,
                exact: p.exact,
                port: port.map(str::to_string),
                fixed: (fixed || joined) && port.is_none() || !p.exact,
            });
        }
        true
    };
    // The assignments that drive one of `nets`.
    let (mut driving, mut pending_driving) = (Vec::new(), Vec::new());
    for (i, ca) in elab.continuous_assigns.iter().enumerate() {
        let drives = match ca {
            ContinuousAssignment::PlainLink {
                lhs,
                rhs_parent_scoped,
                ..
            } => {
                // An inout port's connection drives nothing (§23.3.3.3).
                if !nets.contains(canonical(elab, lhs)) && !starts_at_the_top(elab, lhs)
                    || *rhs_parent_scoped && elab.net_port_merges.contains_key(lhs.as_str())
                {
                    continue;
                }
                add(&make_ident_expr(lhs.as_str()), Some(ca), false)
            }
            ContinuousAssignment::Full(f) => add(&f.lhs, Some(ca), false),
        };
        if drives {
            driving.push(i);
        }
    }
    // Drivers inside instances may still be pending and count like the others.
    for (i, p) in elab.pending_cont_assign.iter().enumerate() {
        if add(&p.materialize_lhs(), None, false) {
            pending_driving.push(i);
        }
    }
    // §29.3: a UDP writes its bit directly, so the ports of its net stay copies.
    for u in &elab.udp_instances {
        add(&u.output, None, true);
    }
    // §28.8: a switch on a part of a net passes what is no driver of the net.
    for sw in &elab.tran_switches {
        add(&sw.a, None, true);
        add(&sw.b, None, true);
    }
    // §14.16: a clocking output drives the net it names, so it cannot move.
    let clocked: Vec<String> = elab
        .clocking_blocks
        .values()
        .flat_map(|cd| &cd.signals)
        .filter(|s| !matches!(s.direction, PortDirection::Input))
        .filter_map(|s| match &s.bound_to {
            Some(e) => ident_flat_name(e),
            None => Some(s.name.name.clone()),
        })
        .filter(|n| nets.contains(n))
        .collect();
    for n in clocked {
        let hi = elab.signals.get(&n).map_or(1, |s| s.width.max(1)) - 1;
        drivers.entry(n.clone()).or_default().push(Driver {
            bits: Bits { net: n, lo: 0, hi },
            exact: false,
            port: None,
            fixed: false,
        });
    }

    let mut ports = Ports {
        elab,
        connections,
        drivers,
        contended: HashMap::default(),
        merged: HashMap::default(),
    };
    let mut names: Vec<String> = ports
        .connections
        .keys()
        .filter(|p| nets.contains(*p))
        .cloned()
        .collect();
    // Sorted, as the order of a hash map would show in the result.
    names.sort_unstable();
    names.retain(|p| ports.merge(p, &own));
    if !names.is_empty() {
        ports.refuse_groups(&mut names);
    }
    if names.is_empty() {
        return Vec::new();
    }

    // The new targets and connections, then the change itself.
    let mut targets: Vec<(usize, Expression)> = Vec::new();
    let mut connects: Vec<(usize, ContinuousAssignment)> = Vec::new();
    for i in driving {
        let ca = &elab.continuous_assigns[i];
        // The connection turns round: the port reads its net (`port = net`).
        if let Some(port) = connected_port(elab, ca).filter(|p| ports.is_merged(p)) {
            let net = ca.lhs_expr().into_owned();
            connects.push((
                i,
                ContinuousAssignment::plain_scoped(make_ident_expr(port), net, true),
            ));
            continue;
        }
        // `None` where the target stays. The connection of an inout port drives
        // nothing (§23.3.3.3).
        let new = match ca {
            ContinuousAssignment::PlainLink {
                lhs,
                rhs_parent_scoped,
                ..
            } => {
                if !ports.is_merged(lhs.as_str())
                    || *rhs_parent_scoped && elab.net_port_merges.contains_key(lhs.as_str())
                {
                    None
                } else {
                    ports.retarget(&make_ident_expr(lhs.as_str()))
                }
            }
            ContinuousAssignment::Full(f) => ports.retarget(&f.lhs),
        };
        if let Some(new) = new {
            targets.push((i, new));
        }
    }
    let pending: HashMap<usize, Expression> = pending_driving
        .into_iter()
        .filter_map(|i| {
            let lhs = elab.pending_cont_assign[i].materialize_lhs();
            Some((i, ports.retarget(&lhs)?))
        })
        .collect();
    // Per merged port: its net, and whether it is the whole net.
    let merged: Vec<(String, String, bool)> = names
        .iter()
        .map(|p| {
            let part = &ports.connections[p].parts[0];
            let whole = names_net(elab, part);
            (p.clone(), part.bits.net.clone(), whole)
        })
        .collect();
    let mut connections = ports.connections;

    // `ports` borrows the design, so the changes are made only now.
    for (i, ca) in connects {
        elab.continuous_assigns[i] = ca;
    }
    for (i, lhs) in targets {
        elab.continuous_assigns[i].make_full_mut().lhs = lhs;
    }
    // The list is made again only when a driver leaves it.
    if !pending.is_empty() {
        let mut pending = pending;
        for (i, p) in std::mem::take(&mut elab.pending_cont_assign)
            .into_iter()
            .enumerate()
        {
            // A pending target is text in the scope of its instance, where the net
            // outside has no name, so a moved driver leaves the list.
            match pending.remove(&i) {
                Some(lhs) => {
                    let mut ca = p.materialize(&elab.parameters);
                    ca.make_full_mut().lhs = lhs;
                    elab.continuous_assigns.push(ca);
                }
                None => elab.pending_cont_assign.push(p),
            }
        }
    }
    let connected = merged
        .iter()
        .filter_map(|(p, ..)| Some((p.clone(), connections.remove(p)?)))
        .collect();
    for (port, net, whole) in merged {
        // The port reads the net now. As the output of a gate it would read x
        // for a z (§28.4).
        elab.gate_driven_nets.remove(&port);
        if let Some(fall) = elab.gate_fall_delays.remove(&port) {
            elab.gate_fall_delays.insert(net.clone(), fall);
        }
        // A name for a whole net shares its storage; one for some of its bits
        // can't, and stays a reader of them.
        if whole {
            elab.net_port_merges.insert(port, net);
        }
    }
    connected
}

/// The entry of a merged port in `strength_drivers`: its net and the first and
/// last bit of it that the port is.
const PORT_STRENGTH: &str = "$__port_strength";

/// The name of a merged port shows the strength of its net, as `%v` and
/// `$dumpports` read it (§21.2.1.5, §21.7.4). The entry only names the net: a
/// copy of the drivers for each of many ports on one net grows with the
/// square of their number.
pub(super) fn record_port_strengths(
    elab: &mut ElaboratedModule,
    mut ports: Vec<(String, Connection)>,
) {
    let span = Span::dummy();
    // A port inside another merged port waits for the outer one.
    loop {
        let before = ports.len();
        ports.retain(|(port, connection)| {
            let b = &connection.parts[0].bits;
            // No entry yet: a merged port of a later round, or no strengths.
            if !elab.strength_drivers.contains_key(&b.net) {
                return true;
            }
            let net = Expression::new(ExprKind::StringLiteral(b.net.clone()), span);
            let args = vec![net, width_literal(b.lo), width_literal(b.hi)];
            let entry = StrengthDriver {
                value: make_syscall(PORT_STRENGTH, args, span),
                ctl: None,
                s0: 0,
                s1: 0,
            };
            elab.strength_drivers.insert(port.clone(), vec![entry]);
            false
        });
        // A round without a new entry: the rest have no strength to show.
        if ports.is_empty() || ports.len() == before {
            return;
        }
    }
}

/// A width or bit number as an argument of an internal call.
fn width_literal(v: u32) -> Expression {
    const_value_literal(&Value::from_u64(u64::from(v), 32), Span::dummy()).expect("width literal")
}

impl ElaboratedModule {
    /// The drivers that give the net or port `name` its strength. Those of a
    /// port that is one net with what it is connected to are the drivers of
    /// that net, each at the port's bits.
    pub fn strength_drivers_of(&self, name: &str) -> Option<Vec<StrengthDriver>> {
        let own = self.strength_drivers.get(name)?;
        let number = |e: &Expression| u32::try_from(const_eval_i64_with_params(e, None)?).ok();
        // The entry of a merged port is one `PORT_STRENGTH` call; any other list
        // is the net's own.
        let port = match &own[..] {
            [d] => match &d.value.kind {
                ExprKind::SystemCall(call) if call.name == PORT_STRENGTH => match &call.args[..] {
                    [net, lo, hi] => match &net.kind {
                        ExprKind::StringLiteral(net) => Some((net, number(lo)?, number(hi)?)),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let Some((net, lo, hi)) = port else {
            return Some(own.clone());
        };
        let span = Span::dummy();
        // `value` at `width` bits, a z kept.
        let sized = |width: u32, value: Expression| {
            let args = vec![
                width_literal(width),
                strength_code_literal(6 * 8 + 6, span),
                make_fill_expr(true, span),
                value,
            ];
            make_syscall("$__sres", args, span)
        };
        let net_width = self.signals.get(net).map_or(hi + 1, |s| s.width.max(1));
        let mut drivers = self.strength_drivers_of(net)?;
        // The port is some bits of the net: shift each driver down to them, z kept.
        if lo > 0 || hi + 1 < net_width {
            for d in &mut drivers {
                let value = std::mem::replace(&mut d.value, make_z_expr(span));
                let bits = Expression::new(
                    ExprKind::Binary {
                        op: BinaryOp::ShiftRight,
                        left: Box::new(sized(net_width, value)),
                        right: Box::new(width_literal(lo)),
                    },
                    span,
                );
                d.value = sized(hi - lo + 1, bits);
            }
        }
        Some(drivers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elaborate(source: &str) -> ElaboratedModule {
        let (_, m) = crate::parse_and_elaborate_multi(
            &[source.to_owned()],
            Some("top"),
            &[],
            &["top.sv".to_owned()],
            &[],
        )
        .unwrap();
        m
    }

    /// The right sides of the assignments to `net`.
    fn drivers(m: &ElaboratedModule, net: &str) -> Vec<Expression> {
        m.continuous_assigns
            .iter()
            .filter(|ca| {
                cont_assign_driver_span(&ca.lhs_expr(), m).is_some_and(|(n, _, _)| n == net)
            })
            .map(|ca| ca.rhs_expr().into_owned())
            .collect()
    }

    /// The strength pairs `(s0, s1)` of the one resolution that drives `net`.
    fn resolved_pairs(m: &ElaboratedModule, net: &str) -> Vec<(i64, i64)> {
        let ds = drivers(m, net);
        let [
            Expression {
                kind: ExprKind::SystemCall(call),
                ..
            },
        ] = ds.as_slice()
        else {
            panic!("{net} has no single resolution: {ds:?}");
        };
        assert!(call.name.starts_with("$__sres"), "{net}: {}", call.name);
        let mut pairs: Vec<_> = call.args[1..]
            .chunks(3)
            .map(|d| const_eval_i64_with_params(&d[0], None).expect("a strength pair"))
            .map(|code| (code / 8, code % 8))
            .collect();
        pairs.sort_unstable();
        pairs
    }

    const CELLS: &str = "
module weak_inv(input a, output y); assign (weak1, weak0) y = ~a; endmodule
module pull_inv(input a, output y); not (pull1, pull0) (y, a); endmodule
module tri_buf(input a, en, output y); assign y = en ? a : 1'bz; endmodule
module outer(input a, output y); weak_inv u(.a(a), .y(y)); endmodule
module path_inv(input a, output y); not (weak1, weak0) (y, a); specify (a => y) = 3; endspecify endmodule
";

    /// The strengths `(s0, s1)` that a merged port shows, from its one entry.
    fn port_strengths(m: &ElaboratedModule, port: &str) -> Vec<(i64, i64)> {
        assert_eq!(m.strength_drivers[port].len(), 1);
        let drivers = m.strength_drivers_of(port).expect("drivers");
        let mut pairs: Vec<_> = drivers.iter().map(|d| (d.s0.into(), d.s1.into())).collect();
        pairs.sort_unstable();
        pairs
    }

    /// §23.3.3, §28.12: the weak driver of a cell resolves as weak with the
    /// strong driver of another, and the port of the cell reads the net.
    #[test]
    fn output_port_driver_keeps_its_strength() {
        for (cell, level) in [("weak_inv", 3), ("pull_inv", 5), ("outer", 3)] {
            let m = elaborate(&format!(
                "{CELLS}module top(input a, b, en, output w);
                   {cell} k(.a(a), .y(w)); tri_buf d(.a(b), .en(en), .y(w)); endmodule"
            ));
            assert_eq!(resolved_pairs(&m, "w"), [(level, level), (6, 6)], "{cell}");
            let port = drivers(&m, "k.y");
            assert_eq!(port.len(), 1, "{cell}: {port:?}");
            assert_eq!(ident_flat_name(&port[0]).as_deref(), Some("w"), "{cell}");
            // `%v` of the port reads the strengths of the net (§21.2.1.5).
            let shown = port_strengths(&m, "k.y");
            assert_eq!(shown, [(level, level), (6, 6)], "{cell}");
        }
    }

    /// §23.3.3: also when the port is connected to a select.
    #[test]
    fn output_port_on_a_select_keeps_its_strength() {
        let m = elaborate(&format!(
            "{CELLS}module top(input [3:0] a, input en, output [0:3] w);
               weak_inv k(.a(a[0]), .y(w[2])); assign w = en ? a : 4'bz; endmodule"
        ));
        assert_eq!(resolved_pairs(&m, "w"), [(3, 3), (6, 6)]);
        assert_eq!(port_strengths(&m, "k.y"), [(3, 3), (6, 6)]);
    }

    /// Ports that join nets are merged together or not at all: a net type of
    /// its own on either side (§23.3.3.7), a concatenation, a `buf` (§28.4),
    /// a UDP (§29.3), and on a select a force (§10.6.2) keep them copies.
    #[test]
    fn a_form_that_is_not_merged_keeps_its_neighbours_copies() {
        let near = "weak_inv near(.a(a[1]), .y(w[1])); tri_buf n(.a(a[2]), .en(en), .y(w[1]));";
        let on = |k: &str| format!("{k} assign w[2] = en ? a[3] : 1'bz;");
        for (body, merged) in [
            (on("weak_inv k(.a(a[0]), .y(w[2]));"), true),
            (on("weak_tri0 k(.a(a[0]), .y(w[2]));"), false),
            (on("tri0_o k(.a(a[0]), .y(w[2]));"), false),
            (
                on("sup k(.y(w[2])); weak_inv l(.a(a[0]), .y(w[2]));"),
                false,
            ),
            (on("weak2 k(.a(a[1:0]), .y({w[2], o}));"), false),
            (on("weak_inv k(.a(a[0]), .y({w[2]}));"), false),
            (
                on("weak_inv k(.a(a[0]), .y(w[2])); pair j(a[1:0], {o, w[0]});"),
                false,
            ),
            (on("weak_buf k(.a(a[0]), .y(w[2]));"), true),
            (on("weak_udp k(.a(a[0]), .y(w[2]));"), false),
            (
                on("weak_inv k(.a(a[0]), .y(w[2])); initial force k.y = 1;"),
                false,
            ),
            (
                on("outer k(.a(a[0]), .y(w[2])); initial release k.u.y;"),
                false,
            ),
            (on("weak_inv k(.a(a[0]), .y(w[2])); buf (w[0], en);"), true),
            (
                on("weak_inv k(.a(a[0]), .y(w[2])); inv_p (w[0], en);"),
                false,
            ),
            (on("weak_inv k(.a(a[0]), .y(w[2])); tran (w[0], o);"), false),
        ] {
            let m = elaborate(&format!(
                "{CELLS}
primitive inv_p(y, a); output y; input a; table 0 : 1; 1 : 0; endtable endprimitive
module weak_tri0(input a, output tri0 y); assign (weak1, weak0) y = a; endmodule
module tri0_o(input a, output tri0 y); assign y = a ? 1'b1 : 1'bz; endmodule
module sup(output supply0 y); endmodule
module weak2(input [1:0] a, output [1:0] y); assign (weak1, weak0) y = a; endmodule
module pair(input [1:0] a, inout [1:0] y); assign y = a; endmodule
module weak_buf(input a, output y); buf (weak1, weak0) (y, a); endmodule
module weak_udp(input a, output y); inv_p (weak1, weak0) u(y, a); endmodule
module top(input [3:0] a, input en, output [3:0] w, output o); {near} {body} endmodule"
            ));
            let port = drivers(&m, "near.y");
            let one_net =
                cont_assign_driver_span(&port[0], &m).is_some_and(|(net, _, _)| net == "w");
            assert_eq!(one_net, merged, "{body}: {port:?}");
        }
    }

    /// A force is fine where the port is one whole net; a UDP is not.
    #[test]
    fn a_forced_port_on_a_whole_net_is_merged() {
        for (more, merged) in [
            ("initial force k.y = 1;", true),
            ("inv_p (pull1, pull0) (w, b);", false),
        ] {
            let m = elaborate(&format!(
                "{CELLS}
primitive inv_p(y, a); output y; input a; table 0 : 1; 1 : 0; endtable endprimitive
module top(input a, b, en, output w);
  weak_inv k(.a(a), .y(w)); tri_buf d(.a(b), .en(en), .y(w)); {more} endmodule"
            ));
            let port = drivers(&m, "k.y");
            let net = ident_flat_name(&port[0]);
            assert_eq!(net.as_deref() == Some("w"), merged, "{more} {port:?}");
        }
    }

    /// §23.3.3.7: nets inside a cell stay apart where its port leads to a net
    /// with a type, which resolves their drivers in its own way.
    #[test]
    fn nets_behind_a_port_on_a_typed_net_stay_apart() {
        for (kind, merged) in [("wire", true), ("wand", false), ("tri1", false)] {
            let m = elaborate(&format!(
                "{CELLS}
module both(input a, b, output y); weak_inv u(.a(a), .y(y)); assign (weak1, weak0) y = b; endmodule
module top(input a, b, output {kind} w); both k(.a(a), .b(b), .y(w)); endmodule"
            ));
            let port = drivers(&m, "k.u.y");
            let net = ident_flat_name(&port[0]);
            assert_eq!(net.as_deref() == Some("k.y"), merged, "{kind} {port:?}");
        }
    }

    /// §38.34: a name made at run time may be that of a port, which on a
    /// select then stays a copy.
    #[test]
    fn a_port_on_a_select_that_run_time_names_may_write_stays_a_copy() {
        let import = |f: &str| format!("import \"DPI-C\" {f}(string p, int v);");
        for (item, library, merged) in [
            (String::new(), false, true),
            (String::new(), true, false),
            (import("function int look"), false, true),
            (import("context function int poke"), false, false),
            (import("function int uvm_hdl_force"), false, false),
            (import("function int uvm_hdl_deposit"), false, false),
            ("initial if (a) $deposit(k.y, 1);".into(), false, false),
        ] {
            for (target, whole) in [("v[1]", false), ("o", true)] {
                set_vpi_net_drivers(library);
                let m = elaborate(&format!(
                    "{CELLS} module top(input a, b, en, output wire [1:0] v, output o); {item}
weak_inv k(.a(a), .y({target})); tri_buf t(.a(b), .en(en), .y({target})); endmodule"
                ));
                set_vpi_net_drivers(false);
                let port = drivers(&m, "k.y");
                let is_net = ident_flat_name(&port[0]).as_deref() == Some("o")
                    || matches!(port[0].kind, ExprKind::Index { .. });
                assert_eq!(
                    is_net,
                    merged || whole,
                    "{item} {library} {target}: {port:?}"
                );
            }
        }
    }

    /// §28.4: the port of a gate reads its net and is no gate's output, which
    /// would read x for a z.
    #[test]
    fn a_merged_port_is_not_the_output_of_a_gate() {
        for target in ["v[1]", "o"] {
            let m = elaborate(&format!(
                "{CELLS} module top(input a, b, en, output wire [1:0] v, output o);
pull_inv k(.a(a), .y({target})); tri_buf t(.a(b), .en(en), .y({target})); endmodule"
            ));
            assert_eq!(port_strengths(&m, "k.y"), [(5, 5), (6, 6)], "{target}");
            assert!(!m.gate_driven_nets.contains("k.y"), "{target}");
        }
    }

    /// The stages that keep each driver's value for a foreign library (§38.34)
    /// do not keep a port a copy.
    #[test]
    fn a_port_on_a_net_with_staged_drivers_is_merged() {
        let source = format!(
            "{CELLS}module top(input [1:0] a, input en, output w);
               assign (weak1, strong0) w = a[0]; assign w = en ? a[1] : a[0]; pullup (w);
               weak_inv k(.a(en), .y(w)); endmodule"
        );
        for stages in [false, true] {
            set_vpi_net_drivers(stages);
            let m = elaborate(&source);
            set_vpi_net_drivers(false);
            let port = drivers(&m, "k.y");
            let net = ident_flat_name(&port[0]);
            assert_eq!(net.as_deref(), Some("w"), "stages {stages}: {port:?}");
        }
    }

    /// Without another driver, with strong drivers alone, or with a module
    /// path to it (§30.4), an output port stays the copy it is.
    #[test]
    fn other_output_ports_stay_copies() {
        for (body, port) in [
            ("weak_inv k(.a(a), .y(w));", "k.y"),
            (
                "tri_buf k(.a(a), .en(en), .y(w)); tri_buf d(.a(b), .en(~en), .y(w));",
                "k.y",
            ),
            ("tri_buf k(.a(a), .en(en), .y(w)); pullup (w);", "k.y"),
            (
                "path_inv k(.a(a), .y(w)); tri_buf d(.a(b), .en(en), .y(w));",
                "k.y",
            ),
        ] {
            let m = elaborate(&format!(
                "{CELLS}module top(input a, b, en, output w); {body} endmodule"
            ));
            let ds = drivers(&m, port);
            assert!(
                ds.iter()
                    .all(|e| ident_flat_name(e).as_deref() != Some("w")),
                "{body}: {ds:?}"
            );
        }
    }

    /// §7.2.1, §23.3.3: a member of a struct net is a select of it, in the top
    /// scope and below. A force of the port (§10.6.2) keeps both ports copies.
    #[test]
    fn a_port_on_a_member_of_a_struct_net_is_merged_as_on_a_select() {
        let nets = "wire struct packed {logic a; logic b;} s;
weak_inv k(.a(a), .y(s.a)); weak_inv l(.a(b), .y(s[1]));";
        for (force, merged) in [("", true), ("initial force k.y = 1;", false)] {
            for below in [false, true] {
                let (path, inst) = if below {
                    ("m.", "mid m(a, b);")
                } else {
                    ("", nets)
                };
                let force = if below {
                    force.replace("k.y", "m.k.y")
                } else {
                    force.into()
                };
                let m = elaborate(&format!(
                    "{CELLS}module mid(input a, b); {nets} endmodule
module top(input a, b); {inst} {force} endmodule"
                ));
                for port in ["k", "l"] {
                    let ds = drivers(&m, &format!("{path}{port}.y"));
                    let net = cont_assign_driver_span(&ds[0], &m);
                    let of_s = net.is_some_and(|(n, lo, hi)| n == format!("{path}s") && lo == hi);
                    assert_eq!(of_s, merged, "{path}{port} {force}: {ds:?}");
                }
            }
        }
    }

    /// §28.16: a net delay acts between the drivers and the net. A port on a
    /// bit of the net must not read the side before it.
    #[test]
    fn a_port_on_a_bit_of_a_delayed_net_stays_a_copy() {
        for delay in ["", "#5", "#(2, 3)"] {
            let m = elaborate(&format!(
                "{CELLS}module top(input a, b, output [3:0] o); wire [3:0] {delay} v;
weak_inv k(.a(a), .y(v[1])); assign v[1] = b; assign o = v; endmodule"
            ));
            let port = drivers(&m, "k.y");
            let reads_net = cont_assign_driver_span(&port[0], &m).is_some();
            assert_eq!(reads_net, delay.is_empty(), "{delay}: {port:?}");
        }
    }

    /// §23.6: a driver may name the port, or the net, from the top scope. It is
    /// not counted with the others, so the port stays a copy. An instance with
    /// the name of the top hides it, but not from `$root`.
    #[test]
    fn a_port_with_a_driver_named_from_the_top_scope_stays_a_copy() {
        let twin = "outer top(.a(a), .y(o));";
        for (target, twin, merged) in [
            ("k.y", "", true),
            ("top.k.y", "", false),
            ("top.w", "", false),
            ("{p, $root.top.k.y}", "", false),
            ("top.k.y", twin, true),
            ("$root.top.k.y", twin, false),
        ] {
            for below in [false, true] {
                let assign = format!("assign {target} = {{2{{b}}}};");
                let (here, there) = match below {
                    // The names that don't start at the top scope.
                    true if merged => continue,
                    true => ("", assign.as_str()),
                    false => (assign.as_str(), ""),
                };
                let m = elaborate(&format!(
                    "{CELLS}module low(input b, output p); {there} endmodule
module top(input a, b, en, output w, output o, p); weak_inv k(.a(a), .y(w)); low l(b, p);
tri_buf d(.a(b), .en(en), .y(w)); {here} {twin} endmodule"
                ));
                let port = drivers(&m, "k.y");
                let of_w = ident_flat_name(&port[0]).as_deref() == Some("w");
                assert_eq!(of_w, merged, "{target} {twin} {below}: {port:?}");
            }
        }
    }

    /// §7.2.1, §11.5.1: a driver of a select in a member, or of a variable bit,
    /// is not counted with the others, so the ports beside it stay copies.
    #[test]
    fn a_port_beside_a_driver_of_unknown_bits_stays_a_copy() {
        for (other, merged) in [
            ("assign s[2] = b;", true),
            ("assign s.a = b;", true),
            ("assign s.m[0] = b;", false),
            ("tri_buf t(.a(a), .en(b), .y(s.m[0]));", false),
            ("assign s[i] = b;", false),
        ] {
            let m = elaborate(&format!(
                "{CELLS}module top(input a, b, input [1:0] i, output [2:0] o);
wire struct packed {{logic a; logic [1:0] m;}} s; assign o = s;
weak_inv k(.a(a), .y(s[2])); weak_inv l(.a(b), .y(s[2])); {other} endmodule"
            ));
            let port = drivers(&m, "k.y");
            let of_s = cont_assign_driver_span(&port[0], &m).is_some_and(|(n, ..)| n == "s");
            assert_eq!(of_s, merged, "{other}: {port:?}");
        }
    }
}
