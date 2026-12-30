//! IEEE 1800-2023 §23.3.3.5, §11.4.12.1: an element of an instance array whose
//! input port takes a bit of a replication (`.clk({4{clk}})`) keeps a net of its
//! own for the port. Its processes then wait on that net, and not on a select
//! of the replication, which would have to be evaluated at every wake-up.

use xezim_core::ast::expr::{ExprKind, Expression};
use xezim_core::elaborate::ElaboratedModule;

fn elaborated(src: &str) -> ElaboratedModule {
    let name = "replicated.sv".to_string();
    let result =
        xezim_core::parse_and_elaborate_multi(&[src.to_string()], Some("top"), &[], &[name], &[]);
    result.expect("elaborate").1
}

/// The dotted name that `e` is, or `None` for any other expression.
fn name(e: &Expression) -> Option<String> {
    let ExprKind::Ident(h) = &e.kind else {
        return None;
    };
    let parts: Vec<_> = h.path.iter().map(|s| s.name.name.as_str()).collect();
    Some(parts.join("."))
}

/// What the continuous assignments, those that are finished on demand
/// included, assign to each named target, if it is a name as well.
fn assigns(model: &mut ElaboratedModule) -> Vec<(String, Option<String>)> {
    let pending: Vec<_> = std::mem::take(&mut model.pending_cont_assign)
        .into_iter()
        .map(|p| p.materialize(&model.parameters))
        .collect();
    let all = model.continuous_assigns.iter().chain(&pending);
    all.filter_map(|ca| Some((name(&ca.lhs_expr())?, name(&ca.rhs_expr()))))
        .collect()
}

/// The port is assigned either way. What matters is that the element reads the
/// port, and not the select of the replication in its place.
#[test]
fn an_element_reads_its_port_and_not_the_replication() {
    for actual in ["{4{clk}}", "{2{clk, en}}", "{4{clk & en}}"] {
        let mut model = elaborated(&format!(
            "module element(input logic clk, output logic seen);
  assign seen = clk;
endmodule
module top;
  logic clk, en;
  logic [3:0] seen;
  element u [3:0] (.clk({actual}), .seen(seen));
endmodule"
        ));
        let assigns = assigns(&mut model);
        for i in 0..4 {
            let read = (format!("u[{i}].seen"), Some(format!("u[{i}].clk")));
            assert!(assigns.contains(&read), "{actual}: {read:?} in {assigns:?}");
        }
    }
}
