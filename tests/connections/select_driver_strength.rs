//! A driver with a strength on part of a net (§28.11, §28.12).

use xezim_core::ast::expr::{ExprKind, Expression};
use xezim_core::elaborate::{ElaboratedModule, StrengthDriver};

fn elaborate(src: &str) -> ElaboratedModule {
    let (_, m) = xezim_core::parse_and_elaborate_multi(
        &[src.to_owned()],
        Some("top"),
        &[],
        &["top.sv".to_owned()],
        &[],
    )
    .unwrap();
    m
}

fn only_driver<'a>(m: &'a ElaboratedModule, net: &str) -> &'a StrengthDriver {
    let drivers = m.strength_drivers.get(net).map_or(&[][..], |d| &d[..]);
    assert_eq!(drivers.len(), 1, "{net}");
    &drivers[0]
}

/// §6.3.2.2, §28.11: a driver inside an instance resolves with its strength
/// where it drives a bit or a part of the net outside.
#[test]
fn driver_in_an_instance_keeps_its_strength_on_part_of_a_net() {
    for (range, actual) in [("", "v[1]"), ("[1:0]", "v[3:2]"), ("[0:0]", "v[2:2]")] {
        let m = elaborate(&format!(
            "module c(input d, inout wire {range} p); assign (highz1, strong0) p = {{2{{d}}}}; endmodule
module top(input d, output wire [3:0] v); c u(d, {actual}); endmodule"
        ));
        let d = only_driver(&m, "v");
        assert_eq!((d.s0, d.s1), (6, 0), "{actual}");
    }
}

/// §23.3.3, §29.3: a port takes no driver of its whole width where the net it is
/// connected to keeps one per bit, at any depth.
#[test]
fn a_port_keeps_its_selects_where_its_net_does() {
    for (other, kept) in [
        ("p i(v[2], a);", true),
        ("wire o; c2 j(a, {o, v[2]});", true),
        ("assign v[2] = a;", false),
    ] {
        for (inst, port) in [("c", "u.y"), ("w", "u.u.y")] {
            let m = elaborate(&format!(
                "primitive p(y, a); output y; input a; table 0 : 0; 1 : 1; endtable endprimitive
module c(input d, output wire [2:0] y); assign (highz1, strong0) y[1] = d; endmodule
module w(input d, output wire [2:0] y); c u(d, y); endmodule
module c2(input a, inout wire [1:0] q); assign q = a; endmodule
module top(input d, a, output wire [2:0] v); {inst} u(d, v); {other} endmodule"
            ));
            let name = |e: &Expression| match &e.kind {
                ExprKind::Ident(h) if h.path.iter().all(|s| s.selects.is_empty()) => h
                    .path
                    .iter()
                    .map(|s| s.name.name.as_str())
                    .collect::<Vec<_>>()
                    .join("."),
                _ => String::new(),
            };
            let widened = m
                .continuous_assigns
                .iter()
                .any(|ca| name(&ca.lhs_expr()) == port);
            assert_eq!(widened, !kept, "{inst} {other}");
        }
    }
}

/// A net keeps a driver per bit beside a UDP, which writes its bit directly
/// (§29.3), and as a trireg,
/// whose charge is weaker than a driver (§6.6.4). So does one in a driven
/// concatenation, which the drivers of its bits do not include.
#[test]
fn a_net_with_a_udp_or_a_charge_keeps_a_driver_per_bit() {
    let whole = |e: &Expression| matches!(&e.kind, ExprKind::Ident(h) if h.path[0].selects.is_empty() && h.path[0].name.name == "v");
    for (net, other, kept) in [
        ("wire", "p i(v[2], a);", true),
        ("trireg", "assign v[2] = a;", true),
        ("wire", "wire o; c2 j(a, {o, v[2]});", true),
        ("wire", "assign v[2] = a;", false),
        ("wire", "buf (v[2], a);", false),
        ("wire", "not (v[2], a);", false),
        ("wire", "bufif1 (v[2], a, d);", false),
        ("wire", "pullup (v[2]);", false),
    ] {
        let m = elaborate(&format!(
            "primitive p(y, a); output y; input a; table 0 : 0; 1 : 1; endtable endprimitive
module c(input d, inout wire q); assign (highz1, strong0) q = d; endmodule
module c2(input a, inout wire [1:0] q); assign q = a; endmodule
module top(input d, a, output {net} [2:0] v); c u(d, v[1]); {other} endmodule"
        ));
        let widened = m.continuous_assigns.iter().any(|ca| whole(&ca.lhs_expr()));
        assert_eq!(widened, !kept, "{net} {other}");
    }
}

/// §10.11: the same inside an instance, where the concatenation or the trireg
/// has the name of an alias of the net.
#[test]
fn an_alias_in_a_concatenation_keeps_a_driver_per_bit() {
    for alias in ["v = w", "w = v"] {
        for (net, other) in [
            ("wire", "assign {o, v[2]} = {2{a}};"),
            ("wire", "assign {o, w[2]} = {2{a}};"),
            ("trireg", "assign v[2] = a;"),
            ("trireg", "assign w[2] = a;"),
        ] {
            let m = elaborate(&format!(
                "module c(input d, a, output wire o, output wire [2:0] q); {net} [2:0] v, w;
alias {alias}; {other} assign (highz1, strong0) v[1] = d; assign q = v; endmodule
module top(input d, a, output wire o, output wire [2:0] q); c u(d, a, o, q); endmodule"
            ));
            let widened = m.continuous_assigns.iter().any(|ca| {
                matches!(ca.lhs_ident_name().as_deref(), Some("u.v" | "u.w"))
                    && !matches!(ca.rhs_expr().kind, ExprKind::Ident(_))
            });
            assert!(!widened, "{alias} {net} {other}");
        }
    }
}

/// §6.6.1: a net keeps a driver per select beside a driver that the resolution
/// does not count, as a driver of the whole net would overwrite that one: one
/// named from the top scope or from `$root` (§23.6), also through a port, a
/// select in a member (§7.2.1) and a variable index (§11.5.1).
#[test]
fn a_net_with_an_uncounted_driver_keeps_a_driver_per_select() {
    let wire = "wire [2:0] n;";
    let pair = "wire struct packed {logic a; logic [1:0] m;} n;";
    for (net, strong, other) in [
        (wire, "n[1]", "assign top.u.n[0] = a;"),
        (wire, "n[1]", "assign $root.top.u.n[0] = a;"),
        (wire, "n[1]", "assign {o, top.u.n[0]} = {2{a}};"),
        (wire, "n[1]", "io k(a, top.u.n[0]);"),
        (wire, "n[1]", "out k(a, top.u.n[0]);"),
        (wire, "n[1]", "assign n[i] = a;"),
        (pair, "n.a", "assign n.m[0] = a;"),
        (pair, "n.a", "out k(a, n.m[0]);"),
    ] {
        let m = elaborate(&format!(
            "module io(input a, inout wire y); assign y = a; endmodule
module out(input a, output wire y); assign y = a; endmodule
module c(input d, a, input [1:0] i, output wire [2:0] q, output wire o);
{net} assign (strong1, pull0) {strong} = d; {other} assign q = n; endmodule
module top(input d, a, input [1:0] i, output wire [2:0] q, output wire o); c u(d, a, i, q, o); endmodule"
        ));
        let widened = m
            .continuous_assigns
            .iter()
            .any(|ca| ca.lhs_ident_name().as_deref() == Some("u.n"));
        assert!(!widened, "{net} {other}");
    }
}

/// §10.11: the same where the driver that is not counted has the name of an alias
/// of the net.
#[test]
fn an_alias_of_an_uncounted_target_keeps_a_driver_per_select() {
    let wire = "wire [2:0] n, w;";
    let pair = "wire struct packed {logic a; logic [1:0] m;} n, w;";
    for alias in ["n = w", "w = n"] {
        for (nets, strong, other) in [
            (wire, "n[1]", "assign w[i] = a;"),
            (wire, "w[1]", "assign n[i] = a;"),
            (wire, "n[1]", "assign top.u.w[0] = a;"),
            (wire, "w[1]", "assign $root.top.u.n[0] = a;"),
            (pair, "n.a", "assign w.m[0] = a;"),
            (pair, "w.a", "assign n.m[0] = a;"),
        ] {
            let m = elaborate(&format!(
                "module c(input d, a, input [1:0] i, output wire [2:0] q);
{nets} alias {alias}; assign (strong1, pull0) {strong} = d; {other} assign q = n; endmodule
module top(input d, a, input [1:0] i, output wire [2:0] q); c u(d, a, i, q); endmodule"
            ));
            let widened = m
                .continuous_assigns
                .iter()
                .any(|ca| matches!(ca.lhs_ident_name().as_deref(), Some("u.n" | "u.w")));
            assert!(!widened, "{alias} {nets} {strong} {other}");
        }
    }
}

/// §10.11, §10.6.2: a port on an alias net keeps the select its driver has, so
/// that a force of the port replaces the driver.
#[test]
fn a_port_on_an_alias_net_keeps_its_select() {
    for net in ["v", "w"] {
        let m = elaborate(&format!(
            "module c(input d, output wire [0:0] y); assign (strong1, pull0) y[0] = d; endmodule
module top(input d, output wire o); wire v, w; alias v = w; c u(d, {net}); assign o = v; endmodule"
        ));
        assert!(!m.strength_drivers.contains_key("u.y"), "{net}");
    }
}
