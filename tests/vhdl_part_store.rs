//! A store into a part of a part of a variable changes the variable itself
//! (§8.4, §8.5, §10.6.2.1), and so does one into an actual of mode OUT or
//! INOUT (§4.2.2.2). SV has no select of a select, and a function's result
//! can't be stored into: a store that ends in such a copy is lost.

use xezim_core::vhdl;

/// The lowered process that runs `stmts`.
fn process(stmts: &str) -> String {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
entity t is end;
architecture a of t is
  subtype word is std_ulogic_vector(63 downto 0);
  type mem_t is array (0 to 3) of word;
  type mem_p is access mem_t;
  type rec_t is record n : integer; v : word; end record;
  type recs_t is array (0 to 3) of rec_t;
  type words_p is array (0 to 3) of mem_p;
  procedure set (x : out std_ulogic) is begin x := '1'; end procedure;
  procedure next_set (x : out std_ulogic; k : inout integer) is begin k := k + 1; x := '1'; end procedure;
  procedure drop_set (x : out std_ulogic; p : inout mem_p) is begin p := null; x := '1'; end procedure;
  procedure fill (x : out std_ulogic_vector) is begin x := (x'range => '1'); end procedure;
  procedure next_fill (x : out std_ulogic_vector; k : inout integer) is begin k := k + 1; x := (x'range => '1'); end procedure;
  procedure next_swap (x, y : inout std_ulogic; k : inout integer) is variable t : std_ulogic; begin k := k + 1; t := x; x := y; y := t; end procedure;
  procedure late_set (x : out std_ulogic; k : inout integer) is begin wait for 1 ns; k := k + 1; x := '1'; end procedure;
  procedure late_fill (x : out std_ulogic_vector; k : inout integer) is begin wait for 1 ns; k := k + 1; x := (x'range => '1'); end procedure;
  procedure count (x : inout unsigned) is begin x := x + 1; end procedure;
  procedure byte (x : out unsigned(7 downto 0)) is begin x := x"5A"; end procedure;
begin
  process
    variable m : mem_t;
    variable r : recs_t;
    variable v : word;
    variable q : mem_p := new mem_t;
    variable ps : words_p;
    variable i, j : integer := 1;
  begin
    {stmts}
    wait;
  end process;
end architecture;
"#
    );
    let sv = vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())])
        .unwrap_or_else(|e| panic!("{}", e.join("\n")));
    let start = sv.find("initial begin : vh_p0_").expect("the process");
    let len = sv[start..].find("\n  end\n").expect("its end");
    sv[start..start + len].to_string()
}

/// Each of `stmts` ends in a store into `object`, named in SV.
fn stores(object: &str, stmts: &[&str]) {
    for stmt in stmts {
        let sv = process(stmt);
        let stored = sv.lines().any(|l| {
            let l = l.trim_start();
            let place = l.split(" = ").next().unwrap();
            l.contains(" = ")
                && (place.starts_with("vh_o") || place.starts_with("vh_heap_"))
                && place.contains(object)
        });
        assert!(stored, "`{stmt}` stores nothing into {object}:\n{sv}");
    }
}

#[test]
fn a_part_of_a_slice_of_an_array_element() {
    stores(
        "_m",
        &[
            "m(j)(8*i+7 downto 8*i)(8*i) := '1';",
            "m(j)(8*i+7 downto 8*i)(8*i+3 downto 8*i) := \"1010\";",
            "m(j)(8*i+15 downto 8*i)(8*i+11 downto 8*i+4)(8*i+5) := '1';",
            "m(j)(15 downto 0)(7 downto 4) := \"1010\";",
        ],
    );
}

#[test]
fn a_part_of_a_slice_of_a_field() {
    stores(
        "_r",
        &[
            "r(j).v(8*i+7 downto 8*i)(8*i) := '1';",
            "r(j).v(8*i+7 downto 8*i)(8*i+3 downto 8*i) := \"1010\";",
        ],
    );
}

#[test]
fn a_part_of_a_slice_of_a_length_known_at_run_time() {
    stores(
        "_v",
        &[
            "v(8*i+j downto 4*i)(4*i) := '1';",
            "v(8*i+j downto 4*i)(4*i+1 downto 4*i) := \"10\";",
        ],
    );
}

#[test]
fn a_part_of_an_element_of_an_array_slice() {
    stores(
        "_m",
        &[
            "m(i to i + 1)(j)(3) := '1';",
            "m(1 to 2)(j)(3 downto 0) := \"1010\";",
        ],
    );
    stores("_r", &["r(i to i + 1)(j).n := 5;"]);
}

#[test]
fn a_part_of_an_element_behind_an_access_value() {
    stores(
        "vh_heap_",
        &[
            "q(j)(3) := '1';",
            "q(j)(7 downto 4) := \"1010\";",
            "q(j)(8*i+7 downto 8*i) := x\"AB\";",
            "q(j)(8*i+7 downto 8*i)(8*i) := '1';",
            "ps(j)(i)(3) := '1';",
        ],
    );
}

#[test]
fn an_actual_that_is_a_part_of_a_part() {
    stores(
        "_m",
        &[
            "set(m(j)(5));",
            "set(m(j)(8*i+7 downto 8*i)(8*i));",
            "fill(m(j)(8*i+7 downto 8*i)(8*i+3 downto 8*i));",
        ],
    );
    stores("vh_heap_", &["set(q(j)(3));", "fill(q(j));"]);
}

/// §4.2.2.2: also when the procedure waits, and is a task of the process.
#[test]
fn a_part_as_an_actual_of_a_procedure_that_waits() {
    stores(
        "_m",
        &[
            "late_set(m(j)(5), i);",
            "late_set(m(j)(8*i+7 downto 8*i)(8*i), i);",
            "late_fill(m(j)(8*i+7 downto 8*i), i);",
        ],
    );
    stores("_r", &["late_set(r(j).v(5), i);"]);
    stores(
        "vh_heap_",
        &["late_set(q(j)(3), i);", "late_fill(q(j), i);"],
    );
}

/// §4.2.2.2, §9.3.6: a conversion of the actual is undone on the way back.
#[test]
fn a_converted_part_as_an_actual() {
    stores(
        "_m",
        &[
            "byte(unsigned(m(j)(8*i+7 downto 8*i)));",
            "count(unsigned(m(j)(7 downto 0)));",
        ],
    );
    stores(
        "vh_heap_",
        &[
            "count(unsigned(q(j)));",
            "byte(unsigned(q(j)(8*i+7 downto 8*i)));",
        ],
    );
}

/// The slice is read again after the call: another actual may be a part of
/// it too.
#[test]
fn the_copy_of_an_actuals_slice_is_made_after_the_call() {
    let sv = process("set(v(8*i+7 downto 8*i)(8*i));");
    let call = sv.find("_set(vh_sa").expect("the call");
    assert!(
        sv[call..]
            .lines()
            .any(|l| l.trim_start().starts_with("vh_sp")),
        "no copy after the call:\n{sv}"
    );
}

/// §4.2.2.2, §9.3.4: the actual is the object that its name denotes before
/// the call. What the call changes in the name doesn't move the store.
#[test]
fn the_actual_is_the_one_before_the_call() {
    for (stmt, changed) in [
        ("next_set(m(j)(5), j);", "_j"),
        ("next_set(v(8*i+7 downto 8*i)(8*i), i);", "_i"),
        ("next_set(q(j)(3), j);", "_j"),
        ("drop_set(q(j)(3), q);", "_q"),
        ("next_set(r(j).v(5), j);", "_j"),
        ("next_fill(m(j)(8*i+7 downto 8*i), i);", "_i"),
        ("next_fill(m(j)(7 downto 0), j);", "_j"),
        (
            "next_swap(v(8*i+7 downto 8*i)(8*i), v(8*i+7 downto 8*i)(8*i+1), i);",
            "_i",
        ),
        ("late_set(m(j)(5), j);", "_j"),
        ("late_fill(r(j).v(8*i+7 downto 8*i), i);", "_i"),
    ] {
        let sv = process(stmt);
        let call = sv.find("(vh_sa").expect("the call");
        let stores: Vec<&str> = sv[call..].lines().skip(1).collect();
        assert!(stores.iter().any(|l| l.contains("vh_sa")), "{stmt}:\n{sv}");
        let name = |l: &&&str| {
            l.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w.starts_with("vh_o") && w.ends_with(changed))
        };
        let moved: Vec<_> = stores.iter().filter(name).collect();
        assert!(
            moved.is_empty(),
            "{stmt} reads {changed} after the call: {moved:?}"
        );
    }
}
