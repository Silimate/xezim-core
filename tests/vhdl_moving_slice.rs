//! A slice whose length is static and whose place is not, `v(8*i+7 downto
//! 8*i)` (§8.5), is a packed vector like any other value of that length. Its
//! bounds are only wanted by an attribute or a subprogram that looks at them
//! (§16.2), and it then stays a struct that has them.

use xezim_core::vhdl;

fn lowered(decls: &str, stmts: &str) -> String {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
entity t is end;
architecture a of t is
  {decls}
  signal v, w : std_ulogic_vector(63 downto 0);
  signal b : std_ulogic_vector(7 downto 0);
  signal i, j : integer range 0 to 7;
begin
  process(all) begin
    {stmts}
  end process;
end architecture;
"#
    );
    vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")))
}

/// The lines that make a slice as a struct with a dynamic array.
fn struct_slices(sv: &str) -> Vec<&str> {
    sv.lines()
        .filter(|l| l.contains("vh_a_u8_slice(") && !l.contains("function automatic"))
        .collect()
}

#[test]
fn a_moving_slice_is_read_packed() {
    let sv = lowered("", "b <= v(8 * i + 7 downto 8 * i);");
    let made = struct_slices(&sv);
    assert!(
        made.is_empty(),
        "the slice is made as a dynamic array: {made:?}"
    );
    assert!(sv.contains("vh_sx("), "no bound check of the slice");
}

#[test]
fn a_moving_slice_is_written_packed() {
    let sv = lowered("", "w <= v; w(8 * i + 7 downto 8 * i) <= b;");
    let made = struct_slices(&sv);
    assert!(
        made.is_empty(),
        "the slice is written as a dynamic array: {made:?}"
    );
    assert!(sv.contains("vh_sx("), "no bound check of the slice");
}

#[test]
fn a_slice_of_a_length_known_at_run_time_only_is_not_packed() {
    let sv = lowered(
        "",
        "b <= std_ulogic_vector(resize(unsigned(v(i downto j)), 8));",
    );
    assert!(
        !struct_slices(&sv).is_empty(),
        "no struct for a slice without a static length"
    );
}

#[test]
fn a_function_that_reads_the_bounds_gets_them() {
    let sv = lowered(
        "function lft(x : std_ulogic_vector) return integer is begin return x'left; end function;",
        "j <= lft(v(8 * i + 7 downto 8 * i)) mod 8;",
    );
    assert!(
        !struct_slices(&sv).is_empty(),
        "the actual's bounds are lost"
    );
}
