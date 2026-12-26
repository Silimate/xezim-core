//! IEEE 1800-2023 §26.3: an import makes a package item visible; it declares
//! no second one. `import p::drv;` and `import p::*;` leave `drv` and `p::drv`
//! one class, so the out-of-block bodies (§8.24) reach both names.

use std::sync::Arc;
use xezim_core::{ElaboratedModule, ast::decl::ClassMethodKind};

const PKG: &str = "package p;
  class drv; int n; extern function new(); extern function int id(); extern task run(); endclass
  function drv::new(); n = 7; endfunction
  function int drv::id(); return n; endfunction
  task drv::run(); n = 8; endtask
endpackage
";

fn elaborate(rest: &str) -> ElaboratedModule {
    xezim_core::parse_and_elaborate_multi(
        &[format!("{PKG}{rest}")],
        Some("top"),
        &[],
        &["top.sv".to_string()],
        &[],
    )
    .expect("elaborate")
    .1
}

fn assert_one_linked_class(elab: &ElaboratedModule, what: &str) {
    let qualified = &elab.classes["p::drv"];
    if let Some(bare) = elab.classes.get("drv") {
        assert!(
            Arc::ptr_eq(bare, qualified),
            "{what}: `drv` is a second class"
        );
    }
    for (name, m) in qualified.methods.iter() {
        assert!(
            !matches!(m.kind, ClassMethodKind::Extern(_)),
            "{what}: p::drv::{name} has no body"
        );
    }
}

#[test]
fn an_import_by_name_declares_no_second_class() {
    for (what, src) in [
        ("top", "module top; import p::drv; drv h; endmodule"),
        (
            "child",
            "module b; import p::drv; drv h; endmodule\nmodule top; b i(); endmodule",
        ),
        (
            "header",
            "module b import p::drv; (); drv h; endmodule\nmodule top; b i(); endmodule",
        ),
        (
            "interface",
            "interface b; import p::drv; drv h; endinterface\nmodule top; b i(); endmodule",
        ),
        (
            "two instances",
            "module b; import p::drv; drv h; endmodule\nmodule top; b i(); b j(); endmodule",
        ),
        (
            "with a wildcard",
            "module b; import p::*; import p::drv; drv h; endmodule\nmodule top; b i(); endmodule",
        ),
        (
            "wildcard",
            "module b; import p::*; drv h; endmodule\nmodule top; b i(); endmodule",
        ),
        (
            "unit",
            "import p::drv;\nmodule b; drv h; endmodule\nmodule top; b i(); endmodule",
        ),
        (
            "generate block",
            "module top; if (1) begin : g import p::drv; drv h; end endmodule",
        ),
    ] {
        assert_one_linked_class(&elaborate(src), what);
    }
}
