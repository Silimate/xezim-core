//! §20.6.2, §20.7, §25.3: the declared types of interface members, for the
//! `$bits` and array queries a definition makes through its interface ports
//! (`if ($bits(bus.id) > 4)`, `input logic [$bits(bus.user)-1:0] strap`).
//!
//! A member is sized by the parameters of the interface instance connected to
//! the port, so two instances of one definition can get different answers.
//! `capture` keeps the types while that interface instance is the scope being
//! elaborated: every bound is folded there and every type name replaced by
//! its declaration, so they read the same from any scope. `operand` finds
//! them from the scope that has the port.

use super::*;
use std::collections::BTreeMap;

/// The system functions of §20.6.2 and §20.7 that size a declaration.
pub(super) const QUERIES: [&str; 9] = [
    "$bits",
    "$size",
    "$left",
    "$right",
    "$high",
    "$low",
    "$increment",
    "$dimensions",
    "$unpacked_dimensions",
];

/// A data type and the unpacked dimensions outside it (§7.4.5).
type Shape = (DataType, Vec<UnpackedDimension>);

/// An elaborated interface instance, as constant expressions see it.
struct Instance {
    shapes: HashMap<String, StoredDeclShape>,
    /// Its members without a fixed size (§20.6.2), such as a queue.
    dynamic: Vec<String>,
    /// Its own interface ports, each with the instance connected to it.
    ports: BTreeMap<String, String>,
    /// The span-free bytes of `shapes`; `None` when they have none.
    identity: Option<Box<[u8]>>,
}

/// A query in a constant expression whose operand has no size: where it is,
/// its function, the interface port, and whether the operand can't have one
/// (§20.6.2).
type Unsized = (Span, String, String, bool);

thread_local! {
    /// The interface instances elaborated so far, by flat name.
    static INSTANCES_TLS: std::cell::RefCell<BTreeMap<String, Instance>>
        = const { std::cell::RefCell::new(BTreeMap::new()) };
    /// The first unsized query found since `report_unsized`.
    static UNSIZED_TLS: std::cell::RefCell<Option<Unsized>>
        = const { std::cell::RefCell::new(None) };
}

pub(super) fn clear() {
    INSTANCES_TLS.with(|c| c.borrow_mut().clear());
    UNSIZED_TLS.with(|c| *c.borrow_mut() = None);
}

/// The definitions that have an interface port and spell a query, with their
/// words. A design without one captures nothing, any other only the members
/// that one of them names.
#[derive(Default)]
pub(super) struct Queries(HashMap<(String, usize), Rc<param_scope::ScopeWords>>);

impl Queries {
    pub(super) fn collect(
        definitions: &HashMap<String, Definition>,
        param_scope: &param_scope::ParamScope,
    ) -> Self {
        let mut found = HashMap::default();
        for def in definitions.values() {
            let PortList::Ansi(ports) = def.ports() else {
                continue;
            };
            let through_interface = ports.iter().any(|p| {
                p.data_type
                    .as_ref()
                    .is_some_and(|dt| is_interface_type(dt, definitions))
            });
            if !through_interface {
                continue;
            }
            let words = param_scope.scope_words(*def, definitions);
            if QUERIES.iter().any(|q| words.spells(q)) {
                found.insert(param_scope::def_key(def), words);
            }
        }
        Self(found)
    }

    pub(super) fn made_by(&self, def: &Definition) -> bool {
        !self.0.is_empty() && self.0.contains_key(&param_scope::def_key(def))
    }

    fn name(&self, member: &str) -> bool {
        self.0.values().any(|words| words.spells(member))
    }
}

/// The items of a body in the order to elaborate their instances, each with
/// the source position that those before it end at; `None` for source order.
/// An interface instance can be declared after an instance that it connects
/// to (§23.3), and is needed first for the sizes of its members. So are those
/// that connect to its own interface ports (§25.3), wherever they stand.
pub(super) fn visit_order(
    items: &[ModuleItem],
    owner: &str,
    definitions: &HashMap<String, Definition>,
    queries: &Queries,
    floor: usize,
) -> Option<Vec<(usize, usize)>> {
    if queries.0.is_empty() {
        return None;
    }
    let instantiations: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| match item {
            ModuleItem::ModuleInstantiation(mi) => {
                let def = definitions.get(&mi.module_name.name).copied();
                Some((i, mi, def))
            }
            _ => None,
        })
        .collect();
    let mut interfaces: Vec<(&str, usize)> = Vec::new();
    for (i, mi, def) in &instantiations {
        if matches!(def, Some(Definition::Interface(_))) {
            interfaces.extend(mi.instances.iter().map(|h| (h.name.name.as_str(), *i)));
        }
    }
    let mut needed: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut moved = false;
    for (i, mi, def) in instantiations {
        let first = match def {
            Some(Definition::Interface(_)) => 0,
            // An interface before a module is elaborated by then.
            _ => interfaces.partition_point(|(_, j)| *j < i),
        };
        let candidates = &interfaces[first..];
        if !candidates.is_empty() {
            let names = connected_names(mi, def);
            let connected = |instance: &str| {
                // §23.8: `owner.b1` in the definition `owner` is its own `b1`.
                let mut names = names.iter().map(|n| match n.strip_prefix(owner) {
                    Some(rest) if rest.starts_with('.') => &rest[1..],
                    _ => n.as_str(),
                });
                names.any(|n| n == instance || inside(instance, n) || inside(n, instance))
            };
            let found = candidates.iter().filter(|(n, _)| connected(n));
            let found: Vec<_> = found.map(|(_, j)| *j).collect();
            moved |= found.iter().any(|j| *j > i);
            if !found.is_empty() {
                needed.insert(i, found);
            }
        }
    }
    if !moved {
        return None;
    }
    let mut floors = Vec::with_capacity(items.len());
    let mut end = floor;
    for item in items {
        let floor = end;
        floors.push(floor);
        end = end.max(item_end(item));
        if let ModuleItem::ModuleInstantiation(mi) = item {
            for h in &mi.instances {
                end = end.max((h.span.start as usize).max(floor) + 1);
            }
        }
    }
    let mut order = Vec::with_capacity(items.len());
    let mut entered = vec![false; items.len()];
    for i in 0..items.len() {
        let mut stack = vec![(i, 0)];
        while let Some((i, next)) = stack.pop() {
            // Each item is entered once, so the walk ends even where
            // interfaces are connected to each other.
            if next == 0 && std::mem::replace(&mut entered[i], true) {
                continue;
            }
            match needed.get(&i).and_then(|n| n.get(next)) {
                Some(j) => stack.extend([(i, next + 1), (*j, 0)]),
                None => order.push((i, floors[i])),
            }
        }
    }
    Some(order)
}

/// The end of the source of an item that has a place among the instances.
pub(super) fn item_end(item: &ModuleItem) -> usize {
    match item {
        ModuleItem::InitialConstruct(ic) => ic.span.end as usize,
        ModuleItem::AlwaysConstruct(ac) => ac.span.end as usize,
        ModuleItem::AssertionItem(a) => a.span.end as usize,
        ModuleItem::ModuleInstantiation(mi) => mi.span.end as usize,
        _ => 0,
    }
}

/// The interface port bindings `bindings` of the instance `child`, with the
/// paths that `capture` keeps. An actual can also start with the name of the
/// top or of an enclosing module (§23.6, §23.8).
pub(super) fn resolved(
    bindings: &HashMap<String, String>,
    child: &str,
    elab: &ElaboratedModule,
) -> HashMap<String, String> {
    let at = child.trim_end_matches('.');
    let at = at.rsplit_once('.').map_or("", |(parent, _)| parent);
    let scopes = elab.upward_scopes.borrow();
    let from_top = |path: &str| -> Option<String> {
        let (head, rest) = path.split_at(path.find(['.', '['])?);
        if head == elab.name {
            return rest.strip_prefix('.').map(str::to_string);
        }
        let UpwardHead::Found(scope, name) = scopes.upward_head(at, head) else {
            return None;
        };
        let path = cat2(name.unwrap_or(""), rest);
        let path = path.trim_start_matches('.');
        Some(match scope.is_empty() {
            true => path.to_string(),
            false => format!("{scope}.{path}"),
        })
    };
    INSTANCES_TLS.with(|c| {
        let instances = c.borrow();
        let known =
            |path: &str| instances.contains_key(path) || first_element(&instances, path).is_some();
        let resolve = |path: &String| {
            let found = (!known(path)).then(|| from_top(path)).flatten();
            found
                .filter(|found| known(found))
                .unwrap_or_else(|| path.clone())
        };
        bindings
            .iter()
            .map(|(port, path)| (port.clone(), resolve(path)))
            .collect()
    })
}

/// The first element of the array of interface instances `path`.
fn first_element<'a>(instances: &'a BTreeMap<String, Instance>, path: &str) -> Option<&'a String> {
    let elements = format!("{path}[");
    let (name, _) = instances.range(elements.clone()..).next()?;
    name.starts_with(&elements).then_some(name)
}

/// Whether `path` names an element of `scope` or something below it.
fn inside(path: &str, scope: &str) -> bool {
    path.strip_prefix(scope)
        .is_some_and(|rest| rest.starts_with(['.', '[']))
}

/// The names that the ports of an instantiation of `def` are connected to.
fn connected_names(mi: &ModuleInstantiation, def: Option<Definition>) -> Vec<String> {
    let mut names = Vec::new();
    let connected = |e: &Expression| -> Option<String> {
        let mut steps = Vec::new();
        let mut name = selects(e, &mut steps)?.to_string();
        for step in steps {
            match step {
                Select::Member(member) => name = cat2(&name, &cat2(".", member)),
                Select::Index(index) => match const_eval_i64_with_params(index, None) {
                    Some(i) => name = format!("{name}[{i}]"),
                    None => break,
                },
                Select::Range(_) => break,
            }
        }
        Some(name)
    };
    for connection in mi.instances.iter().flat_map(|h| &h.connections) {
        match connection {
            PortConnection::Ordered(Some(e)) | PortConnection::Named { expr: Some(e), .. } => {
                names.extend(connected(e))
            }
            PortConnection::Named {
                name,
                implicit: true,
                ..
            } => names.push(name.name.clone()),
            PortConnection::NamedIdent { actual, .. } => names.push(actual.name.clone()),
            PortConnection::Wildcard => names.extend(
                def.map(|d| crate::scope_tree::named_ports(d.ports()))
                    .unwrap_or_default(),
            ),
            _ => {}
        }
    }
    names
}

/// Keep the member types of the interface instance `path`, an instance of
/// `def` whose items are `items` with its generate blocks expanded, and whose
/// scope is the one being elaborated: its type names are bound in `elab`,
/// `params` holds its constants and `ports` the bindings of its own interface
/// ports.
pub(super) fn capture(
    path: &str,
    def: Definition,
    items: &[ModuleItem],
    ports: &HashMap<String, String>,
    params: &HashMap<String, Value>,
    elab: &ElaboratedModule,
    queries: &Queries,
) {
    if queries.0.is_empty() {
        return;
    }
    let ports = resolved(ports, path, elab);
    let types = Types {
        elab,
        params,
        parameters: def
            .params_and_body_types()
            .filter_map(|pd| match &pd.kind {
                ParameterKind::Type { assignments } => Some(assignments),
                _ => None,
            })
            .flatten()
            .map(|a| a.name.name.as_str())
            .collect(),
    };
    // The members of the interface, under the empty name, and those of each of
    // its generate blocks (`g[1].h`).
    let mut scopes: BTreeMap<&str, Members> = BTreeMap::from([("", Members::default())]);
    fn split(name: &str) -> (&str, &str) {
        name.rsplit_once('.').unwrap_or(("", name))
    }
    let own = decl_shapes::scope_shapes();
    let blocks = decl_shapes::block_shapes(items);
    for (name, shape) in own.iter().chain(&blocks) {
        let (scope, member) = split(name);
        if queries.name(member) {
            let shape = shape.clone().into_decl_shape();
            if let Some(closed) = types.close(&shape.data_type, &shape.unpacked, None, 0) {
                let found = &mut scopes.entry(scope).or_default().shapes;
                found.insert(member.to_string(), closed);
            }
        }
    }
    let mut enums = Vec::new();
    for item in items {
        // A call of a function has its result's type.
        let (name, dt, dimensions) = match item {
            ModuleItem::DataDeclaration(d) => {
                enums::enums_of_type(&d.data_type, &mut enums);
                for declarator in &d.declarators {
                    let (scope, member) = split(&declarator.name.name);
                    if queries.name(member) && types.dynamic(&d.data_type, &declarator.dimensions) {
                        let found = &mut scopes.entry(scope).or_default().dynamic;
                        found.push(member.to_string());
                    }
                }
                continue;
            }
            ModuleItem::TypedefDeclaration(d) => {
                enums::enums_of_type(&d.data_type, &mut enums);
                (&d.name.name, &d.data_type, d.dimensions.as_slice())
            }
            ModuleItem::FunctionDeclaration(f) => (&f.name.name.name, &f.return_type, &[][..]),
            _ => continue,
        };
        let (scope, member) = split(name);
        if queries.name(member)
            && let Some(closed) = types.close(dt, dimensions, None, 0)
        {
            let found = &mut scopes.entry(scope).or_default().shapes;
            found.insert(member.to_string(), closed);
        }
    }
    // §6.19: an enumerator has the type of its enumeration.
    for dt in enums {
        let DataType::Enum(of) = dt else { continue };
        for (name, ..) in enums::enum_members_values(of, 32, false, params) {
            let (scope, member) = split(&name);
            if queries.name(member)
                && let Some(closed) = types.close(dt, &[], None, 0)
            {
                let scope = scopes.keys().copied().find(|s| *s == scope).unwrap_or("");
                let found = &mut scopes.entry(scope).or_default().shapes;
                found.insert(member.to_string(), closed);
            }
        }
    }
    // §6.20.2: a parameter without a declared type has its value's.
    for pd in def.params().iter().chain(item_param_decls(items)) {
        let ParameterKind::Data { assignments, .. } = &pd.kind else {
            continue;
        };
        for a in assignments.iter().filter(|a| a.dimensions.is_empty()) {
            let name = &a.name.name;
            let (scope, member) = split(name);
            if queries.name(member)
                && let Some(value) = params.get(name)
                && !value.is_real
                && value.width > 0
            {
                let bounds = (i64::from(value.width) - 1, 0);
                let found = &mut scopes.entry(scope).or_default().shapes;
                found
                    .entry(member.to_string())
                    .or_insert_with(|| (bits(&[bounds], a.span), Vec::new()));
            }
        }
    }
    for (scope, Members { shapes, dynamic }) in scopes {
        let own = scope.is_empty();
        let instance = Instance {
            identity: canonical::span_free(&shapes),
            shapes: shapes
                .into_iter()
                .map(|(name, (dt, dims))| (name, StoredDeclShape::new(&dt, &dims, false, false)))
                .collect(),
            dynamic,
            ports: ports
                .iter()
                .filter(|_| own)
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        };
        let path = if own {
            path.to_string()
        } else {
            format!("{path}.{scope}")
        };
        INSTANCES_TLS.with(|c| c.borrow_mut().insert(path, instance));
    }
}

/// The members of a scope that a query can name.
#[derive(Default)]
struct Members {
    shapes: BTreeMap<String, Shape>,
    dynamic: Vec<String>,
}

fn packed_range((left, right): (i64, i64), span: Span) -> PackedDimension {
    PackedDimension::Range {
        left: Box::new(int_literal(left, span)),
        right: Box::new(int_literal(right, span)),
        span,
    }
}

fn unpacked_range((left, right): (i64, i64), span: Span) -> UnpackedDimension {
    UnpackedDimension::Range {
        left: Box::new(int_literal(left, span)),
        right: Box::new(int_literal(right, span)),
        span,
    }
}

fn bits(ranges: &[(i64, i64)], span: Span) -> DataType {
    DataType::Implicit {
        signing: None,
        dimensions: ranges.iter().map(|r| packed_range(*r, span)).collect(),
        span,
    }
}

/// The types an interface instance can name, and the constants it has.
struct Types<'a> {
    elab: &'a ElaboratedModule,
    params: &'a HashMap<String, Value>,
    /// The names of its type parameters.
    parameters: HashSet<&'a str>,
}

impl Types<'_> {
    /// Whether a declaration has no fixed size (§20.6.2).
    fn dynamic(&self, dt: &DataType, unpacked: &[UnpackedDimension]) -> bool {
        let varies = |dims: &[UnpackedDimension]| {
            dims.iter().any(|d| match d {
                UnpackedDimension::Unsized(_) | UnpackedDimension::Queue { .. } => true,
                // `[N]` reads as a type name until `N` proves to be a size.
                UnpackedDimension::Associative { data_type, .. } => {
                    !matches!(data_type.as_deref(), Some(DataType::TypeReference { .. }))
                }
                _ => false,
            })
        };
        if varies(unpacked) {
            return true;
        }
        match dt {
            DataType::Simple { kind, .. } => matches!(kind, SimpleType::String),
            DataType::TypeReference { name, .. } => self
                .declared(name, None)
                .is_some_and(|(_, dims)| varies(&dims)),
            _ => false,
        }
    }

    /// `dt` and the dimensions `unpacked` outside it, with every type name
    /// replaced by its declaration and every bound by its value. `None` when
    /// one is not known, and for a type without a fixed size (§20.6.2).
    /// `owner` is the package or class that `dt` is written in.
    fn close(
        &self,
        dt: &DataType,
        unpacked: &[UnpackedDimension],
        owner: Option<&str>,
        depth: u32,
    ) -> Option<Shape> {
        if depth > 64 {
            return None;
        }
        let owned = owner.map(|owner| {
            let mut params = self.params.clone();
            params.extend(owner_param_overrides(owner, self.params));
            params
        });
        let params = owned.as_ref().unwrap_or(self.params);
        let packed = |dims: &[PackedDimension]| -> Option<Vec<PackedDimension>> {
            dims.iter()
                .map(|d| match d {
                    PackedDimension::Range { left, right, span } => {
                        let left = const_eval_i64_with_params(left, Some(params))?;
                        let right = const_eval_i64_with_params(right, Some(params))?;
                        Some(packed_range((left, right), *span))
                    }
                    PackedDimension::Unsized(_) => None,
                })
                .collect()
        };
        let fixed = |dims: &[UnpackedDimension]| -> Option<Vec<UnpackedDimension>> {
            if dims.is_empty() {
                return Some(Vec::new());
            }
            let bounds = declared_unpacked_dims(dims, params)?;
            Some(
                bounds
                    .into_iter()
                    .map(|b| unpacked_range(b, Span::dummy()))
                    .collect(),
            )
        };
        let mut unpacked = fixed(unpacked)?;
        // §8.25: a type of a class with parameters (`C#(W)::t`, `C#()::t`).
        if let DataType::TypeReference { name, .. } = dt
            && name
                .scopes
                .iter()
                .enumerate()
                .any(|(i, s)| !s.type_args.is_empty() || name.bound.has_explicit_empty_spec(i))
        {
            let named = resolve_specialized_class_data_type(dt, params, self.elab)?;
            let (dt, inner) =
                self.close(&named.data_type, &named.unpacked_dims, None, depth + 1)?;
            unpacked.extend(inner);
            return Some((dt, unpacked));
        }
        let mut dt = dt.clone();
        match &mut dt {
            DataType::IntegerAtom { .. } | DataType::Real { .. } => {}
            DataType::IntegerVector { dimensions, .. } | DataType::Implicit { dimensions, .. } => {
                *dimensions = packed(dimensions)?;
            }
            DataType::Enum(of) => {
                of.dimensions = packed(&of.dimensions)?;
                // An enumerator names a constant and doesn't size the type.
                of.members = Vec::new();
                if let Some(base) = &mut of.base_type {
                    **base = self.packed_type(base, owner, depth)?;
                }
            }
            DataType::Struct(of) => {
                of.dimensions = packed(&of.dimensions)?;
                for member in &mut of.members {
                    let (data_type, inner) =
                        self.close(&member.data_type, &[], owner, depth + 1)?;
                    member.data_type = data_type;
                    for declarator in &mut member.declarators {
                        declarator.dimensions = fixed(&declarator.dimensions)?;
                        declarator.dimensions.extend(inner.iter().cloned());
                        declarator.init = None;
                    }
                }
            }
            DataType::TypeReference {
                name,
                dimensions,
                type_args,
                ..
            } if type_args.is_empty() => {
                let outer = packed(dimensions)?;
                let (named, dims) = self.declared(name, owner)?;
                let scope = name.has_scope().then(|| name.scope_prefix());
                let owner = scope.as_deref().or(owner);
                let (named, inner) = self.close(&named, &dims, owner, depth + 1)?;
                // §7.4.1: the elements of a packed array are packed.
                if !outer.is_empty() && !inner.is_empty() {
                    return None;
                }
                unpacked.extend(inner);
                dt = apply_outer_packed_dims_dt(named, &outer, params);
            }
            _ => return None,
        }
        Some((dt, unpacked))
    }

    fn packed_type(&self, dt: &DataType, owner: Option<&str>, depth: u32) -> Option<DataType> {
        let (dt, unpacked) = self.close(dt, &[], owner, depth + 1)?;
        unpacked.is_empty().then_some(dt)
    }

    /// The declaration that a type name stands for. The tables keep a name's
    /// unpacked dimensions together with those of the names it is made from,
    /// so the type returned has none of its own left to add.
    fn declared(&self, name: &TypeName, owner: Option<&str>) -> Option<Shape> {
        // §6.20.3: the actual of a type parameter, and the types of enclosing
        // instances that it names, are recorded folded in the scope that
        // wrote them.
        let bare = &name.name.name;
        if !name.has_scope() && (self.parameters.contains(bare.as_str()) || bare.contains('.')) {
            let (dt, dims) = tls_typedef_shape(bare);
            if let Some(dt) = dt {
                return Some((dt, dims.unwrap_or_default()));
            }
        }
        let mut dt = lookup_in_package(name, owner, &self.elab.typedef_types)?;
        let Some(dims) = lookup_in_package(name, owner, &self.elab.typedef_unpacked_dims) else {
            return Some((dt.clone(), Vec::new()));
        };
        for _ in 0..64 {
            match dt {
                DataType::TypeReference {
                    name, dimensions, ..
                } if dimensions.is_empty()
                    && lookup_in_package(name, owner, &self.elab.typedef_unpacked_dims)
                        .is_some() =>
                {
                    dt = lookup_in_package(name, owner, &self.elab.typedef_types)?;
                }
                _ => return Some((dt.clone(), dims.clone())),
            }
        }
        None
    }
}

/// One select of an operand, in source order.
enum Select<'a> {
    Member(&'a str),
    Index(&'a Expression),
    Range(&'a RangeSelectData),
}

/// The name an operand starts with; its selects are added to `out`.
fn selects<'a>(e: &'a Expression, out: &mut Vec<Select<'a>>) -> Option<&'a str> {
    match &e.kind {
        ExprKind::Ident(h) if h.root.is_none() && !h.path.iter().any(|s| s.scoped) => {
            let (first, rest) = h.path.split_first()?;
            out.extend(first.selects.iter().map(Select::Index));
            for segment in rest {
                out.push(Select::Member(&segment.name.name));
                out.extend(segment.selects.iter().map(Select::Index));
            }
            Some(&first.name.name)
        }
        ExprKind::MemberAccess(m) if !m.scoped => {
            let head = selects(&m.expr, out)?;
            out.push(Select::Member(&m.member.name));
            Some(head)
        }
        ExprKind::Index { expr, index } => {
            let head = selects(expr, out)?;
            out.push(Select::Index(index));
            Some(head)
        }
        ExprKind::RangeSelect(range) => {
            let head = selects(&range.expr, out)?;
            out.push(Select::Range(range));
            Some(head)
        }
        // The type of a call doesn't depend on its arguments.
        ExprKind::Call(call) => selects(&call.func, out),
        ExprKind::Paren(inner) => selects(inner, out),
        _ => None,
    }
}

/// Whether `name` is an interface port of the scope being elaborated, whose
/// bindings are `bindings`. A variable of a constant function hides it.
fn is_port(name: &str, bindings: &HashMap<String, String>) -> bool {
    binds(name, bindings) && !CONST_FN_ARRAY_LOCALS.with(|c| c.borrow().contains_key(name))
}

/// Whether `bindings` has an interface port `name`.
pub(super) fn binds(name: &str, bindings: &HashMap<String, String>) -> bool {
    bindings.contains_key(name) || bindings.keys().any(|k| element_of(k, name))
}

/// Whether `key` binds the interface port `name` or an element of it.
pub(super) fn binding_of(key: &str, name: &str) -> bool {
    key == name || element_of(key, name)
}

fn element_of(key: &str, array: &str) -> bool {
    key.strip_prefix(array)
        .is_some_and(|rest| rest.starts_with('['))
}

/// The declared type of `e` when it is a member of an interface port of the
/// scope being elaborated, or a select of one (`bus.id`, `bus[1].req.addr`,
/// `bus.sub.data[3:0]`).
pub(super) fn operand<P: ParamLookup>(e: &Expression, params: Option<&P>) -> Option<DeclShape> {
    match member(e, params)? {
        Member::Sized(shape) => Some(shape),
        Member::Dynamic => None,
    }
}

enum Member {
    Sized(DeclShape),
    /// Declared without a fixed size (§20.6.2).
    Dynamic,
}

fn member<P: ParamLookup>(e: &Expression, params: Option<&P>) -> Option<Member> {
    let bindings = decl_shapes::interface_bindings()?;
    let mut steps = Vec::new();
    let head = selects(e, &mut steps)?;
    if !is_port(head, &bindings) {
        return None;
    }
    let mut steps = steps.into_iter().peekable();
    if steps.peek().is_none() {
        // §20.7: an array of interfaces has the bounds of its declaration.
        let port = decl_shapes::decl_shape_of(head).filter(|s| !s.unpacked.is_empty())?;
        return Some(Member::Sized(DeclShape {
            data_type: DataType::Void(e.span),
            unpacked: port.unpacked,
            by_type_param: false,
            param: false,
        }));
    }
    let mut path = if let Some(Select::Index(index)) = steps.peek() {
        // The elements of an interface array have one definition and one set
        // of parameters (§25.3), so any answers for an index not known here.
        let index = const_eval_i64_with_params_env(index, params);
        steps.next();
        index
            .and_then(|i| bindings.get(&format!("{head}[{i}]")))
            .or_else(|| {
                bindings
                    .iter()
                    .filter(|(k, _)| element_of(k, head))
                    .min()
                    .map(|(_, v)| v)
            })
            .cloned()
            .or_else(|| {
                let whole = bindings.get(head)?;
                INSTANCES_TLS.with(|c| first_element(&c.borrow(), whole).cloned())
            })?
    } else {
        bindings.get(head)?.clone()
    };
    let shape = loop {
        match steps.next()? {
            Select::Member(name) => {
                let known = INSTANCES_TLS.with(|c| {
                    let instances = c.borrow();
                    let instance = instances.get(&path)?;
                    let shape = instance.shapes.get(name).cloned();
                    if shape.is_none() && instance.dynamic.iter().any(|n| n == name) {
                        return Some(Err(()));
                    }
                    Some(Ok((shape, instance.ports.get(name).cloned())))
                });
                let known = match known {
                    // An element of it can have a size, which isn't found here.
                    Some(Err(())) => return steps.peek().is_none().then_some(Member::Dynamic),
                    Some(Ok(known)) => Some(known),
                    None => None,
                };
                match known {
                    Some((Some(shape), _)) => break shape,
                    Some((None, Some(actual))) => path = actual,
                    _ => path = cat2(&path, &cat2(".", name)),
                }
            }
            Select::Index(index) => {
                let i = const_eval_i64_with_params_env(index, params)?;
                path = format!("{path}[{i}]");
            }
            Select::Range(_) => return None,
        }
    };
    let mut shape = shape.into_decl_shape();
    for step in steps {
        select(&mut shape, step, params)?;
    }
    Some(Member::Sized(shape))
}

/// Apply one select to a declared type (§7.2.1, §7.4.5).
fn select<P: ParamLookup>(shape: &mut DeclShape, step: Select, params: Option<&P>) -> Option<()> {
    match step {
        Select::Member(name) => {
            let DataType::Struct(of) = &shape.data_type else {
                return None;
            };
            if !shape.unpacked.is_empty() || !of.dimensions.is_empty() {
                return None;
            }
            let (data_type, dimensions) = of.members.iter().find_map(|m| {
                let d = m.declarators.iter().find(|d| d.name.name == name)?;
                Some((m.data_type.clone(), d.dimensions.clone()))
            })?;
            shape.data_type = data_type;
            shape.unpacked = dimensions;
        }
        Select::Index(_) => element(shape)?,
        Select::Range(range) => {
            let span = range.right.span;
            let array = !shape.unpacked.is_empty();
            let declared = decl_shapes::shape_query(shape, params)?.0.dims;
            element(shape)?;
            let bounds = if array || packed_element(shape.data_type.clone()).is_some() {
                let ascending = declared.first().is_some_and(|(left, right)| left < right);
                slice_bounds(range, ascending, params)?
            } else {
                // The bits of a vector are counted from 0 wherever the part
                // starts. §20.7 doesn't say so, but a query has to give the
                // same value here and at run time, which does (and Verilator).
                (part_select_width(range, params)? - 1, 0)
            };
            if array {
                shape.unpacked.insert(0, unpacked_range(bounds, span));
            } else {
                let dt = std::mem::replace(&mut shape.data_type, DataType::Void(span));
                let slice = [packed_range(bounds, span)];
                shape.data_type = apply_outer_packed_dims_dt(dt, &slice, &HashMap::default());
            }
        }
    }
    Some(())
}

/// The bounds of a slice (§7.4.5): the elements it covers, in the direction of
/// the declaration. Only the number of them is right when the base of an
/// indexed one isn't constant (`has_open_bounds`).
fn slice_bounds<P: ParamLookup>(
    range: &RangeSelectData,
    ascending: bool,
    params: Option<&P>,
) -> Option<(i64, i64)> {
    let last = part_select_width(range, params)? - 1;
    let base = const_eval_i64_with_params_env(&range.left, params);
    let (low, high) = match range.kind {
        RangeKind::Constant => {
            return Some((base?, const_eval_i64_with_params_env(&range.right, params)?));
        }
        RangeKind::IndexedUp => (base.unwrap_or(0), base.unwrap_or(0).checked_add(last)?),
        RangeKind::IndexedDown => (
            base.unwrap_or(last).checked_sub(last)?,
            base.unwrap_or(last),
        ),
    };
    Some(if ascending { (low, high) } else { (high, low) })
}

/// The number of bits or elements that a part-select or slice covers.
fn part_select_width<P: ParamLookup>(range: &RangeSelectData, params: Option<&P>) -> Option<i64> {
    let right = const_eval_i64_with_params_env(&range.right, params)?;
    let width = match range.kind {
        RangeKind::Constant => {
            let left = const_eval_i64_with_params_env(&range.left, params)?;
            left.checked_sub(right)?.checked_abs()?.checked_add(1)?
        }
        RangeKind::IndexedUp | RangeKind::IndexedDown => right,
    };
    (width > 0).then_some(width)
}

/// Whether `e` is a slice of an array whose base isn't constant, so that only
/// its size is known (`bus.mem[i +: 3]`). A part-select of a vector has the
/// bounds `[width-1:0]` wherever it starts.
pub(super) fn has_open_bounds<P: ParamLookup>(e: &Expression, params: Option<&P>) -> bool {
    let ExprKind::RangeSelect(range) = &e.kind else {
        return false;
    };
    range.kind != RangeKind::Constant
        && const_eval_i64_with_params_env(&range.left, params).is_none()
        && operand(&range.expr, params).is_some_and(|mut shape| {
            !shape.unpacked.is_empty()
                || element(&mut shape).is_some() && packed_element(shape.data_type).is_some()
        })
}

fn element(shape: &mut DeclShape) -> Option<()> {
    if shape.unpacked.is_empty() {
        shape.data_type = packed_element(shape.data_type.clone())?;
    } else {
        shape.unpacked.remove(0);
    }
    Some(())
}

/// The types that the interface ports of the scope being elaborated give its
/// queries, for the key of its prepared body: instances with equal parameters
/// and different interfaces choose different generate blocks. `None` when a
/// type has no bytes to compare.
pub(super) fn type_bindings() -> Option<Vec<param_scope::TypeBinding>> {
    let Some(bindings) = decl_shapes::interface_bindings() else {
        return Some(Vec::new());
    };
    let mut ports: Vec<_> = bindings.iter().collect();
    ports.sort_unstable();
    INSTANCES_TLS.with(|c| {
        let instances = c.borrow();
        ports
            .into_iter()
            .map(|(port, path)| {
                let mut bytes = Vec::new();
                identity(&instances, path, &mut bytes, 0)?;
                Some((port.clone(), None, bytes.into()))
            })
            .collect()
    })
}

/// Append the types of the instance `path` and of those inside it.
fn identity(
    instances: &BTreeMap<String, Instance>,
    path: &str,
    out: &mut Vec<u8>,
    depth: u32,
) -> Option<()> {
    if depth > 64 {
        return None;
    }
    for (name, instance) in instances.range(path.to_string()..) {
        let Some(rest) = name.strip_prefix(path) else {
            break;
        };
        if !rest.is_empty() && !rest.starts_with(['.', '[']) {
            continue;
        }
        out.extend_from_slice(rest.as_bytes());
        out.push(0);
        out.extend_from_slice(instance.identity.as_deref()?);
        for (port, actual) in &instance.ports {
            out.extend_from_slice(port.as_bytes());
            out.push(0);
            identity(instances, actual, out, depth + 1)?;
        }
    }
    Some(())
}

/// The value of the query `e` when its operand is a member of an interface
/// port of the scope being elaborated.
pub(super) fn query(e: &Expression, params: &HashMap<String, Value>) -> Option<i64> {
    let ExprKind::SystemCall(call) = &e.kind else {
        return None;
    };
    let arg = call
        .args
        .first()
        .filter(|_| QUERIES.contains(&call.name.as_str()))?;
    operand(decl_shapes::unwrap_type_op_expr(arg), Some(params))?;
    const_eval_i64_with_params(e, Some(params))
}

/// Note the first query in the constant expression `e` whose operand is
/// reached through an interface port and has no size: a dynamic array, or a
/// form that is not supported.
pub(super) fn note_unsized(e: &Expression, params: &HashMap<String, Value>) {
    let Some(bindings) = decl_shapes::interface_bindings() else {
        return;
    };
    for_each_sub_expr(e, &mut |x| {
        let ExprKind::SystemCall(call) = &x.kind else {
            return;
        };
        let Some(arg) = call
            .args
            .first()
            .filter(|_| QUERIES.contains(&call.name.as_str()))
        else {
            return;
        };
        let mut port = None;
        for_each_sub_expr(arg, &mut |x| {
            if let ExprKind::Ident(h) = &x.kind
                && h.root.is_none()
                && let Some(first) = h.path.first()
                && is_port(&first.name.name, &bindings)
            {
                port.get_or_insert_with(|| first.name.name.clone());
            }
        });
        let Some(port) = port else { return };
        let arg = decl_shapes::unwrap_type_op_expr(arg);
        let member = member(arg, Some(params));
        // §20.7: a dimension that a member doesn't have reads x.
        if (!matches!(member, Some(Member::Sized(_)))
            || matches!(arg.kind, ExprKind::RangeSelect(_)))
            && const_eval_i64_with_params(x, Some(params)).is_none()
        {
            // §20.7: a dynamic array has a fixed number of dimensions.
            let dynamic = matches!(member, Some(Member::Dynamic))
                && !matches!(call.name.as_str(), "$dimensions" | "$unpacked_dimensions");
            UNSIZED_TLS.with(|c| {
                c.borrow_mut()
                    .get_or_insert_with(|| (x.span, call.name.clone(), port, dynamic));
            });
        }
    });
}

/// Note the unsized queries in the constant expressions of a body: `items`
/// are those of the generate blocks it has, as `note_unsized` has seen the
/// conditions of all it met.
pub(super) fn note_unsized_in_body(
    def: Definition,
    items: &[ModuleItem],
    params: &HashMap<String, Value>,
) {
    if decl_shapes::interface_bindings().is_none() {
        return;
    }
    let note = &mut |e: &Expression| note_unsized(e, params);
    if let PortList::Ansi(ports) = def.ports() {
        for port in ports {
            if let Some(dt) = &port.data_type {
                type_bounds(dt, note);
            }
            unpacked_bounds(&port.dimensions, note);
        }
    }
    for item in items {
        match item {
            ModuleItem::ParameterDeclaration(pd) | ModuleItem::LocalparamDeclaration(pd) => {
                match &pd.kind {
                    ParameterKind::Data {
                        data_type,
                        assignments,
                    } => {
                        type_bounds(data_type, note);
                        for a in assignments {
                            unpacked_bounds(&a.dimensions, note);
                            a.init.iter().for_each(&mut *note);
                        }
                    }
                    ParameterKind::Type { assignments } => {
                        for a in assignments {
                            if let Some(dt) = &a.init {
                                type_bounds(dt, note);
                            }
                        }
                    }
                }
            }
            ModuleItem::DataDeclaration(d) => {
                type_bounds(&d.data_type, note);
                d.declarators
                    .iter()
                    .for_each(|d| unpacked_bounds(&d.dimensions, note));
            }
            ModuleItem::NetDeclaration(d) => {
                type_bounds(&d.data_type, note);
                d.declarators
                    .iter()
                    .for_each(|d| unpacked_bounds(&d.dimensions, note));
            }
            ModuleItem::PortDeclaration(d) => {
                type_bounds(&d.data_type, note);
                d.declarators
                    .iter()
                    .for_each(|d| unpacked_bounds(&d.dimensions, note));
            }
            ModuleItem::TypedefDeclaration(d) => {
                type_bounds(&d.data_type, note);
                unpacked_bounds(&d.dimensions, note);
            }
            ModuleItem::FunctionDeclaration(f) => {
                type_bounds(&f.return_type, note);
                argument_bounds(&f.ports, note);
            }
            ModuleItem::TaskDeclaration(t) => argument_bounds(&t.ports, note),
            ModuleItem::ModuleInstantiation(i) => {
                for p in i.params.iter().flatten() {
                    let (ParamConnection::Ordered(value) | ParamConnection::Named { value, .. }) =
                        p;
                    match value {
                        Some(ParamValue::Expr(e)) => note(e),
                        Some(ParamValue::Type(dt)) => type_bounds(dt, note),
                        None => {}
                    }
                }
                i.instances
                    .iter()
                    .for_each(|i| unpacked_bounds(&i.dimensions, note));
            }
            _ => {}
        }
    }
}

/// The bounds written in the arguments of a subroutine, where an argument
/// hides an interface port from those after it (§23.9).
fn argument_bounds(ports: &[FunctionPort], f: &mut dyn FnMut(&Expression)) {
    for (i, port) in ports.iter().enumerate() {
        let earlier = ports[..i].iter().map(|p| p.name.name.as_str());
        let _hidden = decl_shapes::hide_interfaces(earlier);
        bounds(&port.data_type, &port.dimensions, f);
    }
}

/// The bounds written in a declaration.
pub(super) fn bounds(
    dt: &DataType,
    unpacked: &[UnpackedDimension],
    f: &mut dyn FnMut(&Expression),
) {
    type_bounds(dt, f);
    unpacked_bounds(unpacked, f);
}

/// The bounds written in a data type.
fn type_bounds(dt: &DataType, f: &mut dyn FnMut(&Expression)) {
    let dimensions = match dt {
        DataType::IntegerVector { dimensions, .. }
        | DataType::Implicit { dimensions, .. }
        | DataType::TypeReference { dimensions, .. } => dimensions,
        DataType::Struct(of) => {
            for member in &of.members {
                type_bounds(&member.data_type, f);
                for d in &member.declarators {
                    unpacked_bounds(&d.dimensions, f);
                }
            }
            &of.dimensions
        }
        DataType::Enum(of) => {
            if let Some(base) = &of.base_type {
                type_bounds(base, f);
            }
            &of.dimensions
        }
        _ => return,
    };
    for d in dimensions {
        if let PackedDimension::Range { left, right, .. } = d {
            f(left);
            f(right);
        }
    }
}

fn unpacked_bounds(dimensions: &[UnpackedDimension], f: &mut dyn FnMut(&Expression)) {
    for d in dimensions {
        match d {
            UnpackedDimension::Range { left, right, .. } => {
                f(left);
                f(right);
            }
            UnpackedDimension::Expression { expr, .. } => f(expr),
            _ => {}
        }
    }
}

/// The error for the first query noted, which the definition `owner` holds: the
/// 0 it would read as sizes ports and picks generate blocks.
pub(super) fn report_unsized(elab: &ElaboratedModule, owner: &str) -> Result<(), String> {
    match UNSIZED_TLS.with(|c| c.borrow_mut().take()) {
        None => Ok(()),
        Some((span, query, port, dynamic)) => {
            let message = if dynamic {
                format!(
                    "{query} of a member of interface port '{port}' is not known at elaboration, \
                     so it cannot be used in a constant expression \
                     (IEEE 1800-2023 \u{a7}11.2.1, \u{a7}20.6.2)"
                )
            } else {
                format!(
                    "xezim cannot size this at elaboration yet: {query} of a member of \
                     interface port '{port}'"
                )
            };
            Err(span_error_of(elab, span, owner, &message))
        }
    }
}
