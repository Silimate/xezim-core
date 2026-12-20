//! §10.6.2, §23.3.3: an input port that a `force` or `release` names keeps
//! its own storage, fed from its actual, so the force reaches the instance
//! alone and not the signal connected to it.
use xezim_core::elaborate::ElaboratedModule;

fn design(top_body: &str, child_body: &str) -> ElaboratedModule {
    let source = format!(
        "module child(input logic c, input logic d, output logic o, input logic [3:0] v);
  {child_body}
endmodule
module top; logic clk, en, out; logic [3:0] bus;
  child u(.c(clk), .d(en), .o(out), .v(bus));
  {top_body}
endmodule"
    );
    xezim_core::parse_and_elaborate_multi(&[source], Some("top"), &[], &["top.sv".to_string()], &[])
        .expect("elaborate")
        .1
}

/// Whether the formal is merged into its actual's storage.
fn merged(design: &ElaboratedModule, formal: &str) -> bool {
    design.port_aliases.get(formal).is_some()
}

#[test]
fn a_forced_input_port_keeps_its_own_storage() {
    let d = design("initial begin force u.c = 0; release top.u.v[1]; end", "");
    assert!(!merged(&d, "u.c"));
    assert!(!merged(&d, "u.v"));
    // An input port that no force names is still merged.
    assert!(merged(&d, "u.d"));
}

#[test]
fn a_force_inside_the_instance_keeps_its_own_port() {
    let d = design("", "initial force c = 1;");
    assert!(!merged(&d, "u.c"));
    assert!(merged(&d, "u.d"));
}

#[test]
fn a_forced_output_port_is_still_merged() {
    let d = design("initial force u.o = 1;", "assign o = c;");
    assert!(merged(&d, "u.o"));
}
