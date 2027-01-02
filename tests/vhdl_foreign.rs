//! Subprograms with the attribute FOREIGN of STD.STANDARD (§16.3) become DPI
//! imports: in the forms `lower/foreign.rs` lists, and every other form is an
//! error that names the subprogram.

use xezim_core::vhdl;

fn lower(decls: &str, stmts: &str) -> Result<String, String> {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
entity t is end;
architecture a of t is
  {decls}
begin
  process
    variable i : integer := 0;
    variable v : std_ulogic_vector(3 downto 0);
  begin
    {stmts}
    wait;
  end process;
end architecture;
"#
    );
    vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())]).map_err(|e| e.join("\n"))
}

fn lowered(decls: &str, stmts: &str) -> String {
    lower(decls, stmts).unwrap_or_else(|e| panic!("{e}"))
}

#[track_caller]
fn fails(decls: &str, stmts: &str, text: &str) {
    match lower(decls, stmts) {
        Ok(sv) => panic!("no error for `{decls}`:\n{sv}"),
        Err(e) => assert!(e.contains(text), "`{text}` is not in: {e}"),
    }
}

/// The calls of the wrapper of `name` outside the subprograms.
fn calls(sv: &str, name: &str) -> usize {
    let call = format!("_{name}(");
    sv.lines()
        .filter(|l| !l.contains("function ") && !l.contains("vh_r = "))
        .map(|l| l.matches(&call).count())
        .sum()
}

const COUNT: &str = "function count return integer;
  attribute foreign of count : function is \"VHPIDIRECT c_count\";";

/// §16.3: the C function may have effects, so its import isn't `pure`.
#[test]
fn a_foreign_function_becomes_an_import_that_is_not_pure() {
    let sv = lowered(COUNT, "i := count;");
    assert!(
        sv.contains("import \"DPI-C\" \\c_count = function int"),
        "no import in:\n{sv}"
    );
}

/// The name of a C function can be a SystemVerilog keyword. The escaped name
/// is the same one without the backslash (IEEE 1800-2023 §5.6.1, §35.4).
#[test]
fn a_c_function_can_be_named_like_a_keyword() {
    for name in ["rand", "time", "wait", "bit"] {
        let sv = lowered(
            &format!(
                "function f return integer;
                 attribute foreign of f : function is \"VHPIDIRECT {name}\";"
            ),
            "i := f;",
        );
        let (_, design) = xezim_core::parse_and_elaborate_multi(&[sv], Some("t"), &[], &[], &[])
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let c: Vec<_> = design.dpi_imports.values().map(|i| &i.c_name).collect();
        assert_eq!(c, [name]);
    }
}

/// Declared pure (§4.3), and yet each call is made.
#[test]
fn no_call_is_merged_or_folded() {
    let sv = lowered(COUNT, "i := count + 10 * count + 100 * count;");
    assert_eq!(calls(&sv, "count"), 3, "in:\n{sv}");
}

/// Two calls in the bounds of a slice are two values, though their texts are
/// equal: each bound of a target is evaluated once (§10.6.2.1), and a slice
/// read with such bounds (§8.5) doesn't count as one of constant length.
#[test]
fn calls_in_the_bounds_of_a_slice_are_all_made() {
    let sv = lowered(COUNT, "v(count + 1 downto count) := \"10\";");
    assert_eq!(calls(&sv, "count"), 2, "target in:\n{sv}");
    let sv = lowered(COUNT, "v(1 downto 0) := v(count + 1 downto count);");
    assert_eq!(calls(&sv, "count"), 2, "value in:\n{sv}");
}

/// §16.3: the body that the declaration's attribute makes void isn't lowered.
/// §7.2: an overload that the signature doesn't name keeps its own.
#[test]
fn the_body_is_ignored_and_an_overload_keeps_its_own() {
    let sv = lowered(
        "function f (x : integer) return integer;
         function f (x : boolean) return integer;
         attribute foreign of f [integer return integer] : function is \"VHPIDIRECT cf\";
         function f (x : integer) return integer is
         begin return x + 88888; end;
         function f (x : boolean) return integer is
         begin if x then return 77777; end if; return 4; end;",
        "i := f(i); i := f(i = 1);",
    );
    assert!(!sv.contains("88888"), "the foreign body is lowered");
    assert!(sv.contains("77777"), "the overload lost its body");
}

/// The entity designator of an attribute specification can be an operator
/// symbol, with a signature or without (§7.2).
#[test]
fn an_operator_can_be_foreign() {
    let signature = " [integer, integer return integer]";
    for (op, params, sign, call) in [
        ("+", "x, y : integer", "", "i + 1"),
        ("and", "x, y : integer", signature, "i and 1"),
        ("abs", "x : integer", "", "abs i"),
    ] {
        let sv = lowered(
            &format!(
                "function \"{op}\" ({params}) return integer;
                 attribute foreign of \"{op}\"{sign} : function is \"VHPIDIRECT cf\";
                 function \"{op}\" ({params}) return integer is begin return 88888; end;"
            ),
            &format!("i := {call};"),
        );
        let import = "import \"DPI-C\" \\cf = ";
        assert!(sv.contains(import), "{op}: no import in:\n{sv}");
        assert!(!sv.contains("88888"), "{op}: the foreign body is lowered");
    }
}

/// A user's attribute of the same name is not the predefined one (§7.2).
#[test]
fn an_attribute_foreign_of_the_user_means_nothing() {
    let sv = lowered(
        "attribute foreign : string;
         function f (x : integer) return integer is begin return x + 1; end;
         attribute foreign of f : function is \"VHPIDIRECT cf\";",
        "i := f(i);",
    );
    assert!(!sv.contains("DPI-C"), "an import for the user's attribute");
}

/// §16.3 leaves the calling convention to the tool. A parameter that has no
/// form for C is an error that names it.
#[test]
fn other_parameter_forms_are_errors() {
    for (param, ty) in [
        ("x : real", "real"),
        ("x : boolean", "boolean"),
        ("x : std_ulogic", "std_ulogic"),
        ("x : std_ulogic_vector", "std_ulogic_vector"),
        ("x : unsigned(3 downto 0)", "unsigned"),
        // With bounds of its own, static or not: no bounds go to C for it.
        ("x : string(1 to 4)", "string"),
        ("x : string(1 to four)", "string"),
    ] {
        let actual = match ty {
            "real" => "1.0",
            "boolean" => "true",
            "std_ulogic" => "'1'",
            _ => "\"0011\"",
        };
        fails(
            &format!(
                "impure function four return integer is begin return now / ns + 4; end;
                 procedure p ({param}); attribute foreign of p : procedure is \"VHPIDIRECT p\";"
            ),
            &format!("p({actual});"),
            &format!("foreign subprogram 'p': parameter 'x' (constant in, type {ty}"),
        );
    }
    for (param, form, actual) in [
        ("x : inout std_ulogic_vector(3 downto 0)", "variable inout", "v"),
        ("x : out integer", "variable out", "i"),
    ] {
        fails(
            &format!(
                "procedure p ({param}); attribute foreign of p : procedure is \"VHPIDIRECT p\";"
            ),
            &format!("p({actual});"),
            &format!("foreign subprogram 'p': parameter 'x' ({form}, type "),
        );
    }
}

/// A parameter of mode `in` can't be updated (§4.2.2.1): C gets a copy of an
/// array, and a change of the copy is an error, not a lost result.
#[test]
fn an_array_of_mode_in_is_compared_after_the_call() {
    let text = "C changed parameter 'x' of mode in";
    for (param, actual, checks) in [
        ("x : std_ulogic_vector(3 downto 0)", "v", 1),
        ("x : string", "\"ab\"", 1),
        ("x : out std_ulogic_vector(3 downto 0)", "v", 0),
        ("x : integer", "i", 0),
    ] {
        let sv = lowered(
            &format!(
                "procedure p ({param}); attribute foreign of p : procedure is \"VHPIDIRECT p\";"
            ),
            &format!("p({actual});"),
        );
        assert_eq!(sv.matches(text).count(), checks, "`{param}` in:\n{sv}");
    }
}

/// §16.3: a result type that has no form for C is an error too.
#[test]
fn another_result_is_an_error() {
    fails(
        "function f return real; attribute foreign of f : function is \"VHPIDIRECT f\";",
        "report real'image(f);",
        "foreign function 'f': a result of type real is not supported",
    );
}

/// §16.3: the tool defines the attribute's value. Any but the supported forms
/// is an error.
#[test]
fn another_value_of_the_attribute_is_an_error() {
    for (value, text) in [
        ("VHPI lib p", "only \"VHPIDIRECT [library] name\" is supported"),
        ("VHPIDIRECT", "doesn't name one C function"),
        ("VHPIDIRECT a b c", "doesn't name one C function"),
        ("VHPIDIRECT a-b", "'a-b' is not the name of a C function"),
    ] {
        fails(
            &format!("procedure p; attribute foreign of p : procedure is \"{value}\";"),
            "p;",
            text,
        );
    }
}

/// §7.2: an attribute specification names entities of its own declarative
/// part. §16.3: of those, only subprograms can be foreign here.
#[test]
fn only_a_subprogram_of_the_same_declarative_part_can_be_foreign() {
    fails(
        "attribute foreign of a : architecture is \"VHPIDIRECT x\";",
        "",
        "only subprograms can be foreign",
    );
    fails(
        "attribute foreign of zz : procedure is \"VHPIDIRECT p\";",
        "",
        "names no procedure 'zz'",
    );
}
