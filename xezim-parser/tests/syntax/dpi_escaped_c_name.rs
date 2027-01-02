//! IEEE 1800-2023 §35.4: a C name that is a SystemVerilog keyword is written
//! as an escaped identifier, and links without the backslash and the blank.

use sv_parser::ast::Description;
use sv_parser::ast::decl::ModuleItem;
use sv_parser::parse;

/// §35.4, §5.6.1: the backslash and the blank aren't part of the name.
#[test]
fn an_escaped_c_name_links_without_its_backslash() {
    let r = parse(
        r#"
module m;
  import "DPI-C" \rand = function int f();
  import "DPI-C" pure \time = function int g();
  import "DPI-C" context \wait = task t();
  import "DPI-C" plain = function int h();
  export "DPI-C" \bit = function e;
endmodule
"#,
    );
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let Some(Description::Module(m)) = r.source.descriptions.first() else {
        panic!("no module");
    };
    let names: Vec<_> = m
        .items
        .iter()
        .filter_map(|i| match i {
            ModuleItem::DPIImport(d) => d.c_name.as_deref(),
            ModuleItem::DPIExport(d) => d.c_name.as_deref(),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["rand", "time", "wait", "plain", "bit"]);
}

/// Without the backslash it is the keyword, which no name can be (§5.6.2).
#[test]
fn a_keyword_as_c_name_stays_an_error() {
    let r = parse("module m; import \"DPI-C\" rand = function int f(); endmodule");
    assert!(!r.errors.is_empty());
}
