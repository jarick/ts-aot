use std::collections::HashSet;

use super::super::ctx::{BodyCtx, EmitCtx, EmitEnv};
use super::super::types::emit_type_id_with_ctx;
use super::coerce::{numeric_coerce, optional_coerce};
use super::equality::is_nullish_literal;
use super::expr::{emit_expr, emit_value_expr};
use super::helpers::{as_promise_type, is_dynamic_expr, type_requires_arena, value_ty};
use super::stmt::emit_block_stmts;
use crate::error::BackendError;
use proc_macro2::TokenStream;
use quote::quote;
use ts_aot_core::{LocalId, Type, TypeId, TypeTable};
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirStmt, UnaryOp};

pub(super) fn block_contains_try(block: &MirBlock) -> bool {
    block.stmts.iter().any(stmt_contains_try)
}

pub(super) fn mir_block_has_value_return(block: &MirBlock) -> bool {
    block.stmts.iter().any(mir_stmt_has_value_return)
}

fn mir_stmt_has_value_return(stmt: &MirStmt) -> bool {
    match stmt {
        MirStmt::Return(Some(expr)) => !is_nullish_literal(expr),
        MirStmt::If {
            then_block,
            else_block,
            ..
        } => {
            mir_block_has_value_return(then_block)
                || else_block.as_ref().is_some_and(mir_block_has_value_return)
        }
        MirStmt::While { body, .. }
        | MirStmt::DoWhile { body, .. }
        | MirStmt::ForOf { body, .. }
        | MirStmt::ForAwaitOf { body, .. }
        | MirStmt::ForIn { body, .. } => mir_block_has_value_return(body),
        MirStmt::Switch { cases, default, .. } => {
            cases
                .iter()
                .any(|case| mir_block_has_value_return(&case.body))
                || default.as_ref().is_some_and(mir_block_has_value_return)
        }
        MirStmt::Try {
            body,
            catch,
            finally,
            ..
        } => {
            mir_block_has_value_return(body)
                || catch.as_ref().is_some_and(mir_block_has_value_return)
                || finally.as_ref().is_some_and(mir_block_has_value_return)
        }
        _ => false,
    }
}

pub(super) fn mir_block_terminates(block: &MirBlock) -> bool {
    block.stmts.last().is_some_and(|stmt| {
        matches!(
            stmt,
            MirStmt::Return(_)
                | MirStmt::ReturnResultErr { .. }
                | MirStmt::Throw { .. }
                | MirStmt::Break
                | MirStmt::Continue
        )
    })
}

#[derive(Clone, Copy)]
struct Flow {
    completes: bool,
    breaks: bool,
    continues: bool,
}

impl Flow {
    const COMPLETES: Self = Self {
        completes: true,
        breaks: false,
        continues: false,
    };

    const RETURNS: Self = Self {
        completes: false,
        breaks: false,
        continues: false,
    };

    const BREAKS: Self = Self {
        completes: false,
        breaks: true,
        continues: false,
    };

    const CONTINUES: Self = Self {
        completes: false,
        breaks: false,
        continues: true,
    };

    fn merge(self, other: Self) -> Self {
        Self {
            completes: self.completes || other.completes,
            breaks: self.breaks || other.breaks,
            continues: self.continues || other.continues,
        }
    }

    fn may_complete(self) -> bool {
        self.completes || self.breaks || self.continues
    }
}

pub(super) fn mir_block_may_complete(block: &MirBlock) -> bool {
    block_flow(&block.stmts).may_complete()
}

fn block_flow(stmts: &[MirStmt]) -> Flow {
    let mut flow = Flow::COMPLETES;
    let mut false_locals: HashSet<LocalId> = HashSet::new();
    for stmt in stmts {
        if !flow.completes {
            break;
        }
        let current = stmt_flow(stmt, &false_locals);
        flow = Flow {
            completes: current.completes,
            breaks: flow.breaks || current.breaks,
            continues: flow.continues || current.continues,
        };
        update_false_locals(&mut false_locals, stmt);
    }
    flow
}

fn update_false_locals(false_locals: &mut HashSet<LocalId>, stmt: &MirStmt) {
    match stmt {
        MirStmt::Let {
            local,
            init: Some(init),
            ..
        } if is_provably_false(init) => {
            false_locals.insert(*local);
        }
        MirStmt::Assign {
            target: MirPlace::Local { id },
            value,
        } if is_provably_false(value) => {
            false_locals.insert(*id);
        }
        _ => false_locals.clear(),
    }
}

fn is_provably_true(expr: &MirExpr) -> bool {
    match expr {
        MirExpr::Bool(true) => true,
        MirExpr::Unary {
            op: UnaryOp::Not,
            expr,
            ..
        } => is_provably_false(expr),
        _ => false,
    }
}

fn is_provably_false(expr: &MirExpr) -> bool {
    match expr {
        MirExpr::Bool(false) => true,
        MirExpr::Unary {
            op: UnaryOp::Not,
            expr,
            ..
        } => is_provably_true(expr),
        _ => false,
    }
}

fn is_definitely_false(expr: &MirExpr, false_locals: &HashSet<LocalId>) -> bool {
    match expr {
        MirExpr::Local(id) => false_locals.contains(id),
        _ => is_provably_false(expr),
    }
}

fn is_definitely_true(expr: &MirExpr, false_locals: &HashSet<LocalId>) -> bool {
    match expr {
        MirExpr::Unary {
            op: UnaryOp::Not,
            expr,
            ..
        } => is_definitely_false(expr, false_locals),
        _ => is_provably_true(expr),
    }
}

fn block_breaks_loop(block: &MirBlock, false_locals: &HashSet<LocalId>) -> bool {
    let mut false_locals = false_locals.clone();
    for stmt in &block.stmts {
        if stmt_breaks_loop(stmt, &false_locals) {
            return true;
        }
        if !stmt_flow(stmt, &false_locals).completes {
            return false;
        }
        let mut written = HashSet::new();
        collect_written_locals_stmt(stmt, &mut written);
        false_locals.retain(|id| !written.contains(id));
    }
    false
}

fn stmt_breaks_loop(stmt: &MirStmt, false_locals: &HashSet<LocalId>) -> bool {
    match stmt {
        MirStmt::Break => true,
        MirStmt::If {
            cond,
            then_block,
            else_block,
        } => {
            if is_definitely_false(cond, false_locals) {
                else_block
                    .as_ref()
                    .is_some_and(|block| block_breaks_loop(block, false_locals))
            } else if is_definitely_true(cond, false_locals) {
                block_breaks_loop(then_block, false_locals)
            } else {
                block_breaks_loop(then_block, false_locals)
                    || else_block
                        .as_ref()
                        .is_some_and(|block| block_breaks_loop(block, false_locals))
            }
        }
        MirStmt::Try {
            body,
            catch,
            finally,
            ..
        } => {
            let finally_breaks = finally
                .as_ref()
                .is_some_and(|block| block_breaks_loop(block, false_locals));
            if finally
                .as_ref()
                .is_some_and(|block| !block_flow(&block.stmts).completes)
            {
                finally_breaks
            } else {
                block_breaks_loop(body, false_locals)
                    || catch
                        .as_ref()
                        .filter(|_| catch_reachable(body))
                        .is_some_and(|block| block_breaks_loop(block, false_locals))
                    || finally_breaks
            }
        }
        _ => false,
    }
}

fn collect_written_locals(block: &MirBlock, out: &mut HashSet<LocalId>) {
    for stmt in &block.stmts {
        collect_written_locals_stmt(stmt, out);
    }
}

fn collect_written_locals_stmt(stmt: &MirStmt, out: &mut HashSet<LocalId>) {
    match stmt {
        MirStmt::Let { local, .. } | MirStmt::LetInfer { local, .. } => {
            out.insert(*local);
        }
        MirStmt::Assign {
            target: MirPlace::Local { id },
            ..
        } => {
            out.insert(*id);
        }
        MirStmt::If {
            then_block,
            else_block,
            ..
        } => {
            collect_written_locals(then_block, out);
            if let Some(else_block) = else_block {
                collect_written_locals(else_block, out);
            }
        }
        MirStmt::While { body, .. } | MirStmt::DoWhile { body, .. } => {
            collect_written_locals(body, out);
        }
        MirStmt::ForOf { item, body, .. } | MirStmt::ForAwaitOf { item, body, .. } => {
            out.insert(*item);
            collect_written_locals(body, out);
        }
        MirStmt::ForIn { key, body, .. } => {
            out.insert(*key);
            collect_written_locals(body, out);
        }
        MirStmt::Runtime {
            dest: Some(dest), ..
        } => {
            out.insert(*dest);
        }
        MirStmt::Switch { cases, default, .. } => {
            for case in cases {
                collect_written_locals(&case.body, out);
            }
            if let Some(default) = default {
                collect_written_locals(default, out);
            }
        }
        MirStmt::Try {
            body,
            catch,
            finally,
            ..
        } => {
            collect_written_locals(body, out);
            if let Some(catch) = catch {
                collect_written_locals(catch, out);
            }
            if let Some(finally) = finally {
                collect_written_locals(finally, out);
            }
        }
        _ => {}
    }
}

fn block_may_throw(block: &MirBlock) -> bool {
    block.stmts.iter().any(stmt_may_throw)
}

fn stmt_may_throw(stmt: &MirStmt) -> bool {
    match stmt {
        MirStmt::Break | MirStmt::Continue => false,
        MirStmt::Let { init, .. } => init.as_ref().is_some_and(expr_may_throw),
        MirStmt::LetInfer { init, .. } => expr_may_throw(init),
        MirStmt::Return(slot) => slot.as_ref().is_some_and(expr_may_throw),
        MirStmt::If {
            cond,
            then_block,
            else_block,
        } => {
            expr_may_throw(cond)
                || block_may_throw(then_block)
                || else_block.as_ref().is_some_and(block_may_throw)
        }
        MirStmt::Switch {
            disc,
            cases,
            default,
        } => {
            expr_may_throw(disc)
                || cases.iter().any(|case| block_may_throw(&case.body))
                || default.as_ref().is_some_and(block_may_throw)
        }
        MirStmt::Try {
            body,
            catch,
            finally,
            ..
        } => {
            block_may_throw(body)
                || catch.as_ref().is_some_and(block_may_throw)
                || finally.as_ref().is_some_and(block_may_throw)
        }
        _ => true,
    }
}

fn expr_may_throw(expr: &MirExpr) -> bool {
    !matches!(
        expr,
        MirExpr::Unit
            | MirExpr::Bool(_)
            | MirExpr::Int { .. }
            | MirExpr::Float { .. }
            | MirExpr::String { .. }
            | MirExpr::Null { .. }
            | MirExpr::Local(_)
    )
}

fn switch_case_flow(body: &MirBlock) -> Flow {
    let flow = block_flow(&body.stmts);
    Flow {
        completes: flow.completes || flow.breaks,
        breaks: false,
        continues: flow.continues,
    }
}

fn catch_reachable(body: &MirBlock) -> bool {
    block_may_throw(body)
}

fn stmt_flow(stmt: &MirStmt, false_locals: &HashSet<LocalId>) -> Flow {
    match stmt {
        MirStmt::Return(_) | MirStmt::ReturnResultErr { .. } | MirStmt::Throw { .. } => {
            Flow::RETURNS
        }
        MirStmt::Break => Flow::BREAKS,
        MirStmt::Continue => Flow::CONTINUES,
        MirStmt::If {
            then_block,
            else_block,
            ..
        } => {
            let then_flow = block_flow(&then_block.stmts);
            match else_block {
                Some(else_block) => then_flow.merge(block_flow(&else_block.stmts)),
                None => then_flow.merge(Flow::COMPLETES),
            }
        }
        MirStmt::Switch { cases, default, .. } => {
            let mut flow = match default {
                Some(default) => switch_case_flow(default),
                None => Flow::COMPLETES,
            };
            for case in cases {
                flow = flow.merge(switch_case_flow(&case.body));
            }
            flow
        }
        MirStmt::Try {
            body,
            catch,
            finally,
            ..
        } => {
            let body_flow = block_flow(&body.stmts);
            let mut flow = match catch {
                Some(catch) if catch_reachable(body) => body_flow.merge(block_flow(&catch.stmts)),
                _ => body_flow,
            };
            if let Some(finally) = finally {
                let finally_flow = block_flow(&finally.stmts);
                flow = if finally_flow.completes {
                    Flow {
                        completes: flow.completes,
                        breaks: flow.breaks || finally_flow.breaks,
                        continues: flow.continues || finally_flow.continues,
                    }
                } else {
                    finally_flow
                };
            }
            flow
        }
        MirStmt::While { cond, body } if is_provably_true(cond) => {
            let mut written = HashSet::new();
            collect_written_locals(body, &mut written);
            let effective: HashSet<LocalId> = false_locals
                .iter()
                .filter(|id| !written.contains(id))
                .copied()
                .collect();
            Flow {
                completes: block_breaks_loop(body, &effective),
                breaks: false,
                continues: false,
            }
        }
        MirStmt::While { .. }
        | MirStmt::DoWhile { .. }
        | MirStmt::ForOf { .. }
        | MirStmt::ForAwaitOf { .. }
        | MirStmt::ForIn { .. } => Flow {
            completes: true,
            breaks: false,
            continues: false,
        },
        _ => Flow::COMPLETES,
    }
}

const ABSENT_OPTIONAL_CODE: &str = "P0025";

const NULL_ONLY_ABSENT_MESSAGE: &str = "a function whose return type allows only `null` as the absent value completes \
     without returning a value, and JavaScript completes such a function with `undefined`; the AOT target stores `null` \
     and `undefined` as a single `Option::None`, so the absent `undefined` cannot be told apart from `null` at the call \
     site — declare the return type as `T | undefined`, or return a value on every path";

const NULL_ONLY_ASYNC_ABSENT_MESSAGE: &str = "an async function whose promise payload allows only `null` as the absent \
     value completes without returning a value; JavaScript resolves such a promise with `undefined`, and the AOT target \
     stores `null` and `undefined` as a single `Option::None`, so the resolved `undefined` cannot be told apart from \
     `null`; declare the promise payload as `T | undefined`, or return a value on every path";

pub(super) fn push_fallthrough_terminator(
    stmts: &mut Vec<TokenStream>,
    block: &MirBlock,
    ret_ty: TypeId,
    is_async: bool,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
) -> Result<(), BackendError> {
    let may_complete = mir_block_may_complete(block);
    let (through_result, promise_ok) = match emit_env.types.resolve(ret_ty) {
        Some(Type::Result { ok, .. }) => (
            true,
            as_promise_type(*ok, emit_env).map(|(_, promise_ok)| promise_ok),
        ),
        _ => (
            false,
            as_promise_type(ret_ty, emit_env).map(|(_, promise_ok)| promise_ok),
        ),
    };
    let async_unit_completion = is_async
        && promise_ok.is_some_and(|ok| matches!(emit_env.types.resolve(ok), Some(Type::Void)));
    let result_void = matches!(
        emit_env.types.resolve(ret_ty),
        Some(Type::Result { ok, .. })
            if matches!(emit_env.types.resolve(*ok), Some(Type::Void))
    );
    let absent_kinds = if promise_ok.is_none() {
        match emit_env.types.resolve(ret_ty) {
            Some(Type::Result { ok, .. }) => match emit_env.types.resolve(*ok) {
                Some(Type::Optional { nullish, .. }) => Some(*nullish),
                _ => None,
            },
            Some(Type::Optional { nullish, .. }) => Some(*nullish),
            _ => None,
        }
    } else {
        None
    };
    let promise_absent = promise_ok.and_then(|ok| match emit_env.types.resolve(ok) {
        Some(Type::Optional { nullish, .. }) => Some(*nullish),
        _ => None,
    });
    if async_unit_completion {
        let unit = quote!(ts_aot_runtime::__ts_aot_promise_resolve_value::<()>(()));
        if through_result {
            stmts.push(quote!(return Ok(#unit);));
        } else {
            stmts.push(quote!(return #unit;));
        }
    } else if result_void {
        stmts.push(quote!(return Ok(());));
    } else if let Some(nullish) = absent_kinds.filter(|_| may_complete) {
        if !nullish.undefined {
            return Err(BackendError::UnrepresentableAbsentValue {
                code: ABSENT_OPTIONAL_CODE,
                message: NULL_ONLY_ABSENT_MESSAGE,
            });
        }
        if through_result {
            stmts.push(quote!(return Ok(::core::option::Option::None);));
        } else {
            stmts.push(quote!(return ::core::option::Option::None;));
        }
    } else if let Some(nullish) = promise_absent.filter(|_| may_complete) {
        if !nullish.undefined {
            return Err(BackendError::UnrepresentableAbsentValue {
                code: ABSENT_OPTIONAL_CODE,
                message: NULL_ONLY_ASYNC_ABSENT_MESSAGE,
            });
        }
        let ok = promise_ok.ok_or_else(|| {
            BackendError::Internal(
                "an absent promise payload requires the promise's resolved type".to_string(),
            )
        })?;
        if type_requires_arena(ok, ctx, emit_env) {
            return Err(BackendError::NotImplemented(
                "promise-returning function: the resolved value borrows the arena, but the \
                 promise helpers require `T: Clone + 'static`; store an owned value (for example \
                 `Promise<i64>`) or convert the value before resolving the promise",
            ));
        }
        let ok_ty = emit_type_id_with_ctx(ok, emit_env, ctx);
        let resolved = quote!(ts_aot_runtime::__ts_aot_promise_resolve_value::<#ok_ty>(
            ::core::option::Option::None
        ));
        if through_result {
            stmts.push(quote!(return Ok(#resolved);));
        } else {
            stmts.push(quote!(return #resolved;));
        }
    } else if !matches!(emit_env.types.resolve(ret_ty), Some(Type::Void)) {
        stmts.push(quote!(unreachable!()));
    }
    Ok(())
}

fn stmt_contains_try(stmt: &MirStmt) -> bool {
    match stmt {
        MirStmt::Try { .. } => true,
        MirStmt::If {
            then_block,
            else_block,
            ..
        } => block_contains_try(then_block) || else_block.as_ref().is_some_and(block_contains_try),
        MirStmt::While { body, .. }
        | MirStmt::DoWhile { body, .. }
        | MirStmt::ForOf { body, .. }
        | MirStmt::ForAwaitOf { body, .. }
        | MirStmt::ForIn { body, .. } => block_contains_try(body),
        MirStmt::Switch { cases, default, .. } => {
            cases.iter().any(|case| block_contains_try(&case.body))
                || default.as_ref().is_some_and(block_contains_try)
        }
        _ => false,
    }
}

pub(super) fn collect_assigned_locals(
    stmts: &[ts_aot_ir_mir::MirStmt],
    types: &TypeTable,
    candidates: &std::collections::HashSet<LocalId>,
) -> std::collections::HashSet<LocalId> {
    super::super::ctx::collect_assigned_locals(stmts, types, candidates)
}

pub(super) fn emit_if_stmt(
    cond: &MirExpr,
    then_block: &MirBlock,
    else_block: Option<&MirBlock>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let cond = emit_expr(cond, ctx, emit_env, body_ctx)?;
    let then_stmts = emit_block_stmts(then_block, ctx, emit_env, body_ctx)?;
    if let Some(else_block) = else_block {
        let else_stmts = emit_block_stmts(else_block, ctx, emit_env, body_ctx)?;
        Ok(quote!(if #cond { #(#then_stmts)* } else { #(#else_stmts)* }))
    } else {
        Ok(quote!(if #cond { #(#then_stmts)* }))
    }
}

fn finalize_return_value(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let ret_ty = body_ctx.return_type_id();
    let (through_result, promise, scalar) = match emit_env.types.resolve(ret_ty) {
        Some(Type::Result { ok, .. }) => match as_promise_type(*ok, emit_env) {
            Some((promise_ty, promise_ok)) => (true, Some((promise_ty, promise_ok)), promise_ok),
            None => (true, None, *ok),
        },
        _ => match as_promise_type(ret_ty, emit_env) {
            Some((promise_ty, promise_ok)) => (false, Some((promise_ty, promise_ok)), promise_ok),
            None => (false, None, ret_ty),
        },
    };

    let (inner_expr, mut inner_tokens) = if through_result {
        if let MirExpr::ResultOk { value, .. } = expr {
            (
                value.as_ref(),
                emit_value_expr(value, ctx, emit_env, body_ctx)?,
            )
        } else if matches!(
            value_ty(expr, ctx, emit_env, body_ctx).and_then(|t| emit_env.types.resolve(t)),
            Some(Type::Result { .. })
        ) {
            return emit_value_expr(expr, ctx, emit_env, body_ctx);
        } else {
            (expr, emit_value_expr(expr, ctx, emit_env, body_ctx)?)
        }
    } else {
        (expr, emit_value_expr(expr, ctx, emit_env, body_ctx)?)
    };

    if is_dynamic_expr(inner_expr, body_ctx)
        && matches!(emit_env.types.resolve(scalar), Some(Type::String))
    {
        inner_tokens = quote!(#inner_tokens.to_js_string(__ctx));
    }

    let returns_existing_promise = promise.is_some_and(|(promise_ty, _)| {
        value_ty(inner_expr, ctx, emit_env, body_ctx) == Some(promise_ty)
    });
    if !returns_existing_promise {
        inner_tokens = numeric_coerce(inner_expr, inner_tokens, scalar, ctx, emit_env, body_ctx);
        inner_tokens = optional_coerce(
            inner_expr,
            inner_tokens,
            scalar,
            ctx,
            emit_env,
            body_ctx,
            false,
        )?;
    }

    if let Some((_, promise_ok)) = promise
        && !returns_existing_promise
    {
        if type_requires_arena(promise_ok, ctx, emit_env) {
            return Err(BackendError::NotImplemented(
                "promise-returning function: the resolved value borrows the arena, but the \
                 promise helpers require `T: Clone + 'static`; store an owned value (for example \
                 `Promise<i64>`) or convert the value before resolving the promise",
            ));
        }
        let ok_ty = emit_type_id_with_ctx(promise_ok, emit_env, ctx);
        inner_tokens =
            quote!(ts_aot_runtime::__ts_aot_promise_resolve_value::<#ok_ty>(#inner_tokens));
    }

    Ok(if through_result {
        quote!(Ok(#inner_tokens))
    } else {
        inner_tokens
    })
}

pub(super) fn emit_return_stmt(
    slot: Option<&MirExpr>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    if body_ctx.try_label().is_some() {
        let slot_ident = body_ctx
            .return_slot()
            .expect("emit_return_stmt inside try requires return_slot to be set by emit_try");
        let value_ts = if body_ctx.is_generator() {
            if let Some(expr) = slot {
                let expr = emit_value_expr(expr, ctx, emit_env, body_ctx)?;
                quote!(Some(#expr))
            } else {
                quote!(None)
            }
        } else if let Some(expr) = slot {
            finalize_return_value(expr, ctx, emit_env, body_ctx)?
        } else if body_ctx.async_plain_ok().is_some() {
            async_absent_return(ctx, emit_env, body_ctx)?
        } else {
            quote!(())
        };
        Ok(quote!(#slot_ident = Some(#value_ts); return __ReturnSignal::Break;))
    } else if body_ctx.is_generator() {
        let async_gen = body_ctx.is_async_generator();
        if let Some(expr) = slot {
            let expr = emit_value_expr(expr, ctx, emit_env, body_ctx)?;
            if async_gen {
                Ok(quote!(
                    return Some(ts_aot_runtime::AsyncGenYield::finished(Some(#expr)));
                ))
            } else {
                Ok(quote!(return Some(#expr);))
            }
        } else if async_gen {
            Ok(quote!(
                return Some(ts_aot_runtime::AsyncGenYield::finished(None));
            ))
        } else {
            Ok(quote!(return None;))
        }
    } else if let Some(expr) = slot {
        let value = finalize_return_value(expr, ctx, emit_env, body_ctx)?;
        Ok(quote!(return #value;))
    } else if body_ctx.async_plain_ok().is_some() {
        let absent = async_absent_return(ctx, emit_env, body_ctx)?;
        Ok(quote!(return #absent;))
    } else {
        Ok(quote!(return;))
    }
}

fn async_absent_return(
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let ok = body_ctx.async_plain_ok().ok_or_else(|| {
        BackendError::Internal(
            "async absent return requires async_plain_ok (BodyCtx invariant violation)".to_string(),
        )
    })?;
    let value = match emit_env.types.resolve(ok) {
        Some(
            Type::Void
            | Type::Null
            | Type::Error
            | Type::Union { .. }
            | Type::Intersection { .. }
            | Type::Tuple { .. },
        ) => quote!(()),
        Some(Type::Optional { .. }) => quote!(::core::option::Option::None),
        _ => {
            return Err(BackendError::NotImplemented(
                "a bare `return;` in an async function resolves `undefined`, but the declared \
                 promise payload cannot hold `undefined`; declare the payload as `T | undefined` \
                 or `void`",
            ));
        }
    };
    if type_requires_arena(ok, ctx, emit_env) {
        return Err(BackendError::NotImplemented(
            "promise-returning function: the resolved value borrows the arena, but the promise \
             helpers require `T: Clone + 'static`; store an owned value (for example \
             `Promise<i64>`) or convert the value before resolving the promise",
        ));
    }
    let ok_ty = emit_type_id_with_ctx(ok, emit_env, ctx);
    let resolved = quote!(ts_aot_runtime::__ts_aot_promise_resolve_value::<#ok_ty>(#value));
    Ok(
        if matches!(
            emit_env.types.resolve(body_ctx.return_type_id()),
            Some(Type::Result { .. })
        ) {
            quote!(Ok(#resolved))
        } else {
            resolved
        },
    )
}

pub(super) fn emit_throw_payload(
    error: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let error_tokens = emit_expr(error, ctx, emit_env, body_ctx)?;
    let Some(ty) = value_ty(error, ctx, emit_env, body_ctx) else {
        return Ok(error_tokens);
    };
    if !type_requires_arena(ty, ctx, emit_env) {
        return Ok(error_tokens);
    }
    match emit_env.types.resolve(ty) {
        Some(Type::String) => Ok(quote!(ts_aot_runtime::CaughtValue::from(#error_tokens))),
        _ => Err(BackendError::NotImplemented(
            "throw: this value borrows the arena and cannot cross the `'static` panic boundary \
             of `try`/`catch`; only a string or a primitive value can be thrown from inside a \
             `try`",
        )),
    }
}
