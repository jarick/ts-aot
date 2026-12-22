use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ts_aot_core::{Atom, LocalId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirBinaryOp, HirCallee, HirClass, HirDecl, HirExpr, HirFunction, HirProgram, HirStmt,
    HirUnaryOp, Visitor, VisitorMut, walk_expr, walk_expr_mut, walk_stmt, walk_stmt_mut,
};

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

struct NumericScan<'a> {
    types: &'a TypeTable,
    class_by_ty: &'a HashMap<TypeId, Rc<HirClass>>,
    class_by_name: &'a HashMap<Atom, TypeId>,
    fn_ret: &'a HashMap<Atom, TypeId>,
    f64_ty: Option<TypeId>,
    inferred: HashSet<LocalId>,
    deferred: &'a HashSet<LocalId>,
    locals: HashMap<LocalId, TypeId>,
    fields: &'a mut HashMap<(TypeId, Atom), TypeId>,
    globals: &'a mut HashMap<Atom, TypeId>,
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
        if let HirStmt::ForOf { binding, iter, .. } = stmt {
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
        if !mentions_local(value, self.deferred) {
            return None;
        }
        self.f64_ty
    }
    fn record(&mut self, target: &HirExpr, float: TypeId) {
        match target {
            HirExpr::Local { id, ty, .. } => {
                if is_integer_type(*ty, self.types) && self.inferred.contains(id) {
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
                            .any(|field| field.name == *field_name && field.inferred)
                    })
                {
                    self.fields
                        .entry((class, field_name.clone()))
                        .or_insert(float);
                }
            }
            HirExpr::TypeAssertion { expr, .. } => self.record(expr, float),
            HirExpr::Global { name, ty, .. } if is_integer_type(*ty, self.types) => {
                self.globals.entry(name.clone()).or_insert(float);
            }
            _ => {}
        }
    }
}

impl Visitor for NumericScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, value, .. } => {
                if let Some(float) = self
                    .value_float_ty(value)
                    .or_else(|| self.deferred_float_ty(value, None))
                {
                    self.record(target, float);
                }
            }
            HirExpr::CompoundUpdate {
                target, op, rhs, ..
            } => {
                if let Some(float) = self
                    .value_float_ty(rhs)
                    .or_else(|| self.deferred_float_ty(rhs, Some(*op)))
                {
                    self.record(target, float);
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

struct InferredScan {
    ids: HashSet<LocalId>,
}

impl Visitor for InferredScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmt::Let {
            id, inferred: true, ..
        } = stmt
        {
            self.ids.insert(*id);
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

fn widen_function(
    function: &mut HirFunction,
    tables: &ClassTables<'_>,
    types: &TypeTable,
    f64_ty: Option<TypeId>,
    fields: &mut HashMap<(TypeId, Atom), TypeId>,
    globals: &mut HashMap<Atom, TypeId>,
) {
    let mut local_inits: HashMap<LocalId, HirExpr> = HashMap::new();
    collect_local_inits(&function.body, &mut local_inits);
    let mut inferred = InferredScan {
        ids: HashSet::new(),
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
    let mut scan = NumericScan {
        types,
        class_by_ty: tables.by_ty,
        class_by_name: tables.by_name,
        fn_ret: tables.fn_ret,
        f64_ty,
        inferred: inferred.ids,
        deferred: &deferred.ids,
        locals: HashMap::new(),
        fields,
        globals,
    };
    for stmt in &function.body {
        scan.visit_stmt(stmt);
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
    let mut retype = LocalRetype { locals: &locals };
    for stmt in &mut function.body {
        retype.visit_stmt_mut(stmt);
    }
}

struct ClassTables<'a> {
    by_ty: &'a HashMap<TypeId, Rc<HirClass>>,
    by_name: &'a HashMap<Atom, TypeId>,
    fn_ret: &'a HashMap<Atom, TypeId>,
    calls: &'a HashMap<Atom, CallElement>,
}

fn widen_decl(
    decl: &mut HirDecl,
    tables: &ClassTables<'_>,
    types: &TypeTable,
    f64_ty: Option<TypeId>,
    fields: &mut HashMap<(TypeId, Atom), TypeId>,
    globals: &mut HashMap<Atom, TypeId>,
) {
    match decl {
        HirDecl::Function(function) => {
            widen_function(function, tables, types, f64_ty, fields, globals);
        }
        HirDecl::Class(class) => {
            for method in &mut class.methods {
                widen_function(method, tables, types, f64_ty, fields, globals);
            }
        }
        HirDecl::Namespace { members, .. } => {
            for member in members {
                widen_decl(member, tables, types, f64_ty, fields, globals);
            }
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

pub fn widen_numeric_places_after_specialization(program: &mut HirProgram, types: &mut TypeTable) {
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
    let mut fields: HashMap<(TypeId, Atom), TypeId> = HashMap::new();
    let mut globals: HashMap<Atom, TypeId> = HashMap::new();
    for decl in &mut program.declarations {
        widen_decl(decl, &tables, types, f64_ty, &mut fields, &mut globals);
    }
    apply_numeric_widenings(program, types, &tables, fields, globals);
}

fn apply_numeric_widenings(
    program: &mut HirProgram,
    types: &TypeTable,
    tables: &ClassTables<'_>,
    fields: HashMap<(TypeId, Atom), TypeId>,
    globals: HashMap<Atom, TypeId>,
) {
    let mut inferred_globals: HashSet<Atom> = HashSet::new();
    collect_inferred_globals(
        &program.declarations,
        &mut Vec::new(),
        types,
        &mut inferred_globals,
    );
    let widened: HashMap<Atom, TypeId> = globals
        .into_iter()
        .filter(|(name, _)| inferred_globals.contains(name))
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
    if fields.is_empty() {
        return;
    }
    retype_class_fields(&mut program.declarations, &fields);
    retype_field_reads(&mut program.declarations, tables, types, &fields);
}

pub(super) fn widen_numeric_places(program: &mut HirProgram, types: &mut TypeTable) {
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
    let mut fields: HashMap<(TypeId, Atom), TypeId> = HashMap::new();
    let mut globals: HashMap<Atom, TypeId> = HashMap::new();
    for decl in &mut program.declarations {
        let tables = ClassTables {
            by_ty: &class_by_ty,
            by_name: &class_by_name,
            fn_ret: &fn_ret,
            calls: &call_elements,
        };
        widen_decl(decl, &tables, types, f64_ty, &mut fields, &mut globals);
    }
    let tables = ClassTables {
        by_ty: &class_by_ty,
        by_name: &class_by_name,
        fn_ret: &fn_ret,
        calls: &call_elements,
    };
    apply_numeric_widenings(program, types, &tables, fields, globals);
}
