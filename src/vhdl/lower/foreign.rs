//! Subprograms written in C: those with the attribute FOREIGN of
//! STD.STANDARD (IEEE 1076-2008 §16.3).
//!
//! The language leaves the value and the calling convention to the tool.
//! This is GHDL's direct form, `VHPIDIRECT [library] name`: the C function
//! gets the arguments themselves, as C values. The function `vh_f…` that
//! every VHDL call goes through keeps its parameters and becomes a wrapper
//! around a DPI import (IEEE 1800-2023 §35.4): it turns its arguments into
//! the C ones, calls, and stores what C wrote.
//!
//! | VHDL | C |
//! |---|---|
//! | INTEGER and its subtypes, mode `in` or result | `int` |
//! | STD_ULOGIC_VECTOR of static length, mode `in` or `out` | `unsigned char *`, one byte per element with its position (`'0'` = 2, `'1'` = 3), the leftmost first |
//! | STRING without bounds, mode `in` | a pointer to `struct { char *base; struct { int left, right; char dir; unsigned len; } *bounds; }`, `dir` 0 for `to` and 1 for `downto` |
//!
//! A STRING declared with its bounds is another form there, a pointer to the
//! characters alone, and isn't supported.
//!
//! An `out` vector is passed by reference: an element that C doesn't write
//! keeps the actual's value. A parameter of mode `in` can't be updated
//! (§4.2.2.1), and C gets a copy of an array: when C has changed the copy, the
//! run stops, as the result would be lost. The bytes are the words of a DPI `bit` vector,
//! whose lowest byte comes first in memory on every little-endian host.
//!
//! The import is not declared `pure`, whatever the VHDL declaration says
//! (`function random return integer` is a usual one), and `sema` keeps no
//! body, so no call is folded, merged or left out.

use std::fmt::Write as _;

use super::{Lw, Repr, sv_string};
use crate::vhdl::ast::{Mode, ObjClass};
use crate::vhdl::sema::hir::*;

/// One parameter as the wrapper passes it on.
enum Pass {
    Int,
    /// `n` elements; `out`: C writes them.
    Bytes {
        n: i64,
        out: bool,
    },
    Text,
}

impl<'a> Lw<'a> {
    /// The value of the attribute FOREIGN, as the name of the C function.
    fn foreign_name(&mut self, sub: &str, value: &str, loc: &Loc) -> Option<String> {
        let mut words = value.split(' ').filter(|w| !w.is_empty());
        if words.next() != Some("VHPIDIRECT") {
            self.err(
                loc,
                format!(
                    "foreign subprogram '{}': the attribute FOREIGN is \"{}\", and only \"VHPIDIRECT [library] name\" is supported",
                    sub, value
                ),
            );
            return None;
        }
        let rest: Vec<&str> = words.collect();
        // The library, when there is one, is loaded by the user's --dpi-lib.
        let name = match rest[..] {
            [name] | [_, name] => name,
            _ => {
                self.err(
                    loc,
                    format!(
                        "foreign subprogram '{}': \"{}\" doesn't name one C function",
                        sub, value
                    ),
                );
                return None;
            }
        };
        let c_ident = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        // The name is written into the generated text as it is.
        if !c_ident {
            self.err(
                loc,
                format!(
                    "foreign subprogram '{}': '{}' is not the name of a C function",
                    sub, name
                ),
            );
            return None;
        }
        Some(name.to_string())
    }

    /// How parameter `p` is passed, or `None` for a form that isn't
    /// supported.
    fn foreign_param(&mut self, p: ObjId, loc: &Loc) -> Option<Pass> {
        let o = self.d.objects[p].clone();
        let ObjKind::Param(class, mode) = o.kind else {
            return None;
        };
        // Neither has a form in C.
        if class == ObjClass::Signal || class == ObjClass::File {
            return None;
        }
        let base = self.base(o.ty);
        // Subtypes of INTEGER too, as their base type is the same.
        if mode == Mode::In && base == self.base(self.d.std.integer) {
            return Some(Pass::Int);
        }
        // A STRING of any length: C gets the bounds with it. C doesn't expect
        // them for `string(1 to 3)`, so that one must not be passed like this.
        if mode == Mode::In
            && base == self.base(self.d.std.string)
            && self.d.array_index_ranges(o.ty).is_none()
        {
            return Some(Pass::Text);
        }
        let elem = self.d.element_subtype(o.ty).map(|e| self.base(e));
        // A vector of STD_ULOGIC. Its length is checked below.
        if matches!(mode, Mode::In | Mode::Out)
            && elem.is_some()
            && elem == self.d.std.std_ulogic
            && self.d.types[base]
                .name
                .eq_ignore_ascii_case("std_ulogic_vector")
            && let Repr::Pk(4, n) = self.repr(o.ty, loc)
        {
            return Some(Pass::Bytes {
                n,
                out: mode == Mode::Out,
            });
        }
        None
    }

    /// The name of type `t` for a message: the nearest one, as the subtype of
    /// a parameter declared with a constraint has none of its own.
    fn foreign_type(&self, mut t: TypeId) -> String {
        while self.d.types[t].name.is_empty()
            && let TypeKind::Subtype { base, .. } = &self.d.types[t].kind
        {
            t = *base;
        }
        self.d.types[t].name.clone()
    }

    /// The message when C has changed its copy of parameter `o` of mode `in`.
    fn foreign_changed(&self, sub: &str, o: &ObjInfo) -> String {
        let (file, line, _) = self.file_line(&o.loc);
        sv_string(&format!(
            "foreign subprogram '{}': C changed parameter '{}' of mode in at {}:{}",
            sub, o.name, file, line
        ))
    }

    /// The import of C function `c` with the parameters `sig`: one for all
    /// calls with the same ones.
    fn foreign_import(&mut self, c: &str, ret: &str, sig: &str) -> String {
        let key = format!("{} {}({})", ret, c, sig);
        if let Some(n) = self.foreign_imports.get(&key) {
            return n.clone();
        }
        let n = format!("vh_c{}_{}", self.foreign_imports.len(), c);
        // Escaped, as the C name can be a keyword here (IEEE 1800-2023 §35.4).
        let _ = writeln!(
            self.sub_items,
            "  import \"DPI-C\" \\{} = function {} {}({});",
            c, ret, n, sig
        );
        self.foreign_imports.insert(key, n.clone());
        n
    }

    /// Lower foreign subprogram `s`.
    pub(super) fn foreign_sub(&mut self, s: SubId) {
        let info = self.d.subprograms[s].clone();
        let Some((value, at)) = info.foreign.clone() else {
            return;
        };
        let loc = info.loc.clone().unwrap_or_else(|| at.clone());
        let Some(c_name) = self.foreign_name(&info.name, &value, &at) else {
            return;
        };
        // A result is an INTEGER; any other type is an error.
        let result = match info.ret {
            None => None,
            Some(t) if self.base(t) == self.base(self.d.std.integer) => Some(t),
            Some(t) => {
                let ty = self.foreign_type(t);
                self.err(
                    &loc,
                    format!(
                        "foreign function '{}': a result of type {} is not supported, only INTEGER",
                        info.name, ty
                    ),
                );
                return;
            }
        };
        let (mut sig, mut args) = (Vec::new(), Vec::new());
        let (mut decls, mut before, mut after) = (String::new(), String::new(), String::new());
        // For each parameter the argument, and what to do before and after
        // the call.
        for (k, p) in info.params.iter().enumerate() {
            let o = self.d.objects[*p].clone();
            let name = self.obj_name(*p);
            // A form without an entry here is an error that names it.
            match self.foreign_param(*p, &o.loc) {
                Some(Pass::Int) => {
                    sig.push(format!("input int a{}", k));
                    args.push(name);
                }
                Some(Pass::Bytes { n, out }) => {
                    self.foreign_bytes(n);
                    sig.push(format!("inout bit [{}:0] a{}", 8 * n - 1, k));
                    let _ = writeln!(decls, "    bit [{}:0] vh_c{};", 8 * n - 1, k);
                    let _ = writeln!(before, "    vh_c{} = vh_to_c{}({});", k, n, name);
                    // C must not change an array of mode in (§4.2.2.1): keep a
                    // copy and compare.
                    if !out {
                        let msg = self.foreign_changed(&info.name, &o);
                        let _ = writeln!(decls, "    bit [{}:0] vh_d{};", 8 * n - 1, k);
                        let _ = writeln!(before, "    vh_d{k} = vh_c{k};");
                        let _ = writeln!(after, "    if (vh_d{k} != vh_c{k}) vh_fatal({msg});");
                    } else {
                        let (file, line, _) = self.file_line(&o.loc);
                        let msg = sv_string(&format!(
                            "{} stored no STD_ULOGIC position in an element of '{}' at {}:{}",
                            c_name, o.name, file, line
                        ));
                        let _ = writeln!(
                            after,
                            "    if (vh_no_ul{n}(vh_c{k})) vh_fatal({msg});\n    {name} = vh_of_c{n}(vh_c{k});"
                        );
                    }
                    args.push(format!("vh_c{}", k));
                }
                Some(Pass::Text) => {
                    self.foreign_text();
                    sig.push(format!("input vh_c_str a{}", k));
                    let _ = writeln!(decls, "    vh_c_str vh_c{};", k);
                    let _ = writeln!(before, "    vh_c_str_new({}, vh_c{});", name, k);
                    let msg = self.foreign_changed(&info.name, &o);
                    let _ = writeln!(
                        after,
                        "    if (!vh_c_str_kept({name}, vh_c{k})) vh_fatal({msg});\n    vh_c_free(vh_c{k}.base);\n    vh_c_free(vh_c{k}.bounds);"
                    );
                    args.push(format!("vh_c{}", k));
                }
                None => {
                    let ty = self.foreign_type(o.ty);
                    let ObjKind::Param(class, mode) = o.kind else {
                        return;
                    };
                    self.err(
                        &o.loc,
                        format!(
                            "foreign subprogram '{}': parameter '{}' ({} {}, type {}) is not supported: only INTEGER and STRING without bounds of mode in, and STD_ULOGIC_VECTOR of static length of mode in or out",
                            info.name,
                            o.name,
                            format!("{:?}", class).to_lowercase(),
                            format!("{:?}", mode).to_lowercase(),
                            ty
                        ),
                    );
                    return;
                }
            }
        }
        // A procedure returns nothing.
        let ret = if result.is_some() { "int" } else { "void" };
        let import = self.foreign_import(&c_name, ret, &sig.join(", "));
        let call = format!("{}({})", import, args.join(", "));
        let (keep, back) = match result {
            Some(t) => {
                decls.push_str("    int vh_r;\n");
                (
                    format!("vh_r = {}", call),
                    format!("    return {};\n", self.foreign_result(t, &at)),
                )
            }
            None => (call, String::new()),
        };
        let mut params = Vec::new();
        for p in &info.params {
            // By reference: an `out` parameter starts with the actual's value.
            params.extend(self.param_decls(*p, &loc).iter().map(
                |d| match d.strip_prefix("output ") {
                    Some(rest) => format!("inout {}", rest),
                    None => d.clone(),
                },
            ));
        }
        let name = self.sub_name(s);
        let _ = write!(
            self.sub_items,
            "  function automatic {ret} {name}({});\n{decls}{before}    {keep};\n{after}{back}  endfunction\n",
            params.join(", ")
        );
    }

    /// The result `vh_r`, checked against the bounds of a subtype of
    /// INTEGER.
    fn foreign_result(&mut self, t: TypeId, at: &Loc) -> String {
        match self
            .d
            .scalar_range(t)
            .map(|r| (r.left.as_i64(), r.right.as_i64()))
        {
            // Only a subtype that is narrower than `int` needs a check.
            Some((Some(l), Some(r)))
                if l.min(r) > i32::MIN as i64 || l.max(r) < i32::MAX as i64 =>
            {
                format!("int'({})", self.checked_int("vh_r".into(), t, at))
            }
            _ => "vh_r".into(),
        }
    }

    /// The conversions between a packed STD_ULOGIC_VECTOR of `n` elements
    /// (4 bits each, the leftmost on top) and its bytes (the leftmost
    /// lowest), and the check of the bytes that C stored.
    fn foreign_bytes(&mut self, n: i64) {
        if !self.foreign_widths.insert(n) {
            return;
        }
        let (mut to, mut of) = (Vec::new(), Vec::new());
        // From the rightmost element. The first part of a concatenation is
        // its top, so the order of the elements turns round.
        for i in 0..n {
            to.push(format!("4'h0, v[{}:{}]", 4 * i + 3, 4 * i));
            of.push(format!("b[{}:{}]", 8 * i + 3, 8 * i));
        }
        let (v, b) = (4 * n - 1, 8 * n - 1);
        // `vh_no_ul<n>` tells whether a byte is no position of STD_ULOGIC,
        // which has nine, 0 to 8. It looks at all bytes at once. The first
        // part finds the bytes over 15 by their upper four bits. In the lower
        // four, only 9 to 15 have bit 3 together with one of the bits 0 to 2.
        // Each shift brings one of these bits to bit 0 of its byte, and the
        // mask 8'h01 keeps only that bit, so nothing from the next byte counts.
        let _ = write!(
            self.sub_items,
            "  function automatic bit [{b}:0] vh_to_c{n}(bit [{v}:0] v);\n    return {{{}}};\n  endfunction\n  function automatic bit [{v}:0] vh_of_c{n}(bit [{b}:0] b);\n    return {{{}}};\n  endfunction\n  function automatic bit vh_no_ul{n}(bit [{b}:0] b);\n    return (b & {{{n}{{8'hf0}}}}) != 0 || ((b >> 3) & (b | b >> 1 | b >> 2) & {{{n}{{8'h01}}}}) != 0;\n  endfunction\n",
            to.join(", "),
            of.join(", ")
        );
    }

    /// A STRING for C: its characters and its bounds are copied to C's own
    /// memory for the call.
    fn foreign_text(&mut self) {
        if std::mem::replace(&mut self.foreign_strings, true) {
            return;
        }
        self.sub_items.push_str(FOREIGN_TEXT);
    }
}

const FOREIGN_TEXT: &str = r#"  typedef struct { int left; int right; byte unsigned dir; int unsigned len; } vh_c_bounds;
  typedef struct { chandle base; chandle bounds; } vh_c_str;
  import "DPI-C" malloc = function chandle vh_c_malloc(input longint unsigned n);
  import "DPI-C" free = function void vh_c_free(input chandle p);
  import "DPI-C" memcpy = function chandle vh_c_copy(input chandle to, input byte unsigned from[], input longint unsigned n);
  import "DPI-C" memcmp = function int vh_c_cmp(input chandle a, input byte unsigned b[], input longint unsigned n);
  import "DPI-C" memmove = function chandle vh_c_copy_bounds(input chandle to, input vh_c_bounds from, input longint unsigned n);
  function automatic void vh_c_str_new(input vh_a_u8 s, output vh_c_str c);
    vh_c_bounds b;
    byte unsigned t[];
    chandle p;
    t = s.d;
    b.left = int'(s.l);
    b.right = int'(s.r);
    b.dir = byte'(s.dn);
    b.len = t.size();
    c.base = vh_c_malloc(t.size() + 1);
    c.bounds = vh_c_malloc(16);
    // Both blocks come from C's malloc, which can fail. An empty string
    // has nothing to copy.
    if (c.base == null || c.bounds == null) vh_fatal("out of memory");
    if (t.size() != 0) p = vh_c_copy(c.base, t, t.size());
    p = vh_c_copy_bounds(c.bounds, b, 16);
  endfunction
  function automatic bit vh_c_str_kept(input vh_a_u8 s, input vh_c_str c);
    byte unsigned t[];
    t = s.d;
    return t.size() == 0 || vh_c_cmp(c.base, t, t.size()) == 0;
  endfunction
"#;
