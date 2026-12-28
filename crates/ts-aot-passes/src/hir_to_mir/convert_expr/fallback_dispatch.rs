use std::collections::HashMap;

use ts_aot_core::{Atom, NullishKinds, Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirBinaryOp, HirCallee, HirExpr, HirUnaryOp};
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirStmt, RuntimeOp, UnaryOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::{
    has_potential_side_effects, hir_expr_type_id, is_numeric_type_for_array_len,
};
use crate::hir_to_mir::converter::ExprConverter;
use crate::lower_generators::GENERATOR_DIAG_DEFERRED_METHOD;

use super::globals::{
    array_method_receiver, array_push_receiver, builtin_number_global_constant,
    generator_inner_type, is_array_static_type, is_global_array_reference,
    is_global_is_nan_reference, is_global_math_reference, is_global_number_reference,
    is_global_object_reference, is_global_reflect_reference, is_global_string_reference,
    is_string_typed_source, number_namespace_constant, optional_array_method_receiver, type_label,
};

pub(super) fn math_runtime_op(field: &str) -> Option<RuntimeOp> {
    match field {
        "abs" => Some(RuntimeOp::MathAbs),
        "floor" => Some(RuntimeOp::MathFloor),
        "ceil" => Some(RuntimeOp::MathCeil),
        "round" => Some(RuntimeOp::MathRound),
        "trunc" => Some(RuntimeOp::MathTrunc),
        "sign" => Some(RuntimeOp::MathSign),
        "sqrt" => Some(RuntimeOp::MathSqrt),
        "cbrt" => Some(RuntimeOp::MathCbrt),
        "pow" => Some(RuntimeOp::MathPow),
        "log" => Some(RuntimeOp::MathLog),
        "log1p" => Some(RuntimeOp::MathLog1p),
        "log2" => Some(RuntimeOp::MathLog2),
        "log10" => Some(RuntimeOp::MathLog10),
        "exp" => Some(RuntimeOp::MathExp),
        "expm1" => Some(RuntimeOp::MathExpm1),
        "sin" => Some(RuntimeOp::MathSin),
        "cos" => Some(RuntimeOp::MathCos),
        "tan" => Some(RuntimeOp::MathTan),
        "asin" => Some(RuntimeOp::MathAsin),
        "acos" => Some(RuntimeOp::MathAcos),
        "atan" => Some(RuntimeOp::MathAtan),
        "atan2" => Some(RuntimeOp::MathAtan2),
        "sinh" => Some(RuntimeOp::MathSinh),
        "cosh" => Some(RuntimeOp::MathCosh),
        "tanh" => Some(RuntimeOp::MathTanh),
        "asinh" => Some(RuntimeOp::MathAsinh),
        "acosh" => Some(RuntimeOp::MathAcosh),
        "atanh" => Some(RuntimeOp::MathAtanh),
        "fround" => Some(RuntimeOp::MathFround),
        "imul" => Some(RuntimeOp::MathImul),
        "clz32" => Some(RuntimeOp::MathClz32),
        "hypot" => Some(RuntimeOp::MathHypot),
        "max" => Some(RuntimeOp::MathMax),
        "min" => Some(RuntimeOp::MathMin),
        "random" => Some(RuntimeOp::MathRandom),
        _ => None,
    }
}

pub(super) fn math_constant(field: &str) -> Option<f64> {
    Some(match field {
        "E" => std::f64::consts::E,
        "LN10" => std::f64::consts::LN_10,
        "LN2" => std::f64::consts::LN_2,
        "LOG2E" => std::f64::consts::LOG2_E,
        "LOG10E" => std::f64::consts::LOG10_E,
        "PI" => std::f64::consts::PI,
        "SQRT1_2" => std::f64::consts::FRAC_1_SQRT_2,
        "SQRT2" => std::f64::consts::SQRT_2,
        _ => return None,
    })
}

fn known_math_ty(types: &TypeTable, ty: Option<TypeId>) -> Option<TypeId> {
    ty.filter(|ty| !matches!(types.resolve(*ty), None | Some(Type::Error)))
}

fn radix_digits_to_number(digits: &str, radix: u32) -> Option<f64> {
    if digits.is_empty() {
        return None;
    }
    let radix_value = f64::from(radix);
    let mut value = 0.0_f64;
    for digit in digits.chars() {
        value = value * radix_value + f64::from(digit.to_digit(radix)?);
    }
    Some(value)
}

fn is_decimal_number_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut digits = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        digits += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
        index += 1;
        if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
            index += 1;
        }
        let mut exponent_digits = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            exponent_digits += 1;
        }
        if exponent_digits == 0 {
            return false;
        }
    }
    index == bytes.len()
}

fn is_java_script_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(is_java_script_whitespace)
}

pub(super) fn js_string_to_number(text: &str) -> f64 {
    let trimmed = js_trim(text);
    if trimmed.is_empty() {
        return 0.0;
    }
    let (negative, unsigned) = match trimmed.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    if unsigned == "Infinity" {
        return if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    if !negative
        && let Some((radix, digits)) = [
            ("0x", 16_u32),
            ("0X", 16),
            ("0b", 2),
            ("0B", 2),
            ("0o", 8),
            ("0O", 8),
        ]
        .into_iter()
        .find_map(|(prefix, radix)| trimmed.strip_prefix(prefix).map(|digits| (radix, digits)))
    {
        return radix_digits_to_number(digits, radix).unwrap_or(f64::NAN);
    }
    if !is_decimal_number_literal(unsigned) {
        return f64::NAN;
    }
    match unsigned.parse::<f64>() {
        Ok(value) if negative => -value,
        Ok(value) => value,
        Err(_) => f64::NAN,
    }
}

fn template_constant_number(expressions: &[HirExpr], cooked_parts: &[Option<Atom>]) -> Option<f64> {
    if !expressions.is_empty() {
        return None;
    }
    let mut text = String::new();
    for part in cooked_parts {
        text.push_str(part.as_ref()?.as_str());
    }
    Some(js_string_to_number(&text))
}

fn constant_number(converter: &ExprConverter, value: &HirExpr, types: &TypeTable) -> Option<f64> {
    Some(match value {
        HirExpr::Int(raw, _) => *raw as f64,
        HirExpr::Float(bits, _) => f64::from_bits(*bits),
        HirExpr::Bool(flag, _) => f64::from(u8::from(*flag)),
        HirExpr::Null(_) => 0.0,
        HirExpr::Undefined(_) => f64::NAN,
        HirExpr::String(text, _) => js_string_to_number(text.as_str()),
        HirExpr::Template {
            tag: None,
            expressions,
            cooked_parts,
            ..
        } => template_constant_number(expressions, cooked_parts)?,
        HirExpr::Global { name, ty, .. }
            if converter.global_decl_type(name).is_none()
                && matches!(types.resolve(*ty), None | Some(Type::Error)) =>
        {
            builtin_number_global_constant(name.as_str())?
        }
        HirExpr::Field {
            owner, field_name, ..
        } if is_global_number_reference(owner, types) => {
            number_namespace_constant(field_name.as_str())?
        }
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => -constant_number(converter, expr, types)?,
        _ => return None,
    })
}

fn is_math_numeric_type(types: &TypeTable, ty: TypeId) -> bool {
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

fn is_math_integer_type(types: &TypeTable, ty: TypeId) -> bool {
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

const SUPPORTED_MATH_MEMBERS: &str = "abs, acos, acosh, asin, asinh, atan, atan2, atanh, cbrt, ceil, clz32, cos, cosh, exp, expm1, \
     floor, fround, hypot, imul, log, log10, log1p, log2, max, min, pow, random, round, sign, sin, \
     sinh, sqrt, tan, tanh, trunc";

const SUPPORTED_MATH_CONSTANTS: &str = "E, LN10, LN2, LOG2E, LOG10E, PI, SQRT1_2, SQRT2";

impl ExprConverter {
    fn math_arg_known_ty(
        &self,
        arg: &HirExpr,
        mir: &MirExpr,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        if let Some(ty) = self.mir_expr_static_ty(mir, types) {
            return Some(ty);
        }
        if let Some(ty) = known_math_ty(types, hir_expr_type_id(arg)) {
            return Some(ty);
        }
        let recovered = self.expr_type(arg, types);
        known_math_ty(types, recovered)
    }

    pub(in crate::hir_to_mir::convert_expr) fn coerce_math_arg_to_f64(
        &self,
        arg: &HirExpr,
        mir: MirExpr,
        label: &str,
        index: usize,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let f64_ty = types.intern(&Type::F64);
        let integer_negation = if let HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr: operand,
            ..
        } = arg
        {
            let recovered = self.expr_type(operand, types);
            known_math_ty(types, hir_expr_type_id(operand))
                .or_else(|| known_math_ty(types, recovered))
                .is_some_and(|ty| is_math_integer_type(types, ty))
        } else {
            false
        };
        let mir = match mir {
            MirExpr::Int { value, .. } => {
                return Some(MirExpr::Float {
                    value: value as f64,
                    ty: f64_ty,
                });
            }
            MirExpr::Unary {
                op: UnaryOp::Neg,
                expr,
                ..
            } if integer_negation => {
                return Some(MirExpr::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(MirExpr::Cast { expr, ty: f64_ty }),
                    ty: f64_ty,
                });
            }
            other => other,
        };
        if matches!(mir, MirExpr::Unit | MirExpr::Null { .. } | MirExpr::Bool(_)) {
            ctx.error(
                "E0406",
                format!(
                    "{label} argument {} must be a number; a nullish or boolean argument is \
                     not supported in this AOT target",
                    index + 1
                ),
                arg.span(),
            );
            return None;
        }
        if let Some(ty) = self.math_arg_known_ty(arg, &mir, types)
            && !is_math_numeric_type(types, ty)
        {
            ctx.error(
                "E0406",
                format!(
                    "{label} argument {} must be a number, but its type is `{}`; this AOT \
                     target does not perform the implicit ToNumber conversion",
                    index + 1,
                    type_label(types, ty)
                ),
                arg.span(),
            );
            return None;
        }
        Some(MirExpr::Cast {
            expr: Box::new(mir),
            ty: f64_ty,
        })
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_math_constant_dispatch(
        &self,
        owner: &HirExpr,
        field_name: &str,
        span: Span,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        if !is_global_math_reference(owner) {
            return None;
        }
        if let Some(value) = math_constant(field_name) {
            let ty = types.intern(&Type::F64);
            return Some(MirExpr::Float { value, ty });
        }
        if math_runtime_op(field_name).is_some() {
            ctx.error(
                "E0406",
                format!(
                    "`Math.{field_name}` is a method and can only be used as a direct call; method \
                     values are not supported in this AOT target"
                ),
                span,
            );
            return Some(MirExpr::Unit);
        }
        ctx.error(
            "E0406",
            format!(
                "`Math.{field_name}` is not supported in this AOT target; supported methods are: \
                 {SUPPORTED_MATH_MEMBERS}; supported constants are: {SUPPORTED_MATH_CONSTANTS}"
            ),
            span,
        );
        Some(MirExpr::Unit)
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_number_constant_dispatch(
        &self,
        owner: &HirExpr,
        field_name: &str,
        span: Span,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        if !is_global_number_reference(owner, types) {
            return None;
        }
        if let Some(value) = number_namespace_constant(field_name) {
            let ty = types.intern(&Type::F64);
            return Some(MirExpr::Float { value, ty });
        }
        ctx.error(
            "E0406",
            format!(
                "`Number.{field_name}` is not supported in this AOT target; supported constants \
                 are: NaN, POSITIVE_INFINITY, NEGATIVE_INFINITY"
            ),
            span,
        );
        Some(MirExpr::Unit)
    }

    fn lower_is_nan_call(
        &mut self,
        args: &[HirExpr],
        mir_args: Vec<MirExpr>,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
        ctx: &mut PassContext,
        span: Span,
    ) -> MirExpr {
        if args.len() != 1 {
            ctx.error(
                "E0406",
                format!(
                    "isNaN requires exactly 1 argument; got {}. This AOT target lowers `isNaN(v)` \
                     to the IEEE-754 check `v !== v`, which needs one number",
                    args.len()
                ),
                span,
            );
            return MirExpr::Unit;
        }
        if let Some(value) = constant_number(self, &args[0], types).map(f64::is_nan) {
            return MirExpr::Bool(value);
        }
        let mir_arg = mir_args.into_iter().next();
        let declared = self.operand_static_ty(&args[0], types);
        let mir_ty = mir_arg
            .as_ref()
            .and_then(|mir| self.mir_expr_static_ty(mir, types));
        let known_ty = declared.or(mir_ty);
        let numeric_ty = known_ty.filter(|ty| is_math_numeric_type(types, *ty));
        let unknown_non_numeric = known_ty.is_some()
            || mir_arg
                .as_ref()
                .is_some_and(|mir| matches!(mir, MirExpr::Global(_) | MirExpr::String { .. }))
            || matches!(&args[0], HirExpr::Template { tag: Some(_), .. });
        if numeric_ty.is_none() && unknown_non_numeric {
            ctx.error(
                "E0406",
                format!(
                    "isNaN argument must be a number, but its type is `{}`; JavaScript applies \
                     ToNumber first, and this AOT target does not perform that conversion",
                    known_ty.map_or_else(|| "unknown".to_owned(), |ty| type_label(types, ty))
                ),
                span,
            );
            return MirExpr::Unit;
        }
        let arg_ty = numeric_ty.unwrap_or_else(|| types.intern(&Type::F64));
        let temp = self.fresh_local();
        self.push_temp_local(temp, arg_ty);
        out.push(MirStmt::Let {
            local: temp,
            ty: arg_ty,
            init: mir_arg,
            mutable: false,
        });
        MirExpr::Binary {
            op: ts_aot_ir_mir::BinaryOp::Ne,
            left: Box::new(MirExpr::Local(temp)),
            right: Box::new(MirExpr::Local(temp)),
            ty: types.intern(&Type::Bool),
        }
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_known_indirect_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        recv: Option<MirExpr>,
        mir_args: Vec<MirExpr>,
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
        if is_global_is_nan_reference(inner, types) {
            return Some(self.lower_is_nan_call(args, mir_args, out, types, ctx, inner.span()));
        }
        if let HirExpr::Field {
            owner, field_name, ..
        } = inner.as_ref()
            && is_global_object_reference(owner)
            && matches!(
                field_name.as_str(),
                "getPrototypeOf" | "keys" | "getOwnPropertyNames" | "setPrototypeOf"
            )
        {
            if field_name.as_str() == "setPrototypeOf" {
                if mir_args.is_empty() {
                    ctx.error(
                        "E0406",
                        "Object.setPrototypeOf requires at least the receiver arg; got empty arg list",
                        Span::new(0, 0),
                    );
                    return Some(MirExpr::Unit);
                }
                let mut mir_args_iter = mir_args.into_iter();
                let target_arg = mir_args_iter.next().expect("checked non-empty above");
                let dest = self.fresh_local();
                self.push_temp_local(dest, ty);
                out.push(MirStmt::Let {
                    local: dest,
                    ty,
                    init: None,
                    mutable: false,
                });
                out.push(MirStmt::Assign {
                    target: MirPlace::Local { id: dest },
                    value: target_arg,
                });
                for arg in mir_args_iter {
                    if has_potential_side_effects(&arg) {
                        out.push(MirStmt::Expr(arg));
                    }
                }
                return Some(MirExpr::Local(dest));
            }
            if field_name.as_str() == "getPrototypeOf" {
                ctx.warning(
                    "E0406",
                    "Object.getPrototypeOf is not supported in this AOT target; \
                     prototype chain resolution requires type-tracked receivers and is \
                     tracked as a separate architectural change. The call is lowered to \
                     `undefined`.",
                    Span::new(0, 0),
                );
                for arg in mir_args {
                    if has_potential_side_effects(&arg) {
                        out.push(MirStmt::Expr(arg));
                    }
                }
                return Some(MirExpr::Unit);
            }
            if mir_args.len() != 1 {
                ctx.error(
                    "E0406",
                    format!(
                        "Object.{} requires exactly 1 argument; got {}",
                        field_name.as_str(),
                        mir_args.len()
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            let string_ty = types.intern(&Type::String);
            let keys_ty = types.intern(&Type::Array { element: string_ty });
            if is_array_static_type(&args[0], types) {
                let include_length = field_name.as_str() == "getOwnPropertyNames";
                let mut own_args = mir_args;
                own_args.push(MirExpr::Bool(include_length));
                let dest = self.fresh_local();
                self.push_temp_local(dest, keys_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayOwnKeys,
                    args: own_args,
                    dest: Some(dest),
                    ty: keys_ty,
                    target_ty: None,
                });
                return Some(MirExpr::Local(dest));
            }
            let dest = self.fresh_local();
            self.push_temp_local(dest, keys_ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ObjectKeys,
                args: mir_args,
                dest: Some(dest),
                ty: keys_ty,
                target_ty: None,
            });
            return Some(MirExpr::Local(dest));
        }
        if let HirExpr::Field {
            owner: is_owner,
            field_name: is_field,
            ..
        } = inner.as_ref()
            && is_global_object_reference(is_owner)
            && is_field.as_str() == "is"
        {
            if mir_args.len() != 2 {
                ctx.error(
                    "E0406",
                    format!(
                        "Object.is requires exactly 2 arguments; got {}",
                        mir_args.len()
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            let bool_ty = types.intern(&Type::Bool);
            let dest = self.fresh_local();
            self.push_temp_local(dest, bool_ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ObjectIs,
                args: mir_args,
                dest: Some(dest),
                ty: bool_ty,
                target_ty: None,
            });
            return Some(MirExpr::Local(dest));
        }
        if let Some(mir) = self.try_number_instance_method_dispatch(
            callee,
            args,
            recv.clone(),
            &mir_args,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return Some(mir);
        }
        if let Some(recv_owner) = array_push_receiver(inner.as_ref(), types) {
            debug_assert!(
                recv.is_some(),
                "convert_call must pre-evaluate the push receiver before converting arguments"
            );
            if let Some(element_ty) = self
                .expr_type(recv_owner, types)
                .and_then(|owner_ty| super::control::array_element_type_of(owner_ty, types))
            {
                for arg in args {
                    let arg_ty = self.expr_type(arg, types).unwrap_or(TypeId::from_raw(0));
                    if super::control::negative_zero_sink_refused(arg, element_ty, types) {
                        super::control::report_negative_zero_sink(ctx, arg.span());
                    } else if !super::control::integer_element_sink_allowed(
                        arg, arg_ty, element_ty, types,
                    ) {
                        super::control::report_integer_element_mismatch(ctx, arg.span());
                    }
                }
            }
            let recv_mir = recv.unwrap_or_else(|| {
                self.convert_expr(
                    recv_owner,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )
            });
            if mir_args.is_empty() {
                let len_ty = types.intern(&Type::F64);
                let len_dest = self.fresh_local();
                self.push_temp_local(len_dest, len_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayLen,
                    args: vec![recv_mir],
                    dest: Some(len_dest),
                    ty: len_ty,
                    target_ty: None,
                });
                return Some(MirExpr::Local(len_dest));
            }
            let len_ty = types.intern(&Type::I64);
            let len_dest = self.fresh_local();
            self.push_temp_local(len_dest, len_ty);
            let last = mir_args.len() - 1;
            for (i, item) in mir_args.into_iter().enumerate() {
                let is_last = i == last;
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayPush,
                    args: vec![recv_mir.clone(), item],
                    dest: is_last.then_some(len_dest),
                    ty: if is_last { len_ty } else { TypeId::from_raw(0) },
                    target_ty: None,
                });
            }
            return Some(MirExpr::Local(len_dest));
        }
        if let Some((recv_owner, method)) = array_method_receiver(inner.as_ref(), types)
            && method == "indexOf"
        {
            if mir_args.is_empty() || mir_args.len() > 2 {
                ctx.error(
                    "E0406",
                    format!(
                        "Array.prototype.{method} requires one or two arguments; got {}",
                        mir_args.len()
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            let recv_mir = recv.unwrap_or_else(|| {
                self.convert_expr(
                    recv_owner,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )
            });
            let index_ty = types.intern(&Type::F64);
            let index_dest = self.fresh_local();
            self.push_temp_local(index_dest, index_ty);
            let mut op_args = vec![recv_mir, mir_args[0].clone()];
            op_args.extend(mir_args.iter().skip(1).cloned());
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayIndexOf,
                args: op_args,
                dest: Some(index_dest),
                ty: index_ty,
                target_ty: None,
            });
            if method == "indexOf" {
                return Some(MirExpr::Local(index_dest));
            }
            unreachable!("only indexOf reaches the array index dispatch");
        }
        if let Some((_, method)) = array_method_receiver(inner.as_ref(), types)
            && matches!(
                method,
                "includes"
                    | "pop"
                    | "shift"
                    | "unshift"
                    | "join"
                    | "reverse"
                    | "sort"
                    | "fill"
                    | "map"
                    | "filter"
                    | "find"
                    | "findIndex"
                    | "splice"
                    | "flat"
                    | "flatMap"
                    | "at"
                    | "lastIndexOf"
                    | "forEach"
                    | "reduce"
                    | "reduceRight"
                    | "some"
                    | "every"
                    | "keys"
                    | "values"
                    | "entries"
            )
        {
            ctx.error(
                "E0406",
                format!(
                    "Array.prototype.{method} is not supported by this AOT target; arrays lower \
                     only push, length and indexOf"
                ),
                Span::new(0, 0),
            );
            for arg in mir_args {
                if has_potential_side_effects(&arg) {
                    out.push(MirStmt::Expr(arg));
                }
            }
            return Some(MirExpr::Unit);
        }
        if let Some((_, method)) = optional_array_method_receiver(inner.as_ref(), types)
            && matches!(
                method,
                "push"
                    | "indexOf"
                    | "includes"
                    | "slice"
                    | "concat"
                    | "pop"
                    | "shift"
                    | "unshift"
                    | "join"
                    | "reverse"
                    | "sort"
                    | "fill"
                    | "map"
                    | "filter"
                    | "find"
                    | "findIndex"
                    | "splice"
                    | "flat"
                    | "flatMap"
                    | "at"
                    | "lastIndexOf"
                    | "forEach"
                    | "reduce"
                    | "reduceRight"
                    | "some"
                    | "every"
                    | "keys"
                    | "values"
                    | "entries"
            )
        {
            ctx.error(
                "E0406",
                format!(
                    "Array.prototype.{method} on an optional receiver is not supported by this \
                     AOT target; narrow the optional first (`xs!` or an `if (xs !== undefined)` \
                     guard) so the receiver is a definite array"
                ),
                Span::new(0, 0),
            );
            for arg in mir_args {
                if has_potential_side_effects(&arg) {
                    out.push(MirStmt::Expr(arg));
                }
            }
            return Some(MirExpr::Unit);
        }
        if let HirExpr::Field {
            owner: freeze_owner,
            field_name: freeze_field,
            ..
        } = inner.as_ref()
            && is_global_object_reference(freeze_owner)
            && matches!(
                freeze_field.as_str(),
                "freeze" | "seal" | "preventExtensions"
            )
        {
            if mir_args.is_empty() {
                return Some(MirExpr::Unit);
            }
            let mut iter = mir_args.into_iter();
            let target = iter.next().expect("checked non-empty above");
            for extra in iter {
                if has_potential_side_effects(&extra) {
                    out.push(MirStmt::Expr(extra));
                }
            }
            return Some(target);
        }
        if let HirExpr::Field {
            owner: degrade_owner,
            field_name: degrade_field,
            ..
        } = inner.as_ref()
            && (is_global_object_reference(degrade_owner)
                || is_global_reflect_reference(degrade_owner))
        {
            let owner_name = if is_global_reflect_reference(degrade_owner) {
                "Reflect"
            } else {
                "Object"
            };
            ctx.warning(
                "E0406",
                format!(
                    "static `{owner_name}.{}` is not supported in this AOT target; the call is \
                     lowered to `undefined`",
                    degrade_field.as_str()
                ),
                Span::new(0, 0),
            );
            for arg in mir_args {
                if has_potential_side_effects(&arg) {
                    out.push(MirStmt::Expr(arg));
                }
            }
            return Some(MirExpr::Unit);
        }
        if let HirExpr::Field {
            owner: array_owner,
            field_name: array_field,
            ..
        } = inner.as_ref()
            && is_global_array_reference(array_owner)
            && array_field.as_str() == "isArray"
        {
            if mir_args.len() != 1 {
                ctx.error(
                    "E0406",
                    format!(
                        "Array.isArray requires exactly 1 argument; got {}",
                        mir_args.len()
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            let bool_ty = types.intern(&Type::Bool);
            let dest = self.fresh_local();
            self.push_temp_local(dest, bool_ty);
            let op = if is_array_static_type(&args[0], types) {
                RuntimeOp::ArrayIsArray
            } else {
                RuntimeOp::ArrayIsArrayFalse
            };
            out.push(MirStmt::Runtime {
                op,
                args: mir_args,
                dest: Some(dest),
                ty: bool_ty,
                target_ty: None,
            });
            return Some(MirExpr::Local(dest));
        }
        if let HirExpr::Field {
            owner: array_from_owner,
            field_name: array_from_field,
            ..
        } = inner.as_ref()
            && is_global_array_reference(array_from_owner)
            && array_from_field.as_str() == "from"
        {
            if mir_args.is_empty() || mir_args.len() > 3 {
                ctx.error(
                    "E0406",
                    format!(
                        "Array.from in AOT supports 1 (source), 2 (source, mapFn) or \
                         3 (source, mapFn, thisArg) arguments; got {}",
                        mir_args.len()
                    ),
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            let element_ty = match hir_expr_type_id(&args[0]).and_then(|t| types.resolve(t)) {
                Some(Type::Array { element }) => *element,
                Some(Type::String) => types.intern(&Type::String),
                _ => match types.resolve(ty) {
                    Some(Type::Array { element }) => *element,
                    _ => ty,
                },
            };
            let result_ty = if mir_args.len() == 2 {
                let mapped = match &args[1] {
                    HirExpr::Global { name, .. } => self
                        .program
                        .find_function_by_name(name)
                        .map_or(ty, |f| f.ret),
                    _ => ty,
                };
                types.intern(&Type::Array { element: mapped })
            } else {
                types.intern(&Type::Array {
                    element: element_ty,
                })
            };
            let dest = self.fresh_local();
            self.push_temp_local(dest, result_ty);
            if mir_args.len() == 1 && is_string_typed_source(&args[0], types) {
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayFromString,
                    args: mir_args,
                    dest: Some(dest),
                    ty: result_ty,
                    target_ty: None,
                });
                return Some(MirExpr::Local(dest));
            }
            if mir_args.len() >= 2 && !matches!(&args[1], HirExpr::Global { .. }) {
                ctx.error(
                    "E0406",
                    "Array.from(arr, mapFn[, thisArg]) in AOT requires mapFn to be a known global function reference \
                     (a top-level fn or a non-capturing closure lifted by `lower_closures`); \
                     capturing closures and arbitrary local expressions are not supported",
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            if mir_args.len() == 3 {
                ctx.error(
                    "E0406",
                    "Array.from(arr, mapFn, thisArg) does not support thisArg in AOT \
                     (AOT closures have no `this` binding); use the 2-arg form Array.from(arr, mapFn)",
                    Span::new(0, 0),
                );
                return Some(MirExpr::Unit);
            }
            if mir_args.len() == 2 && is_string_typed_source(&args[0], types) {
                let string_ty = types.intern(&Type::String);
                let units_ty = types.intern(&Type::Array { element: string_ty });
                let units_dest = self.fresh_local();
                self.push_temp_local(units_dest, units_ty);
                let mut parts = mir_args.into_iter();
                let source = parts.next().expect("the source argument is present");
                let mapper = parts.next().expect("the mapper argument is present");
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayFromString,
                    args: vec![source],
                    dest: Some(units_dest),
                    ty: units_ty,
                    target_ty: None,
                });
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayFromMapped,
                    args: vec![MirExpr::Local(units_dest), mapper],
                    dest: Some(dest),
                    ty: result_ty,
                    target_ty: None,
                });
                return Some(MirExpr::Local(dest));
            }
            let op = if mir_args.len() == 2 {
                RuntimeOp::ArrayFromMapped
            } else {
                RuntimeOp::ArrayFrom
            };
            out.push(MirStmt::Runtime {
                op,
                args: mir_args,
                dest: Some(dest),
                ty: result_ty,
                target_ty: None,
            });
            return Some(MirExpr::Local(dest));
        }
        if let HirExpr::Field {
            owner: array_of_owner,
            field_name: array_of_field,
            ..
        } = inner.as_ref()
            && is_global_array_reference(array_of_owner)
            && array_of_field.as_str() == "of"
        {
            let alloc_id = self.fresh_local();
            self.push_temp_local(alloc_id, ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayCreate,
                args: Vec::new(),
                dest: Some(alloc_id),
                ty,
                target_ty: None,
            });
            for item_mir in mir_args {
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayPush,
                    args: vec![MirExpr::Local(alloc_id), item_mir],
                    dest: None,
                    ty: TypeId::from_raw(0),
                    target_ty: None,
                });
            }
            return Some(MirExpr::Local(alloc_id));
        }
        if let HirExpr::Field {
            owner: math_owner,
            field_name: math_field,
            span: math_span,
            ..
        } = inner.as_ref()
            && is_global_math_reference(math_owner)
        {
            let method = math_field.as_str();
            let op = math_runtime_op(method);
            if let Some(op) = op {
                let expected_arity = match op {
                    RuntimeOp::MathRandom => Some(0),
                    RuntimeOp::MathPow | RuntimeOp::MathAtan2 | RuntimeOp::MathImul => Some(2),
                    RuntimeOp::MathMax | RuntimeOp::MathMin | RuntimeOp::MathHypot => None,
                    _ => Some(1),
                };
                let arity_ok = match expected_arity {
                    Some(n) => mir_args.len() == n,
                    None => true,
                };
                if !arity_ok {
                    ctx.error(
                        "E0406",
                        format!(
                            "Math.{} requires exactly {} argument(s); got {}",
                            method,
                            expected_arity.expect("checked above"),
                            mir_args.len()
                        ),
                        *math_span,
                    );
                    return Some(MirExpr::Unit);
                }
                let mut coerced_args = Vec::with_capacity(mir_args.len());
                let label = format!("Math.{method}");
                for (index, (arg, arg_mir)) in args.iter().zip(mir_args).enumerate() {
                    let Some(coerced) =
                        self.coerce_math_arg_to_f64(arg, arg_mir, &label, index, types, ctx)
                    else {
                        return Some(MirExpr::Unit);
                    };
                    coerced_args.push(coerced);
                }
                let result_ty = types.intern(&Type::F64);
                let dest = self.fresh_local();
                self.push_temp_local(dest, result_ty);
                out.push(MirStmt::Runtime {
                    op,
                    args: coerced_args,
                    dest: Some(dest),
                    ty: result_ty,
                    target_ty: None,
                });
                return Some(MirExpr::Local(dest));
            }
            ctx.error(
                "E0406",
                format!(
                    "`Math.{method}` is not supported in this AOT target; supported methods are: \
                     {SUPPORTED_MATH_MEMBERS}; supported constants are: {SUPPORTED_MATH_CONSTANTS}"
                ),
                *math_span,
            );
            return Some(MirExpr::Unit);
        }
        if let HirExpr::Field {
            owner: string_owner,
            field_name: string_field,
            ..
        } = inner.as_ref()
            && is_global_string_reference(string_owner)
        {
            let op = match string_field.as_str() {
                "fromCharCode" => Some(RuntimeOp::StringFromCharCode),
                "fromCodePoint" => Some(RuntimeOp::StringFromCodePoint),
                _ => None,
            };
            if let Some(op) = op {
                let dest = self.fresh_local();
                self.push_temp_local(dest, ty);
                out.push(MirStmt::Runtime {
                    op,
                    args: mir_args,
                    dest: Some(dest),
                    ty,
                    target_ty: None,
                });
                return Some(MirExpr::Local(dest));
            }
        }
        if let HirExpr::Field {
            owner: has_own_owner,
            field_name: has_own_field,
            ..
        } = inner.as_ref()
            && has_own_field.as_str() == "hasOwnProperty"
            && mir_args.len() == 1
            && let Some(ty) = hir_expr_type_id(has_own_owner.as_ref())
            && let Some(&sid) = self
                .struct_ids
                .get(&ty)
                .or_else(|| shared_struct_ids.get(&ty))
        {
            let arg0 = &mir_args[0];
            if let MirExpr::String { id: key_atom, .. } = arg0 {
                let key = key_atom.clone();
                return Some(MirExpr::Bool(
                    self.field_id_lookup.contains_key(&(sid, key)),
                ));
            }
            ctx.error(
                "E0406",
                "obj.hasOwnProperty() in AOT requires a literal string key when receiver is a struct; \
                 dynamic keys on struct receivers are not supported",
                Span::new(0, 0),
            );
            return Some(MirExpr::Unit);
        }
        None
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_number_instance_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        recv: Option<MirExpr>,
        mir_args: &[MirExpr],
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let (owner, field_name, span) = indirect_method_field(callee)?;
        let method = field_name.as_str();
        let op = number_method_op(method)?;
        let optional_inner = optional_number_inner(owner, types);
        if !number_valued(owner, types) && optional_inner.is_none() {
            return None;
        }
        if mir_args.len() > 1 {
            ctx.error(
                "E0406",
                format!(
                    "Number.prototype.{method}() takes at most one argument; got {}",
                    mir_args.len()
                ),
                span,
            );
            return Some(MirExpr::Unit);
        }
        if let Some(argument) = args.first()
            && !number_valued(argument, types)
            && !matches!(argument, HirExpr::Undefined(_))
        {
            ctx.error(
                "E0406",
                format!(
                    "Number.prototype.{method}() in AOT requires a number-typed argument; \
                     string and other coercions of the radix/digits argument are not supported"
                ),
                span,
            );
            return Some(MirExpr::Unit);
        }
        let receiver = match recv {
            Some(recv) => recv,
            None => self.convert_expr(
                owner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
        };
        let string_ty = types.intern(&Type::String);
        let argument = present_arg(mir_args, 0);
        if let Some((inner, nullish)) = optional_inner {
            let bool_ty = types.intern(&Type::Bool);
            let dest = self.fresh_local();
            self.push_temp_local(dest, string_ty);
            out.push(MirStmt::Let {
                local: dest,
                ty: string_ty,
                init: None,
                mutable: true,
            });
            let inner_dest = self.fresh_local();
            self.push_temp_local(inner_dest, string_ty);
            let mut runtime_args = vec![MirExpr::UnwrapOptional {
                expr: Box::new(receiver.clone()),
                ty: inner,
            }];
            runtime_args.extend(argument);
            let missing = if nullish.null && !nullish.undefined {
                "null"
            } else {
                "undefined"
            };
            let error =
                format!("TypeError: Cannot read properties of {missing} (reading '{method}')");
            out.push(MirStmt::If {
                cond: MirExpr::IsSome {
                    expr: Box::new(receiver),
                    ty: bool_ty,
                },
                then_block: MirBlock {
                    stmts: vec![
                        MirStmt::Runtime {
                            op,
                            args: runtime_args,
                            dest: Some(inner_dest),
                            ty: string_ty,
                            target_ty: None,
                        },
                        MirStmt::Assign {
                            target: MirPlace::Local { id: dest },
                            value: MirExpr::Local(inner_dest),
                        },
                    ],
                },
                else_block: Some(MirBlock::with(MirStmt::Throw {
                    error: MirExpr::String {
                        id: Atom::from(error),
                        ty: string_ty,
                    },
                    error_ty: string_ty,
                })),
            });
            return Some(MirExpr::Local(dest));
        }
        let dest = self.fresh_local();
        self.push_temp_local(dest, string_ty);
        let mut runtime_args = vec![receiver];
        runtime_args.extend(argument);
        out.push(MirStmt::Runtime {
            op,
            args: runtime_args,
            dest: Some(dest),
            ty: string_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_generator_instance_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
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
            span: field_span,
            ..
        } = inner.as_ref()
        else {
            return None;
        };
        let field_span = *field_span;
        let owner_ty = owner.ty();
        let inner_ty = generator_inner_type(owner_ty, types)?;
        match field_name.as_str() {
            "next" => {
                if !args.is_empty() {
                    ctx.error(
                        "E0406",
                        format!(
                            "Generator.prototype.next() takes no arguments; got {}",
                            args.len()
                        ),
                        field_span,
                    );
                    return Some(MirExpr::Unit);
                }
                let owner_mir = self.convert_expr(
                    owner,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let dest = self.fresh_local();
                let result_ty = if matches!(
                    types.resolve(owner_ty),
                    Some(Type::Generator { is_async: true, .. })
                ) {
                    let yield_ty = types.intern(&Type::AsyncGenYield { inner: inner_ty });
                    types.intern(&Type::Promise {
                        ok: yield_ty,
                        err: None,
                    })
                } else {
                    types.intern(&Type::GeneratorResult { inner: inner_ty })
                };
                self.push_temp_local(dest, result_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::GeneratorNext,
                    args: vec![owner_mir],
                    dest: Some(dest),
                    ty: result_ty,
                    target_ty: None,
                });
                Some(MirExpr::Local(dest))
            }
            "return" | "throw" => {
                ctx.error(
                    GENERATOR_DIAG_DEFERRED_METHOD,
                    format!(
                        "Generator.prototype.{} is not supported in PR 7.8 MVP \
                         (deferred — use .next() and explicit done handling instead)",
                        field_name
                    ),
                    field_span,
                );
                Some(MirExpr::Unit)
            }
            _ => {
                ctx.error(
                    "E0406",
                    format!(
                        "method `{}` is not recognized on `Generator<{}>`; \
                         recognized methods are: `next`, `return`, `throw`",
                        field_name,
                        type_label(types, inner_ty),
                    ),
                    field_span,
                );
                Some(MirExpr::Unit)
            }
        }
    }
}

fn indirect_method_field(callee: &HirCallee) -> Option<(&HirExpr, &Atom, Span)> {
    let HirCallee::Indirect(inner) = callee else {
        return None;
    };
    match inner.as_ref() {
        HirExpr::Field {
            owner,
            field_name,
            span,
            ..
        } => Some((owner.as_ref(), field_name, *span)),
        _ => None,
    }
}

fn number_method_op(method: &str) -> Option<RuntimeOp> {
    match method {
        "toString" => Some(RuntimeOp::NumberToString),
        "toFixed" => Some(RuntimeOp::NumberToFixed),
        "toExponential" => Some(RuntimeOp::NumberToExponential),
        "toPrecision" => Some(RuntimeOp::NumberToPrecision),
        _ => None,
    }
}

pub(super) fn number_method_receiver<'a>(
    inner: &'a HirExpr,
    types: &TypeTable,
) -> Option<&'a HirExpr> {
    let HirExpr::Field {
        owner, field_name, ..
    } = inner
    else {
        return None;
    };
    number_method_op(field_name.as_str())?;
    (number_valued(owner, types) || optional_number_inner(owner, types).is_some())
        .then_some(owner.as_ref())
}

fn present_arg(mir_args: &[MirExpr], index: usize) -> Option<MirExpr> {
    mir_args
        .get(index)
        .filter(|argument| !matches!(argument, MirExpr::Unit))
        .cloned()
}

fn optional_number_inner(expr: &HirExpr, types: &TypeTable) -> Option<(TypeId, NullishKinds)> {
    if !expr.has_static_type() {
        return None;
    }
    let Type::Optional { inner, nullish } = types.resolve(expr.ty())? else {
        return None;
    };
    matches!(
        types.resolve(*inner),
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
    .then_some((*inner, *nullish))
}

fn number_valued(expr: &HirExpr, types: &TypeTable) -> bool {
    if is_numeric_type_for_array_len(expr, types) {
        return true;
    }
    match expr {
        HirExpr::Unary { op, expr, .. } => {
            matches!(op, HirUnaryOp::Neg | HirUnaryOp::BitNot) && number_valued(expr, types)
        }
        HirExpr::Binary { op, lhs, rhs, .. } => {
            matches!(
                op,
                HirBinaryOp::Add
                    | HirBinaryOp::Sub
                    | HirBinaryOp::Mul
                    | HirBinaryOp::Div
                    | HirBinaryOp::Mod
                    | HirBinaryOp::BitAnd
                    | HirBinaryOp::BitOr
                    | HirBinaryOp::BitXor
                    | HirBinaryOp::Shl
                    | HirBinaryOp::Shr
            ) && number_valued(lhs, types)
                && number_valued(rhs, types)
        }
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => number_valued(then_branch, types) && number_valued(else_branch, types),
        HirExpr::TypeAssertion { expr, .. } => number_valued(expr, types),
        _ => false,
    }
}
