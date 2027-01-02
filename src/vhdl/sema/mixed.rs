//! Mixed-language designs: VHDL entities instantiated from SystemVerilog
//! modules and SV modules instantiated as VHDL components. The language
//! standards leave the boundary to the tool; values cross it as Questa and
//! the other mixed-language simulators pass them (std_ulogic ↔ 4-state
//! logic, bit and boolean ↔ 2-state, integer ↔ 32-bit, real ↔ real).

use std::collections::BTreeMap;

use super::Design;
use super::config::map_objs;
use super::hir::*;
use crate::vhdl::ast::{Dir, Mode};

/// What the SystemVerilog side of the design gives the VHDL analysis.
#[derive(Clone, Debug, Default)]
pub struct Mixed {
    /// VHDL entities that SV modules instantiate, one per distinct
    /// parameter binding.
    pub roots: Vec<RootReq>,
    /// The SV modules by lower-case name.
    pub sv_modules: BTreeMap<String, SvModule>,
}

/// An SV module VHDL components may name: its name, port names and
/// parameter names as declared.
#[derive(Clone, Debug, Default)]
pub struct SvModule {
    pub name: String,
    pub ports: Vec<String>,
    pub params: Vec<String>,
    /// Ports declared with an unpacked dimension or an unpacked struct or
    /// union type: a VHDL record or array, one packed vector, cannot
    /// connect to them.
    pub unpacked: Vec<String>,
}

/// A VHDL entity instantiated from SV, with the instance's parameter
/// overrides (by generic name, or by position).
#[derive(Clone, Debug, PartialEq)]
pub struct RootReq {
    pub entity: String,
    pub generics: Vec<(Option<String>, SvConst)>,
    /// The SV module instantiating it (for diagnostics).
    pub from: String,
}

/// A constant SV parameter value.
#[derive(Clone, Debug, PartialEq)]
pub enum SvConst {
    /// Bits, most significant first (`0 1 x z`), and signedness.
    Bits(String, bool),
    Real(f64),
    Str(String),
}

impl SvConst {
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            SvConst::Bits(b, signed) => {
                if b.chars().any(|c| c != '0' && c != '1') || b.is_empty() {
                    return None;
                }
                let w = b.len();
                let tail = if w > 64 { &b[w - 64..] } else { b.as_str() };
                let mut v = u64::from_str_radix(tail, 2).ok()?;
                if *signed && w < 64 && b.starts_with('1') {
                    v |= !0u64 << w;
                }
                Some(v as i64)
            }
            SvConst::Real(r) => Some(r.round() as i64),
            SvConst::Str(_) => None,
        }
    }

    /// The bits, most significant first (a string: 8 bits a character).
    fn bits(&self) -> Option<String> {
        match self {
            SvConst::Bits(b, _) => Some(b.clone()),
            SvConst::Str(s) => Some(s.bytes().map(|c| format!("{:08b}", c)).collect()),
            SvConst::Real(_) => None,
        }
    }
}

impl Design {
    /// The VHDL value of an SV parameter value given to a generic of type
    /// `ty`, or `None` when the boundary does not carry it.
    pub fn foreign_value(&self, ty: TypeId, v: &SvConst) -> Option<Value> {
        let b = self.base(ty);
        match &self.types[b].kind {
            TypeKind::Integer | TypeKind::UniversalInteger => Some(Value::Int(v.as_i64()?)),
            TypeKind::Real | TypeKind::UniversalReal => Some(Value::Real(match v {
                SvConst::Real(r) => *r,
                _ => v.as_i64()? as f64,
            })),
            TypeKind::Enum(lits) => {
                if b == self.std.character {
                    return match v {
                        SvConst::Str(s) if s.len() == 1 => {
                            Some(Value::Enum(s.as_bytes()[0] as u32))
                        }
                        _ => None,
                    };
                }
                if self.is_logic_enum(b) {
                    let c = v.bits()?.chars().last()?;
                    return self.bit_value(b, c);
                }
                let n = v.as_i64()?;
                (n >= 0 && (n as usize) < lits.len()).then_some(Value::Enum(n as u32))
            }
            TypeKind::Array { index, elem } if index.len() == 1 => {
                let e = self.base(*elem);
                let range = self
                    .array_index_ranges(ty)
                    .and_then(|r| r.first().cloned().flatten());
                if e == self.std.character {
                    let SvConst::Str(s) = v else { return None };
                    let n = s.len() as i64;
                    let (l, dir) = match &range {
                        Some(r) if r.length() == n => (r.left.as_i64()?, r.dir),
                        Some(_) => return None,
                        None => (1, Dir::To),
                    };
                    let elems = s.bytes().map(|c| Value::Enum(c as u32)).collect();
                    return Some(array_value(l, dir, n, elems));
                }
                if !self.is_logic_enum(e) {
                    return None;
                }
                let mut bits = v.bits()?;
                let (l, dir, n) = match &range {
                    Some(r) => (r.left.as_i64()?, r.dir, r.length()),
                    None => (bits.len() as i64 - 1, Dir::Downto, bits.len() as i64),
                };
                // Right-aligned, zero-extended or truncated (IEEE 1800 §6.24).
                let n_us = n.max(0) as usize;
                if bits.len() > n_us {
                    bits = bits[bits.len() - n_us..].to_string();
                } else {
                    bits = "0".repeat(n_us - bits.len()) + &bits;
                }
                let elems = bits
                    .chars()
                    .map(|c| self.bit_value(e, c))
                    .collect::<Option<Vec<_>>>()?;
                Some(array_value(l, dir, n, elems))
            }
            _ => None,
        }
    }

    /// The ports of an SV module in an instance of a component whose generics
    /// have the values `generics`: the actuals of `ports`, and those that
    /// `parts` associates with elements and slices of a port (§6.5.7.1).
    pub(super) fn foreign_ports(
        &mut self,
        ports: Vec<(ObjId, Option<HExpr>)>,
        parts: &[PortConv],
        generics: &[(ObjId, Option<HExpr>)],
    ) -> Vec<(ObjId, Vec<HExpr>)> {
        ports
            .into_iter()
            .map(|(p, whole)| {
                let of: Vec<&PortConv> = parts.iter().filter(|c| c.formal == p).collect();
                let actuals = if of.is_empty() {
                    whole.into_iter().collect()
                } else {
                    self.port_parts(p, whole, &of, generics)
                };
                (p, actuals)
            })
            .collect()
    }

    /// The actuals of the parts of port `p`, from its left element. Every
    /// element is associated exactly once (§6.5.6.3, §6.5.7.1).
    fn port_parts(
        &mut self,
        p: ObjId,
        whole: Option<HExpr>,
        parts: &[&PortConv],
        generics: &[(ObjId, Option<HExpr>)],
    ) -> Vec<HExpr> {
        let name = self.objects[p].name.clone();
        let range = self.vector_range(self.objects[p].ty, generics);
        let mut found: Vec<(i64, i64, HExpr)> = Vec::new();
        // Errors about the port as a whole stand at its first part.
        let mut span = 0..0;
        for c in parts {
            let (formal, actual) = match c.mode {
                Mode::In => (&c.target, &c.value),
                _ => (&c.value, &c.target),
            };
            if found.is_empty() {
                span = formal.loc.span.clone();
            }
            // The indexes of the part as they are written. Only a part of the
            // port itself has them, not a part of an element.
            let bounds = match &formal.kind {
                HExprKind::Index(b, i) if matches!(b.kind, HExprKind::Obj(_)) && i.len() == 1 => {
                    let i = self.eval_static(&i[0]).and_then(|i| i.as_i64());
                    i.map(|i| (i, i))
                }
                HExprKind::Slice(b, r) if matches!(b.kind, HExprKind::Obj(_)) => r
                    .static_val
                    .as_ref()
                    .and_then(|r| Some((r.left.as_i64()?, r.right.as_i64()?))),
                HExprKind::Index(..) | HExprKind::Slice(..) | HExprKind::Field(..) => None,
                // The whole port: the conversion is in the actual.
                HExprKind::Obj(_) => {
                    self.not_a_name(actual);
                    return Vec::new();
                }
                _ => {
                    self.not_a_name(formal);
                    return Vec::new();
                }
            };
            // A slice has the direction of its array (§8.5). Without this check
            // `p(3 to 0)` would be taken for `p(3 downto 0)`.
            let of_port = match (&formal.kind, range) {
                (HExprKind::Slice(_, r), Some((_, dir, _))) => {
                    r.static_val.as_ref().is_some_and(|r| r.dir != dir)
                }
                _ => false,
            };
            if of_port || self.reversed_slice(actual) {
                let at = if of_port { formal } else { actual };
                self.error(
                    at.loc.span.clone(),
                    "this slice has another direction than its array",
                );
                return Vec::new();
            }
            // A signal, or a value that is known now: anything else would need
            // a process that computes the actual.
            let signal = self.is_signal_expr(actual) && self.static_name(actual);
            let value = if signal { None } else { self.eval(actual) };
            if !signal && value.is_none() {
                self.not_a_name(actual);
                return Vec::new();
            }
            let (Some((l, r)), Some((left, dir, len))) = (bounds, range) else {
                self.error(
                    formal.loc.span.clone(),
                    "only elements and slices of a vector port of a SystemVerilog module can be associated individually yet",
                );
                return Vec::new();
            };
            // Counted from the left element of the port.
            let (first, last) = match dir {
                Dir::To => (l.saturating_sub(left), r.saturating_sub(left)),
                Dir::Downto => (left.saturating_sub(l), left.saturating_sub(r)),
            };
            if first < 0 || last < first || last >= len {
                self.error(
                    formal.loc.span.clone(),
                    format!("port '{name}' has no such elements"),
                );
                return Vec::new();
            }
            // Each element of the slice needs one of the actual (§6.5.6.3).
            let given = self.vector_length(actual);
            if matches!(formal.kind, HExprKind::Slice(..)) && given != Some(last - first + 1) {
                self.error(
                    actual.loc.span.clone(),
                    format!("an actual of {} elements is needed here", last - first + 1),
                );
                return Vec::new();
            }
            // The type of a value can be without bounds, as in
            // `std_logic_vector'("10")`. Its slice of the port has them.
            let actual = match (&formal.kind, value) {
                (HExprKind::Slice(..), Some(value)) => HExpr {
                    kind: HExprKind::Lit(value),
                    ty: formal.ty,
                    loc: actual.loc.clone(),
                },
                _ => actual.clone(),
            };
            found.push((first, last, actual));
        }
        // From the left, each part starts where the one before it ends. If not,
        // elements are missing or associated twice.
        found.sort_by_key(|f| f.0);
        let mut next = 0;
        for (first, last, _) in &found {
            if *first != next {
                break;
            }
            next = last + 1;
        }
        if whole.is_some() || found.windows(2).any(|w| w[1].0 <= w[0].1) {
            self.error(
                span,
                format!("an element of port '{name}' is associated more than once"),
            );
        } else if range.is_some_and(|(_, _, len)| next != len) {
            self.error(
                span,
                format!("some elements of port '{name}' are not associated"),
            );
        }
        found.into_iter().map(|f| f.2).collect()
    }

    fn not_a_name(&mut self, at: &HExpr) {
        self.error(
            at.loc.span.clone(),
            "a port of a SystemVerilog module cannot be associated through a conversion",
        );
    }

    /// Whether the name `e` has a slice whose direction isn't that of the array
    /// it is taken from (§8.5).
    fn reversed_slice(&self, e: &HExpr) -> bool {
        match &e.kind {
            HExprKind::Slice(array, r) => {
                // The bounds can depend on a generic, the directions don't.
                let constraint = self.array_constraint(array.ty).unwrap_or_default();
                let reversed = match constraint.first() {
                    Some(Some(a)) => a.of_obj.is_none() && r.of_obj.is_none() && a.dir != r.dir,
                    _ => false,
                };
                reversed || self.reversed_slice(array)
            }
            HExprKind::Index(array, _) => self.reversed_slice(array),
            HExprKind::Field(record, _) => self.reversed_slice(record),
            _ => false,
        }
    }

    /// The left bound, direction and length of a one-dimensional array of
    /// std_ulogic, bit or boolean whose index range can depend on `generics`.
    fn vector_range(
        &mut self,
        ty: TypeId,
        generics: &[(ObjId, Option<HExpr>)],
    ) -> Option<(i64, Dir, i64)> {
        self.element_subtype(ty)
            .filter(|e| self.is_logic_enum(*e))?;
        let constraint = self.array_constraint(ty)?;
        let [Some(range)] = constraint.as_slice() else {
            return None;
        };
        if range.of_obj.is_some() {
            return None;
        }
        // The component declares the range with its generics, and each instance
        // has its own values for them.
        let mut bound = |e: &HExpr| {
            let e = map_objs(e, &mut |o| {
                generics.iter().find(|(g, _)| *g == o)?.1.clone()
            });
            self.eval_static(&e)?.as_i64()
        };
        let (left, right) = (bound(&range.left)?, bound(&range.right)?);
        let last = match range.dir {
            Dir::To => right.checked_sub(left)?,
            Dir::Downto => left.checked_sub(right)?,
        };
        Some((left, range.dir, last.checked_add(1)?))
    }

    /// The number of elements of a signal or a static value.
    fn vector_length(&self, e: &HExpr) -> Option<i64> {
        if let Some(Value::Array(a)) = self.eval(e) {
            return i64::try_from(a.elems.len()).ok();
        }
        let ranges = self.array_index_ranges(e.ty)?;
        Some(ranges.first()?.as_ref()?.length())
    }

    /// std_ulogic (and its subtypes), bit and boolean: the element types
    /// that cross the boundary as SV bits.
    pub fn is_logic_enum(&self, t: TypeId) -> bool {
        let b = self.base(t);
        b == self.std.bit || b == self.std.boolean || Some(b) == self.std.std_ulogic
    }

    /// The value of SV bit `c` (`0 1 x z`) as an element of type `t`.
    fn bit_value(&self, t: TypeId, c: char) -> Option<Value> {
        let b = self.base(t);
        if Some(b) == self.std.std_ulogic {
            // U X 0 1 Z W L H -
            return Some(Value::Enum(match c {
                '0' => 2,
                '1' => 3,
                'z' => 4,
                _ => 1,
            }));
        }
        match c {
            '0' => Some(Value::Enum(0)),
            '1' => Some(Value::Enum(1)),
            _ => None,
        }
    }
}

fn array_value(left: i64, dir: Dir, n: i64, elems: Vec<Value>) -> Value {
    let right = match dir {
        Dir::To => left + n - 1,
        Dir::Downto => left - n + 1,
    };
    Value::Array(Box::new(ArrayValue {
        left,
        dir,
        right,
        elems,
    }))
}
