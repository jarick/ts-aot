use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ts_aot_core::{Atom, LocalId, Span, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirCallee, HirClass, HirDecl, HirExpr, HirProgram, HirStmt, ObjectLiteralField, Visitor,
    VisitorMut, walk_expr, walk_expr_mut, walk_stmt, walk_stmt_mut,
};

use crate::PassContext;

const UPCAST_DIAG: &str = "E0515";

pub(super) fn parent_map(index: &HashMap<Atom, Rc<HirClass>>) -> HashMap<TypeId, TypeId> {
    let mut out = HashMap::new();
    for class in index.values() {
        if let Some(base) = &class.extends
            && let Some(parent) = index.get(base)
        {
            out.insert(class.ty, parent.ty);
        }
    }
    out
}

fn is_descendant(ty: TypeId, ancestor: TypeId, parents: &HashMap<TypeId, TypeId>) -> bool {
    let mut current = ty;
    let mut steps = 0;
    while let Some(next) = parents.get(&current).copied() {
        if next == ancestor {
            return true;
        }
        current = next;
        steps += 1;
        if steps > 64 {
            return false;
        }
    }
    false
}

fn rooted_local(expr: &HirExpr) -> Option<LocalId> {
    match expr {
        HirExpr::Local { id, .. } => Some(*id),
        HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
            rooted_local(expr)
        }
        _ => None,
    }
}

struct UpcastTables {
    parents: HashMap<TypeId, TypeId>,
    classes: HashSet<TypeId>,
    fields: HashMap<TypeId, Vec<(Atom, TypeId)>>,
    methods: HashMap<TypeId, HashMap<Atom, Vec<TypeId>>>,
    classes_by_name: HashMap<Atom, TypeId>,
    functions: HashMap<Atom, Vec<TypeId>>,
}

impl UpcastTables {
    fn collect(index: &HashMap<Atom, Rc<HirClass>>, decls: &[HirDecl]) -> Self {
        let parents = parent_map(index);
        let classes: HashSet<TypeId> = index.values().map(|class| class.ty).collect();
        let fields: HashMap<TypeId, Vec<(Atom, TypeId)>> = index
            .values()
            .map(|class| {
                (
                    class.ty,
                    class
                        .fields
                        .iter()
                        .map(|field| (field.name.clone(), field.ty))
                        .collect(),
                )
            })
            .collect();
        let methods: HashMap<TypeId, HashMap<Atom, Vec<TypeId>>> = index
            .values()
            .map(|class| {
                (
                    class.ty,
                    class
                        .methods
                        .iter()
                        .map(|method| {
                            let skip = usize::from(
                                method
                                    .params
                                    .first()
                                    .is_some_and(|param| param.name.as_str() == "this"),
                            );
                            (
                                method.name.clone(),
                                method
                                    .params
                                    .iter()
                                    .skip(skip)
                                    .map(|param| param.ty)
                                    .collect(),
                            )
                        })
                        .collect(),
                )
            })
            .collect();
        let classes_by_name: HashMap<Atom, TypeId> = index
            .values()
            .map(|class| (class.name.clone(), class.ty))
            .collect();
        let functions = collect_functions(decls);
        Self {
            parents,
            classes,
            fields,
            methods,
            classes_by_name,
            functions,
        }
    }
}

struct UpcastScan<'a> {
    parents: &'a HashMap<TypeId, TypeId>,
    classes: &'a HashSet<TypeId>,
    assigned: HashSet<LocalId>,
    candidates: Vec<(LocalId, TypeId)>,
}

impl UpcastScan<'_> {
    fn class_of(&self, ty: TypeId) -> Option<TypeId> {
        self.classes.contains(&ty).then_some(ty)
    }
}

impl Visitor for UpcastScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmt::Let {
            id,
            ty,
            init: Some(init @ HirExpr::New { .. }),
            ..
        } = stmt
            && let Some(declared) = self.class_of(*ty)
            && let Some(actual) = self.class_of(init.ty())
            && declared != actual
            && is_descendant(actual, declared, self.parents)
        {
            self.candidates.push((*id, actual));
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } = expr
            && let Some(id) = rooted_local(target)
        {
            self.assigned.insert(id);
        }
        walk_expr(self, expr);
    }
}

struct RetypeRewrite<'a> {
    actual: &'a HashMap<LocalId, TypeId>,
}

impl VisitorMut for RetypeRewrite<'_> {
    fn visit_stmt_mut(&mut self, stmt: &mut HirStmt) {
        if let HirStmt::Let { id, ty, .. } = stmt
            && let Some(actual) = self.actual.get(id)
        {
            *ty = *actual;
        }
        walk_stmt_mut(self, stmt);
    }

    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        match expr {
            HirExpr::Local { id, ty, .. } => {
                if let Some(actual) = self.actual.get(id) {
                    *ty = *actual;
                }
            }
            HirExpr::Field { owner, .. }
            | HirExpr::Index { owner, .. }
            | HirExpr::TypeAssertion { expr: owner, .. }
            | HirExpr::Await { expr: owner, .. }
            | HirExpr::OptionalChain { base: owner, .. }
            | HirExpr::Unary { expr: owner, .. } => self.visit_expr_mut(owner),
            _ => {}
        }
        walk_expr_mut(self, expr);
    }
}

struct UpcastCheck<'a> {
    classes: &'a HashSet<TypeId>,
    fields: &'a HashMap<TypeId, Vec<(Atom, TypeId)>>,
    methods: &'a HashMap<TypeId, HashMap<Atom, Vec<TypeId>>>,
    classes_by_name: &'a HashMap<Atom, TypeId>,
    functions: &'a HashMap<Atom, Vec<TypeId>>,
    types: &'a TypeTable,
    retyped: &'a HashSet<LocalId>,
    current_ret: TypeId,
    errors: Vec<(String, Span)>,
}

impl UpcastCheck<'_> {
    fn class_of(&self, ty: TypeId) -> Option<TypeId> {
        match self.types.resolve(ty) {
            Some(Type::Optional { inner, .. }) => self.class_of(*inner),
            _ => self.classes.contains(&ty).then_some(ty),
        }
    }

    fn field_ty(&self, owner: TypeId, name: &Atom) -> Option<TypeId> {
        self.fields
            .get(&owner)?
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, ty)| *ty)
    }

    fn method_params(&self, owner: TypeId, name: &Atom) -> Option<Vec<TypeId>> {
        self.methods.get(&owner)?.get(name).cloned()
    }

    fn callee_params(&self, callee: &HirCallee, arity: usize) -> Vec<Option<TypeId>> {
        let HirCallee::Indirect(inner) = callee else {
            return Vec::new();
        };
        match inner.as_ref() {
            HirExpr::Global { name, .. } => self
                .functions
                .get(name)
                .map(|params| params.iter().map(|ty| Some(*ty)).collect())
                .unwrap_or_default(),
            HirExpr::Field {
                owner, field_name, ..
            } => {
                if field_name.as_str() == "push"
                    && arity == 1
                    && let Some(Type::Array { element }) = self.types.resolve(owner.ty())
                {
                    return vec![Some(*element)];
                }
                let Some(class) = self.class_of(owner.ty()) else {
                    return Vec::new();
                };
                self.method_params(class, field_name)
                    .map(|params| params.iter().map(|ty| Some(*ty)).collect())
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    fn constructor_params(&self, callee: &HirExpr) -> Vec<Option<TypeId>> {
        let HirExpr::Global { name, .. } = callee else {
            return Vec::new();
        };
        let Some(class) = self.classes_by_name.get(name) else {
            return Vec::new();
        };
        self.method_params(*class, &Atom::from("constructor"))
            .map(|params| params.iter().map(|ty| Some(*ty)).collect())
            .unwrap_or_default()
    }

    fn check_value(&mut self, expr: &HirExpr, expected: Option<TypeId>) {
        if let HirExpr::Local { id, .. } = expr
            && self.retyped.contains(id)
            && expected.is_some()
        {
            self.errors.push((
                "this binding is declared with a base class but its initializer is a subclass \
                 instance, so this AOT target lowers the binding with the subclass type: a base \
                 class and its subclass are distinct Rust structs, and the value cannot be passed, \
                 stored or returned where the base class is required. Use the binding for member \
                 access, field writes, comparisons and `instanceof`, or declare it with the \
                 subclass type"
                    .to_owned(),
                expr.span(),
            ));
        }
        self.walk(expr, expected);
    }

    fn walk(&mut self, expr: &HirExpr, expected: Option<TypeId>) {
        match expr {
            HirExpr::Unit(_)
            | HirExpr::Bool(_, _)
            | HirExpr::Int(_, _)
            | HirExpr::Float(_, _)
            | HirExpr::String(_, _)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Local { .. }
            | HirExpr::Global { .. }
            | HirExpr::DefaultConstruct { .. }
            | HirExpr::RegExp { .. }
            | HirExpr::BigInt { .. } => {}
            HirExpr::Field { owner, .. } => self.check_value(owner, None),
            HirExpr::Index { owner, index, .. } => {
                self.check_value(owner, None);
                self.check_value(index, None);
            }
            HirExpr::Call { callee, args, .. } => {
                let params = self.callee_params(callee, args.len());
                for (index, arg) in args.iter().enumerate() {
                    self.check_value(arg, params.get(index).copied().flatten());
                }
                if let HirCallee::Indirect(inner) = callee {
                    self.check_value(inner, None);
                }
            }
            HirExpr::New { callee, args, .. } => {
                let params = self.constructor_params(callee);
                for (index, arg) in args.iter().enumerate() {
                    self.check_value(arg, params.get(index).copied().flatten());
                }
                self.check_value(callee, None);
            }
            HirExpr::Binary { lhs, rhs, .. } => {
                self.check_value(lhs, None);
                self.check_value(rhs, None);
            }
            HirExpr::Unary { expr, .. } | HirExpr::Await { expr, .. } => {
                self.check_value(expr, None);
            }
            HirExpr::Yield { expr, .. } => {
                if let Some(value) = expr {
                    self.check_value(value, None);
                }
            }
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.check_value(cond, None);
                self.check_value(then_branch, expected);
                self.check_value(else_branch, expected);
            }
            HirExpr::ArrayLiteral { elements, ty, .. } => {
                let element = expected
                    .and_then(|expected| match self.types.resolve(expected) {
                        Some(Type::Array { element }) => Some(*element),
                        _ => None,
                    })
                    .or_else(|| match self.types.resolve(*ty) {
                        Some(Type::Array { element }) => Some(*element),
                        _ => None,
                    });
                for item in elements {
                    self.check_value(item, element);
                }
            }
            HirExpr::StructLiteral { ty, fields, .. } => {
                for (field, value) in fields {
                    let field_ty = self.class_of(*ty).and_then(|owner| {
                        self.fields
                            .get(&owner)?
                            .get(field.raw() as usize)
                            .map(|(_, ty)| *ty)
                    });
                    self.check_value(value, field_ty);
                }
            }
            HirExpr::ObjectLiteral { fields, ty, .. } => {
                for field in fields {
                    let field_ty = match field {
                        ObjectLiteralField::Property { name, .. } => self
                            .class_of(*ty)
                            .and_then(|owner| self.field_ty(owner, name)),
                        ObjectLiteralField::Spread(_) => None,
                    };
                    self.check_value(field.value(), field_ty);
                }
            }
            HirExpr::Sequence { exprs, .. } => {
                let last = exprs.len().saturating_sub(1);
                for (index, item) in exprs.iter().enumerate() {
                    if index == last {
                        self.check_value(item, expected);
                    } else {
                        self.check_value(item, None);
                    }
                }
            }
            HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
                self.check_value(expr, expected);
            }
            HirExpr::Assignment { target, value, .. } => {
                let target_ty = target.ty();
                self.check_value(target, None);
                self.check_value(value, Some(target_ty));
            }
            HirExpr::CompoundUpdate { target, rhs, .. } => {
                self.check_value(target, None);
                self.check_value(rhs, None);
            }
            HirExpr::Closure { captures, body, .. } => {
                for capture in captures {
                    self.check_value(capture, None);
                }
                for stmt in body {
                    self.check_stmt(stmt);
                }
            }
            HirExpr::Template {
                tag, expressions, ..
            } => {
                if let Some(tag) = tag {
                    self.check_value(tag, None);
                }
                for expression in expressions {
                    self.check_value(expression, None);
                }
            }
            HirExpr::Import { source, .. } => self.check_value(source, None),
        }
    }

    fn check_stmt(&mut self, stmt: &HirStmt) {
        match stmt {
            HirStmt::Block(stmts) => {
                for stmt in stmts {
                    self.check_stmt(stmt);
                }
            }
            HirStmt::Let {
                id,
                ty,
                init: Some(init),
                ..
            } => {
                if self.retyped.contains(id) {
                    self.check_value(init, None);
                } else {
                    self.check_value(init, Some(*ty));
                }
            }
            HirStmt::Let { init: None, .. } => {}
            HirStmt::Expr { expr } => self.check_value(expr, None),
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                self.check_value(cond, None);
                self.check_stmt(then);
                if let Some(otherwise) = otherwise {
                    self.check_stmt(otherwise);
                }
            }
            HirStmt::While { cond, body } => {
                self.check_value(cond, None);
                self.check_stmt(body);
            }
            HirStmt::DoWhile { body, cond } => {
                self.check_stmt(body);
                self.check_value(cond, None);
            }
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                self.check_value(iter, None);
                self.check_stmt(body);
            }
            HirStmt::Switch { disc, cases } => {
                self.check_value(disc, None);
                for case in cases {
                    if let Some(test) = &case.test {
                        self.check_value(test, None);
                    }
                    for stmt in &case.body {
                        self.check_stmt(stmt);
                    }
                }
            }
            HirStmt::Return { value: Some(value) } => {
                let ret = self.current_ret;
                self.check_value(value, Some(ret));
            }
            HirStmt::Return { value: None } | HirStmt::Break { .. } | HirStmt::Continue { .. } => {}
            HirStmt::Throw { expr } => self.check_value(expr, None),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.check_stmt(body);
                if let Some(catch) = catch {
                    self.check_stmt(&catch.body);
                }
                if let Some(finally) = finally {
                    self.check_stmt(finally);
                }
            }
            HirStmt::Decl(_) => {}
        }
    }
}

struct InstanceOfFold<'a> {
    parents: &'a HashMap<TypeId, TypeId>,
    classes: &'a HashSet<TypeId>,
    classes_by_name: &'a HashMap<Atom, TypeId>,
    types: &'a TypeTable,
}

impl InstanceOfFold<'_> {
    fn class_of(&self, ty: TypeId) -> Option<TypeId> {
        match self.types.resolve(ty) {
            Some(Type::Optional { inner, .. }) => self.class_of(*inner),
            _ => self.classes.contains(&ty).then_some(ty),
        }
    }
}

impl VisitorMut for InstanceOfFold<'_> {
    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        if let HirExpr::Binary {
            op: ts_aot_ir_hir::HirBinaryOp::InstanceOf,
            lhs,
            rhs,
            ty,
            span,
        } = expr
            && let HirExpr::Global { name, .. } = rhs.as_ref()
            && let Some(target) = self.classes_by_name.get(name).copied()
            && let Some(actual) = self.class_of(lhs.ty())
        {
            let decided = actual == target || is_descendant(actual, target, self.parents);
            let evaluated = matches!(
                lhs.as_ref(),
                HirExpr::Local { .. }
                    | HirExpr::Global { .. }
                    | HirExpr::Unit(_)
                    | HirExpr::Bool(_, _)
                    | HirExpr::Int(_, _)
                    | HirExpr::Float(_, _)
                    | HirExpr::String(_, _)
                    | HirExpr::Null(_)
                    | HirExpr::Undefined(_)
            );
            let span = *span;
            let bool_ty = *ty;
            *expr = if evaluated {
                HirExpr::Bool(decided, span)
            } else {
                HirExpr::Sequence {
                    exprs: vec![(**lhs).clone(), HirExpr::Bool(decided, span)],
                    ty: bool_ty,
                    span,
                }
            };
            return;
        }
        walk_expr_mut(self, expr);
    }
}

fn process_body(
    body: &mut [HirStmt],
    ret: TypeId,
    tables: &UpcastTables,
    types: &TypeTable,
    ctx: &mut PassContext,
) {
    let mut scan = UpcastScan {
        parents: &tables.parents,
        classes: &tables.classes,
        assigned: HashSet::new(),
        candidates: Vec::new(),
    };
    for stmt in body.iter() {
        scan.visit_stmt(stmt);
    }
    let mut actual: HashMap<LocalId, TypeId> = HashMap::new();
    for (id, ty) in scan.candidates {
        if !scan.assigned.contains(&id) && !actual.contains_key(&id) {
            actual.insert(id, ty);
        }
    }
    let retyped: HashSet<LocalId> = actual.keys().copied().collect();
    if !retyped.is_empty() {
        let mut rewrite = RetypeRewrite { actual: &actual };
        for stmt in body.iter_mut() {
            rewrite.visit_stmt_mut(stmt);
        }
    }
    let mut fold = InstanceOfFold {
        parents: &tables.parents,
        classes: &tables.classes,
        classes_by_name: &tables.classes_by_name,
        types,
    };
    for stmt in body.iter_mut() {
        fold.visit_stmt_mut(stmt);
    }
    let mut check = UpcastCheck {
        classes: &tables.classes,
        fields: &tables.fields,
        methods: &tables.methods,
        classes_by_name: &tables.classes_by_name,
        functions: &tables.functions,
        types,
        retyped: &retyped,
        current_ret: ret,
        errors: Vec::new(),
    };
    for stmt in body.iter() {
        check.check_stmt(stmt);
    }
    for (message, span) in check.errors {
        ctx.error(UPCAST_DIAG, message, span);
    }
}

fn walk_nested_decls(
    stmt: &mut HirStmt,
    tables: &UpcastTables,
    types: &TypeTable,
    ctx: &mut PassContext,
) {
    match stmt {
        HirStmt::Decl(decl) => walk_decl(decl, tables, types, ctx),
        HirStmt::Block(stmts) => {
            for stmt in stmts.iter_mut() {
                walk_nested_decls(stmt, tables, types, ctx);
            }
        }
        HirStmt::If {
            then, otherwise, ..
        } => {
            walk_nested_decls(then, tables, types, ctx);
            if let Some(otherwise) = otherwise {
                walk_nested_decls(otherwise, tables, types, ctx);
            }
        }
        HirStmt::While { body, .. } | HirStmt::DoWhile { body, .. } => {
            walk_nested_decls(body, tables, types, ctx);
        }
        HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => {
            walk_nested_decls(body, tables, types, ctx);
        }
        HirStmt::Switch { cases, .. } => {
            for case in cases.iter_mut() {
                for stmt in case.body.iter_mut() {
                    walk_nested_decls(stmt, tables, types, ctx);
                }
            }
        }
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            walk_nested_decls(body, tables, types, ctx);
            if let Some(catch) = catch {
                walk_nested_decls(&mut catch.body, tables, types, ctx);
            }
            if let Some(finally) = finally {
                walk_nested_decls(finally, tables, types, ctx);
            }
        }
        HirStmt::Let { .. }
        | HirStmt::Expr { .. }
        | HirStmt::Return { .. }
        | HirStmt::Break { .. }
        | HirStmt::Continue { .. }
        | HirStmt::Throw { .. } => {}
    }
}

fn walk_decl(decl: &mut HirDecl, tables: &UpcastTables, types: &TypeTable, ctx: &mut PassContext) {
    match decl {
        HirDecl::Function(function) => {
            for stmt in function.body.iter_mut() {
                walk_nested_decls(stmt, tables, types, ctx);
            }
            let ret = function.ret;
            process_body(&mut function.body, ret, tables, types, ctx);
        }
        HirDecl::Class(class) => {
            for method in class.methods.iter_mut() {
                let ret = method.ret;
                process_body(&mut method.body, ret, tables, types, ctx);
            }
        }
        HirDecl::Namespace { members, .. } => {
            for member in members {
                walk_decl(member, tables, types, ctx);
            }
        }
        HirDecl::TypeAlias { .. }
        | HirDecl::Enum { .. }
        | HirDecl::Global { .. }
        | HirDecl::Interface { .. } => {}
    }
}

pub(super) fn retype_upcasts(
    program: &mut HirProgram,
    index: &HashMap<Atom, Rc<HirClass>>,
    types: &TypeTable,
    ctx: &mut PassContext,
) {
    let tables = UpcastTables::collect(index, &program.declarations);
    for decl in &mut program.declarations {
        walk_decl(decl, &tables, types, ctx);
    }
}

fn collect_functions(decls: &[HirDecl]) -> HashMap<Atom, Vec<TypeId>> {
    let mut out = HashMap::new();
    fn walk(decls: &[HirDecl], out: &mut HashMap<Atom, Vec<TypeId>>) {
        for decl in decls {
            match decl {
                HirDecl::Function(function) => {
                    out.insert(
                        function.name.clone(),
                        function.params.iter().map(|param| param.ty).collect(),
                    );
                }
                HirDecl::Namespace { members, .. } => walk(members, out),
                HirDecl::Class(_)
                | HirDecl::TypeAlias { .. }
                | HirDecl::Enum { .. }
                | HirDecl::Global { .. }
                | HirDecl::Interface { .. } => {}
            }
        }
    }
    walk(decls, &mut out);
    out
}
