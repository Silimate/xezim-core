//! An enumeration literal is overloaded as a function without parameters
//! is (IEEE 1076-2008 §5.2): a subprogram of the same name is an
//! alternative only if a call without arguments fits it (§12.5).

use xezim_core::vhdl;

/// Two packages, each with a declaration named `ra_or_zero`: the literal
/// and `sub`.
fn check(sub: &str, body: &str, stmts: &str) -> String {
    let src = format!(
        "package p1 is type t is (none, ra, ra_or_zero); end package;\n\
         package p2 is {sub}; end package;\n\
         package body p2 is {sub} is begin {body} end; end package body;\n\
         use work.p1.all; use work.p2.all;\n\
         entity e is end entity;\narchitecture a of e is\n\
         function f(x : t) return boolean is begin return x = ra_or_zero; end;\n\
         signal s : t;\nsignal n : integer;\nbegin\n\
         process begin\n{stmts}\nwait; end process;\nend architecture;\n"
    );
    vhdl::check_design(&[("work", "t.vhd", src.as_bytes())]).join("\n")
}

const LITERAL: &str = "assert f(ra_or_zero) and s /= ra_or_zero;\ns <= ra_or_zero;\n\
                       case s is when ra_or_zero => null; when others => null; end case;";

#[test]
fn function_that_needs_arguments() {
    let sub = "function ra_or_zero(a, b : integer) return integer";
    let e = check(
        sub,
        "return a + b;",
        &format!("{LITERAL}\nn <= ra_or_zero(2, 3);"),
    );
    assert_eq!(e, "");
}

#[test]
fn function_of_the_same_result_type_that_needs_arguments() {
    let sub = "function ra_or_zero(a : integer) return work.p1.t";
    let e = check(
        sub,
        "return work.p1.ra;",
        &format!("{LITERAL}\ns <= ra_or_zero(2);"),
    );
    assert_eq!(e, "");
}

#[test]
fn procedure_of_the_same_name() {
    let e = check(
        "procedure ra_or_zero",
        "null;",
        &format!("{LITERAL}\nra_or_zero;"),
    );
    assert_eq!(e, "");
}

/// The context's type decides between two that fit without arguments.
#[test]
fn function_called_without_arguments() {
    for sub in [
        "function ra_or_zero return integer",
        "function ra_or_zero(a : integer := 4) return integer",
    ] {
        let e = check(sub, "return 7;", &format!("{LITERAL}\nn <= ra_or_zero;"));
        assert_eq!(e, "", "{sub}");
    }
}

#[test]
fn neither_fits() {
    let sub = "function ra_or_zero(a, b : integer) return integer";
    let e = check(sub, "return a + b;", "n <= ra_or_zero;");
    assert!(
        e.contains("no enumeration literal ra_or_zero of the expected type"),
        "{e}"
    );
}
