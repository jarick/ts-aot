use self::helpers::loop_label;
use self::runtime_call::collections::emit_weakmap_liveness_binding;
use self::self_env::emit_env_prelude;
use self::stmt::emit_block_stmts;
use self::stmt_flow::{
    block_contains_try, mir_block_has_value_return, mir_block_terminates,
    push_fallthrough_terminator,
};
use super::ctx::{BodyCtx, EmitCtx, EmitEnv};
use crate::error::BackendError;
use proc_macro2::{TokenStream, TokenTree};
use quote::{format_ident, quote};
use ts_aot_core::Type;
use ts_aot_ir_mir::{FunctionKind, MirFunctionDecl};

mod binary;
mod call;
mod coerce;
mod equality;
mod equality_optional;
mod expr;
mod expr_ops;
mod globals;
mod helpers;
mod place;
mod runtime_call;
mod self_env;
mod stmt;
mod stmt_assign;
mod stmt_flow;
mod struct_literal;
mod switch;
mod taint;
mod taint_scan;
mod try_stmt;

pub(super) use self::coerce::emit_float;
pub(super) use self::equality::is_nullish_literal;
pub(super) use self::globals::owned_array_ty;
pub(super) use self::globals::struct_global_default_tokens;
pub(super) use self::struct_literal::coerce_static_init;
pub(super) use self::taint::self_capture_may_escape;

fn with_loop_body<F>(
    body_ctx: &BodyCtx,
    prefix: &str,
    emit_body: F,
) -> Result<(TokenStream, Vec<TokenStream>), BackendError>
where
    F: FnOnce() -> Result<Vec<TokenStream>, BackendError>,
{
    let ident = format_ident!("__{}_{}", prefix, body_ctx.alloc_block_id());
    let stmts = body_ctx.with_loop_labels(Some(ident.clone()), emit_body)?;
    Ok((loop_label(&ident), stmts))
}

pub(crate) fn emit_body(
    f: &MirFunctionDecl,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    if !body_ctx.is_generator()
        && matches!(emit_env.types.resolve(f.ret), Some(Type::Error))
        && mir_block_has_value_return(&f.body.block)
    {
        return Err(BackendError::NotImplemented(
            "a function returns a value but its return type could not be determined; \
             add an explicit return type annotation",
        ));
    }
    if let Some(self_param) = body_ctx.self_param()
        && body_ctx.captures_receiver()
        && self_capture_may_escape(&f.body.block, self_param, emit_env, body_ctx)
    {
        return Err(BackendError::EscapingThisCapture {
            code: "E0513",
            message: "an arrow function that captures `this` escapes its method here, so the \
                 capture would outlive the method frame while still sharing the receiver's field \
                 cells; call the arrow inside the method, or pass the values it needs in as \
                 parameters/arguments",
        });
    }
    let mut stmts = emit_block_stmts(&f.body.block, ctx, emit_env, body_ctx)?;
    if block_contains_try(&f.body.block) {
        stmts.insert(0, return_signal_enum());
    }
    if let Some(prelude) = emit_env_prelude(body_ctx, emit_env, ctx) {
        stmts.insert(0, prelude);
    }
    if body_ctx.has_weakmap_liveness() {
        let cache = body_ctx.weakmap_liveness_per_key.borrow();
        let mut prelude: Vec<TokenStream> =
            cache.values().map(emit_weakmap_liveness_binding).collect();
        prelude.append(&mut stmts);
        stmts = prelude;
    }
    if !body_ctx.is_generator() && !mir_block_terminates(&f.body.block) {
        push_fallthrough_terminator(
            &mut stmts,
            &f.body.block,
            f.ret,
            f.effects.is_async,
            ctx,
            emit_env,
        )?;
    }
    if body_ctx.is_generator() {
        let co = body_ctx.gen_co().ok_or_else(|| {
            BackendError::Internal(
                "is_generator() returned true but gen_co identifier is unset (BodyCtx invariant violation)"
                    .to_string(),
            )
        })?;
        if helpers::type_requires_arena(body_ctx.return_type_id(), ctx, emit_env) {
            return Err(BackendError::NonStaticGeneratorBody {
                code: "E0515",
                message: "this generator's item type borrows from the per-call arena context: the \
                     item type is emitted as an arena-backed Rust type, and \
                     `__ts_aot_generator_new` requires its producer future to be `'static`, so the \
                     producer future can never satisfy the bound. Yield a lifetime-free value \
                     (`number`, `boolean`, `undefined`, `void`, or a union of those), or compute \
                     the arena-backed value outside the generator and yield an owned value instead",
            });
        }
        if generator_captures_borrowed_context(f, &stmts, ctx, emit_env, body_ctx) {
            return Err(BackendError::NonStaticGeneratorBody {
                code: "E0515",
                message: "this generator body captures a value that borrows from the per-call \
                     arena context: it calls a function, builds an arena-backed value, or reads a \
                     parameter whose type carries a lifetime, and `__ts_aot_generator_new` \
                     requires its producer future to be `'static`; the capture does not outlive \
                     the call, so no valid Rust exists for this generator. Compute the value \
                     outside the generator (before `next()` or the `for...of` loop) and yield a \
                     lifetime-free local instead",
            });
        }
        if body_ctx.is_async_generator() {
            Ok(quote!({
                ts_aot_runtime::__ts_aot_async_generator_new(|#co| async move { #(#stmts)* })
            }))
        } else {
            Ok(quote!({
                ts_aot_runtime::__ts_aot_generator_new(|#co| async move { #(#stmts)* })
            }))
        }
    } else {
        Ok(quote!({ #(#stmts)* }))
    }
}

fn generator_captures_borrowed_context(
    f: &MirFunctionDecl,
    stmts: &[TokenStream],
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> bool {
    if tokens_reference_arena_context(stmts) {
        return true;
    }
    for param in &f.params {
        if helpers::type_requires_arena(param.ty, ctx, emit_env)
            && tokens_reference_ident(stmts, &body_ctx.local_ident(param.id).to_string())
        {
            return true;
        }
    }
    if let FunctionKind::GeneratorMethod { owner, .. } = f.kind
        && ctx.struct_needs_lifetime(owner)
        && tokens_reference_ident(stmts, "self")
    {
        return true;
    }
    false
}

fn tokens_reference_arena_context(stmts: &[TokenStream]) -> bool {
    stmts.iter().any(token_stream_reference_arena_context)
}

fn token_stream_reference_arena_context(tokens: &TokenStream) -> bool {
    tokens.clone().into_iter().any(|tree| match tree {
        TokenTree::Ident(ident) => ident == "__ctx",
        TokenTree::Group(group) => token_stream_reference_arena_context(&group.stream()),
        TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

fn tokens_reference_ident(stmts: &[TokenStream], name: &str) -> bool {
    stmts
        .iter()
        .any(|stmt| token_stream_reference_ident(stmt, name))
}

fn token_stream_reference_ident(tokens: &TokenStream, name: &str) -> bool {
    let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let mut after_path_separator = false;
    for (index, tree) in trees.iter().enumerate() {
        match tree {
            TokenTree::Ident(ident) => {
                let names_a_field = trees.get(index + 1).is_some_and(
                    |next| matches!(next, TokenTree::Punct(punct) if punct.as_char() == ':'),
                );
                if !after_path_separator && !names_a_field && ident == name {
                    return true;
                }
                after_path_separator = false;
            }
            TokenTree::Punct(punct) => {
                after_path_separator = matches!(punct.as_char(), '.' | ':');
            }
            TokenTree::Group(group) => {
                if token_stream_reference_ident(&group.stream(), name) {
                    return true;
                }
                after_path_separator = false;
            }
            TokenTree::Literal(_) => after_path_separator = false,
        }
    }
    false
}

fn return_signal_enum() -> TokenStream {
    quote!(
        enum __ReturnSignal {
            Continue,
            Break,
            LoopBreak,
            LoopContinue,
        }
    )
}
