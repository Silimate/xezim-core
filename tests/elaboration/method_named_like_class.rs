//! §8.7, §8.23, §23.9: a call names a subroutine and the prefix of `::` a type,
//! also where a class has a method of its own name.

use xezim_core::ast::{
    decl::ClassMethodKind,
    expr::{ExprKind, Expression},
    stmt::StatementKind,
    types::DataType,
};
use xezim_core::ElaboratedModule;

fn elaborate(source: &str) -> ElaboratedModule {
    xezim_core::parse_and_elaborate_multi(
        &[source.to_string()],
        Some("top"),
        &[],
        &["top.sv".to_string()],
        &[],
    )
    .expect("elaborate")
    .1
}

fn name(e: &Expression) -> String {
    match &e.kind {
        ExprKind::Ident(h) => {
            let path: Vec<_> = h.path.iter().map(|s| s.name.name.as_str()).collect();
            path.join("/")
        }
        ExprKind::MemberAccess(m) => format!("{}/{}", name(&m.expr), m.member.name),
        other => panic!("not a name: {other:?}"),
    }
}

/// The callees and the types of the variables in the body of `class::run`.
fn body_names(elab: &ElaboratedModule, class: &str) -> Vec<String> {
    let ClassMethodKind::Task(t) = &elab.classes[class].methods["run"].kind else {
        panic!("{class}::run is not a task");
    };
    let named = t.items.iter().map(|s| match &s.kind {
        StatementKind::Expr(e) => match &e.kind {
            ExprKind::Call(c) => name(&c.func),
            _ => name(e),
        },
        StatementKind::VarDecl { data_type: DataType::TypeReference { name, .. }, .. } => {
            format!("type {}", name.name.name)
        }
        other => panic!("unexpected statement: {other:?}"),
    });
    named.collect()
}

#[test]
fn a_callee_in_an_instance_is_the_method_and_a_type_the_class() {
    let elab = elaborate(
        "module sub;\n\
           class mon;\n\
             task mon(); endtask\n\
             task run(); mon x; mon(); mon::mon(); endtask\n\
           endclass\n\
           class der extends mon; task run(); mon(); endtask endclass\n\
         endmodule\n\
         module top; sub u(); sub v(); endmodule",
    );
    for i in ["u", "v"] {
        let class = format!("{i}.mon");
        let want = [format!("type {class}"), "mon".into(), format!("{class}/mon")];
        assert_eq!(body_names(&elab, &class), want);
        assert_eq!(body_names(&elab, &format!("{i}.der")), ["mon"]);
    }
}

#[test]
fn a_scope_prefix_is_the_class_of_the_own_package() {
    let elab = elaborate(
        "package q; class acc; endclass endpackage\n\
         package p; class acc;\n\
           static function void acc(); endfunction\n\
           static function void show(); endfunction\n\
           task run(); acc(); acc::show(); endtask\n\
         endclass endpackage\n\
         module top; p::acc o; q::acc r; endmodule",
    );
    assert_eq!(body_names(&elab, "p::acc"), ["acc", "p::acc/show"]);
}
