//! A subprogram hides one with the same parameter and result type profile
//! that is declared further out (IEEE 1076-2008 §12.3), and a use clause
//! does not make such a homograph directly visible (§12.4).

use xezim_core::vhdl;

/// Lower an architecture with declarations `decls`, a process with
/// declarations `inner` and the statements `stmt`. Each subprogram gives
/// another number, which shows in the text if the subprogram is called: 1111,
/// 3333 and 6666 those of the used package.
fn lower(name: &str, uses: &str, decls: &str, inner: &str, stmt: &str) -> Result<String, String> {
    let src = format!(
        "package p is\n\
         function {name}(l, r : integer) return integer;\n\
         function {name}(l : boolean) return integer;\n\
         procedure proc(l : out integer);\nend package;\n\
         package body p is\n\
         function {name}(l, r : integer) return integer is begin return 1111; end;\n\
         function {name}(l : boolean) return integer is begin return 3333; end;\n\
         procedure proc(l : out integer) is begin l := 6666; end;\nend package body;\n\
         package q is function {name}(l, r : integer) return integer; end package;\n\
         package body q is\n\
         function {name}(l, r : integer) return integer is begin return 4444; end;\n\
         end package body;\n\
         {uses}\nentity e is end entity;\narchitecture a of e is\n\
         signal i, j, n : integer := 0;\n{decls}\nbegin\n\
         process (i, j)\n{inner}\nbegin\n{stmt}\nend process;\nend architecture;\n"
    );
    vhdl::lower_design(&[("work", "t.vhd", src.as_bytes())]).map_err(|e| e.join("\n"))
}

/// Which of the numbers are in the text.
fn called(name: &str, uses: &str, decls: &str, inner: &str, stmt: &str) -> Vec<&'static str> {
    let sv = lower(name, uses, decls, inner, stmt).unwrap_or_else(|e| panic!("{e}"));
    let all = ["1111", "2222", "3333", "4444", "5555", "6666", "7777"];
    all.into_iter().filter(|n| sv.contains(n)).collect()
}

const LOCAL: &str = "function pick(a, b : integer) return integer is begin return 2222; end;";

#[test]
fn local_function_hides_a_used_homograph() {
    // MAXIMUM is a predefined function as well.
    for name in ["pick", "maximum"] {
        let local = LOCAL.replace("pick", name);
        let stmt = format!("n <= {name}(i, j);");
        assert_eq!(called(name, "use work.p.all;", &local, "", &stmt), ["2222"], "{name}");
    }
}

/// The scope of the architecture's function has the process in it, so a use
/// clause there does not make the homograph visible either.
#[test]
fn use_clause_further_in_than_the_function() {
    let c = called("pick", "", LOCAL, "use work.p.all;", "n <= pick(i, j);");
    assert_eq!(c, ["2222"]);
}

#[test]
fn local_procedure_hides_a_used_homograph() {
    let local = "procedure proc(x : out integer) is begin x := 7777; end;";
    let c = called("pick", "use work.p.all;", local, "variable k : integer;", "proc(k); n <= k;");
    assert_eq!(c, ["7777"]);
}

#[test]
fn another_profile_stays_visible() {
    // Another parameter type and number of parameters.
    let c = called("pick", "use work.p.all;", LOCAL, "", "n <= pick(i, j) + pick(i > j);");
    assert_eq!(c, ["2222", "3333"]);
    // Another result type.
    let local = "function pick(l, r : integer) return boolean is begin return l > r; end;";
    let c = called("pick", "use work.p.all;", local, "", "n <= pick(i, j);");
    assert_eq!(c, ["1111"]);
}

#[test]
fn inner_function_hides_an_outer_homograph() {
    let inner = LOCAL.replace("2222", "5555");
    let c = called("pick", "use work.p.all;", LOCAL, &inner, "n <= pick(i, j);");
    assert_eq!(c, ["5555"]);
}

/// Neither of two used homographs is preferred.
#[test]
fn homographs_of_two_packages_are_ambiguous() {
    let e = lower("pick", "use work.p.all; use work.q.all;", "", "", "n <= pick(i, j);").unwrap_err();
    assert!(e.contains("ambiguous call of pick"), "{e}");
}
