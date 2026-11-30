use std::collections::HashMap;

use ts_aot_core::{Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirCallee, HirExpr, HirUnaryOp};
use ts_aot_ir_mir::{MirExpr, MirPlace, MirStmt, RuntimeOp, UnaryOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::{has_potential_side_effects, hir_expr_type_id};
use crate::hir_to_mir::converter::ExprConverter;
use crate::lower_generators::GENERATOR_DIAG_DEFERRED_METHOD;

use super::globals::{
    array_push_receiver, generator_inner_type, is_array_static_type, is_global_array_reference,
    is_global_math_reference, is_global_object_reference, is_global_reflect_reference,
    is_global_string_reference, is_string_typed_source, type_label,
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

    fn coerce_math_arg_to_f64(
        &self,
        arg: &HirExpr,
        mir: MirExpr,
        method: &str,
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
                    "Math.{method} argument {} must be a number; a nullish or boolean argument is \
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
                    "Math.{method} argument {} must be a number, but its type is `{}`; this AOT \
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

    pub(in crate::hir_to_mir::convert_expr) fn try_known_indirect_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        recv: Option<MirExpr>,
        mir_args: Vec<MirExpr>,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        _shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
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
        if let Some(recv_owner) = array_push_receiver(inner.as_ref(), types) {
            debug_assert!(
                recv.is_some(),
                "convert_call must pre-evaluate the push receiver before converting arguments"
            );
            let recv_mir = recv.unwrap_or_else(|| {
                self.convert_expr(
                    recv_owner,
                    out,
                    shared_struct_ids,
                    _shared_next_struct,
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
                _ => ty,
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
                for (index, (arg, arg_mir)) in args.iter().zip(mir_args).enumerate() {
                    let Some(coerced) =
                        self.coerce_math_arg_to_f64(arg, arg_mir, method, index, types, ctx)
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
