//! The name of an assignment's target is evaluated once, before the value is
//! stored (§10.5.2.1, §10.6.2.1): each index and slice bound that calls a
//! function is called once, whatever the number of elements written, the
//! number of waveform elements or the kind of the target.

use xezim_core::vhdl;

fn lowered(stmts: &str) -> String {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
entity t is end;
architecture a of t is
  type rec_t is record a : std_ulogic_vector(7 downto 0); n : integer; end record;
  type recs_t is array (0 to 1) of rec_t;
  signal s : std_ulogic_vector(15 downto 0);
  signal q : std_ulogic_vector(0 to 15);
  signal r : recs_t;
begin
  process
    variable n : integer := 0;
    variable v : std_ulogic_vector(15 downto 0);
    variable vr : recs_t;
    type ptr_t is access std_ulogic_vector;
    type ptrs_t is array (0 to 1) of ptr_t;
    variable p : ptr_t := new std_ulogic_vector(7 downto 0);
    variable ps : ptrs_t;
    impure function ixf (i : integer) return integer is
    begin n := n + 1; return i; end function;
  begin
    {stmts}
    wait;
  end process;
end architecture;
"#
    );
    vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")))
}

/// The calls of `ixf` outside its own declaration.
fn calls(sv: &str) -> usize {
    sv.lines()
        .filter(|l| !l.contains("function automatic"))
        .map(|l| l.matches("ixf(").count())
        .sum()
}

fn check(stmt: &str, expected: usize) {
    let sv = lowered(stmt);
    assert_eq!(calls(&sv), expected, "calls of ixf for `{stmt}` in:\n{sv}");
}

#[test]
fn a_variable_slice_calls_each_bound_once() {
    check("v(ixf(5) + 3 downto ixf(5)) := \"1111\";", 2);
}

#[test]
fn a_variable_slice_of_one_element_calls_each_bound_once() {
    check("v(ixf(1) downto ixf(1)) := \"1\";", 2);
}

#[test]
fn a_signal_slice_calls_each_bound_once() {
    check("s(ixf(5) + 3 downto ixf(5)) <= \"1111\";", 2);
}

#[test]
fn a_signal_slice_of_one_element_calls_each_bound_once() {
    check("s(ixf(1) downto ixf(1)) <= \"1\";", 2);
}

#[test]
fn a_delayed_waveform_calls_each_bound_once() {
    check(
        "q(ixf(8) to ixf(11)) <= \"1010\" after 1 ns, \"0110\" after 2 ns;",
        2,
    );
}

#[test]
fn a_slice_with_one_static_bound_calls_the_other_once() {
    check("v(ixf(3) downto 2) := \"11\";", 1);
    check("s(15 downto ixf(14)) <= \"10\";", 1);
    // The right bound of a variable's slice was not evaluated at all.
    check("v(15 downto ixf(14)) := \"10\";", 1);
}

#[test]
fn an_element_and_a_field_slice_call_each_index_once() {
    check("vr(ixf(1)).a(ixf(1) downto ixf(0)) := \"11\";", 3);
    check("r(ixf(1)).a(ixf(1) downto ixf(0)) <= \"11\";", 3);
}

/// A whole record element of a signal array: the index is called once for
/// all its fields.
#[test]
fn a_record_element_calls_its_index_once() {
    check("r(ixf(0)) <= (x\"3C\", 7);", 1);
}

/// Through a pointer: the index that selects the pointer counts too.
#[test]
fn a_slice_of_an_allocated_object_calls_each_index_once() {
    check("p(ixf(3) downto ixf(2)) := \"11\";", 2);
    check("ps(ixf(0)).all(ixf(3) downto ixf(2)) := \"11\";", 3);
}

/// An aggregate takes its range from the slice that it is assigned to
/// (§9.3.3.3): the bounds already evaluated, not a second evaluation.
#[test]
fn an_aggregate_takes_the_evaluated_bounds() {
    check("v(ixf(5) + 3 downto ixf(5)) := (others => '0');", 2);
    check("v(ixf(3) downto 2) := (others => '0');", 1);
    check("s(ixf(5) + 3 downto ixf(5)) <= (others => '0');", 2);
    check("vr(ixf(1)).a(ixf(1) downto ixf(0)) := (others => '1');", 3);
}
