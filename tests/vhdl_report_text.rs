//! The text of an assertion or report statement (§10.3, §10.4) is built from
//! native strings: `&` of literals, TO_STRING and TO_HSTRING results and
//! characters does not go through the elements of a VHDL string.

use xezim_core::vhdl;

fn report(message: &str) -> String {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
entity t is end;
architecture a of t is
  signal v : std_ulogic_vector(63 downto 0);
  signal c : character;
  signal n : integer;
begin
  process(v) begin
    report {message};
  end process;
end architecture;
"#
    );
    let sv = vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")));
    let at = sv.find("module ").expect("a module");
    sv[at..].to_string()
}

#[test]
fn a_concatenation_of_texts_is_a_native_string() {
    let sv = report(r#""v=" & to_hstring(v) & " n=" & integer'image(n) & c"#);
    let line = sv
        .lines()
        .find(|l| l.contains("v="))
        .unwrap_or_else(|| panic!("no report in:\n{sv}"));
    assert!(
        !line.contains("vh_str(") && !line.contains("_cat"),
        "the text is put together as a VHDL array: {line}"
    );
    assert!(line.contains("vh_sc("), "no native character: {line}");
}
