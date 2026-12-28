use super::super::ctx::{BodyCtx, EmitCtx, EmitEnv};
use super::super::literals::{
    emit_checked_integer_literal, emit_float_from_int, emit_integer_literal_in,
    integer_literal_fits, integer_literal_value,
};
use super::super::types::emit_type_id_with_ctx;
use super::binary::emit_binary_expr_in;
use super::call::emit_array_slice_arg;
use super::equality::{SourceNullish, is_nullish_literal, source_nullish_kind};
use super::equality_optional::optional_operand_kinds;
use super::expr::{emit_expr, emit_value_expr};
use super::helpers::{
    is_array_like_owner, is_dynamic_expr, is_float_type, is_integer_type, is_numeric_type,
    is_unsigned_integer_type, read_array_index, value_ty,
};
use super::place::{expr_base_ty, is_non_copy_place};
use crate::error::BackendError;
use proc_macro2::{Literal, TokenStream};
use quote::quote;
use ts_aot_core::{Type, TypeId, TypeTable, numeric_array_element_coercion_allowed};
use ts_aot_ir_mir::{BinaryOp, MirExpr, UnaryOp};

pub(super) fn type_needs_array_copy(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        Some(Type::Array { .. }) => true,
        Some(Type::Optional { inner, .. }) => type_needs_array_copy(*inner, types),
        _ => false,
    }
}

pub(super) fn array_copy_tokens(ty: TypeId, tokens: TokenStream, types: &TypeTable) -> TokenStream {
    if !type_needs_array_copy(ty, types) {
        return tokens;
    }
    if let Some(Type::Optional { inner, .. }) = types.resolve(ty) {
        let inner = *inner;
        let value = array_copy_tokens(inner, quote!(__ts_opt_item), types);
        quote!((#tokens).map(|__ts_opt_item| #value))
    } else {
        quote!(ts_aot_runtime::__ts_aot_array_copy(__ctx, &#tokens))
    }
}

pub(super) fn array_copy_option_tokens(
    ty: TypeId,
    tokens: TokenStream,
    types: &TypeTable,
) -> TokenStream {
    if !type_needs_array_copy(ty, types) {
        return tokens;
    }
    let value = array_copy_tokens(ty, quote!(__ts_opt_item), types);
    quote!((#tokens).map(|__ts_opt_item| #value))
}

pub(super) fn emit_owned_value(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let tokens = emit_value_expr(expr, ctx, emit_env, body_ctx)?;
    if is_non_copy_place(expr, emit_env, body_ctx) {
        let ty = value_ty(expr, ctx, emit_env, body_ctx);
        if matches!(expr, MirExpr::Field { .. })
            && ty.is_some_and(|ty| matches!(emit_env.types.resolve(ty), Some(Type::Array { .. })))
        {
            return Ok(tokens);
        }
        match ty {
            Some(ty) if type_needs_array_copy(ty, emit_env.types) => {
                Ok(array_copy_tokens(ty, tokens, emit_env.types))
            }
            _ => Ok(quote!(#tokens.clone())),
        }
    } else {
        Ok(tokens)
    }
}

fn type_is_copy_value(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        Some(
            Type::Void
            | Type::Null
            | Type::Error
            | Type::Bool
            | Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::F32
            | Type::F64
            | Type::Date
            | Type::Symbol
            | Type::Array { .. }
            | Type::Union { .. }
            | Type::Intersection { .. }
            | Type::Tuple { .. },
        ) => true,
        Some(Type::Optional { inner, .. }) => type_is_copy_value(*inner, types),
        Some(Type::Result { ok, err }) => {
            type_is_copy_value(*ok, types) && type_is_copy_value(*err, types)
        }
        _ => false,
    }
}

pub(super) fn emit_binding_value(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    if value_ty(expr, ctx, emit_env, body_ctx)
        .is_some_and(|ty| type_is_copy_value(ty, emit_env.types))
    {
        emit_expr(expr, ctx, emit_env, body_ctx)
    } else {
        emit_owned_value(expr, ctx, emit_env, body_ctx)
    }
}

pub(super) fn emit_owned_exprs(
    exprs: &[MirExpr],
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<Vec<TokenStream>, BackendError> {
    exprs
        .iter()
        .map(|e| emit_owned_value(e, ctx, emit_env, body_ctx))
        .collect()
}

pub(super) fn emit_owned_exprs_coerced(
    exprs: &[MirExpr],
    param_tys: Option<&[TypeId]>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<Vec<TokenStream>, BackendError> {
    exprs
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let tokens = emit_owned_value(e, ctx, emit_env, body_ctx)?;
            let Some(target) = param_tys.and_then(|tys| tys.get(i).copied()) else {
                return Ok(tokens);
            };
            let tokens = optional_coerce(e, tokens, target, ctx, emit_env, body_ctx, false)?;
            Ok(numeric_coerce_exact(
                e, tokens, target, ctx, emit_env, body_ctx,
            ))
        })
        .collect()
}

pub(super) fn optional_index_read_tokens(
    expr: &MirExpr,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<Option<TokenStream>, BackendError> {
    let Some(Type::Optional { inner, nullish }) = emit_env.types.resolve(target) else {
        return Ok(None);
    };
    if !nullish.undefined {
        return Ok(None);
    }
    let inner = *inner;
    if matches!(emit_env.types.resolve(inner), Some(Type::Optional { .. })) {
        return Ok(None);
    }
    let MirExpr::Index {
        base,
        index: index_expr,
        ty,
    } = expr
    else {
        return Ok(None);
    };
    if *ty != inner || !is_array_like_owner(base, ctx, emit_env, body_ctx) {
        return Ok(None);
    }
    let array = emit_array_slice_arg(base, ctx, emit_env, body_ctx)?;
    let index = emit_expr(index_expr, ctx, emit_env, body_ctx)?;
    let index = read_array_index(base, index_expr, index, ctx, emit_env, body_ctx);
    let element = emit_type_id_with_ctx(inner, emit_env, ctx);
    ctx.mark_runtime_used();
    Ok(Some(quote!({
        let __ts_array = #array;
        let __ts_index = #index as i64;
        __ts_aot_array_get::<#element>(__ts_array, __ts_index)
    })))
}

fn float_width(ty: &Type) -> Option<u8> {
    match ty {
        Type::F32 => Some(32),
        Type::F64 => Some(64),
        _ => None,
    }
}

fn integer_width(ty: &Type) -> Option<(bool, u8)> {
    match ty {
        Type::I8 => Some((true, 8)),
        Type::I16 => Some((true, 16)),
        Type::I32 => Some((true, 32)),
        Type::I64 => Some((true, 64)),
        Type::U8 => Some((false, 8)),
        Type::U16 => Some((false, 16)),
        Type::U32 => Some((false, 32)),
        Type::U64 => Some((false, 64)),
        _ => None,
    }
}

pub(super) fn existing_f64_id(types: &TypeTable) -> Option<TypeId> {
    existing_type_id(types, &Type::F64)
}

fn existing_type_id(types: &TypeTable, wanted: &Type) -> Option<TypeId> {
    types
        .types()
        .iter()
        .position(|ty| ty == wanted)
        .and_then(|index| u32::try_from(index).ok())
        .map(TypeId::from_raw)
}

fn int32_wide_type_id(types: &TypeTable) -> Option<TypeId> {
    [Type::I64, Type::I32, Type::F64]
        .iter()
        .find_map(|wanted| existing_type_id(types, wanted))
}

fn covers_whole_int32(ty: &Type) -> bool {
    matches!(ty, Type::I32 | Type::I64)
}

fn is_signed_integer_type(ty: &Type) -> bool {
    matches!(ty, Type::I8 | Type::I16 | Type::I32 | Type::I64)
}

fn common_numeric_id(
    types: &TypeTable,
    left_id: TypeId,
    left: &Type,
    right_id: TypeId,
    right: &Type,
) -> Option<TypeId> {
    if !is_numeric_type(left) || !is_numeric_type(right) {
        return None;
    }
    if float_width(left).is_some() || float_width(right).is_some() {
        let float_id = if float_width(left).is_some() {
            left_id
        } else {
            right_id
        };
        return Some(existing_f64_id(types).unwrap_or(float_id));
    }
    let (left_signed, left_width) = integer_width(left)?;
    let (right_signed, right_width) = integer_width(right)?;
    if left_signed == right_signed {
        return Some(if left_width >= right_width {
            left_id
        } else {
            right_id
        });
    }
    let (signed_id, signed_width, unsigned_width) = if left_signed {
        (left_id, left_width, right_width)
    } else {
        (right_id, right_width, left_width)
    };
    if signed_width > unsigned_width {
        return Some(signed_id);
    }
    existing_f64_id(types).or(Some(if left_width >= right_width {
        left_id
    } else {
        right_id
    }))
}

pub(super) fn common_numeric_target(
    left: Option<TypeId>,
    right: Option<TypeId>,
    emit_env: &EmitEnv,
) -> Option<TypeId> {
    let (left_id, left_ty) = (left?, emit_env.types.resolve(left?)?);
    let (right_id, right_ty) = (right?, emit_env.types.resolve(right?)?);
    common_numeric_id(emit_env.types, left_id, left_ty, right_id, right_ty)
}

pub(super) fn numeric_binary_result_ty(
    left: Option<TypeId>,
    right: Option<TypeId>,
    emit_env: &EmitEnv,
) -> Option<TypeId> {
    common_numeric_target(left, right, emit_env)
}

pub(super) fn bitwise_operand_ty(
    expr: &MirExpr,
    other: Option<TypeId>,
    emit_env: &EmitEnv,
) -> Option<TypeId> {
    if !is_js_bitwise_expr(expr) {
        return None;
    }
    if let Some(other_ty) = other.and_then(|ty| emit_env.types.resolve(ty))
        && is_numeric_type(other_ty)
    {
        if is_integer_type(other_ty) && !covers_whole_int32(other_ty) {
            return int32_wide_type_id(emit_env.types).or(other);
        }
        return other;
    }
    existing_f64_id(emit_env.types)
}

pub(super) fn division_value_ty(
    left: &MirExpr,
    right: &MirExpr,
    left_ty: Option<TypeId>,
    right_ty: Option<TypeId>,
    emit_env: &EmitEnv,
) -> Option<TypeId> {
    let common = common_numeric_target(left_ty, right_ty, emit_env);
    let integer_operands =
        common.is_some_and(|ty| emit_env.types.resolve(ty).is_some_and(is_integer_type));
    if integer_operands || is_js_bitwise_expr(left) || is_js_bitwise_expr(right) {
        existing_f64_id(emit_env.types).or(common)
    } else {
        common
    }
}

pub(super) fn numeric_expr_ty(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TypeId> {
    if let MirExpr::Binary {
        op, left, right, ..
    } = expr
        && matches!(
            op,
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
        )
    {
        let left_base = numeric_expr_ty(left, ctx, emit_env, body_ctx);
        let right_base = numeric_expr_ty(right, ctx, emit_env, body_ctx);
        let left_ty = bitwise_operand_ty(left, right_base, emit_env).or(left_base);
        let right_ty = bitwise_operand_ty(right, left_base, emit_env).or(right_base);
        return if matches!(op, BinaryOp::Div | BinaryOp::Mod) {
            division_value_ty(left, right, left_ty, right_ty, emit_env)
        } else {
            common_numeric_target(left_ty, right_ty, emit_env)
        };
    }
    if let MirExpr::Binary {
        op: BinaryOp::Pow, ..
    } = expr
    {
        return existing_f64_id(emit_env.types);
    }
    if let MirExpr::Unary {
        op: UnaryOp::Neg,
        expr: operand,
        ..
    } = expr
    {
        let operand_unsigned = value_ty(operand, ctx, emit_env, body_ctx)
            .and_then(|ty| emit_env.types.resolve(ty))
            .is_some_and(is_unsigned_integer_type);
        if operand_unsigned
            && let Some(ty) = expr_base_ty(expr, body_ctx)
            && emit_env.types.resolve(ty).is_some_and(is_numeric_type)
        {
            return Some(ty);
        }
    }
    if let Some(ty) = value_ty(expr, ctx, emit_env, body_ctx)
        && emit_env.types.resolve(ty).is_some_and(is_numeric_type)
    {
        return Some(ty);
    }
    if is_js_bitwise_expr(expr) {
        return existing_f64_id(emit_env.types);
    }
    if let MirExpr::Unary {
        op: UnaryOp::Neg,
        expr: operand,
        ..
    } = expr
    {
        return numeric_expr_ty(operand, ctx, emit_env, body_ctx);
    }
    None
}

pub(super) fn dynamic_string_coerce(
    expr: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> TokenStream {
    if is_dynamic_expr(expr, body_ctx)
        && matches!(emit_env.types.resolve(target), Some(Type::String))
    {
        quote!(#tokens.to_js_string(__ctx))
    } else {
        tokens
    }
}

fn optional_string_coerce(
    expr: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    owned: bool,
) -> TokenStream {
    let is_optional_string = matches!(
        emit_env.types.resolve(target),
        Some(Type::Optional { inner, .. }) if matches!(emit_env.types.resolve(*inner), Some(Type::String))
    );
    if !is_optional_string {
        return tokens;
    }
    match value_ty(expr, ctx, emit_env, body_ctx).and_then(|ty| emit_env.types.resolve(ty)) {
        Some(Type::Optional { .. }) if owned => {
            quote!(#tokens.map(|__s| __s.to_std_string_lossy()))
        }
        Some(Type::Optional { .. }) => tokens,
        Some(Type::String) if owned => {
            quote!(::core::option::Option::Some(#tokens.to_std_string_lossy()))
        }
        Some(Type::String) => quote!(::core::option::Option::Some(#tokens)),
        _ if owned => quote!(#tokens.map(|__s| __s.to_std_string_lossy())),
        _ => tokens,
    }
}

fn evaluate_then_replacement(
    expr: &MirExpr,
    tokens: &TokenStream,
    replacement: TokenStream,
) -> TokenStream {
    if is_nullish_literal(expr) {
        return replacement;
    }
    quote!({
        let _ = #tokens;
        #replacement
    })
}

pub(super) fn optional_coerce(
    expr: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    owned: bool,
) -> Result<TokenStream, BackendError> {
    if matches!(emit_env.types.resolve(target), Some(Type::String))
        && let Some(Type::Optional { inner, nullish }) = value_ty(expr, ctx, emit_env, body_ctx)
            .and_then(|ty| emit_env.types.resolve(ty))
            .cloned()
        && matches!(emit_env.types.resolve(inner), Some(Type::String))
        && nullish.undefined
        && !nullish.null
    {
        return Ok(quote!(match #tokens {
            ::core::option::Option::Some(__ts_value) => __ts_value,
            ::core::option::Option::None => ts_aot_runtime::JsString::from("undefined"),
        }));
    }
    let Some(Type::Optional { inner, .. }) = emit_env.types.resolve(target) else {
        return Ok(tokens);
    };
    let inner = *inner;
    if matches!(emit_env.types.resolve(inner), Some(Type::Optional { .. })) {
        if matches!(expr, MirExpr::Unit) {
            return Ok(quote!(::core::option::Option::None));
        }
        if matches!(expr, MirExpr::Null { .. }) {
            return Ok(quote!(::core::option::Option::Some(
                ::core::option::Option::None
            )));
        }
        match source_nullish_kind(expr, ctx, emit_env, body_ctx) {
            Some(SourceNullish::Null) => {
                let replacement =
                    quote!(::core::option::Option::Some(::core::option::Option::None));
                return Ok(evaluate_then_replacement(expr, &tokens, replacement));
            }
            Some(SourceNullish::Undefined) => {
                let replacement = quote!(::core::option::Option::None);
                return Ok(evaluate_then_replacement(expr, &tokens, replacement));
            }
            None => {}
        }
        if matches!(
            value_ty(expr, ctx, emit_env, body_ctx).and_then(|ty| emit_env.types.resolve(ty)),
            Some(Type::Optional { inner: value, .. })
                if matches!(emit_env.types.resolve(*value), Some(Type::Optional { .. }))
        ) {
            return Ok(tokens);
        }
        if let Some(kinds) = optional_operand_kinds(expr, ctx, emit_env, body_ctx) {
            if kinds.null && kinds.undefined {
                return Err(BackendError::NotImplemented(
                    "a null-or-undefined optional argument cannot select a nullable parameter default unambiguously",
                ));
            }
            if kinds.undefined {
                let value = optional_coerce(expr, tokens, inner, ctx, emit_env, body_ctx, owned)?;
                return Ok(quote!((#value).map(::core::option::Option::Some)));
            }
        }
        let value = optional_coerce(expr, tokens, inner, ctx, emit_env, body_ctx, owned)?;
        return Ok(quote!(::core::option::Option::Some(#value)));
    }
    if is_nullish_literal(expr) || source_nullish_kind(expr, ctx, emit_env, body_ctx).is_some() {
        let replacement = quote!(::core::option::Option::None);
        return Ok(evaluate_then_replacement(expr, &tokens, replacement));
    }
    if matches!(emit_env.types.resolve(inner), Some(Type::String)) {
        return Ok(optional_string_coerce(
            expr, tokens, target, ctx, emit_env, body_ctx, owned,
        ));
    }
    let source_is_optional = matches!(
        value_ty(expr, ctx, emit_env, body_ctx).and_then(|ty| emit_env.types.resolve(ty)),
        Some(Type::Optional { .. })
    );
    if source_is_optional {
        let source_inner = value_ty(expr, ctx, emit_env, body_ctx)
            .and_then(|ty| emit_env.types.resolve(ty))
            .and_then(|ty| match ty {
                Type::Optional {
                    inner: source_inner,
                    ..
                } => Some(*source_inner),
                _ => None,
            });
        let Some(source_inner) = source_inner else {
            return Ok(tokens);
        };
        if !numeric_requires_cast(source_inner, inner, emit_env) {
            return Ok(tokens);
        }
        let dst_tokens = emit_type_id_with_ctx(inner, emit_env, ctx);
        return Ok(quote!((#tokens).map(|__value| ((__value) as #dst_tokens))));
    }
    let payload = numeric_coerce(expr, tokens, inner, ctx, emit_env, body_ctx);
    Ok(quote!(::core::option::Option::Some(#payload)))
}

fn numeric_requires_cast(source: TypeId, target: TypeId, emit_env: &EmitEnv) -> bool {
    if source == target {
        return false;
    }
    let (Some(source), Some(target)) = (
        emit_env.types.resolve(source),
        emit_env.types.resolve(target),
    ) else {
        return false;
    };
    is_numeric_type(source) && is_numeric_type(target)
}

pub(super) fn numeric_coerce(
    expr: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> TokenStream {
    numeric_coerce_impl(expr, tokens, target, ctx, emit_env, body_ctx, false)
}

pub(super) fn numeric_coerce_exact(
    expr: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> TokenStream {
    numeric_coerce_impl(expr, tokens, target, ctx, emit_env, body_ctx, true)
}

pub(super) fn numeric_coerce_tokens(
    tokens: TokenStream,
    source: &Type,
    target: Option<TypeId>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
) -> TokenStream {
    let Some(target_id) = target else {
        return tokens;
    };
    let Some(dst) = emit_env.types.resolve(target_id) else {
        return tokens;
    };
    if let Type::Optional { inner, .. } = dst {
        let inner = *inner;
        let Some(inner_ty) = emit_env.types.resolve(inner) else {
            return tokens;
        };
        if !is_numeric_type(source) || !is_numeric_type(inner_ty) {
            return tokens;
        }
        let payload = if source == inner_ty {
            tokens
        } else {
            let inner_tokens = emit_type_id_with_ctx(inner, emit_env, ctx);
            quote!((#tokens) as #inner_tokens)
        };
        return quote!(::core::option::Option::Some(#payload));
    }
    if is_numeric_type(source) && is_numeric_type(dst) && source != dst {
        let dst_tokens = emit_type_id_with_ctx(target_id, emit_env, ctx);
        quote!(((#tokens) as #dst_tokens))
    } else {
        tokens
    }
}

fn array_numeric_coerce(
    expr: &MirExpr,
    tokens: &TokenStream,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    let Type::Array {
        element: target_element,
    } = emit_env.types.resolve(target)?
    else {
        return None;
    };
    let source_ty = value_ty(expr, ctx, emit_env, body_ctx)?;
    let Type::Array {
        element: source_element,
    } = emit_env.types.resolve(source_ty)?
    else {
        return None;
    };
    if source_element == target_element {
        return None;
    }
    if !array_element_coercible(*source_element, *target_element, emit_env.types) {
        return None;
    }
    Some(array_element_coerce_tokens(
        tokens,
        *source_element,
        *target_element,
        ctx,
        emit_env,
    ))
}

fn array_element_coercible(source: TypeId, target: TypeId, types: &TypeTable) -> bool {
    match (types.resolve(source), types.resolve(target)) {
        (
            Some(Type::Array {
                element: source_inner,
            }),
            Some(Type::Array {
                element: target_inner,
            }),
        ) => array_element_coercible(*source_inner, *target_inner, types),
        (Some(source), Some(target)) => numeric_array_element_coercion_allowed(source, target),
        _ => false,
    }
}

fn array_element_coerce_tokens(
    tokens: &TokenStream,
    source_element: TypeId,
    target_element: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
) -> TokenStream {
    let nested = (
        emit_env.types.resolve(source_element),
        emit_env.types.resolve(target_element),
    );
    let cast = if let (
        Some(Type::Array {
            element: source_inner,
        }),
        Some(Type::Array {
            element: target_inner,
        }),
    ) = nested
    {
        let inner = quote!(__ts_aot_item);
        array_element_coerce_tokens(&inner, *source_inner, *target_inner, ctx, emit_env)
    } else {
        let target_tokens = emit_type_id_with_ctx(target_element, emit_env, ctx);
        let source_is_float = emit_env
            .types
            .resolve(source_element)
            .is_some_and(is_float_type);
        let target_is_integer = emit_env
            .types
            .resolve(target_element)
            .is_some_and(is_integer_type);
        if source_is_float && target_is_integer {
            quote!(
                ts_aot_runtime::__ts_aot_array_integer_element::<#target_tokens>(
                    (__ts_aot_item) as f64
                )
            )
        } else {
            quote!((__ts_aot_item) as #target_tokens)
        }
    };
    quote!(ts_aot_runtime::__ts_aot_array_from_mapped(
        __ctx,
        &(#tokens),
        |__ts_aot_item, _| #cast
    ))
}

pub(super) fn array_element_coerce(
    expr: &MirExpr,
    tokens: TokenStream,
    element_ty: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> TokenStream {
    if let Some(tokens) =
        unsigned_negation_in_wide_integer(expr, element_ty, ctx, emit_env, body_ctx)
    {
        return tokens;
    }
    let Some(target) = emit_env.types.resolve(element_ty) else {
        return tokens;
    };
    if is_integer_type(target) {
        if let Some(value) = integer_literal_value(expr) {
            if integer_literal_fits(value, target) {
                return emit_integer_literal_in(value, target);
            }
            return emit_checked_integer_literal(value, element_ty, ctx, emit_env);
        }
        let source = numeric_expr_ty(expr, ctx, emit_env, body_ctx);
        let source_resolved = source.and_then(|ty| emit_env.types.resolve(ty));
        if source_resolved.is_some_and(is_float_type) {
            let target_tokens = emit_type_id_with_ctx(element_ty, emit_env, ctx);
            return quote!(
                ts_aot_runtime::__ts_aot_array_integer_element::<#target_tokens>((#tokens) as f64)
            );
        }
        if let (Some(source), Some(source_resolved)) = (source, source_resolved)
            && is_integer_type(source_resolved)
            && source_resolved != target
            && !numeric_array_element_coercion_allowed(source_resolved, target)
        {
            let target_tokens = emit_type_id_with_ctx(element_ty, emit_env, ctx);
            let source_tokens = emit_type_id_with_ctx(source, emit_env, ctx);
            return quote!(
                ts_aot_runtime::__ts_aot_array_integer_element_from::<#target_tokens, #source_tokens>(
                    #tokens
                )
            );
        }
    }
    numeric_coerce_exact(expr, tokens, element_ty, ctx, emit_env, body_ctx)
}

fn integer_literal_operand_ty(
    expr: &MirExpr,
    own: Option<TypeId>,
    other: Option<TypeId>,
    emit_env: &EmitEnv,
) -> Option<TypeId> {
    let Some(other_ty) = other.and_then(|ty| emit_env.types.resolve(ty)) else {
        return own;
    };
    if !is_integer_type(other_ty) {
        return own;
    }
    let Some(value) = integer_literal_value(expr) else {
        return own;
    };
    if !integer_literal_fits(value, other_ty) {
        return own;
    }
    other.or(own)
}

fn integer_arithmetic_natural_ty(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TypeId> {
    let MirExpr::Binary {
        op, left, right, ..
    } = expr
    else {
        return None;
    };
    if !matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul) {
        return None;
    }
    let left_base = arithmetic_natural_operand_ty(left, ctx, emit_env, body_ctx);
    let right_base = arithmetic_natural_operand_ty(right, ctx, emit_env, body_ctx);
    let left_ty = integer_literal_operand_ty(
        left,
        bitwise_operand_ty(left, right_base, emit_env).or(left_base),
        right_base,
        emit_env,
    );
    let right_ty = integer_literal_operand_ty(
        right,
        bitwise_operand_ty(right, left_base, emit_env).or(right_base),
        left_ty,
        emit_env,
    );
    let natural = common_numeric_target(left_ty, right_ty, emit_env)?;
    emit_env
        .types
        .resolve(natural)
        .is_some_and(is_integer_type)
        .then_some(natural)
}

fn arithmetic_natural_operand_ty(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TypeId> {
    integer_arithmetic_natural_ty(expr, ctx, emit_env, body_ctx)
        .or_else(|| numeric_expr_ty(expr, ctx, emit_env, body_ctx))
}

fn arithmetic_can_be_negative(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> bool {
    match expr {
        MirExpr::Int { value, .. } => *value < 0,
        MirExpr::Unary {
            op: UnaryOp::Neg, ..
        }
        | MirExpr::Binary {
            op: BinaryOp::Sub, ..
        } => true,
        MirExpr::Binary {
            op: BinaryOp::Add | BinaryOp::Mul,
            left,
            right,
            ..
        } => {
            arithmetic_can_be_negative(left, ctx, emit_env, body_ctx)
                || arithmetic_can_be_negative(right, ctx, emit_env, body_ctx)
        }
        _ => !numeric_expr_ty(expr, ctx, emit_env, body_ctx)
            .and_then(|ty| emit_env.types.resolve(ty))
            .is_some_and(|ty| is_integer_type(ty) && !is_signed_integer_type(ty)),
    }
}

fn arithmetic_magnitude_bits(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<u32> {
    match expr {
        MirExpr::Int { value, .. } => Some(128 - value.unsigned_abs().leading_zeros()),
        MirExpr::Unary {
            op: UnaryOp::Neg,
            expr,
            ..
        } => arithmetic_magnitude_bits(expr, ctx, emit_env, body_ctx),
        MirExpr::Binary {
            op: BinaryOp::Add | BinaryOp::Sub,
            left,
            right,
            ..
        } => {
            let left = arithmetic_magnitude_bits(left, ctx, emit_env, body_ctx)?;
            let right = arithmetic_magnitude_bits(right, ctx, emit_env, body_ctx)?;
            Some(left.max(right).saturating_add(1))
        }
        MirExpr::Binary {
            op: BinaryOp::Mul,
            left,
            right,
            ..
        } => {
            let left = arithmetic_magnitude_bits(left, ctx, emit_env, body_ctx)?;
            let right = arithmetic_magnitude_bits(right, ctx, emit_env, body_ctx)?;
            Some(left.saturating_add(right))
        }
        _ => {
            let ty = numeric_expr_ty(expr, ctx, emit_env, body_ctx)
                .and_then(|ty| emit_env.types.resolve(ty))?;
            integer_width(ty).map(|(_, bits)| u32::from(bits))
        }
    }
}

fn wide_checked_binary(
    op: BinaryOp,
    left: &TokenStream,
    right: &TokenStream,
    checked: bool,
) -> TokenStream {
    if !checked {
        let op = match op {
            BinaryOp::Add => quote!(+),
            BinaryOp::Sub => quote!(-),
            _ => quote!(*),
        };
        return quote!((#left) #op (#right));
    }
    let checked = match op {
        BinaryOp::Add => quote!(checked_add),
        BinaryOp::Sub => quote!(checked_sub),
        _ => quote!(checked_mul),
    };
    quote!(match (#left).#checked(#right) {
        ::core::option::Option::Some(__ts_aot_wide_value) => __ts_aot_wide_value,
        ::core::option::Option::None => ts_aot_runtime::__ts_aot_throw(
            ::std::string::String::from(
                "RangeError: this integer arithmetic result is outside the range the AOT \
                 wide-integer domain can compute exactly"
            )
        ),
    })
}

fn wide_integer_operand(
    expr: &MirExpr,
    wide: &TokenStream,
    checked: bool,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    if let MirExpr::Unary {
        op: UnaryOp::Neg,
        expr: inner,
        ..
    } = expr
        && numeric_expr_ty(inner, ctx, emit_env, body_ctx)
            .and_then(|ty| emit_env.types.resolve(ty))
            .is_some_and(is_integer_type)
    {
        let value = wide_integer_operand(inner, wide, checked, ctx, emit_env, body_ctx)?;
        return Some(quote!(-(#value)));
    }
    if integer_arithmetic_natural_ty(expr, ctx, emit_env, body_ctx).is_some() {
        let MirExpr::Binary {
            op, left, right, ..
        } = expr
        else {
            return None;
        };
        let left = wide_integer_operand(left, wide, checked, ctx, emit_env, body_ctx)?;
        let right = wide_integer_operand(right, wide, checked, ctx, emit_env, body_ctx)?;
        return Some(wide_checked_binary(*op, &left, &right, checked));
    }
    let tokens = emit_expr(expr, ctx, emit_env, body_ctx).ok()?;
    Some(quote!((#tokens) as #wide))
}

fn const_integer_expr(
    expr: &MirExpr,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<(i128, bool)> {
    let fits_natural = |value: i128, expr: &MirExpr| {
        numeric_expr_ty(expr, ctx, emit_env, body_ctx)
            .and_then(|ty| emit_env.types.resolve(ty))
            .is_none_or(|ty| integer_literal_fits(value, ty))
    };
    match expr {
        MirExpr::Int { value, ty } => {
            let fits = emit_env
                .types
                .resolve(*ty)
                .is_none_or(|ty| integer_literal_fits(*value, ty));
            Some((*value, fits))
        }
        MirExpr::Unary {
            op: UnaryOp::Neg,
            expr: inner,
            ..
        } => {
            let (value, fits) = const_integer_expr(inner, ctx, emit_env, body_ctx)?;
            let value = value.checked_neg()?;
            Some((value, fits && fits_natural(value, expr)))
        }
        MirExpr::Binary {
            op, left, right, ..
        } => {
            if !matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul) {
                return None;
            }
            let (left, left_fits) = const_integer_expr(left, ctx, emit_env, body_ctx)?;
            let (right, right_fits) = const_integer_expr(right, ctx, emit_env, body_ctx)?;
            let value = match op {
                BinaryOp::Add => left.checked_add(right)?,
                BinaryOp::Sub => left.checked_sub(right)?,
                _ => left.checked_mul(right)?,
            };
            Some((value, left_fits && right_fits && fits_natural(value, expr)))
        }
        _ => None,
    }
}

fn integer_arithmetic_in_wide_integer(
    expr: &MirExpr,
    dst: &Type,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    let (dst_signed, _) = integer_width(dst)?;
    let MirExpr::Binary {
        op, left, right, ..
    } = expr
    else {
        return None;
    };
    if !matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul) {
        return None;
    }
    let natural = integer_arithmetic_natural_ty(expr, ctx, emit_env, body_ctx)?;
    let (natural_signed, _) = integer_width(emit_env.types.resolve(natural)?)?;
    if const_integer_expr(expr, ctx, emit_env, body_ctx)
        .is_some_and(|(value, fits)| fits && integer_literal_fits(value, dst))
    {
        return None;
    }
    let can_be_negative = arithmetic_can_be_negative(expr, ctx, emit_env, body_ctx);
    let operands_non_negative = !arithmetic_can_be_negative(left, ctx, emit_env, body_ctx)
        && !arithmetic_can_be_negative(right, ctx, emit_env, body_ctx);
    let wide_unsigned =
        if matches!(op, BinaryOp::Sub) && !natural_signed && !dst_signed && operands_non_negative {
            true
        } else {
            !natural_signed && !can_be_negative && (!dst_signed || matches!(op, BinaryOp::Mul))
        };
    let wide = if wide_unsigned {
        quote!(u128)
    } else {
        quote!(i128)
    };
    let capacity_bits = if wide_unsigned { 128 } else { 127 };
    let checked = arithmetic_magnitude_bits(expr, ctx, emit_env, body_ctx)
        .is_none_or(|bits| bits > capacity_bits);
    let left = wide_integer_operand(left, &wide, checked, ctx, emit_env, body_ctx)?;
    let right = wide_integer_operand(right, &wide, checked, ctx, emit_env, body_ctx)?;
    let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
    if wide_unsigned && matches!(op, BinaryOp::Sub) {
        return Some(quote!(
            ts_aot_runtime::__ts_aot_unsigned_difference::<#dst_tokens, #wide>((#left), (#right))
        ));
    }
    let combined = wide_checked_binary(*op, &left, &right, checked);
    Some(quote!(
        ts_aot_runtime::__ts_aot_array_integer_element_from::<#dst_tokens, #wide>(#combined)
    ))
}

fn integer_negation_in_float(
    expr: &MirExpr,
    dst: &Type,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    let MirExpr::Unary {
        op: UnaryOp::Neg,
        expr: operand,
        ..
    } = expr
    else {
        return None;
    };
    let operand_ty = numeric_expr_ty(operand, ctx, emit_env, body_ctx)?;
    if !emit_env
        .types
        .resolve(operand_ty)
        .is_some_and(is_signed_integer_type)
    {
        return None;
    }
    let float_target = existing_f64_id(emit_env.types)?;
    let operand_tokens = emit_expr(operand, ctx, emit_env, body_ctx).ok()?;
    let operand_tokens = numeric_coerce_exact(
        operand,
        operand_tokens,
        float_target,
        ctx,
        emit_env,
        body_ctx,
    );
    let negated = quote!(-(#operand_tokens));
    if matches!(dst, Type::F64) {
        Some(negated)
    } else {
        let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
        Some(quote!((#negated) as #dst_tokens))
    }
}

pub(super) fn integer_arithmetic_in_float(
    expr: &MirExpr,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    let dst = emit_env.types.resolve(target)?;
    if is_integer_type(dst) {
        return integer_arithmetic_in_wide_integer(expr, dst, target, ctx, emit_env, body_ctx);
    }
    if !is_float_type(dst) {
        return None;
    }
    if let Some(tokens) = integer_negation_in_float(expr, dst, target, ctx, emit_env, body_ctx) {
        return Some(tokens);
    }
    let MirExpr::Binary {
        op, left, right, ..
    } = expr
    else {
        return None;
    };
    if !matches!(
        op,
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod
    ) {
        return None;
    }
    let left_base = numeric_expr_ty(left, ctx, emit_env, body_ctx);
    let right_base = numeric_expr_ty(right, ctx, emit_env, body_ctx);
    let left_ty = bitwise_operand_ty(left, right_base, emit_env).or(left_base);
    let right_ty = bitwise_operand_ty(right, left_base, emit_env).or(right_base);
    let natural = common_numeric_target(left_ty, right_ty, emit_env)
        .and_then(|ty| emit_env.types.resolve(ty));
    if !natural.is_some_and(is_integer_type) {
        return None;
    }
    let float_target = existing_f64_id(emit_env.types)?;
    let tokens = emit_binary_expr_in(
        *op,
        left,
        right,
        Some(float_target),
        ctx,
        emit_env,
        body_ctx,
    )
    .ok()?;
    let tokens = quote!((#tokens));
    if matches!(dst, Type::F64) {
        Some(tokens)
    } else {
        Some(quote!((#tokens) as f32))
    }
}

pub(super) fn unsigned_negation_in_wide_integer(
    expr: &MirExpr,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    let MirExpr::Unary {
        op: UnaryOp::Neg,
        expr: inner,
        ..
    } = expr
    else {
        return None;
    };
    unsigned_operand_negation_in_wide_integer(inner, target, ctx, emit_env, body_ctx)
}

pub(super) fn unsigned_operand_negation_in_wide_integer(
    inner: &MirExpr,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Option<TokenStream> {
    let dst = emit_env.types.resolve(target)?;
    if !is_numeric_type(dst) {
        return None;
    }
    let inner_ty = numeric_expr_ty(inner, ctx, emit_env, body_ctx)?;
    let (inner_signed, _) = integer_width(emit_env.types.resolve(inner_ty)?)?;
    if inner_signed {
        return None;
    }
    let wide = quote!(i128);
    let checked =
        arithmetic_magnitude_bits(inner, ctx, emit_env, body_ctx).is_none_or(|bits| bits > 127);
    let value = wide_integer_operand(inner, &wide, checked, ctx, emit_env, body_ctx)?;
    let negated = quote!(-(#value));
    let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
    if is_integer_type(dst) {
        Some(quote!(
            ts_aot_runtime::__ts_aot_array_integer_element_from::<#dst_tokens, i128>(#negated)
        ))
    } else {
        Some(quote!((#negated) as #dst_tokens))
    }
}

fn numeric_coerce_impl(
    expr: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    cast_int_widths: bool,
) -> TokenStream {
    if let Some(tokens) = array_numeric_coerce(expr, &tokens, target, ctx, emit_env, body_ctx) {
        return tokens;
    }
    if let Some(tokens) = integer_arithmetic_in_float(expr, target, ctx, emit_env, body_ctx) {
        return tokens;
    }
    if let Some(tokens) = unsigned_negation_in_wide_integer(expr, target, ctx, emit_env, body_ctx) {
        return tokens;
    }
    let dst = emit_env.types.resolve(target);
    match expr {
        MirExpr::Int { value, .. } => match dst {
            Some(t) if is_float_type(t) => emit_float_from_int(*value),
            Some(t) if is_integer_type(t) => {
                if integer_literal_fits(*value, t) {
                    emit_integer_literal_in(*value, t)
                } else {
                    emit_checked_integer_literal(*value, target, ctx, emit_env)
                }
            }
            _ => tokens,
        },
        MirExpr::Unary {
            op: UnaryOp::Neg,
            expr: operand,
            ..
        } => match (operand.as_ref(), dst) {
            (MirExpr::Int { value, .. }, Some(t)) if is_float_type(t) => {
                let inner = emit_float_from_int(*value);
                quote!(-(#inner))
            }
            (MirExpr::Int { value, .. }, Some(t)) if is_integer_type(t) => {
                match value.checked_neg() {
                    Some(negated) if integer_literal_fits(negated, t) => {
                        emit_integer_literal_in(negated, t)
                    }
                    Some(negated) => emit_checked_integer_literal(negated, target, ctx, emit_env),
                    None => tokens,
                }
            }
            (MirExpr::Float { .. }, Some(t)) if is_integer_type(t) => {
                let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
                quote!(((#tokens) as #dst_tokens))
            }
            _ => numeric_coerce_from_source_ty(
                operand,
                tokens,
                target,
                dst,
                ctx,
                emit_env,
                body_ctx,
                cast_int_widths,
            ),
        },
        MirExpr::Float { .. } if matches!(dst, Some(t) if is_integer_type(t)) => {
            let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
            quote!(((#tokens) as #dst_tokens))
        }
        _ => numeric_coerce_from_source_ty(
            expr,
            tokens,
            target,
            dst,
            ctx,
            emit_env,
            body_ctx,
            cast_int_widths,
        ),
    }
}

pub(super) fn is_js_bitwise_expr(expr: &MirExpr) -> bool {
    matches!(
        expr,
        MirExpr::Unary {
            op: UnaryOp::BitNot,
            ..
        } | MirExpr::Binary {
            op: BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr
                | BinaryOp::Usr,
            ..
        }
    )
}

fn numeric_coerce_from_source_ty(
    value: &MirExpr,
    tokens: TokenStream,
    target: TypeId,
    dst: Option<&Type>,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
    cast_int_widths: bool,
) -> TokenStream {
    if is_js_bitwise_expr(value) {
        let Some(dst) = dst else {
            return tokens;
        };
        let unsigned_shift = matches!(
            value,
            MirExpr::Binary {
                op: BinaryOp::Usr,
                ..
            }
        );
        if is_numeric_type(dst) && (!matches!(dst, Type::I32) || unsigned_shift) {
            let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
            return quote!(((#tokens) as #dst_tokens));
        }
        return tokens;
    }
    let Some(src) = numeric_expr_ty(value, ctx, emit_env, body_ctx) else {
        return tokens;
    };
    let (Some(src), Some(dst)) = (emit_env.types.resolve(src), dst) else {
        return tokens;
    };
    let both_numeric = (is_float_type(src) || is_integer_type(src))
        && (is_float_type(dst) || is_integer_type(dst));
    let width_mismatch = cast_int_widths && src != dst;
    let float_width_mismatch = is_float_type(src) && is_float_type(dst) && src != dst;
    if both_numeric
        && (is_float_type(src) != is_float_type(dst) || width_mismatch || float_width_mismatch)
    {
        let dst_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
        quote!(((#tokens) as #dst_tokens))
    } else {
        tokens
    }
}

pub(super) fn generator_item_coerce(
    expr: &MirExpr,
    tokens: TokenStream,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
    body_ctx: &BodyCtx,
) -> Result<TokenStream, BackendError> {
    let target = body_ctx.return_type_id();
    let tokens = numeric_coerce(expr, tokens, target, ctx, emit_env, body_ctx);
    optional_coerce(expr, tokens, target, ctx, emit_env, body_ctx, false)
}

pub(crate) fn emit_float(value: f64) -> TokenStream {
    if value.is_nan() {
        quote!(f64::NAN)
    } else if value.is_infinite() && value.is_sign_positive() {
        quote!(f64::INFINITY)
    } else if value.is_infinite() {
        quote!(f64::NEG_INFINITY)
    } else {
        let literal = Literal::f64_unsuffixed(value);
        quote!(#literal)
    }
}
