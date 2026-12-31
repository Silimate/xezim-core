//! Predefined operators take part in overload resolution only where they
//! are visible (IEEE 1076-2008 §12.3, §12.4, §12.5). Each type declaration
//! implicitly declares them (§5.3), so an array type of a package that
//! only another design unit uses adds no candidate.

use xezim_core::vhdl;

/// `words` has STD_ULOGIC_VECTOR elements, so where its `&` is visible the
/// concatenation of two vectors can also be a WORDS of two elements.
const WORDS: &str = r#"
library ieee;
use ieee.std_logic_1164.all;
package other is
  constant k : natural := 3;
  type words is array (natural range <>) of std_ulogic_vector(3 downto 0);
  type text4 is array (natural range <>) of character;
end package;
"#;

/// Analyse an architecture `a` of `dut` with the given use clause,
/// declarations and statements. The top level uses all of package `other`.
fn check(uses: &str, decls: &str, stmts: &str) -> String {
    let dut = format!(
        "library ieee;\nuse ieee.std_logic_1164.all;\nuse ieee.numeric_std.all;\n{uses}\n\
         entity dut is end entity;\narchitecture a of dut is\n\
         signal v : std_ulogic_vector(7 downto 0) := x\"A5\";\nsignal n : natural;\n\
         {decls}\nbegin\n{stmts}\nend architecture;\n"
    );
    let top = "library ieee;\nuse ieee.std_logic_1164.all;\nuse work.other.all;\n\
               entity top is end entity;\narchitecture a of top is\n\
               signal w : words(0 to 1);\nbegin\nu : entity work.dut;\nend architecture;\n";
    vhdl::check_design(&[
        ("work", "other.vhd", WORDS.as_bytes()),
        ("work", "dut.vhd", dut.as_bytes()),
        ("work", "top.vhd", top.as_bytes()),
    ])
    .join("\n")
}

/// The operand of a type conversion has no type from its context (§9.3.6).
const CONVERSION: &str = "n <= to_integer(unsigned(v(7 downto 6) & v(1 downto 0)));";

/// The type of a case expression does not come from its context (§10.9).
const CASE: &str = "process (v) begin case v(1 downto 0) & \"00\" is\n\
                    when \"0100\" => n <= 1; when others => n <= 0; end case; end process;";

#[test]
fn operator_of_an_unused_package_is_no_candidate() {
    let literal = "n <= to_integer(unsigned(\"0\" & v(1 downto 1)) + unsigned(\"0\" & v(2 downto 2)));";
    // STRING, not TEXT4, whose elements are CHARACTERs too.
    let string = "process variable c : character := 'q'; begin\n\
                  assert \"ab\" & c = \"abq\"; wait; end process;";
    for s in [CONVERSION, CASE, literal, string] {
        assert_eq!(check("", "", s), "", "{s}");
    }
}

#[test]
fn use_clauses_make_the_operator_visible() {
    for uses in [
        "use work.other.all;",
        "use work.other.words;",
        "use work.other.\"&\";",
    ] {
        for s in [CONVERSION, CASE] {
            let e = check(uses, "", s);
            assert!(e.contains("ambiguous call of \"&\""), "{uses} {s}\n{e}");
        }
    }
    // Another declaration of the package, or the package's name.
    for uses in ["use work.other.k;", "use work.other;"] {
        for s in [CONVERSION, CASE] {
            assert_eq!(check(uses, "", s), "", "{uses} {s}");
        }
    }
}

/// A selected name reaches the type, not its operators.
#[test]
fn type_by_selected_name_brings_no_operator() {
    let decl = "signal w : work.other.words(0 to 1);";
    assert_eq!(check("", decl, CONVERSION), "");
}

/// An alias of a type also declares aliases of its operations (§6.6).
#[test]
fn type_alias_declares_the_operator() {
    let e = check("", "alias w is work.other.words;", CONVERSION);
    assert!(e.contains("ambiguous call of \"&\""), "{e}");
}

#[test]
fn enclosing_regions_and_not_siblings() {
    let ty = "type mine is array (0 to 1) of std_ulogic_vector(1 downto 0);";
    let e = check("", ty, CONVERSION);
    assert!(e.contains("ambiguous call of \"&\""), "{e}");
    let sibling = format!("b : block {ty} begin end block;\nc : block begin {CONVERSION} end block;");
    assert_eq!(check("", "", &sibling), "");
}
