//! silimate: §22.5: a macro given to `sv-parse` or `parse_file` keeps its value over a `` `define ``
//! in the source. The standard rules only on macros the source defines, and simulators differ here.

use std::path::Path;
use std::process::Command;

/// The value that `P` has when `sv-parse` reads `before` and a use of `X`.
fn value(case: &str, defines: &[&str], before: &str) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("command_line_macros");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("{case}.sv"));
    let text = format!("{before}\nmodule top;\n  localparam int P = `X;\nendmodule\n");
    std::fs::write(&file, text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sv-parse"))
        .arg("--dump-json")
        .args(defines)
        .arg(&file)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .split_once("P = ")
        .and_then(|(_, rest)| rest.split_once(';'))
        .map(|(value, _)| value.trim().to_string())
        .unwrap_or_else(|| {
            panic!(
                "{case}: no value of P\n{stdout}\n{}",
                String::from_utf8_lossy(&out.stderr)
            )
        })
}

#[test]
fn a_define_in_the_source_has_no_effect() {
    for (case, before) in [
        ("other", "\n`define X 2 // two"),
        ("same", "`define   X   1   // one"),
        ("guarded", "`ifndef X\n`define X 2\n`endif"),
        ("arguments", "`define X(a, b=2) 1"),
    ] {
        assert_eq!(value(case, &["-DX=1"], before), "1", "{before}");
    }
}

/// §22.5.2: what the source defines after `` `undef `` counts.
#[test]
fn an_undefined_macro_no_longer_holds_its_value() {
    for (case, before) in [
        ("undef", "`undef X\n`define X 2"),
        ("undef_twice", "`undef X\n`define X 3\n`define X 2"),
    ] {
        assert_eq!(value(case, &["-DX=1"], before), "2", "{before}");
    }
}

/// §22.5.3: `` `undefineall `` takes away the macros of the source only.
#[test]
fn undefineall_keeps_a_macro_of_the_command_line() {
    assert_eq!(
        value("undefineall", &["-DX=1"], "`undefineall\n`define X 2"),
        "1"
    );
}

/// Of two values on the command line the last one counts.
#[test]
fn the_last_value_of_the_command_line_counts() {
    for (case, before) in [("twice", ""), ("twice_and_source", "`define X 1")] {
        assert_eq!(value(case, &["-DX=1", "-DX=2"], before), "2", "{before}");
    }
}
