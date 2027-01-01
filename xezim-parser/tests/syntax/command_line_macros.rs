//! silimate: §22.5: a macro given to the parser keeps its value over a `` `define ``
//! in the source. The standard rules only on macros the source defines, and simulators differ here.

use sv_parser::parse_with_options;

/// The value that `P` has after `before`, with the macros `defines` given.
fn value(defines: &[(&str, &str)], before: &str) -> String {
    let text = format!("{before}\nmodule top;\n  localparam int P = `X;\nendmodule\n");
    let parsed = parse_with_options(&text, &[], defines);
    assert!(parsed.errors.is_empty(), "{before}: {:?}", parsed.errors);
    parsed
        .source_text
        .split_once("P = ")
        .and_then(|(_, rest)| rest.split_once(';'))
        .map(|(value, _)| value.trim().to_string())
        .unwrap_or_else(|| panic!("no value of P in {}", parsed.source_text))
}

#[test]
fn a_define_in_the_source_has_no_effect() {
    for before in [
        "\n`define X 2 // two",
        "`define   X   1   // one",
        "`ifndef X\n`define X 2\n`endif",
        "`define X(a, b=2) 1",
    ] {
        assert_eq!(value(&[("X", "1")], before), "1", "{before}");
    }
}

/// §22.5.2: what the source defines after `` `undef `` counts.
#[test]
fn an_undefined_macro_no_longer_holds_its_value() {
    for before in [
        "`undef X\n`define X 2",
        "`undef X\n`define X 3\n`define X 2",
    ] {
        assert_eq!(value(&[("X", "1")], before), "2", "{before}");
    }
}

/// §22.5.3: `` `undefineall `` takes away the macros of the source only.
#[test]
fn undefineall_keeps_a_macro_of_the_command_line() {
    assert_eq!(value(&[("X", "1")], "`undefineall\n`define X 2"), "1");
}

/// Of two values given the last one counts.
#[test]
fn the_last_value_of_the_command_line_counts() {
    for before in ["", "`define X 1"] {
        assert_eq!(value(&[("X", "1"), ("X", "2")], before), "2", "{before}");
    }
}
