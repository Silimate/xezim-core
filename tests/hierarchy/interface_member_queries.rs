//! IEEE 1800-2023 §20.6.2, §20.7, §25.3: `$bits` and the array queries of an
//! interface port's member are constant, and each instance's are those of the
//! interface instance connected to it. Elaboration read them as 0, so a port
//! sized by one was a bit wide and a generate condition took another branch.

use xezim_core::ast::stmt::StatementKind;
use xezim_core::elaborate::{ElaboratedModule, resolve_type_width};

const BUS: &str = "\
package pk; typedef struct packed { logic [2:0] kind; logic [1:0][3:0] lanes; } info_t; endpackage
interface bus_if #(parameter int IW = 4, parameter int UW = IW * 2, parameter type T = logic [1:0]);
  typedef struct packed { logic [IW-1:0] id; logic [UW-1:0][1:0] user; } req_t;
  logic [IW-1:0] id; logic [IW:1] up; req_t req; T t; pk::info_t info;
  logic [2:0][UW-1:0] lanes; logic [3:0] mem [0:IW-1]; int count;
  modport slv (input id, up, req, t, info, lanes, mem, count);
endinterface
";

fn elaborate(src: &str) -> Result<ElaboratedModule, String> {
    let files = ["bus.sv".to_string()];
    xezim_core::parse_and_elaborate_multi(&[format!("{BUS}{src}")], Some("top"), &[], &files, &[])
        .map(|(_, design)| design)
}

/// Check the widths of signals; one of width 0 must not exist.
#[track_caller]
fn check(src: &str, widths: &[(&str, u32)]) {
    let design = elaborate(src).unwrap_or_else(|e| panic!("elaboration failed: {e}"));
    let width = |name: &str| design.signals.get(name).map_or(0, |s| s.width);
    let got: Vec<_> = widths
        .iter()
        .map(|(name, _)| (*name, width(name)))
        .collect();
    assert_eq!(got, widths);
}

/// §20.6.2, §20.7, §25.3: `$bits` counts the bits of the member's type, the
/// array queries read its dimensions, both with the interface's parameters.
#[test]
fn queries_answer_from_the_declared_type() {
    check(
        "\
module dut (bus_if.slv m);
  logic [$bits(m.id)-1:0] id; logic [$bits(m.req)-1:0] req; logic [$bits(m.req.user)-1:0] user;
  logic [$bits(m.req.user[1])-1:0] lane; logic [$bits(m.id[3:1])-1:0] part; logic [$bits(m.t)-1:0] t;
  logic [$bits(m.info.kind)-1:0] kind; logic [$bits(m.info)-1:0] info; logic [$bits(m.mem)-1:0] mem;
  logic [$bits(m.mem[1])-1:0] word; logic [$bits(m.count)-1:0] count; logic [$bits({m.id, m.t}):1] both;
  logic [$size(m.id)-1:0] size; logic [$left(m.up):$low(m.up)] up; logic [$size(m.lanes, 2)-1:0] inner;
  logic [$dimensions(m.lanes)-1:0] dims; logic [$size(m.mem)-1:0] depth; logic [$size(m.req.user):1] users;
  logic [$increment(m.id)+1:0] down; logic [$clog2($bits(m.lanes))-1:0] log; logic [$size(m.id[3:1]):1] slice;
endmodule
module top; bus_if #(8, 5, logic [6:0]) i (); dut d (i); endmodule",
        &[
            ("d.id", 8),
            ("d.req", 18),
            ("d.user", 10),
            ("d.lane", 2),
            ("d.part", 3),
            ("d.t", 7),
            ("d.kind", 3),
            ("d.info", 11),
            ("d.mem", 32),
            ("d.word", 4),
            ("d.count", 32),
            ("d.both", 15),
            ("d.size", 8),
            ("d.up", 8),
            ("d.inner", 5),
            ("d.dims", 2),
            ("d.depth", 8),
            ("d.users", 5),
            ("d.down", 3),
            ("d.log", 4),
            ("d.slice", 3),
        ],
    );
}

/// §7.4.5, §11.5.1, §20.7: a slice of an array, packed or not, has the bounds
/// of the elements it covers, in the direction of the declaration. The bits of
/// a part-select of a vector are counted from 0 wherever it starts, so that the
/// query gives the same value as at run time.
#[test]
fn a_part_select_has_the_bounds_of_what_it_covers() {
    check(
        "\
interface sel_if #(int W = 7) (); logic [W-1:0] id; logic [0:W-1] asc; logic [W-1:0] mem [8];
  logic [3:0] down [7:0]; logic [3:0][6:0] lanes; endinterface
module dut #(int N = 3) (sel_if m); int v;
  logic [$left(m.lanes[2:1]):0] lanes_left; logic [$right(m.lanes[2:1]):0] lanes_right;
  logic [$size(m.lanes[2:1])-1:0] lanes_size; logic [$size(m.lanes[2:1], 2)-1:0] lane_size;
  logic [$size(m.id[1 +: 3])-1:0] id_size; logic [$size(m.mem[2 +: 3])-1:0] mem_size;
  logic [$left(m.id[4 -: 2]):0] id_left; logic [$left(m.id[4:3]):0] id_const;
  logic [$left(m.asc[1 +: N]):0] asc_left; logic [$right(m.asc[4 -: 2]):0] asc_right;
  logic [$increment(m.asc[1 +: 3])+1:0] asc_inc; logic [$increment(m.mem[1 +: 3])+1:0] mem_inc;
  logic [$left(m.mem[2 +: 3]):0] mem_left; logic [$right(m.mem[N +: 3]):0] mem_right;
  logic [$left(m.down[5 -: 3]):0] down_left; logic [$low(m.down[5 -: 3]):0] down_low;
  logic [$size(m.id[v +: 3])-1:0] any_size; logic [$left(m.id[v +: 3]):0] any_left;
  for (genvar i = 1; i < 2; i++) begin : g logic [$left(m.mem[i +: 3]):0] left; end
  if ($size(m.id[1 +: 3]) == 3) begin : h logic x; end
endmodule
module top; sel_if i (); dut d (i); endmodule",
        &[
            ("d.id_size", 3),
            ("d.mem_size", 3),
            ("d.id_left", 2),
            ("d.id_const", 2),
            ("d.asc_left", 3),
            ("d.asc_right", 1),
            ("d.asc_inc", 3),
            ("d.mem_inc", 1),
            ("d.mem_left", 3),
            ("d.mem_right", 6),
            ("d.down_left", 6),
            ("d.down_low", 4),
            ("d.lanes_left", 3),
            ("d.lanes_right", 2),
            ("d.lanes_size", 2),
            ("d.lane_size", 7),
            ("d.any_size", 3),
            ("d.any_left", 3),
            ("d.g[1].left", 2),
            ("d.h.x", 1),
        ],
    );
}

/// A call of an interface's function has the type of its result (§13.4), an
/// enumerator that of its enumeration (§6.19), and a member can have a type
/// from a class with parameters (§8.25). An array of interfaces has the
/// bounds of the port (§23.3.3.5). Verilator 5.046 differs for `run`: it
/// takes the enumerator of the interface's default parameters (5 bits).
#[test]
fn queries_of_calls_enumerators_and_interface_arrays() {
    check(
        "\
class sized #(int K = 3); typedef logic [K-1:0] t; endclass
interface kit_if #(int W = 5) ();
  typedef enum logic [W-1:0] {IDLE, RUN} state_t; enum logic [2:0] {LOW, HIGH} level;
  state_t state; sized#(W + 1)::t c; sized#()::t d; typedef sized#(W * 2)::t twice_t; twice_t e [2];
  function automatic logic [W+1:0] f(input logic a); return '0; endfunction
endinterface
module dut (kit_if m);
  logic [$bits(m.f(1))-1:0] call; logic [$bits(m.RUN)-1:0] run; logic [$bits(m.HIGH)-1:0] high;
  logic [$bits(m.state)-1:0] state; logic [$bits(m.c)-1:0] c; logic [$bits(m.d)-1:0] d; logic [$bits(m.e)-1:0] e;
endmodule
module arr (kit_if m [3], kit_if n [5:4]);
  logic [$size(m)-1:0] size; logic [$left(n):$right(n)] range; logic [$left(m)+3:0] left;
  for (genvar i = 0; i < $size(m); i++) begin : g logic [$bits(m[i].c)-1:0] c; end
endmodule
module top; kit_if #(7) i (); dut x (i); kit_if #(4) v [3] (); kit_if w [2] (); arr y (v, w); endmodule",
        &[
            ("x.call", 9),
            ("x.run", 7),
            ("x.high", 3),
            ("x.state", 7),
            ("x.c", 8),
            ("x.d", 3),
            ("x.e", 28),
            ("y.size", 3),
            ("y.range", 2),
            ("y.left", 4),
            ("y.g[2].c", 5),
            ("y.g[3].c", 0),
        ],
    );
}

/// §27.6: a member in a generate block of the interface.
#[test]
fn queries_of_members_in_generate_blocks() {
    check(
        "\
interface gen_if #(int W = 5) ();
  if (1) begin : g
    logic [W+1:0] deep; localparam int L = W * 2; logic [L-1:0] twice; typedef logic [W+2:0] t; t typed;
    bus_if #(W) sub ();
    if (W > 5) begin : h logic [2:0] low; end else begin : h logic [3:0] low; end
  end
  for (genvar i = 0; i < 3; i++) begin : l logic [W+i-1:0] v [i+1]; end
endinterface
module dut (gen_if m);
  logic [$bits(m.g.deep)-1:0] deep; logic [$bits(m.g.twice)-1:0] twice; logic [$bits(m.g.typed)-1:0] typed;
  logic [$bits(m.g.h.low)-1:0] low; logic [$bits(m.g.sub.id)-1:0] sub; logic [$bits(m.l[2].v)-1:0] v;
  for (genvar i = 0; i < 3; i++) begin : k logic [$bits(m.l[i].v[0])-1:0] x; end
endmodule
module top; gen_if #(7) i (); gen_if #(4) j (); dut x (i); dut y (j); endmodule",
        &[
            ("x.deep", 9),
            ("x.twice", 14),
            ("x.typed", 10),
            ("x.low", 3),
            ("x.sub", 7),
            ("x.v", 27),
            ("x.k[2].x", 9),
            ("y.deep", 6),
            ("y.twice", 8),
            ("y.typed", 7),
            ("y.low", 4),
            ("y.sub", 4),
            ("y.v", 18),
            ("y.k[1].x", 5),
        ],
    );
}

/// §27.4: the condition and the step of a loop read its genvar.
#[test]
fn a_loop_header_is_sized_with_its_genvar() {
    check(
        "\
module dut (bus_if m);
  for (genvar i = 0; i < 2 && $low(m.mem[i +: 2]) == i; i++) begin : c logic x; end
  for (genvar i = 1; i < 6; i = i + $size(m.mem[i +: 2])) begin : s logic x; end
  for (genvar i = $size(m.id) - 1; i > 5; i--) begin : d logic x; end
endmodule
module top; bus_if #(8) i (); dut d (i); endmodule",
        &[
            ("d.c[0].x", 1),
            ("d.c[1].x", 1),
            ("d.c[2].x", 0),
            ("d.s[1].x", 1),
            ("d.s[2].x", 0),
            ("d.s[3].x", 1),
            ("d.s[5].x", 1),
            ("d.s[7].x", 0),
            ("d.d[7].x", 1),
            ("d.d[6].x", 1),
            ("d.d[5].x", 0),
        ],
    );
}

/// §23.10: two instances of one definition, with equal parameters of their own.
#[test]
fn each_instance_has_the_sizes_of_its_interface() {
    check(
        "\
module dut (bus_if m, input logic [$bits(m.id)-1:0] strap);
  logic [$bits(m.t)-1:0] v;
  if ($bits(m.id) > 6) begin : g logic wide; end else begin : g logic narrow; end
  for (genvar k = 0; k < $size(m.id) - 3; k++) begin : l logic x; end
endmodule
module top;
  bus_if #(8) a (); bus_if #(5) b (); bus_if #(.T(logic [8:0])) c ();
  dut x (a, '0); dut y (b, '0); dut z (c, '0); dut again (a, '0);
endmodule",
        &[
            ("x.strap", 8),
            ("y.strap", 5),
            ("z.strap", 4),
            ("again.strap", 8),
            ("x.v", 2),
            ("z.v", 9),
            ("x.g.wide", 1),
            ("y.g.wide", 0),
            ("y.g.narrow", 1),
            ("again.g.wide", 1),
            ("x.l[4].x", 1),
            ("y.l[1].x", 1),
            ("y.l[2].x", 0),
        ],
    );
}

/// Interface arrays and their elements, forwarded ports, an interface inside
/// an interface, a generic port, and a `bind` (§25.3, §25.3.2, §23.11).
#[test]
fn the_port_is_followed_to_its_instance() {
    check(
        "\
interface outer_if #(int K = 2) (); bus_if #(K * 3) sub (); endinterface
interface pass_if (bus_if b); logic [$bits(b.id)*2-1:0] twice; endinterface
module dut (bus_if m); logic [$bits(m.id)-1:0] w; endmodule
module arr (bus_if m [0:1]); logic [$bits(m[1].req.user)-1:0] w;
  for (genvar k = 0; k < 2; k++) begin : g logic [$bits(m[k].id)-1:0] w; end
endmodule
module mid (bus_if q); dut d (q); endmodule
module deep (outer_if m); logic [$bits(m.sub.id)-1:0] w; endmodule
module through (pass_if p); logic [$bits(p.twice)-1:0] w; endmodule
module any (interface m); logic [$bits(m.id)-1:0] w; endmodule
module chk (bus_if m, input logic [$bits(m.id)-1:0] s); logic [$bits(m.id)-1:0] w; endmodule
bind mid chk c (.m(q), .s(q.id));
module top;
  bus_if #(8) i (); bus_if #(9) v [0:1] (); outer_if #(5) o (); pass_if p (i);
  dut e (v[1]); arr a (v); mid f (i); deep n (o); any g (i); through h (p);
  for (genvar k = 0; k < 2; k++) begin : l bus_if #(k + 6) i (); dut d (i); end
endmodule",
        &[
            ("e.w", 9),
            ("a.w", 36),
            ("a.g[1].w", 9),
            ("f.d.w", 8),
            ("n.w", 15),
            ("g.w", 8),
            ("h.w", 16),
            ("f.c.w", 8),
            ("f.c.s", 8),
            ("l[0].d.w", 6),
            ("l[1].d.w", 7),
        ],
    );
}

/// §23.3: an instance may be connected to an interface instance declared
/// after it.
#[test]
fn an_interface_can_be_declared_after_its_use() {
    check(
        "\
module dut (bus_if m); logic [$bits(m.id)-1:0] w; endmodule
module arr (bus_if m [2]); logic [$bits(m[1].id)-1:0] w; endmodule
module mid (bus_if m); dut d (m); endmodule
module top;
  dut a (i); mid b (i); dut c (v[1]); arr d (v); dut e (.*); dut f (.m);
  for (genvar k = 0; k < 2; k++) begin : l dut d (.m(j)); bus_if #(k + 10) j (); end
  bus_if #(13) i (); bus_if #(12) v [2] (); bus_if #(3) m ();
endmodule",
        &[
            ("a.w", 13),
            ("b.d.w", 13),
            ("c.w", 12),
            ("d.w", 12),
            ("e.w", 3),
            ("f.w", 3),
            ("l[0].d.w", 10),
            ("l[1].d.w", 11),
        ],
    );
}

/// §23.3, §25.3: so may one that has an interface port itself, whose own
/// actual can stand before or after it.
#[test]
fn an_interface_is_sized_after_those_it_is_connected_to() {
    check(
        "\
interface pass_if (bus_if b); logic [$bits(b.id)*2-1:0] twice; endinterface
interface far_if (pass_if p); logic [$bits(p.twice):0] more; endinterface
module dut (pass_if p); logic [$bits(p.twice)-1:0] w; endmodule
module last (far_if f); logic [$bits(f.more)-1:0] w; endmodule
module top;
  dut a (p); bus_if #(8) i (); last l (f); pass_if p (i); far_if f (q); pass_if q (j); bus_if #(5) j ();
endmodule",
        &[("a.w", 16), ("p.twice", 16), ("q.twice", 10), ("f.more", 11), ("l.w", 11)],
    );
}

/// §25.3: interfaces that are connected to each other have no first one.
#[test]
fn interfaces_connected_to_each_other_do_not_hang() {
    let e = elaborate(
        "\
interface a_if (b_if x); logic [$bits(x.v)-1:0] w; logic [2:0] v; endinterface
interface b_if (a_if y); logic [$bits(y.v)-1:0] w; logic [4:0] v; endinterface
module dut (a_if m); logic [$bits(m.w)-1:0] w; endmodule
module top; dut d (a); a_if a (b); b_if b (a); endmodule",
    );
    let e = e.err().expect("accepted");
    assert!(
        e.contains("cannot size this at elaboration yet: $bits"),
        "{e}"
    );
}

/// §23.6: the actual can be a path from the top.
#[test]
fn an_interface_can_be_connected_by_a_path_from_the_top() {
    check(
        "\
module dut (bus_if m); logic [$bits(m.id)-1:0] w; endmodule
module fwd (bus_if m); dut d (m); endmodule
module mid; dut a (top.i); dut b (top.o.i); fwd c (top.i); if (1) begin : g dut a (top.i); end endmodule
module other; bus_if #(7) i (); endmodule
module arr (bus_if m [2]); logic [$bits(m[1].id)-1:0] w; endmodule
module top; bus_if #(8) i (); other o (); mid m (); dut a (top.i); arr b (top.v); arr c (top.u);
  bus_if #(5) v [2] (); bus_if #(6) u [2] (); endmodule",
        &[
            ("a.w", 8),
            ("m.a.w", 8),
            ("m.b.w", 7),
            ("m.c.d.w", 8),
            ("m.g.a.w", 8),
            ("b.w", 5),
            ("c.w", 6),
        ],
    );
}

/// §23.8: or from an enclosing module, by the module's name or by that of an
/// instance in it. Verilator 5.046 stops at these with an internal error.
#[test]
fn an_interface_can_be_connected_by_an_upward_path() {
    check(
        "\
module dut (bus_if m); logic [$bits(m.id)-1:0] w; endmodule
module mid; bus_if #(9) i (); dut a (mid.i); dut b (o.i); dut c (mid.j);
  if (1) begin : g dut a (mid.i); end bus_if #(10) j (); endmodule
module other; bus_if #(7) i (); endmodule
module top; other o (); mid m (); endmodule",
        &[("m.a.w", 9), ("m.b.w", 7), ("m.c.w", 10), ("m.g.a.w", 9)],
    );
}

/// §23.10: the value passed to a parameter is that of the instantiating
/// scope, which has the variable.
#[test]
fn a_parameter_value_is_queried_where_it_is_written() {
    check(
        "\
module leaf #(parameter int W = 1) (); logic [W-1:0] w; endmodule
module dut; logic [2:0] v [4];
  leaf #(.W($size(v))) a (); leaf #($size(v, 2) + 2) b ();
  leaf #(.W($bits(v) > 4 ? 6 : 11)) c (); leaf #(.W($clog2($dimensions(v)) + 1)) d ();
endmodule
module top; dut d (); endmodule",
        &[("d.a.w", 4), ("d.b.w", 5), ("d.c.w", 6), ("d.d.w", 2)],
    );
}

/// §13.3, §13.4: the arguments and the result of a subroutine are sized in
/// the scope that declares it.
#[test]
fn arguments_and_results_have_the_sizes_of_the_instance() {
    let design = elaborate(
        "\
module dut (bus_if m); logic [5:0] v; logic u [4];
  function automatic logic [$bits(m.id)-1:0] f(
      input logic [$bits(m.id)-1:0] a, input logic [$size(m.mem)+1:0] b,
      input logic [$bits(v)-1:0] c, input logic [$size(u)-1:0] d);
    return a;
  endfunction
  task t(input logic [$bits(m.req.user)-1:0] a); endtask
endmodule
module top; bus_if #(8, 5) i (); bus_if #(3, 2) j (); dut x (i); dut y (j); endmodule",
    )
    .unwrap_or_else(|e| panic!("elaboration failed: {e}"));
    let widths = |instance: &str| {
        let f = &design.functions[&format!("{instance}.f")];
        let t = &design.tasks[&format!("{instance}.t")];
        let ports = f.ports.iter().chain(&t.ports).map(|p| &p.data_type);
        std::iter::once(&f.return_type)
            .chain(ports)
            .map(|dt| resolve_type_width(dt, None, None))
            .collect::<Vec<_>>()
    };
    assert_eq!(widths("x"), [8, 8, 10, 6, 4, 10]);
    assert_eq!(widths("y"), [3, 3, 5, 6, 4, 4]);
}

/// §13.3, §13.4, §23.3: also in the top module and in its generate blocks.
#[test]
fn arguments_and_results_have_the_sizes_of_the_top_module() {
    let design = elaborate(
        "\
module top; logic [26:0] v; logic [3:0] u [5];
  function automatic logic [$bits(v)-1:0] f(input logic [$bits(v):0] a, logic [$size(u)-1:0] b);
    return '1; endfunction
  task t(input logic [$bits(u)-1:0] a); endtask
  if (1) begin : g logic [2:0] w;
    function automatic int f(input logic [$bits(v)-1:0] a, logic [$bits(w)-1:0] b); return 1; endfunction
    task t(input logic [$bits(w)-1:0] a); endtask
  end
endmodule",
    )
    .unwrap_or_else(|e| panic!("elaboration failed: {e}"));
    let widths = |scope: &str| {
        let f = &design.functions[&format!("{scope}f")];
        let t = &design.tasks[&format!("{scope}t")];
        let ports = f.ports.iter().chain(&t.ports).map(|p| &p.data_type);
        std::iter::once(&f.return_type)
            .chain(ports)
            .map(|dt| resolve_type_width(dt, None, None))
            .collect::<Vec<_>>()
    };
    assert_eq!(widths(""), [27, 28, 5, 20]);
    assert_eq!(widths("g."), [32, 27, 3, 3]);
}

/// §13.3, §23.9: a query names an earlier argument before a variable, a
/// parameter or an interface port around the subroutine.
#[test]
fn arguments_have_the_sizes_of_earlier_arguments() {
    let design = elaborate(
        "\
module dut (bus_if m); logic [15:0] v; localparam logic [31:0] P = 0;
  function automatic int f(input logic [3:0] v, input logic [$bits(v)-1:0] a, input logic [5:0] P [3],
      input logic [$size(P)-1:0] b, input logic [$bits(m.id)-1:0] c);
    return 1;
  endfunction
  task t(input logic [1:0] m, input logic [$bits(m)-1:0] a, input logic [$bits(v)-1:0] b); endtask
endmodule
module top; bus_if #(8) i (); dut x (i); endmodule",
    )
    .unwrap_or_else(|e| panic!("elaboration failed: {e}"));
    let widths = |ports: &[xezim_core::ast::decl::FunctionPort]| -> Vec<_> {
        let types = ports.iter().map(|p| &p.data_type);
        types.map(|dt| resolve_type_width(dt, None, None)).collect()
    };
    assert_eq!(widths(&design.functions["x.f"].ports), [4, 4, 6, 3, 8]);
    assert_eq!(widths(&design.tasks["x.t"].ports), [2, 2, 16]);
}

/// §6.21, §13.3, §13.4: so are the variables declared in its body.
#[test]
fn variables_of_a_subroutine_have_the_sizes_of_the_instance() {
    let design = elaborate(
        "\
module dut (bus_if m);
  function automatic int f(); logic [$bits(m.id)-1:0] a; logic [$size(m.lanes, 2):1] b;
    return $bits(a) + $bits(b); endfunction
  task t(); logic [$bits(m.req.user)-1:0] a [2]; endtask
endmodule
module top; bus_if #(8, 5) i (); bus_if #(3, 2) j (); dut x (i); dut y (j); endmodule",
    )
    .unwrap_or_else(|e| panic!("elaboration failed: {e}"));
    let widths = |instance: &str| {
        let f = &design.functions[&format!("{instance}.f")];
        let t = &design.tasks[&format!("{instance}.t")];
        let body = f.items.iter().chain(t.items.iter());
        body.filter_map(|s| match &s.kind {
            StatementKind::VarDecl { data_type, .. } => {
                Some(resolve_type_width(data_type, None, None))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    assert_eq!(widths("x"), [8, 5, 10]);
    assert_eq!(widths("y"), [3, 2, 4]);
}

/// §11.2.1: a size that is not known is an error, not 0; at run time and in a
/// generate block that is not elaborated (§27.5) the query is legal.
#[test]
fn an_unknown_size_is_an_error() {
    let dynamic = "\
interface dyn_if (); int q[$]; string s; logic [3:0] id; endinterface
module top; dyn_if i (); dut d (i); endmodule\n";
    for (query, body) in [
        ("$size", "if ($size(m.q) == 0) begin : g logic x; end"),
        ("$size", "logic [$size(m.q):0] v;"),
        ("$bits", "logic v [$bits(m.s)+1];"),
        (
            "$size",
            "function int f(input logic [$size(m.q):0] a); return 1; endfunction",
        ),
        ("$size", "task t(input logic [$size(m.q):0] a); endtask"),
    ] {
        let e = elaborate(&format!("{dynamic}module dut (dyn_if m); {body} endmodule"))
            .err()
            .unwrap_or_else(|| panic!("accepted: {body}"));
        let message = format!("{query} of a member of interface port 'm' is not known");
        assert!(e.contains(&message), "{body}: {e}");
        assert!(e.contains("\u{a7}11.2.1"), "{body}: {e}");
        assert!(e.contains("bus.sv:"), "{body}: {e}");
    }
    check(
        &format!(
            "{dynamic}module dut (dyn_if m); int n; initial n = $size(m.q);
  if ($bits(m.id) != 4) begin : g logic [$size(m.q):0] v; end
  logic [$bits(m.id)-1:0] id; endmodule"
        ),
        &[("d.id", 4), ("d.g.v", 0)],
    );
}

/// §20.6.2, §20.7: a query without a value that isn't a dynamic array's says so
/// and blames no rule: the interface instance is in a module that is elaborated
/// later, or a slice has its size but not its bounds, also in a loop header.
#[test]
fn an_unsupported_query_is_named_as_one() {
    for (query, src) in [
        (
            "$bits",
            "\
module dut (bus_if m); logic [$bits(m.id)-1:0] w; endmodule
module mid; dut d (top.o.i); endmodule
module other; bus_if #(7) i (); endmodule
module top; mid m (); other o (); endmodule",
        ),
        (
            "$low",
            "\
module dut (bus_if m); int v; logic [$size(m.mem[v +: 3]):$low(m.mem[v +: 3])] w; endmodule
module top; bus_if #(7) i (); dut d (i); endmodule",
        ),
        (
            "$low",
            "\
module dut (bus_if m); int v; for (genvar i = 0; $low(m.mem[v +: 3]) == i; i++) begin : g end endmodule
module top; bus_if #(7) i (); dut d (i); endmodule",
        ),
    ] {
        let e = elaborate(src).err().expect("accepted");
        let message = format!(
            "xezim cannot size this at elaboration yet: {query} of a member of interface port 'm'"
        );
        assert!(e.contains(&message), "{e}");
        assert!(!e.contains('\u{a7}'), "{e}");
    }
}

/// §11.2.1, §27.4: a design that fails to elaborate leaves no error to the next.
#[test]
fn an_unknown_size_is_an_error_of_its_design_only() {
    let e = elaborate(
        "\
interface dyn_if (); int q[$]; endinterface
module dut (dyn_if m); if ($size(m.q) > 0) begin : g logic x; end
  for (genvar i = 0; i < 1; i = i) begin : l logic x; end
endmodule
module top; dyn_if i (); dut d (i); endmodule",
    );
    assert!(e.is_err(), "accepted a loop without an end");
    check(
        "module dut (bus_if m); logic [$bits(m.id)-1:0] w; endmodule
module top; bus_if #(8) i (); dut d (i); endmodule",
        &[("d.w", 8)],
    );
}
