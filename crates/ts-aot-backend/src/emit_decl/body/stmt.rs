use super::super::ctx::{
    BodyCtx, EmitCtx, EmitEnv, RuntimeCallSpec, SharedStorage, shared_reset_tokens,
    shared_write_tokens,
};
use super::super::types::emit_type_id_with_ctx;
use super::coerce::{
    array_copy_tokens, dynamic_string_coerce, emit_owned_value, numeric_coerce, optional_coerce,
};
use super::expr::emit_expr;
use super::globals::check_fn_value_init;
use super::helpers::{is_dynamic_expr, loop_label, value_ty};
use super::runtime_call::collections::emit_weakmap_liveness_reset;
use super::runtime_call::emit_runtime_call;
use super::stmt_assign::{emit_assign_stmt, shared_write_capture};
use super::stmt_flow::{emit_if_stmt, emit_return_stmt, emit_throw_payload};
use super::switch::emit_switch;
use super::try_stmt::{await_helper_path, emit_try};
use super::with_loop_body;
use crate::error::BackendError;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use ts_aot_core::{FieldId, FunctionId, Type, TypeId};
use ts_aot_ir_mir::{FunctionKind, MirBlock, MirDecl, MirExpr, MirPlace, MirStmt};

pub(super) fn emit_block_stmts(
    block: &MirBlock,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<Vec<TokenStream>, BackendError> {
    block
        .stmts
        .iter()
        .map(|stmt| emit_stmt(stmt, ctx, emit_env, body_ctx))
        .collect()
}

pub(super) fn let_init_tokens(
    init: &MirExpr,
    target_ty: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    check_fn_value_init(init, target_ty, ctx)?;
    if let Some(tokens) =
        super::coerce::optional_index_read_tokens(init, target_ty, ctx, emit_env, body_ctx)?
    {
        return Ok(tokens);
    }
    let init_tokens = emit_owned_value(init, ctx, emit_env, body_ctx)?;
    let init_tokens = dynamic_string_coerce(init, init_tokens, target_ty, emit_env, body_ctx);
    let init_tokens =
        optional_coerce(init, init_tokens, target_ty, ctx, emit_env, body_ctx, false)?;
    Ok(numeric_coerce(
        init,
        init_tokens,
        target_ty,
        ctx,
        emit_env,
        body_ctx,
    ))
}

fn emit_runtime_stmt(
    spec: &RuntimeCallSpec<'_>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let call = emit_runtime_call(
        spec.op,
        spec.args,
        spec.ty,
        spec.target_ty,
        ctx,
        emit_env,
        body_ctx,
    )?;
    if let Some(dest) = spec.dest {
        let dest = body_ctx.local_ident(dest);
        let ty = emit_type_id_with_ctx(spec.ty, emit_env, ctx);
        let mutability = quote!();
        Ok(quote!(let #mutability #dest: #ty = #call;))
    } else {
        Ok(quote!(#call;))
    }
}

fn emit_do_while(
    body: &MirBlock,
    cond: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let id = body_ctx.alloc_block_id();
    let continue_ident = format_ident!("__do_while_continue_{id}");
    let break_ident = format_ident!("__do_while_break_{id}");
    let prev_continue = body_ctx.continue_label();
    let prev_break = body_ctx.break_label();
    body_ctx.set_continue_label(Some(continue_ident.clone()));
    body_ctx.set_break_label(Some(break_ident.clone()));
    body_ctx.enter_loop();
    let body_stmts = emit_block_stmts(body, ctx, emit_env, body_ctx);
    body_ctx.exit_loop();
    body_ctx.set_continue_label(prev_continue);
    body_ctx.set_break_label(prev_break);
    let body_stmts = body_stmts?;
    let cond = emit_expr(cond, ctx, emit_env, body_ctx)?;
    let continue_lt = loop_label(&continue_ident);
    let break_lt = loop_label(&break_ident);
    Ok(quote!(
        #break_lt: loop {
            #continue_lt: {
                #(#body_stmts)*
            }
            if !(#cond) { break #break_lt; }
        }
    ))
}

pub(super) fn emit_stmt(
    stmt: &MirStmt,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let EmitEnv { types, .. } = emit_env;
    match stmt {
        MirStmt::Let {
            local,
            ty,
            init,
            mutable,
        } => {
            if let Some(acc) = body_ctx.shared_access_for_local(*local) {
                let Some(init) = init else {
                    return Ok(shared_reset_tokens(&acc));
                };
                return shared_write_capture(init, Some(*ty), &acc, ctx, emit_env, body_ctx);
            }
            let name = body_ctx.local_ident(*local);
            let target_ty = *ty;
            let dynamic_copy = init.as_ref().is_some_and(|init| {
                is_dynamic_expr(init, body_ctx)
                    && matches!(emit_env.types.resolve(target_ty), Some(Type::Error))
            });
            let ty = if dynamic_copy {
                quote!(ts_aot_runtime::CaughtValue)
            } else {
                emit_type_id_with_ctx(target_ty, emit_env, ctx)
            };
            let mutability = if *mutable || body_ctx.local_mut(*local) {
                quote!(mut)
            } else {
                quote!()
            };
            if let Some(init) = init {
                let init_tokens = let_init_tokens(init, target_ty, ctx, emit_env, body_ctx)?;
                Ok(quote!(let #mutability #name: #ty = #init_tokens;))
            } else if matches!(
                emit_env.types.resolve(target_ty),
                Some(Type::Optional { .. })
            ) {
                Ok(quote!(let #mutability #name: #ty = ::core::option::Option::None;))
            } else {
                Ok(quote!(let #mutability #name: #ty;))
            }
        }
        MirStmt::LetInfer { local, init } => {
            let name = body_ctx.local_ident(*local);
            let init_tokens = emit_owned_value(init, ctx, emit_env, body_ctx)?;
            Ok(quote!(let #name = #init_tokens;))
        }
        MirStmt::Assign { .. } => emit_assign_stmt(stmt, ctx, emit_env, body_ctx),
        MirStmt::Expr(expr) => {
            if matches!(expr, MirExpr::Local(_)) && !body_ctx.in_tla_main() {
                return Ok(quote!());
            }
            let expr = emit_expr(expr, ctx, emit_env, body_ctx)?;
            Ok(quote!(#expr;))
        }
        MirStmt::Return(slot) => emit_return_stmt(slot.as_ref(), ctx, emit_env, body_ctx),
        MirStmt::ReturnResultErr { error, err_ty }
        | MirStmt::Throw {
            error,
            error_ty: err_ty,
        } => {
            let propagates = !matches!(
                emit_env.types.resolve(body_ctx.return_type_id()),
                Some(resolved) if !matches!(resolved, Type::Result { .. })
            );
            if body_ctx.is_async_generator() && !body_ctx.in_try() {
                let payload = emit_throw_payload(error, ctx, emit_env, body_ctx)?;
                Ok(quote!(ts_aot_runtime::__ts_aot_async_generator_throw(#payload);))
            } else if body_ctx.in_try() || body_ctx.is_generator() || !propagates {
                let payload = emit_throw_payload(error, ctx, emit_env, body_ctx)?;
                Ok(quote!(ts_aot_runtime::__ts_aot_throw(#payload);))
            } else {
                let tokens = emit_expr(error, ctx, emit_env, body_ctx)?;
                let ty = *err_ty;
                let tokens = dynamic_string_coerce(error, tokens, ty, emit_env, body_ctx);
                let tokens = optional_coerce(error, tokens, ty, ctx, emit_env, body_ctx, false)?;
                let tokens = numeric_coerce(error, tokens, ty, ctx, emit_env, body_ctx);
                Ok(quote!(return Err(#tokens);))
            }
        }
        MirStmt::If {
            cond,
            then_block,
            else_block,
        } => emit_if_stmt(
            cond,
            then_block,
            else_block.as_ref(),
            ctx,
            emit_env,
            body_ctx,
        ),
        MirStmt::While { cond, body } => {
            let cond = emit_expr(cond, ctx, emit_env, body_ctx)?;
            let (loop_label_lt, body_stmts) = with_loop_body(body_ctx, "while", || {
                emit_block_stmts(body, ctx, emit_env, body_ctx)
            })?;
            Ok(quote!(#loop_label_lt: while #cond { #(#body_stmts)* }))
        }
        this @ (MirStmt::ForOf {
            item,
            iterable,
            iter_ty,
            body,
        }
        | MirStmt::ForAwaitOf {
            item,
            iterable,
            iter_ty,
            body,
        }) => {
            let is_for_await = matches!(this, MirStmt::ForAwaitOf { .. });
            let iter_local = match iterable {
                MirExpr::Local(id) => Some(*id),
                _ => None,
            };
            let item_id = *item;
            let item_ident = body_ctx.local_ident(item_id);
            let item = if body_ctx.local_mut(item_id) {
                quote!(mut #item_ident)
            } else {
                quote!(#item_ident)
            };
            let iterable_value_ty = value_ty(iterable, ctx, emit_env, body_ctx);
            let absent_iterable = iterand_display(iterable, ctx, emit_env, body_ctx);
            let absent_message = absent_iterable.map_or_else(
                || "TypeError: undefined is not iterable".to_owned(),
                |iterand| {
                    if iterand.nullish {
                        format!(
                            "TypeError: {} is not iterable (cannot read property \
                             Symbol(Symbol.iterator))",
                            iterand.text
                        )
                    } else if iterand.call {
                        format!(
                            "TypeError: {} is not a function or its return value is not iterable",
                            iterand.text
                        )
                    } else {
                        format!("TypeError: {} is not iterable", iterand.text)
                    }
                },
            );
            let iterable = emit_expr(iterable, ctx, emit_env, body_ctx)?;
            let (loop_label_lt, mut body_stmts) = with_loop_body(body_ctx, "for_of", || {
                emit_block_stmts(body, ctx, emit_env, body_ctx)
            })?;
            if let Some(acc) = body_ctx.shared_access_for_local(item_id) {
                body_stmts.insert(0, shared_write_tokens(&acc, &quote!(#item_ident)));
            }
            let liveness_reset =
                emit_weakmap_liveness_reset(&MirPlace::Local { id: item_id }, body_ctx);
            if !liveness_reset.is_empty() {
                body_stmts.insert(0, liveness_reset);
            }
            if is_for_await
                && matches!(
                    types.resolve(*iter_ty),
                    Some(ts_aot_core::Type::Generator { is_async: true, .. })
                )
            {
                let await_path = await_helper_path(body_ctx);
                let (owner_init, advance) = if let Some(id) = iter_local {
                    if let Some(acc) = body_ctx.shared_access_for_local(id)
                        && acc.storage == SharedStorage::RefCell
                    {
                        let env = &acc.env_ident;
                        let field = &acc.field;
                        (
                            quote!(),
                            quote! {{
                                let mut __for_await_guard = #env.#field.borrow_mut();
                                let __for_await_iter = __for_await_guard.as_mut().unwrap();
                                #await_path(&__for_await_iter.next())
                            }},
                        )
                    } else {
                        (
                            quote!(),
                            quote! {{
                                let __for_await_iter = &mut #iterable;
                                #await_path(&__for_await_iter.next())
                            }},
                        )
                    }
                } else {
                    (
                        quote!(let mut __for_await_owner = #iterable;),
                        quote! {{
                            let __for_await_iter = &mut __for_await_owner;
                            #await_path(&__for_await_iter.next())
                        }},
                    )
                };
                return Ok(quote!({
                    #owner_init
                    #loop_label_lt: loop {
                        let __for_await_yield = #advance;
                        if __for_await_yield.done {
                            break;
                        }
                        let #item = match __for_await_yield.value {
                            Some(__for_await_value) => __for_await_value,
                            None => break,
                        };
                        #(#body_stmts)*
                    }
                }));
            }
            let needs_mut_ref = matches!(
                types.resolve(*iter_ty),
                Some(ts_aot_core::Type::Generator { .. })
            );
            let for_of_array = iterable_value_ty
                .and_then(|ty| match types.resolve(ty) {
                    Some(ts_aot_core::Type::Array { element }) => Some((*element, false)),
                    Some(ts_aot_core::Type::Optional { inner, .. }) => {
                        match types.resolve(*inner) {
                            Some(ts_aot_core::Type::Array { element }) => Some((*element, true)),
                            _ => None,
                        }
                    }
                    _ => None,
                })
                .or_else(|| match types.resolve(*iter_ty) {
                    Some(ts_aot_core::Type::Array { element }) => Some((*element, false)),
                    Some(ts_aot_core::Type::Optional { inner, .. }) => {
                        match types.resolve(*inner) {
                            Some(ts_aot_core::Type::Array { element }) => Some((*element, true)),
                            _ => None,
                        }
                    }
                    _ => None,
                });
            if needs_mut_ref {
                Ok(quote!(#loop_label_lt: for #item in &mut (#iterable) { #(#body_stmts)* }))
            } else if let Some((element, optional)) = for_of_array {
                ctx.mark_runtime_used();
                let element_ty = emit_type_id_with_ctx(element, emit_env, ctx);
                let owner_ident = body_ctx.alloc_hoist_ident("__ts_for_of_owner");
                let index_ident = body_ctx.alloc_hoist_ident("__ts_for_of_index");
                let read = quote!(ts_aot_runtime::__ts_aot_array_read::<#element_ty>(
                    &#owner_ident,
                    #index_ident as i64
                ));
                let read = array_copy_tokens(element, read, types);
                let loop_tokens = quote!({
                    let mut #index_ident: usize = 0;
                    #loop_label_lt: loop {
                        if #index_ident >= #owner_ident.contents().len() {
                            break;
                        }
                        let #item = #read;
                        #index_ident += 1;
                        #(#body_stmts)*
                    }
                });
                if optional {
                    let scrutinee_ident = body_ctx.alloc_hoist_ident("__ts_for_of_optional");
                    Ok(quote!({
                        let #scrutinee_ident = #iterable;
                        match #scrutinee_ident {
                            Some(#owner_ident) => #loop_tokens
                            None => ts_aot_runtime::__ts_aot_throw(#absent_message.to_owned())
                        }
                    }))
                } else {
                    Ok(quote!({
                        let #owner_ident = #iterable;
                        #loop_tokens
                    }))
                }
            } else {
                Ok(quote!(#loop_label_lt: for #item in #iterable { #(#body_stmts)* }))
            }
        }
        MirStmt::ForIn { key, object, body } => {
            let key_ident = body_ctx.local_ident(*key);
            let key_binding = if body_ctx.local_mut(*key) {
                quote!(mut #key_ident)
            } else {
                quote!(#key_ident)
            };
            let object_ty = value_ty(object, ctx, emit_env, body_ctx)
                .and_then(|ty| types.resolve(ty))
                .cloned();
            let optional_inner = match &object_ty {
                Some(Type::Optional { inner, .. }) => types.resolve(*inner).cloned(),
                _ => None,
            };
            let concrete = optional_inner.clone().or_else(|| object_ty.clone());
            let object = emit_expr(object, ctx, emit_env, body_ctx)?;
            let (loop_label_lt, mut body_stmts) = with_loop_body(body_ctx, "for_in", || {
                emit_block_stmts(body, ctx, emit_env, body_ctx)
            })?;
            if let Some(acc) = body_ctx.shared_access_for_local(*key) {
                body_stmts.insert(0, shared_write_tokens(&acc, &quote!(#key_ident)));
            }
            let owner_ident = body_ctx.alloc_hoist_ident("__ts_for_in_owner");
            let index_ident = body_ctx.alloc_hoist_ident("__ts_for_in_index");
            let len_ident = body_ctx.alloc_hoist_ident("__ts_for_in_len");
            let key_value = quote!(ts_aot_runtime::JsString::Valid(
                __ctx.arena.alloc_str(&#index_ident.to_string())
            ));
            let indexed_loop = |length: &TokenStream, shrink_guard: bool| {
                let guard = shrink_guard.then(|| {
                    quote! {
                        if #index_ident >= #owner_ident.contents().len() {
                            break;
                        }
                    }
                });
                quote! {
                    let #len_ident = #length;
                    #loop_label_lt: for #index_ident in 0..#len_ident {
                        #guard
                        let #key_binding = #key_value;
                        #(#body_stmts)*
                    }
                }
            };
            let loop_tokens = match concrete {
                Some(Type::Array { .. }) => {
                    let inner = indexed_loop(&quote!(#owner_ident.contents().len()), true);
                    if optional_inner.is_some() {
                        quote!(match #object {
                            Some(#owner_ident) => { #inner }
                            None => {}
                        })
                    } else {
                        quote!({
                            let #owner_ident = #object;
                            #inner
                        })
                    }
                }
                Some(Type::String) => {
                    let inner = indexed_loop(&quote!(#owner_ident.len_code_units()), false);
                    if optional_inner.is_some() {
                        quote!(match #object {
                            Some(#owner_ident) => { #inner }
                            None => {}
                        })
                    } else {
                        quote!({
                            let #owner_ident = #object;
                            #inner
                        })
                    }
                }
                Some(Type::Struct { id }) if ctx.struct_field_names(id).is_some() => {
                    let field_names = ctx
                        .struct_field_names(id)
                        .expect("guarded by the match arm condition");
                    let keys: Vec<TokenStream> = field_names
                        .iter()
                        .map(|name| {
                            let name = name.as_str();
                            quote!(ts_aot_runtime::JsString::Valid(#name))
                        })
                        .collect();
                    let iterable = if keys.is_empty() {
                        quote!(::std::iter::empty::<ts_aot_runtime::JsString<'static>>())
                    } else {
                        quote!([#(#keys),*].into_iter())
                    };
                    let inner = quote!(#loop_label_lt: for #key_binding in #iterable {
                        #(#body_stmts)*
                    });
                    if optional_inner.is_some() {
                        quote!(match #object {
                            Some(_) => { #inner }
                            None => {}
                        })
                    } else {
                        quote!({
                            let _ = #object;
                            #inner
                        })
                    }
                }
                _ if optional_inner.is_some() => {
                    return Err(BackendError::NotImplemented(
                        "for...in over an optional value whose present type is neither an array, a \
                         string, nor a struct cannot be emitted: iterating the `Option` directly \
                         would enumerate the `Option`, not the value it holds",
                    ));
                }
                _ => quote!(#loop_label_lt: for #key_binding in #object { #(#body_stmts)* }),
            };
            Ok(loop_tokens)
        }
        MirStmt::Break => {
            if body_ctx.break_escapes_try() {
                Ok(quote!(return __ReturnSignal::LoopBreak;))
            } else if let Some(label) = body_ctx.break_label() {
                let label_lt = loop_label(&label);
                Ok(quote!(break #label_lt;))
            } else {
                Ok(quote!(break;))
            }
        }
        MirStmt::Continue => {
            if body_ctx.continue_escapes_try() {
                Ok(quote!(return __ReturnSignal::LoopContinue;))
            } else if let Some(label) = body_ctx.continue_label() {
                let label_lt = loop_label(&label);
                Ok(quote!(break #label_lt;))
            } else if let Some(target) = body_ctx.continue_target() {
                let target_lt = loop_label(&target);
                Ok(quote!(continue #target_lt;))
            } else {
                Ok(quote!(continue;))
            }
        }
        MirStmt::Runtime {
            op,
            args,
            dest,
            ty,
            target_ty,
        } => {
            let spec = RuntimeCallSpec {
                op: *op,
                args,
                dest: *dest,
                ty: *ty,
                target_ty: *target_ty,
            };
            emit_runtime_stmt(&spec, ctx, emit_env, body_ctx)
        }
        MirStmt::DoWhile { body, cond } => emit_do_while(body, cond, ctx, emit_env, body_ctx),
        MirStmt::Switch {
            disc,
            cases,
            default,
        } => emit_switch(disc, cases, default.as_ref(), ctx, emit_env, body_ctx),
        MirStmt::Try {
            body,
            catch_param,
            catch,
            finally,
        } => emit_try(
            body,
            *catch_param,
            catch.as_ref(),
            finally.as_ref(),
            ctx,
            emit_env,
            body_ctx,
        ),
    }
}

struct IterandText {
    text: String,
    call: bool,
    nullish: bool,
}

fn iterand_display(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<IterandText> {
    iterand_display_at(expr, ctx, emit_env, body_ctx, 0)
}

fn iterand_display_at(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    depth: u32,
) -> Option<IterandText> {
    if depth > 8 {
        return None;
    }
    match expr {
        MirExpr::Local(id) => {
            if let Some(text) = body_ctx.local_display_name(*id) {
                return Some(IterandText {
                    text,
                    call: false,
                    nullish: false,
                });
            }
            let init = body_ctx.local_display_init(*id)?;
            iterand_display_at(init, ctx, emit_env, body_ctx, depth + 1)
        }
        MirExpr::Global(name) => Some(IterandText {
            text: name.to_string(),
            call: false,
            nullish: false,
        }),
        MirExpr::Field { base, field, .. } => {
            let owner = iterand_display_at(base, ctx, emit_env, body_ctx, depth + 1)?;
            if owner.nullish {
                return Some(owner);
            }
            let name = field_source_name(base, *field, ctx, emit_env, body_ctx)?;
            Some(IterandText {
                text: format!("{}.{name}", owner.text),
                call: false,
                nullish: false,
            })
        }
        MirExpr::Index { base, index, .. } => {
            let owner = iterand_display_at(base, ctx, emit_env, body_ctx, depth + 1)?;
            if owner.nullish {
                return Some(owner);
            }
            let text = if let Some(key) = index_string_key(index, body_ctx, 0) {
                format!("{}.{key}", owner.text)
            } else {
                let subscript = index_subscript_text(index, ctx, emit_env, body_ctx, 0)?;
                format!("{}[{}]", owner.text, subscript)
            };
            Some(IterandText {
                text,
                call: false,
                nullish: false,
            })
        }
        MirExpr::Call { callee, args, .. } => {
            let (name, kind) = function_name_and_kind(*callee, emit_env)?;
            if matches!(
                kind,
                FunctionKind::Method { .. } | FunctionKind::GeneratorMethod { .. }
            ) && let Some(receiver) = args.first()
                && let Some(receiver) =
                    receiver_display_at(receiver, ctx, emit_env, body_ctx, depth + 1)
            {
                return Some(IterandText {
                    text: format!("{}.{}", receiver.text, source_leaf_name(&name)),
                    call: true,
                    nullish: false,
                });
            }
            Some(IterandText {
                text: source_path_name(&name),
                call: true,
                nullish: false,
            })
        }
        MirExpr::IndirectCall { callee, .. } => {
            let callee = iterand_display(callee, ctx, emit_env, body_ctx)?;
            Some(IterandText {
                text: callee.text,
                call: true,
                nullish: false,
            })
        }
        MirExpr::Cast { expr, .. } | MirExpr::UnwrapOptional { expr, .. } => {
            iterand_display_at(expr, ctx, emit_env, body_ctx, depth + 1)
        }
        MirExpr::OptionalChain { base, .. } => {
            let base_ty = base
                .ty()
                .or_else(|| value_ty(base, ctx, emit_env, body_ctx));
            if base_ty.is_some_and(|ty| call_value_is_nullish(ty, emit_env)) {
                return Some(nullish_iterand());
            }
            let inner = iterand_display_at(base, ctx, emit_env, body_ctx, depth + 1)?;
            Some(IterandText {
                nullish: inner.nullish,
                ..inner
            })
        }
        _ => None,
    }
}

fn index_string_key(expr: &MirExpr, body_ctx: &BodyCtx, depth: u32) -> Option<String> {
    if depth > 8 {
        return None;
    }
    match expr {
        MirExpr::String { id, .. } => Some(id.to_string()),
        MirExpr::Local(id) => {
            if body_ctx.local_display_name(*id).is_some() {
                return None;
            }
            index_string_key(body_ctx.local_display_init(*id)?, body_ctx, depth + 1)
        }
        _ => None,
    }
}

fn index_subscript_text(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    depth: u32,
) -> Option<String> {
    if depth > 8 {
        return None;
    }
    match expr {
        MirExpr::Int { value, .. } => Some(value.to_string()),
        MirExpr::Global(name) => Some(name.to_string()),
        MirExpr::Local(id) => {
            if let Some(name) = body_ctx.local_display_name(*id) {
                return Some(name);
            }
            index_subscript_text(
                body_ctx.local_display_init(*id)?,
                ctx,
                emit_env,
                body_ctx,
                depth + 1,
            )
        }
        other => iterand_display_at(other, ctx, emit_env, body_ctx, depth + 1).map(|t| t.text),
    }
}

fn nullish_iterand() -> IterandText {
    IterandText {
        text: "undefined".to_owned(),
        call: false,
        nullish: true,
    }
}

fn call_value_is_nullish(ty: TypeId, emit_env: &EmitEnv) -> bool {
    matches!(emit_env.types.resolve(ty), Some(Type::Optional { .. }))
}

fn function_name_and_kind(id: FunctionId, emit_env: &EmitEnv) -> Option<(String, FunctionKind)> {
    for decl in &emit_env.program.declarations {
        match decl {
            MirDecl::Function(function) if function.id == id => {
                return Some((function.name.to_string(), function.kind));
            }
            MirDecl::Struct(declaration) => {
                if let Some(method) = declaration.methods.iter().find(|method| method.id == id) {
                    return Some((method.name.to_string(), method.kind));
                }
            }
            _ => {}
        }
    }
    None
}

fn source_leaf_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

fn source_path_name(name: &str) -> String {
    name.replace("::", ".")
}

fn receiver_display_at(
    receiver: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    depth: u32,
) -> Option<IterandText> {
    let mut current = receiver;
    loop {
        let display = iterand_display_at(current, ctx, emit_env, body_ctx, depth)?;
        if !display.nullish {
            return Some(display);
        }
        match current {
            MirExpr::OptionalChain { base, .. } => current = base,
            _ => return Some(display),
        }
    }
}

fn field_source_name(
    base: &MirExpr,
    field: FieldId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<String> {
    let base_ty = value_ty(base, ctx, emit_env, body_ctx)?;
    let struct_id = match emit_env.types.resolve(base_ty) {
        Some(Type::Optional { inner, .. }) => emit_env.types.struct_id(*inner),
        _ => emit_env.types.struct_id(base_ty),
    }?;
    ctx.struct_field_source_name(struct_id, field)
        .map(ToString::to_string)
}
