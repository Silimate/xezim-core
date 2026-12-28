//! IEEE 1800-2023 §6.16, §7.12, §11.2.1, §13.4.3: the localparams of an
//! instantiated module can call the built-in methods of a parameter and
//! constant functions that take arrays and strings.

fn parameter(name: &str) -> xezim_core::Value {
    let src = r#"package p;
  parameter string STR = "abc"; parameter int IA[3] = '{4, 5, 6};
  function automatic int sumf(input int a[3]); int s = 0; foreach (a[i]) s += a[i]; return s; endfunction
  function automatic int upto(input int a[3], int v); int n = 0;
    for (int i = 0; i < 3; i++) begin if (a[i] == v) break; n++; end return n; endfunction
  function automatic string rep(string s, int n); string r = ""; repeat (n) r = {r, s}; return r; endfunction
endpackage
module c #(parameter string S = "", parameter int A[3] = '{0, 0, 0});
  localparam int L = p::STR.len(), M = S.len(), T = A.sum(), U = p::IA.sum();
  localparam int X = p::sumf(A), Y = p::sumf(p::IA), W = p::upto(A, 3), R = p::rep(S, 3).len();
endmodule
module top; c #(.S("hello"), .A('{1, 2, 3})) u(); endmodule"#;
    let design = xezim_core::parse_and_elaborate_multi(
        &[src.to_string()],
        Some("top"),
        &[],
        &["constants.sv".to_string()],
        &[],
    )
    .expect("elaborate")
    .1;
    design.parameters[name].clone()
}

// silimate: §10.9.1, §13.4.3
#[test]
fn a_pattern_with_index_keys_keeps_its_elements() {
    let design = xezim_core::parse_and_elaborate_multi(
        &["module top;
  localparam int K = 1;
  function automatic int up(int a[3], int i); return a[i]; endfunction
  function automatic int down(int a[2:0], int i); return a[i]; endfunction
  function automatic int grid(int a[2][2], int i, int j); return a[i][j]; endfunction
  localparam int A = up('{0: 7, default: 1}, 0), B = up('{0: 7, default: 1}, 2);
  localparam int C = up('{2: 5, 0: 3, 1: 4}, 2), D = up('{K: 6, default: 2}, 1);
  localparam int E = down('{0: 7, default: 1}, 0), F = down('{0: 7, default: 1}, 2);
  localparam int G = grid('{1: '{0: 8, default: 9}, default: 4}, 1, 0);
  localparam int H = grid('{1: '{0: 8, default: 9}, default: 4}, 0, 1);
  localparam int I = up('{default: 9}, 1), J = up('{4, 5, 6}, 1);
endmodule"
            .to_string()],
        Some("top"),
        &[],
        &["keys.sv".to_string()],
        &[],
    )
    .expect("elaborate")
    .1;
    for (name, want) in [
        ("A", 7), ("B", 1), ("C", 5), ("D", 6), ("E", 7),
        ("F", 1), ("G", 8), ("H", 4), ("I", 9), ("J", 5),
    ] {
        assert_eq!(design.parameters[name].to_u64(), Some(want), "{name}");
    }
}
// /silimate

#[test]
fn methods_of_parameters_fold() {
    for (name, want) in [("u.L", 3), ("u.M", 5), ("u.T", 6), ("u.U", 15)] {
        assert_eq!(parameter(name).to_u64(), Some(want), "{name}");
    }
}

#[test]
fn functions_with_array_and_string_formals_fold() {
    for (name, want) in [("u.X", 6), ("u.Y", 15), ("u.W", 2), ("u.R", 15)] {
        assert_eq!(parameter(name).to_u64(), Some(want), "{name}");
    }
}
