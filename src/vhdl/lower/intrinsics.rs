//! Native fast paths for the hot subprograms of the IEEE packages on packed
//! values. The IEEE bodies compute bit by bit through tables (which the
//! simulator's compiled tier declines); on operands made only of '0' and
//! '1' the result is plain binary arithmetic, so a wrapper computes it
//! natively and calls the specialised body for anything else (a truncation,
//! whose warning and result stay those of the IEEE source). numeric_bit
//! values have no metavalues, so their arithmetic is native. Shifts, RESIZE,
//! TO_HSTRING and the reductions are native for every element value.
//!
//! A std_ulogic element is its position (`U X 0 1 Z W L H -` = 0..8) in 4
//! bits. 'L' and 'H' are '0' and '1' with bit 2 set; clearing it is TO_01.
//! A vector is "clean" when every nibble is then 2 or 3, and the binary
//! value is bit 0 of each nibble (`compress`), put back by `spread`. A
//! relational operator whose operand still has a metavalue returns the
//! IEEE result here (false, or true for `/=`) and reports the same warning.
//! The specialised body does that with an interpreted TO_01 loop, which is
//! about a millisecond for an 8-bit compare.

use std::cmp::Ordering;
use std::fmt::Write as _;

use super::{Lw, Repr};
use crate::vhdl::sema::hir::*;

/// What a parameter or result type is, for the intrinsics.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cls {
    /// std_ulogic.
    Ul,
    /// A one-dimensional array of std_ulogic.
    UlVec,
    /// numeric_std UNSIGNED / SIGNED.
    U,
    S,
    /// numeric_bit UNSIGNED / SIGNED (bit elements).
    BitU,
    BitS,
    /// INTEGER and its subtypes.
    Int,
    Other,
}

/// A W-bit hex literal with nibble `nib` repeated n times.
fn nib_pat(n: i64, nib: char) -> String {
    format!(
        "{}'h{}",
        4 * n,
        std::iter::repeat_n(nib, n as usize).collect::<String>()
    )
}

/// The packed operand with the strength bit of every nibble cleared, so
/// 'L'/'H' compare as '0'/'1' the way `TO_01` does.
fn strength_stripped(name: &str, n: i64) -> String {
    format!("({} & ~{})", name, nib_pat(n, '4'))
}

/// `assert` line of the "metavalue detected" report in `numeric_std-body`,
/// for the six overloads of one relational operator: unsigned/unsigned,
/// signed/signed, natural/unsigned, integer/signed, unsigned/natural,
/// signed/integer. The report text is the line after.
fn rel_meta_line(name: &str, c0: Cls, c1: Cls) -> i32 {
    let is_vec = |c: Cls| matches!(c, Cls::U | Cls::S);
    let signed = matches!(c0, Cls::S) || matches!(c1, Cls::S);
    let idx = match (is_vec(c0), is_vec(c1), signed) {
        (true, true, false) => 0,
        (true, true, true) => 1,
        (false, true, false) => 2,
        (false, true, true) => 3,
        (true, false, false) => 4,
        _ => 5,
    };
    const LINES: &[(&str, [i32; 6])] = &[
        (">", [1168, 1195, 1217, 1241, 1265, 1289]),
        ("<", [1320, 1347, 1369, 1393, 1417, 1441]),
        ("<=", [1472, 1499, 1521, 1545, 1569, 1593]),
        (">=", [1624, 1651, 1673, 1697, 1721, 1745]),
        ("=", [1776, 1803, 1825, 1849, 1873, 1897]),
        ("/=", [1928, 1955, 1977, 2001, 2025, 2049]),
    ];
    LINES
        .iter()
        .find(|(op, _)| *op == name)
        .map(|(_, lines)| lines[idx])
        .unwrap_or(1873)
}

/// Relational result when `TO_01` of an operand is all 'X': false, except
/// `/=`, which is true. The warning goes through `vh_meta_rel`, the same
/// kind of call as the IEEE-body fallback, so this wrapper does not itself
/// call `vh_report`.
fn meta_relation(name: &str, cls: &[Cls], weak: &[(&str, i64)]) -> String {
    if weak.is_empty() || cls.len() < 2 {
        return String::new();
    }
    let guard = weak
        .iter()
        .map(|(nm, n)| format!("!{}", Lw::clean(*n, &strength_stripped(nm, *n))))
        .collect::<Vec<_>>()
        .join(" || ");
    let (ret, word) = if name == "/=" {
        ("1", "TRUE")
    } else {
        ("0", "FALSE")
    };
    let line = rel_meta_line(name, cls[0], cls[1]);
    format!(
        "    if ({guard}) return vh_meta_rel({line}, \"NUMERIC_STD.\\\"{name}\\\": metavalue detected, returning {word}\", {ret});\n"
    )
}

/// A W-bit literal: within each period of `period` bits the low `keep` bits.
fn period_mask(w: i64, period: i64, keep: i64) -> String {
    let mut bits = vec![false; w as usize];
    for (i, b) in bits.iter_mut().enumerate() {
        *b = (i as i64 % period) < keep;
    }
    // Hex digits from the top.
    let mut hex = String::new();
    let mut i = w;
    while i > 0 {
        let mut d = 0;
        for k in (0..4).rev() {
            let p = i - 4 + k;
            d = d * 2 + (p >= 0 && bits[p as usize]) as u32;
        }
        hex.push(std::char::from_digit(d, 16).unwrap());
        i -= 4;
    }
    format!("{}'h{}", w, hex)
}

impl<'a> Lw<'a> {
    fn cls(&self, t: TypeId) -> Cls {
        let b = self.base(t);
        if Some(b) == self.d.std.std_ulogic {
            return Cls::Ul;
        }
        if self.d.is_integer(b) {
            return Cls::Int;
        }
        let name = self.d.types[b].name.to_ascii_lowercase();
        let elem = self.d.element_subtype(b).map(|e| self.base(e));
        let ul_elem = elem.is_some() && elem == self.d.std.std_ulogic;
        let bit_elem = elem == Some(self.d.std.bit);
        match name.as_str() {
            "unresolved_unsigned" | "unsigned" if ul_elem => Cls::U,
            "unresolved_signed" | "signed" if ul_elem => Cls::S,
            "unsigned" if bit_elem => Cls::BitU,
            "signed" if bit_elem => Cls::BitS,
            _ if ul_elem && self.ndims(b) == 1 => Cls::UlVec,
            _ => Cls::Other,
        }
    }

    /// `v` (W = 4n bits) has only '0' and '1' elements.
    fn clean(n: i64, v: &str) -> String {
        format!("(({} & {}) == {})", v, nib_pat(n, 'e'), nib_pat(n, '2'))
    }

    /// Convert a packed STD_LOGIC_VECTOR to SV logic at a port boundary.
    /// Preserve X/Z and weak levels through the scalar conversion when needed.
    pub(super) fn to_logic_fn(&mut self, n: i64) -> String {
        let name = format!("vh_to_logic_{n}");
        if self.pk_fns.insert(name.clone()) {
            let clean = Self::clean(n, "v");
            let compress = self.cmp_fn(n);
            let _ = writeln!(
                self.type_defs,
                "  function automatic logic [{last}:0] {name}(bit [{hi}:0] v);\n    logic [{last}:0] result;\n    if ({clean}) return {compress}(v);\n    for (int i = 0; i < {n}; i++) result[i] = vh_u2l(v[4*i +: 4]);\n    return result;\n  endfunction",
                last = n - 1,
                hi = 4 * n - 1,
            );
        }
        name
    }

    /// The compression of the value bits of a clean n-element vector into
    /// n bits (and the inverse): log steps of shift-or-mask.
    fn cmp_fn(&mut self, n: i64) -> String {
        let f = format!("vh_cmp4_{}", n);
        if self.pk_fns.insert(f.clone()) {
            let w = 4 * n;
            let mut body = format!("    x = v & {};\n", period_mask(w, 4, 1));
            let (mut p, mut k) = (4i64, 1i64);
            while p < w {
                let s = 3 * k;
                p *= 2;
                k *= 2;
                let _ = writeln!(
                    body,
                    "    x = (x | (x >> {})) & {};",
                    s,
                    period_mask(w, p, k)
                );
            }
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{nh}:0] {f}(bit [{wh}:0] v);\n    bit [{wh}:0] x;\n{body}    return x;\n  endfunction\n",
                nh = n - 1,
                f = f,
                wh = w - 1,
                body = body
            );
        }
        f
    }

    pub(super) fn spr_fn(&mut self, n: i64) -> String {
        let f = format!("vh_spr4_{}", n);
        if self.pk_fns.insert(f.clone()) {
            let w = 4 * n;
            // The masks of the compression, top level first.
            let mut levels = vec![(4i64, 1i64, 0i64)];
            let (mut p, mut k) = (4i64, 1i64);
            while p < w {
                let s = 3 * k;
                p *= 2;
                k *= 2;
                levels.push((p, k, s));
            }
            let mut body = String::from("    x = v;\n");
            for j in (1..levels.len()).rev() {
                let (pp, kk, _) = levels[j - 1];
                let s = levels[j].2;
                let _ = writeln!(
                    body,
                    "    x = (x | (x << {})) & {};",
                    s,
                    period_mask(w, pp, kk)
                );
            }
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{wh}:0] {f}(bit [{nh}:0] v);\n    bit [{wh}:0] x;\n{body}    return x | {two};\n  endfunction\n",
                wh = w - 1,
                f = f,
                nh = n - 1,
                body = body,
                two = nib_pat(n, '2')
            );
        }
        f
    }

    /// A native fast path for a call of an IEEE subprogram, when there is
    /// one for its operand types and representations.
    pub(super) fn intrinsic(&mut self, s: SubId, args: &[HExpr], h: &HExpr) -> Option<String> {
        let info = self.d.subprograms[s].clone();
        if info.builtin.is_some() || info.body.is_none() {
            return None;
        }
        let path = info.path.to_ascii_lowercase();
        let (pkg, name) = path.rsplit_once('.')?;
        let name = name.trim_matches('"');
        let pts: Vec<TypeId> = info.params.iter().map(|p| self.d.objects[*p].ty).collect();
        let cls: Vec<Cls> = pts.iter().map(|t| self.cls(*t)).collect();
        match pkg {
            "ieee.std_logic_1164" => self.intrinsic_1164(s, name, &cls, args),
            "ieee.numeric_std" => self.intrinsic_numeric(s, name, &cls, args, h, false),
            "ieee.numeric_bit" => self.intrinsic_numeric(s, name, &cls, args, h, true),
            _ => None,
        }
    }

    fn intrinsic_1164(
        &mut self,
        s: SubId,
        name: &str,
        cls: &[Cls],
        args: &[HExpr],
    ) -> Option<String> {
        let logical = matches!(name, "and" | "or" | "xor" | "nand" | "nor" | "xnor");
        match cls {
            [Cls::Ul, Cls::Ul] if logical => {
                let (x, y) = (self.ex(&args[0]), self.ex(&args[1]));
                Some(match name {
                    "and" => format!("vh_ul_and({}, {})", x, y),
                    "or" => format!("vh_ul_or({}, {})", x, y),
                    "xor" => format!("vh_ul_xor({}, {})", x, y),
                    "nand" => format!("vh_ul_not(vh_ul_and({}, {}))", x, y),
                    "nor" => format!("vh_ul_not(vh_ul_or({}, {}))", x, y),
                    _ => format!("vh_ul_not(vh_ul_xor({}, {}))", x, y),
                })
            }
            [Cls::Ul] if matches!(name, "rising_edge" | "falling_edge") => {
                let signal = self.whole_sig(&args[0])?;
                self.mark_clocked();
                // TO_X01 maps L/H to 0/1. Clearing the strength bit
                // pairs precisely encodings 2/6 and 3/7 respectively.
                let (before, after) = if name == "rising_edge" { (2, 3) } else { (3, 2) };
                Some(format!(
                    "(vh_s{signal}_ev && ((vh_s{signal}_last & 8'hfb) == {before}) && ((vh_s{signal} & 8'hfb) == {after}))"
                ))
            }
            [Cls::Ul] if name == "not" => {
                let x = self.ex(&args[0]);
                Some(format!("vh_ul_not({})", x))
            }
            [Cls::Ul] if name == "to_x01" => {
                let x = self.ex(&args[0]);
                Some(format!("vh_ul_x01({})", x))
            }
            [Cls::UlVec, Cls::UlVec] if logical => {
                let (Repr::Pk(4, n), Repr::Pk(4, n2)) =
                    (self.erepr(&args[0]), self.erepr(&args[1]))
                else {
                    return None;
                };
                if n != n2 {
                    return None;
                }
                let k = self.try_specialise(s, args)?;
                let fb = self.pspecs[k].name.clone();
                let f = format!("vh_in_s{}", k);
                if self.pk_fns.insert(f.clone()) {
                    let (one, two) = (nib_pat(n, '1'), nib_pat(n, '2'));
                    let fast = match name {
                        "and" => "(a & b)".to_string(),
                        "or" => "(a | b)".to_string(),
                        "xor" => format!("((a ^ b) | {})", two),
                        "nand" => format!("((a & b) ^ {})", one),
                        "nor" => format!("((a | b) ^ {})", one),
                        _ => format!("(((a ^ b) | {}) ^ {})", two, one),
                    };
                    let _ = write!(
                        self.type_defs,
                        "  function automatic bit [{wh}:0] {f}(bit [{wh}:0] a, bit [{wh}:0] b);\n    if ({ca} && {cb}) return {fast};\n    return {fb}(a, b);\n  endfunction\n",
                        wh = 4 * n - 1,
                        f = f,
                        ca = Self::clean(n, "a"),
                        cb = Self::clean(n, "b"),
                        fast = fast,
                        fb = fb
                    );
                }
                let r = Repr::Pk(4, n);
                let (x, y) = (self.ex_as(&args[0], &r), self.ex_as(&args[1], &r));
                Some(format!("{}({}, {})", f, x, y))
            }
            [Cls::UlVec] if logical => self.reduction(name, &args[0]),
            [Cls::UlVec] if name == "to_hstring" => {
                let Repr::Pk(4, n) = self.erepr(&args[0]) else {
                    return None;
                };
                let f = self.hex_fn(n);
                let x = self.ex(&args[0]);
                Some(format!("vh_str({}({}))", f, x))
            }
            [Cls::UlVec] if name == "not" => {
                let Repr::Pk(4, n) = self.erepr(&args[0]) else {
                    return None;
                };
                let k = self.try_specialise(s, args)?;
                let fb = self.pspecs[k].name.clone();
                let f = format!("vh_in_s{}", k);
                if self.pk_fns.insert(f.clone()) {
                    let _ = write!(
                        self.type_defs,
                        "  function automatic bit [{wh}:0] {f}(bit [{wh}:0] a);\n    if ({ca}) return a ^ {one};\n    return {fb}(a);\n  endfunction\n",
                        wh = 4 * n - 1,
                        f = f,
                        ca = Self::clean(n, "a"),
                        one = nib_pat(n, '1'),
                        fb = fb
                    );
                }
                let x = self.ex_as(&args[0], &Repr::Pk(4, n));
                Some(format!("{}({})", f, x))
            }
            _ => None,
        }
    }

    /// A reduction operator (§9.2.2, for std_ulogic §16.7) on a packed vector,
    /// or on a slice of one whose length is only known at run time: the
    /// elements outside the slice are then replaced by one that does not
    /// change the result.
    fn reduction(&mut self, name: &str, a: &HExpr) -> Option<String> {
        let (op, inv) = match name {
            "nand" => ("and", true),
            "nor" => ("or", true),
            "xnor" => ("xor", true),
            _ => (name, false),
        };
        let (n, x) = if let Repr::Pk(4, n) = self.erepr(a) {
            (n, self.ex(a))
        } else {
            let HExprKind::Slice(b, r) = &a.kind else {
                return None;
            };
            let Repr::Pk(4, n) = self.erepr(b) else {
                return None;
            };
            // Left to the package: an attribute's range, a slice of a slice
            // at a run-time offset, and a slice with static bounds that isn't
            // packed (a null slice).
            if r.of_obj.is_some() || self.is_moving(b) || self.range_bounds(r).is_some() {
                return None;
            }
            let bb = self.shape(b).filter(|bb| bb.1 == r.dir)?;
            let (left, right, _) = self.range_parts(r);
            let (bl, br, bdn) = self.bounds_sv(bb);
            let (f, l, _) = self.file_line(&a.loc);
            let win = self.window_fn(n, if op == "and" { '3' } else { '2' });
            let v = self.ex(b);
            let file = super::sv_string(&f);
            (
                n,
                format!("{win}({v}, {left}, {right}, {bl}, {br}, {bdn}, {file}, {l})"),
            )
        };
        let f = format!("vh_red_{}{}", op, n);
        if self.pk_fns.insert(f.clone()) {
            // '1'/'H' are the codes with bits 0 and 1, '0'/'L' those with bit
            // 1 only; 'U' is 0, and gives 'U' where nothing decides.
            let (one, two) = (nib_pat(n, '1'), nib_pat(n, '2'));
            let fast = match op {
                "or" => format!(
                    "    if ((v & (v >> 1) & {one}) != 0) return 3;\n    if ((v & {two}) == {two}) return 2;\n"
                ),
                "and" => format!(
                    "    if ((~v & (v >> 1) & {one}) != 0) return 2;\n    if ((v & {two}) == {two}) return 3;\n"
                ),
                _ => format!("    if ((v & {two}) == {two}) return (^(v & {one})) ? 3 : 2;\n"),
            };
            let _ = write!(
                self.type_defs,
                "  function automatic byte unsigned {f}(bit [{hi}:0] v);\n{fast}    if (((v | (v >> 1) | (v >> 2) | (v >> 3)) & {one}) != {one}) return 0;\n    return 1;\n  endfunction\n",
                hi = 4 * n - 1,
            );
        }
        let v = format!("{}({})", f, x);
        Some(if inv { format!("vh_ul_not({})", v) } else { v })
    }

    /// The function giving slice `left..right` of an `n`-element vector with
    /// bounds `l..r` at the right end, the other elements `fill`; its checks
    /// are those of the struct's `_slice` (§8.5).
    fn window_fn(&mut self, n: i64, fill: char) -> String {
        let f = format!("vh_win{}_{}", fill, n);
        if self.pk_fns.insert(f.clone()) {
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{hi}:0] {f}(bit [{hi}:0] v, longint left, longint right, longint l, longint r, bit dn, string file, int line);\n    bit [{hi}:0] m;\n    longint len, off;\n    len = dn ? left - right + 1 : right - left + 1;\n    if (len <= 0) return {pat};\n    off = vh_ixs(left, right, l, r, dn, file, line);\n    if (len >= {n}) return v;\n    m = 0;\n    m = (~m) << (4 * len);\n    return ((v >> (4 * ({n} - off - len))) & ~m) | (m & {pat});\n  endfunction\n",
                hi = 4 * n - 1,
                pat = nib_pat(n, fill),
            );
        }
        f
    }

    /// The function giving TO_HSTRING (§16.7) of an `n`-element vector: a digit for
    /// four values '0'/'1' (or 'L'/'H'), 'Z' for four 'Z', else 'X'; padded
    /// on the left with '0', or with 'Z' when the left element is one.
    fn hex_fn(&mut self, n: i64) -> String {
        let f = format!("vh_hex{}", n);
        if self.pk_fns.insert(f.clone()) {
            let d = (n + 3) / 4;
            let pad = 4 * d - n;
            // Filled up on the left to whole digits.
            let fill = if pad > 0 {
                format!(
                    "{{(v[{hi}:{lo}] == 4) ? {z} : {o}, v}}",
                    hi = 4 * n - 1,
                    lo = 4 * n - 4,
                    z = nib_pat(pad, '4'),
                    o = nib_pat(pad, '2')
                )
            } else {
                "v".to_string()
            };
            let _ = write!(
                self.type_defs,
                "  function automatic string {f}(bit [{hi}:0] v);\n    bit [{ph}:0] p;\n    bit [{rh}:0] r;\n    bit [15:0] q;\n    int x;\n    p = {fill};\n    for (int k = 0; k < {d}; k++) begin\n      q = p[16 * k +: 16];\n      if ((q & 16'haaaa) == 16'h2222) begin\n        x = {{q[12], q[8], q[4], q[0]}};\n        r[8 * k +: 8] = x < 10 ? 48 + x : 55 + x;\n      end else r[8 * k +: 8] = q == 16'h4444 ? 90 : 88;\n    end\n    return string'(r);\n  endfunction\n",
                hi = 4 * n - 1,
                ph = 16 * d - 1,
                rh = 8 * d - 1,
            );
        }
        f
    }

    /// numeric_std (`bit_elem` false) and numeric_bit (`true`): `+`, `-`,
    /// `*`, the relational operators, the shifts, RESIZE, TO_INTEGER,
    /// TO_UNSIGNED and TO_SIGNED; TO_HSTRING of UNSIGNED.
    fn intrinsic_numeric(
        &mut self,
        s: SubId,
        name: &str,
        cls: &[Cls],
        args: &[HExpr],
        h: &HExpr,
        bit_elem: bool,
    ) -> Option<String> {
        let w: u32 = if bit_elem { 1 } else { 4 };
        let is_vec = |c: Cls| {
            if bit_elem {
                matches!(c, Cls::BitU | Cls::BitS)
            } else {
                matches!(c, Cls::U | Cls::S)
            }
        };
        let signed = |c: Cls| matches!(c, Cls::S | Cls::BitS);
        let rel = matches!(name, "=" | "/=" | "<" | "<=" | ">" | ">=");
        let arith = matches!(name, "+" | "-" | "*");
        let shift = matches!(name, "shift_left" | "shift_right");
        // These only move elements: the operand's value is not wanted.
        let moves = shift || name == "resize";
        if name == "to_hstring" && cls == [Cls::U] {
            // TO_HSTRING(STD_ULOGIC_VECTOR(value)).
            return self.intrinsic_1164(s, name, &[Cls::UlVec], args);
        }
        if !(arith
            || rel
            || shift
            || matches!(name, "resize" | "to_integer" | "to_unsigned" | "to_signed"))
            || args.len() > 2
            || args.len() != cls.len()
        {
            return None;
        }
        // The packed lengths of the array operands.
        let mut ns = Vec::new();
        for (c, a) in cls.iter().zip(args) {
            if is_vec(*c) {
                match self.erepr(a) {
                    Repr::Pk(ww, n) if ww == w => ns.push(Some(n)),
                    _ => return None,
                }
            } else {
                ns.push(None);
            }
        }
        let k = self.try_specialise(s, args)?;
        let fb = self.pspecs[k].name.clone();
        let f = format!("vh_in_s{}", k);
        let sv_op = match name {
            "=" => "==",
            "/=" => "!=",
            o => o,
        };
        // The value of operand i (clean vectors as n-bit numbers):
        // declarations at the function's top, the statements computing
        // them inside the fast path.
        let mut decls = String::new();
        let mut decl = String::new();
        let mut val = Vec::new();
        let mut conds = Vec::new();
        let mut formals = Vec::new();
        // std_logic vector formals, so a metavalue can return before the body.
        let mut weak: Vec<(&str, i64)> = Vec::new();
        let names = ["a", "b"];
        // The length operands are taken to: the longest one's, for `*` the
        // sum (an integer has the length of the vector). Signed operands are
        // 64-bit numbers up to 63, else sign-extended vectors.
        let len = |i: usize| ns.get(i).copied().flatten();
        let (n0, n1) = (
            len(0).or(len(1)).unwrap_or(1),
            len(1).or(len(0)).unwrap_or(1),
        );
        let tw = if name == "*" { n0 + n1 } else { n0.max(n1) };
        let wide = (arith || rel) && tw > 63 && cls.iter().any(|c| signed(*c));
        for (i, (c, a)) in cls.iter().zip(args).enumerate() {
            let nm = names[i];
            match ns[i] {
                Some(n) => {
                    formals.push(format!("bit [{}:0] {}", w as i64 * n - 1, nm));
                    if bit_elem {
                        val.push(nm.to_string());
                    } else {
                        let src = strength_stripped(nm, n);
                        weak.push((nm, n));
                        conds.push(Self::clean(n, &src));
                        let cf = self.cmp_fn(n);
                        let _ = writeln!(decls, "    bit [{}:0] x{};", n - 1, nm);
                        val.push(format!("x{}", nm));
                        decl.push_str(&format!("    x{} = {}({});\n", nm, cf, src));
                    }
                    // Over 63 bits: sign-extended to `tw` bits.
                    if signed(*c) && wide {
                        let _ = writeln!(decls, "    bit [{}:0] s{};", tw - 1, nm);
                        let v = &val[i];
                        let _ = if n < tw {
                            writeln!(
                                decl,
                                "    s{nm} = {{{{{k}{{{v}[{m}]}}}}, {v}}};",
                                k = tw - n,
                                m = n - 1
                            )
                        } else {
                            writeln!(decl, "    s{nm} = {v};")
                        };
                        val[i] = format!("s{}", nm);
                    } else if signed(*c) && !moves {
                        // As a 64-bit two's complement number.
                        if n > 63 {
                            return None;
                        }
                        let _ = writeln!(decls, "    longint s{};", nm);
                        let _ = writeln!(
                            decl,
                            "    s{nm} = {v}; if ({v}[{m}]) s{nm} = s{nm} - (64'd1 << {n});",
                            nm = nm,
                            v = val[i],
                            m = n - 1,
                            n = n
                        );
                        val[i] = format!("s{}", nm);
                    }
                    let _ = a;
                }
                None => {
                    formals.push(format!("longint {}", nm));
                    val.push(if wide && tw > 64 {
                        format!("{{{{{}{{{nm}[63]}}}}, {nm}}}", tw - 64)
                    } else {
                        nm.to_string()
                    });
                }
            }
        }
        if wide && rel {
            // Two's complement numbers in the order of unsigned ones.
            for (i, v) in val.iter_mut().enumerate() {
                let _ = writeln!(decls, "    bit [{}:0] o{};", tw - 1, names[i]);
                let _ = writeln!(
                    decl,
                    "    o{nm} = {v}; o{nm}[{m}] = ~o{nm}[{m}];",
                    nm = names[i],
                    m = tw - 1
                );
                *v = format!("o{}", names[i]);
            }
        }
        // `+`, `-` and `*` of an operand with a metavalue: every element 'X'
        // (TO_01 with XMAP 'X'), without a report.
        let mut unknown: Option<String> = None;
        // The integer operand must fit the vector's length (TO_UNSIGNED /
        // TO_SIGNED warn and truncate otherwise).
        let fits = |n: i64, sg: bool, k: &str| -> String {
            if sg {
                if n >= 64 {
                    "1".to_string()
                } else {
                    format!(
                        "({k} >= -(64'sd1 << {m}) && {k} < (64'sd1 << {m}))",
                        k = k,
                        m = n - 1
                    )
                }
            } else if n >= 63 {
                format!("({} >= 0)", k)
            } else {
                format!("({k} >= 0 && {k} < (64'sd1 << {n}))", k = k, n = n)
            }
        };
        let ret_pk = |lw: &mut Self| -> Option<(i64, String)> {
            match lw.pspecs[k].ret.clone() {
                Some(Repr::Pk(ww, n)) if ww == w => {
                    Some((n, format!("bit [{}:0]", w as i64 * n - 1)))
                }
                _ => None,
            }
        };
        let body: String;
        let ret_sv: String;
        match (name, cls) {
            // Vector with vector.
            (_, [c0, c1]) if (arith || rel) && is_vec(*c0) && is_vec(*c1) => {
                if signed(*c0) != signed(*c1) {
                    return None;
                }
                if arith {
                    let (n, rs) = ret_pk(self)?;
                    // Not the length that the package gives the result (§16.8).
                    if n != tw {
                        return None;
                    }
                    ret_sv = rs;
                    unknown = (!bit_elem).then(|| format!("    return {};\n", nib_pat(n, '1')));
                    let res = if bit_elem {
                        format!("x = {} {} {};\n    return x;", val[0], sv_op, val[1])
                    } else {
                        let sf = self.spr_fn(n);
                        format!(
                            "x = {} {} {};\n    return {}(x);",
                            val[0], sv_op, val[1], sf
                        )
                    };
                    let _ = writeln!(decls, "    bit [{}:0] x;", n - 1);
                    body = format!("{}    {}", decl, res);
                } else {
                    ret_sv = "byte unsigned".into();
                    body = format!(
                        "{}    return ({} {} {}) ? 1 : 0;",
                        decl, val[0], sv_op, val[1]
                    );
                }
            }
            // Vector with integer, integer with vector.
            (_, [c0, c1]) if (arith || rel) && (is_vec(*c0) != is_vec(*c1)) => {
                let (vi, ki) = if is_vec(*c0) { (0, 1) } else { (1, 0) };
                if !matches!(cls[ki], Cls::Int) {
                    return None;
                }
                let n = ns[vi].unwrap();
                let sg = signed(cls[vi]);
                let fit = fits(n, sg, names[ki]);
                if arith {
                    let (rn, rs) = ret_pk(self)?;
                    // Not the length that the package gives the result (§16.8).
                    if rn != tw {
                        return None;
                    }
                    ret_sv = rs;
                    // An integer that does not fit is truncated with a report.
                    unknown = (!bit_elem)
                        .then(|| format!("    if ({fit}) return {};\n", nib_pat(tw, '1')));
                    let res = if bit_elem {
                        format!("x = {} {} {};\n    return x;", val[0], sv_op, val[1])
                    } else {
                        let sf = self.spr_fn(tw);
                        format!(
                            "x = {} {} {};\n    return {}(x);",
                            val[0], sv_op, val[1], sf
                        )
                    };
                    let _ = writeln!(decls, "    bit [{}:0] x;", tw - 1);
                    body = format!("{}    {}", decl, res);
                } else {
                    ret_sv = "byte unsigned".into();
                    body = format!(
                        "{}    return ({} {} {}) ? 1 : 0;",
                        decl, val[0], sv_op, val[1]
                    );
                }
                conds.push(fit);
            }
            // RESIZE (§16.8) to a static length: elements as they are, metavalues
            // included. UNSIGNED: '0' on the left or the right elements;
            // SIGNED: the left element repeated, or kept with the right ones.
            ("resize", [c0, Cls::Int]) if is_vec(*c0) => {
                let n = ns[0].unwrap();
                let (rn, rs) = ret_pk(self)?;
                ret_sv = rs;
                conds.clear();
                let b = |k: i64| w as i64 * k;
                let left = format!("a[{}:{}]", b(n) - 1, b(n - 1));
                body = match (rn.cmp(&n), signed(*c0)) {
                    (Ordering::Equal, _) => "    return a;".to_string(),
                    (Ordering::Less, false) => format!("    return a[{}:0];", b(rn) - 1),
                    (Ordering::Less, true) if rn == 1 => format!("    return {left};"),
                    (Ordering::Less, true) => {
                        format!("    return {{{left}, a[{}:0]}};", b(rn - 1) - 1)
                    }
                    (Ordering::Greater, true) => {
                        format!("    return {{{{{}{{{left}}}}}, a}};", rn - n)
                    }
                    (Ordering::Greater, false) if bit_elem => {
                        format!("    return {{{}'d0, a}};", rn - n)
                    }
                    (Ordering::Greater, false) => {
                        format!("    return {{{}, a}};", nib_pat(rn - n, '2'))
                    }
                };
            }
            // SHIFT_LEFT / SHIFT_RIGHT by a NATURAL (XSLL, XSRL, XSRA in the
            // IEEE body): elements move, metavalues included, so any operand
            // takes this path. '0' comes in, or for SHIFT_RIGHT of SIGNED the
            // left element; a count of the length or more leaves only those.
            ("shift_left" | "shift_right", [c0, Cls::Int]) if is_vec(*c0) => {
                let n = ns[0].unwrap();
                let (rn, rs) = ret_pk(self)?;
                if rn != n {
                    return None;
                }
                ret_sv = rs;
                conds.clear();
                let bits = w as i64 * n;
                let fill = if name == "shift_right" && signed(*c0) {
                    format!("{{{}{{a[{} -: {}]}}}}", n, bits - 1, w)
                } else if bit_elem {
                    format!("{}'d0", bits)
                } else {
                    nib_pat(n, '2')
                };
                let (sh, back) = if name == "shift_left" {
                    ("<<", ">>")
                } else {
                    (">>", "<<")
                };
                let _ = writeln!(decls, "    bit [{}:0] z;", bits - 1);
                body = format!(
                    "    z = {fill};\n    if (b >= {n}) return z;\n    return (a {sh} ({w} * b)) | (z {back} ({w} * ({n} - b)));",
                    fill = fill,
                    n = n,
                    sh = sh,
                    back = back,
                    w = w
                );
            }
            ("to_integer", [c0]) if is_vec(*c0) => {
                let n = ns[0].unwrap();
                if (!signed(*c0) && n > 31) || (signed(*c0) && n > 32) {
                    return None;
                }
                ret_sv = "int".into();
                body = format!("{}    return {};", decl, val[0]);
            }
            ("to_unsigned" | "to_signed", [Cls::Int, Cls::Int]) => {
                let (n, rs) = ret_pk(self)?;
                let sg = name == "to_signed";
                conds.push(fits(n, sg, "a"));
                ret_sv = rs;
                let res = if bit_elem {
                    "x = a;\n    return x;".to_string()
                } else {
                    let sf = self.spr_fn(n);
                    format!("x = a;\n    return {}(x);", sf)
                };
                let _ = writeln!(decls, "    bit [{}:0] x;", n - 1);
                body = format!("    {}", res);
            }
            _ => return None,
        }
        let _ = h;
        let meta = if rel && !bit_elem {
            meta_relation(name, cls, &weak)
        } else {
            String::new()
        };
        if !meta.is_empty() && self.pk_fns.insert("vh_meta_rel".to_string()) {
            let _ = write!(
                self.type_defs,
                "  function automatic byte unsigned vh_meta_rel(int line, string msg, byte unsigned ret);\n    vh_report(\"../../src/ieee2008/numeric_std-body.vhdl\", line, 7, 1, msg, 1);\n    return ret;\n  endfunction\n"
            );
        }
        if self.pk_fns.insert(f.clone()) {
            let cond = if conds.is_empty() {
                "1".to_string()
            } else {
                conds.join(" && ")
            };
            let fargs: Vec<&str> = names[..args.len()].to_vec();
            let _ = write!(
                self.type_defs,
                "  function automatic {ret} {f}({formals});\n{decls}    if ({cond}) begin\n  {body}\n    end\n{meta}{unknown}    return {fb}({fargs});\n  endfunction\n",
                ret = ret_sv,
                f = f,
                formals = formals.join(", "),
                decls = decls,
                cond = cond,
                body = body.replace('\n', "\n  "),
                meta = meta,
                unknown = unknown.unwrap_or_default(),
                fb = fb,
                fargs = fargs.join(", ")
            );
        }
        let prs = self.pspecs[k].params.clone();
        let mut a = Vec::new();
        for (x, pr) in args.iter().zip(&prs) {
            a.push(self.ex_as(x, pr));
        }
        Some(format!("{}({})", f, a.join(", ")))
    }
}
