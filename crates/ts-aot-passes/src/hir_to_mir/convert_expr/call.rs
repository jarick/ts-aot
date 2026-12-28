use std::collections::HashMap;

use ts_aot_core::{Atom, FunctionId, MAX_DENSE_ARRAY_LEN, Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirBinaryOp, HirCallee, HirDecl, HirExpr, HirFunction, HirStmt, HirUnaryOp, Visitor, walk_expr,
    walk_stmt,
};
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::mir_expr_ty;

pub(super) const THROW_PROPAGATION_DIAG: &str = "E0416";

use crate::hir_to_mir::converter::{
    ExprConverter, build_class_index, class_at_path, compute_chain_owner_ty,
};
use crate::hir_to_mir::program::throw_type_name;
use crate::hir_to_mir::{PLACEHOLDER_FUNCTION, qualified_name};

fn call_span(callee: &HirCallee, args: &[HirExpr]) -> Span {
    let mut span = match callee {
        HirCallee::Indirect(inner) => inner.span(),
        HirCallee::Runtime { .. } => Span::new(0, 0),
        HirCallee::Function(_) | HirCallee::Closure(_) => Span::new(0, 0),
    };
    if let Some(first) = args.first() {
        span = Span::new(span.start.min(first.span().start), span.end);
    }
    if let Some(last) = args.last() {
        span = Span::new(span.start, span.end.max(last.span().end));
    }
    span
}

use super::globals::{array_from_object_literal, array_index_of_receiver, array_push_receiver};
use super::util::{has_potential_side_effects, hir_expr_type_id, is_place, is_pure_place};

const PROMISE_HANDLER_UNKNOWN_DIAG: &str = "E0508";
const PROMISE_HANDLER_MISMATCH_DIAG: &str = "E0509";

pub(super) struct CalleeParam {
    pub ty: TypeId,
    pub optional: bool,
    pub rest: bool,
}

pub(super) const REST_SPREAD_RUNTIME: &str = "__ts_aot_rest_spread";

pub(super) fn rest_spread_inner(expr: &HirExpr) -> Option<&HirExpr> {
    let HirExpr::Call {
        callee: HirCallee::Runtime { name, .. },
        args,
        ..
    } = expr
    else {
        return None;
    };
    if name.as_str() != REST_SPREAD_RUNTIME {
        return None;
    }
    args.first()
}

pub(super) fn rest_spread_marks(args: &[HirExpr]) -> Vec<bool> {
    args.iter()
        .map(|arg| rest_spread_inner(arg).is_some())
        .collect()
}

pub(super) fn rest_split(params: &[CalleeParam]) -> (usize, bool) {
    match params.iter().position(|param| param.rest) {
        Some(fixed) => (fixed, true),
        None => (params.len(), false),
    }
}

pub(super) fn rest_element_ty(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Array { element }) => Some(*element),
        _ => None,
    }
}

fn field_value_is_callable(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        Some(Type::Fn { .. }) => true,
        Some(Type::Optional { inner, .. }) => {
            matches!(types.resolve(*inner), Some(Type::Fn { .. }))
        }
        _ => false,
    }
}

struct FieldWriteScan<'a> {
    converter: &'a ExprConverter,
    shared_struct_ids: &'a HashMap<TypeId, StructId>,
    types: &'a TypeTable,
    struct_id: StructId,
    field_name: &'a Atom,
    call_span: Span,
    in_call_body: bool,
    enclosing_loop_depth: usize,
    prior: bool,
    foreign: bool,
}

impl FieldWriteScan<'_> {
    fn matches_target(&self, owner: &HirExpr, field_name: &Atom) -> bool {
        field_name == self.field_name
            && self
                .converter
                .owner_struct_id(owner, self.shared_struct_ids, self.types)
                == Some(self.struct_id)
    }
}

impl Visitor for FieldWriteScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let saved = self.enclosing_loop_depth;
        let is_loop = matches!(
            stmt,
            HirStmt::While { .. }
                | HirStmt::DoWhile { .. }
                | HirStmt::ForOf { .. }
                | HirStmt::ForAwaitOf { .. }
                | HirStmt::ForIn { .. }
        );
        if is_loop && stmt_span(stmt).is_some_and(|span| span_contains(span, self.call_span)) {
            self.enclosing_loop_depth += 1;
        }
        walk_stmt(self, stmt);
        self.enclosing_loop_depth = saved;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExpr::Assignment { target, span, .. } = expr
            && let HirExpr::Field {
                owner, field_name, ..
            } = target.as_ref()
            && self.matches_target(owner, field_name)
        {
            if self.in_call_body {
                if self.enclosing_loop_depth > 0 || span.start < self.call_span.start {
                    self.prior = true;
                }
            } else {
                self.foreign = true;
            }
        }
        walk_expr(self, expr);
    }
}

struct BodySpanScan {
    span: Option<Span>,
}

impl Visitor for BodySpanScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        let span = expr.span();
        self.span = Some(match self.span {
            Some(current) => Span::new(current.start.min(span.start), current.end.max(span.end)),
            None => span,
        });
        walk_expr(self, expr);
    }
}

fn body_span(body: &[HirStmt]) -> Option<Span> {
    let mut scan = BodySpanScan { span: None };
    for stmt in body {
        scan.visit_stmt(stmt);
    }
    scan.span
}

fn span_contains(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn stmt_span(stmt: &HirStmt) -> Option<Span> {
    let mut scan = BodySpanScan { span: None };
    scan.visit_stmt(stmt);
    scan.span
}

fn field_write_evidence(
    converter: &ExprConverter,
    shared_struct_ids: &HashMap<TypeId, StructId>,
    struct_id: StructId,
    field_name: &Atom,
    call_span: Span,
    types: &TypeTable,
) -> bool {
    fn scan_body(body: &[HirStmt], scan: &mut FieldWriteScan<'_>) {
        scan.in_call_body = body_span(body).is_some_and(|span| span_contains(span, scan.call_span));
        for stmt in body {
            scan.visit_stmt(stmt);
        }
        scan.in_call_body = false;
    }
    fn scan_decls(decls: &[HirDecl], scan: &mut FieldWriteScan<'_>) {
        for decl in decls {
            match decl {
                HirDecl::Function(f) => scan_body(&f.body, scan),
                HirDecl::Class(c) => {
                    for method in &c.methods {
                        scan_body(&method.body, scan);
                    }
                }
                HirDecl::Global {
                    init: Some(init), ..
                } => {
                    scan.in_call_body = false;
                    scan.visit_expr(init);
                }
                HirDecl::Namespace { members, .. } => scan_decls(members, scan),
                _ => {}
            }
        }
    }
    let mut scan = FieldWriteScan {
        converter,
        shared_struct_ids,
        types,
        struct_id,
        field_name,
        call_span,
        in_call_body: false,
        enclosing_loop_depth: 0,
        prior: false,
        foreign: false,
    };
    scan_decls(&converter.program.declarations, &mut scan);
    scan.prior || scan.foreign
}

fn types_compatible(declared: &TypeId, expected: &TypeId, types: &TypeTable) -> bool {
    if declared == expected {
        return true;
    }
    let lhs = types.resolve(*declared);
    let rhs = types.resolve(*expected);
    match (lhs, rhs) {
        (Some(Type::Error), _) | (_, Some(Type::Error)) => true,
        (Some(lhs), Some(rhs)) => *lhs == *rhs,
        _ => false,
    }
}

fn combinator_target_ty(args: &[HirExpr], types: &TypeTable) -> Option<TypeId> {
    args.first().and_then(|a| {
        let t = a.ty();
        types.resolve(t).and_then(|t| match t {
            Type::Array { element } => types.resolve(*element).and_then(|p| match p {
                Type::Promise { ok, .. } => Some(*ok),
                _ => None,
            }),
            _ => None,
        })
    })
}

fn promise_ok_type(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty)? {
        Type::Promise { ok, .. } => Some(*ok),
        Type::Result { ok, .. } => promise_ok_type(*ok, types),
        _ => None,
    }
}

fn known_static_ty(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        None | Some(Type::Error) => None,
        Some(_) => Some(ty),
    }
}

fn optional_chain_callee(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::OptionalChain { .. } => true,
        HirExpr::Field { owner, .. } | HirExpr::Index { owner, .. } => optional_chain_callee(owner),
        _ => false,
    }
}

fn unwrap_optional_callee(value: MirExpr, callee: &HirExpr, types: &TypeTable) -> MirExpr {
    if optional_chain_callee(callee) {
        return value;
    }
    let Some(ty) = hir_expr_type_id(callee) else {
        return value;
    };
    let Some(Type::Optional { inner, .. }) = types.resolve(ty) else {
        return value;
    };
    MirExpr::UnwrapOptional {
        expr: Box::new(value),
        ty: *inner,
    }
}

pub(super) fn is_numeric_type(ty: TypeId, types: &TypeTable) -> bool {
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
                | Type::F32
                | Type::F64
        )
    )
}

fn is_integer_numeric_type(ty: TypeId, types: &TypeTable) -> bool {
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

fn is_literal_argument(expr: &MirExpr) -> bool {
    matches!(
        expr,
        MirExpr::Unit
            | MirExpr::Bool(_)
            | MirExpr::Int { .. }
            | MirExpr::Float { .. }
            | MirExpr::String { .. }
            | MirExpr::Null { .. }
    )
}

fn existing_f64_id(types: &TypeTable) -> Option<TypeId> {
    types
        .types()
        .iter()
        .position(|ty| ty == &Type::F64)
        .and_then(|index| u32::try_from(index).ok())
        .map(TypeId::from_raw)
}

fn optional_chain_receiver(callee: &HirCallee, types: &TypeTable) -> bool {
    let HirCallee::Indirect(inner) = callee else {
        return false;
    };
    let HirExpr::Field { owner, .. } = inner.as_ref() else {
        return false;
    };
    matches!(owner.as_ref(), HirExpr::OptionalChain { .. })
        && matches!(types.resolve(owner.ty()), Some(Type::Optional { .. }))
}

fn optional_receiver_call_ok(result: &MirExpr, types: &TypeTable) -> bool {
    let MirExpr::Call { args, ty, .. } = result else {
        return false;
    };
    matches!(args.first(), Some(MirExpr::OptionalChain { .. }))
        && matches!(types.resolve(*ty), Some(Type::Optional { .. }))
}

enum StaticOkRecovery {
    Ok(TypeId),
    VoidMismatch(TypeId),
    NullMismatch(TypeId),
}

impl ExprConverter {
    pub(super) fn convert_call(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        type_args: &[TypeId],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let prev_type_args = std::mem::take(&mut self.current_call_type_args);
        self.current_call_type_args = type_args.to_vec();
        let result = self.convert_call_inner(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        self.current_call_type_args = prev_type_args;
        self.propagate_callee_throws(callee, args, result, out, shared_struct_ids, types, ctx)
    }

    pub(super) fn function_id_throws(&self, id: FunctionId) -> Option<(String, TypeId)> {
        let name = self
            .name_to_function
            .iter()
            .find_map(|(name, fid)| (*fid == id).then(|| name.as_str().to_owned()))?;
        self.function_throws(&Atom::from(name.clone()))
            .map(|throws| (name, throws))
    }

    fn propagate_callee_throws(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        result: MirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let named = match callee {
            HirCallee::Indirect(inner) => match inner.as_ref() {
                HirExpr::Global { name, .. } => self
                    .function_throws(name)
                    .map(|throws| (name.as_str().to_owned(), throws)),
                _ => None,
            },
            _ => None,
        };
        let resolved = named.or_else(|| match &result {
            MirExpr::Call { callee, .. } => self.function_id_throws(*callee),
            _ => None,
        });
        let Some((callee_label, callee_throws)) = resolved else {
            return result;
        };
        let name = Atom::from(callee_label);
        let span = call_span(callee, args);
        let callee_name = throw_type_name(types, callee_throws);
        let transposable =
            optional_chain_receiver(callee, types) && optional_receiver_call_ok(&result, types);
        if self.try_depth > 0 {
            ctx.error(
                THROW_PROPAGATION_DIAG,
                format!(
                    "the call to `{}` may throw `{}`, and this AOT target cannot catch an error \
                     raised inside a callee: a `try`/`catch` only handles the enclosing \
                     function's own `throw`s. Call it outside the `try`, or handle the error in \
                     the callee",
                    name.as_str(),
                    callee_name
                ),
                span,
            );
            return result;
        }
        match self.current_throws {
            Some(current) if types.resolve(current) == types.resolve(callee_throws) => {
                if transposable {
                    let declared_ret =
                        self.chain_receiver_declared_ret(callee, shared_struct_ids, types);
                    return self.transpose_optional_receiver_call(
                        result,
                        callee_throws,
                        declared_ret,
                        out,
                        types,
                    );
                }
                let ty = mir_expr_ty(&result);
                MirExpr::Propagate {
                    expr: Box::new(result),
                    ty,
                }
            }
            Some(current) => {
                let current_name = throw_type_name(types, current);
                ctx.error(
                    THROW_PROPAGATION_DIAG,
                    format!(
                        "the call to `{}` throws `{}`, but the enclosing function propagates \
                         `{}`: this AOT target keeps one error type per function. Make both \
                         throw the same type, or handle the error in `{}`",
                        name.as_str(),
                        callee_name,
                        current_name,
                        name.as_str()
                    ),
                    span,
                );
                result
            }
            None => {
                ctx.error(
                    THROW_PROPAGATION_DIAG,
                    format!(
                        "the call to `{}` may throw `{}`, but the enclosing context cannot \
                         propagate it (a generator, a closure body or top-level code does not \
                         return a `Result`). Call it from a plain function that declares a \
                         `throws` type, or handle the error in `{}`",
                        name.as_str(),
                        callee_name,
                        name.as_str()
                    ),
                    span,
                );
                result
            }
        }
    }

    fn chain_receiver_declared_ret(
        &self,
        callee: &HirCallee,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        let HirExpr::Field {
            owner, field_name, ..
        } = inner.as_ref()
        else {
            return None;
        };
        let static_sid = match owner.as_ref() {
            HirExpr::Global { name, .. } => self.lookup_class_struct_by_name(name),
            _ => None,
        };
        let (sid, is_static) = match static_sid {
            Some(sid) => (sid, true),
            None => (
                self.receiver_struct_id(owner, shared_struct_ids, types)?,
                false,
            ),
        };
        self.method_ret
            .get(&(sid, field_name.clone(), is_static))
            .copied()
    }

    fn transpose_optional_receiver_call(
        &mut self,
        mapped: MirExpr,
        err_ty: TypeId,
        declared_ret: Option<TypeId>,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        let value_ty = mir_expr_ty(&mapped);
        let Some(Type::Optional {
            inner: ok_ty,
            nullish,
        }) = types.resolve(value_ty)
        else {
            return mapped;
        };
        let (ok_ty, nullish) = (*ok_ty, *nullish);
        let payload_ty = declared_ret.unwrap_or(ok_ty);
        let result_ty = types.intern(&Type::Result {
            ok: payload_ty,
            err: err_ty,
        });
        let mapped_ty = types.intern(&Type::Optional {
            inner: result_ty,
            nullish,
        });
        let mapped_local = self.fresh_local();
        self.push_temp_local_with_mut(mapped_local, mapped_ty, false);
        out.push(MirStmt::Let {
            local: mapped_local,
            ty: mapped_ty,
            init: Some(mapped),
            mutable: false,
        });
        let value_local = self.fresh_local();
        self.push_temp_local(value_local, value_ty);
        out.push(MirStmt::Let {
            local: value_local,
            ty: value_ty,
            init: None,
            mutable: true,
        });
        let bool_ty = types.intern(&Type::Bool);
        out.push(MirStmt::If {
            cond: MirExpr::IsSome {
                expr: Box::new(MirExpr::Local(mapped_local)),
                ty: bool_ty,
            },
            then_block: MirBlock::with(MirStmt::Assign {
                target: MirPlace::Local { id: value_local },
                value: MirExpr::Propagate {
                    expr: Box::new(MirExpr::UnwrapOptional {
                        expr: Box::new(MirExpr::Local(mapped_local)),
                        ty: result_ty,
                    }),
                    ty: payload_ty,
                },
            }),
            else_block: Some(MirBlock::with(MirStmt::Assign {
                target: MirPlace::Local { id: value_local },
                value: MirExpr::Unit,
            })),
        });
        MirExpr::Local(value_local)
    }

    fn convert_call_inner(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let Some(mir) = self.try_promise_instance_method_dispatch(callee, args, types, ctx) {
            return mir;
        }
        if let Some(mir) = self.try_bigint_new_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_bigint_to_string_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_bigint_to_number_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_bigint_static_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let HirCallee::Runtime { name, .. } = callee {
            return self.convert_runtime_call(
                name.as_str(),
                args,
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if let Some(info) = array_from_object_literal(callee, args) {
            let length = info.length;
            let indexed = info.indexed;
            if length < 0 || length > i128::from(MAX_DENSE_ARRAY_LEN) {
                ctx.warning(
                    "E0406",
                    format!(
                        "Array.from({{length: N}}) requires 0 <= N < {} (AOT dense-Vec cap); got {}",
                        MAX_DENSE_ARRAY_LEN, length
                    ),
                    Span::new(0, 0),
                );
                return MirExpr::Unit;
            }
            if args.len() > 1 && !indexed.is_empty() {
                ctx.warning(
                    "E0406",
                    "Array.from({length: N, 0: x, ...}, mapFn) (mixing indexed values with \
                     mapFn) is not supported in this AOT target; the call is lowered as \
                     undefined",
                    Span::new(0, 0),
                );
                return MirExpr::Unit;
            }
            if args.len() > 1 && !matches!(&args[1], HirExpr::Global { .. }) {
                ctx.warning(
                    "E0406",
                    "Array.from({length: N}, mapFn[, thisArg]) in AOT requires mapFn to be a known global function reference \
                     (a top-level fn or a non-capturing closure lifted by `lower_closures`); \
                     capturing closures and arbitrary local expressions are not supported",
                    Span::new(0, 0),
                );
                return MirExpr::Unit;
            }
            if args.len() == 3 {
                ctx.warning(
                    "E0406",
                    "Array.from({length: N}, mapFn, thisArg) does not support thisArg in AOT \
                     (AOT closures have no `this` binding); use the 2-arg form Array.from({length: N}, mapFn)",
                    Span::new(0, 0),
                );
                return MirExpr::Unit;
            }
            let dest = self.fresh_local();
            self.push_temp_local(dest, ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayCreateWithLen,
                args: vec![MirExpr::Int {
                    value: length,
                    ty: TypeId::from_raw(0),
                }],
                dest: Some(dest),
                ty,
                target_ty: None,
            });
            for (idx, value_hir) in &indexed {
                if i128::from(*idx) >= length {
                    continue;
                }
                let value_mir = self.convert_expr(
                    value_hir,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArraySet,
                    args: vec![
                        MirExpr::Local(dest),
                        MirExpr::Int {
                            value: i128::from(*idx),
                            ty: TypeId::from_raw(0),
                        },
                        value_mir,
                    ],
                    dest: None,
                    ty: TypeId::from_raw(0),
                    target_ty: None,
                });
            }
            if args.len() == 1 {
                return MirExpr::Local(dest);
            }
            let HirExpr::Global {
                name: mapfn_name, ..
            } = &args[1]
            else {
                unreachable!("mapFn shape was pre-validated above; this branch is unreachable")
            };
            let mapfn_mir = MirExpr::Global(mapfn_name.clone());
            let final_dest = self.fresh_local();
            self.push_temp_local(final_dest, ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayFromLengthMapped,
                args: vec![
                    MirExpr::Int {
                        value: length,
                        ty: TypeId::from_raw(0),
                    },
                    mapfn_mir,
                ],
                dest: Some(final_dest),
                ty,
                target_ty: None,
            });
            return MirExpr::Local(final_dest);
        }
        if let Some(mir) = self.try_array_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_string_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_generator_instance_method_dispatch(
            callee,
            args,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_function_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_date_static_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_date_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_promise_static_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_array_buffer_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_json_static_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_symbol_global_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_symbol_static_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_weakmap_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_weakref_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_weakset_instance_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_user_method_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        let callee_id = self.resolve_callee(callee, ctx);
        let callee_params = self.callee_params(callee, types);
        let spread_marks = rest_spread_marks(args);
        let rest_shape = callee_params.as_ref().map(|params| {
            let (fixed, variadic) = rest_split(params);
            let rest_ty = variadic.then(|| params[fixed].ty);
            let element_ty = rest_ty.and_then(|ty| rest_element_ty(ty, types));
            (fixed, rest_ty, element_ty)
        });
        let expected_at = |i: usize| -> Option<TypeId> {
            let params = callee_params.as_ref()?;
            let (fixed, rest_ty, element_ty) = rest_shape.as_ref()?;
            if i < *fixed {
                return params.get(i).map(|param| param.ty);
            }
            if spread_marks.get(i).copied().unwrap_or(false) {
                return *rest_ty;
            }
            *element_ty
        };
        if spread_marks.iter().any(|marked| *marked)
            && rest_shape
                .as_ref()
                .is_none_or(|(_, rest_ty, _)| rest_ty.is_none())
        {
            ctx.error(
                "E0500",
                "a spread argument (`f(...values)`) is only supported when the callee declares a \
                 rest parameter that collects the remaining arguments; wrap the values in the \
                 function's rest parameter instead",
                args.first().map_or(Span::new(0, 0), |arg| arg.span()),
            );
            return MirExpr::Unit;
        }
        if let Some((fixed, rest_ty, _)) = rest_shape.as_ref()
            && rest_ty.is_some()
        {
            let spread_indices: Vec<usize> = spread_marks
                .iter()
                .enumerate()
                .filter_map(|(i, marked)| marked.then_some(i))
                .collect();
            let supported = spread_indices.len() == 1
                && spread_indices[0] == *fixed
                && spread_indices[0] + 1 == args.len();
            if let Some(&index) = spread_indices.first()
                && !supported
            {
                ctx.error(
                    "E0500",
                    "a spread argument (`f(...values)`) must be the single trailing argument that \
                     supplies the callee's rest parameter; a spread cannot fill the fixed \
                     parameters, be followed by more arguments, or appear more than once. Pass the \
                     fixed arguments explicitly and let one trailing spread supply the rest",
                    args[index].span(),
                );
                return MirExpr::Unit;
            }
        }
        if let Some(params) = &callee_params {
            let (fixed, rest_ty, _) = rest_shape.expect("a callee param list always has a shape");
            let required = params[..fixed]
                .iter()
                .rposition(|param| !param.optional)
                .map_or(0, |last| last.saturating_add(1));
            let variadic = rest_ty.is_some();
            if args.len() < required || (!variadic && args.len() > params.len()) {
                let name = Self::callee_display_name(callee);
                let span = match callee {
                    HirCallee::Indirect(inner) => inner.span(),
                    _ => args.first().map_or(Span::new(0, 0), |arg| arg.span()),
                };
                let declares = if variadic {
                    format!("at least {fixed} plus a rest parameter")
                } else {
                    format!("{}", params.len())
                };
                ctx.error(
                    "P0004",
                    format!(
                        "call to `{name}` passes {} argument(s) but `{name}` requires {} and \
                         declares {declares} parameter(s); passing more than declared or omitting a \
                         required argument is not supported (a parameter with a default value is \
                         optional, so it may be omitted)",
                        args.len(),
                        required,
                    ),
                    span,
                );
            }
            for (i, arg) in args.iter().enumerate() {
                let Some(param_ty) = expected_at(i) else {
                    continue;
                };
                let value = rest_spread_inner(arg).unwrap_or(arg);
                crate::hir_to_mir::nullish::check_argument_nullish_write(
                    value,
                    param_ty,
                    types,
                    arg.span(),
                    ctx,
                    &format!("parameter {} of this call", i + 1),
                );
                super::control::is_call_argument_compatible(
                    value,
                    self.call_argument_effective_ty(value, types),
                    param_ty,
                    types,
                    arg.span(),
                    ctx,
                    self,
                );
            }
        }
        let recv = if callee_id == PLACEHOLDER_FUNCTION
            && let HirCallee::Indirect(inner) = callee
            && let Some(owner) = array_push_receiver(inner.as_ref(), types)
                .or_else(|| array_index_of_receiver(inner.as_ref(), types))
                .or_else(|| super::fallback_dispatch::number_method_receiver(inner.as_ref(), types))
        {
            let recv_ty = if super::fallback_dispatch::number_method_receiver(inner.as_ref(), types)
                .is_some()
            {
                self.operand_static_ty(owner, types)
                    .unwrap_or_else(|| owner.ty())
            } else {
                owner.ty()
            };
            let recv_mir = self.convert_expr(
                owner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            if is_pure_place(&recv_mir) {
                Some(recv_mir)
            } else {
                let tmp = self.fresh_local();
                self.push_temp_local(tmp, recv_ty);
                out.push(MirStmt::Let {
                    local: tmp,
                    ty: recv_ty,
                    init: Some(recv_mir),
                    mutable: true,
                });
                Some(MirExpr::Local(tmp))
            }
        } else {
            None
        };
        let arg_tys = self.callee_param_tys(callee);
        let mut mir_args: Vec<MirExpr> = Vec::with_capacity(args.len());
        let mut arg_marks: Vec<usize> = Vec::with_capacity(args.len() + 1);
        for (i, a) in args.iter().enumerate() {
            arg_marks.push(out.len());
            let expected =
                expected_at(i).or_else(|| arg_tys.as_ref().and_then(|tys| tys.get(i).copied()));
            let value = rest_spread_inner(a).unwrap_or(a);
            mir_args.push(self.convert_call_arg(
                value,
                expected,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ));
        }
        arg_marks.push(out.len());
        let args_end = out.len();
        for i in (0..mir_args.len()).rev() {
            if arg_marks[i + 1] == args_end || is_literal_argument(&mir_args[i]) {
                continue;
            }
            let known = self.mir_expr_static_ty(&mir_args[i], types).or_else(|| {
                let probe = rest_spread_inner(args.get(i)?).unwrap_or(args.get(i)?);
                let arg_ty = self.call_argument_effective_ty(probe, types);
                (!matches!(types.resolve(arg_ty), None | Some(Type::Error))).then_some(arg_ty)
            });
            let Some(arg_ty) = known else {
                continue;
            };
            let local = self.fresh_local();
            self.push_temp_local_with_mut(local, arg_ty, false);
            let init = std::mem::replace(&mut mir_args[i], MirExpr::Local(local));
            out.insert(
                arg_marks[i + 1],
                MirStmt::Let {
                    local,
                    ty: arg_ty,
                    init: Some(init),
                    mutable: false,
                },
            );
        }
        if let Some(params) = &callee_params {
            let (fixed, rest_ty, element_ty) =
                rest_shape.expect("a callee param list always has a shape");
            while mir_args.len() < fixed {
                mir_args.push(MirExpr::Unit);
            }
            if let Some(rest_ty) = rest_ty {
                let extras = mir_args.split_off(fixed);
                if element_ty.is_none() && !extras.is_empty() {
                    ctx.error(
                        "E0500",
                        "the rest parameter of this callee is not declared with an array type, so \
                         the remaining arguments cannot be collected",
                        args.first().map_or(Span::new(0, 0), |arg| arg.span()),
                    );
                }
                let marked = spread_marks[fixed.min(spread_marks.len())..].to_vec();
                let packed = self.pack_rest_values(extras, &marked, rest_ty, out);
                mir_args.push(packed);
            }
            while mir_args.len() < params.len() {
                mir_args.push(MirExpr::Unit);
            }
        }
        if callee_id == PLACEHOLDER_FUNCTION
            && let HirCallee::Indirect(inner) = callee
        {
            if let Some(mir) = self.try_known_indirect_dispatch(
                callee,
                args,
                recv,
                mir_args.clone(),
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ) {
                return mir;
            }
            let callee_value = self.convert_expr(
                inner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let callee_value = unwrap_optional_callee(callee_value, inner, types);
            let callee_value =
                self.stage_optional_callee(callee_value, inner, args, &mut mir_args, out, types);
            return MirExpr::IndirectCall {
                callee: Box::new(callee_value),
                args: mir_args,
                ty,
            };
        }
        MirExpr::Call {
            callee: callee_id,
            args: mir_args,
            ty,
        }
    }

    pub(super) fn pack_rest_values(
        &mut self,
        extras: Vec<MirExpr>,
        spread: &[bool],
        rest_ty: TypeId,
        out: &mut Vec<MirStmt>,
    ) -> MirExpr {
        if extras.is_empty() {
            return self.make_dense_array(Vec::new(), rest_ty, out);
        }
        if extras.len() == 1 && spread.first().copied().unwrap_or(false) {
            return extras.into_iter().next().expect("length checked");
        }
        let mut pieces: Vec<MirExpr> = Vec::new();
        let mut run: Vec<MirExpr> = Vec::new();
        for (index, value) in extras.into_iter().enumerate() {
            if spread.get(index).copied().unwrap_or(false) {
                if !run.is_empty() {
                    pieces.push(self.make_dense_array(std::mem::take(&mut run), rest_ty, out));
                }
                pieces.push(value);
            } else {
                run.push(value);
            }
        }
        if !run.is_empty() {
            pieces.push(self.make_dense_array(run, rest_ty, out));
        }
        if pieces.len() == 1 {
            return pieces.pop().expect("length checked");
        }
        let dest = self.fresh_local();
        self.push_temp_local(dest, rest_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArrayConcat,
            args: pieces,
            dest: Some(dest),
            ty: rest_ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    pub(super) fn make_dense_array(
        &mut self,
        elements: Vec<MirExpr>,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
    ) -> MirExpr {
        let dest = self.fresh_local();
        self.push_temp_local(dest, ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArrayCreate,
            args: elements,
            dest: Some(dest),
            ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    fn stage_optional_callee(
        &mut self,
        callee_value: MirExpr,
        inner: &HirExpr,
        args: &[HirExpr],
        mir_args: &mut [MirExpr],
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        if !matches!(
            hir_expr_type_id(inner).and_then(|ty| types.resolve(ty)),
            Some(Type::Optional { .. })
        ) {
            return callee_value;
        }
        let MirExpr::UnwrapOptional { expr, ty } = callee_value else {
            return callee_value;
        };
        let callee_ty = hir_expr_type_id(inner)
            .or_else(|| self.mir_expr_static_ty(&expr, types))
            .unwrap_or_else(|| mir_expr_ty(&expr));
        let callee_local = self.fresh_local();
        self.push_temp_local_with_mut(callee_local, callee_ty, false);
        out.push(MirStmt::Let {
            local: callee_local,
            ty: callee_ty,
            init: Some(*expr),
            mutable: false,
        });
        if mir_args.iter().any(has_potential_side_effects) {
            for (i, arg) in mir_args.iter_mut().enumerate() {
                let known = self.mir_expr_static_ty(arg, types).or_else(|| {
                    let arg_ty = self.call_argument_effective_ty(args.get(i)?, types);
                    (!matches!(types.resolve(arg_ty), None | Some(Type::Error))).then_some(arg_ty)
                });
                let Some(arg_ty) = known else {
                    continue;
                };
                let local = self.fresh_local();
                self.push_temp_local_with_mut(local, arg_ty, false);
                let init = std::mem::replace(arg, MirExpr::Local(local));
                out.push(MirStmt::Let {
                    local,
                    ty: arg_ty,
                    init: Some(init),
                    mutable: false,
                });
            }
        }
        MirExpr::UnwrapOptional {
            expr: Box::new(MirExpr::Local(callee_local)),
            ty,
        }
    }

    fn try_promise_instance_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let HirCallee::Indirect(indirect) = callee else {
            return None;
        };
        let HirExpr::Field {
            owner, field_name, ..
        } = indirect.as_ref()
        else {
            return None;
        };
        let owner_ty = self.expr_type(owner, types)?;
        let op = match field_name.as_str() {
            "then" => RuntimeOp::PromiseThenInstance,
            "catch" => RuntimeOp::PromiseCatchInstance,
            "finally" => RuntimeOp::PromiseFinallyInstance,
            _ => return None,
        };
        let method = field_name.as_str();
        if !matches!(types.resolve(owner_ty), Some(Type::Promise { .. })) {
            return None;
        }
        let target_ty = types.resolve(owner_ty).and_then(|t| match t {
            Type::Promise { ok, .. } => Some(*ok),
            _ => None,
        });
        if args.len() != 1 {
            ctx.warning(
                "E0406",
                format!(
                    "Promise.prototype.{method} requires exactly 1 argument (the handler); got {}",
                    args.len()
                ),
                Span::new(0, 0),
            );
            return Some(MirExpr::Unit);
        }
        let first_arg = args.first()?;
        if let HirExpr::Global { name, .. } = first_arg {
            let mut qualified = None;
            for depth in (0..=self.namespace_path.len()).rev() {
                let probe =
                    crate::hir_to_mir::qualified_name(&self.namespace_path[..depth], name.as_str());
                if self.name_to_function.contains_key(&probe) {
                    qualified = Some(probe);
                    break;
                }
            }
            let Some(qualified) = qualified else {
                ctx.error(
                    PROMISE_HANDLER_UNKNOWN_DIAG,
                    format!(
                        "Promise.prototype.{method} handler `{name}` is not a known function; \
                             the handler must be a top-level function whose signature is \
                             compatible with the runtime operation"
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            };
            if let Some(handler_fn) = self.program.find_function_by_qualified_name(&qualified) {
                let expected_arity = match method {
                    "catch" | "then" => 1,
                    "finally" => 0,
                    _ => unreachable!("op mapping restricts method to then/catch/finally"),
                };
                if handler_fn.params.len() != expected_arity {
                    let arg_label = match method {
                        "catch" => "String",
                        "then" => "T",
                        _ => "",
                    };
                    ctx.error(
                        PROMISE_HANDLER_MISMATCH_DIAG,
                        format!(
                            "Promise.prototype.{method} handler `{name}` must take exactly \
                             {expected_arity} argument(s) (got {}); runtime expects FnOnce({arg_label})",
                            handler_fn.params.len()
                        ),
                        Span::new(0, 0),
                    );
                    return Some(MirExpr::Unit);
                }
                if let Some(target) = target_ty
                    && self
                        .validate_promise_handler_param_and_return(
                            op, &qualified, handler_fn, target, types, ctx,
                        )
                        .is_none()
                {
                    return Some(MirExpr::Unit);
                }
            }
        }
        ctx.error(
            "E0507",
            format!(
                "Promise.prototype.{method} cannot be lowered yet: the generated Rust cannot \
                     satisfy the runtime handler bound, so this call is rejected instead of \
                     emitting code that does not compile (planned for P3)"
            ),
            Span::new(0, 0),
        );
        Some(MirExpr::Unit)
    }

    fn validate_promise_handler_param_and_return(
        &self,
        op: RuntimeOp,
        name: &ts_aot_core::Atom,
        handler_fn: &ts_aot_ir_hir::HirFunction,
        target: TypeId,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<()> {
        let method = match op {
            RuntimeOp::PromiseThenInstance => "then",
            RuntimeOp::PromiseCatchInstance => "catch",
            RuntimeOp::PromiseFinallyInstance => "finally",
            _ => return Some(()),
        };
        if matches!(op, RuntimeOp::PromiseCatchInstance) {
            let string_ty = types.intern(&Type::String);
            if let Some(param) = handler_fn.params.first()
                && !types_compatible(&param.ty, &string_ty, types)
                && !matches!(types.resolve(param.ty), Some(Type::Error))
            {
                ctx.error(
                    PROMISE_HANDLER_MISMATCH_DIAG,
                    format!(
                        "Promise.prototype.catch handler `{name}` parameter type is not \
                         compatible with String (the rejection reason); \
                         got TypeId({}) but expected TypeId({})",
                        param.ty.raw(),
                        string_ty.raw()
                    ),
                    Span::new(0, 0),
                );
                return None;
            }
        } else if matches!(op, RuntimeOp::PromiseThenInstance)
            && let Some(param) = handler_fn.params.first()
            && !types_compatible(&param.ty, &target, types)
            && !matches!(types.resolve(param.ty), Some(Type::Error))
        {
            ctx.error(
                PROMISE_HANDLER_MISMATCH_DIAG,
                format!(
                    "Promise.prototype.then handler `{name}` parameter type is not \
                     compatible with the Promise ok type T; \
                     got TypeId({}) but expected TypeId({})",
                    param.ty.raw(),
                    target.raw()
                ),
                Span::new(0, 0),
            );
            return None;
        }
        if method != "finally"
            && !types_compatible(&handler_fn.ret, &target, types)
            && !matches!(types.resolve(handler_fn.ret), Some(Type::Error))
        {
            ctx.error(
                PROMISE_HANDLER_MISMATCH_DIAG,
                format!(
                    "Promise.prototype.{method} handler `{name}` return type is not \
                     compatible with the Promise ok type expected by the runtime; \
                     got TypeId({}) but the Promise expects TypeId({})",
                    handler_fn.ret.raw(),
                    target.raw()
                ),
                Span::new(0, 0),
            );
            return None;
        }
        Some(())
    }

    fn try_promise_static_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let HirCallee::Indirect(indirect) = callee else {
            return None;
        };
        let HirExpr::Field {
            owner, field_name, ..
        } = indirect.as_ref()
        else {
            return None;
        };
        let HirExpr::Global {
            name: owner_name, ..
        } = owner.as_ref()
        else {
            return None;
        };
        if owner_name.as_str() != "Promise" {
            return None;
        }
        let method = field_name.as_str();
        let op = match method {
            "all" => RuntimeOp::PromiseAll,
            "race" => RuntimeOp::PromiseRace,
            "allSettled" => RuntimeOp::PromiseAllSettled,
            "any" => RuntimeOp::PromiseAny,
            "resolve" => RuntimeOp::PromiseResolveStatic,
            "reject" => RuntimeOp::PromiseRejectStatic,
            _ => return None,
        };
        let is_void_resolve = matches!(op, RuntimeOp::PromiseResolveStatic)
            && (args.is_empty()
                || matches!(args.first(), Some(HirExpr::Undefined(_) | HirExpr::Unit(_))));
        let skip_arity = matches!(op, RuntimeOp::PromiseResolveStatic) && args.is_empty();
        if !skip_arity {
            let expected_arity = 1usize;
            if args.len() != expected_arity {
                ctx.warning(
                    "E0406",
                    format!(
                        "Promise.{method} requires exactly {expected_arity} argument(s); got {}",
                        args.len()
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
        }
        let mir_args: Vec<MirExpr> = if args.is_empty() {
            vec![MirExpr::Unit]
        } else {
            args.iter()
                .map(|a| {
                    self.convert_call_arg(
                        a,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )
                })
                .collect()
        };
        if matches!(op, RuntimeOp::PromiseResolveStatic)
            && !is_void_resolve
            && args
                .first()
                .is_some_and(|arg| self.arg_adopts_promise(arg, types))
        {
            return mir_args.into_iter().next();
        }
        let ok_ty = if matches!(op, RuntimeOp::PromiseRejectStatic) {
            self.expected_ty
                .and_then(|ret| promise_ok_type(ret, types))
                .or_else(|| promise_ok_type(ty, types))
                .unwrap_or_else(|| types.intern(&Type::Error))
        } else if matches!(op, RuntimeOp::PromiseResolveStatic) {
            match self.resolve_static_ok_ty(args, ty, types, ctx) {
                Some(ok) => ok,
                None => return Some(MirExpr::Unit),
            }
        } else {
            combinator_target_ty(args, types).unwrap_or_else(|| types.intern(&Type::Error))
        };
        let result_ty = types.intern(&Type::Promise {
            ok: ok_ty,
            err: None,
        });
        let dest = self.fresh_local();
        self.push_temp_local(dest, result_ty);
        out.push(MirStmt::Runtime {
            op,
            args: mir_args,
            dest: Some(dest),
            ty: result_ty,
            target_ty: Some(ok_ty),
        });
        Some(MirExpr::Local(dest))
    }

    fn callee_param_tys(&self, callee: &HirCallee) -> Option<Vec<TypeId>> {
        match callee {
            HirCallee::Function(fid) => self
                .callee_params_by_id(*fid)
                .map(|params| params.into_iter().map(|(ty, _, _)| ty).collect()),
            HirCallee::Indirect(inner) => {
                let HirExpr::Global { name, .. } = inner.as_ref() else {
                    return None;
                };
                self.named_function_param_tys(name)
            }
            HirCallee::Closure(_) | HirCallee::Runtime { .. } => None,
        }
    }

    fn callee_params_by_id(&self, id: FunctionId) -> Option<Vec<(TypeId, bool, bool)>> {
        self.function_params.get(&id).cloned()
    }

    fn callee_params_by_global_name(&self, name: &Atom) -> Option<Vec<CalleeParam>> {
        for depth in (0..=self.namespace_path.len()).rev() {
            let probe = qualified_name(&self.namespace_path[..depth], name.as_str());
            if let Some(&fid) = self.name_to_function.get(&probe)
                && let Some(params) = self.callee_params_by_id(fid)
            {
                return Some(
                    params
                        .into_iter()
                        .map(|(ty, optional, rest)| CalleeParam { ty, optional, rest })
                        .collect(),
                );
            }
        }
        None
    }

    pub(super) fn named_function_param_tys(&self, name: &Atom) -> Option<Vec<TypeId>> {
        self.find_named_function(name)
            .map(|f| f.params.iter().map(|p| p.ty).collect())
    }

    fn find_named_function(&self, name: &Atom) -> Option<&HirFunction> {
        for depth in (0..=self.namespace_path.len()).rev() {
            let probe = qualified_name(&self.namespace_path[..depth], name.as_str());
            if let Some(f) = self.program.find_function_by_qualified_name(&probe) {
                return Some(f);
            }
        }
        self.program.find_function_by_name(name)
    }

    pub(super) fn callee_params(
        &self,
        callee: &HirCallee,
        types: &mut TypeTable,
    ) -> Option<Vec<CalleeParam>> {
        let inner = match callee {
            HirCallee::Function(fid) => {
                return self.callee_params_by_id(*fid).map(|params| {
                    params
                        .into_iter()
                        .map(|(ty, optional, rest)| CalleeParam { ty, optional, rest })
                        .collect()
                });
            }
            HirCallee::Indirect(inner) => inner.as_ref(),
            HirCallee::Closure(_) | HirCallee::Runtime { .. } => return None,
        };
        match inner {
            HirExpr::Global { name, .. } => {
                if let Some(function) = self.find_named_function(name) {
                    return Some(
                        function
                            .params
                            .iter()
                            .map(|p| CalleeParam {
                                ty: p.ty,
                                optional: p.optional,
                                rest: p.rest,
                            })
                            .collect(),
                    );
                }
                self.callee_params_by_global_name(name)
            }
            HirExpr::Field {
                owner, field_name, ..
            } => {
                let declarations = &self.program.declarations;
                let class_index = self
                    .class_index
                    .get_or_init(|| build_class_index(declarations));
                let resolve_global = |name: &Atom| self.global_decl_type(name);
                let owner_ty = compute_chain_owner_ty(
                    owner,
                    class_index,
                    declarations,
                    types,
                    &resolve_global,
                )?;
                let owner_ty = match types.resolve(owner_ty) {
                    Some(Type::Optional { inner, .. }) => *inner,
                    _ => owner_ty,
                };
                let path = class_index.get(&owner_ty)?;
                let class = class_at_path(declarations, path.clone())?;
                let method = class.methods.iter().find(|m| m.name == *field_name)?;
                Some(
                    method
                        .params
                        .iter()
                        .skip(1)
                        .map(|p| CalleeParam {
                            ty: p.ty,
                            optional: p.optional,
                            rest: p.rest,
                        })
                        .collect(),
                )
            }
            other => {
                let ty = self.expr_type(other, types)?;
                let ty = match types.resolve(ty) {
                    Some(Type::Optional { inner, .. }) => *inner,
                    _ => ty,
                };
                match types.resolve(ty) {
                    Some(fn_ty @ Type::Fn { params, .. }) => Some(
                        params
                            .iter()
                            .enumerate()
                            .map(|(i, ty)| CalleeParam {
                                ty: *ty,
                                optional: fn_ty.fn_param_optional(i),
                                rest: fn_ty.fn_is_variadic() && i + 1 == params.len(),
                            })
                            .collect(),
                    ),
                    _ => None,
                }
            }
        }
    }

    pub(super) fn callee_display_name(callee: &HirCallee) -> String {
        match callee {
            HirCallee::Indirect(inner) => match inner.as_ref() {
                HirExpr::Global { name, .. } => name.as_str().to_string(),
                HirExpr::Field { field_name, .. } => field_name.as_str().to_string(),
                _ => "the callee".to_string(),
            },
            _ => "the callee".to_string(),
        }
    }

    pub(super) fn convert_call_arg(
        &mut self,
        arg: &HirExpr,
        expected: Option<TypeId>,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let saved = self.expected_ty;
        self.expected_ty = expected;
        let mir = self.convert_expr(arg, out, shared_struct_ids, shared_next_struct, types, ctx);
        self.expected_ty = saved;
        mir
    }

    fn arg_adopts_promise(&self, arg: &HirExpr, types: &mut TypeTable) -> bool {
        if promise_ok_type(arg.ty(), types).is_some() {
            return true;
        }
        let value = self
            .value_static_ty(arg, types)
            .or_else(|| self.expr_type(arg, types));
        let Some(value) = value else {
            return false;
        };
        if matches!(types.resolve(value), Some(Type::Error)) {
            return false;
        }
        promise_ok_type(value, types).is_some()
    }

    fn resolve_static_ok_ty(
        &self,
        args: &[HirExpr],
        ty: TypeId,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<TypeId> {
        match self.static_ok_ty_quiet(args, ty, types) {
            StaticOkRecovery::Ok(ok) => Some(ok),
            StaticOkRecovery::VoidMismatch(ok) => {
                ctx.error(
                    "E0506",
                    format!(
                        "Promise.resolve() resolves to Promise<void>, but the expected type is \
                         Promise<{}>; a void promise cannot satisfy it",
                        ok.raw()
                    ),
                    Span::new(0, 0),
                );
                None
            }
            StaticOkRecovery::NullMismatch(ok) => {
                ctx.error(
                    "E0506",
                    format!(
                        "Promise.resolve(null) resolves to Promise<null>, but the expected type is \
                         Promise<{}>; a null promise cannot satisfy it",
                        ok.raw()
                    ),
                    Span::new(0, 0),
                );
                None
            }
        }
    }

    fn static_ok_ty_quiet(
        &self,
        args: &[HirExpr],
        ty: TypeId,
        types: &mut TypeTable,
    ) -> StaticOkRecovery {
        if let Some(ok) = promise_ok_type(ty, types) {
            return StaticOkRecovery::Ok(ok);
        }
        if args.is_empty() || matches!(args.first(), Some(HirExpr::Unit(_) | HirExpr::Undefined(_)))
        {
            let context_ok = self.expected_ty.and_then(|ret| promise_ok_type(ret, types));
            if let Some(ok) = context_ok
                && !matches!(
                    types.resolve(ok),
                    Some(Type::Void) | Some(Type::Error) | None
                )
            {
                return StaticOkRecovery::VoidMismatch(ok);
            }
            return StaticOkRecovery::Ok(types.intern(&Type::Void));
        }
        if matches!(args.first(), Some(HirExpr::Null(_))) {
            let produced = types.intern(&Type::Null);
            let context_ok = self.expected_ty.and_then(|ret| promise_ok_type(ret, types));
            if let Some(ok) = context_ok
                && ok != produced
                && !matches!(
                    types.resolve(ok),
                    Some(Type::Void) | Some(Type::Error) | None
                )
            {
                return StaticOkRecovery::NullMismatch(ok);
            }
            return StaticOkRecovery::Ok(produced);
        }
        let value_ty = args
            .first()
            .and_then(|arg| {
                self.value_static_ty(arg, types)
                    .or_else(|| self.expr_type(arg, types))
            })
            .filter(|value| !matches!(types.resolve(*value), Some(Type::Error)));
        let context_ok = self.expected_ty.and_then(|ret| promise_ok_type(ret, types));
        StaticOkRecovery::Ok(match (value_ty, context_ok) {
            (Some(value), Some(ok))
                if is_numeric_type(value, types) && is_numeric_type(ok, types) =>
            {
                ok
            }
            (Some(value), _) => value,
            (None, Some(ok)) => ok,
            (None, None) => types.intern(&Type::Error),
        })
    }

    pub(crate) fn value_static_ty(&self, expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
        match expr {
            HirExpr::Bool(..) => Some(types.intern(&Type::Bool)),
            HirExpr::Int(value, _) => Some(types.intern(
                &if ts_aot_core::integer_literal_needs_f64(*value) {
                    Type::F64
                } else {
                    Type::I64
                },
            )),
            HirExpr::Float(..) => Some(types.intern(&Type::F64)),
            HirExpr::String(..) => Some(types.intern(&Type::String)),
            HirExpr::Unit(_) | HirExpr::Null(_) | HirExpr::Undefined(_) => None,
            HirExpr::Call {
                callee: HirCallee::Indirect(inner),
                ..
            } => match inner.as_ref() {
                HirExpr::Global { name, .. } => {
                    for depth in (0..=self.namespace_path.len()).rev() {
                        let probe = qualified_name(&self.namespace_path[..depth], name.as_str());
                        if let Some(f) = self.program.find_function_by_qualified_name(&probe) {
                            return Some(f.ret);
                        }
                    }
                    self.program
                        .find_function_by_name(name)
                        .map(|f| f.ret)
                        .or_else(|| self.recovered_static_ty(expr, types))
                }
                _ => self.recovered_static_ty(expr, types),
            },
            other if other.has_static_type() => Some(other.ty()),
            _ => None,
        }
    }

    pub(crate) fn declared_call_result_ty(
        &self,
        expr: &HirExpr,
        types: &TypeTable,
    ) -> Option<TypeId> {
        let HirExpr::Call { callee, .. } = expr else {
            return None;
        };
        match callee {
            HirCallee::Function(id) => self.named_function_ret(*id),
            HirCallee::Indirect(inner) => self.indirect_callee_result_ty(inner, types),
            HirCallee::Closure(_) | HirCallee::Runtime { .. } => None,
        }
    }

    pub(crate) fn declared_void_result(&self, value: &HirExpr, types: &TypeTable) -> bool {
        self.declared_call_result_ty(value, types)
            .is_some_and(|ty| matches!(types.resolve(ty), Some(Type::Void)))
    }

    fn named_function_ret(&self, id: FunctionId) -> Option<TypeId> {
        let name = self
            .name_to_function
            .iter()
            .find_map(|(name, fid)| (*fid == id).then(|| name.clone()))?;
        self.program
            .find_function_by_qualified_name(&name)
            .map(|f| f.ret)
    }

    pub(super) fn indirect_callee_result_ty(
        &self,
        inner: &HirExpr,
        types: &TypeTable,
    ) -> Option<TypeId> {
        match inner {
            HirExpr::Global { name, ty, .. } => {
                for depth in (0..=self.namespace_path.len()).rev() {
                    let probe = qualified_name(&self.namespace_path[..depth], name.as_str());
                    if let Some(f) = self.program.find_function_by_qualified_name(&probe) {
                        return Some(f.ret);
                    }
                }
                self.program
                    .find_function_by_name(name)
                    .map(|f| f.ret)
                    .or_else(|| match types.resolve(*ty) {
                        Some(Type::Fn { ret, .. }) => Some(*ret),
                        _ => None,
                    })
            }
            HirExpr::Field {
                owner, field_name, ..
            } => self.declared_method_ret(owner, field_name, types),
            HirExpr::Local { ty, .. } => match types.resolve(*ty) {
                Some(Type::Fn { ret, .. }) => Some(*ret),
                _ => None,
            },
            HirExpr::Call { .. } => {
                match types.resolve(self.declared_call_result_ty(inner, types)?) {
                    Some(Type::Fn { ret, .. }) => Some(*ret),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn declared_method_ret(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        types: &TypeTable,
    ) -> Option<TypeId> {
        if let HirExpr::Global { name, .. } = owner
            && let Some(sid) = self.lookup_class_struct_by_name(name)
            && let Some(ret) = self.method_ret.get(&(sid, field_name.clone(), true))
        {
            return Some(*ret);
        }
        let owner_ty = self.declared_receiver_ty(owner, types);
        let sid = types.struct_id(owner_ty)?;
        self.method_ret
            .get(&(sid, field_name.clone(), false))
            .copied()
    }

    fn declared_receiver_ty(&self, owner: &HirExpr, types: &TypeTable) -> TypeId {
        let ty = match owner {
            HirExpr::Call { .. } => self
                .declared_call_result_ty(owner, types)
                .unwrap_or_else(|| owner.ty()),
            _ => owner.ty(),
        };
        match types.resolve(ty) {
            Some(Type::Optional { inner, .. }) => *inner,
            _ => ty,
        }
    }

    fn recovered_static_ty(&self, expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
        if !expr.has_static_type() {
            return None;
        }
        known_static_ty(expr.ty(), types)
    }

    fn math_numeric_call(callee: &HirCallee) -> bool {
        let HirCallee::Indirect(inner) = callee else {
            return false;
        };
        let HirExpr::Field {
            owner, field_name, ..
        } = inner.as_ref()
        else {
            return false;
        };
        super::globals::is_global_math_reference(owner)
            && super::fallback_dispatch::math_runtime_op(field_name.as_str()).is_some()
    }

    fn unary_result_ty(
        &self,
        op: HirUnaryOp,
        operand: &HirExpr,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        match op {
            HirUnaryOp::Neg | HirUnaryOp::BitNot => {
                let operand_ty = self.call_argument_effective_ty(operand, types);
                match types.resolve(operand_ty) {
                    Some(Type::BigInt) => Some(operand_ty),
                    _ => Some(types.intern(&Type::F64)),
                }
            }
            HirUnaryOp::Not | HirUnaryOp::Delete => Some(types.intern(&Type::Bool)),
            HirUnaryOp::TypeOf => Some(types.intern(&Type::String)),
            HirUnaryOp::Void => Some(types.intern(&Type::Void)),
        }
    }

    pub(super) fn call_argument_effective_ty(
        &self,
        arg: &HirExpr,
        types: &mut TypeTable,
    ) -> TypeId {
        let declared = arg.ty();
        if arg.has_static_type() && !matches!(types.resolve(declared), None | Some(Type::Error)) {
            return declared;
        }
        let recovered = match arg {
            HirExpr::Unary { op, expr, .. } => self.unary_result_ty(*op, expr, types),
            HirExpr::Call { callee, .. } if Self::math_numeric_call(callee) => {
                Some(types.intern(&Type::F64))
            }
            _ => self.expr_type(arg, types),
        };
        match recovered {
            Some(ty) if !matches!(types.resolve(ty), None | Some(Type::Error)) => ty,
            _ => declared,
        }
    }

    pub(super) fn join_expr_types(
        &self,
        a: TypeId,
        b: TypeId,
        types: &TypeTable,
    ) -> Option<TypeId> {
        if a == b {
            return Some(a);
        }
        let nullish = |t: TypeId| matches!(types.resolve(t), Some(Type::Null | Type::Void));
        let optional = |t: TypeId| {
            matches!(
                types.resolve(t),
                Some(Type::Optional { .. } | Type::Union { .. })
            )
        };
        if nullish(b) && optional(a) {
            return Some(a);
        }
        if nullish(a) && optional(b) {
            return Some(b);
        }
        let rank = |t: TypeId| -> Option<u8> {
            match types.resolve(t) {
                Some(Type::F32 | Type::F64) => Some(4),
                Some(Type::I64 | Type::U64) => Some(3),
                Some(Type::I32 | Type::U32) => Some(2),
                Some(Type::I16 | Type::U16) => Some(1),
                Some(Type::I8 | Type::U8) => Some(0),
                _ => None,
            }
        };
        match (rank(a), rank(b)) {
            (Some(ra), Some(rb)) => Some(if ra >= rb { a } else { b }),
            _ => None,
        }
    }

    pub(crate) fn expr_type(&self, expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
        let this = expr;
        match this {
            HirExpr::Bool(..) => Some(types.intern(&Type::Bool)),
            HirExpr::Int(value, _) => Some(types.intern(
                &if ts_aot_core::integer_literal_needs_f64(*value) {
                    Type::F64
                } else {
                    Type::I64
                },
            )),
            HirExpr::Float(..) => Some(types.intern(&Type::F64)),
            HirExpr::String(..) => Some(types.intern(&Type::String)),
            HirExpr::Unit(_) | HirExpr::Null(_) | HirExpr::Undefined(_) => None,
            HirExpr::Await { expr, .. } => {
                let inner = self.expr_type(expr, types)?;
                promise_ok_type(inner, types)
            }
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => {
                let a = self.expr_type(then_branch, types)?;
                let b = self.expr_type(else_branch, types)?;
                self.join_expr_types(a, b, types)
            }
            HirExpr::Call {
                callee, args, ty, ..
            } => {
                if let HirCallee::Indirect(inner) = callee {
                    match inner.as_ref() {
                        HirExpr::Field {
                            owner, field_name, ..
                        } => {
                            if let HirExpr::Global { name, .. } = owner.as_ref()
                                && name.as_str() == "Promise"
                                && matches!(field_name.as_str(), "resolve" | "reject")
                            {
                                if field_name.as_str() == "reject" {
                                    let ok = self
                                        .expected_ty
                                        .and_then(|ret| promise_ok_type(ret, types))
                                        .or_else(|| promise_ok_type(*ty, types))
                                        .unwrap_or_else(|| types.intern(&Type::Error));
                                    return Some(types.intern(&Type::Promise { ok, err: None }));
                                }
                                if let Some(arg) = args.first()
                                    && self.arg_adopts_promise(arg, types)
                                    && let Some(adopted) = self.expr_type(arg, types)
                                {
                                    return Some(adopted);
                                }
                                return match self.static_ok_ty_quiet(args, *ty, types) {
                                    StaticOkRecovery::Ok(ok)
                                        if !matches!(types.resolve(ok), Some(Type::Error)) =>
                                    {
                                        if promise_ok_type(ok, types).is_some() {
                                            Some(ok)
                                        } else {
                                            Some(types.intern(&Type::Promise { ok, err: None }))
                                        }
                                    }
                                    _ => None,
                                };
                            }
                            if matches!(field_name.as_str(), "then" | "catch" | "finally") {
                                return None;
                            }
                        }
                        HirExpr::Global { name, .. } => {
                            for depth in (0..=self.namespace_path.len()).rev() {
                                let probe =
                                    qualified_name(&self.namespace_path[..depth], name.as_str());
                                if let Some(f) =
                                    self.program.find_function_by_qualified_name(&probe)
                                {
                                    return known_static_ty(f.ret, types);
                                }
                            }
                            return self
                                .program
                                .find_function_by_name(name)
                                .and_then(|f| known_static_ty(f.ret, types));
                        }
                        _ => {}
                    }
                }
                self.recovered_static_ty(this, types)
            }
            HirExpr::Unary {
                op: HirUnaryOp::Neg,
                expr,
                ..
            } => {
                let inner = self.expr_type(expr, types)?;
                if matches!(types.resolve(inner), Some(Type::BigInt)) {
                    Some(inner)
                } else if is_numeric_type(inner, types) {
                    existing_f64_id(types)
                } else {
                    None
                }
            }
            HirExpr::Binary {
                op, lhs, rhs, ty, ..
            } => {
                if let Some(known) = known_static_ty(*ty, types) {
                    return Some(known);
                }
                let a = self.expr_type(lhs, types);
                let b = self.expr_type(rhs, types);
                match op {
                    HirBinaryOp::Lt
                    | HirBinaryOp::Le
                    | HirBinaryOp::Gt
                    | HirBinaryOp::Ge
                    | HirBinaryOp::Eq
                    | HirBinaryOp::Ne
                    | HirBinaryOp::StrictEq
                    | HirBinaryOp::StrictNe
                    | HirBinaryOp::In
                    | HirBinaryOp::InstanceOf => Some(types.intern(&Type::Bool)),
                    HirBinaryOp::And | HirBinaryOp::Or | HirBinaryOp::Coalesce => match (a, b) {
                        (Some(a), Some(b)) => self.join_expr_types(a, b, types).or(Some(a)),
                        (Some(a), None) | (None, Some(a)) => Some(a),
                        (None, None) => None,
                    },
                    _ => match (a, b) {
                        (Some(a), Some(b)) => {
                            let joined = self.join_expr_types(a, b, types);
                            let widen = joined.is_some_and(|ty| {
                                matches!(types.resolve(ty), Some(Type::F32))
                                    || (*op == HirBinaryOp::Div
                                        && is_integer_numeric_type(ty, types))
                            });
                            if widen {
                                existing_f64_id(types).or(joined)
                            } else {
                                joined
                            }
                        }
                        _ => None,
                    },
                }
            }
            other => self.recovered_static_ty(other, types),
        }
    }

    fn convert_runtime_call(
        &mut self,
        name: &str,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let Some(builtin) = super::runtime_dispatch::lookup_builtin(name) else {
            ctx.error(
                "P0005",
                format!("runtime helper `{name}` is not yet supported in HIR→MIR"),
                Span::new(0, 0),
            );
            return MirExpr::Unit;
        };
        let op = builtin.op();
        let mir_args: Vec<MirExpr> = args
            .iter()
            .map(|a| {
                self.convert_call_arg(
                    a,
                    None,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )
            })
            .collect();
        let dest = self.fresh_local();
        self.push_temp_local(dest, ty);
        out.push(MirStmt::Runtime {
            op,
            args: mir_args,
            dest: Some(dest),
            ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    fn recovered_receiver_ty(&self, owner: &HirExpr, types: &mut TypeTable) -> TypeId {
        if matches!(owner, HirExpr::Call { .. })
            && matches!(types.resolve(owner.ty()), Some(Type::Error) | None)
        {
            self.expr_type(owner, types).unwrap_or(owner.ty())
        } else {
            owner.ty()
        }
    }

    fn receiver_struct_id(
        &self,
        owner: &HirExpr,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &mut TypeTable,
    ) -> Option<StructId> {
        if matches!(owner, HirExpr::Call { .. })
            && matches!(types.resolve(owner.ty()), Some(Type::Error) | None)
        {
            let ty = self.recovered_receiver_ty(owner, types);
            let ty = match types.resolve(ty) {
                Some(Type::Optional { inner, .. }) => *inner,
                _ => ty,
            };
            return self
                .struct_ids
                .get(&ty)
                .or_else(|| shared_struct_ids.get(&ty))
                .copied();
        }
        self.owner_struct_id(owner, shared_struct_ids, types)
    }

    fn field_value_needs_initialization(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        struct_id: StructId,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &mut TypeTable,
    ) -> bool {
        let owner_ty = self.recovered_receiver_ty(owner, types);
        if matches!(types.resolve(owner_ty), Some(Type::Optional { .. })) {
            return false;
        }
        if !self.program.class_fields.contains_key(&owner_ty) {
            return false;
        }
        let class_index = self
            .class_index
            .get_or_init(|| build_class_index(&self.program.declarations));
        if class_index
            .get(&owner_ty)
            .and_then(|path| class_at_path(&self.program.declarations, path.clone()))
            .is_none()
        {
            return false;
        }
        if self
            .program
            .class_field_inits
            .get(&owner_ty)
            .is_some_and(|inits| inits.iter().any(|(name, _)| name == field_name))
        {
            return false;
        }
        !field_write_evidence(
            self,
            shared_struct_ids,
            struct_id,
            field_name,
            owner.span(),
            types,
        )
    }

    fn try_user_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        let HirExpr::Field {
            owner,
            field_name,
            ty: field_ty,
            ..
        } = inner.as_ref()
        else {
            return None;
        };
        let static_sid = match owner.as_ref() {
            HirExpr::Global { name, .. } => self.lookup_class_struct_by_name(name),
            _ => None,
        };
        let (sid, is_static) = match static_sid {
            Some(sid) => (sid, true),
            None => (
                self.receiver_struct_id(owner, shared_struct_ids, types)?,
                false,
            ),
        };
        let key = (sid, field_name.clone(), is_static);
        let is_field = !is_static
            && self
                .field_id_lookup
                .contains_key(&(sid, field_name.clone()));
        let fid = self.method_map.get(&key).copied();
        let field_value_ty = if matches!(types.resolve(*field_ty), None | Some(Type::Error)) {
            self.declared_field_value_ty(owner, field_name, types)
                .unwrap_or(*field_ty)
        } else {
            *field_ty
        };
        if is_field && (fid.is_some() || !field_value_is_callable(field_value_ty, types)) {
            ctx.error(
                "E0418",
                format!(
                    "`{}` is an instance field, not a method; a field's value cannot be called",
                    field_name.as_str()
                ),
                owner.span(),
            );
            if fid.is_none() {
                return Some(MirExpr::Unit);
            }
        }
        if is_field
            && fid.is_none()
            && field_value_is_callable(field_value_ty, types)
            && self.field_value_needs_initialization(
                owner,
                field_name,
                sid,
                shared_struct_ids,
                types,
            )
        {
            ctx.error(
                "E0421",
                format!(
                    "`{}` holds a function value, but this AOT target does not emit a \
                     closure-valued class field initializer, and nothing in the program assigns \
                     the field, so the call would run an unset function value; assign the \
                     closure in the constructor, or call it through a local variable",
                    field_name.as_str()
                ),
                owner.span(),
            );
            return Some(MirExpr::Unit);
        }
        let fid = fid?;
        let receiver_full_ty = self.recovered_receiver_ty(owner, types);
        let owner_optional = matches!(types.resolve(receiver_full_ty), Some(Type::Optional { .. }));
        let chain_receiver =
            owner_optional && matches!(owner.as_ref(), HirExpr::OptionalChain { .. });
        if owner_optional && !is_static && !chain_receiver {
            let receiver_ty = match types.resolve(receiver_full_ty) {
                Some(Type::Optional { inner, .. }) => *inner,
                _ => receiver_full_ty,
            };
            crate::hir_to_mir::nullish::check_nullish_write(
                owner,
                receiver_ty,
                types,
                owner.span(),
                ctx,
                "the receiver of this method call",
                false,
            );
        }
        let declared_ret = self.method_ret.get(&key).copied().unwrap_or(ty);
        let call_ty = if chain_receiver {
            crate::hir_to_mir::nullish::optional_chain_result(declared_ret, types)
        } else {
            declared_ret
        };
        let param_tys = self.method_param_tys.get(&key).cloned();
        let param_optional = self.method_param_optional.get(&key).cloned();
        let param_rest = self.method_param_rest.get(&key).copied().unwrap_or(false);
        let receiver_offset = usize::from(!is_static);
        let declared_all = param_optional.as_ref().map_or(0, Vec::len);
        let fixed = if param_rest {
            declared_all.saturating_sub(1)
        } else {
            declared_all
        };
        let declared = fixed.saturating_sub(receiver_offset);
        let rest_element = if param_rest {
            param_tys
                .as_ref()
                .and_then(|tys| tys.get(fixed).copied())
                .and_then(|ty| rest_element_ty(ty, types))
        } else {
            None
        };
        let expected_at = |i: usize| -> Option<TypeId> {
            let index = i.saturating_add(receiver_offset);
            if index < fixed {
                return param_tys.as_ref().and_then(|tys| tys.get(index).copied());
            }
            rest_element
        };
        if let Some(optional) = &param_optional {
            let required = optional
                .iter()
                .skip(receiver_offset)
                .take(declared)
                .rposition(|optional| !*optional)
                .map_or(0, |last| last.saturating_add(1));
            if args.len() < required || (!param_rest && args.len() > declared) {
                let declares = if param_rest {
                    format!("at least {declared} plus a rest parameter")
                } else {
                    format!("{declared}")
                };
                ctx.error(
                    "P0004",
                    format!(
                        "call to `{name}` passes {passed} argument(s) but `{name}` requires \
                         {required} and declares {declares} parameter(s); passing more than \
                         declared or omitting a required argument is not supported (a parameter \
                         with a default value is optional, so it may be omitted)",
                        name = field_name.as_str(),
                        passed = args.len(),
                    ),
                    inner.span(),
                );
            }
            for (i, arg) in args.iter().enumerate() {
                if let Some(param_ty) = expected_at(i) {
                    let value = rest_spread_inner(arg).unwrap_or(arg);
                    crate::hir_to_mir::nullish::check_argument_nullish_write(
                        value,
                        param_ty,
                        types,
                        arg.span(),
                        ctx,
                        &format!("parameter {} of this call", i + 1),
                    );
                    super::control::is_call_argument_compatible(
                        value,
                        self.call_argument_effective_ty(value, types),
                        param_ty,
                        types,
                        arg.span(),
                        ctx,
                        self,
                    );
                }
            }
        }
        let mut mir_args = Vec::with_capacity(args.len() + 1);
        let receiver = if is_static {
            None
        } else {
            let recv = self.convert_expr(
                owner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            Some((recv, out.len()))
        };
        let split_arguments = chain_receiver;
        let mut argument_out: Vec<MirStmt> = Vec::new();
        let mut argument_marks: Vec<usize> = Vec::with_capacity(args.len() + 1);
        for (i, a) in args.iter().enumerate() {
            let expected = expected_at(i).or_else(|| {
                param_tys
                    .as_ref()
                    .and_then(|tys| tys.get(i + receiver_offset).copied())
            });
            let target: &mut Vec<MirStmt> = if split_arguments {
                &mut argument_out
            } else {
                &mut *out
            };
            argument_marks.push(target.len());
            let value = rest_spread_inner(a).unwrap_or(a);
            mir_args.push(self.convert_call_arg(
                value,
                expected,
                target,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ));
        }
        argument_marks.push(if split_arguments {
            argument_out.len()
        } else {
            out.len()
        });
        if split_arguments {
            let emitted = argument_marks[args.len()];
            for i in (0..args.len()).rev() {
                if argument_marks[i + 1] == emitted {
                    continue;
                }
                let known = self.mir_expr_static_ty(&mir_args[i], types).or_else(|| {
                    let ty = self.call_argument_effective_ty(&args[i], types);
                    (!matches!(types.resolve(ty), None | Some(Type::Error))).then_some(ty)
                });
                let Some(ty) = known else {
                    continue;
                };
                let local = self.fresh_local();
                self.push_temp_local_with_mut(local, ty, false);
                let init = std::mem::replace(&mut mir_args[i], MirExpr::Local(local));
                argument_out.insert(
                    argument_marks[i + 1],
                    MirStmt::Let {
                        local,
                        ty,
                        init: Some(init),
                        mutable: false,
                    },
                );
            }
        }
        let callee_throws = self.function_id_throws(fid);
        let transposes_call = match &callee_throws {
            Some((_, callee_err)) => {
                self.try_depth == 0
                    && self
                        .current_throws
                        .is_some_and(|current| types.resolve(current) == types.resolve(*callee_err))
            }
            None => false,
        };
        let guard_arguments = chain_receiver
            && !argument_out.is_empty()
            && (callee_throws.is_none() || transposes_call);
        let guarded_receiver = if let Some((recv, mark)) = receiver {
            let recv = if out.len() != mark && is_place(&recv) {
                let mut hoisted = Vec::new();
                let recv = self.capture_place_indices(owner, recv, types, &mut hoisted);
                for (offset, stmt) in hoisted.into_iter().enumerate() {
                    out.insert(mark + offset, stmt);
                }
                recv
            } else if is_pure_place(&recv) {
                recv
            } else if is_place(&recv) {
                let mut hoisted = Vec::new();
                let recv = self.hoist_effectful_place_parts(owner, recv, types, &mut hoisted);
                for (offset, stmt) in hoisted.into_iter().enumerate() {
                    out.insert(mark + offset, stmt);
                }
                recv
            } else if matches!(recv, MirExpr::OptionalChain { .. }) || out.len() == mark {
                recv
            } else {
                let temp = self.fresh_local();
                self.push_temp_local(temp, receiver_full_ty);
                out.insert(
                    mark,
                    MirStmt::Let {
                        local: temp,
                        ty: receiver_full_ty,
                        init: Some(recv),
                        mutable: true,
                    },
                );
                MirExpr::Local(temp)
            };
            if guard_arguments {
                let recv = match recv {
                    MirExpr::OptionalChain { base, .. } if is_place(base.as_ref()) => *base,
                    other => other,
                };
                let recv_local = self.fresh_local();
                self.push_temp_local_with_mut(recv_local, receiver_full_ty, false);
                out.push(MirStmt::Let {
                    local: recv_local,
                    ty: receiver_full_ty,
                    init: Some(recv),
                    mutable: false,
                });
                mir_args.insert(
                    0,
                    MirExpr::OptionalChain {
                        base: Box::new(MirExpr::Local(recv_local)),
                        ty: receiver_full_ty,
                    },
                );
                Some(recv_local)
            } else {
                mir_args.insert(0, recv);
                None
            }
        } else {
            None
        };
        if param_rest
            && let Some(tys) = &param_tys
            && let Some(rest_ty) = tys.get(fixed).copied()
        {
            while mir_args.len() < fixed {
                mir_args.push(MirExpr::Unit);
            }
            let extras = mir_args.split_off(fixed);
            let marks = rest_spread_marks(args);
            let start = declared.min(marks.len());
            let marks = marks[start..].to_vec();
            let target: &mut Vec<MirStmt> = if split_arguments {
                &mut argument_out
            } else {
                &mut *out
            };
            let packed = self.pack_rest_values(extras, &marks, rest_ty, target);
            mir_args.push(packed);
        }
        if let Some(optional) = &param_optional {
            let expected_args = optional.len().saturating_sub(receiver_offset);
            while mir_args.len() < expected_args + receiver_offset {
                mir_args.push(MirExpr::Unit);
            }
        }
        if let Some(recv_local) = guarded_receiver {
            let result_local = self.fresh_local();
            self.push_temp_local_with_mut(result_local, call_ty, true);
            out.push(MirStmt::Let {
                local: result_local,
                ty: call_ty,
                init: Some(MirExpr::Unit),
                mutable: true,
            });
            let mut then_stmts = argument_out;
            let call = MirExpr::Call {
                callee: fid,
                args: mir_args,
                ty: call_ty,
            };
            let value = match callee_throws {
                Some((_, err_ty)) => {
                    let declared_ret =
                        self.chain_receiver_declared_ret(callee, shared_struct_ids, types);
                    self.transpose_optional_receiver_call(
                        call,
                        err_ty,
                        declared_ret,
                        &mut then_stmts,
                        types,
                    )
                }
                None => call,
            };
            then_stmts.push(MirStmt::Assign {
                target: MirPlace::Local { id: result_local },
                value,
            });
            let bool_ty = types.intern(&Type::Bool);
            out.push(MirStmt::If {
                cond: MirExpr::IsSome {
                    expr: Box::new(MirExpr::Local(recv_local)),
                    ty: bool_ty,
                },
                then_block: MirBlock { stmts: then_stmts },
                else_block: None,
            });
            return Some(MirExpr::Local(result_local));
        }
        out.extend(argument_out);
        Some(MirExpr::Call {
            callee: fid,
            args: mir_args,
            ty: call_ty,
        })
    }

    fn resolve_accessor_target(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &TypeTable,
    ) -> Option<(StructId, bool)> {
        let static_sid = match owner {
            HirExpr::Global { name, .. } => self.lookup_class_struct_by_name(name),
            _ => None,
        };
        let (sid, is_static) = match static_sid {
            Some(sid) => (sid, true),
            None => (
                self.owner_struct_id(owner, shared_struct_ids, types)?,
                false,
            ),
        };
        if !is_static
            && self
                .field_id_lookup
                .contains_key(&(sid, field_name.clone()))
        {
            return None;
        }
        Some((sid, is_static))
    }

    pub(super) fn resolve_accessor_getter(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &TypeTable,
        fallback_ty: TypeId,
    ) -> Option<(FunctionId, TypeId, bool)> {
        let (sid, is_static) =
            self.resolve_accessor_target(owner, field_name, shared_struct_ids, types)?;
        let key = (sid, Atom::from(format!("__get_{field_name}")), is_static);
        let fid = *self.method_map.get(&key)?;
        let ret_ty = self.method_ret.get(&key).copied().unwrap_or(fallback_ty);
        Some((fid, ret_ty, is_static))
    }

    pub(super) fn try_accessor_getter_dispatch(
        &mut self,
        owner: &HirExpr,
        field_name: &Atom,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let (fid, call_ty, is_static) =
            self.resolve_accessor_getter(owner, field_name, shared_struct_ids, types, ty)?;
        let mut mir_args = Vec::new();
        if !is_static {
            mir_args.push(self.convert_expr(
                owner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ));
        }
        Some(MirExpr::Call {
            callee: fid,
            args: mir_args,
            ty: call_ty,
        })
    }

    pub(super) fn resolve_accessor_setter(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        shared_struct_ids: &HashMap<TypeId, StructId>,
        types: &TypeTable,
    ) -> Option<(FunctionId, TypeId, bool)> {
        let (sid, is_static) =
            self.resolve_accessor_target(owner, field_name, shared_struct_ids, types)?;
        let key = (sid, Atom::from(format!("__set_{field_name}")), is_static);
        let fid = *self.method_map.get(&key)?;
        let value_ty = self
            .method_param_tys
            .get(&key)
            .and_then(|params| params.last().copied())?;
        Some((fid, value_ty, is_static))
    }
}
