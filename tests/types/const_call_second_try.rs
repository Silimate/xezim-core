//! IEEE 1800-2023 §13.4.3, §26.3: a call of a constant function with a packed
//! array of structures is evaluated a second time, without the whole array,
//! when the first try meets something it cannot be sure of, such as a write at
//! an index with x bits (§11.5.1). Both tries read the actuals in the scope of
//! the call: the parameters of the instance, those its package imports, and
//! those of a class specialization laid over them. An instance's own table is
//! known by its address, so that a parameter override reads the imports of the
//! module that wrote it.

const SOURCE: &str = "\
package p;
  typedef struct packed { logic v; logic [7:0] a; } r_t;
  typedef r_t [2:0] map_t;
  // Every value is known, so one try is enough.
  function automatic int once(int n);
    map_t m; m = '0; m[1] = '{v: 1, a: n}; return n * 1000 + m[1].a;
  endfunction
  // The index of `w` has x bits, so there is a second try. It keeps one element
  // of `m`, on which the result does not depend.
  function automatic int twice(int n);
    map_t m; logic [1:0] k; logic [3:0] w;
    m = '0; k = 'x; w = '0; w[k] = 1'b1; return n * 1000;
  endfunction
  parameter int NA = 5;
  class c #(int W = 4);
    localparam int ONCE = once(W + NA);
    localparam int TWICE = twice(W + NA);
  endclass
endpackage
package q;
  parameter int NA = 50;
endpackage
module kid import p::*; #(parameter int K = 3, parameter int J = 3);
  localparam int A = once(K + NA);
  localparam int B = twice(K + NA);
  localparam int C = c#(20 + K)::ONCE;
  localparam int D = c#(20 + K)::TWICE;
  // A generate condition is evaluated without the module's own tables.
  if (once(K + NA) == A && K != 0) begin : ga logic hit; end
  if (twice(K + NA) == (K + 5) * 1000) begin : gb logic hit; end
endmodule
module mid import q::*; ();
  // `NA` is q's here, and p's in the definition of `kid`.
  kid #(.K(p::once(NA)), .J(p::twice(NA + 1))) u();
endmodule
module top; mid m(); kid #(.K(2)) k(); endmodule
";

#[test]
fn both_tries_read_the_scope_of_the_call() {
    let sources = [SOURCE.to_string()];
    let m =
        xezim_core::parse_and_elaborate_multi(&sources, Some("top"), &[], &["top.sv".into()], &[])
            .unwrap_or_else(|e| panic!("{e}"))
            .1;
    let got: Vec<String> = [
        "m.u.K", "m.u.J", "k.A", "k.B", "k.C", "k.D", "m.u.A", "m.u.B", "m.u.C", "m.u.D",
    ]
    .iter()
    .map(|name| {
        let value = m.parameters.get(*name).map(|v| v.to_dec_string());
        format!("{name} {}", value.unwrap_or_default())
    })
    .collect();
    // `kid` below `top` has K = 2: the actual of A and B is 7, that of C and D
    // is 27. The overrides in `mid` read q's NA, 50, so the actuals below it
    // are 50055 and 50075. `once` adds the low 8 bits of its actual.
    let expected = "\
m.u.K 50050
m.u.J 51000
k.A 7007
k.B 7000
k.C 27027
k.D 27000
m.u.A 50055135
m.u.B 50055000
m.u.C 50075155
m.u.D 50075000";
    assert_eq!(got.join("\n"), expected);
    for hit in ["k.ga.hit", "k.gb.hit", "m.u.ga.hit", "m.u.gb.hit"] {
        assert!(m.signals.contains_key(hit), "no {hit}");
    }
}
