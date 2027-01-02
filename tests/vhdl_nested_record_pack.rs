//! A static array of records held in a record field of a signal or port
//! (PeakRDL's `hwif_in.ext_reg_array`) is one packed vector driven by
//! field: each element's field is its own scalar subelement (§14.7.2), so
//! one process per element field is not several drivers of one leaf.
//! Anything a leaf per field cannot hold keeps the per-element form.
//!
//! The array has 9216 bits: one of up to 8192 bits is a vector whatever
//! drives it (`vhdl_packed_composite.rs`).

use xezim_core::vhdl;

fn lowered(src: &str) -> String {
    vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")))
}

/// `arr(0 to 255)` of { a : std_logic; d : std_logic_vector(7 downto 0) }:
/// 256 x (4 + 32) bits, after the 4 bits of `other`.
const PACKED: &str = "bit [9219:0] vh_s";

/// The same array as one element of 36 bits per record.
const DYNAMIC: &str = "vh_a_b36 f1";

fn design(body: &str, decls: &str) -> String {
    format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
entity t is end;
architecture a of t is
  type el_t is record
    a : std_logic;
    d : std_logic_vector(7 downto 0);
  end record;
  type el_arr is array (natural range <>) of el_t;
  type hw_t is record
    other : std_logic;
    arr : el_arr(0 to 255);
  end record;
  signal hw : hw_t;
  signal clk : std_logic := '0';
  signal x : std_logic_vector(3 downto 0);
  signal y : std_logic;
  {decls}
begin
  g : for i in 0 to 3 generate
    hw.arr(i).a <= x(i);
    hw.arr(i).d <= (others => x(i));
  end generate;
  process (all)
    variable r : std_logic;
  begin
    r := '0';
    for i in 0 to 3 loop
      r := r or hw.arr(i).a or hw.arr(i).d(0);
    end loop;
    y <= r;
  end process;
  {body}
end architecture;
"#
    )
}

/// §5.3.3, §14.7.2: an array of records inside a record is one vector if only
/// fields of its elements are driven, each by its own process.
#[test]
fn field_drivers_of_a_nested_record_array_pack() {
    let sv = lowered(&design("", ""));
    assert!(
        sv.contains(PACKED),
        "the nested record array was not packed"
    );
    assert!(!sv.contains(DYNAMIC), "a dynamic array of records is left");
    // Field a of element k: 4 bits at 36 * (255 - k) + 32, copied from
    // the driver of that element only.
    assert!(
        sv.contains("nv[36 * (255 - (k)) + 32 +: 4] = vh_dv"),
        "the update does not take each field from its own driver"
    );
}

#[test]
fn delayed_field_assignment_keeps_the_per_element_form() {
    let sv = lowered(&design(
        "p : process begin hw.arr(0).a <= '1' after 1 ns; wait; end process;",
        "",
    ));
    assert!(!sv.contains(PACKED), "a delayed field assignment was packed");
}

#[test]
fn part_of_a_field_assigned_keeps_the_per_element_form() {
    let sv = lowered(&design(
        "p : process (clk) begin if rising_edge(clk) then hw.arr(1).d(0) <= '1'; end if; end process;",
        "",
    ));
    assert!(!sv.contains(PACKED), "an assignment to part of a field was packed");
}

/// §10.5.2.2: an assignment to the whole record drives every field of it.
#[test]
fn whole_record_assignment_keeps_the_per_element_form() {
    let sv = lowered(&design(
        "q : process (clk) begin if rising_edge(clk) then hw2 <= hw; end if; end process;",
        "signal hw2 : hw_t;",
    ));
    assert!(
        sv.contains(DYNAMIC),
        "a whole-record write of a record holding the array was packed"
    );
}

/// §5.3.3: a variable of the record's type keeps the array's own form.
#[test]
fn variable_holding_the_record_keeps_the_per_element_form() {
    let sv = lowered(&design(
        "q : process (clk) variable v : hw_t; begin if rising_edge(clk) then v.other := '1'; end if; end process;",
        "",
    ));
    assert!(
        sv.contains(DYNAMIC),
        "a record array held by a variable was packed"
    );
}

#[test]
fn shared_record_under_an_array_keeps_the_per_element_form() {
    let src = design(
        "",
        "type many is array (0 to 1) of hw_t;
         type both is record
           direct : hw_t;
           indirect : many;
         end record;
         signal extra : both;",
    );
    assert!(!lowered(&src).contains(PACKED));
}

/// §5.3.2: an array whose elements are such arrays keeps the per-element form.
#[test]
fn array_of_record_arrays_keeps_the_per_element_form() {
    let src = design(
        "",
        "type matrix is array (0 to 1) of el_arr(0 to 255);
         signal extra : matrix;",
    );
    assert!(!lowered(&src).contains(PACKED));
}

#[test]
fn part_activity_keeps_scalar_transaction_indices() {
    for part in ["hw.arr(0).d", "hw.arr(1).d(3)", "hw.other"] {
        let body = format!("p : process begin assert not {part}'active; wait; end process;");
        assert!(!lowered(&design(&body, "")).contains(PACKED), "{part}");
    }
}

#[test]
fn activity_forwarded_through_a_signal_parameter_keeps_scalar_indices() {
    let src = design(
        "p : process begin assert not changed(hw.other); wait; end process;",
        "function changed(signal arg : std_logic) return boolean is
         begin return arg'active; end function;",
    );
    assert!(!lowered(&src).contains(PACKED));
}
