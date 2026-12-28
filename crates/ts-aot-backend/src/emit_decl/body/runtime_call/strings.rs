use super::super::super::ctx::{BodyCtx, EmitCtx, EmitEnv};
use super::super::super::runtime_op::runtime_op_ident;
use super::super::super::types::emit_type_id_with_ctx;
use super::super::coerce::{
    emit_owned_exprs_coerced, emit_owned_value, existing_f64_id, numeric_coerce, numeric_expr_ty,
};
use super::super::expr::emit_expr;
use super::super::helpers::{is_dynamic_expr, is_numeric_type, value_ty};
use super::runtime_op_takes_ctx;
use crate::error::BackendError;
use proc_macro2::{Literal, TokenStream};
use quote::quote;
use ts_aot_core::{StructId, Type, TypeId};
use ts_aot_ir_mir::{
    FunctionKind, MirDecl, MirExpr, MirFieldDecl, MirFunctionDecl, MirStructDecl, RuntimeOp,
};

fn string_op_string_arg_indices(op: RuntimeOp) -> &'static [usize] {
    match op {
        RuntimeOp::StringLen | RuntimeOp::StringCharAt => &[0],
        RuntimeOp::StringConcat | RuntimeOp::StringEquals => &[0, 1],
        _ => &[],
    }
}

#[derive(Clone, Copy)]
enum IndexDefault {
    Zero,
    Length,
}

impl IndexDefault {
    fn tokens(self) -> TokenStream {
        match self {
            Self::Zero => quote!(0_i64),
            Self::Length => quote!(i64::MAX),
        }
    }
}

#[derive(Clone, Copy)]
enum ObjectHint {
    Number,
    String,
}

enum PrimitivePlan {
    Tokens(TokenStream, TypeId),
    DefaultObjectString,
}

enum PrimitiveCandidate {
    Missing,
    NonCallable,
    Primitive(TokenStream, TypeId),
    Unsupported,
}

fn throw_type_error_after(value: &TokenStream, message: &'static str) -> TokenStream {
    let literal = Literal::string(message);
    quote!({
        let _ = #value;
        ts_aot_runtime::__ts_aot_throw(#literal.to_owned())
    })
}

fn object_primitive_error() -> BackendError {
    BackendError::NotImplemented(
        "string argument: this object's ToPrimitive cannot be emitted in this target; its \
         toString or valueOf must be callable and return a primitive value",
    )
}

fn is_primitiveish(ty: TypeId, emit_env: &EmitEnv) -> bool {
    match emit_env.types.resolve(ty) {
        Some(Type::Void | Type::Null | Type::Bool | Type::String | Type::Symbol | Type::BigInt) => {
            true
        }
        Some(t) if is_numeric_type(t) => true,
        Some(Type::Optional { inner, .. }) => is_primitiveish(*inner, emit_env),
        _ => false,
    }
}

fn struct_decl<'a>(
    emit_env: &EmitEnv<'a>,
    id: StructId,
) -> Result<&'a MirStructDecl, BackendError> {
    emit_env
        .program
        .declarations
        .iter()
        .find_map(|decl| match decl {
            MirDecl::Struct(s) if s.id == id => Some(s),
            _ => None,
        })
        .ok_or(BackendError::NotImplemented(
            "string argument: the object's struct declaration could not be resolved",
        ))
}

fn optional_units_call_args(
    params: &[TypeId],
    optional: &[bool],
    variadic: bool,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<Option<Vec<TokenStream>>, BackendError> {
    if variadic || optional.len() != params.len() || !optional.iter().all(|flag| *flag) {
        return Ok(None);
    }
    let units = vec![MirExpr::Unit; params.len()];
    Ok(Some(emit_owned_exprs_coerced(
        &units,
        Some(params),
        ctx,
        emit_env,
        body_ctx,
    )?))
}

fn field_primitive_candidate(
    value: &TokenStream,
    struct_id: StructId,
    field: &MirFieldDecl,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<PrimitiveCandidate, BackendError> {
    let Some(Type::Fn {
        params,
        optional,
        ret,
        variadic,
        ..
    }) = emit_env.types.resolve(field.ty)
    else {
        return Ok(PrimitiveCandidate::NonCallable);
    };
    let ret = *ret;
    let Some(kind) = ctx.fn_value_kind(field.ty) else {
        return Ok(PrimitiveCandidate::Unsupported);
    };
    if !is_primitiveish(ret, emit_env) {
        return Ok(PrimitiveCandidate::Unsupported);
    }
    let Some(args) =
        optional_units_call_args(params, optional, *variadic, ctx, emit_env, body_ctx)?
    else {
        return Ok(PrimitiveCandidate::Unsupported);
    };
    let field_ident = ctx.struct_field_ident(struct_id, field.id);
    let helper = EmitCtx::fn_call_ident(kind);
    Ok(PrimitiveCandidate::Primitive(
        quote!(#helper(__ctx, &((#value).#field_ident.borrow().clone()), #(#args),*)),
        ret,
    ))
}

fn method_primitive_candidate(
    value: &TokenStream,
    struct_id: StructId,
    method: &MirFunctionDecl,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<PrimitiveCandidate, BackendError> {
    let FunctionKind::Method { self_param, .. } = method.kind else {
        return Ok(PrimitiveCandidate::Unsupported);
    };
    if ctx.function_is_mutating_method(method.id) || ctx.function_is_async(method.id) {
        return Ok(PrimitiveCandidate::Unsupported);
    }
    if !is_primitiveish(method.ret, emit_env) {
        return Ok(PrimitiveCandidate::Unsupported);
    }
    let mut param_tys = Vec::new();
    for param in &method.params {
        if param.id == self_param {
            continue;
        }
        if param.rest
            || !matches!(
                emit_env.types.resolve(param.ty),
                Some(Type::Optional { .. })
            )
        {
            return Ok(PrimitiveCandidate::Unsupported);
        }
        param_tys.push(param.ty);
    }
    let units = vec![MirExpr::Unit; param_tys.len()];
    let args = emit_owned_exprs_coerced(&units, Some(&param_tys), ctx, emit_env, body_ctx)?;
    let owner = ctx.struct_ident(struct_id);
    let callee = ctx.function_ident(method.id);
    Ok(PrimitiveCandidate::Primitive(
        quote!(#owner::#callee(#value, __ctx, #(#args),*)),
        method.ret,
    ))
}

fn primitive_candidate(
    value: &TokenStream,
    decl: &MirStructDecl,
    name: &str,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<PrimitiveCandidate, BackendError> {
    if let Some(field) = decl.fields.iter().find(|field| field.name.as_str() == name) {
        return field_primitive_candidate(value, decl.id, field, ctx, emit_env, body_ctx);
    }
    if let Some(method) = decl.methods.iter().find(|method| {
        let full = method.name.as_str();
        full == name || full.rsplit("::").next() == Some(name)
    }) {
        return method_primitive_candidate(value, decl.id, method, ctx, emit_env, body_ctx);
    }
    Ok(PrimitiveCandidate::Missing)
}

fn struct_primitive_plan(
    value: &TokenStream,
    struct_id: StructId,
    hint: ObjectHint,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<PrimitivePlan, BackendError> {
    let decl = struct_decl(emit_env, struct_id)?;
    match hint {
        ObjectHint::String => {
            match primitive_candidate(value, decl, "toString", ctx, emit_env, body_ctx)? {
                PrimitiveCandidate::Primitive(tokens, ty) => {
                    return Ok(PrimitivePlan::Tokens(tokens, ty));
                }
                PrimitiveCandidate::Missing => return Ok(PrimitivePlan::DefaultObjectString),
                PrimitiveCandidate::NonCallable => {}
                PrimitiveCandidate::Unsupported => return Err(object_primitive_error()),
            }
            match primitive_candidate(value, decl, "valueOf", ctx, emit_env, body_ctx)? {
                PrimitiveCandidate::Primitive(tokens, ty) => Ok(PrimitivePlan::Tokens(tokens, ty)),
                _ => Err(object_primitive_error()),
            }
        }
        ObjectHint::Number => {
            match primitive_candidate(value, decl, "valueOf", ctx, emit_env, body_ctx)? {
                PrimitiveCandidate::Primitive(tokens, ty) => {
                    return Ok(PrimitivePlan::Tokens(tokens, ty));
                }
                PrimitiveCandidate::Missing | PrimitiveCandidate::NonCallable => {}
                PrimitiveCandidate::Unsupported => return Err(object_primitive_error()),
            }
            match primitive_candidate(value, decl, "toString", ctx, emit_env, body_ctx)? {
                PrimitiveCandidate::Primitive(tokens, ty) => Ok(PrimitivePlan::Tokens(tokens, ty)),
                PrimitiveCandidate::Missing => Ok(PrimitivePlan::DefaultObjectString),
                PrimitiveCandidate::NonCallable | PrimitiveCandidate::Unsupported => {
                    Err(object_primitive_error())
                }
            }
        }
    }
}

fn emit_js_string_array(
    value: &TokenStream,
    element_ty: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let id = body_ctx.alloc_block_id();
    let array_ident = body_ctx.alloc_hoist_ident(&format!("__ts_str_array_{id}"));
    let contents_ident = body_ctx.alloc_hoist_ident(&format!("__ts_str_contents_{id}"));
    let output_ident = body_ctx.alloc_hoist_ident(&format!("__ts_str_output_{id}"));
    let first_ident = body_ctx.alloc_hoist_ident(&format!("__ts_str_first_{id}"));
    let element_ident = body_ctx.alloc_hoist_ident(&format!("__ts_str_element_{id}"));
    let element_text_ident = body_ctx.alloc_hoist_ident(&format!("__ts_str_element_text_{id}"));
    let element = emit_js_string_from_owned(
        quote!(#element_ident),
        element_ty,
        ctx,
        emit_env,
        body_ctx,
        true,
    )?;
    Ok(quote!({
        let #array_ident = #value;
        let #contents_ident = #array_ident.contents();
        let mut #output_ident = ts_aot_runtime::JsString::from("");
        let mut #first_ident = true;
        for #element_ident in #contents_ident.iter().cloned() {
            if !#first_ident {
                #output_ident = ts_aot_runtime::__ts_aot_string_concat(
                    __ctx,
                    &#output_ident,
                    &ts_aot_runtime::JsString::from(","),
                );
            }
            #first_ident = false;
            let #element_text_ident = #element;
            #output_ident = ts_aot_runtime::__ts_aot_string_concat(
                __ctx,
                &#output_ident,
                &#element_text_ident,
            );
        }
        #output_ident
    }))
}

fn emit_js_number_from_owned(
    value: &TokenStream,
    ty: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    match emit_env.types.resolve(ty) {
        Some(Type::Void) => Ok(quote!(f64::NAN)),
        Some(Type::Null) => Ok(quote!(0.0_f64)),
        Some(Type::Bool) => Ok(quote!(if #value { 1.0_f64 } else { 0.0_f64 })),
        Some(t) if is_numeric_type(t) => Ok(quote!((#value) as f64)),
        Some(Type::String) => Ok(quote!(ts_aot_runtime::__ts_aot_string_to_number(
            &(#value)
        ))),
        Some(Type::BigInt) => Ok(throw_type_error_after(
            value,
            "TypeError: Cannot convert a BigInt value to a number",
        )),
        Some(Type::Symbol) => Ok(throw_type_error_after(
            value,
            "TypeError: Cannot convert a Symbol value to a number",
        )),
        Some(Type::Optional { inner, nullish }) => {
            let inner_tokens =
                emit_js_number_from_owned(&quote!(__ts_value), *inner, ctx, emit_env, body_ctx)?;
            let absent = match (nullish.null, nullish.undefined) {
                (true, false) => quote!(0.0_f64),
                (false, true) => quote!(f64::NAN),
                _ => {
                    return Err(BackendError::NotImplemented(
                        "string method index argument: a value that may be both null and undefined \
                         cannot be converted to a number because the AOT optional collapses the \
                         two nullish kinds into one absent state; narrow the value first",
                    ));
                }
            };
            Ok(quote!(match #value {
                ::core::option::Option::Some(__ts_value) => #inner_tokens,
                ::core::option::Option::None => #absent,
            }))
        }
        Some(Type::Array { element }) => {
            let text = emit_js_string_array(value, *element, ctx, emit_env, body_ctx)?;
            Ok(quote!(ts_aot_runtime::__ts_aot_string_to_number(&(#text))))
        }
        Some(Type::Struct { id }) => {
            let plan =
                struct_primitive_plan(value, *id, ObjectHint::Number, ctx, emit_env, body_ctx)?;
            match plan {
                PrimitivePlan::Tokens(tokens, ty) => {
                    emit_js_number_from_owned(&tokens, ty, ctx, emit_env, body_ctx)
                }
                PrimitivePlan::DefaultObjectString => Ok(quote!(f64::NAN)),
            }
        }
        Some(_) => Err(BackendError::NotImplemented(
            "string method index argument: this value's type cannot be converted to the integer \
             index JavaScript's ToInteger would produce; pass an explicit number",
        )),
        None => Err(BackendError::NotImplemented(
            "string method index argument: the argument type could not be resolved, so its \
             integer conversion cannot be emitted",
        )),
    }
}

fn i64_from_owned_tokens(
    value: &TokenStream,
    ty: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    default: IndexDefault,
) -> Result<TokenStream, BackendError> {
    match emit_env.types.resolve(ty) {
        Some(Type::Bool) => Ok(quote!(if #value { 1_i64 } else { 0_i64 })),
        Some(t) if is_numeric_type(t) => Ok(quote!(((#value) as f64) as i64)),
        Some(Type::Void) => Ok(default.tokens()),
        Some(Type::Null) => Ok(quote!(0_i64)),
        Some(Type::Optional { inner, nullish }) => {
            if matches!(default, IndexDefault::Length) && nullish.null && nullish.undefined {
                return Err(BackendError::NotImplemented(
                    "string method end argument: a single optional that may be both null and \
                     undefined collapses the two absent states into one, so the end default \
                     cannot choose between treating the value as `null` (0) and as `undefined` \
                     (the string length); narrow the value to `number | null` or `number | \
                     undefined`, or use a nested optional type alias",
                ));
            }
            let inner_tokens = i64_from_owned_tokens(
                &quote!(__ts_index),
                *inner,
                ctx,
                emit_env,
                body_ctx,
                default,
            )?;
            let none = match default {
                IndexDefault::Length if !nullish.undefined => quote!(0_i64),
                _ => default.tokens(),
            };
            Ok(quote!(match #value {
                ::core::option::Option::Some(__ts_index) => #inner_tokens,
                ::core::option::Option::None => #none,
            }))
        }
        Some(Type::BigInt) => Ok(throw_type_error_after(
            value,
            "TypeError: Cannot convert a BigInt value to a number",
        )),
        Some(Type::Symbol) => Ok(throw_type_error_after(
            value,
            "TypeError: Cannot convert a Symbol value to a number",
        )),
        Some(Type::String | Type::Array { .. } | Type::Struct { .. }) => {
            let number = emit_js_number_from_owned(value, ty, ctx, emit_env, body_ctx)?;
            Ok(quote!((#number) as i64))
        }
        Some(_) => Err(BackendError::NotImplemented(
            "string method index argument: this value's type cannot be converted to the integer \
             index JavaScript's ToInteger would produce; pass an explicit number",
        )),
        None => Err(BackendError::NotImplemented(
            "string method index argument: the argument type could not be resolved, so its \
             integer conversion cannot be emitted",
        )),
    }
}

fn emit_i64_index(
    arg: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    default: IndexDefault,
) -> Result<TokenStream, BackendError> {
    if matches!(arg, MirExpr::Unit) {
        return Ok(default.tokens());
    }
    if matches!(arg, MirExpr::Null { .. }) {
        return Ok(quote!(0_i64));
    }
    if let MirExpr::Bool(value) = arg {
        return Ok(if *value { quote!(1_i64) } else { quote!(0_i64) });
    }
    let Some(ty) = value_ty(arg, ctx, emit_env, body_ctx) else {
        return Err(BackendError::NotImplemented(
            "string method index argument: the argument type could not be resolved, so its \
             integer conversion cannot be emitted",
        ));
    };
    match emit_env.types.resolve(ty) {
        Some(Type::Optional { .. }) => {
            let value = emit_owned_value(arg, ctx, emit_env, body_ctx)?;
            i64_from_owned_tokens(&value, ty, ctx, emit_env, body_ctx, default)
        }
        Some(Type::Bool) => {
            let tokens = emit_expr(arg, ctx, emit_env, body_ctx)?;
            Ok(quote!(if #tokens { 1_i64 } else { 0_i64 }))
        }
        Some(t) if is_numeric_type(t) => {
            let tokens = emit_expr(arg, ctx, emit_env, body_ctx)?;
            let float = match existing_f64_id(emit_env.types) {
                Some(float_ty) => numeric_coerce(arg, tokens, float_ty, ctx, emit_env, body_ctx),
                None => tokens,
            };
            Ok(quote!((#float) as i64))
        }
        Some(Type::Void) => Ok(default.tokens()),
        Some(Type::Null) => Ok(quote!(0_i64)),
        Some(_) => {
            let value = emit_owned_value(arg, ctx, emit_env, body_ctx)?;
            i64_from_owned_tokens(&value, ty, ctx, emit_env, body_ctx, default)
        }
        None => Err(BackendError::NotImplemented(
            "string method index argument: the argument type could not be resolved, so its \
             integer conversion cannot be emitted",
        )),
    }
}

pub(super) fn emit_js_string_arg(
    arg: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    emit_js_string_expr(arg, StringOwnership::Borrowed, ctx, emit_env, body_ctx)
}

pub(super) fn emit_js_string_owned(
    arg: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    emit_js_string_expr(arg, StringOwnership::Owned, ctx, emit_env, body_ctx)
}

#[derive(Clone, Copy)]
pub(super) enum StringOwnership {
    Borrowed,
    Owned,
}

fn emit_js_string_expr(
    arg: &MirExpr,
    ownership: StringOwnership,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let is_string = matches!(arg, MirExpr::String { .. })
        || value_ty(arg, ctx, emit_env, body_ctx)
            .and_then(|t| emit_env.types.resolve(t))
            .is_some_and(|t| matches!(t, Type::String));
    if !is_string {
        let owned = emit_js_string_owned_from_expr(arg, ctx, emit_env, body_ctx)?;
        return Ok(match ownership {
            StringOwnership::Borrowed => quote!(&(#owned)),
            StringOwnership::Owned => owned,
        });
    }
    let core = match arg {
        MirExpr::String { id, .. } => {
            let lit = Literal::string(id.as_str());
            quote!(ts_aot_runtime::JsString::from(#lit))
        }
        MirExpr::Local(id) => body_ctx.local_read(*id),
        _ => emit_expr(arg, ctx, emit_env, body_ctx)?,
    };
    Ok(match ownership {
        StringOwnership::Borrowed => quote!(&#core),
        StringOwnership::Owned => quote!(#core.clone()),
    })
}

fn emit_js_string_owned_from_expr(
    arg: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    match arg {
        MirExpr::Unit => return Ok(quote!(ts_aot_runtime::JsString::from("undefined"))),
        MirExpr::Null { .. } => return Ok(quote!(ts_aot_runtime::JsString::from("null"))),
        MirExpr::Bool(value) => {
            let text = if *value { "true" } else { "false" };
            return Ok(quote!(ts_aot_runtime::JsString::from(#text)));
        }
        _ => {}
    }
    if is_dynamic_expr(arg, body_ctx) {
        let value = emit_expr(arg, ctx, emit_env, body_ctx)?;
        return Ok(quote!((#value).to_js_string(__ctx)));
    }
    let known_ty = value_ty(arg, ctx, emit_env, body_ctx)
        .filter(|ty| !matches!(emit_env.types.resolve(*ty), None | Some(Type::Error)));
    let Some(ty) = known_ty.or_else(|| numeric_expr_ty(arg, ctx, emit_env, body_ctx)) else {
        return Err(BackendError::NotImplemented(
            "string argument: the argument type could not be resolved, so JavaScript's ToString \
             conversion cannot be emitted; pass a value with a known type",
        ));
    };
    if matches!(emit_env.types.resolve(ty), Some(Type::String)) {
        return emit_js_string_expr(arg, StringOwnership::Owned, ctx, emit_env, body_ctx);
    }
    let value = emit_owned_value(arg, ctx, emit_env, body_ctx)?;
    emit_js_string_from_owned(value, ty, ctx, emit_env, body_ctx, false)
}

fn emit_js_string_from_owned(
    value: TokenStream,
    ty: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    array_element: bool,
) -> Result<TokenStream, BackendError> {
    match emit_env.types.resolve(ty) {
        Some(Type::String) => Ok(value),
        Some(Type::Bool) => Ok(quote!(ts_aot_runtime::JsString::from(
            if #value { "true" } else { "false" }
        ))),
        Some(Type::Void) => Ok(if array_element {
            quote!(ts_aot_runtime::JsString::from(""))
        } else {
            quote!(ts_aot_runtime::JsString::from("undefined"))
        }),
        Some(Type::Null) => Ok(if array_element {
            quote!(ts_aot_runtime::JsString::from(""))
        } else {
            quote!(ts_aot_runtime::JsString::from("null"))
        }),
        Some(Type::Optional { inner, nullish }) => {
            if array_element {
                let inner_tokens = emit_js_string_from_owned(
                    quote!(__ts_value),
                    *inner,
                    ctx,
                    emit_env,
                    body_ctx,
                    false,
                )?;
                return Ok(quote!(match #value {
                    ::core::option::Option::Some(__ts_value) => #inner_tokens,
                    ::core::option::Option::None => ts_aot_runtime::JsString::from(""),
                }));
            }
            let inner_tokens = emit_js_string_from_owned(
                quote!(__ts_value),
                *inner,
                ctx,
                emit_env,
                body_ctx,
                false,
            )?;
            let absent = match (nullish.null, nullish.undefined) {
                (true, false) => quote!(ts_aot_runtime::JsString::from("null")),
                (false, true) => quote!(ts_aot_runtime::JsString::from("undefined")),
                _ => {
                    return Err(BackendError::NotImplemented(
                        "string argument: a value that may be both null and undefined cannot be \
                         converted with JavaScript's ToString because the AOT optional collapses \
                         the two nullish kinds into one absent state; narrow the value first",
                    ));
                }
            };
            Ok(quote!(match #value {
                ::core::option::Option::Some(__ts_value) => #inner_tokens,
                ::core::option::Option::None => #absent,
            }))
        }
        Some(inner) if is_numeric_type(inner) => Ok(quote!(
            ts_aot_runtime::__ts_aot_number_to_string(__ctx, (#value) as f64, None)
        )),
        Some(Type::BigInt) => Ok(quote!(ts_aot_runtime::JsString::from(
            ts_aot_runtime::__ts_aot_bigint_to_string(&(#value), None)
        ))),
        Some(Type::Symbol) => Ok(throw_type_error_after(
            &value,
            "TypeError: Cannot convert a Symbol value to a string",
        )),
        Some(Type::Array { element }) => {
            emit_js_string_array(&value, *element, ctx, emit_env, body_ctx)
        }
        Some(Type::Struct { id }) => {
            let plan =
                struct_primitive_plan(&value, *id, ObjectHint::String, ctx, emit_env, body_ctx)?;
            match plan {
                PrimitivePlan::Tokens(tokens, ty) => {
                    emit_js_string_from_owned(tokens, ty, ctx, emit_env, body_ctx, false)
                }
                PrimitivePlan::DefaultObjectString => {
                    Ok(quote!(ts_aot_runtime::JsString::from("[object Object]")))
                }
            }
        }
        Some(_) => Err(BackendError::NotImplemented(
            "string argument: this value's type cannot be converted with JavaScript's ToString \
             in this target; pass a string, a number, a boolean, a bigint, or a value that the \
             target can convert",
        )),
        None => Err(BackendError::NotImplemented(
            "string argument: the argument type could not be resolved, so JavaScript's ToString \
             conversion cannot be emitted",
        )),
    }
}

fn emit_js_string_with_undefined_default(
    arg: &MirExpr,
    default: &str,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    if matches!(arg, MirExpr::Unit) {
        return Ok(quote!(ts_aot_runtime::JsString::from(#default)));
    }
    if let Some(Type::Optional { inner, nullish }) =
        value_ty(arg, ctx, emit_env, body_ctx).and_then(|t| emit_env.types.resolve(t))
        && nullish.undefined
    {
        if nullish.null {
            return Err(BackendError::NotImplemented(
                "string argument: a value that may be both null and undefined cannot select \
                 between an omitted-argument default and the `null` conversion because the AOT \
                 optional collapses the two nullish kinds into one absent state; narrow the value \
                 first",
            ));
        }
        let value = emit_owned_value(arg, ctx, emit_env, body_ctx)?;
        let inner_tokens =
            emit_js_string_from_owned(quote!(__ts_value), *inner, ctx, emit_env, body_ctx, false)?;
        return Ok(quote!(match #value {
            ::core::option::Option::Some(__ts_value) => #inner_tokens,
            ::core::option::Option::None => ts_aot_runtime::JsString::from(#default),
        }));
    }
    emit_js_string_owned_from_expr(arg, ctx, emit_env, body_ctx)
}

fn emit_locale_string_owned(
    arg: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    if matches!(arg, MirExpr::Unit) {
        return Ok(quote!(ts_aot_runtime::JsString::from("und")));
    }
    let resolved = value_ty(arg, ctx, emit_env, body_ctx)
        .and_then(|t| emit_env.types.resolve(t))
        .cloned();
    match resolved {
        Some(Type::Array { element })
            if matches!(emit_env.types.resolve(element), Some(Type::String)) =>
        {
            let value = emit_expr(arg, ctx, emit_env, body_ctx)?;
            Ok(quote!(match (#value).contents().first() {
                ::core::option::Option::Some(__ts_locale) => __ts_locale.clone(),
                ::core::option::Option::None => ts_aot_runtime::JsString::from("und"),
            }))
        }
        Some(Type::Optional { inner, nullish })
            if nullish.undefined
                && !nullish.null
                && matches!(
                    emit_env.types.resolve(inner),
                    Some(Type::Array { element })
                        if matches!(emit_env.types.resolve(*element), Some(Type::String))
                ) =>
        {
            let value = emit_expr(arg, ctx, emit_env, body_ctx)?;
            Ok(quote!(match (#value).clone() {
                ::core::option::Option::Some(__ts_locales) => match __ts_locales.contents().first() {
                    ::core::option::Option::Some(__ts_locale) => __ts_locale.clone(),
                    ::core::option::Option::None => ts_aot_runtime::JsString::from("und"),
                },
                ::core::option::Option::None => ts_aot_runtime::JsString::from("und"),
            }))
        }
        _ => emit_js_string_with_undefined_default(arg, "und", ctx, emit_env, body_ctx),
    }
}

fn emit_json_serialize_ref(
    value: &TokenStream,
    ty: TypeId,
    top_level: bool,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
) -> Result<TokenStream, BackendError> {
    let EmitEnv { types, .. } = emit_env;
    match types.resolve(ty) {
        Some(Type::String) => Ok(quote!(
            ts_aot_runtime::__ts_aot_json_stringify_string(__ctx, #value)
        )),
        Some(Type::F32 | Type::F64) => Ok(quote!({
            let __ts_json_number: f64 = (*(#value)) as f64;
            if __ts_json_number.is_finite() {
                ts_aot_runtime::__ts_aot_number_to_string(__ctx, __ts_json_number, None)
            } else {
                ts_aot_runtime::JsString::from("null")
            }
        })),
        Some(
            Type::Bool
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64,
        ) => {
            let ty_tokens = emit_type_id_with_ctx(ty, emit_env, ctx);
            Ok(quote!(
                ts_aot_runtime::__ts_aot_json_stringify::<#ty_tokens>(__ctx, #value)
            ))
        }
        Some(Type::Optional { inner, nullish }) => {
            let inner_tokens = emit_json_serialize_ref(
                &quote!(__ts_json_inner),
                *inner,
                top_level,
                ctx,
                emit_env,
            )?;
            let absent = if top_level && nullish.undefined && !nullish.null {
                "undefined"
            } else {
                "null"
            };
            Ok(quote!(match #value {
                ::core::option::Option::Some(__ts_json_inner) => #inner_tokens,
                ::core::option::Option::None => ts_aot_runtime::JsString::from(#absent),
            }))
        }
        Some(Type::Array { element }) => {
            let element_tokens =
                emit_json_serialize_ref(&quote!(&__ts_json_item), *element, false, ctx, emit_env)?;
            Ok(quote!({
                let __ts_json_items = #value;
                let __ts_json_len = __ts_json_items.len();
                let mut __ts_json_index: usize = 0;
                let mut __ts_json_out = ts_aot_runtime::JsString::from("[");
                while __ts_json_index < __ts_json_len {
                    if __ts_json_index > 0 {
                        __ts_json_out = ts_aot_runtime::__ts_aot_string_concat(
                            __ctx,
                            &__ts_json_out,
                            &ts_aot_runtime::JsString::from(","),
                        );
                    }
                    let __ts_json_item = __ts_json_items.read(__ts_json_index as i64);
                    __ts_json_out = ts_aot_runtime::__ts_aot_string_concat(
                        __ctx,
                        &__ts_json_out,
                        &(#element_tokens),
                    );
                    __ts_json_index += 1;
                }
                ts_aot_runtime::__ts_aot_string_concat(
                    __ctx,
                    &__ts_json_out,
                    &ts_aot_runtime::JsString::from("]"),
                )
            }))
        }
        Some(_) => Err(BackendError::NotImplemented(
            "JSON.stringify: this value's type has no string-aware serialization in the target; \
             only booleans, numbers, strings, arrays, and optionals of those are supported",
        )),
        None => Err(BackendError::NotImplemented(
            "JSON.stringify: the value type could not be resolved, so no string-aware \
             serialization can be emitted",
        )),
    }
}

pub(super) fn emit_strings_runtime_call(
    op: RuntimeOp,
    args: &[MirExpr],
    ty: TypeId,
    target_ty: Option<TypeId>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let EmitEnv { types, .. } = emit_env;
    match op {
        RuntimeOp::JsonParseString => {
            let s = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            Ok(quote!(__ts_aot_json_parse_string(__ctx, #s)))
        }
        RuntimeOp::JsonStringifyString => {
            let s = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            Ok(quote!(__ts_aot_json_stringify_string(__ctx, #s)))
        }
        RuntimeOp::StringConcat
        | RuntimeOp::StringEquals
        | RuntimeOp::StringLen
        | RuntimeOp::StringCharAt => {
            let string_arg_indices = string_op_string_arg_indices(op);
            let name = runtime_op_ident(op)?;
            let ctx_arg = if runtime_op_takes_ctx(op) {
                quote!(__ctx,)
            } else {
                quote!()
            };
            let emitted: Vec<TokenStream> = args
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    if string_arg_indices.contains(&i) {
                        emit_js_string_arg(a, ctx, emit_env, body_ctx)
                    } else {
                        emit_expr(a, ctx, emit_env, body_ctx)
                    }
                })
                .collect::<Result<Vec<_>, BackendError>>()?;
            Ok(quote!(#name(#ctx_arg #(#emitted),*)))
        }
        RuntimeOp::StringIndexOf => {
            let name = runtime_op_ident(op)?;
            let haystack = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            let needle = emit_js_string_arg(&args[1], ctx, emit_env, body_ctx)?;
            let from_index = if let Some(from) = args.get(2) {
                let literal = match from {
                    MirExpr::Int { value, .. } => Some(*value as f64),
                    MirExpr::Float { value, .. } => Some(*value),
                    _ => None,
                }
                .filter(|value| value.is_finite());
                if let Some(value) = literal {
                    let value = if value.fract() == 0.0 {
                        match value.to_string().parse::<i64>() {
                            Ok(integer) => Literal::i64_unsuffixed(integer),
                            Err(_) => Literal::f64_unsuffixed(value),
                        }
                    } else {
                        Literal::f64_unsuffixed(value)
                    };
                    quote!((#value) as i64)
                } else {
                    emit_i64_index(from, ctx, emit_env, body_ctx, IndexDefault::Zero)?
                }
            } else {
                quote!(0_i64)
            };
            Ok(quote!((#name(#haystack, #needle, #from_index) as f64)))
        }
        RuntimeOp::StringNormalize => {
            let name = runtime_op_ident(op)?;
            let value = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            let form = if let Some(form) = args.get(1) {
                emit_js_string_with_undefined_default(form, "NFC", ctx, emit_env, body_ctx)?
            } else {
                quote!(ts_aot_runtime::JsString::from("NFC"))
            };
            Ok(quote!(#name(#value, &#form)))
        }
        RuntimeOp::StringToUpperCase | RuntimeOp::StringToLowerCase | RuntimeOp::StringToNumber => {
            let name = runtime_op_ident(op)?;
            let value = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            Ok(quote!(#name(#value)))
        }
        RuntimeOp::StringToLocaleUpperCase | RuntimeOp::StringToLocaleLowerCase => {
            let name = runtime_op_ident(op)?;
            let value = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            let locale = if let Some(locale) = args.get(1) {
                emit_locale_string_owned(locale, ctx, emit_env, body_ctx)?
            } else {
                quote!(ts_aot_runtime::JsString::from("und"))
            };
            Ok(quote!(#name(#value, &#locale)))
        }
        RuntimeOp::StringSubstring | RuntimeOp::StringSlice => {
            let name = runtime_op_ident(op)?;
            let value = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            let start = emit_i64_index(&args[1], ctx, emit_env, body_ctx, IndexDefault::Zero)?;
            let end = emit_i64_index(&args[2], ctx, emit_env, body_ctx, IndexDefault::Length)?;
            Ok(quote!(#name(__ctx, #value, #start, #end)))
        }
        RuntimeOp::StringCharCodeAt | RuntimeOp::StringCodePointAt => {
            let name = runtime_op_ident(op)?;
            let value = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            let index = emit_i64_index(&args[1], ctx, emit_env, body_ctx, IndexDefault::Zero)?;
            Ok(quote!(#name(#value, #index)))
        }

        RuntimeOp::ArrayFromString => {
            let name = runtime_op_ident(op)?;
            let source_expr = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            Ok(quote!(#name(__ctx, #source_expr)))
        }
        RuntimeOp::HostConsoleLog | RuntimeOp::SymbolFor => {
            let name = runtime_op_ident(op)?;
            let arg = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
            Ok(quote!(#name(#arg)))
        }
        RuntimeOp::JsonParse | RuntimeOp::JsonStringify => {
            let target = target_ty.unwrap_or(ty);
            if op == RuntimeOp::JsonParse {
                let name = runtime_op_ident(op)?;
                let ty_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
                let arg = emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?;
                if let Some(Type::Array { element }) = types.resolve(target) {
                    if matches!(types.resolve(*element), Some(Type::String)) {
                        return Ok(quote!(ts_aot_runtime::__ts_aot_json_parse_vec_string(
                            __ctx, #arg
                        )));
                    }
                    let element_tokens = emit_type_id_with_ctx(*element, emit_env, ctx);
                    Ok(
                        quote!(ts_aot_runtime::bumpalo::collections::Vec::from_iter_in(
                            __ts_aot_json_parse::<Vec<#element_tokens>>(#arg),
                            __ctx.arena,
                        )),
                    )
                } else {
                    Ok(quote!(#name::<#ty_tokens>(#arg)))
                }
            } else {
                if matches!(
                    types.resolve(target),
                    Some(Type::Optional { nullish, .. }) if nullish.null && nullish.undefined
                ) {
                    return Err(BackendError::NotImplemented(
                        "JSON.stringify: a single optional that may be both null and undefined \
                         collapses the two absent states into one, so the top-level result cannot \
                         choose between the string `\"null\"` and the undefined result; narrow the \
                         value to `T | null` or `T | undefined`, or use a nested optional type \
                         alias",
                    ));
                }
                let value = emit_owned_value(&args[0], ctx, emit_env, body_ctx)?;
                let serialized = if matches!(
                    types.resolve(ty),
                    Some(Type::Optional { nullish, .. }) if nullish.undefined
                ) {
                    let inner_ty = match types.resolve(target) {
                        Some(Type::Optional { inner, .. }) => *inner,
                        _ => target,
                    };
                    let inner = emit_json_serialize_ref(
                        &quote!(__ts_json_inner),
                        inner_ty,
                        false,
                        ctx,
                        emit_env,
                    )?;
                    quote!(match &__ts_json_value {
                        ::core::option::Option::Some(__ts_json_inner) => {
                            ::core::option::Option::Some(#inner)
                        }
                        ::core::option::Option::None => ::core::option::Option::None,
                    })
                } else {
                    emit_json_serialize_ref(&quote!(&__ts_json_value), target, true, ctx, emit_env)?
                };
                Ok(quote!({
                    let __ts_json_value = #value;
                    #serialized
                }))
            }
        }
        RuntimeOp::SymbolNew => {
            let name = runtime_op_ident(op)?;
            if args.is_empty() || matches!(&args[0], MirExpr::Unit) {
                Ok(quote!(#name()))
            } else {
                let desc_expr: TokenStream = match &args[0] {
                    MirExpr::Null { .. } => quote!(ts_aot_runtime::JsString::from("null")),
                    _ => emit_js_string_arg(&args[0], ctx, emit_env, body_ctx)?,
                };
                Ok(quote!(__ts_aot_symbol_new_desc(&#desc_expr)))
            }
        }
        _ => super::emit_default_runtime_call(op, args, ctx, emit_env, body_ctx),
    }
}
