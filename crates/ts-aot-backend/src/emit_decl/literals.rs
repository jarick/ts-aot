use proc_macro2::{Literal, TokenStream};
use quote::quote;

use ts_aot_core::{Type, TypeId, TypeTable};
use ts_aot_ir_mir::{MirExpr, UnaryOp};

use super::ctx::{EmitCtx, EmitEnv};
use super::types::emit_type_id_with_ctx;
use crate::error::BackendError;

pub(super) fn emit_const_expr(
    expr: &MirExpr,
    types: &TypeTable,
) -> Result<TokenStream, BackendError> {
    match expr {
        MirExpr::Unit | MirExpr::Null { .. } => Ok(quote!(())),
        MirExpr::Bool(value) => Ok(quote!(#value)),
        MirExpr::Int { value, ty } => Ok(
            if matches!(types.resolve(*ty), Some(Type::F64 | Type::F32)) {
                emit_float_from_int(*value)
            } else {
                emit_whole_number_literal(*value)
            },
        ),
        MirExpr::Float { value, .. } => Ok(crate::emit_decl::body::emit_float(*value)),
        _ => Err(BackendError::NotImplemented("const literal kind")),
    }
}

pub(super) fn emit_float_from_int(value: i128) -> TokenStream {
    let magnitude = value.unsigned_abs();
    let literal: Literal = format!("{magnitude}.0")
        .parse()
        .expect("whole number with `.0` suffix must parse as a float literal");
    if value < 0 {
        quote!(-#literal)
    } else {
        quote!(#literal)
    }
}

pub(super) fn emit_whole_number_literal(value: i128) -> TokenStream {
    if value < 0 {
        let magnitude = Literal::u128_unsuffixed(value.unsigned_abs());
        quote!(-#magnitude)
    } else {
        let value = u128::try_from(value).expect("non-negative literal must fit u128");
        let literal = Literal::u128_unsuffixed(value);
        quote!(#literal)
    }
}

pub(super) fn integer_literal_value(expr: &MirExpr) -> Option<i128> {
    match expr {
        MirExpr::Int { value, .. } => Some(*value),
        MirExpr::Unary {
            op: UnaryOp::Neg,
            expr,
            ..
        } => match expr.as_ref() {
            MirExpr::Int { value, .. } => value.checked_neg(),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn integer_literal_fits(value: i128, target: &Type) -> bool {
    match target {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 => i64::try_from(value).is_ok(),
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 => u64::try_from(value).is_ok(),
        _ => false,
    }
}

fn integer_suffix(target: &Type) -> Option<&'static str> {
    Some(match target {
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        _ => return None,
    })
}

pub(super) fn emit_integer_literal_in(value: i128, target: &Type) -> TokenStream {
    let suffix = integer_suffix(target).filter(|_| i32::try_from(value).is_err());
    let Some(suffix) = suffix else {
        return emit_whole_number_literal(value);
    };
    let magnitude = value.unsigned_abs();
    let literal: Literal = format!("{magnitude}{suffix}")
        .parse()
        .expect("an integer literal with a type suffix must parse");
    if value < 0 {
        quote!(-#literal)
    } else {
        quote!(#literal)
    }
}

pub(super) fn emit_checked_integer_literal(
    value: i128,
    target: TypeId,
    ctx: &EmitCtx,
    emit_env: &EmitEnv,
) -> TokenStream {
    let target_tokens = emit_type_id_with_ctx(target, emit_env, ctx);
    let value = emit_float_from_int(value);
    quote!(ts_aot_runtime::__ts_aot_array_integer_element::<#target_tokens>(#value))
}
