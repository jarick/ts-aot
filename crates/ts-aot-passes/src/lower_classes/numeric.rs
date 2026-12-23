use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ts_aot_core::{Atom, LocalId, Span, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirBinaryOp, HirCallee, HirClass, HirDecl, HirExpr, HirFunction, HirParam, HirProgram, HirStmt,
    HirUnaryOp, Visitor, VisitorMut, walk_expr, walk_expr_mut, walk_stmt, walk_stmt_mut,
};

use crate::PassContext;

fn is_integer_type(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        Some(
            Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64
        )
    )
}

fn is_integer_boundary(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => is_integer_boundary(*inner, types),
        _ => is_integer_type(ty, types),
    }
}

fn float_type_of(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::F32 | Type::F64) => Some(ty),
        _ => None,
    }
}

fn existing_f64(types: &TypeTable) -> Option<TypeId> {
    types
        .types()
        .iter()
        .position(|ty| matches!(ty, Type::F64))
        .and_then(|index| u32::try_from(index).ok())
        .map(TypeId::from_raw)
}

fn class_of(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => class_of(*inner, types),
        Some(Type::Error) | None => None,
        _ => Some(ty),
    }
}

fn is_arithmetic_op(op: HirBinaryOp) -> bool {
    matches!(
        op,
        HirBinaryOp::Add
            | HirBinaryOp::Sub
            | HirBinaryOp::Mul
            | HirBinaryOp::Div
            | HirBinaryOp::Mod
            | HirBinaryOp::Exp
    )
}

fn is_bitwise_or_shift(op: HirBinaryOp) -> bool {
    matches!(
        op,
        HirBinaryOp::BitAnd
            | HirBinaryOp::BitOr
            | HirBinaryOp::BitXor
            | HirBinaryOp::Shl
            | HirBinaryOp::Shr
            | HirBinaryOp::Usr
    )
}

#[derive(Default)]
struct IntegralFacts {
    integral: HashSet<LocalId>,
    negatable: HashSet<LocalId>,
}

fn is_negatable_integer_type(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        Some(Type::I8 | Type::I16 | Type::I32 | Type::U8 | Type::U16 | Type::U32)
    )
}

fn float_is_provably_integral(value: f64) -> bool {
    value.fract() == 0.0
        && (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value)
        && !(value == 0.0 && value.is_sign_negative())
}

enum NumericConstant {
    Int(i128),
    Float(f64),
}

fn numeric_constant(value: &HirExpr) -> Option<NumericConstant> {
    match value {
        HirExpr::Int(value, _) => Some(NumericConstant::Int(*value)),
        HirExpr::Float(bits, _) => {
            let value = f64::from_bits(*bits);
            (value.is_finite() && value.fract() == 0.0).then_some(NumericConstant::Float(value))
        }
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => match numeric_constant(expr)? {
            NumericConstant::Int(value) => Some(NumericConstant::Int(value.checked_neg()?)),
            NumericConstant::Float(value) => Some(NumericConstant::Float(-value)),
        },
        HirExpr::TypeAssertion { expr, .. } => numeric_constant(expr),
        _ => None,
    }
}

fn is_negation_safe_operand(value: &HirExpr, types: &TypeTable, facts: &IntegralFacts) -> bool {
    match value {
        HirExpr::Binary { op, .. } if is_bitwise_or_shift(*op) => true,
        HirExpr::TypeAssertion { expr, .. } => is_negation_safe_operand(expr, types, facts),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            ..
        } => true,
        HirExpr::Local { id, ty, .. } => {
            is_negatable_integer_type(*ty, types) || facts.negatable.contains(id)
        }
        HirExpr::Global { ty, .. } | HirExpr::Field { ty, .. } => {
            is_negatable_integer_type(*ty, types)
        }
        _ => false,
    }
}

fn is_negatable_value(value: &HirExpr, types: &TypeTable, facts: &IntegralFacts) -> bool {
    if let Some(constant) = numeric_constant(value) {
        return match constant {
            NumericConstant::Int(value) => {
                i64::try_from(value).is_ok_and(|value| value != i64::MIN)
            }
            NumericConstant::Float(value) => {
                float_is_provably_integral(value) && value != -9_223_372_036_854_775_808.0
            }
        };
    }
    is_provably_integral(value, types, facts) && is_negation_safe_operand(value, types, facts)
}

fn is_provably_integral(value: &HirExpr, types: &TypeTable, facts: &IntegralFacts) -> bool {
    match value {
        HirExpr::Int(value, _) => i64::try_from(*value).is_ok(),
        HirExpr::Float(bits, _) => float_is_provably_integral(f64::from_bits(*bits)),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => match numeric_constant(expr) {
            Some(NumericConstant::Int(value)) => value
                .checked_neg()
                .is_some_and(|value| i64::try_from(value).is_ok()),
            Some(NumericConstant::Float(value)) => float_is_provably_integral(-value),
            None => {
                is_provably_integral(expr, types, facts)
                    && is_negation_safe_operand(expr, types, facts)
            }
        },
        HirExpr::Local { id, ty, .. } => is_integer_type(*ty, types) || facts.integral.contains(id),
        HirExpr::Global { ty, .. } | HirExpr::Field { ty, .. } => is_integer_type(*ty, types),
        HirExpr::Binary {
            op: HirBinaryOp::Coalesce,
            lhs,
            rhs,
            ..
        } => match lhs.as_ref() {
            HirExpr::Null(_) | HirExpr::Undefined(_) | HirExpr::Unit(_) => {
                is_provably_integral(rhs, types, facts)
            }
            HirExpr::Int(..) | HirExpr::Float(..) | HirExpr::String(..) | HirExpr::Bool(..) => {
                is_provably_integral(lhs, types, facts)
            }
            _ => false,
        },
        HirExpr::Binary { op, .. } => is_bitwise_or_shift(*op),
        HirExpr::TypeAssertion { expr, .. } => is_provably_integral(expr, types, facts),
        _ => false,
    }
}

enum LocalWrite {
    Value(HirExpr),
    Compound { op: HirBinaryOp, rhs: HirExpr },
    Unknown,
}

struct LocalWriteScan<'a> {
    writes: &'a mut HashMap<LocalId, Vec<LocalWrite>>,
    initialized: &'a mut HashSet<LocalId>,
}

impl Visitor for LocalWriteScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match stmt {
            HirStmt::Let {
                id,
                init: Some(init),
                ..
            } => {
                self.initialized.insert(*id);
                self.writes
                    .entry(*id)
                    .or_default()
                    .push(LocalWrite::Value(init.clone()));
            }
            HirStmt::ForOf { binding, .. }
            | HirStmt::ForAwaitOf { binding, .. }
            | HirStmt::ForIn { binding, .. } => {
                self.writes
                    .entry(*binding)
                    .or_default()
                    .push(LocalWrite::Unknown);
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, value, .. } => {
                if let HirExpr::Local { id, .. } = target.as_ref() {
                    self.writes
                        .entry(*id)
                        .or_default()
                        .push(LocalWrite::Value(value.as_ref().clone()));
                }
            }
            HirExpr::CompoundUpdate {
                target, op, rhs, ..
            } => {
                if let HirExpr::Local { id, .. } = target.as_ref() {
                    self.writes
                        .entry(*id)
                        .or_default()
                        .push(LocalWrite::Compound {
                            op: *op,
                            rhs: rhs.as_ref().clone(),
                        });
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

fn write_is_provably_integral(
    write: &LocalWrite,
    types: &TypeTable,
    facts: &IntegralFacts,
) -> bool {
    match write {
        LocalWrite::Value(value) => is_provably_integral(value, types, facts),
        LocalWrite::Compound { op, rhs } => {
            is_bitwise_or_shift(*op)
                || (matches!(op, HirBinaryOp::Add | HirBinaryOp::Sub | HirBinaryOp::Mul)
                    && is_provably_integral(rhs, types, facts))
        }
        LocalWrite::Unknown => false,
    }
}

fn write_is_negatable(write: &LocalWrite, types: &TypeTable, facts: &IntegralFacts) -> bool {
    match write {
        LocalWrite::Value(value) => is_negatable_value(value, types, facts),
        LocalWrite::Compound { op, .. } => is_bitwise_or_shift(*op),
        LocalWrite::Unknown => false,
    }
}

fn collect_integral_locals(
    function: &HirFunction,
    types: &TypeTable,
    field_exprs: &[&HirExpr],
) -> IntegralFacts {
    let mut writes: HashMap<LocalId, Vec<LocalWrite>> = HashMap::new();
    let mut initialized = HashSet::new();
    let mut scan = LocalWriteScan {
        writes: &mut writes,
        initialized: &mut initialized,
    };
    for stmt in &function.body {
        scan.visit_stmt(stmt);
    }
    for expr in field_exprs {
        scan.visit_expr(expr);
    }
    let mut facts = IntegralFacts::default();
    loop {
        let mut added = false;
        for (id, local_writes) in &writes {
            if facts.integral.contains(id) || !initialized.contains(id) {
                continue;
            }
            if local_writes
                .iter()
                .all(|write| write_is_provably_integral(write, types, &facts))
            {
                facts.integral.insert(*id);
                added = true;
            }
        }
        for (id, local_writes) in &writes {
            if !initialized.contains(id)
                || !facts.integral.contains(id)
                || facts.negatable.contains(id)
            {
                continue;
            }
            if local_writes
                .iter()
                .all(|write| write_is_negatable(write, types, &facts))
            {
                facts.negatable.insert(*id);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    facts
}

fn constructed_class_types(
    function: &HirFunction,
    class_by_ty: &HashMap<TypeId, Rc<HirClass>>,
    class_by_name: &HashMap<Atom, TypeId>,
) -> HashSet<TypeId> {
    struct ConstructedScan {
        types: HashSet<TypeId>,
        names: HashSet<Atom>,
    }
    impl Visitor for ConstructedScan {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match expr {
                HirExpr::New { callee, ty, .. } => {
                    self.types.insert(*ty);
                    if let HirExpr::Global { name, .. } = callee.as_ref() {
                        self.names.insert(name.clone());
                    }
                }
                HirExpr::DefaultConstruct { ty, .. } => {
                    self.types.insert(*ty);
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = ConstructedScan {
        types: HashSet::new(),
        names: HashSet::new(),
    };
    for stmt in &function.body {
        scan.visit_stmt(stmt);
    }
    let mut pending: Vec<TypeId> = scan.types.into_iter().collect();
    for name in scan.names {
        if let Some(ty) = class_by_name.get(&name) {
            pending.push(*ty);
        }
    }
    let mut result = HashSet::new();
    while let Some(ty) = pending.pop() {
        if !result.insert(ty) {
            continue;
        }
        let class = class_by_ty.get(&ty).or_else(|| {
            class_by_ty
                .values()
                .find(|class| class.pre_pass_ty == Some(ty))
        });
        if let Some(class) = class
            && let Some(parent) = class
                .extends
                .as_ref()
                .and_then(|name| class_by_name.get(name))
        {
            pending.push(*parent);
        }
    }
    result
}

fn field_inits_for_types<'a>(
    types: &HashSet<TypeId>,
    class_by_ty: &HashMap<TypeId, Rc<HirClass>>,
    field_inits: &'a HashMap<TypeId, Vec<(Atom, HirExpr)>>,
) -> Vec<&'a HirExpr> {
    let mut out = Vec::new();
    for ty in types {
        let pre_pass_ty = class_by_ty
            .get(ty)
            .or_else(|| {
                class_by_ty
                    .values()
                    .find(|class| class.pre_pass_ty == Some(*ty))
            })
            .and_then(|class| class.pre_pass_ty);
        for key in std::iter::once(*ty).chain(pre_pass_ty) {
            if let Some(inits) = field_inits.get(&key) {
                for (_, init) in inits {
                    out.push(init);
                }
            }
        }
    }
    out
}

fn declaring_class(
    class_by_ty: &HashMap<TypeId, Rc<HirClass>>,
    class_by_name: &HashMap<Atom, TypeId>,
    owner: TypeId,
    field: &Atom,
) -> Option<TypeId> {
    let mut current = Some(owner);
    let mut steps = 0;
    while let Some(ty) = current {
        let class = class_by_ty.get(&ty)?;
        if class.fields.iter().any(|f| f.name == *field) {
            return Some(ty);
        }
        current = class
            .extends
            .as_ref()
            .and_then(|name| class_by_name.get(name))
            .copied();
        steps += 1;
        if steps > 64 {
            return None;
        }
    }
    None
}

fn find_class_by_qualified<'a>(decls: &'a [HirDecl], qualified: &Atom) -> Option<&'a HirClass> {
    fn walk<'a>(
        decls: &'a [HirDecl],
        qualified: &Atom,
        path: &mut Vec<String>,
    ) -> Option<&'a HirClass> {
        for decl in decls {
            match decl {
                HirDecl::Class(class) => {
                    if ts_aot_ir_hir::qualified_name(path, class.name.as_str()) == *qualified {
                        return Some(class);
                    }
                }
                HirDecl::Namespace { name, members } => {
                    path.push(name.as_str().to_owned());
                    let found = walk(members, qualified, path);
                    path.pop();
                    if found.is_some() {
                        return found;
                    }
                }
                _ => {}
            }
        }
        None
    }
    walk(decls, qualified, &mut Vec::new())
}

fn find_class_in_scope<'a>(
    decls: &'a [HirDecl],
    namespace: &[String],
    name: &Atom,
) -> Option<&'a HirClass> {
    let mut depth = namespace.len() + 1;
    while depth > 0 {
        depth -= 1;
        let probe = ts_aot_ir_hir::qualified_name(&namespace[..depth], name.as_str());
        if let Some(class) = find_class_by_qualified(decls, &probe) {
            return Some(class);
        }
    }
    None
}

fn find_function_by_qualified<'a>(
    decls: &'a [HirDecl],
    qualified: &Atom,
) -> Option<&'a HirFunction> {
    fn walk<'a>(
        decls: &'a [HirDecl],
        qualified: &Atom,
        path: &mut Vec<String>,
    ) -> Option<&'a HirFunction> {
        for decl in decls {
            match decl {
                HirDecl::Function(function) => {
                    if ts_aot_ir_hir::qualified_name(path, function.name.as_str()) == *qualified {
                        return Some(function);
                    }
                }
                HirDecl::Namespace { name, members } => {
                    path.push(name.as_str().to_owned());
                    let found = walk(members, qualified, path);
                    path.pop();
                    if found.is_some() {
                        return found;
                    }
                }
                _ => {}
            }
        }
        None
    }
    walk(decls, qualified, &mut Vec::new())
}

fn find_function_in_scope<'a>(
    decls: &'a [HirDecl],
    namespace: &[String],
    name: &Atom,
) -> Option<&'a HirFunction> {
    let mut depth = namespace.len() + 1;
    while depth > 0 {
        depth -= 1;
        let probe = ts_aot_ir_hir::qualified_name(&namespace[..depth], name.as_str());
        if let Some(function) = find_function_by_qualified(decls, &probe) {
            return Some(function);
        }
    }
    None
}

fn class_by_type(decls: &[HirDecl], ty: TypeId) -> Option<&HirClass> {
    for decl in decls {
        match decl {
            HirDecl::Class(class) => {
                if class.ty == ty || class.pre_pass_ty == Some(ty) {
                    return Some(class);
                }
            }
            HirDecl::Namespace { members, .. } => {
                if let Some(found) = class_by_type(members, ty) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn method_is_static(method: &HirFunction) -> bool {
    method
        .params
        .first()
        .is_none_or(|param| param.name.as_str() != "this")
}

fn scoped_method<'a>(
    decls: &'a [HirDecl],
    namespace: &[String],
    class: &'a HirClass,
    method: &Atom,
    is_static: bool,
) -> Option<&'a HirFunction> {
    let mut current = class;
    let mut steps = 0;
    loop {
        if let Some(found) = current
            .methods
            .iter()
            .find(|m| m.name == *method && method_is_static(m) == is_static)
        {
            return Some(found);
        }
        let parent = current.extends.as_ref()?;
        current = find_class_in_scope(decls, namespace, parent)?;
        steps += 1;
        if steps > 64 {
            return None;
        }
    }
}

fn inherited_constructor<'a>(
    decls: &'a [HirDecl],
    namespace: &[String],
    class: &'a HirClass,
) -> Option<&'a HirFunction> {
    let mut current = class;
    let mut steps = 0;
    loop {
        if let Some(found) = current
            .methods
            .iter()
            .find(|m| m.name.as_str() == "constructor")
        {
            return Some(found);
        }
        let parent = current.extends.as_ref()?;
        current = find_class_in_scope(decls, namespace, parent)?;
        steps += 1;
        if steps > 64 {
            return None;
        }
    }
}

struct ArgumentBoundary {
    ty: TypeId,
    rest: bool,
}

fn rest_element_ty(ty: TypeId, types: &TypeTable) -> TypeId {
    match types.resolve(ty) {
        Some(Type::Array { element }) => *element,
        Some(Type::Optional { inner, .. }) => rest_element_ty(*inner, types),
        _ => ty,
    }
}

fn parameter_boundaries(
    params: &[HirParam],
    receiver: usize,
    types: &TypeTable,
) -> Vec<ArgumentBoundary> {
    params
        .iter()
        .skip(receiver)
        .map(|param| ArgumentBoundary {
            ty: if param.rest {
                rest_element_ty(param.ty, types)
            } else {
                param.ty
            },
            rest: param.rest,
        })
        .collect()
}

struct NumericScan<'a> {
    types: &'a TypeTable,
    class_by_ty: &'a HashMap<TypeId, Rc<HirClass>>,
    class_by_name: &'a HashMap<Atom, TypeId>,
    fn_ret: &'a HashMap<Atom, TypeId>,
    f64_ty: Option<TypeId>,
    inferred: HashSet<LocalId>,
    declared: HashSet<LocalId>,
    deferred: HashSet<LocalId>,
    facts: IntegralFacts,
    force_declared: bool,
    locals: HashMap<LocalId, TypeId>,
    fields: HashMap<(TypeId, Atom), TypeId>,
    globals: HashMap<Atom, TypeId>,
    forced_locals: HashSet<LocalId>,
    forced_fields: HashSet<(TypeId, Atom)>,
    forced_globals: HashSet<Atom>,
}

struct DeferredBindingScan<'a> {
    calls: &'a HashMap<Atom, CallElement>,
    types: &'a TypeTable,
    f64_ty: Option<TypeId>,
    locals: &'a HashMap<LocalId, HirExpr>,
    ids: HashSet<LocalId>,
}

impl Visitor for DeferredBindingScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.f64_ty.is_none() {
            return;
        }
        if let HirStmt::ForOf { binding, iter, .. } | HirStmt::ForAwaitOf { binding, iter, .. } =
            stmt
        {
            let element_ty = element_ty_of(iter, self.locals, self.calls, self.types, 0);
            if element_ty.is_some_and(|element| {
                matches!(self.types.resolve(element), Some(Type::F32 | Type::F64))
            }) {
                self.ids.insert(*binding);
            }
        }
        walk_stmt(self, stmt);
    }
}

fn for_of_element_ty(iter: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(iter.ty()) {
        Some(Type::Array { element }) => Some(*element),
        Some(Type::Generator { inner, .. }) => Some(*inner),
        Some(Type::Optional { inner, .. }) => match types.resolve(*inner) {
            Some(Type::Array { element }) => Some(*element),
            Some(Type::Generator { inner: element, .. }) => Some(*element),
            _ => None,
        },
        _ => None,
    }
}

fn type_is_unresolved(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        None | Some(Type::Error | Type::GenericParam { .. })
    )
}

enum CallElement {
    Return(TypeId),
    GenericParam(TypeId),
}

fn float_element_ty(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::F32 | Type::F64) => Some(ty),
        Some(Type::Optional { inner, .. }) => match types.resolve(*inner) {
            Some(Type::Array { element } | Type::Generator { inner: element, .. })
                if matches!(types.resolve(*element), Some(Type::F32 | Type::F64)) =>
            {
                Some(*element)
            }
            _ => None,
        },
        Some(Type::Array { element }) => {
            matches!(types.resolve(*element), Some(Type::F32 | Type::F64)).then_some(*element)
        }
        _ => None,
    }
}

fn element_ty_of(
    iter: &HirExpr,
    locals: &HashMap<LocalId, HirExpr>,
    calls: &HashMap<Atom, CallElement>,
    types: &TypeTable,
    depth: u32,
) -> Option<TypeId> {
    if let Some(element) = for_of_element_ty(iter, types) {
        return Some(element);
    }
    if depth > 8 {
        return None;
    }
    match iter {
        HirExpr::Local { id, .. } => {
            element_ty_of(locals.get(id)?, locals, calls, types, depth + 1)
        }
        HirExpr::Call { callee, args, .. } => {
            if let Some(element) = scalar_iterand_ty(iter, types) {
                return Some(element);
            }
            let HirCallee::Indirect(inner) = callee else {
                return None;
            };
            let HirExpr::Global { name, .. } = inner.as_ref() else {
                return None;
            };
            match calls.get(name)? {
                CallElement::Return(ret) => Some(*ret),
                CallElement::GenericParam(param) => args
                    .iter()
                    .find_map(|arg| float_element_ty(arg.ty(), types))
                    .filter(|_| type_is_unresolved(*param, types)),
            }
        }
        _ => scalar_iterand_ty(iter, types),
    }
}

fn scalar_iterand_ty(iter: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    let ty = iter.ty();
    match types.resolve(ty) {
        Some(
            Type::F32
            | Type::F64
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::String
            | Type::Bool,
        ) => Some(ty),
        _ => None,
    }
}

fn collect_call_elements(
    decls: &[HirDecl],
    types: &TypeTable,
    out: &mut HashMap<Atom, CallElement>,
) {
    for decl in decls {
        match decl {
            HirDecl::Function(function) => {
                if function.is_generator {
                    out.entry(function.name.clone())
                        .or_insert(CallElement::Return(function.ret));
                    continue;
                }
                if let Some(Type::GenericParam { id }) = types.resolve(function.ret)
                    && let Some(param) = function.params.iter().find(|param| {
                        matches!(
                            types.resolve(param.ty),
                            Some(Type::GenericParam { id: param_id }) if param_id == id
                        )
                    })
                {
                    out.entry(function.name.clone())
                        .or_insert(CallElement::GenericParam(param.ty));
                }
            }
            HirDecl::Namespace { members, .. } => collect_call_elements(members, types, out),
            _ => {}
        }
    }
}

fn collect_local_inits(body: &[HirStmt], locals: &mut HashMap<LocalId, HirExpr>) {
    for stmt in body {
        match stmt {
            HirStmt::Let {
                id,
                init: Some(init),
                ..
            } => {
                locals.insert(*id, init.clone());
            }
            HirStmt::Block(inner) => collect_local_inits(inner, locals),
            HirStmt::If {
                then, otherwise, ..
            } => {
                collect_local_inits(std::slice::from_ref(then.as_ref()), locals);
                if let Some(otherwise) = otherwise {
                    collect_local_inits(std::slice::from_ref(otherwise.as_ref()), locals);
                }
            }
            HirStmt::While { body, .. }
            | HirStmt::DoWhile { body, .. }
            | HirStmt::ForOf { body, .. }
            | HirStmt::ForAwaitOf { body, .. }
            | HirStmt::ForIn { body, .. }
            | HirStmt::Try { body, .. } => {
                collect_local_inits(std::slice::from_ref(body.as_ref()), locals);
            }
            _ => {}
        }
    }
}

fn mentions_local(expr: &HirExpr, ids: &HashSet<LocalId>) -> bool {
    let mut found = false;
    LocalProbe {
        ids,
        found: &mut found,
    }
    .visit_expr(expr);
    found
}

struct LocalProbe<'a> {
    ids: &'a HashSet<LocalId>,
    found: &'a mut bool,
}

impl Visitor for LocalProbe<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExpr::Local { id, .. } = expr
            && self.ids.contains(id)
        {
            *self.found = true;
        }
        walk_expr(self, expr);
    }
}

impl NumericScan<'_> {
    fn call_ret(&self, expr: &HirExpr) -> Option<TypeId> {
        let HirExpr::Call { callee, .. } = expr else {
            return None;
        };
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        let HirExpr::Global { name, .. } = inner.as_ref() else {
            return None;
        };
        self.fn_ret.get(name).copied()
    }

    fn resolved_ty(&self, expr: &HirExpr) -> Option<TypeId> {
        if let Some(ret) = self.call_ret(expr) {
            return Some(ret);
        }
        match self.types.resolve(expr.ty()) {
            Some(Type::Error) | None => None,
            _ => Some(expr.ty()),
        }
    }

    fn expr_is_float(&self, expr: &HirExpr) -> bool {
        match expr {
            HirExpr::Float(..) => true,
            HirExpr::Int(..)
            | HirExpr::String(..)
            | HirExpr::Bool(..)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Unit(_)
            | HirExpr::BigInt { .. }
            | HirExpr::RegExp { .. } => false,
            HirExpr::Binary { op, lhs, rhs, .. } if is_arithmetic_op(*op) => {
                self.expr_is_float(lhs) || self.expr_is_float(rhs)
            }
            HirExpr::Binary { .. } => false,
            HirExpr::Unary {
                op: HirUnaryOp::Neg,
                expr,
                ..
            } => self.expr_is_float(expr),
            HirExpr::Unary { .. } => false,
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => self.expr_is_float(then_branch) || self.expr_is_float(else_branch),
            HirExpr::Sequence { exprs, .. } => exprs.last().is_some_and(|e| self.expr_is_float(e)),
            other => self
                .resolved_ty(other)
                .is_some_and(|ty| float_type_of(ty, self.types).is_some()),
        }
    }

    fn value_float_ty(&self, expr: &HirExpr) -> Option<TypeId> {
        match expr {
            HirExpr::Float(..) => self.f64_ty,
            HirExpr::Int(..)
            | HirExpr::String(..)
            | HirExpr::Bool(..)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Unit(_)
            | HirExpr::BigInt { .. }
            | HirExpr::RegExp { .. } => None,
            HirExpr::Binary { .. }
            | HirExpr::Unary { .. }
            | HirExpr::Ternary { .. }
            | HirExpr::Sequence { .. } => {
                if self.expr_is_float(expr) {
                    self.f64_ty
                } else {
                    None
                }
            }
            other => self
                .resolved_ty(other)
                .and_then(|ty| float_type_of(ty, self.types)),
        }
    }

    fn deferred_float_ty(&self, value: &HirExpr, op: Option<HirBinaryOp>) -> Option<TypeId> {
        if !op.is_none_or(is_arithmetic_op) || !type_is_unresolved(value.ty(), self.types) {
            return None;
        }
        if !mentions_local(value, &self.deferred) {
            return None;
        }
        self.f64_ty
    }
    fn record(&mut self, target: &HirExpr, float: TypeId, force: bool) {
        match target {
            HirExpr::Local { id, ty, .. } => {
                if is_integer_type(*ty, self.types)
                    && (self.inferred.contains(id) || (force && self.declared.contains(id)))
                {
                    if force {
                        self.forced_locals.insert(*id);
                    }
                    self.locals.entry(*id).or_insert(float);
                }
            }
            HirExpr::Field {
                owner,
                field_name,
                ty,
                ..
            } => {
                if is_integer_type(*ty, self.types)
                    && let Some(owner) = class_of(owner.ty(), self.types)
                    && let Some(class) =
                        declaring_class(self.class_by_ty, self.class_by_name, owner, field_name)
                    && self.class_by_ty.get(&class).is_some_and(|class| {
                        class
                            .fields
                            .iter()
                            .any(|field| field.name == *field_name && (force || field.inferred))
                    })
                {
                    if force {
                        self.forced_fields.insert((class, field_name.clone()));
                    }
                    self.fields
                        .entry((class, field_name.clone()))
                        .or_insert(float);
                }
            }
            HirExpr::TypeAssertion { expr, .. } => self.record(expr, float, force),
            HirExpr::Global { name, ty, .. } if is_integer_type(*ty, self.types) => {
                if force {
                    self.forced_globals.insert(name.clone());
                }
                self.globals.entry(name.clone()).or_insert(float);
            }
            _ => {}
        }
    }
}

impl Visitor for NumericScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, value, .. }
                if !is_provably_integral(value, self.types, &self.facts) =>
            {
                let force = self.force_declared || mentions_local(value, &self.deferred);
                if let Some(float) = self
                    .value_float_ty(value)
                    .or_else(|| self.deferred_float_ty(value, None))
                {
                    self.record(target, float, force);
                }
            }
            HirExpr::CompoundUpdate {
                target, op, rhs, ..
            } if is_arithmetic_op(*op) && !is_provably_integral(rhs, self.types, &self.facts) => {
                let force = self.force_declared || mentions_local(rhs, &self.deferred);
                if let Some(float) = self
                    .value_float_ty(rhs)
                    .or_else(|| self.deferred_float_ty(rhs, Some(*op)))
                {
                    self.record(target, float, force);
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

struct InferredScan {
    ids: HashSet<LocalId>,
    declared: HashSet<LocalId>,
}

impl Visitor for InferredScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmt::Let { id, inferred, .. } = stmt {
            self.declared.insert(*id);
            if *inferred {
                self.ids.insert(*id);
            }
        }
        walk_stmt(self, stmt);
    }
}

struct NarrowedScan<'a> {
    locals: &'a mut HashMap<LocalId, TypeId>,
    added: bool,
}

impl Visitor for NarrowedScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmt::Let {
            id,
            init: Some(HirExpr::TypeAssertion { expr, .. }),
            narrowed: true,
            ..
        } = stmt
            && let HirExpr::Local { id: source, .. } = expr.as_ref()
            && let Some(float) = self.locals.get(source).copied()
            && !self.locals.contains_key(id)
        {
            self.locals.insert(*id, float);
            self.added = true;
        }
        walk_stmt(self, stmt);
    }
}

struct LocalRetype<'a> {
    locals: &'a HashMap<LocalId, TypeId>,
}

impl VisitorMut for LocalRetype<'_> {
    fn visit_stmt_mut(&mut self, stmt: &mut HirStmt) {
        if let HirStmt::Let {
            id,
            ty,
            init,
            narrowed,
            ..
        } = stmt
            && let Some(float) = self.locals.get(id).copied()
        {
            *ty = float;
            if *narrowed && let Some(HirExpr::TypeAssertion { target, .. }) = init {
                *target = float;
            }
        }
        walk_stmt_mut(self, stmt);
    }

    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        if let HirExpr::Local { id, ty, .. } = expr
            && let Some(float) = self.locals.get(id)
        {
            *ty = *float;
        }
        walk_expr_mut(self, expr);
    }
}

struct FieldRetype<'a> {
    types: &'a TypeTable,
    class_by_ty: &'a HashMap<TypeId, Rc<HirClass>>,
    class_by_name: &'a HashMap<Atom, TypeId>,
    fields: &'a HashMap<(TypeId, Atom), TypeId>,
}

impl VisitorMut for FieldRetype<'_> {
    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        if let HirExpr::Field {
            owner,
            field_name,
            ty,
            ..
        } = expr
            && let Some(owner) = class_of(owner.ty(), self.types)
            && let Some(class) =
                declaring_class(self.class_by_ty, self.class_by_name, owner, field_name)
            && let Some(float) = self.fields.get(&(class, field_name.clone()))
        {
            *ty = *float;
        }
        walk_expr_mut(self, expr);
    }
}

struct WidenState<'a> {
    tables: &'a ClassTables<'a>,
    types: &'a TypeTable,
    f64_ty: Option<TypeId>,
    fields: HashMap<(TypeId, Atom), TypeId>,
    globals: HashMap<Atom, TypeId>,
    forced_fields: HashSet<(TypeId, Atom)>,
    forced_globals: HashSet<Atom>,
    locals_by_fn: HashMap<Atom, HashMap<LocalId, TypeId>>,
    path: Vec<String>,
}

fn widen_function(
    function: &mut HirFunction,
    state: &mut WidenState<'_>,
    key: Atom,
    field_inits: &mut HashMap<TypeId, Vec<(Atom, HirExpr)>>,
) {
    let mut scan = scan_function(
        function,
        state.tables,
        state.types,
        state.f64_ty,
        field_inits,
    );
    state
        .forced_fields
        .extend(std::mem::take(&mut scan.forced_fields));
    state
        .forced_globals
        .extend(std::mem::take(&mut scan.forced_globals));
    for (field, value) in std::mem::take(&mut scan.fields) {
        state.fields.entry(field).or_insert(value);
    }
    for (name, value) in std::mem::take(&mut scan.globals) {
        state.globals.entry(name).or_insert(value);
    }
    let mut locals = std::mem::take(&mut scan.locals);
    if locals.is_empty() {
        return;
    }
    loop {
        let mut narrowed = NarrowedScan {
            locals: &mut locals,
            added: false,
        };
        for stmt in &function.body {
            narrowed.visit_stmt(stmt);
        }
        if !narrowed.added {
            break;
        }
    }
    let forced: HashMap<LocalId, TypeId> = std::mem::take(&mut scan.forced_locals)
        .into_iter()
        .filter_map(|id| locals.get(&id).map(|ty| (id, *ty)))
        .collect();
    if !forced.is_empty() {
        state.locals_by_fn.insert(key, forced);
    }
    let constructed = constructed_class_types(function, state.tables.by_ty, state.tables.by_name);
    let mut retype = LocalRetype { locals: &locals };
    for stmt in &mut function.body {
        retype.visit_stmt_mut(stmt);
    }
    for ty in &constructed {
        let mut keys = vec![*ty];
        if let Some(pre_pass_ty) = state
            .tables
            .by_ty
            .get(ty)
            .or_else(|| {
                state
                    .tables
                    .by_ty
                    .values()
                    .find(|class| class.pre_pass_ty == Some(*ty))
            })
            .and_then(|class| class.pre_pass_ty)
        {
            keys.push(pre_pass_ty);
        }
        for key in keys {
            let Some(inits) = field_inits.get_mut(&key) else {
                continue;
            };
            let mut retype = LocalRetype { locals: &locals };
            for (_, init) in inits {
                retype.visit_expr_mut(init);
            }
        }
    }
}

fn scan_function<'a>(
    function: &HirFunction,
    tables: &'a ClassTables<'a>,
    types: &'a TypeTable,
    f64_ty: Option<TypeId>,
    field_inits: &'a HashMap<TypeId, Vec<(Atom, HirExpr)>>,
) -> NumericScan<'a> {
    let field_exprs = field_inits_for_types(
        &constructed_class_types(function, tables.by_ty, tables.by_name),
        tables.by_ty,
        field_inits,
    );
    let mut local_inits: HashMap<LocalId, HirExpr> = HashMap::new();
    collect_local_inits(&function.body, &mut local_inits);
    let mut inferred = InferredScan {
        ids: HashSet::new(),
        declared: HashSet::new(),
    };
    let mut deferred = DeferredBindingScan {
        calls: tables.calls,
        types,
        f64_ty,
        locals: &local_inits,
        ids: HashSet::new(),
    };
    for stmt in &function.body {
        inferred.visit_stmt(stmt);
        deferred.visit_stmt(stmt);
    }
    let mut deferred_ids = std::mem::take(&mut deferred.ids);
    loop {
        let mut added = false;
        for (id, init) in &local_inits {
            if !deferred_ids.contains(id) && mentions_local(init, &deferred_ids) {
                deferred_ids.insert(*id);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    let mut scan = NumericScan {
        types,
        class_by_ty: tables.by_ty,
        class_by_name: tables.by_name,
        fn_ret: tables.fn_ret,
        f64_ty,
        inferred: inferred.ids,
        declared: inferred.declared,
        deferred: deferred_ids,
        facts: collect_integral_locals(function, types, &field_exprs),
        force_declared: false,
        locals: HashMap::new(),
        fields: HashMap::new(),
        globals: HashMap::new(),
        forced_locals: HashSet::new(),
        forced_fields: HashSet::new(),
        forced_globals: HashSet::new(),
    };
    for stmt in &function.body {
        scan.visit_stmt(stmt);
    }
    scan.force_declared = true;
    for expr in &field_exprs {
        scan.visit_expr(expr);
    }
    scan.force_declared = false;
    scan
}

struct ClassTables<'a> {
    by_ty: &'a HashMap<TypeId, Rc<HirClass>>,
    by_name: &'a HashMap<Atom, TypeId>,
    fn_ret: &'a HashMap<Atom, TypeId>,
    calls: &'a HashMap<Atom, CallElement>,
}

fn widen_decl(
    decl: &mut HirDecl,
    state: &mut WidenState<'_>,
    field_inits: &mut HashMap<TypeId, Vec<(Atom, HirExpr)>>,
) {
    match decl {
        HirDecl::Function(function) => {
            let key = ts_aot_ir_hir::qualified_name(&state.path, function.name.as_str());
            widen_function(function, state, key, field_inits);
        }
        HirDecl::Class(class) => {
            let class_name = class.name.clone();
            for method in &mut class.methods {
                let key = ts_aot_ir_hir::qualified_name(
                    &state.path,
                    format!("{}::{}", class_name.as_str(), method.name.as_str()).as_str(),
                );
                widen_function(method, state, key, field_inits);
            }
        }
        HirDecl::Namespace { name, members } => {
            let name = name.as_str().to_owned();
            state.path.push(name);
            for member in members {
                widen_decl(member, state, field_inits);
            }
            state.path.pop();
        }
        HirDecl::TypeAlias { .. }
        | HirDecl::Enum { .. }
        | HirDecl::Global { .. }
        | HirDecl::Interface { .. } => {}
    }
}

fn retype_class_fields(decls: &mut [HirDecl], fields: &HashMap<(TypeId, Atom), TypeId>) {
    for decl in decls {
        match decl {
            HirDecl::Class(class) => {
                for field in &mut class.fields {
                    if let Some(float) = fields.get(&(class.ty, field.name.clone())) {
                        field.ty = *float;
                    }
                }
            }
            HirDecl::Namespace { members, .. } => retype_class_fields(members, fields),
            _ => {}
        }
    }
}

fn retype_field_reads(
    decls: &mut [HirDecl],
    tables: &ClassTables<'_>,
    types: &TypeTable,
    fields: &HashMap<(TypeId, Atom), TypeId>,
) {
    let mut retype = FieldRetype {
        types,
        class_by_ty: tables.by_ty,
        class_by_name: tables.by_name,
        fields,
    };
    for decl in decls {
        match decl {
            HirDecl::Function(function) => {
                for stmt in &mut function.body {
                    retype.visit_stmt_mut(stmt);
                }
            }
            HirDecl::Class(class) => {
                for method in &mut class.methods {
                    for stmt in &mut method.body {
                        retype.visit_stmt_mut(stmt);
                    }
                }
            }
            HirDecl::Namespace { members, .. } => {
                retype_field_reads(members, tables, types, fields);
            }
            _ => {}
        }
    }
}

fn collect_inferred_globals(
    decls: &[HirDecl],
    path: &mut Vec<String>,
    types: &TypeTable,
    out: &mut HashSet<Atom>,
) {
    for decl in decls {
        match decl {
            HirDecl::Global {
                name,
                ty,
                inferred: true,
                ..
            } => {
                if is_integer_type(*ty, types) {
                    out.insert(ts_aot_ir_hir::qualified_name(path, name.as_str()));
                }
            }
            HirDecl::Namespace { name, members } => {
                path.push(name.as_str().to_owned());
                collect_inferred_globals(members, path, types, out);
                path.pop();
            }
            _ => {}
        }
    }
}

fn retype_global_decls(
    decls: &mut [HirDecl],
    path: &mut Vec<String>,
    widened: &HashMap<Atom, TypeId>,
) {
    for decl in decls {
        match decl {
            HirDecl::Global { name, ty, .. } => {
                let qualified = ts_aot_ir_hir::qualified_name(path, name.as_str());
                if let Some(float) = widened.get(&qualified) {
                    *ty = *float;
                }
            }
            HirDecl::Namespace { name, members } => {
                path.push(name.as_str().to_owned());
                retype_global_decls(members, path, widened);
                path.pop();
            }
            _ => {}
        }
    }
}

struct GlobalRetype<'a> {
    types: &'a TypeTable,
    globals: &'a HashMap<Atom, TypeId>,
}

impl VisitorMut for GlobalRetype<'_> {
    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        match expr {
            HirExpr::Global { name, ty, .. } => {
                if let Some(float) = self.globals.get(name)
                    && is_integer_type(*ty, self.types)
                {
                    *ty = *float;
                }
            }
            HirExpr::Assignment { target, ty, .. } => {
                if let HirExpr::Global { name, .. } = target.as_ref()
                    && let Some(float) = self.globals.get(name)
                {
                    *ty = *float;
                }
            }
            HirExpr::CompoundUpdate { target, ty, .. } => {
                if let HirExpr::Global { name, .. } = target.as_ref()
                    && let Some(float) = self.globals.get(name)
                {
                    *ty = *float;
                }
            }
            _ => {}
        }
        walk_expr_mut(self, expr);
    }
}

fn retype_global_uses(decls: &mut [HirDecl], types: &TypeTable, widened: &HashMap<Atom, TypeId>) {
    let mut retype = GlobalRetype {
        types,
        globals: widened,
    };
    for decl in decls {
        match decl {
            HirDecl::Function(function) => {
                for stmt in &mut function.body {
                    retype.visit_stmt_mut(stmt);
                }
            }
            HirDecl::Class(class) => {
                for method in &mut class.methods {
                    for stmt in &mut method.body {
                        retype.visit_stmt_mut(stmt);
                    }
                }
            }
            HirDecl::Global {
                init: Some(init), ..
            } => retype.visit_expr_mut(init),
            HirDecl::Namespace { members, .. } => retype_global_uses(members, types, widened),
            _ => {}
        }
    }
}

fn collect_fn_ret(decls: &[HirDecl], out: &mut HashMap<Atom, TypeId>) {
    for decl in decls {
        match decl {
            HirDecl::Function(function) => {
                out.insert(function.name.clone(), function.ret);
            }
            HirDecl::Class(class) => {
                for method in &class.methods {
                    out.entry(method.name.clone()).or_insert(method.ret);
                }
            }
            HirDecl::Namespace { members, .. } => collect_fn_ret(members, out),
            _ => {}
        }
    }
}

const NUMERIC_DIAG_NARROWED_WIDENED_PLACE: &str = "E0518";

const NARROWED_WIDENED_PLACE_MESSAGE: &str = "an integer place that receives a float generator element is widened to `f64`, but this use \
     converts it back to an integer and would silently truncate the value; declare the place as \
     `number` (or `f64`), or remove the narrowing use";

const REST_SPREAD_CALLEE: &str = "__ts_aot_rest_spread";

struct BoundaryScan<'a> {
    types: &'a TypeTable,
    class_by_ty: &'a HashMap<TypeId, Rc<HirClass>>,
    class_by_name: &'a HashMap<Atom, TypeId>,
    declarations: &'a [HirDecl],
    namespace: &'a [String],
    locals: &'a HashMap<LocalId, TypeId>,
    facts: IntegralFacts,
    fields: &'a HashMap<(TypeId, Atom), TypeId>,
    globals: &'a HashSet<Atom>,
    ret: TypeId,
    seen: HashSet<Span>,
    narrowed: Vec<Span>,
}

impl<'a> BoundaryScan<'a> {
    fn is_provably_integral(&self, value: &HirExpr) -> bool {
        is_provably_integral(value, self.types, &self.facts)
    }

    fn owner_class(&self, owner: &HirExpr) -> Option<(&'a HirClass, bool)> {
        if let HirExpr::Global { name, .. } = owner
            && let Some(class) = find_class_in_scope(self.declarations, self.namespace, name)
        {
            return Some((class, true));
        }
        let ty = class_of(owner.ty(), self.types)?;
        class_by_type(self.declarations, ty).map(|class| (class, false))
    }

    fn call_params(&self, callee: &HirCallee) -> Option<Vec<ArgumentBoundary>> {
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        match inner.as_ref() {
            HirExpr::Global { name, .. } => {
                let function = find_function_in_scope(self.declarations, self.namespace, name)?;
                Some(parameter_boundaries(&function.params, 0, self.types))
            }
            HirExpr::Field {
                owner, field_name, ..
            } => {
                let (class, is_static) = self.owner_class(owner)?;
                let method = scoped_method(
                    self.declarations,
                    self.namespace,
                    class,
                    field_name,
                    is_static,
                )?;
                let receiver = usize::from(
                    method
                        .params
                        .first()
                        .is_some_and(|param| param.name.as_str() == "this"),
                );
                Some(parameter_boundaries(&method.params, receiver, self.types))
            }
            _ => None,
        }
    }

    fn constructor_params(&self, callee: &HirExpr) -> Option<Vec<ArgumentBoundary>> {
        let (class, _) = self.owner_class(callee)?;
        let constructor = inherited_constructor(self.declarations, self.namespace, class)?;
        let receiver = usize::from(
            constructor
                .params
                .first()
                .is_some_and(|param| param.name.as_str() == "this"),
        );
        Some(parameter_boundaries(
            &constructor.params,
            receiver,
            self.types,
        ))
    }

    fn field_widened(&self, owner: &HirExpr, field_name: &Atom) -> bool {
        let Some(owner) = class_of(owner.ty(), self.types) else {
            return false;
        };
        declaring_class(self.class_by_ty, self.class_by_name, owner, field_name)
            .is_some_and(|class| self.fields.contains_key(&(class, field_name.clone())))
    }

    fn float_value(&self, expr: &HirExpr, widened: bool) -> bool {
        match expr {
            HirExpr::Float(..) => true,
            HirExpr::Int(..)
            | HirExpr::String(..)
            | HirExpr::Bool(..)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Unit(_)
            | HirExpr::BigInt { .. }
            | HirExpr::RegExp { .. } => false,
            HirExpr::Local { id, ty, .. } => {
                if self.locals.contains_key(id) {
                    widened
                } else {
                    float_type_of(*ty, self.types).is_some()
                }
            }
            HirExpr::Global { name, ty, .. } => {
                if self.globals.contains(name) {
                    widened
                } else {
                    float_type_of(*ty, self.types).is_some()
                }
            }
            HirExpr::Field {
                owner,
                field_name,
                ty,
                ..
            } => {
                if self.field_widened(owner, field_name) {
                    widened
                } else {
                    float_type_of(*ty, self.types).is_some()
                }
            }
            HirExpr::Binary { op, lhs, rhs, .. } if is_arithmetic_op(*op) => {
                self.float_value(lhs, widened) || self.float_value(rhs, widened)
            }
            HirExpr::Unary {
                op: HirUnaryOp::Neg,
                expr,
                ty,
                ..
            } => self.float_value(expr, widened) || float_type_of(*ty, self.types).is_some(),
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => self.float_value(then_branch, widened) || self.float_value(else_branch, widened),
            HirExpr::Sequence { exprs, .. } => exprs
                .last()
                .is_some_and(|expr| self.float_value(expr, widened)),
            HirExpr::TypeAssertion { target, .. } => float_type_of(*target, self.types).is_some(),
            HirExpr::Await { expr, ty, .. } => self.await_value_float(*ty, expr),
            other => float_type_of(other.ty(), self.types).is_some(),
        }
    }

    fn await_value_float(&self, awaited: TypeId, inner: &HirExpr) -> bool {
        match self.await_promise_ok(awaited, inner) {
            Some(ok) => float_type_of(ok, self.types).is_some(),
            None => float_type_of(awaited, self.types).is_some(),
        }
    }

    fn await_promise_ok(&self, awaited: TypeId, inner: &HirExpr) -> Option<TypeId> {
        if let Some(Type::Promise { ok, .. }) = self.types.resolve(awaited) {
            return Some(*ok);
        }
        if let Some(Type::Promise { ok, .. }) = self.types.resolve(inner.ty()) {
            return Some(*ok);
        }
        let HirExpr::Call {
            callee: HirCallee::Indirect(callee),
            ..
        } = inner
        else {
            return None;
        };
        let HirExpr::Global { name, .. } = callee.as_ref() else {
            return None;
        };
        let function = find_function_in_scope(self.declarations, self.namespace, name)?;
        match self.types.resolve(function.ret) {
            Some(Type::Promise { ok, .. }) => Some(*ok),
            Some(_) => Some(function.ret),
            None => None,
        }
    }

    fn narrows(&self, value: &HirExpr, expected: TypeId) -> bool {
        is_integer_boundary(expected, self.types)
            && self.float_value(value, true)
            && !self.float_value(value, false)
    }

    fn report(&mut self, span: Span) {
        if self.seen.insert(span) {
            self.narrowed.push(span);
        }
    }

    fn check(&mut self, value: &HirExpr, expected: TypeId) {
        if self.is_provably_integral(value) {
            return;
        }
        if self.narrows(value, expected) {
            let span = value.span();
            self.report(span);
        }
    }

    fn check_argument(&mut self, value: &HirExpr, expected: TypeId) {
        if self.is_provably_integral(value) {
            return;
        }
        if is_integer_boundary(expected, self.types) && self.float_value(value, true) {
            let span = value.span();
            self.report(span);
        }
    }

    fn check_arguments(&mut self, args: &[HirExpr], params: &[ArgumentBoundary]) {
        let rest = params.iter().position(|param| param.rest);
        for (index, arg) in args.iter().enumerate() {
            let expected = match rest {
                Some(position) if index >= position => params[position].ty,
                _ => match params.get(index) {
                    Some(param) => param.ty,
                    None => continue,
                },
            };
            if rest.is_some_and(|position| index >= position) {
                self.check_spread_argument(arg, expected);
            } else {
                self.check_argument(arg, expected);
            }
        }
    }

    fn check_spread_argument(&mut self, arg: &HirExpr, element: TypeId) {
        match arg {
            HirExpr::ArrayLiteral { elements, .. } => {
                for element_expr in elements {
                    self.check_argument(element_expr, element);
                }
            }
            HirExpr::Call {
                callee: HirCallee::Runtime { name, .. },
                args,
                ..
            } if name.as_str() == REST_SPREAD_CALLEE => {
                if let Some(inner) = args.first() {
                    self.check_spread_argument(inner, element);
                }
            }
            _ => self.check_argument(arg, element),
        }
    }
}

impl Visitor for BoundaryScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match stmt {
            HirStmt::Let {
                ty,
                init: Some(init),
                ..
            } => self.check(init, *ty),
            HirStmt::Return { value: Some(expr) } => self.check(expr, self.ret),
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExpr::Closure {
            ty, captures, body, ..
        } = expr
        {
            let saved = self.ret;
            let closure_ret = match self.types.resolve(*ty) {
                Some(Type::Fn { ret, .. }) => Some(*ret),
                _ => None,
            };
            if let Some(closure_ret) = closure_ret {
                self.ret = closure_ret;
            }
            for capture in captures {
                self.visit_expr(capture);
            }
            for stmt in body {
                self.visit_stmt(stmt);
            }
            self.ret = saved;
            return;
        }
        match expr {
            HirExpr::Assignment { target, value, .. } => self.check(value, target.ty()),
            HirExpr::CompoundUpdate { target, rhs, .. } => self.check(rhs, target.ty()),
            HirExpr::Call { callee, args, .. } => {
                if let Some(params) = self.call_params(callee) {
                    self.check_arguments(args, &params);
                }
            }
            HirExpr::New { callee, args, .. } => {
                if let Some(params) = self.constructor_params(callee) {
                    self.check_arguments(args, &params);
                }
            }
            HirExpr::Index { owner, index, .. }
                if matches!(self.types.resolve(owner.ty()), Some(Type::Array { .. }))
                    && !self.is_provably_integral(index)
                    && self.float_value(index, true)
                    && !self.float_value(index, false) =>
            {
                let span = index.span();
                self.report(span);
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

struct BoundaryTables<'a> {
    tables: &'a ClassTables<'a>,
    types: &'a TypeTable,
    declarations: &'a [HirDecl],
    field_inits: &'a HashMap<TypeId, Vec<(Atom, HirExpr)>>,
    fields: &'a HashMap<(TypeId, Atom), TypeId>,
    globals: &'a HashSet<Atom>,
    locals_by_fn: &'a HashMap<Atom, HashMap<LocalId, TypeId>>,
}

fn scan_function_boundaries(
    function: &HirFunction,
    key: &Atom,
    namespace: &[String],
    boundary: &BoundaryTables<'_>,
    ctx: &mut PassContext,
) {
    let empty: HashMap<LocalId, TypeId> = HashMap::new();
    let locals = boundary.locals_by_fn.get(key).unwrap_or(&empty);
    if locals.is_empty() && boundary.fields.is_empty() && boundary.globals.is_empty() {
        return;
    }
    let field_exprs = field_inits_for_types(
        &constructed_class_types(function, boundary.tables.by_ty, boundary.tables.by_name),
        boundary.tables.by_ty,
        boundary.field_inits,
    );
    let mut scan = BoundaryScan {
        types: boundary.types,
        class_by_ty: boundary.tables.by_ty,
        class_by_name: boundary.tables.by_name,
        declarations: boundary.declarations,
        namespace,
        locals,
        facts: collect_integral_locals(function, boundary.types, &field_exprs),
        fields: boundary.fields,
        globals: boundary.globals,
        ret: function.ret,
        seen: HashSet::new(),
        narrowed: Vec::new(),
    };
    for stmt in &function.body {
        scan.visit_stmt(stmt);
    }
    for span in scan.narrowed {
        ctx.error(
            NUMERIC_DIAG_NARROWED_WIDENED_PLACE,
            NARROWED_WIDENED_PLACE_MESSAGE,
            span,
        );
    }
}

fn scan_narrowed_boundaries(
    decls: &[HirDecl],
    boundary: &BoundaryTables<'_>,
    path: &mut Vec<String>,
    ctx: &mut PassContext,
) {
    for decl in decls {
        match decl {
            HirDecl::Function(function) => {
                let key = ts_aot_ir_hir::qualified_name(path, function.name.as_str());
                scan_function_boundaries(function, &key, path, boundary, ctx);
            }
            HirDecl::Class(class) => {
                let class_name = class.name.clone();
                for method in &class.methods {
                    let key = ts_aot_ir_hir::qualified_name(
                        path,
                        format!("{}::{}", class_name.as_str(), method.name.as_str()).as_str(),
                    );
                    scan_function_boundaries(method, &key, path, boundary, ctx);
                }
            }
            HirDecl::Namespace { name, members } => {
                let name = name.as_str().to_owned();
                path.push(name);
                scan_narrowed_boundaries(members, boundary, path, ctx);
                path.pop();
            }
            _ => {}
        }
    }
}

pub fn widen_numeric_places_after_specialization(
    program: &mut HirProgram,
    types: &mut TypeTable,
    ctx: &mut PassContext,
) {
    let table = super::collect_class_index(&program.declarations);
    let class_by_ty: HashMap<TypeId, Rc<HirClass>> =
        table.values().map(|c| (c.ty, Rc::clone(c))).collect();
    let class_by_name: HashMap<Atom, TypeId> =
        table.values().map(|c| (c.name.clone(), c.ty)).collect();
    let mut fn_ret: HashMap<Atom, TypeId> = HashMap::new();
    collect_fn_ret(&program.declarations, &mut fn_ret);
    let mut call_elements: HashMap<Atom, CallElement> = HashMap::new();
    collect_call_elements(&program.declarations, types, &mut call_elements);
    let f64_ty = existing_f64(types);
    let tables = ClassTables {
        by_ty: &class_by_ty,
        by_name: &class_by_name,
        fn_ret: &fn_ret,
        calls: &call_elements,
    };
    let mut state = WidenState {
        tables: &tables,
        types,
        f64_ty,
        fields: HashMap::new(),
        globals: HashMap::new(),
        forced_fields: HashSet::new(),
        forced_globals: HashSet::new(),
        locals_by_fn: HashMap::new(),
        path: Vec::new(),
    };
    let declarations = &mut program.declarations;
    let field_inits = &mut program.class_field_inits;
    for decl in declarations {
        widen_decl(decl, &mut state, field_inits);
    }
    let widenings = NumericWidenings {
        fields: state.fields,
        globals: state.globals,
        forced_fields: state.forced_fields,
        forced_globals: state.forced_globals,
        locals_by_fn: state.locals_by_fn,
    };
    apply_numeric_widenings(program, types, &tables, &widenings, ctx);
}

fn apply_numeric_widenings(
    program: &mut HirProgram,
    types: &TypeTable,
    tables: &ClassTables<'_>,
    widenings: &NumericWidenings,
    ctx: &mut PassContext,
) {
    let mut inferred_globals: HashSet<Atom> = HashSet::new();
    collect_inferred_globals(
        &program.declarations,
        &mut Vec::new(),
        types,
        &mut inferred_globals,
    );
    let widened: HashMap<Atom, TypeId> = widenings
        .globals
        .iter()
        .filter(|(name, _)| {
            inferred_globals.contains(*name) || widenings.forced_globals.contains(*name)
        })
        .map(|(name, ty)| (name.clone(), *ty))
        .collect();
    if !widened.is_empty() {
        retype_global_decls(&mut program.declarations, &mut Vec::new(), &widened);
        retype_global_uses(&mut program.declarations, types, &widened);
        let mut retype = GlobalRetype {
            types,
            globals: &widened,
        };
        for init in program.class_field_inits.values_mut() {
            for (_, expr) in init.iter_mut() {
                retype.visit_expr_mut(expr);
            }
        }
    }
    if !widenings.fields.is_empty() {
        retype_class_fields(&mut program.declarations, &widenings.fields);
        retype_field_reads(&mut program.declarations, tables, types, &widenings.fields);
    }
    let forced_fields: HashMap<(TypeId, Atom), TypeId> = widenings
        .fields
        .iter()
        .filter(|(field, _)| widenings.forced_fields.contains(*field))
        .map(|(field, ty)| (field.clone(), *ty))
        .collect();
    let boundary = BoundaryTables {
        tables,
        types,
        declarations: &program.declarations,
        field_inits: &program.class_field_inits,
        fields: &forced_fields,
        globals: &widenings.forced_globals,
        locals_by_fn: &widenings.locals_by_fn,
    };
    scan_narrowed_boundaries(&program.declarations, &boundary, &mut Vec::new(), ctx);
}

struct NumericWidenings {
    fields: HashMap<(TypeId, Atom), TypeId>,
    globals: HashMap<Atom, TypeId>,
    forced_fields: HashSet<(TypeId, Atom)>,
    forced_globals: HashSet<Atom>,
    locals_by_fn: HashMap<Atom, HashMap<LocalId, TypeId>>,
}

pub(super) fn widen_numeric_places(
    program: &mut HirProgram,
    types: &mut TypeTable,
    ctx: &mut PassContext,
) {
    let class_index = super::collect_class_index(&program.declarations);
    let class_by_ty: HashMap<TypeId, Rc<HirClass>> =
        class_index.values().map(|c| (c.ty, Rc::clone(c))).collect();
    let class_by_name: HashMap<Atom, TypeId> = class_index
        .values()
        .map(|c| (c.name.clone(), c.ty))
        .collect();
    let mut fn_ret: HashMap<Atom, TypeId> = HashMap::new();
    collect_fn_ret(&program.declarations, &mut fn_ret);
    let f64_ty = existing_f64(types);
    let mut call_elements: HashMap<Atom, CallElement> = HashMap::new();
    collect_call_elements(&program.declarations, types, &mut call_elements);
    let tables = ClassTables {
        by_ty: &class_by_ty,
        by_name: &class_by_name,
        fn_ret: &fn_ret,
        calls: &call_elements,
    };
    let mut state = WidenState {
        tables: &tables,
        types,
        f64_ty,
        fields: HashMap::new(),
        globals: HashMap::new(),
        forced_fields: HashSet::new(),
        forced_globals: HashSet::new(),
        locals_by_fn: HashMap::new(),
        path: Vec::new(),
    };
    let declarations = &mut program.declarations;
    let field_inits = &mut program.class_field_inits;
    for decl in declarations {
        widen_decl(decl, &mut state, field_inits);
    }
    let widenings = NumericWidenings {
        fields: state.fields,
        globals: state.globals,
        forced_fields: state.forced_fields,
        forced_globals: state.forced_globals,
        locals_by_fn: state.locals_by_fn,
    };
    apply_numeric_widenings(program, types, &tables, &widenings, ctx);
}
