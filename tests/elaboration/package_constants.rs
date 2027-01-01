//! IEEE 1800-2023 §10.9, §26.3: a package's constants have their values before
//! they size a signal or a class property, whichever way a scope reaches the
//! package. A constant read from a typed pattern was 0 there.

use xezim_core::ElaboratedModule;
use xezim_core::elaborate::resolve_type_width;

fn elaborate(src: String) -> ElaboratedModule {
    xezim_core::parse_and_elaborate_multi(&[src], Some("top"), &[], &["top.sv".to_string()], &[])
        .expect("elaborate")
        .1
}

/// Every way to reach `p`: a name and the design units that use its class `C`.
const USES: [(&str, &str); 17] = [
    (
        "child, by name",
        "module b; import p::C; C h; endmodule module top; b i(); endmodule",
    ),
    (
        "child, wildcard",
        "module b; import p::*; C h; endmodule module top; b i(); endmodule",
    ),
    (
        "child, qualified",
        "module b; p::C h; endmodule module top; b i(); endmodule",
    ),
    (
        "child, wildcard then name",
        "module b; import p::*; import p::C; C h; endmodule module top; b i(); endmodule",
    ),
    (
        "child, name then wildcard",
        "module b; import p::C; import p::*; C h; endmodule module top; b i(); endmodule",
    ),
    (
        "child, constant then class",
        "module b; import p::N, p::C; C h; endmodule module top; b i(); endmodule",
    ),
    (
        "child, class then constant",
        "module b; import p::C; import p::N; C h; endmodule module top; b i(); endmodule",
    ),
    (
        "sibling imports all",
        "module a; import p::*; endmodule module b; import p::C; C h; endmodule module top; a x(); b i(); endmodule",
    ),
    ("top, by name", "module top; import p::C; C h; endmodule"),
    ("top, wildcard", "module top; import p::*; C h; endmodule"),
    ("top, qualified", "module top; p::C h; endmodule"),
    (
        "top, both",
        "module top; import p::*; import p::C; C h; endmodule",
    ),
    (
        "top and child",
        "module b; import p::C; C h; endmodule module top; import p::N; import p::C; C h; b i(); endmodule",
    ),
    (
        "header",
        "module b import p::C; (); C h; endmodule module top; b i(); endmodule",
    ),
    (
        "interface",
        "interface b; import p::C; C h; endinterface module top; b i(); endmodule",
    ),
    (
        "generate block",
        "module top; if (1) begin : g import p::C; C h; end endmodule",
    ),
    (
        "unit",
        "import p::C; module b; C h; endmodule module top; b i(); endmodule",
    ),
];

/// `items` of `p` size `data` of the class `C`: 4 bits, whatever the use.
fn check(what: &str, items: &str) {
    let mut wrong = Vec::new();
    for (name, rest) in USES {
        let elab = elaborate(format!(
            "package p; typedef struct packed {{ logic [3:0] n; }} word_t; {items} endpackage {rest}"
        ));
        let n = elab.parameters.get("p::N").and_then(|v| v.to_u64());
        let width = |c: &str| elab.classes.get(c).map(|c| c.properties["data"].width);
        let (qualified, bare) = (width("p::C"), width("C"));
        if n != Some(4) || qualified != Some(4) || bare.is_some_and(|w| w != 4) {
            wrong.push(format!(
                "{name}: p::N {n:?}, p::C {qualified:?}, C {bare:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{what}\n{}", wrong.join("\n"));
}

const CLASS: &str = "class C; logic [N-1:0] data; endclass";

#[test]
fn a_typed_pattern_sizes_a_class_property() {
    check(
        "pattern",
        &format!("localparam int N = $countones(word_t'{{n: 4'hf}}); {CLASS}"),
    );
}

#[test]
fn a_typed_pattern_sizes_a_signal() {
    for (rest, name) in [
        ("module top; import p::*; logic [N-1:0] data; endmodule", "data"),
        ("module top; logic [p::N-1:0] data; endmodule", "data"),
        (
            "module b; import p::*; logic [N-1:0] data; endmodule module top; b i(); endmodule",
            "i.data",
        ),
    ] {
        let elab = elaborate(format!(
            "package p; typedef struct packed {{ logic [3:0] n; }} word_t;
             localparam int N = $countones(word_t'{{n: 4'hf}}); endpackage {rest}"
        ));
        assert_eq!(elab.signals[name].width, 4, "{rest}");
    }
}

#[test]
fn a_constant_function_sizes_a_class_property() {
    check(
        "function",
        &format!(
            "function automatic int f(int a); word_t w; w.n = a; return w.n; endfunction
             localparam int N = f(4); {CLASS}"
        ),
    );
}

#[test]
fn a_type_query_sizes_a_class_property() {
    check(
        "query",
        &format!("localparam int N = $clog2($bits(word_t) * 4); {CLASS}"),
    );
}

#[test]
fn a_typedef_sized_by_such_a_constant_sizes_a_class_property() {
    check(
        "typedef",
        "localparam int N = $countones(word_t'{n: 4'hf}); typedef logic [N-1:0] v_t; class C; v_t data; endclass",
    );
    check(
        "constant of the typedef",
        "localparam int K = $countones(word_t'{n: 4'h7}); typedef struct packed { logic [K-1:0] a; logic b; } w_t;
         localparam int N = $countones(w_t'{a: '1, b: '1}); class C; logic [N-1:0] data; endclass",
    );
}

#[test]
fn a_class_constant_sizes_a_class_property() {
    check(
        "class constant",
        "localparam int N = 4; class C; localparam int L = $countones(word_t'{n: 4'hf}); logic [L-1:0] data; endclass",
    );
}

#[test]
fn a_constant_of_an_imported_package_sizes_a_class_property() {
    let q = "package q; typedef struct packed { logic [3:0] n; } u_t; localparam int M = $countones(u_t'{n: 4'hf}); endpackage";
    for (import, export) in [("q::*", ""), ("q::M", ""), ("q::*", "export q::*;")] {
        let elab = elaborate(format!(
            "{q} package p; import {import}; {export} localparam int N = M; class C; logic [M-1:0] data; endclass endpackage
             module b; import p::C; C h; endmodule module top; b i(); endmodule"
        ));
        for c in ["C", "p::C"] {
            assert_eq!(
                elab.classes[c].properties["data"].width, 4,
                "{import} {export} {c}"
            );
        }
    }
}

/// §26.6: an explicit import may be exported by name to a wildcard importer.
#[test]
fn named_reexport_under_wildcard_import() {
    let m = elaborate("package a; parameter X=6; endpackage
        package b; import a::X; export a::X; endpackage
        module top; import b::*; localparam int Y=X; endmodule".into());
    assert_eq!(m.parameters["Y"].to_u64(), Some(6));
}

/// §10.9, §26.3: preserve every declarator in a packed struct field list.
#[test]
fn imported_packed_constant_value() {
    let m = elaborate("package p; typedef struct packed {logic [3:0] x,y;} st;
        localparam st C='{x:3,y:4}; endpackage
        module top; import p::C; localparam int Y=C; endmodule".into());
    assert_eq!(m.parameters["p::C"].to_u64(), Some(0x34));
    assert_eq!(m.parameters["Y"].to_u64(), Some(0x34));
}

/// §7.4, §13.4.3, §20.6.2: select packed records through typedefs in
/// package scope and keep unpacked elements at their declared width.
#[test]
fn packed_and_unpacked_record_elements() {
    let m = elaborate(r#"
package p;
  typedef struct packed {logic active; logic [7:0] id;} row_t;
  typedef row_t [1:0] rows_t;
  localparam rows_t ROWS = '{'{1'b1,8'd9},'{1'b1,8'd5}};
  localparam row_t TABLE[2] = '{9'h109,9'h105};
  function automatic rows_t make();
    rows_t r = '0;
    r[1].active = 1;
    r[0].id = 5;
    return r;
  endfunction
endpackage
module top;
  localparam int N = p::ROWS[0].id;
  localparam int W = $bits(p::TABLE[1]);
  localparam p::rows_t A = p::make();
  logic [N-1:0] q;
endmodule
"#.into());
    assert_eq!(m.parameters["N"].to_u64(), Some(5));
    assert_eq!(m.parameters["W"].to_u64(), Some(9));
    assert_eq!(m.parameters["A"].to_u64(), Some(0x20005));
    assert_eq!(m.signals.get("q").unwrap().width, 5);
}

/// §6.16, §23.6: string order and local declarations govern elaboration.
#[test]
fn lexical_order_and_enum_shadowing() {
    let m = elaborate(r#"
typedef enum logic {RED, BLUE} color_t;
module child;
  typedef enum logic {flag, other} status_t;
endmodule
module top;
  parameter string A = "b", B = "aa";
  localparam bit GT = A > B;
  logic [7:0] RED, flag;
  child c();
endmodule
"#.into());
    assert_eq!(m.parameters["GT"].to_u64(), Some(1));
    for name in ["RED", "flag"] {
        assert_eq!(m.signals.get(name).unwrap().width, 8);
    }
}

/// §20.6.2, §26.3: `$bits` of a package's constant is its width, by its scope
/// name, imported, and in the package itself, whose names are read as `p::D`.
/// It was 0, so a range sized by it was one bit wide.
#[test]
fn bits_of_a_package_constant() {
    let m = elaborate(
        "package q; parameter logic [20:0] Q = 0; endpackage
        package p; import q::*; parameter logic [159:0] D = 1; parameter int W4 = 4;
          typedef logic [7:0] byte_t; typedef logic [4095:0] stream_t;
          localparam int L = $bits(D);
          function automatic int n(logic [$bits(D)-1:0] d); return $bits(d); endfunction
          function automatic logic [$bits(D)/8-1:0][7:0] r(logic [$bits(D)/$bits(byte_t)-1:0] a,
              logic [$bits(Q)-1:0] b, stream_t c, int e = $bits(stream_t));
            return D;
          endfunction
          task t(input logic [$bits(stream_t)-1:0] a, logic [$bits(D)-1:0] b); endtask
        endpackage
        module leaf #(int W = 1) (); logic [W-1:0] w; endmodule
        module a; import p::*; logic [$bits(D)-1:0] v; localparam int B = $bits(D); endmodule
        module b; import p::W4; leaf #(.W($bits(W4))) i (); endmodule
        module top; logic [$bits(p::D)-1:0] v; localparam int B = $bits(p::D), N = p::n(0), L = p::L;
          leaf #(.W($bits(p::W4))) i (); a j (); b k ();
          if ($bits(p::W4) == 32) begin : g logic x; end
        endmodule"
            .into(),
    );
    for (name, width) in [
        ("v", 160),
        ("i.w", 32),
        ("j.v", 160),
        ("k.i.w", 32),
        ("g.x", 1),
    ] {
        assert_eq!(m.signals.get(name).map(|s| s.width), Some(width), "{name}");
    }
    for name in ["B", "N", "L", "j.B"] {
        assert_eq!(m.parameters[name].to_u64(), Some(160), "{name}");
    }
    let width = |dt| resolve_type_width(dt, Some(&m.parameters), Some(&m.typedefs));
    let (r, t) = (&m.functions["p::r"], &m.tasks["p::t"]);
    let ports: Vec<_> = r
        .ports
        .iter()
        .chain(&t.ports)
        .map(|p| width(&p.data_type))
        .collect();
    assert_eq!(width(&r.return_type), 160);
    assert_eq!(ports, [20, 21, 4096, 32, 4096, 160]);
}

/// §26.3: a bare name is the constant of the package that the module itself
/// imports, whatever its parent imports; an import by name wins over a
/// wildcard, and the module's own declaration over both. Verilator 5.046
/// differs for `name_first`: it takes the wildcard's constant (160 bits).
#[test]
fn bits_of_an_imported_constant_follow_the_import() {
    let body = "logic [$bits(D)-1:0] v; localparam int B = $bits(D);
          function automatic int f(logic [$bits(D)-1:0] x); logic [$bits(D)-1:0] l; return $bits(l); endfunction
          for (genvar i = 0; i < 2; i++) begin : g logic [$bits(D)-1:0] w; logic [$bits(p::D):0] s; end
          if ($bits(D) == 160) begin : c logic wide; end";
    let m = elaborate(format!(
        "package p; parameter logic [159:0] D = 1; endpackage
        package q; parameter logic [7:0] D = 1; endpackage
        package u; parameter logic [32:0] U = 0; endpackage
        import u::*;
        module by_name; import p::D; {body} endmodule
        module by_star; import q::*; {body} endmodule
        module header import p::*; (); {body} endmodule
        module name_first; import p::*; import q::D; {body} endmodule
        module own_local; import p::*; localparam logic [23:0] D = 0; {body} endmodule
        module own_parameter #(logic [39:0] D = 0); import p::*; {body} endmodule
        module own_variable; import p::*; logic [5:0] D; logic [$bits(D)-1:0] v; endmodule
        module of_unit; logic [$bits(U)-1:0] v; endmodule
        module parent; import q::*; {body} by_name i (); endmodule
        module top; by_name a (); by_star b (); header c (); name_first d (); own_local e ();
          own_parameter f (); own_variable g (); of_unit h (); parent i (); endmodule"
    ));
    let width = |name: &str| m.signals.get(name).map(|s| s.width);
    let scopes = [
        ("a", 160),
        ("b", 8),
        ("c", 160),
        ("d", 8),
        ("e", 24),
        ("f", 40),
        ("i", 8),
        ("i.i", 160),
    ];
    for (scope, bits) in scopes {
        assert_eq!(width(&format!("{scope}.v")), Some(bits), "{scope}");
        assert_eq!(width(&format!("{scope}.g[1].w")), Some(bits), "{scope}");
        assert_eq!(width(&format!("{scope}.g[1].s")), Some(161), "{scope}");
        let wide = (bits == 160).then_some(1);
        assert_eq!(width(&format!("{scope}.c.wide")), wide, "{scope}");
        let constant = &m.parameters[&format!("{scope}.B")];
        assert_eq!(constant.to_u64(), Some(u64::from(bits)), "{scope}");
        let argument = &m.functions[&format!("{scope}.f")].ports[0].data_type;
        assert_eq!(resolve_type_width(argument, None, None), bits, "{scope}");
    }
    assert_eq!((width("g.v"), width("h.v")), (Some(6), Some(33)));
}
