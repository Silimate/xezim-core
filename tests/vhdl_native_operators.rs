//! Operators of the IEEE packages on vectors of static length run natively
//! instead of through the package body: the reductions and TO_HSTRING of
//! std_logic_1164, and `*`, `+`, `-` and RESIZE of numeric_std at any length
//! (§9.2, §16.8).

use xezim_core::vhdl;

fn lowered(stmts: &str) -> String {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
entity t is end;
architecture a of t is
  signal v : std_ulogic_vector(63 downto 0);
  signal b : std_ulogic;
  signal i, j : integer range 0 to 63;
  signal s, s2 : signed(64 downto 0);
  signal p : signed(129 downto 0);
  signal u : unsigned(6 downto 0);
  signal q : boolean;
begin
  process(all) begin
    {stmts}
  end process;
end architecture;
"#
    );
    let sv = vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")));
    sv
}

fn has(sv: &str, needle: &str) {
    assert!(sv.contains(needle), "no {needle:?} in:\n{sv}");
}

#[test]
fn reductions() {
    has(&lowered("b <= or v;"), "vh_red_or64(");
    has(&lowered("b <= nand v;"), "vh_ul_not(vh_red_and64(");
    has(&lowered("b <= xor v;"), "vh_red_xor64(");
}

#[test]
fn a_reduction_of_a_slice_of_any_length_uses_the_whole_vector() {
    let sv = lowered("b <= or v(i downto j);");
    has(&sv, "vh_red_or64(vh_win2_64(");
    let sv = lowered("b <= and v(i downto j);");
    has(&sv, "vh_red_and64(vh_win3_64(");
}

#[test]
fn hex_strings() {
    has(&lowered("report to_hstring(v);"), "vh_hex64(");
    has(&lowered("report to_hstring(u);"), "vh_hex7(");
}

/// The wrapper that `stmt` calls takes signed operands of 65 bits natively.
#[test]
fn signed_operators_over_63_bits() {
    has(&lowered("p <= s * s2;"), "{{65{");
    has(&lowered("s <= s + s2;"), "vh_in_s");
    has(&lowered("q <= s < s2;"), "~oa[64]");
}

#[test]
fn resize_to_a_static_length() {
    let sv = lowered("p <= resize(s, 130);");
    has(&sv, "return {{65{a[259:256]}}, a};");
    let sv = lowered("s <= resize(p, 65);");
    has(&sv, "return {a[519:516], a[255:0]};");
}
