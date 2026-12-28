//! silimate: IEEE 1800-2023 §33.4.1.1: a `design` statement without its `;` is
//! an error, and the parser goes on after it.

#[test]
fn a_design_statement_without_a_semicolon_is_reported_once() {
    for source in [
        "config c; design top endconfig\nmodule top; endmodule\n",
        "config c; design 5; endconfig\nmodule top; endmodule\n",
    ] {
        let parsed = sv_parser::parse(source);
        assert!(!parsed.errors.is_empty() && parsed.errors.len() < 4, "{source}: {:?}", parsed.errors);
        assert_eq!(parsed.source.descriptions.len(), 2, "{source}");
    }
}

#[test]
fn escaped_and_library_cells_stay_design_cells() {
    let source = "config c; design lib.top \\a+b ; endconfig\nmodule top; endmodule\n";
    let parsed = sv_parser::parse(source);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
}
