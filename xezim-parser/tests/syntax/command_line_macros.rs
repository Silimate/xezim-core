//! §22.5: a macro of the command line keeps its value over a `` `define ``
//! in the source, and one with another text is reported. The standard rules
//! only on macros the source defines, and simulators differ here.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Runs `sv-parse` on `files` (name, text) and returns the value the first
/// file gives `P` and the warnings.
fn parse(
    case: &str,
    defines: &[&str],
    files: &[(&str, &str)],
    read: usize,
) -> (String, Vec<String>) {
    let dir: PathBuf = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("command_line_macros")
        .join(case);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_sv-parse"))
        .current_dir(&dir)
        .arg("--dump-json")
        .args(defines)
        .args(files[..read].iter().map(|(name, _)| name))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let value = stdout
        .split_once("P = ")
        .and_then(|(_, rest)| rest.split_once(';'))
        .map(|(value, _)| value.trim().to_string())
        .unwrap_or_else(|| panic!("{case}: no value of P\n{stdout}\n{stderr}"));
    let warnings = stderr
        .lines()
        .filter(|l| l.contains("warning: "))
        .map(str::to_string)
        .collect();
    (value, warnings)
}

fn one(case: &str, defines: &[&str], before: &str) -> (String, Vec<String>) {
    let top = format!("{before}\nmodule top;\n  localparam int P = `X;\nendmodule\n");
    parse(case, defines, &[("top.sv", &top)], 1)
}

/// The one warning names the file, the line and both texts.
#[test]
fn a_define_with_another_text_is_reported_and_has_no_effect() {
    let (value, warnings) = one("other", &["-DX=1"], "\n`define X 2 // two");
    assert_eq!(value, "1");
    assert_eq!(
        warnings,
        ["top.sv:2:1: warning: '`define X 2' has no effect: the command line defines 'X 1'"]
    );
}

#[test]
fn a_define_with_the_same_text_is_not_reported() {
    for before in [
        "`define X 1",
        "`define   X   1   // one",
        "`ifndef X\n`define X 2\n`endif",
    ] {
        assert_eq!(
            one("same", &["-DX=1"], before),
            ("1".to_string(), vec![]),
            "{before}"
        );
    }
}

/// `` `undef `` and `` `undefineall `` (§22.5.2, §22.5.3) take the macro away, and what the
/// source defines after that counts as in a run without the command line's.
#[test]
fn an_undefined_macro_no_longer_holds_its_value() {
    for before in [
        "`undef X\n`define X 2",
        "`undef X\n`define X 3\n`define X 2",
        "`undefineall\n`define X 2",
    ] {
        assert_eq!(
            one("undef", &["-DX=1"], before),
            ("2".to_string(), vec![]),
            "{before}"
        );
    }
}

/// A macro with arguments is another text, even with the same body.
#[test]
fn a_define_with_arguments_is_reported_and_has_no_effect() {
    let (value, warnings) = one("arguments", &["-DX=1"], "`define X(a, b=2) 1");
    assert_eq!(value, "1");
    assert_eq!(
        warnings,
        [
            "top.sv:1:1: warning: '`define X(a, b=2) 1' has no effect: the command line defines 'X 1'"
        ]
    );
}

/// Of two values on the command line the last one counts.
#[test]
fn the_last_value_of_the_command_line_counts() {
    assert_eq!(
        one("twice", &["-DX=1", "-DX=2"], ""),
        ("2".to_string(), vec![])
    );
    let (value, warnings) = one("twice", &["-DX=1", "-DX=2"], "`define X 1");
    assert_eq!(value, "2");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].ends_with("the command line defines 'X 2'"),
        "{warnings:?}"
    );
}

/// A header read three times, by two files, is reported once, at its own line.
#[test]
fn a_define_in_a_header_is_reported_once() {
    let top = "`include \"defs.svh\"\n`include \"defs.svh\"\nmodule top;\n  localparam int P = `X;\nendmodule\n";
    let other = "`include \"defs.svh\"\nmodule other;\nendmodule\n";
    let files = [
        ("top.sv", top),
        ("other.sv", other),
        ("defs.svh", "// widths\n`define X 2\n"),
    ];
    let (value, warnings) = parse("header", &["-DX=1"], &files, 2);
    assert_eq!(value, "1");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("defs.svh:2:1: warning: '`define X 2'"),
        "{warnings:?}"
    );
}
