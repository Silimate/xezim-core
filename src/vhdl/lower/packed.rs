//! Packed arrays: a one-dimensional array with static bounds of an
//! enumeration element (`std_ulogic_vector(7 downto 0)`, `bit_vector(0 to
//! 3)`) is an SV packed vector of `w` bits per element (`Repr::Pk`), which
//! the simulator's compiled tier handles as a scalar, rather than the
//! struct of a dynamic array (`Repr::Arr`) that it interprets. A static
//! array of records is the same vector when every field packs: the element
//! width is the sum of the field widths, field 0 at the high bits of the
//! element, the left element at the high bits of the vector. Arrays whose
//! bounds are only known at run time keep the struct, so a value changes
//! representation where it flows between the two (`coerce`): the
//! representation of an expression is `erepr` and its static bounds
//! `shape`. A packed value carries no bounds: they are those of its subtype
//! (object, slice, aggregate), known where it is used. The one packed value
//! without static bounds is a slice whose length does not depend on its
//! offset (`v(8*i + 7 downto 8*i)`, `is_moving`): where bounds matter it is
//! made as a struct.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::rc::Rc;

use super::elab::{Part, SigRef};
use super::leaves::Sel;
use super::{Lw, MAX_COMPOSITE_PK_BITS, MAX_PK_BITS, Repr, sv_string};
use crate::vhdl::ast::{Dir, ObjClass};
use crate::vhdl::sema::hir::*;

/// Static bounds of a one-dimensional array: left, direction, right.
pub(super) type Bounds = (i64, Dir, i64);

pub(super) fn bounds_len(b: Bounds) -> i64 {
    let (l, dir, r) = b;
    match dir {
        Dir::To => r - l + 1,
        Dir::Downto => l - r + 1,
    }
    .max(0)
}

/// The bounds of `n` elements from `l` in direction `dir`.
pub(super) fn bounds_from(l: i64, dir: Dir, n: i64) -> Bounds {
    match dir {
        Dir::To => (l, dir, l + n - 1),
        Dir::Downto => (l, dir, l - n + 1),
    }
}

/// An integer literal as the lowering writes it (`scalar_lit`), as a value.
fn lit_i64(s: &str) -> Option<i64> {
    let t = s.trim();
    if let Some(x) = t.strip_prefix("64'sd") {
        return x.parse().ok();
    }
    if let Some(x) = t.strip_prefix("(-64'sd").and_then(|x| x.strip_suffix(')')) {
        return x.parse::<i64>().ok().map(|v| -v);
    }
    t.parse().ok()
}

impl<'a> Lw<'a> {
    /// The bits of a packed element of enumeration type `elem` (`None`:
    /// arrays of it keep the struct). CHARACTER arrays (STRING) stay
    /// structs: their lengths are mostly dynamic and TEXTIO takes them.
    pub(super) fn pack_elem(&self, elem: TypeId) -> Option<u32> {
        let b = self.base(elem);
        if b == self.d.std.character {
            return None;
        }
        match &self.d.types[b].kind {
            TypeKind::Enum(lits) if lits.len() <= 16 => {
                let n = lits.len().max(2);
                Some((usize::BITS - (n - 1).leading_zeros()).max(1))
            }
            _ => None,
        }
    }

    /// The packed representation of array subtype `t`: static bounds of
    /// one dimension, at least one element, elements of a fixed size
    /// (`elem_bits`).
    pub(super) fn pk_of(&self, t: TypeId) -> Option<Repr> {
        let b = self.base(t);
        let TypeKind::Array { index, elem } = &self.d.types[b].kind else {
            return None;
        };
        if index.len() != 1 {
            return None;
        }
        if self.pack_elem(*elem).is_none()
            && let Some((w, n)) = self.record_array_pack(t)
        {
            return Some(Repr::Pk(w, n));
        }
        self.pk_len(t, bounds_len(self.static_bounds(t)?))
    }

    /// The bits of each element of array type `t` when its elements follow
    /// one another in one vector: enumerations of at most 16 literals, and
    /// records and arrays that are vectors themselves.
    pub(super) fn elem_bits(&self, t: TypeId) -> Option<u32> {
        let TypeKind::Array { index, elem } = &self.d.types[self.base(t)].kind else {
            return None;
        };
        if index.len() != 1 {
            return None;
        }
        match &self.d.types[self.base(*elem)].kind {
            TypeKind::Record(_) => self.record_bits(*elem),
            TypeKind::Array { .. } => match self.pk_of(*elem)? {
                Repr::Pk(w, n) => Some((w as i64 * n) as u32),
                _ => None,
            },
            _ => self.pack_elem(*elem),
        }
    }

    /// `n` elements of array type `t` as one vector, when they fit.
    pub(super) fn pk_len(&self, t: TypeId, n: i64) -> Option<Repr> {
        let w = self.elem_bits(t)?;
        let max = if self.elem_composite(t) {
            MAX_COMPOSITE_PK_BITS
        } else {
            MAX_PK_BITS
        };
        (n >= 1 && n * w as i64 <= max).then_some(Repr::Pk(w, n))
    }

    /// Whether the elements of array type `t` are records or arrays.
    pub(super) fn elem_composite(&self, t: TypeId) -> bool {
        match &self.d.types[self.base(t)].kind {
            TypeKind::Array { elem, .. } => matches!(
                self.d.types[self.base(*elem)].kind,
                TypeKind::Record(_) | TypeKind::Array { .. }
            ),
            _ => false,
        }
    }

    /// A record array this design may store as one vector. The shape is
    /// necessary but not sufficient: `select_record_packs` admits a type
    /// only when the packed form cannot be told from per-element drivers.
    pub(super) fn record_array_pack(&self, t: TypeId) -> Option<(u32, i64)> {
        let b = self.base(t);
        if !self.record_pack_ok.contains(&b) {
            return None;
        }
        self.record_array_shape(t)
    }

    /// A static one-dimensional array of records whose fields are all
    /// packed enumerations or static one-dimensional arrays of them:
    /// `(element bits, element count)`. The left element is the high end
    /// of the vector. An enumeration element is `pk_of`'s other arm, not
    /// this.
    pub(super) fn record_array_shape(&self, t: TypeId) -> Option<(u32, i64)> {
        let b = self.base(t);
        let TypeKind::Array { index, elem } = &self.d.types[b].kind else {
            return None;
        };
        if index.len() != 1 || self.pack_elem(*elem).is_some() {
            return None;
        }
        let flat = self.field_storage(*elem).into_iter().all(|ft| {
            self.pack_elem(ft).is_some()
                || matches!(&self.d.types[self.base(ft)].kind,
                    TypeKind::Array { elem, .. } if self.pack_elem(*elem).is_some())
        });
        if !flat {
            return None;
        }
        let ew = self.record_bits(*elem)?;
        let n = bounds_len(self.static_bounds(t)?);
        Self::pk_fits(ew, n).then_some((ew, n))
    }

    /// The bits of a record whose fields all have a fixed size (`None`:
    /// it is an SV struct). The fields follow one another, field 0 at the
    /// high end, each as wide as its own packed form.
    pub(super) fn record_bits(&self, t: TypeId) -> Option<u32> {
        self.record_layout(t).map(|l| l[0].0 + l[0].1)
    }

    /// `(low bit, width)` of field `i` in a record stored as a vector.
    pub(super) fn record_field_lo(&self, t: TypeId, i: usize) -> Option<(u32, u32)> {
        self.record_layout(t)?.get(i).copied()
    }

    /// `(low bit, width)` of each field of a record stored as a vector.
    fn record_layout(&self, t: TypeId) -> Option<Rc<Vec<(u32, u32)>>> {
        let b = self.base(t);
        if !matches!(self.d.types[b].kind, TypeKind::Record(_)) {
            return None;
        }
        if let Some(l) = self.rec_layouts.borrow().get(&b) {
            return l.clone();
        }
        let widths: Option<Vec<u32>> = self
            .field_storage(t)
            .into_iter()
            .map(|ft| self.field_bits(ft))
            .collect();
        let layout = widths.filter(|w| !w.is_empty()).and_then(|widths| {
            let mut lo = widths.iter().map(|w| *w as i64).sum::<i64>();
            if lo > MAX_PK_BITS {
                return None;
            }
            let mut fields = Vec::with_capacity(widths.len());
            for w in widths {
                lo -= w as i64;
                fields.push((lo as u32, w));
            }
            Some(Rc::new(fields))
        });
        self.rec_layouts.borrow_mut().insert(b, layout.clone());
        layout
    }

    /// Bits of a field of type `t` in a record stored as a vector: `None`
    /// for a type without a fixed size, a real, an access value, a file or
    /// a protected object.
    fn field_bits(&self, t: TypeId) -> Option<u32> {
        if let Some(w) = self.pack_elem(t) {
            return Some(w);
        }
        match &self.d.types[self.base(t)].kind {
            TypeKind::Enum(lits) => Some(if lits.len() <= 256 { 8 } else { 32 }),
            TypeKind::Integer => Some(if self.int_fits_32(t) { 32 } else { 64 }),
            TypeKind::Physical(_) => Some(64),
            TypeKind::Array { .. } => match self.pk_of(t)? {
                Repr::Pk(w, n) => Some((w as i64 * n) as u32),
                _ => None,
            },
            TypeKind::Record(_) => self.record_bits(t),
            _ => None,
        }
    }

    /// Field `i` of the value `v` (SV) of record type `t`, as a target: a
    /// member of the struct, or a part-select of the vector.
    pub(super) fn field_ref(&self, v: &str, t: TypeId, i: usize) -> String {
        match self.record_field_lo(t, i) {
            Some((lo, w)) => Self::bits(v, &lo.to_string(), w as i64),
            None => format!("{}.f{}", v, i),
        }
    }

    /// The same, as a value: a part-select is unsigned, an integer is not.
    pub(super) fn field_val(&mut self, v: &str, t: TypeId, i: usize, loc: &Loc) -> String {
        let s = self.field_ref(v, t, i);
        match self.field_storage(t).get(i) {
            Some(ft) if self.record_bits(t).is_some() => self.part_val(s, *ft, loc),
            _ => s,
        }
    }

    /// Part-select `s` as a value of type `t`.
    pub(super) fn part_val(&mut self, s: String, t: TypeId, loc: &Loc) -> String {
        match self.repr(t, loc) {
            Repr::I32 | Repr::I64 => format!("$signed({})", s),
            _ => s,
        }
    }

    /// Whether actual `h` of an `out` or `inout` parameter is a slice, or
    /// a field or an element that is a part-select.
    pub(super) fn is_part(&mut self, h: &HExpr) -> bool {
        match &h.kind {
            HExprKind::Slice(..) => true,
            HExprKind::Field(b, _) => self.record_bits(b.ty).is_some(),
            HExprKind::Index(b, _) => matches!(self.erepr(b), Repr::Pk(..)),
            _ => false,
        }
    }

    /// `h`, a name, as the target of an assignment.
    pub(super) fn target_text(&mut self, h: &HExpr) -> String {
        if let HExprKind::Field(b, i) = &h.kind {
            if let Some(s) = self.packed_field_expr(b, *i) {
                return s;
            }
            let v = self.ex(b);
            return self.field_ref(&v, b.ty, *i);
        }
        self.ex(h)
    }

    /// Bits `lo + w - 1 .. lo` of SV value `v`, `lo` an SV expression: one
    /// part-select, of `v`'s own base when `v` is a part-select already (SV
    /// has no select of one).
    pub(super) fn bits(v: &str, lo: &str, w: i64) -> String {
        let (base, lo) = match Self::part_select(v) {
            Some((base, at)) => (base, Self::bit_sum(at.to_string(), lo.to_string())),
            None => (v, lo.to_string()),
        };
        match lo.parse::<i64>() {
            Ok(lo) => format!("{}[{}:{}]", base, lo + w - 1, lo),
            Err(_) => format!("{}[{} +: {}]", base, lo, w),
        }
    }

    /// The `w` bits of `v` from bit `lo` up, written `[lo +: w]`; of `v`'s
    /// own base when `v` is a part-select already.
    fn bits_at(v: &str, lo: String, w: u32) -> String {
        match Self::part_select(v) {
            Some((base, at)) => {
                format!("{}[{} +: {}]", base, Self::bit_sum(at.to_string(), lo), w)
            }
            None => format!("{}[{} +: {}]", v, lo, w),
        }
    }

    /// The base and the low bit of `v` when it ends in a part-select as
    /// `bits` writes it (an index of an unpacked array is not one).
    pub(super) fn part_select(v: &str) -> Option<(&str, &str)> {
        let inner = v.strip_suffix(']')?;
        let (mut depth, mut open, mut quoted, mut esc) = (0i32, None, false, false);
        for (i, c) in v.char_indices() {
            match c {
                _ if esc => esc = false,
                '\\' if quoted => esc = true,
                '"' => quoted = !quoted,
                _ if quoted => {}
                '[' => {
                    if depth == 0 {
                        open = Some(i);
                    }
                    depth += 1;
                }
                ']' => depth -= 1,
                _ => {}
            }
        }
        let open = open?;
        let sel = &inner[open + 1..];
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if let Some((lo, w)) = sel.rsplit_once(" +: ")
            && digits(w)
        {
            return Some((&v[..open], lo));
        }
        match sel.split_once(':') {
            Some((hi, lo)) if digits(hi) && digits(lo) => Some((&v[..open], lo)),
            _ => None,
        }
    }

    /// The bits of static value `v` of type `t` in a packed record.
    fn value_bits(&self, v: &Value, t: TypeId) -> Option<String> {
        let int = |i: i64, w: u32| -> String {
            (0..w)
                .rev()
                .map(|k| if (i >> k) & 1 == 1 { '1' } else { '0' })
                .collect()
        };
        match (v, &self.d.types[self.base(t)].kind) {
            (Value::Enum(c), TypeKind::Enum(_)) => Some(int(*c as i64, self.field_bits(t)?)),
            (Value::Int(i) | Value::Phys(i), TypeKind::Integer | TypeKind::Physical(_)) => {
                Some(int(*i, self.field_bits(t)?))
            }
            (Value::Array(av), TypeKind::Array { .. }) => {
                let Repr::Pk(_, n) = self.pk_of(t)? else {
                    return None;
                };
                if av.elems.len() as i64 != n {
                    return None;
                }
                let e = self.d.element_subtype(t)?;
                av.elems.iter().map(|x| self.value_bits(x, e)).collect()
            }
            (Value::Record(vals), TypeKind::Record(_)) => {
                self.record_bits(t)?;
                let fields = self.field_storage(t);
                if fields.len() != vals.len() {
                    return None;
                }
                vals.iter()
                    .zip(fields)
                    .map(|(x, ft)| self.value_bits(x, ft))
                    .collect()
            }
            _ => None,
        }
    }

    /// The literal of a static record value stored as a vector.
    pub(super) fn record_value(&self, v: &Value, t: TypeId) -> Option<String> {
        self.value_bits(v, t).map(|b| Self::bits_lit(&b))
    }

    /// The literal of the bits `b` (binary digits).
    pub(super) fn bits_lit(b: &str) -> String {
        if b.bytes().all(|c| c == b'0') {
            return format!("{}'h0", b.len());
        }
        let pad = "0".repeat((4 - b.len() % 4) % 4) + b;
        let hex: String = pad
            .as_bytes()
            .chunks(4)
            .map(|c| {
                let v = c.iter().fold(0, |a, b| a * 2 + (b - b'0') as u32);
                std::char::from_digit(v, 16).unwrap_or('0')
            })
            .collect();
        format!("{}'h{}", b.len(), hex)
    }

    /// One packed record's default, field 0 at the left.
    pub(super) fn record_default_bits(&self, t: TypeId) -> Option<String> {
        self.record_bits(t)?;
        self.field_storage(t)
            .into_iter()
            .map(|ft| self.field_default_bits(ft))
            .collect()
    }

    pub(super) fn field_default_bits(&self, t: TypeId) -> Option<String> {
        match &self.d.types[self.base(t)].kind {
            TypeKind::Record(_) => self.record_default_bits(t),
            TypeKind::Array { .. } => {
                let Repr::Pk(_, n) = self.pk_of(t)? else {
                    return None;
                };
                let e = self.d.element_subtype(t)?;
                Some(self.field_default_bits(e)?.repeat(n as usize))
            }
            _ => {
                let left = self
                    .d
                    .scalar_range(t)
                    .map(|r| r.left)
                    .unwrap_or(Value::Int(0));
                let left = match (left, &self.d.types[self.base(t)].kind) {
                    (Value::Int(i), TypeKind::Enum(_)) => Value::Enum(i as u32),
                    (v, _) => v,
                };
                self.value_bits(&left, t)
            }
        }
    }

    /// `factor * (span - off)`, folded when `off` is a literal.
    pub(super) fn bit_mul(factor: u32, span: i64, off: &str) -> String {
        if let Ok(k) = off.parse::<i64>() {
            return (factor as i64 * (span - k)).to_string();
        }
        format!("{} * ({} - ({}))", factor, span, off)
    }

    pub(super) fn bit_sum(a: String, b: String) -> String {
        match (a.parse::<i64>(), b.parse::<i64>()) {
            (Ok(x), Ok(y)) => (x + y).to_string(),
            (Ok(0), _) => b,
            (_, Ok(0)) => a,
            _ => format!("({}) + ({})", a, b),
        }
    }

    /// The vector holding `rec` (`a(i)` of a packed record array) and the
    /// low bit of that element.
    fn packed_record_elem_loc(&mut self, rec: &HExpr) -> Option<(String, String)> {
        let HExprKind::Index(arr, idx) = &rec.kind else {
            return None;
        };
        if idx.len() != 1 {
            return None;
        }
        let (ew, n) = self.record_array_pack(arr.ty)?;
        let root = self.ex(arr);
        let i = self.ex(&idx[0]);
        let bnd = self.shape(arr).unwrap_or((n - 1, Dir::Downto, 0));
        let off = self.pk_off(&i, bnd, &idx[0].loc);
        Some((root, Self::bit_mul(ew, n - 1, &off)))
    }

    /// `a(i).f` as one part-select of the packed record array.
    pub(super) fn packed_field_expr(&mut self, rec: &HExpr, field: usize) -> Option<String> {
        let (shift, fw) = self.record_field_lo(rec.ty, field)?;
        let (root, elem_lo) = self.packed_record_elem_loc(rec)?;
        let lo = Self::bit_sum(elem_lo, shift.to_string());
        Some(Self::bits_at(&root, lo, fw))
    }

    /// `a(i).f(j)` as one part-select, when `f` is a packed array.
    pub(super) fn packed_field_elem_expr(&mut self, field_expr: &HExpr, ix: &HExpr) -> Option<String> {
        let HExprKind::Field(rec, fi) = &field_expr.kind else {
            return None;
        };
        let ft = self.field_storage(rec.ty).get(*fi).copied()?;
        let Repr::Pk(w, n) = self.pk_of(ft)? else {
            return None;
        };
        let (shift, _) = self.record_field_lo(rec.ty, *fi)?;
        let (root, elem_lo) = self.packed_record_elem_loc(rec)?;
        let field_lo = Self::bit_sum(elem_lo, shift.to_string());
        let i = self.ex(ix);
        let bnd = self.shape(field_expr).unwrap_or((n - 1, Dir::Downto, 0));
        let off = self.pk_off(&i, bnd, &ix.loc);
        let lo = Self::bit_sum(field_lo, Self::bit_mul(w, n - 1, &off));
        Some(Self::bits_at(&root, lo, w))
    }

    /// A variable or signal part that is one part-select of a packed
    /// record array.
    pub(super) fn packed_record_lvalue(&mut self, target: &HExpr) -> Option<String> {
        self.place = true;
        let t = match &target.kind {
            HExprKind::Field(b, i) => self.packed_field_expr(b, *i),
            HExprKind::Index(b, idx) if idx.len() == 1 => {
                self.packed_field_elem_expr(b, &idx[0])
            }
            _ => None,
        };
        self.place = false;
        t
    }

    /// Packed when `n` elements of `w` bits fit.
    fn pk_fits(w: u32, n: i64) -> bool {
        n >= 1 && n * w as i64 <= MAX_PK_BITS
    }

    /// The bounds of array subtype `t`: static, or folding in the active
    /// specialisation (`UNSIGNED(L_LEFT downto 0)` with L_LEFT a constant
    /// of the specialised formals).
    pub(super) fn type_bounds(&mut self, t: TypeId) -> Option<Bounds> {
        if let Some(b) = self.static_bounds(t) {
            return Some(b);
        }
        if self.spec_env.is_none() || self.ndims(t) != 1 {
            return None;
        }
        let cons = self.d.array_constraint(t)?;
        let r = cons.first()?.clone()?;
        self.range_bounds(&r)
    }

    /// `pk_of` with the active specialisation's bounds.
    pub(super) fn pk_of_env(&mut self, t: TypeId) -> Option<Repr> {
        if let Some(r) = self.pk_of(t) {
            return Some(r);
        }
        self.spec_env?;
        let b = self.base(t);
        let TypeKind::Array { index, .. } = &self.d.types[b].kind else {
            return None;
        };
        if index.len() != 1 {
            return None;
        }
        self.elem_bits(t)?;
        let n = bounds_len(self.type_bounds(t)?);
        self.pk_len(t, n)
    }

    pub(super) fn bounds_sv(&self, b: Bounds) -> (String, String, String) {
        (
            self.scalar_lit(&Value::Int(b.0), &Repr::I64),
            self.scalar_lit(&Value::Int(b.2), &Repr::I64),
            ((b.1 == Dir::Downto) as u8).to_string(),
        )
    }

    // ---- static bounds of expressions ------------------------------------------

    /// The static bounds of an array-valued expression (`None` when they
    /// are only known at run time).
    pub(super) fn shape(&mut self, h: &HExpr) -> Option<Bounds> {
        match &h.kind {
            HExprKind::Obj(o) => self.obj_bounds(*o),
            HExprKind::Lit(Value::Array(av)) => Some((av.left, av.dir, av.right)),
            HExprKind::Lit(_) => None,
            // A qualified expression keeps its operand's bounds (§9.3.5); a
            // conversion to a constrained subtype takes its bounds (§9.3.6).
            HExprKind::Qualified(x) => self.shape(x).or_else(|| self.type_bounds(h.ty)),
            HExprKind::Convert(x) => {
                if self.constrained_dim0(h.ty) {
                    self.type_bounds(h.ty)
                } else {
                    self.shape(x)
                }
            }
            HExprKind::Slice(_, r) => self.range_bounds(r),
            HExprKind::Call(s, args) => self.call_shape(*s, args, h),
            // The values' bounds, when they all have the same.
            HExprKind::Cond(arms, last) => {
                let b = self.shape(last)?;
                for (_, v) in arms {
                    if self.shape(v) != Some(b) {
                        return None;
                    }
                }
                Some(b)
            }
            HExprKind::ArrayAgg(items) => {
                if let Some(b) = self.type_bounds(h.ty) {
                    return Some(b);
                }
                // Positional: from the index subtype's left bound (§9.3.3.3).
                // An array of the aggregate's type gives all its elements.
                if items.iter().all(|(c, _)| c.is_empty()) && self.ndims(h.ty) == 1 {
                    let mut n = 0;
                    for (_, v) in items {
                        n += if self.d.agg_array_value(h.ty, v) {
                            bounds_len(self.shape(v)?)
                        } else {
                            1
                        };
                    }
                    let (il, idn) = self.index_left_dir(h.ty);
                    let dir = if idn { Dir::Downto } else { Dir::To };
                    return Some(bounds_from(il, dir, n));
                }
                None
            }
            _ => self.type_bounds(h.ty),
        }
    }

    /// The types of the fields of a record's struct: those of the record
    /// type's declaration (an unconstrained element is a struct of a
    /// dynamic array whatever the constraint of the record subtype, §5.3.3).
    pub(super) fn field_storage(&self, t: TypeId) -> Vec<TypeId> {
        match &self.d.types[self.base(t)].kind {
            TypeKind::Record(fields) => fields.iter().map(|(_, ft)| *ft).collect(),
            _ => Vec::new(),
        }
    }

    /// The type part `h` of a value is stored as (what `erepr` gives): a
    /// record field or an array element as declared, an unconstrained one
    /// a struct whatever the constraint of the subtype.
    pub(super) fn storage_type(&mut self, h: &HExpr) -> TypeId {
        if let HExprKind::Field(b, i) = &h.kind {
            return self.field_storage(b.ty).get(*i).copied().unwrap_or(h.ty);
        }
        if !matches!(self.erepr(h), Repr::Arr(..)) || matches!(self.repr(h.ty, &h.loc), Repr::Arr(..)) {
            return h.ty;
        }
        match &h.kind {
            HExprKind::Index(b, idx) => match &self.d.types[self.base(b.ty)].kind {
                TypeKind::Array { index, elem } if index.len() == idx.len() => *elem,
                _ => h.ty,
            },
            // A slice of such a part: stored as the part is.
            HExprKind::Slice(b, _) => self.storage_type(b),
            _ => h.ty,
        }
    }

    /// The type of the storage at a static path from type `t`: record
    /// fields as declared (see `field_storage`), elements as `elem_storage`.
    pub(super) fn path_storage_type(&self, t: TypeId, path: &[Sel]) -> Option<TypeId> {
        let mut cur = t;
        for s in path {
            cur = match s {
                Sel::Field(i) => *self.field_storage(cur).get(*i)?,
                Sel::Elem(_) => self.elem_storage(cur)?,
                Sel::Slice(..) => cur,
            };
        }
        Some(cur)
    }

    /// Whether the elements of array `t` may be stored packed: `fat_repr`
    /// stores them as the element type its type declares, so an element
    /// constraint of the object (`arr(0 to 1)(3 downto 0)` of an array of
    /// unconstrained vectors, §5.3.2.2) leaves them structs.
    pub(super) fn elem_packs(&self, t: TypeId) -> bool {
        match &self.d.types[self.base(t)].kind {
            TypeKind::Array { elem, .. } => self.ndims(*elem) == 0 || self.pk_of(*elem).is_some(),
            _ => true,
        }
    }

    /// The type the elements of array `t` are stored as: the element type
    /// its type declares when that is not packed (see `elem_packs`), else
    /// the element subtype.
    pub(super) fn elem_storage(&self, t: TypeId) -> Option<TypeId> {
        if !self.elem_packs(t)
            && let TypeKind::Array { elem, .. } = &self.d.types[self.base(t)].kind
        {
            return Some(*elem);
        }
        self.d.element_subtype(t)
    }

    /// Whether the first dimension of array subtype `t` is constrained
    /// (statically or not).
    pub(super) fn constrained_dim0(&self, t: TypeId) -> bool {
        self.d
            .array_constraint(t)
            .is_some_and(|c| c.first().is_some_and(|r| r.is_some()))
    }

    /// The static bounds of a range.
    pub(super) fn range_bounds(&mut self, r: &HRange) -> Option<Bounds> {
        if let Some(sr) = &r.static_val {
            return Some((sr.left.as_i64()?, sr.dir, sr.right.as_i64()?));
        }
        if let Some((o, dim, rev)) = &r.of_obj {
            let b = if *dim == 0 {
                self.shape(o)?
            } else {
                let sr = self.static_dim(o.ty, *dim)?;
                (sr.left.as_i64()?, sr.dir, sr.right.as_i64()?)
            };
            return Some(if *rev {
                let d = if b.1 == Dir::To { Dir::Downto } else { Dir::To };
                (b.2, d, b.0)
            } else {
                b
            });
        }
        let l = self.eval_env(&r.left)?.as_i64()?;
        let rr = self.eval_env(&r.right)?.as_i64()?;
        Some((l, r.dir, rr))
    }

    /// The bounds of the array a signal or variable object names.
    pub(super) fn obj_bounds(&self, o: ObjId) -> Option<Bounds> {
        if let Some(b) = self.env_bounds(o) {
            return Some(b);
        }
        let info = &self.d.objects[o];
        if self.obj_is_sig(o)
            && let Some(r) = self.lookup_sig(self.inst, o)
        {
            return self.sigref_bounds(&r, info.ty);
        }
        self.static_bounds(info.ty)
    }

    /// Whether object `o` reads a signal of the flattened design (a
    /// signal, a port, or a signal parameter bound to its actual).
    pub(super) fn obj_is_sig(&self, o: ObjId) -> bool {
        match self.d.objects[o].kind {
            ObjKind::Signal | ObjKind::Port(_) => true,
            ObjKind::Param(ObjClass::Signal, _) => self.lookup_sig(self.inst, o).is_some(),
            _ => false,
        }
    }

    /// The bounds of the signal (part) a formal of subtype `formal_ty`
    /// names: the formal's when constrained, else the part's (§6.5.6.3).
    fn sigref_bounds(&self, r: &SigRef, formal_ty: TypeId) -> Option<Bounds> {
        if let Some(b) = self.static_bounds(formal_ty) {
            return Some(b);
        }
        let path: &[Sel] = match &r.part {
            Part::Whole => &[],
            Part::Path(p) => p.as_slice(),
        };
        match path.last() {
            Some(Sel::Slice(off, len)) => {
                let st = self.path_type(self.sigs[r.sig].ty, &path[..path.len() - 1])?;
                let (al, adir, _) = self.static_bounds(st)?;
                let l = match adir {
                    Dir::To => al + off,
                    Dir::Downto => al - off,
                };
                Some(bounds_from(l, adir, *len))
            }
            _ => self.static_bounds(self.path_type(self.sigs[r.sig].ty, path)?),
        }
    }

    /// The static bounds of the result of a call (§9.2.5 for `&`, the
    /// array operand's for the logical operators).
    fn call_shape(&mut self, s: SubId, args: &[HExpr], h: &HExpr) -> Option<Bounds> {
        let info = &self.d.subprograms[s];
        let Some(Builtin::Op(op)) = info.builtin.clone() else {
            // A specialised copy: its result's bounds.
            if info.builtin.is_none()
                && let Some(k) = self.try_specialise(s, args)
                && let Some(b) = self.pspecs[k].ret_bounds
            {
                return Some(b);
            }
            return self.type_bounds(h.ty);
        };
        match op.as_str() {
            "and" | "or" | "nand" | "nor" | "xor" | "xnor" | "not" => {
                let arr = args.iter().find(|a| self.ndims(a.ty) == 1)?.clone();
                self.shape(&arr)
            }
            "&" => {
                let arrs = self.cat_arrays(s, h.ty);
                let (il, idn) = self.index_left_dir(h.ty);
                let idir = if idn { Dir::Downto } else { Dir::To };
                match (arrs[0], arrs[1]) {
                    (true, true) => {
                        let sa = self.shape(&args[0])?;
                        let (na, nb) = (bounds_len(sa), self.arr_len(&args[1])?);
                        if na + nb == 0 || self.is_moving(&args[0]) {
                            return None;
                        }
                        if na == 0 {
                            return self.shape(&args[1]).filter(|_| !self.is_moving(&args[1]));
                        }
                        Some(bounds_from(sa.0, sa.1, na + nb))
                    }
                    (true, false) => {
                        let sa = self.shape(&args[0])?;
                        if self.is_moving(&args[0]) {
                            return None;
                        }
                        let na = bounds_len(sa);
                        let (l, d) = if na == 0 { (il, idir) } else { (sa.0, sa.1) };
                        Some(bounds_from(l, d, na + 1))
                    }
                    (false, true) => {
                        let nb = self.arr_len(&args[1])?;
                        Some(bounds_from(il, idir, nb + 1))
                    }
                    (false, false) => Some(bounds_from(il, idir, 2)),
                }
            }
            _ => self.type_bounds(h.ty),
        }
    }

    /// Which operands of the concatenation `s` of result type `t` are
    /// arrays of that type; another one is an element, maybe an array
    /// itself (§9.2.5).
    pub(super) fn cat_arrays(&self, s: SubId, t: TypeId) -> [bool; 2] {
        let params = &self.d.subprograms[s].params;
        [0, 1].map(|k| self.base(self.d.objects[params[k]].ty) == self.base(t))
    }

    // ---- slices at a run-time offset -------------------------------------------------

    /// The length of slice `r` of packed value `b` when it is the same for
    /// every offset, and the bounds are not static (`v(8*i + 7 downto
    /// 8*i)`). `None` as well for a null slice and for one that cannot lie
    /// in `b`: those keep the checks of the struct.
    fn moving_len(&mut self, b: &HExpr, r: &HRange) -> Option<i64> {
        if r.of_obj.is_some() || self.range_bounds(r).is_some() {
            return None;
        }
        self.pack_elem(self.d.element_subtype(b.ty)?)?;
        let bb = self.shape(b)?;
        if bb.1 != r.dir || self.is_moving(b) {
            return None;
        }
        let (left, lc) = self.linear(&r.left)?;
        let (right, rc) = self.linear(&r.right)?;
        let n = match r.dir {
            Dir::To => rc.checked_sub(lc)?,
            Dir::Downto => lc.checked_sub(rc)?,
        }
        .checked_add(1)?;
        (left == right && n >= 1 && n <= bounds_len(bb)).then_some(n)
    }

    /// Integer expression `h` as a sum: terms (`pure_key`) with their
    /// factors, and a constant.
    fn linear(&mut self, h: &HExpr) -> Option<(BTreeMap<String, i64>, i64)> {
        if !self.d.is_integer(self.base(h.ty)) {
            return None;
        }
        if let Some(v) = self.eval_env(h) {
            return Some((BTreeMap::new(), v.as_i64()?));
        }
        // `a + k * b`.
        let sum = |a: (BTreeMap<String, i64>, i64), k: i64, b: (BTreeMap<String, i64>, i64)| {
            let (mut terms, c) = a;
            for (t, f) in b.0 {
                let e = terms.entry(t).or_insert(0);
                *e = e.checked_add(f.checked_mul(k)?)?;
            }
            terms.retain(|_, f| *f != 0);
            Some((terms, c.checked_add(b.1.checked_mul(k)?)?))
        };
        let zero = (BTreeMap::new(), 0);
        match &h.kind {
            HExprKind::Qualified(x) => return self.linear(x),
            HExprKind::Call(s, args) => {
                if let Some(Builtin::Op(op)) = self.d.subprograms[*s].builtin.clone() {
                    match (op.as_str(), args.as_slice()) {
                        ("+", [a]) => return self.linear(a),
                        ("-", [a]) => return sum(zero, -1, self.linear(a)?),
                        ("+", [a, b]) => return sum(self.linear(a)?, 1, self.linear(b)?),
                        ("-", [a, b]) => return sum(self.linear(a)?, -1, self.linear(b)?),
                        ("*", [a, b]) => {
                            let (x, y) = (self.linear(a)?, self.linear(b)?);
                            if x.0.is_empty() {
                                return sum(zero, x.1, y);
                            }
                            if y.0.is_empty() {
                                return sum(zero, y.1, x);
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        Some((BTreeMap::from([(self.pure_key(h)?, 1)]), 0))
    }

    /// A text equal for two expressions only if they have the same value in
    /// one evaluation: the same operations on the same objects. `None` for
    /// what may differ from call to call (§4.3) or is not covered.
    fn pure_key(&self, h: &HExpr) -> Option<String> {
        let list = |xs: &[HExpr]| -> Option<String> {
            Some(
                xs.iter()
                    .map(|x| self.pure_key(x))
                    .collect::<Option<Vec<_>>>()?
                    .join(","),
            )
        };
        Some(match &h.kind {
            HExprKind::Lit(v) => format!("{:?}", v),
            HExprKind::Obj(o) => format!("o{}", o),
            HExprKind::Qualified(x) => self.pure_key(x)?,
            HExprKind::Convert(x) => format!("t{}({})", h.ty, self.pure_key(x)?),
            HExprKind::Field(b, i) => format!("{}.{}", self.pure_key(b)?, i),
            HExprKind::Index(b, idx) => format!("{}[{}]", self.pure_key(b)?, list(idx)?),
            HExprKind::Slice(b, r) if r.of_obj.is_none() => format!(
                "{}[{} {:?} {}]",
                self.pure_key(b)?,
                self.pure_key(&r.left)?,
                r.dir,
                self.pure_key(&r.right)?
            ),
            HExprKind::Call(s, args) => {
                let info = &self.d.subprograms[*s];
                let same = match &info.builtin {
                    None => info.is_function && info.pure,
                    Some(b) => matches!(b, Builtin::Op(_) | Builtin::MinMax(_)),
                };
                if !same {
                    return None;
                }
                format!("f{}({})", s, list(args)?)
            }
            _ => return None,
        })
    }

    /// The element bits and length of `h` when it is packed but its bounds
    /// are only known at run time: a slice of constant length
    /// (`moving_len`), converted or not, or a concatenation starting with
    /// one (§9.2.5: the result has the left operand's bounds).
    fn moving_repr(&mut self, h: &HExpr) -> Option<(u32, i64)> {
        let (w, n) = match &h.kind {
            HExprKind::Qualified(x) => return self.moving_repr(x),
            HExprKind::Convert(x) if self.ndims(h.ty) == 1 && !self.constrained_dim0(h.ty) => {
                return self.moving_repr(x);
            }
            HExprKind::Slice(b, r) => {
                let Repr::Pk(w, _) = self.erepr(b) else {
                    return None;
                };
                (w, self.moving_len(b, r)?)
            }
            HExprKind::Call(s, args)
                if matches!(&self.d.subprograms[*s].builtin, Some(Builtin::Op(op)) if op == "&")
                    && self.cat_arrays(*s, h.ty)[0] =>
            {
                let (w, na) = self.moving_repr(&args[0])?;
                let nb = if self.cat_arrays(*s, h.ty)[1] {
                    self.arr_len(&args[1])?
                } else {
                    1
                };
                (w, na + nb)
            }
            _ => return None,
        };
        Self::pk_fits(w, n).then_some((w, n))
    }

    pub(super) fn is_moving(&mut self, h: &HExpr) -> bool {
        self.moving_repr(h).is_some()
    }

    /// The struct of an `is_moving` value, with its bounds.
    fn moving_fat(&mut self, h: &HExpr) -> String {
        match &h.kind {
            HExprKind::Qualified(x) | HExprKind::Convert(x) => self.moving_fat(x),
            HExprKind::Slice(b, r) => self.slice_fat(b, r, h),
            HExprKind::Call(_, args) => self.cat_fat(args, h),
            _ => unreachable!("not a moving slice"),
        }
    }

    /// The SV bounds (left, right, downto) of an array value: the static
    /// ones, or those of a slice of constant length.
    pub(super) fn bounds_of(&mut self, h: &HExpr) -> Option<(String, String, String)> {
        if self.is_moving(h) {
            let mut x = h;
            while let HExprKind::Qualified(y) | HExprKind::Convert(y) = &x.kind {
                x = y;
            }
            return match &x.kind {
                HExprKind::Slice(_, r) => Some(self.range_parts(r)),
                _ => None,
            };
        }
        self.shape(h).map(|b| self.bounds_sv(b))
    }

    /// The number of elements of an array value, when it is static.
    pub(super) fn arr_len(&mut self, h: &HExpr) -> Option<i64> {
        if let Some(b) = self.shape(h) {
            return Some(bounds_len(b));
        }
        match self.erepr(h) {
            Repr::Pk(_, n) => Some(n),
            _ => None,
        }
    }

    // ---- representation of expressions ---------------------------------------------

    /// The representation of an expression's value: packed when the
    /// lowering produces a packed vector for it.
    pub(super) fn erepr(&mut self, h: &HExpr) -> Repr {
        match &h.kind {
            HExprKind::Obj(o) => {
                if let Some(v) = &self.d.objects[*o].static_val
                    && matches!(self.d.objects[*o].kind, ObjKind::Generic)
                    && matches!(v, Value::Array(_))
                {
                    return self.repr(h.ty, &h.loc);
                }
                self.obj_repr(*o, &h.loc)
            }
            HExprKind::Lit(Value::Array(_)) => self.shape_repr(h),
            HExprKind::Qualified(x) => self.erepr(x),
            HExprKind::Convert(x) => {
                if self.ndims(h.ty) != 1 || self.constrained_dim0(h.ty) {
                    self.repr(h.ty, &h.loc)
                } else {
                    self.erepr(x)
                }
            }
            HExprKind::Slice(b, r) => match self.erepr(b) {
                Repr::Pk(w, _) => {
                    let n = if self.is_moving(b) {
                        None
                    } else {
                        self.range_bounds(r)
                            .map(bounds_len)
                            .or_else(|| self.moving_len(b, r))
                    };
                    match n {
                        Some(n) if Self::pk_fits(w, n) => Repr::Pk(w, n),
                        _ => self.fat_repr(h.ty, &h.loc),
                    }
                }
                r => r,
            },
            HExprKind::Call(s, args) => self.call_repr(*s, args, h),
            HExprKind::Cond(..) => self.cond_repr(h),
            HExprKind::ArrayAgg(_) => self.shape_repr(h),
            // An element: as its array stores it. An element of an
            // unconstrained element type is a struct whatever the
            // subtype's element constraint (`(open)(7 downto 0)`), as a
            // record field is.
            HExprKind::Index(b, idx) => {
                let mut r = self.erepr(b);
                for _ in idx {
                    match r {
                        Repr::Arr(_, er) => r = *er,
                        _ => return self.repr(h.ty, &h.loc),
                    }
                }
                r
            }
            // A field: the struct member's representation.
            HExprKind::Field(b, i) => match self.field_storage(b.ty).get(*i) {
                Some(ft) => self.repr(*ft, &h.loc),
                None => self.repr(h.ty, &h.loc),
            },
            _ => self.repr(h.ty, &h.loc),
        }
    }

    /// Packed when the expression's bounds are static and its element
    /// packs, else the struct of its type.
    pub(super) fn shape_repr(&mut self, h: &HExpr) -> Repr {
        if self.elem_bits(h.ty).is_some()
            && let Some(b) = self.shape(h)
            && let Some(r) = self.pk_len(h.ty, bounds_len(b))
        {
            return r;
        }
        self.fat_repr(h.ty, &h.loc)
    }

    /// The representation of a signal or variable object: a signal's is
    /// its signal's (a port shares its actual's signal, a formal
    /// associated with a slice reads that slice).
    pub(super) fn obj_repr(&mut self, o: ObjId, loc: &Loc) -> Repr {
        if let Some(r) = self.env_repr(o, loc) {
            return r;
        }
        let ty = self.d.objects[o].ty;
        if self.obj_is_sig(o)
            && let Some(r) = self.lookup_sig(self.inst, o)
        {
            let sty = self.sigs[r.sig].ty;
            let (path, slice): (&[Sel], Option<i64>) = match &r.part {
                Part::Whole => (&[], None),
                Part::Path(p) => match p.last() {
                    Some(Sel::Slice(_, len)) => (&p[..p.len() - 1], Some(*len)),
                    _ => (p.as_slice(), None),
                },
            };
            if let Some(pt) = self.path_storage_type(sty, path) {
                let r = self.repr(pt, loc);
                return match (slice, r) {
                    (Some(len), Repr::Pk(w, _)) => {
                        if Self::pk_fits(w, len) {
                            Repr::Pk(w, len)
                        } else {
                            self.fat_repr(ty, loc)
                        }
                    }
                    (_, r) => r,
                };
            }
        }
        self.repr(ty, loc)
    }

    fn call_repr(&mut self, s: SubId, args: &[HExpr], h: &HExpr) -> Repr {
        let info = &self.d.subprograms[s];
        match info.builtin.clone() {
            Some(Builtin::Op(op)) => match op.as_str() {
                "and" | "or" | "nand" | "nor" | "xor" | "xnor" | "not" | "&"
                    if self.ndims(h.ty) == 1 =>
                {
                    // Native on packed operands of one length; else the
                    // struct helpers.
                    if op == "&" {
                        return match self.moving_repr(h) {
                            Some((w, n)) => Repr::Pk(w, n),
                            None => self.shape_repr(h),
                        };
                    }
                    // The result has the left operand's bounds.
                    if args
                        .iter()
                        .any(|a| self.ndims(a.ty) == 1 && self.is_moving(a))
                    {
                        return self.fat_repr(h.ty, &h.loc);
                    }
                    let arrs: Vec<Repr> = args
                        .iter()
                        .filter(|a| self.ndims(a.ty) == 1)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .map(|a| self.erepr(a))
                        .collect();
                    match arrs.as_slice() {
                        [Repr::Pk(w, n)] => Repr::Pk(*w, *n),
                        [Repr::Pk(w, n), Repr::Pk(w2, n2)] if w == w2 && n == n2 => {
                            Repr::Pk(*w, *n)
                        }
                        _ => self.fat_repr(h.ty, &h.loc),
                    }
                }
                _ => self.repr(h.ty, &h.loc),
            },
            None => {
                if let Some(k) = self.try_specialise(s, args)
                    && let Some(r) = self.pspecs[k].ret.clone()
                {
                    return r;
                }
                self.repr(h.ty, &h.loc)
            }
            _ => self.repr(h.ty, &h.loc),
        }
    }

    /// The representation of a conditional expression (VHDL-2019): its
    /// values', when they all have the same (and packed ones the same
    /// bounds), else the struct of its type, which every value converts to.
    fn cond_repr(&mut self, h: &HExpr) -> Repr {
        let HExprKind::Cond(arms, last) = &h.kind else {
            return self.repr(h.ty, &h.loc);
        };
        let r0 = self.erepr(last);
        let s0 = self.shape(last);
        let moving = self.is_moving(last);
        for (_, v) in arms {
            let r = self.erepr(v);
            if r != r0
                || matches!(r0, Repr::Pk(..))
                    && (moving || self.is_moving(v) || self.shape(v) != s0)
            {
                return if self.ndims(h.ty) == 0 {
                    self.repr(h.ty, &h.loc)
                } else {
                    self.fat_repr(h.ty, &h.loc)
                };
            }
        }
        r0
    }

    // ---- conversions -----------------------------------------------------------------

    /// The expression as representation `to`.
    pub(super) fn ex_as(&mut self, h: &HExpr, to: &Repr) -> String {
        if matches!(to, Repr::Arr(..)) && self.is_moving(h) {
            return self.moving_fat(h);
        }
        let v = self.ex(h);
        let from = self.erepr(h);
        if from == *to {
            return v;
        }
        let b = if matches!(from, Repr::Pk(..)) {
            self.shape(h).map(|b| self.bounds_sv(b))
        } else {
            None
        };
        self.coerce(v, &from, to, b, &h.loc)
    }

    /// The expression as the struct representation of its type.
    pub(super) fn ex_fat(&mut self, h: &HExpr) -> String {
        let to = self.fat_repr(h.ty, &h.loc);
        self.ex_as(h, &to)
    }

    /// Value `v` of representation `from` as representation `to`. A packed
    /// value becoming a struct takes bounds `b` (SV: left, right, downto);
    /// a struct becoming packed must have the packed length (a bound check
    /// failure otherwise, §14.7.3.1).
    pub(super) fn coerce(
        &mut self,
        v: String,
        from: &Repr,
        to: &Repr,
        b: Option<(String, String, String)>,
        loc: &Loc,
    ) -> String {
        if from == to {
            return v;
        }
        let (f, line, _) = self.file_line(loc);
        match (from, to) {
            (Repr::Pk(w, n), Repr::Arr(name, _)) => {
                let (l, r, dn) = b.unwrap_or_else(|| {
                    self.bounds_sv((*n - 1, Dir::Downto, 0))
                });
                let fname = self.pk_to_fat_fn(name, *w, *n);
                format!(
                    "{}({}, {}, {}, {}, {}, {})",
                    fname,
                    v,
                    l,
                    r,
                    dn,
                    sv_string(&f),
                    line
                )
            }
            (Repr::Arr(name, _), Repr::Pk(w, n)) => {
                let fname = self.fat_to_pk_fn(name, *w, *n);
                format!("{}({}, {}, {})", fname, v, sv_string(&f), line)
            }
            (Repr::Pk(w1, _), Repr::Pk(w2, n2)) if w1 == w2 => {
                // Lengths differ: a bound check failure where it is used.
                let fname = self.pk_fail_fn(*w2, *n2);
                format!("{}({}, {})", fname, sv_string(&f), line)
            }
            _ => {
                self.err(
                    loc,
                    format!(
                        "internal: no conversion from {} to {}",
                        from.sv(),
                        to.sv()
                    ),
                );
                v
            }
        }
    }

    /// The function making struct `name` from a packed vector, with bounds
    /// of the packed length.
    fn pk_to_fat_fn(&mut self, name: &str, w: u32, n: i64) -> String {
        let fname = format!("{}_pk{}_{}", name, w, n);
        if self.pk_fns.insert(fname.clone()) {
            let elem = self.arr_elem_sv(name);
            let _ = write!(
                self.type_defs,
                "  function automatic {name} {f}(bit [{hi}:0] vh_v, longint vh_l, longint vh_r, bit vh_dn, string file, int line);\n    {elem} vh_t[];\n    if (vh_len(vh_l, vh_r, vh_dn) != {n}) vh_fatal($sformatf(\"bound check failure at %s:%0d\", file, line));\n    vh_t = new[{n}];\n    for (int vh_i = 0; vh_i < {n}; vh_i++) vh_t[vh_i] = vh_v[{w} * ({m} - vh_i) +: {w}];\n    return {name}_mk(vh_l, vh_r, vh_dn, vh_t);\n  endfunction\n",
                name = name,
                f = fname,
                hi = w as i64 * n - 1,
                elem = elem,
                n = n,
                w = w,
                m = n - 1
            );
        }
        fname
    }

    /// The function packing struct `name` (checked to have `n` elements).
    fn fat_to_pk_fn(&mut self, name: &str, w: u32, n: i64) -> String {
        let fname = format!("vh_pk{}_{}_{}", w, n, name);
        if self.pk_fns.insert(fname.clone()) {
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{hi}:0] {f}({name} vh_a, string file, int line);\n    bit [{hi}:0] vh_v;\n    if (vh_a.d.size() != {n}) begin vh_fatal($sformatf(\"bound check failure at %s:%0d\", file, line)); return vh_v; end\n    for (int vh_i = 0; vh_i < {n}; vh_i++) vh_v[{w} * ({m} - vh_i) +: {w}] = vh_a.d[vh_i];\n    return vh_v;\n  endfunction\n",
                name = name,
                f = fname,
                hi = w as i64 * n - 1,
                n = n,
                w = w,
                m = n - 1
            );
        }
        fname
    }

    /// A packed value of the wrong length: the bound check failure.
    pub(super) fn pk_fail_fn(&mut self, w: u32, n: i64) -> String {
        let fname = format!("vh_pkbad{}_{}", w, n);
        if self.pk_fns.insert(fname.clone()) {
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{hi}:0] {f}(string file, int line);\n    vh_fatal($sformatf(\"bound check failure at %s:%0d\", file, line));\n    return 0;\n  endfunction\n",
                f = fname,
                hi = w as i64 * n - 1
            );
        }
        fname
    }

    /// The function storing element `e` at offset `off` of a packed value
    /// (`v = f(v, off, e)`): by mask arithmetic, which the simulator's
    /// compiled tier accepts in a function body where a part-select store
    /// into a local is not.
    pub(super) fn pk_set_fn(&mut self, w: u32, n: i64) -> String {
        let fname = format!("vh_pkset{}_{}", w, n);
        if self.pk_fns.insert(fname.clone()) {
            let hi = w as i64 * n - 1;
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{hi}:0] {f}(bit [{hi}:0] vh_v, longint vh_off, {et} vh_e);\n    bit [{hi}:0] vh_ve, vh_m;\n    int vh_sh;\n    vh_sh = {w} * ({m} - vh_off);\n    vh_ve = vh_e;\n    vh_m = 0;\n    vh_m = ~vh_m;\n    vh_m = vh_m >> {rest};\n    return (vh_v & ~(vh_m << vh_sh)) | ((vh_ve & vh_m) << vh_sh);\n  endfunction\n",
                hi = hi,
                f = fname,
                w = w,
                m = n - 1,
                rest = hi + 1 - w as i64,
                et = Self::elem_arg_sv(w)
            );
        }
        fname
    }

    /// The function storing `len` elements from offset `off` of a packed
    /// value (`v = f(v, off, part)`).
    pub(super) fn pk_put_fn(&mut self, w: u32, n: i64, len: i64) -> String {
        let fname = format!("vh_pkput{}_{}_{}", w, n, len);
        if self.pk_fns.insert(fname.clone()) {
            let hi = w as i64 * n - 1;
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{hi}:0] {f}(bit [{hi}:0] vh_v, longint vh_off, bit [{phi}:0] vh_p);\n    bit [{hi}:0] vh_vp, vh_m;\n    int vh_sh;\n    vh_sh = {w} * ({n} - vh_off - {len});\n    vh_vp = vh_p;\n    vh_m = 0;\n    vh_m = ~vh_m;\n    vh_m = vh_m >> {rest};\n    return (vh_v & ~(vh_m << vh_sh)) | ((vh_vp & vh_m) << vh_sh);\n  endfunction\n",
                hi = hi,
                f = fname,
                phi = w as i64 * len - 1,
                w = w,
                n = n,
                len = len,
                rest = hi + 1 - w as i64 * len
            );
        }
        fname
    }

    /// The function storing `len` elements from index `i` of a packed value
    /// with bounds `l..r` (`v = f(v, i, part, l, r, dn, file, line)`), with
    /// the checks of the struct's `_put`.
    pub(super) fn pk_put_at_fn(&mut self, w: u32, n: i64, len: i64) -> String {
        let fname = format!("vh_pkputx{}_{}_{}", w, n, len);
        if self.pk_fns.insert(fname.clone()) {
            let put = self.pk_put_fn(w, n, len);
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{hi}:0] {f}(bit [{hi}:0] vh_v, longint vh_i, bit [{phi}:0] vh_p, longint vh_l, longint vh_r, bit vh_dn, string file, int line);\n    longint vh_off;\n    vh_off = vh_ix(vh_i, vh_l, vh_r, vh_dn, file, line);\n    if (vh_off + {len} > {n}) begin vh_fatal($sformatf(\"bound check failure at %s:%0d\", file, line)); return vh_v; end\n    return {put}(vh_v, vh_off, vh_p);\n  endfunction\n",
                hi = w as i64 * n - 1,
                f = fname,
                phi = w as i64 * len - 1,
                len = len,
                n = n,
                put = put
            );
        }
        fname
    }

    /// The SV type of an element argument of `w` bits.
    fn elem_arg_sv(w: u32) -> String {
        if w <= 8 {
            "byte unsigned".into()
        } else {
            format!("bit [{}:0]", w - 1)
        }
    }

    /// Concatenation helpers on packed values: an element with a vector
    /// (`ea`), a vector with an element (`ae`), two elements (`ee`).
    pub(super) fn pk_cat_fn(&mut self, kind: &str, w: u32, n: i64) -> String {
        let fname = format!("vh_cat_{}{}_{}", kind, w, n);
        if self.pk_fns.insert(fname.clone()) {
            let hi = w as i64 * n - 1;
            let et = Self::elem_arg_sv(w);
            let body = match kind {
                "e" => format!("({et} vh_e);\n    return vh_e[{w1}:0];", w1 = w - 1),
                "ea" => format!(
                    "({et} vh_e, bit [{hi}:0] vh_a);\n    return {{vh_e[{w1}:0], vh_a}};",
                    hi = hi,
                    w1 = w - 1
                ),
                "ae" => format!(
                    "(bit [{hi}:0] vh_a, {et} vh_e);\n    return {{vh_a, vh_e[{w1}:0]}};",
                    hi = hi,
                    w1 = w - 1
                ),
                _ => format!(
                    "({et} vh_e, {et} vh_f);\n    return {{vh_e[{w1}:0], vh_f[{w1}:0]}};",
                    w1 = w - 1
                ),
            };
            let out_n = match kind {
                "ee" => 2,
                "e" => 1,
                _ => n + 1,
            };
            let _ = write!(
                self.type_defs,
                "  function automatic bit [{ohi}:0] {f}{body}\n  endfunction\n",
                ohi = w as i64 * out_n - 1,
                f = fname,
                body = body
            );
        }
        fname
    }

    // ---- packed values ---------------------------------------------------------------

    /// A packed literal of element positions `codes` (left to right).
    pub(super) fn pk_lit(w: u32, codes: &[u32]) -> String {
        let mut bits = String::with_capacity(codes.len() * w as usize);
        for c in codes {
            for k in (0..w).rev() {
                bits.push(if (c >> k) & 1 == 1 { '1' } else { '0' });
            }
        }
        let total = codes.len() as u32 * w;
        if w == 4 {
            let hex: String = codes
                .iter()
                .map(|c| std::char::from_digit(*c & 15, 16).unwrap_or('0'))
                .collect();
            return format!("{}'h{}", total, hex);
        }
        format!("{}'b{}", total, bits)
    }

    /// The packed literal of array value `av` of type `t`, elements of `w`
    /// bits (`None` when an element is not a static value of its type).
    pub(super) fn pk_value(&self, w: u32, av: &ArrayValue, t: TypeId) -> Option<String> {
        if self.elem_composite(t) {
            let e = self.d.element_subtype(t)?;
            let bits: Option<String> = av.elems.iter().map(|v| self.value_bits(v, e)).collect();
            return bits.map(|b| Self::bits_lit(&b));
        }
        let codes: Vec<u32> = av
            .elems
            .iter()
            .map(|e| match e {
                Value::Enum(c) => Some(*c),
                Value::Int(i) => Some(*i as u32),
                _ => None,
            })
            .collect::<Option<_>>()?;
        Some(Self::pk_lit(w, &codes))
    }

    /// Element at offset `off` (SV, 0 for the left element) of packed
    /// value `v` of `n` elements of `w` bits.
    pub(super) fn pk_sel(v: &str, w: u32, n: i64, off: &str) -> String {
        match lit_i64(off) {
            Some(k) => Self::pk_part(v, w, n, k, 1),
            None => Self::bits(v, &Self::bit_mul(w, n - 1, off), w as i64),
        }
    }

    /// `len` elements from offset `off` (static) of packed value `v`.
    pub(super) fn pk_part(v: &str, w: u32, n: i64, off: i64, len: i64) -> String {
        let lo = w as i64 * (n - off - len);
        Self::bits(v, &lo.to_string(), w as i64 * len)
    }

    /// `len` elements of packed value `v` from the offset `off` (SV).
    pub(super) fn pk_part_at(v: &str, w: u32, n: i64, off: &str, len: i64) -> String {
        Self::bits(
            v,
            &format!("{} * ({} - {})", w, n - len, off),
            w as i64 * len,
        )
    }

    /// The offset of index `i` (SV) in an array with static bounds `b`,
    /// checked (§8.4): a constant for a static index in range.
    pub(super) fn pk_off(&mut self, i: &str, b: Bounds, loc: &Loc) -> String {
        let (l, dir, r) = b;
        if let Some(iv) = lit_i64(i) {
            let (lo, hi) = if dir == Dir::To { (l, r) } else { (r, l) };
            if iv >= lo && iv <= hi {
                return match dir {
                    Dir::To => iv - l,
                    Dir::Downto => l - iv,
                }
                .to_string();
            }
        }
        let (ls, rs, dn) = self.bounds_sv(b);
        let (f, line, _) = self.file_line(loc);
        format!(
            "vh_ix({}, {}, {}, {}, {}, {})",
            i,
            ls,
            rs,
            dn,
            sv_string(&f),
            line
        )
    }

    /// Whether an SV expression can be selected from (a name, a member or
    /// an element of one), rather than a call or a literal.
    pub(super) fn selectable(s: &str) -> bool {
        !s.contains('(') && !s.contains('{') && !s.contains('\'') && !s.contains(' ')
    }

    /// `v` as a value to take a part-select of (`bits`): a temporary when
    /// it is not a name.
    pub(super) fn as_selectable(&mut self, v: String, r: &Repr) -> String {
        if Self::is_name(&v) {
            return v;
        }
        self.as_tmp(v, &r.sv())
    }

    /// Whether SV text `s` is a name: an identifier, then members, elements
    /// and part-selects.
    fn is_name(s: &str) -> bool {
        let (mut depth, mut quoted, mut esc) = (0i32, false, false);
        for (i, c) in s.char_indices() {
            match c {
                _ if esc => esc = false,
                '\\' if quoted => esc = true,
                '"' if depth > 0 => quoted = !quoted,
                _ if quoted => {}
                '[' if i > 0 => depth += 1,
                ']' if depth > 0 => depth -= 1,
                _ if depth > 0 => {}
                c if c == '_' || c.is_ascii_alphabetic() => {}
                c if i > 0 && (c == '.' || c.is_ascii_digit()) => {}
                _ => return false,
            }
        }
        !s.is_empty() && depth == 0
    }

    /// `v` stored in a temporary of SV type `sv_ty` before the statement.
    pub(super) fn as_tmp(&mut self, v: String, sv_ty: &str) -> String {
        self.tmp += 1;
        let n = format!("vh_e{}", self.tmp);
        self.pre_stmts
            .push((n.clone(), sv_ty.to_string(), format!("{} = {};", n, v)));
        n
    }

    /// The SV selection of a static path from a value of type `t`: the
    /// selection text, a trailing slice (offset, length) and the subtype
    /// reached (the array's, for a slice).
    pub(super) fn path_sv(&mut self, t: TypeId, path: &[Sel], loc: &Loc) -> (String, Option<(i64, i64)>, TypeId) {
        let mut out = String::new();
        let mut cur = t;
        // Whether `cur` is stored as its own representation (an element of
        // an array of unconstrained arrays is a struct, see `elem_packs`).
        let mut packs = true;
        for s in path {
            match s {
                Sel::Field(i) => {
                    out = self.field_ref(&out, cur, *i);
                    cur = self.field_storage(cur).get(*i).copied().unwrap_or(cur);
                    packs = true;
                }
                Sel::Elem(k) => {
                    match self.repr(cur, loc) {
                        Repr::Pk(w, n) if packs => out = Self::pk_part(&out, w, n, *k, 1),
                        _ => {
                            let _ = write!(out, ".d[{}]", k);
                        }
                    }
                    packs = self.elem_packs(cur);
                    cur = self.d.element_subtype(cur).unwrap_or(cur);
                }
                Sel::Slice(k, n) => return (out, Some((*k, *n)), cur),
            }
        }
        (out, None, cur)
    }
}
