use std::collections::{HashMap, HashSet};

use ts_aot_core::{Atom, LocalId, Span, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirBinaryOp, HirCallee, HirDecl, HirExpr, HirFunction, HirProgram, HirStmt, VisitorMut,
    walk_expr_mut, walk_stmt_mut,
};

use crate::PassContext;
use crate::hir_to_mir::qualified_name;

use super::diagnostics::{GENERATOR_DIAG_UNSUPPORTED_YIELD, GENERATOR_DIAG_VALUE_PLACE_MISMATCH};

const GENERATOR_VALUE_PLACE_MESSAGE: &str = "a call to a generator function produces a \
                                             `Generator<...>` value, which this AOT target cannot \
                                             store in a place of the declared type; iterate the \
                                             call with `for...of`, operate on it with `.next()`, \
                                             or declare the local place as `Generator<...>`";

const GENERATOR_REASSIGNMENT_MESSAGE: &str = "a `Generator<...>` place cannot be reassigned: the \
                                              AOT target consumes the generator state machine when \
                                              it is stored, and a generator value has no clone; \
                                              declare a separate `const` place for each generator";

const GENERATOR_COPY_MESSAGE: &str = "a `Generator<...>` value cannot be copied into another \
                                      place: the AOT target consumes the generator state machine \
                                      when it is stored, and a generator value has no clone; \
                                      consume the original place with `.next()` or `for...of`, or \
                                      call the generator function again";

pub(super) fn propagate_generator_types(
    program: &mut HirProgram,
    types: &mut TypeTable,
    ctx: &mut PassContext,
    generator_fn_names: &HashSet<Atom>,
    non_generator_names: &HashSet<Atom>,
) {
    const MAX_PROPAGATION_PASSES: usize = 16;
    let gen_types = collect_generator_name_types(program, generator_fn_names);

    let mut functions: Vec<(&mut HirFunction, Vec<String>)> = Vec::new();
    for decl in &mut program.declarations {
        collect_functions_with_path_mut(decl, &mut Vec::new(), &mut functions);
    }
    for (f, namespace_path) in functions {
        let mut generator_locals: HashMap<LocalId, TypeId> = HashMap::new();
        let mut reported_generator_value_uses: HashSet<(Atom, Span)> = HashSet::new();
        let mut reported_value_place_uses: HashSet<Span> = HashSet::new();
        let mut converged = false;
        for _ in 0..MAX_PROPAGATION_PASSES {
            let before = generator_locals.clone();
            let before_reported = reported_generator_value_uses.clone();
            let mut walker = GenTypeWalker {
                generator_fn_names,
                non_generator_names,
                name_to_gen_ty: &gen_types.by_name,
                method_to_gen_ty: &gen_types.by_method,
                namespace_path: &namespace_path,
                generator_locals: std::mem::take(&mut generator_locals),
                reported_generator_value_uses: std::mem::take(&mut reported_generator_value_uses),
                reported_value_place_uses: std::mem::take(&mut reported_value_place_uses),
                retyped: 0,
                types: &mut *types,
                ctx: &mut *ctx,
            };
            walker.run(&mut f.body);
            generator_locals = walker.generator_locals;
            reported_generator_value_uses = walker.reported_generator_value_uses;
            reported_value_place_uses = walker.reported_value_place_uses;
            if generator_locals == before && reported_generator_value_uses == before_reported {
                converged = true;
                break;
            }
        }
        if !converged {
            let qualified = qualified_name(&namespace_path, f.name.as_str());
            ctx.warning(
                "P0005",
                format!(
                    "generator type propagation did not converge after \
                     {MAX_PROPAGATION_PASSES} passes for `{}` \
                     (deep generator-copy chains may not dispatch `.next()` correctly)",
                    qualified.as_str()
                ),
                Span::new(0, 0),
            );
        }
    }
}

fn collect_functions_with_path_mut<'a>(
    decl: &'a mut HirDecl,
    path: &mut Vec<String>,
    out: &mut Vec<(&'a mut HirFunction, Vec<String>)>,
) {
    match decl {
        HirDecl::Function(f) => out.push((f, path.clone())),
        HirDecl::Class(c) => {
            for m in c.methods.iter_mut() {
                out.push((m, path.clone()));
            }
        }
        HirDecl::Namespace { name, members } => {
            path.push(name.as_str().to_owned());
            for m in members.iter_mut() {
                collect_functions_with_path_mut(m, path, out);
            }
            path.pop();
        }
        HirDecl::TypeAlias { .. }
        | HirDecl::Enum { .. }
        | HirDecl::Global { .. }
        | HirDecl::Interface { .. } => {}
    }
}

#[derive(Default)]
struct GenTypeMaps {
    by_name: HashMap<Atom, TypeId>,
    by_method: HashMap<TypeId, HashMap<Atom, TypeId>>,
}

fn collect_generator_name_types(
    program: &HirProgram,
    generator_fn_names: &HashSet<Atom>,
) -> GenTypeMaps {
    let mut maps = GenTypeMaps::default();
    for decl in &program.declarations {
        collect_generator_name_types_in(decl, generator_fn_names, &[], &mut maps);
    }
    maps
}

fn collect_generator_name_types_in(
    decl: &HirDecl,
    generator_fn_names: &HashSet<Atom>,
    namespace_path: &[String],
    out: &mut GenTypeMaps,
) {
    match decl {
        HirDecl::Function(f) => {
            let qualified = qualified_name(namespace_path, f.name.as_str());
            if generator_fn_names.contains(&qualified) {
                out.by_name.insert(qualified, f.ret);
            }
        }
        HirDecl::Class(c) => {
            let mut class_path: Vec<String> = namespace_path.to_vec();
            class_path.push(c.name.as_str().to_owned());
            for m in &c.methods {
                let qualified = qualified_name(&class_path, m.name.as_str());
                if generator_fn_names.contains(&qualified) {
                    out.by_name.insert(qualified, m.ret);
                    out.by_method
                        .entry(c.ty)
                        .or_default()
                        .insert(m.name.clone(), m.ret);
                }
            }
        }
        HirDecl::Namespace { name, members } => {
            let mut child_path: Vec<String> = namespace_path.to_vec();
            child_path.push(name.as_str().to_owned());
            for m in members {
                collect_generator_name_types_in(m, generator_fn_names, &child_path, out);
            }
        }
        _ => {}
    }
}

struct GenTypeWalker<'a> {
    generator_fn_names: &'a HashSet<Atom>,
    non_generator_names: &'a HashSet<Atom>,
    name_to_gen_ty: &'a HashMap<Atom, TypeId>,
    method_to_gen_ty: &'a HashMap<TypeId, HashMap<Atom, TypeId>>,
    namespace_path: &'a [String],
    generator_locals: HashMap<LocalId, TypeId>,
    reported_generator_value_uses: HashSet<(Atom, Span)>,
    reported_value_place_uses: HashSet<Span>,
    retyped: usize,
    types: &'a mut TypeTable,
    ctx: &'a mut PassContext,
}

impl<'a> GenTypeWalker<'a> {
    fn run(&mut self, stmts: &mut [HirStmt]) {
        for stmt in stmts {
            self.visit_stmt_mut(stmt);
        }
    }

    fn qualified_candidates(&self, base: &str) -> Vec<Atom> {
        (0..=self.namespace_path.len())
            .rev()
            .map(|depth| qualified_name(&self.namespace_path[..depth], base))
            .collect()
    }

    fn lookup_generator_name(&self, name: &Atom) -> Option<Atom> {
        if name.as_str().contains("::") {
            return self.generator_fn_names.contains(name).then(|| name.clone());
        }
        for candidate in self.qualified_candidates(name.as_str()) {
            if self.generator_fn_names.contains(&candidate) {
                return Some(candidate);
            }
            if self.non_generator_names.contains(&candidate) {
                return None;
            }
        }
        None
    }

    fn lookup_generator_method(&self, class_name: &Atom, method: &str) -> Option<Atom> {
        let base = class_name.as_str();
        if base.contains("::") {
            let candidate = Atom::from(format!("{base}::{method}"));
            return self
                .name_to_gen_ty
                .contains_key(&candidate)
                .then_some(candidate);
        }
        for class_qualified in self.qualified_candidates(base) {
            let candidate = Atom::from(format!("{}::{method}", class_qualified.as_str()));
            if self.name_to_gen_ty.contains_key(&candidate) {
                return Some(candidate);
            }
            if self.non_generator_names.contains(&class_qualified) {
                return None;
            }
        }
        None
    }

    fn record_local_ty(&mut self, id: LocalId, init_ty: TypeId) {
        if matches!(self.types.resolve(init_ty), Some(Type::Error) | None) {
            return;
        }
        self.generator_locals.insert(id, init_ty);
    }

    fn set_known_ty(&mut self, ty: &mut TypeId, value: TypeId) {
        if *ty != value {
            *ty = value;
            self.retyped = self.retyped.saturating_add(1);
        }
    }

    fn unknown_ty(&self, ty: TypeId) -> bool {
        matches!(self.types.resolve(ty), Some(Type::Error) | None)
    }

    fn generator_place_fits(&self, declared: TypeId, value: TypeId) -> bool {
        if declared == value
            || matches!(
                self.types.resolve(declared),
                None | Some(Type::Error | Type::GenericParam { .. })
            )
        {
            return true;
        }
        match self.types.resolve(declared) {
            Some(
                Type::Generator { .. } | Type::GeneratorResult { .. } | Type::AsyncGenYield { .. },
            ) => true,
            Some(Type::Optional { inner, .. }) => self.generator_place_fits(*inner, value),
            Some(Type::Union { variants }) => variants.iter().any(|variant| {
                !matches!(self.types.resolve(*variant), Some(Type::Null | Type::Void))
                    && self.generator_place_fits(*variant, value)
            }),
            _ => false,
        }
    }

    fn copies_a_generator_value(&self, init: &HirExpr, init_ty: TypeId) -> bool {
        is_generator_type_id(self.types, init_ty) && matches!(init, HirExpr::Local { .. })
    }

    fn identity_generator_assignment(&self, target: &HirExpr, value: &HirExpr) -> bool {
        match (target, value) {
            (HirExpr::Local { id: target_id, .. }, HirExpr::Local { id: value_id, .. }) => {
                target_id == value_id
                    && (is_generator_type_id(self.types, value.ty())
                        || self.generator_locals.contains_key(value_id))
            }
            _ => false,
        }
    }

    fn refuse_value_place(&mut self, span: Span) {
        if self.reported_value_place_uses.insert(span) {
            self.ctx.error(
                GENERATOR_DIAG_VALUE_PLACE_MISMATCH,
                GENERATOR_VALUE_PLACE_MESSAGE,
                span,
            );
        }
    }

    fn refuse_generator_copy(&mut self, span: Span) {
        if self.reported_value_place_uses.insert(span) {
            self.ctx.error(
                GENERATOR_DIAG_VALUE_PLACE_MISMATCH,
                GENERATOR_COPY_MESSAGE,
                span,
            );
        }
    }

    fn refuse_generator_reassignment(&mut self, span: Span) {
        if self.reported_value_place_uses.insert(span) {
            self.ctx.error(
                GENERATOR_DIAG_VALUE_PLACE_MISMATCH,
                GENERATOR_REASSIGNMENT_MESSAGE,
                span,
            );
        }
    }

    fn coalesce_result_ty(&mut self, lhs_ty: TypeId, rhs: &HirExpr) -> Option<TypeId> {
        let Some(Type::Optional { inner, .. }) = self.types.resolve(lhs_ty) else {
            return None;
        };
        let inner = *inner;
        if matches!(
            self.types.resolve(inner),
            Some(Type::Error | Type::Optional { .. }) | None
        ) {
            return None;
        }
        let literal_kinds = match rhs {
            HirExpr::Null(_) => Some(ts_aot_core::NullishKinds::NULL_ONLY),
            HirExpr::Undefined(_)
            | HirExpr::Unit(_)
            | HirExpr::Unary {
                op: ts_aot_ir_hir::HirUnaryOp::Void,
                ..
            } => Some(ts_aot_core::NullishKinds::UNDEFINED_ONLY),
            _ => None,
        };
        if let Some(nullish) = literal_kinds {
            return Some(self.types.intern(&Type::Optional { inner, nullish }));
        }
        let fallback_kinds = if rhs.has_static_type() {
            match self.types.resolve(rhs.ty()) {
                Some(Type::Optional {
                    inner: rhs_inner,
                    nullish,
                }) if *rhs_inner == inner => Some(*nullish),
                Some(Type::Null) => Some(ts_aot_core::NullishKinds::NULL_ONLY),
                Some(Type::Void) => Some(ts_aot_core::NullishKinds::UNDEFINED_ONLY),
                _ => None,
            }
        } else {
            None
        };
        Some(match fallback_kinds {
            Some(nullish) => self.types.intern(&Type::Optional { inner, nullish }),
            None => inner,
        })
    }
}

impl<'a> VisitorMut for GenTypeWalker<'a> {
    fn visit_stmt_mut(&mut self, stmt: &mut HirStmt) {
        if let HirStmt::Expr { expr } = stmt
            && let HirExpr::Assignment { target, value, .. } = expr
            && self.identity_generator_assignment(target, value)
        {
            *stmt = HirStmt::Block(Vec::new());
            return;
        }
        if let HirStmt::Let {
            id,
            ty,
            init,
            inferred,
            ..
        } = stmt
        {
            if let Some(init_expr) = init {
                let retyped_before = self.retyped;
                self.visit_expr_mut(init_expr);
                let init_ty = init_expr.ty();
                let generator_init = is_generator_type_id(self.types, init_ty)
                    || matches!(
                        self.types.resolve(init_ty),
                        Some(Type::AsyncGenYield { .. } | Type::GeneratorResult { .. })
                    );
                let stale_generator_init = self.retyped != retyped_before
                    && self.unknown_ty(*ty)
                    && !self.unknown_ty(init_ty);
                if generator_init && !*inferred && !self.generator_place_fits(*ty, init_ty) {
                    self.refuse_value_place(init_expr.span());
                } else if generator_init && self.copies_a_generator_value(init_expr, init_ty) {
                    self.refuse_generator_copy(init_expr.span());
                } else if generator_init || stale_generator_init {
                    *ty = init_ty;
                    self.record_local_ty(*id, init_ty);
                }
            }
            return;
        }
        match stmt {
            HirStmt::ForOf {
                binding,
                iter,
                body,
                ..
            }
            | HirStmt::ForAwaitOf {
                binding,
                iter,
                body,
                ..
            } => {
                self.visit_expr_mut(iter);
                let binding_id = *binding;
                if let Some(Type::Generator { inner, .. }) = self.types.resolve(iter.ty()) {
                    self.record_local_ty(binding_id, *inner);
                }
                self.visit_stmt_mut(body);
                return;
            }
            _ => {}
        }
        walk_stmt_mut(self, stmt);
    }

    fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
        match expr {
            HirExpr::Call {
                callee, args, ty, ..
            } => {
                if let HirCallee::Indirect(inner) = callee {
                    match inner.as_mut() {
                        HirExpr::Global { name, .. } => {
                            if let Some(lookup) = self.lookup_generator_name(name)
                                && let Some(gen_ty) = self.name_to_gen_ty.get(&lookup).copied()
                            {
                                self.set_known_ty(ty, gen_ty);
                            }
                        }
                        HirExpr::Field {
                            owner, field_name, ..
                        } => {
                            self.visit_expr_mut(owner);
                            if field_name.as_str() == "next"
                                && is_generator_type_id(self.types, owner.ty())
                            {
                                let (inner_ty, is_async) = match self.types.resolve(owner.ty()) {
                                    Some(Type::Generator { inner, is_async }) => {
                                        (*inner, *is_async)
                                    }
                                    _ => (TypeId::from_raw(0), false),
                                };
                                if is_async {
                                    let yield_ty =
                                        self.types.intern(&Type::AsyncGenYield { inner: inner_ty });
                                    let promise_ty = self.types.intern(&Type::Promise {
                                        ok: yield_ty,
                                        err: None,
                                    });
                                    self.set_known_ty(ty, promise_ty);
                                } else {
                                    let result_ty = self
                                        .types
                                        .intern(&Type::GeneratorResult { inner: inner_ty });
                                    self.set_known_ty(ty, result_ty);
                                }
                            } else {
                                let recv_ty = match self.types.resolve(owner.ty()) {
                                    Some(Type::Optional { inner, .. }) => *inner,
                                    _ => owner.ty(),
                                };
                                if let Some(gen_ty) = self
                                    .method_to_gen_ty
                                    .get(&recv_ty)
                                    .and_then(|methods| methods.get(&*field_name))
                                    .copied()
                                {
                                    self.set_known_ty(ty, gen_ty);
                                } else if let HirExpr::Global { name, .. } = owner.as_ref()
                                    && let Some(lookup) =
                                        self.lookup_generator_method(name, field_name.as_str())
                                    && let Some(gen_ty) = self.name_to_gen_ty.get(&lookup).copied()
                                {
                                    self.set_known_ty(ty, gen_ty);
                                }
                            }
                        }
                        other => {
                            self.visit_expr_mut(other);
                        }
                    }
                }
                for arg in args {
                    self.visit_expr_mut(arg);
                }
            }
            HirExpr::Local { id, ty, .. } => {
                if let Some(gen_ty) = self.generator_locals.get(id).copied() {
                    self.set_known_ty(ty, gen_ty);
                }
            }
            HirExpr::Field {
                owner,
                field_name,
                ty,
                ..
            } => {
                self.visit_expr_mut(owner);
                if let Some(Type::GeneratorResult { inner }) = self.types.resolve(owner.ty()) {
                    let inner = *inner;
                    let field_ty = match field_name.as_str() {
                        "value" => Some(self.types.intern(&Type::Optional {
                            inner,
                            nullish: ts_aot_core::NullishKinds::UNDEFINED_ONLY,
                        })),
                        "done" => Some(self.types.intern(&Type::Bool)),
                        _ => None,
                    };
                    if let Some(field_ty) = field_ty {
                        self.set_known_ty(ty, field_ty);
                    }
                }
            }
            HirExpr::Binary {
                op: HirBinaryOp::Coalesce,
                lhs,
                rhs,
                ty,
                ..
            } => {
                let retyped_before = self.retyped;
                self.visit_expr_mut(lhs);
                self.visit_expr_mut(rhs);
                if self.retyped != retyped_before
                    && self.unknown_ty(*ty)
                    && let Some(lhs_ty) = crate::monomorphize::infer::hir_expr_ty(lhs, self.types)
                    && let Some(result_ty) = self.coalesce_result_ty(lhs_ty, rhs)
                {
                    self.set_known_ty(ty, result_ty);
                }
            }
            HirExpr::Assignment { target, value, .. } => {
                self.visit_expr_mut(value);
                if is_generator_type_id(self.types, value.ty()) {
                    if self.generator_place_fits(target.ty(), value.ty()) {
                        let span = value.span();
                        self.refuse_generator_reassignment(span);
                    } else {
                        let span = value.span();
                        self.refuse_value_place(span);
                    }
                }
                self.visit_expr_mut(target);
            }
            HirExpr::Global { name, span, .. } => {
                if self.lookup_generator_name(name).is_some()
                    && !self
                        .reported_generator_value_uses
                        .contains(&(name.clone(), *span))
                {
                    self.reported_generator_value_uses
                        .insert((name.clone(), *span));
                    self.ctx.error(
                        GENERATOR_DIAG_UNSUPPORTED_YIELD,
                        format!(
                            "using the generator function `{}` as a value is not supported \
                             (call it directly: `{0}()`)",
                            name.as_str()
                        ),
                        *span,
                    );
                }
            }
            HirExpr::Closure { captures, .. } => {
                for c in captures {
                    self.visit_expr_mut(c);
                }
            }
            HirExpr::Await { expr, ty, .. } => {
                self.visit_expr_mut(expr);
                if let Some(Type::Promise { ok, .. }) = self.types.resolve(expr.ty()) {
                    let ok = *ok;
                    self.set_known_ty(ty, ok);
                }
            }
            _ => walk_expr_mut(self, expr),
        }
    }
}

fn is_generator_type_id(types: &TypeTable, ty: TypeId) -> bool {
    matches!(types.resolve(ty), Some(Type::Generator { .. }))
}
