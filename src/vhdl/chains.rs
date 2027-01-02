//! The work for a chain of operators or nested calls, counted: how often the
//! analysis asks for the possible types of an expression and the lowering for
//! its form, its bounds or a copy of a function. A time would depend on the
//! machine.

use std::cell::Cell;

use super::{VhdlStd, cst, sema};

thread_local! {
    static WORK: Cell<usize> = const { Cell::new(0) };
}

/// Called by the functions that are counted.
pub(super) fn count() {
    WORK.with(|w| w.set(w.get() + 1));
}

/// The work for a design that reports the length of `expr`.
fn work(expr: &str) -> usize {
    let src = format!(
        r#"
library ieee;
use ieee.std_logic_1164.all;
use ieee.numeric_std.all;
entity t is end;
architecture a of t is
  signal v : std_ulogic_vector(63 downto 0);
  signal k : integer := 3;
  function p(x : std_ulogic_vector; n : integer) return std_ulogic_vector is
    variable y : std_ulogic_vector(x'length - 1 downto 0) := x;
  begin
    return y(n - 1 downto 0);
  end;
  function t(x : std_ulogic_vector; n : integer) return std_ulogic_vector is
    variable r : std_ulogic_vector(n - 1 downto 0);
  begin
    r := x(n - 1 downto 0);
    return r;
  end;
  function len(x : std_ulogic_vector) return integer is
  begin
    return x'length;
  end;
begin
  process begin
    report integer'image(len({expr}));
    wait;
  end process;
end;
"#
    );
    WORK.with(|w| w.set(0));
    let file = cst::SourceFile::new("t.vhd".into(), src.into_bytes());
    let parsed = cst::parse_std(file, VhdlStd::V2008);
    assert!(parsed.errors.is_empty(), "{expr}");
    let units = vec![("work".into(), parsed)];
    let analysed = sema::analyze(units, None, &sema::Mixed::default(), VhdlStd::V2008)
        .unwrap_or_else(|e| panic!("{expr}: {e:?}"));
    // An expression that isn't lowered would count too little.
    if let Err(e) = super::lower::lower(&analysed, &[], Default::default()) {
        panic!("{expr}: {e:?}");
    }
    WORK.with(Cell::get)
}

/// Twice the operands or calls take about four times the work at most: five,
/// as the part that only grows with the length is below zero for some.
fn at_most_quadratic(what: &str, expr: impl Fn(usize) -> String) {
    let none = work("v");
    let mut last = work(&expr(8)) - none;
    // In this order: where the work doubles with each operand, 16 fail at
    // once and 32 would not end.
    for n in [16, 32] {
        let now = work(&expr(n)) - none;
        assert!(
            now <= 5 * last,
            "{what}: {last} for {}, {now} for {n}",
            n / 2
        );
        last = now;
    }
}

/// `n` operands with `op` between them, without parentheses.
fn chain(op: &str, n: usize, operand: impl Fn(usize) -> String) -> String {
    (0..n).map(operand).collect::<Vec<_>>().join(op)
}

/// §9.2.1, §9.2.2: a sequence of one logical operator associates to the left,
/// so each operand is one level of nesting. The bounds of the result are those
/// of the left operand.
#[test]
fn logical_operator_chain() {
    at_most_quadratic("slices", |n| {
        chain(" xor ", n, |i| format!("v({} downto {})", i + 8, i))
    });
    at_most_quadratic("calls", |n| chain(" xor ", n, |_| "p(v, 9)".into()));
}

/// §9.2.1, §9.2.5: the same for the adding operators of numeric_std.
#[test]
fn adding_operator_chain() {
    at_most_quadratic("+", |n| {
        let sum = chain(" + ", n, |i| format!("unsigned(v({} downto {}))", i + 8, i));
        format!("std_ulogic_vector({sum})")
    });
}

/// §9.2.5: the length of a concatenation is the sum of those of its operands,
/// here nested on the right, with a length known only at run time innermost.
#[test]
fn nested_concatenation() {
    at_most_quadratic("&", |n| {
        let left = "(v(1 downto 0) & ".repeat(n);
        format!("{left}v(k downto 0){}", ")".repeat(n))
    });
}

/// §9.2.2 with §9.3.4: an operator in the argument of a call, n levels deep.
#[test]
fn operators_in_nested_calls() {
    at_most_quadratic("p(.. xor ..)", |n| {
        (0..n).fold("v".into(), |e, i| {
            let w = 63 - i;
            format!("p(({e} xor p(v, {})), {w})", w + 1)
        })
    });
}

/// §9.3.4, §12.5: a call as the argument of a call. The possible types of
/// the inner one decide which function the outer one is.
#[test]
fn nested_calls() {
    for f in ["p", "t"] {
        at_most_quadratic(f, |n| {
            (0..n).fold("v".into(), |e, i| format!("{f}({e}, {})", 63 - i))
        });
    }
}
