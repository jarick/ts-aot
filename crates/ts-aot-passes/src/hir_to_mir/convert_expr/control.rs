use std::collections::HashMap;

use ts_aot_core::{
    LocalId, NullishKinds, Span, StructId, Type, TypeId, TypeTable,
    numeric_array_element_coercion_allowed,
};
use ts_aot_ir_hir::{HirBinaryOp, HirExpr, HirUnaryOp};
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::binary::hir_expr_contains_call;
use crate::hir_to_mir::convert_expr::owner_is_array;
use crate::hir_to_mir::convert_expr::place::{mir_expr_to_place, mir_place_to_expr};
use crate::hir_to_mir::convert_expr::rebind::RebindContext;
use crate::hir_to_mir::convert_expr::util::{
    has_potential_side_effects, hir_expr_type_id, is_pure_place, mir_expr_ty,
};
use crate::hir_to_mir::converter::ExprConverter;
use crate::hir_to_mir::nullish::LOGICAL_DIAG;
use crate::hir_to_mir::ops::convert_binop;

fn integer_literal_value(expr: &HirExpr) -> Option<i128> {
    match expr {
        HirExpr::Int(value, _) => Some(*value),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => match expr.as_ref() {
            HirExpr::Int(value, _) => value.checked_neg(),
            _ => None,
        },
        HirExpr::TypeAssertion { expr, .. } => integer_literal_value(expr),
        _ => None,
    }
}

fn is_integer_element_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::U8 | Type::U16 | Type::U32 | Type::U64
    )
}

pub(crate) fn array_element_type_of(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Array { element }) => Some(*element),
        Some(Type::Optional { inner, .. }) => array_element_type_of(*inner, types),
        _ => None,
    }
}

fn is_numeric_arithmetic_op(op: HirBinaryOp) -> bool {
    matches!(
        op,
        HirBinaryOp::Add
            | HirBinaryOp::Sub
            | HirBinaryOp::Mul
            | HirBinaryOp::Div
            | HirBinaryOp::Mod
    )
}

fn is_numeric_scalar_ty(ty: TypeId, types: &TypeTable) -> bool {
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

fn is_numeric_arithmetic_operand(expr: &HirExpr, types: &TypeTable) -> bool {
    match expr {
        HirExpr::Int(..) | HirExpr::Float(..) => true,
        HirExpr::Binary { op, lhs, rhs, .. } if is_numeric_arithmetic_op(*op) => {
            is_numeric_arithmetic_operand(lhs, types) && is_numeric_arithmetic_operand(rhs, types)
        }
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => is_numeric_arithmetic_operand(expr, types),
        _ => hir_expr_type_id(expr).is_some_and(|ty| is_numeric_scalar_ty(ty, types)),
    }
}

fn is_numeric_arithmetic_expr(expr: &HirExpr, types: &TypeTable) -> bool {
    match expr {
        HirExpr::Binary { op, lhs, rhs, .. } if is_numeric_arithmetic_op(*op) => {
            is_numeric_arithmetic_operand(lhs, types) && is_numeric_arithmetic_operand(rhs, types)
        }
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => is_numeric_arithmetic_operand(expr, types),
        _ => false,
    }
}

fn is_float_valued_arithmetic(expr: &HirExpr, types: &TypeTable) -> bool {
    match expr {
        HirExpr::Float(..) => true,
        HirExpr::Int(..) => false,
        HirExpr::Binary { op, lhs, rhs, .. } if is_numeric_arithmetic_op(*op) => {
            matches!(op, HirBinaryOp::Div | HirBinaryOp::Mod)
                || is_float_valued_arithmetic(lhs, types)
                || is_float_valued_arithmetic(rhs, types)
        }
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => is_float_valued_arithmetic(expr, types),
        _ => matches!(
            hir_expr_type_id(expr).and_then(|ty| types.resolve(ty)),
            Some(Type::F32 | Type::F64)
        ),
    }
}

fn arithmetic_value_ty(expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
    (is_numeric_arithmetic_expr(expr, types) && is_float_valued_arithmetic(expr, types))
        .then(|| types.intern(&Type::F64))
}

pub(crate) fn integer_element_sink_allowed(
    value: &HirExpr,
    value_ty: TypeId,
    element_ty: TypeId,
    types: &TypeTable,
) -> bool {
    let Some(element) = types.resolve(element_ty) else {
        return true;
    };
    if !is_integer_element_type(element) {
        return true;
    }
    if let Some(literal) = integer_literal_value(value) {
        return super::binary::int_fits(literal, element);
    }
    if is_numeric_arithmetic_expr(value, types) {
        return true;
    }
    let Some(source) = types.resolve(value_ty) else {
        return true;
    };
    if source == element {
        return true;
    }
    numeric_array_element_coercion_allowed(source, element)
}

fn is_numeric_element_value(ty: &Type) -> bool {
    matches!(
        ty,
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
}

pub(crate) fn integer_array_literal_element_allowed(
    value: &HirExpr,
    value_ty: Option<TypeId>,
    element_ty: TypeId,
    types: &TypeTable,
) -> bool {
    let Some(element) = types.resolve(element_ty) else {
        return true;
    };
    if !is_integer_element_type(element) {
        return true;
    }
    if let Some(literal) = integer_literal_value(value) {
        return super::binary::int_fits(literal, element);
    }
    if integer_element_sink_allowed(
        value,
        value_ty.unwrap_or(TypeId::from_raw(0)),
        element_ty,
        types,
    ) {
        return true;
    }
    matches!(value, HirExpr::Local { .. })
        && value_ty
            .is_some_and(|source| types.resolve(source).is_some_and(is_numeric_element_value))
}

pub(crate) fn report_integer_element_mismatch(ctx: &mut PassContext, span: Span) -> bool {
    report_compat_error(
        ctx,
        "E0430",
        "this integer value cannot be stored in the array's integer element type: this AOT target \
         represents an array as one `Vec` of a single element type, so no element can be truncated \
         or reinterpreted and the generated crate would not compile. Use an element type that can \
         represent the value, or convert the value explicitly",
        span,
    )
}

pub(crate) fn constant_f64(expr: &HirExpr) -> Option<f64> {
    match expr {
        HirExpr::Int(value, _) => Some(*value as f64),
        HirExpr::Float(bits, _) => Some(f64::from_bits(*bits)),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => Some(-constant_f64(expr)?),
        HirExpr::Binary { op, lhs, rhs, .. } => {
            let left = constant_f64(lhs)?;
            let right = constant_f64(rhs)?;
            Some(match op {
                HirBinaryOp::Add => left + right,
                HirBinaryOp::Sub => left - right,
                HirBinaryOp::Mul => left * right,
                HirBinaryOp::Div => left / right,
                HirBinaryOp::Mod => left % right,
                HirBinaryOp::Exp => left.powf(right),
                _ => return None,
            })
        }
        HirExpr::TypeAssertion { expr, .. } => constant_f64(expr),
        _ => None,
    }
}

pub(crate) fn provable_negative_zero(value: &HirExpr) -> bool {
    constant_f64(value).is_some_and(|value| value == 0.0 && value.is_sign_negative())
}

pub(crate) fn integer_negation_operand<'a>(
    value: &'a HirExpr,
    types: &TypeTable,
) -> Option<&'a HirExpr> {
    let HirExpr::Unary {
        op: HirUnaryOp::Neg,
        expr,
        ..
    } = value
    else {
        return None;
    };
    match types.resolve(expr.ty()) {
        Some(
            Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64,
        ) => Some(expr),
        _ => None,
    }
}

pub(crate) fn negative_zero_sink_refused(
    value: &HirExpr,
    element_ty: TypeId,
    types: &TypeTable,
) -> bool {
    types
        .resolve(element_ty)
        .is_some_and(is_integer_element_type)
        && provable_negative_zero(value)
}

pub(crate) fn report_negative_zero_sink(ctx: &mut PassContext, span: Span) -> bool {
    report_compat_error(
        ctx,
        "E0430",
        "this value is negative zero, which the array's integer element type cannot represent: \
         JavaScript numbers keep the sign of a zero, an AOT integer element does not, and the \
         generated crate would silently store +0. Store the value in a `number[]` element, or \
         rewrite the value so its sign is explicit",
        span,
    )
}

fn condition_is_already_boolean(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        None | Some(Type::Bool | Type::Error | Type::GenericParam { .. } | Type::Union { .. })
    )
}

impl ExprConverter {
    pub(super) fn materialize_non_place(
        &mut self,
        non_place_mir: MirExpr,
        out: &mut Vec<MirStmt>,
    ) -> LocalId {
        let temp = self.fresh_local();
        let temp_ty = mir_expr_ty(&non_place_mir);
        self.push_temp_local(temp, temp_ty);
        out.push(MirStmt::Let {
            local: temp,
            ty: temp_ty,
            init: Some(non_place_mir),
            mutable: false,
        });
        temp
    }

    fn convert_accessor_receiver(
        &mut self,
        owner: &HirExpr,
        is_static: bool,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        if is_static {
            return None;
        }
        let recv = self.convert_expr(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        if is_pure_place(&recv) {
            Some(recv)
        } else {
            Some(MirExpr::Local(self.materialize_non_place(recv, out)))
        }
    }

    pub(crate) fn convert_condition(
        &mut self,
        cond: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let value = self.convert_expr(cond, out, shared_struct_ids, shared_next_struct, types, ctx);
        self.condition_from_value(cond, value, out, types)
    }

    pub(super) fn condition_from_value(
        &mut self,
        cond: &HirExpr,
        value: MirExpr,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        let Some(cond_ty) = self
            .expr_type(cond, types)
            .or_else(|| hir_expr_type_id(cond))
        else {
            return value;
        };
        if condition_is_already_boolean(cond_ty, types) {
            return value;
        }
        let temp = self.fresh_local();
        self.push_temp_local(temp, cond_ty);
        out.push(MirStmt::Let {
            local: temp,
            ty: cond_ty,
            init: Some(value),
            mutable: false,
        });
        let value = MirExpr::Local(temp);
        self.truthy_condition(&value, cond_ty, out, types)
            .unwrap_or(value)
    }

    pub(super) fn convert_ternary(
        &mut self,
        cond: &HirExpr,
        then_branch: &HirExpr,
        else_branch: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let cond_mir = self.convert_without_expected(
            cond,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let cond_mir = self.condition_from_value(cond, cond_mir, out, types);
        let mut then_stmts: Vec<MirStmt> = Vec::new();
        let then_value = self.convert_expr(
            then_branch,
            &mut then_stmts,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let mut else_stmts: Vec<MirStmt> = Vec::new();
        let else_value = self.convert_expr(
            else_branch,
            &mut else_stmts,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let then_ty = self
            .expr_type(then_branch, types)
            .or_else(|| self.mir_expr_static_ty(&then_value, types));
        let else_ty = self
            .expr_type(else_branch, types)
            .or_else(|| self.mir_expr_static_ty(&else_value, types));
        let dest_ty = if matches!(types.resolve(ty), None | Some(Type::Error)) {
            self.joined_branch_ty(then_branch, else_branch, then_ty, else_ty, ty, types, ctx)
        } else {
            ty
        };
        let dest = self.fresh_local();
        self.push_temp_local(dest, dest_ty);
        out.push(MirStmt::Let {
            local: dest,
            ty: dest_ty,
            init: None,
            mutable: true,
        });
        then_stmts.push(MirStmt::Assign {
            target: MirPlace::Local { id: dest },
            value: cast_numeric_branch_to_dest(then_value, then_ty, dest_ty, types),
        });
        else_stmts.push(MirStmt::Assign {
            target: MirPlace::Local { id: dest },
            value: cast_numeric_branch_to_dest(else_value, else_ty, dest_ty, types),
        });
        out.push(MirStmt::If {
            cond: cond_mir,
            then_block: MirBlock { stmts: then_stmts },
            else_block: Some(MirBlock { stmts: else_stmts }),
        });
        MirExpr::Local(dest)
    }

    #[allow(clippy::too_many_arguments)]
    fn joined_branch_ty(
        &self,
        then_branch: &HirExpr,
        else_branch: &HirExpr,
        then_ty: Option<TypeId>,
        else_ty: Option<TypeId>,
        fallback: TypeId,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> TypeId {
        if is_nullish_branch(then_branch) || is_nullish_branch(else_branch) {
            let literal = if is_nullish_branch(then_branch) {
                then_branch
            } else {
                else_branch
            };
            let other = if is_nullish_branch(then_branch) {
                else_ty
            } else {
                then_ty
            };
            let candidate = other.map(|other| self.nullable_of(other, literal, types));
            if let Some(expected) = self.expected_ty
                && !matches!(types.resolve(expected), None | Some(Type::Error))
                && is_nullable(types.resolve(expected), types)
            {
                let union_expected = matches!(types.resolve(expected), Some(Type::Union { .. }));
                if union_expected {
                    if let Some(candidate) = candidate {
                        if branch_matches_expected(expected, candidate, types) {
                            return candidate;
                        }
                        ctx.error(
                            "E0414",
                            "cannot unify the branch types of this conditional expression with \
                             the nullable union type it is written into; add an explicit type \
                             annotation"
                                .to_owned(),
                            then_branch.span(),
                        );
                        return candidate;
                    }
                } else {
                    if candidate
                        .is_none_or(|candidate| branch_matches_expected(expected, candidate, types))
                    {
                        return expected;
                    }
                    ctx.error(
                        "E0414",
                        "cannot unify the branch types of this conditional expression with the \
                         nullable type it is written into; add an explicit type annotation"
                            .to_owned(),
                        then_branch.span(),
                    );
                    return expected;
                }
            }
            if let Some(candidate) = candidate {
                return candidate;
            }
        }
        if let Some(expected) = self.expected_ty {
            let payload = optional_payload_ty(expected, types).unwrap_or(expected);
            if matches!(types.resolve(payload), Some(Type::Array { .. }))
                && let (Some(then_ty), Some(else_ty)) = (then_ty, else_ty)
                && array_element_ty(then_ty, types).is_some()
                && array_element_ty(else_ty, types).is_some()
                && !array_element_category_mismatch(then_ty, payload, types)
                && !array_element_category_mismatch(else_ty, payload, types)
            {
                return expected;
            }
        }
        match (then_ty, else_ty) {
            (Some(a), Some(b)) => match self.join_expr_types(a, b, types) {
                Some(joined) => joined,
                None => {
                    ctx.error(
                        "E0414",
                        "cannot unify the branch types of this conditional expression; add \
                         an explicit type annotation"
                            .to_owned(),
                        Span::new(0, 0),
                    );
                    fallback
                }
            },
            _ => {
                ctx.error(
                    "E0414",
                    "cannot determine the result type of this conditional expression from its \
                     branches; add an explicit type annotation"
                        .to_owned(),
                    Span::new(0, 0),
                );
                fallback
            }
        }
    }

    fn nullable_of(&self, other: TypeId, literal: &HirExpr, types: &mut TypeTable) -> TypeId {
        let nullish = match literal {
            HirExpr::Null(_) => NullishKinds::NULL_ONLY,
            _ => NullishKinds::UNDEFINED_ONLY,
        };
        if let Some(Type::Optional {
            inner,
            nullish: existing,
        }) = types.resolve(other).cloned()
        {
            return types.intern(&Type::Optional {
                inner,
                nullish: NullishKinds {
                    null: existing.null || nullish.null,
                    undefined: existing.undefined || nullish.undefined,
                },
            });
        }
        if is_nullable(types.resolve(other), types) {
            return other;
        }
        types.intern(&Type::Optional {
            inner: other,
            nullish,
        })
    }

    pub(super) fn convert_sequence(
        &mut self,
        exprs: &[HirExpr],
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let Some((last, rest)) = exprs.split_last() {
            for e in rest {
                let mir =
                    self.convert_expr(e, out, shared_struct_ids, shared_next_struct, types, ctx);
                if has_potential_side_effects(&mir) {
                    out.push(MirStmt::Expr(mir));
                }
            }
            self.convert_expr(last, out, shared_struct_ids, shared_next_struct, types, ctx)
        } else {
            MirExpr::Unit
        }
    }

    fn array_element_target_ty(&self, target: &HirExpr, types: &TypeTable) -> Option<TypeId> {
        let HirExpr::Index { owner, .. } = target else {
            return None;
        };
        array_element_type_of(hir_expr_type_id(owner)?, types)
    }

    fn assignment_target_ty(
        &self,
        target: &HirExpr,
        fallback: TypeId,
        types: &TypeTable,
    ) -> TypeId {
        if let HirExpr::Global { name, ty, .. } = target
            && matches!(types.resolve(*ty), Some(Type::Error))
            && let Some(decl_ty) = self.global_decl_type(name)
        {
            return decl_ty;
        }
        let declared = hir_expr_type_id(target).unwrap_or(fallback);
        if !matches!(types.resolve(declared), None | Some(Type::Error)) {
            return declared;
        }
        if let HirExpr::Local { id, .. } = target
            && let Some(local_ty) = self
                .local_map
                .get(id)
                .and_then(|mapped| self.local_tys.get(mapped))
                .copied()
            && !matches!(types.resolve(local_ty), None | Some(Type::Error))
        {
            return local_ty;
        }
        declared
    }

    pub(super) fn convert_assignment(
        &mut self,
        target: &HirExpr,
        value: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let HirExpr::Field {
            owner, field_name, ..
        } = target
            && let Some((setter_fid, value_ty, is_static)) =
                self.resolve_accessor_setter(owner, field_name, shared_struct_ids, types)
        {
            let rhs_ty = hir_expr_type_id(value).unwrap_or(ty);
            if !check_assignment_value(value, rhs_ty, value_ty, types, target.span(), ctx, self) {
                return MirExpr::Unit;
            }
            let receiver = self.convert_accessor_receiver(
                owner,
                is_static,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let value_mir = self.convert_expr(
                value,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let value_temp = self.fresh_local();
            self.push_temp_local(value_temp, value_ty);
            let needs_cast = rhs_ty != value_ty
                && matches!(types.resolve(value_ty), Some(t) if is_primitive_cast_target(t))
                && matches!(types.resolve(rhs_ty), Some(t) if is_primitive_cast_target(t));
            let init = if needs_cast {
                MirExpr::Cast {
                    expr: Box::new(value_mir),
                    ty: value_ty,
                }
            } else {
                value_mir
            };
            out.push(MirStmt::Let {
                local: value_temp,
                ty: value_ty,
                init: Some(init),
                mutable: false,
            });
            let mut args = Vec::new();
            if let Some(receiver) = receiver {
                args.push(receiver);
            }
            args.push(MirExpr::Local(value_temp));
            out.push(MirStmt::Expr(MirExpr::Call {
                callee: setter_fid,
                args,
                ty: types.intern(&Type::Void),
            }));
            return MirExpr::Local(value_temp);
        }
        if let Some(mir) = self.convert_array_length_assignment(
            target,
            value,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if self.index_write_may_reassign_receiver(target, Some(value), types) {
            self.reject_reassignable_index_receiver(target, ctx);
            return MirExpr::Unit;
        }
        let rhs_ty = hir_expr_type_id(value).unwrap_or(ty);
        let target_ty = self.assignment_target_ty(target, ty, types);
        if let Some(element_ty) = self.array_element_target_ty(target, types)
            && !integer_element_sink_allowed(value, rhs_ty, element_ty, types)
        {
            report_integer_element_mismatch(ctx, value.span());
            return MirExpr::Unit;
        }
        if let Some(element_ty) = self.array_element_target_ty(target, types)
            && negative_zero_sink_refused(value, element_ty, types)
        {
            report_negative_zero_sink(ctx, value.span());
            return MirExpr::Unit;
        }
        if !check_assignment_value(value, rhs_ty, target_ty, types, target.span(), ctx, self) {
            return MirExpr::Unit;
        }
        let value_ty = match types.resolve(rhs_ty) {
            Some(Type::Error) => arithmetic_value_ty(value, types).unwrap_or(target_ty),
            _ => rhs_ty,
        };
        let integer_element_target = self
            .array_element_target_ty(target, types)
            .filter(|element| types.resolve(*element).is_some_and(is_integer_element_type))
            .is_some();
        let negated_integer_operand = integer_element_target
            .then(|| integer_negation_operand(value, types))
            .flatten();
        let value_ty = if negated_integer_operand.is_some() {
            types.intern(&Type::F64)
        } else {
            value_ty
        };
        let target_mir = self.convert_expr(
            target,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let target_place = mir_expr_to_place(target_mir, ctx, |non_place_mir| {
            self.materialize_non_place(non_place_mir, out)
        });
        let mut value_mir = match negated_integer_operand {
            Some(operand) => {
                let operand_mir = self.convert_expr(
                    operand,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                MirExpr::Unary {
                    op: ts_aot_ir_mir::UnaryOp::Neg,
                    expr: Box::new(MirExpr::Cast {
                        expr: Box::new(operand_mir),
                        ty: value_ty,
                    }),
                    ty: value_ty,
                }
            }
            None => self.convert_expr(
                value,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
        };
        if matches!(value_mir, MirExpr::Null { .. }) && is_nullable(types.resolve(target_ty), types)
        {
            value_mir = MirExpr::Null { ty: target_ty };
        }
        let null_typed_to_target = matches!(value_mir, MirExpr::Null { ty } if ty == target_ty);
        let value_temp = self.fresh_local();
        let float_into_integer_element = self
            .array_element_target_ty(target, types)
            .is_some_and(|element| types.resolve(element).is_some_and(is_integer_element_type))
            && integer_literal_value(value).is_none()
            && matches!(types.resolve(value_ty), Some(Type::F32 | Type::F64));
        let needs_cast = !float_into_integer_element
            && value_ty != target_ty
            && matches!(types.resolve(target_ty), Some(t) if is_primitive_cast_target(t))
            && matches!(types.resolve(value_ty), Some(t) if is_primitive_cast_target(t));
        let init_expr = if needs_cast {
            MirExpr::Cast {
                expr: Box::new(value_mir),
                ty: target_ty,
            }
        } else {
            value_mir
        };
        let declared_ty = if needs_cast || null_typed_to_target {
            target_ty
        } else {
            value_ty
        };
        self.push_temp_local(value_temp, declared_ty);
        out.push(MirStmt::Let {
            local: value_temp,
            ty: declared_ty,
            init: Some(init_expr),
            mutable: false,
        });
        if let Some(place) = target_place {
            out.push(MirStmt::Assign {
                target: place,
                value: MirExpr::Local(value_temp),
            });
        }
        MirExpr::Local(value_temp)
    }

    fn array_length_owner<'a>(
        &self,
        target: &'a HirExpr,
        types: &TypeTable,
    ) -> Option<&'a HirExpr> {
        let HirExpr::Field {
            owner, field_name, ..
        } = target
        else {
            return None;
        };
        if field_name.as_str() != "length" {
            return None;
        }
        let owner_ty = match owner.as_ref() {
            HirExpr::Global { name, .. } => self.global_decl_type(name),
            _ => hir_expr_type_id(owner),
        }?;
        matches!(types.resolve(owner_ty), Some(Type::Array { .. })).then_some(owner.as_ref())
    }

    fn convert_array_length_receiver(
        &mut self,
        owner: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let receiver = self.convert_expr(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        if is_pure_place(&receiver) {
            receiver
        } else {
            MirExpr::Local(self.materialize_non_place(receiver, out))
        }
    }

    fn array_length_write_may_reassign_receiver(
        &self,
        owner: &HirExpr,
        value: &HirExpr,
        types: &TypeTable,
    ) -> bool {
        let owner_ty = match owner {
            HirExpr::Global { name, .. } => self
                .global_decl_type(name)
                .or_else(|| hir_expr_type_id(owner)),
            _ => hir_expr_type_id(owner),
        };
        if !owner_ty.is_some_and(|ty| owner_is_array(ty, types)) {
            return false;
        }
        let (program, name_to_function, function_globals) = self.rebind_sources();
        let rebind_ctx = RebindContext {
            program: &program,
            name_to_function: &name_to_function,
            function_globals: &function_globals,
            types,
            self_param: self.self_param,
        };
        self.rebind_facts
            .write_may_reassign_receiver(owner, value, &rebind_ctx)
    }

    fn reject_reassignable_length_receiver(&self, target: &HirExpr, ctx: &mut PassContext) {
        ctx.error(
            "E0516",
            "an expression on the right-hand side of this array `length` update may reassign the \
             array the receiver denotes: JavaScript reads the receiver and its `length` before it \
             evaluates the right-hand side and writes the new length back to the array it read, \
             and this AOT target represents an array as a value, so once the right-hand side \
             reassigns the receiver the update has no sound emission; bind the array into a local \
             before the update (`const arr = receiver; arr.length -= n;`), which writes the array \
             read before the right-hand side"
                .to_owned(),
            target.span(),
        );
    }

    fn convert_array_length_assignment(
        &mut self,
        target: &HirExpr,
        value: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let owner = self.array_length_owner(target, types)?;
        if self.array_length_write_may_reassign_receiver(owner, value, types) {
            self.reject_reassignable_length_receiver(target, ctx);
            return Some(MirExpr::Unit);
        }
        let length_ty = types.intern(&Type::F64);
        let rhs_ty = hir_expr_type_id(value).unwrap_or(length_ty);
        if !check_assignment_value(value, rhs_ty, length_ty, types, target.span(), ctx, self) {
            return Some(MirExpr::Unit);
        }
        let receiver = self.convert_array_length_receiver(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let value_mir = self.convert_expr(
            value,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let value_temp = self.fresh_local();
        self.push_temp_local(value_temp, length_ty);
        out.push(MirStmt::Let {
            local: value_temp,
            ty: length_ty,
            init: Some(value_mir),
            mutable: false,
        });
        let dest = self.fresh_local();
        self.push_temp_local(dest, length_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArraySetLen,
            args: vec![receiver, MirExpr::Local(value_temp)],
            dest: Some(dest),
            ty: length_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    fn convert_array_length_compound_update(
        &mut self,
        target: &HirExpr,
        op: HirBinaryOp,
        rhs: &HirExpr,
        post: bool,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let owner = self.array_length_owner(target, types)?;
        if self.array_length_write_may_reassign_receiver(owner, rhs, types) {
            self.reject_reassignable_length_receiver(target, ctx);
            return Some(MirExpr::Unit);
        }
        if matches!(
            op,
            HirBinaryOp::Coalesce | HirBinaryOp::And | HirBinaryOp::Or
        ) {
            ctx.error(
                LOGICAL_DIAG,
                "an array's `length` cannot be assigned conditionally: `length` is a computed \
                 property, so a logical compound assignment to it has no place to write",
                target.span(),
            );
            return Some(MirExpr::Unit);
        }
        let length_ty = types.intern(&Type::F64);
        let rhs_ty = hir_expr_type_id(rhs).unwrap_or(length_ty);
        if !check_assignment_value(rhs, rhs_ty, length_ty, types, target.span(), ctx, self) {
            return Some(MirExpr::Unit);
        }
        let receiver = self.convert_array_length_receiver(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let old_temp = self.fresh_local();
        self.push_temp_local(old_temp, length_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArrayLen,
            args: vec![receiver.clone()],
            dest: Some(old_temp),
            ty: length_ty,
            target_ty: None,
        });
        let rhs_mir =
            self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let new_temp = self.fresh_local();
        self.push_temp_local(new_temp, length_ty);
        out.push(MirStmt::Let {
            local: new_temp,
            ty: length_ty,
            init: Some(MirExpr::Binary {
                op: convert_binop(op, ctx),
                left: Box::new(MirExpr::Local(old_temp)),
                right: Box::new(rhs_mir),
                ty: length_ty,
            }),
            mutable: false,
        });
        let dest = self.fresh_local();
        self.push_temp_local(dest, length_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArraySetLen,
            args: vec![receiver, MirExpr::Local(new_temp)],
            dest: Some(dest),
            ty: length_ty,
            target_ty: None,
        });
        Some(if post {
            MirExpr::Local(old_temp)
        } else {
            MirExpr::Local(dest)
        })
    }

    fn index_write_may_reassign_receiver(
        &self,
        target: &HirExpr,
        value: Option<&HirExpr>,
        types: &TypeTable,
    ) -> bool {
        let HirExpr::Index { owner, index, .. } = target else {
            return false;
        };
        if value.is_none() && !hir_expr_contains_call(index) {
            return false;
        }
        let owner_ty = match owner.as_ref() {
            HirExpr::Global { name, .. } => self
                .global_decl_type(name)
                .or_else(|| hir_expr_type_id(owner)),
            _ => hir_expr_type_id(owner),
        };
        if !owner_ty.is_some_and(|ty| owner_is_array(ty, types)) {
            return false;
        }
        let (program, name_to_function, function_globals) = self.rebind_sources();
        let rebind_ctx = RebindContext {
            program: &program,
            name_to_function: &name_to_function,
            function_globals: &function_globals,
            types,
            self_param: self.self_param,
        };
        self.rebind_facts
            .index_write_may_reassign(owner, index, value, &rebind_ctx)
    }

    fn reject_reassignable_index_receiver(&self, target: &HirExpr, ctx: &mut PassContext) {
        ctx.error(
            "E0516",
            "an expression in this array update may reassign the array the receiver denotes: \
             JavaScript reads the receiver before it evaluates the index and the right-hand side, \
             and this AOT target represents an array as a value, so once that expression reassigns \
             the receiver its binding no longer denotes the array the update must write and the \
             update has no sound emission. Bind the receiver into a local before the update \
             (`const arr = receiver; arr[i] = v;`), which writes the array read before that \
             expression and is the order this target can represent; reading the receiver back \
             after it (`const i = f(); arr[i] = v;`) matches node only while no other binding \
             observes the array the expression assigned, because an array assignment in this \
             target copies the array instead of sharing it"
                .to_owned(),
            target.span(),
        );
    }

    pub(super) fn convert_compound_update(
        &mut self,
        target: &HirExpr,
        op: HirBinaryOp,
        rhs: &HirExpr,
        post: bool,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let Some(mir) = self.convert_accessor_compound_update(
            target,
            op,
            rhs,
            post,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.convert_array_length_compound_update(
            target,
            op,
            rhs,
            post,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }

        if self.index_write_may_reassign_receiver(target, Some(rhs), types) {
            self.reject_reassignable_index_receiver(target, ctx);
            return MirExpr::Unit;
        }

        let target_ty = self.assignment_target_ty(target, ty, types);
        let rhs_ty = hir_expr_type_id(rhs).unwrap_or(ty);
        if !check_assignment_value(rhs, rhs_ty, target_ty, types, target.span(), ctx, self) {
            return MirExpr::Unit;
        }

        let target_mir = self.convert_expr(
            target,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let target_place = mir_expr_to_place(target_mir, ctx, |non_place_mir| {
            self.materialize_non_place(non_place_mir, out)
        });

        let Some(place) = target_place else {
            return MirExpr::Unit;
        };

        let place = self.ensure_place_pure_components(place, out);

        let old_temp = self.fresh_local();
        self.push_temp_local(old_temp, target_ty);
        let load_expr = mir_place_to_expr(place.clone());
        out.push(MirStmt::Let {
            local: old_temp,
            ty: target_ty,
            init: Some(load_expr),
            mutable: false,
        });

        if op == HirBinaryOp::Exp
            && matches!(
                types.resolve(target_ty),
                Some(t) if is_primitive_cast_target(t) || matches!(t, Type::BigInt)
            )
        {
            let Some(new_value) = self.convert_compound_pow(
                MirExpr::Local(old_temp),
                target_ty,
                rhs,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ) else {
                return MirExpr::Unit;
            };
            out.push(MirStmt::Assign {
                target: place,
                value: new_value.clone(),
            });
            return new_value;
        }

        if !post
            && matches!(
                op,
                HirBinaryOp::Coalesce | HirBinaryOp::And | HirBinaryOp::Or
            )
        {
            let old_value = MirExpr::Local(old_temp);
            let lhs_ty = self.mir_expr_static_ty(&old_value, types);
            let lowered = match op {
                HirBinaryOp::Coalesce => Some(self.convert_coalesce_operand(
                    old_value,
                    lhs_ty,
                    target.span(),
                    rhs,
                    ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                    None,
                )),
                _ => self.convert_operand_logical_lowered(
                    op,
                    old_value,
                    None,
                    lhs_ty,
                    target.span(),
                    rhs,
                    self.expected_ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                    None,
                ),
            };
            let Some(lowered) = lowered else {
                ctx.error(
                    LOGICAL_DIAG,
                    format!(
                        "the `{}` compound update cannot be lowered without evaluating its \
                         right-hand side eagerly",
                        match op {
                            HirBinaryOp::Coalesce => "??=",
                            HirBinaryOp::And => "&&=",
                            _ => "||=",
                        }
                    ),
                    target.span(),
                );
                return MirExpr::Unit;
            };
            let value = match lowered {
                MirExpr::Local(_) => lowered,
                other => MirExpr::Local(self.materialize_non_place(other, out)),
            };
            out.push(MirStmt::Assign {
                target: place,
                value: value.clone(),
            });
            return value;
        }

        let element_ty = self.array_element_target_ty(target, types);
        if let Some(element) = element_ty
            && !integer_element_sink_allowed(rhs, rhs_ty, element, types)
        {
            report_integer_element_mismatch(ctx, target.span());
            return MirExpr::Unit;
        }
        let rhs_value_ty = arithmetic_value_ty(rhs, types).unwrap_or(rhs_ty);
        let float_into_integer_element = element_ty
            .is_some_and(|element| types.resolve(element).is_some_and(is_integer_element_type))
            && (matches!(op, HirBinaryOp::Div | HirBinaryOp::Mod)
                || (integer_literal_value(rhs).is_none()
                    && matches!(types.resolve(rhs_value_ty), Some(Type::F32 | Type::F64))));

        let rhs_mir =
            self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);

        let needs_rhs_cast = !float_into_integer_element
            && rhs_ty != target_ty
            && matches!(types.resolve(target_ty), Some(t) if is_primitive_cast_target(t))
            && matches!(types.resolve(rhs_ty), Some(t) if is_primitive_cast_target(t));
        let arithmetic_ty = if float_into_integer_element {
            types.intern(&Type::F64)
        } else {
            target_ty
        };
        let rhs_for_binop = if float_into_integer_element {
            MirExpr::Cast {
                expr: Box::new(rhs_mir),
                ty: arithmetic_ty,
            }
        } else if needs_rhs_cast {
            MirExpr::Cast {
                expr: Box::new(rhs_mir),
                ty: target_ty,
            }
        } else {
            rhs_mir
        };
        let left_for_binop = if float_into_integer_element {
            MirExpr::Cast {
                expr: Box::new(MirExpr::Local(old_temp)),
                ty: arithmetic_ty,
            }
        } else {
            MirExpr::Local(old_temp)
        };

        if post {
            let new_temp = self.fresh_local();
            self.push_temp_local(new_temp, arithmetic_ty);
            let post_new_value = MirExpr::Binary {
                op: convert_binop(op, ctx),
                left: Box::new(left_for_binop),
                right: Box::new(rhs_for_binop),
                ty: arithmetic_ty,
            };
            out.push(MirStmt::Let {
                local: new_temp,
                ty: arithmetic_ty,
                init: Some(post_new_value),
                mutable: false,
            });
            out.push(MirStmt::Assign {
                target: place,
                value: MirExpr::Local(new_temp),
            });
            MirExpr::Local(old_temp)
        } else {
            let new_temp = self.fresh_local();
            self.push_temp_local(new_temp, arithmetic_ty);
            let new_value = MirExpr::Binary {
                op: convert_binop(op, ctx),
                left: Box::new(left_for_binop),
                right: Box::new(rhs_for_binop),
                ty: arithmetic_ty,
            };
            out.push(MirStmt::Let {
                local: new_temp,
                ty: arithmetic_ty,
                init: Some(new_value),
                mutable: false,
            });
            out.push(MirStmt::Assign {
                target: place,
                value: MirExpr::Local(new_temp),
            });
            MirExpr::Local(new_temp)
        }
    }

    fn convert_accessor_compound_update(
        &mut self,
        target: &HirExpr,
        op: HirBinaryOp,
        rhs: &HirExpr,
        post: bool,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let HirExpr::Field {
            owner, field_name, ..
        } = target
        else {
            return None;
        };
        let getter = self.resolve_accessor_getter(owner, field_name, shared_struct_ids, types, ty);
        let setter = self.resolve_accessor_setter(owner, field_name, shared_struct_ids, types);
        let ((getter_fid, getter_ret_ty, is_static), (setter_fid, value_ty, setter_static)) =
            match (getter, setter) {
                (Some(getter), Some(setter)) => (getter, setter),
                (Some(_), None) => {
                    ctx.error(
                        "E0411",
                        format!(
                            "accessor `{field_name}` is read-only: a compound update requires \
                             both a getter and a setter"
                        ),
                        target.span(),
                    );
                    return Some(MirExpr::Unit);
                }
                (None, Some(_)) => {
                    ctx.error(
                        "E0412",
                        format!(
                            "accessor `{field_name}` is write-only: a compound update requires \
                             both a getter and a setter"
                        ),
                        target.span(),
                    );
                    return Some(MirExpr::Unit);
                }
                (None, None) => return None,
            };
        debug_assert_eq!(
            is_static, setter_static,
            "accessor getter and setter must agree on static-ness"
        );

        let rhs_ty = hir_expr_type_id(rhs).unwrap_or(ty);
        if !check_assignment_value(rhs, rhs_ty, value_ty, types, target.span(), ctx, self) {
            return Some(MirExpr::Unit);
        }

        let receiver = self.convert_accessor_receiver(
            owner,
            is_static,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );

        let old_temp = self.fresh_local();
        self.push_temp_local(old_temp, getter_ret_ty);
        let mut getter_args = Vec::new();
        if let Some(recv) = &receiver {
            getter_args.push(recv.clone());
        }
        out.push(MirStmt::Let {
            local: old_temp,
            ty: getter_ret_ty,
            init: Some(MirExpr::Call {
                callee: getter_fid,
                args: getter_args,
                ty: getter_ret_ty,
            }),
            mutable: false,
        });

        if matches!(
            op,
            HirBinaryOp::Coalesce | HirBinaryOp::And | HirBinaryOp::Or
        ) {
            let operator = match op {
                HirBinaryOp::Coalesce => "??=",
                HirBinaryOp::And => "&&=",
                _ => "||=",
            };
            let old_value = MirExpr::Local(old_temp);
            let lhs_ty = self.mir_expr_static_ty(&old_value, types);
            let lowered = match op {
                HirBinaryOp::Coalesce => Some(self.convert_coalesce_operand(
                    old_value,
                    lhs_ty,
                    target.span(),
                    rhs,
                    value_ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                    Some((setter_fid, receiver.clone().into_iter().collect(), value_ty)),
                )),
                _ => self.convert_operand_logical_lowered(
                    op,
                    old_value,
                    None,
                    lhs_ty,
                    target.span(),
                    rhs,
                    Some(value_ty),
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                    Some((setter_fid, receiver.clone().into_iter().collect(), value_ty)),
                ),
            };
            let Some(lowered) = lowered else {
                ctx.error(
                    LOGICAL_DIAG,
                    format!(
                        "the `{operator}` compound update of accessor `{field_name}` cannot be \
                         lowered without evaluating its right-hand side eagerly"
                    ),
                    target.span(),
                );
                return Some(MirExpr::Unit);
            };
            return Some(if post {
                MirExpr::Local(old_temp)
            } else {
                lowered
            });
        }

        let rhs_mir =
            self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let needs_rhs_cast = rhs_ty != value_ty
            && matches!(types.resolve(value_ty), Some(t) if is_primitive_cast_target(t))
            && matches!(types.resolve(rhs_ty), Some(t) if is_primitive_cast_target(t));
        let rhs_for_binop = if needs_rhs_cast {
            MirExpr::Cast {
                expr: Box::new(rhs_mir),
                ty: value_ty,
            }
        } else {
            rhs_mir
        };
        let needs_old_cast = getter_ret_ty != value_ty
            && matches!(types.resolve(value_ty), Some(t) if is_primitive_cast_target(t))
            && matches!(types.resolve(getter_ret_ty), Some(t) if is_primitive_cast_target(t));
        let old_for_binop = if needs_old_cast {
            MirExpr::Cast {
                expr: Box::new(MirExpr::Local(old_temp)),
                ty: value_ty,
            }
        } else {
            MirExpr::Local(old_temp)
        };

        let new_temp = self.fresh_local();
        self.push_temp_local(new_temp, value_ty);
        out.push(MirStmt::Let {
            local: new_temp,
            ty: value_ty,
            init: Some(MirExpr::Binary {
                op: convert_binop(op, ctx),
                left: Box::new(old_for_binop),
                right: Box::new(rhs_for_binop),
                ty: value_ty,
            }),
            mutable: false,
        });

        let mut setter_args = Vec::new();
        if let Some(recv) = receiver {
            setter_args.push(recv);
        }
        setter_args.push(MirExpr::Local(new_temp));
        out.push(MirStmt::Expr(MirExpr::Call {
            callee: setter_fid,
            args: setter_args,
            ty: types.intern(&Type::Void),
        }));

        if post {
            Some(MirExpr::Local(old_temp))
        } else {
            Some(MirExpr::Local(new_temp))
        }
    }
}

pub(super) fn cast_numeric_branch_to_dest(
    value: MirExpr,
    branch_ty: Option<TypeId>,
    dest_ty: TypeId,
    types: &TypeTable,
) -> MirExpr {
    let Some(branch_ty) = branch_ty else {
        return value;
    };
    if branch_ty == dest_ty {
        return value;
    }
    if matches!(types.resolve(branch_ty), Some(t) if is_primitive_cast_target(t))
        && matches!(types.resolve(dest_ty), Some(t) if is_primitive_cast_target(t))
    {
        return MirExpr::Cast {
            expr: Box::new(value),
            ty: dest_ty,
        };
    }
    value
}

fn is_primitive_cast_target(ty: &Type) -> bool {
    matches!(
        ty,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeCategory {
    Numeric,
    String,
    Bool,
    BigInt,
    Void,
    Null,
    Other,
}

fn classify(ty: Option<&Type>) -> TypeCategory {
    match ty {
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
            | Type::F64,
        ) => TypeCategory::Numeric,
        Some(Type::String) => TypeCategory::String,
        Some(Type::Bool) => TypeCategory::Bool,
        Some(Type::BigInt) => TypeCategory::BigInt,
        Some(Type::Void) => TypeCategory::Void,
        Some(Type::Null) => TypeCategory::Null,
        _ => TypeCategory::Other,
    }
}

fn is_primitive_category(category: TypeCategory) -> bool {
    matches!(
        category,
        TypeCategory::Numeric | TypeCategory::String | TypeCategory::Bool | TypeCategory::BigInt
    )
}

fn is_nullable(ty: Option<&Type>, types: &TypeTable) -> bool {
    match ty {
        Some(Type::Null) => true,
        Some(Type::Optional { .. }) => true,
        Some(Type::Union { variants }) => variants
            .iter()
            .any(|vid| is_nullable(types.resolve(*vid), types)),
        _ => false,
    }
}

fn is_nullish_branch(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Null(_) | HirExpr::Undefined(_) | HirExpr::Unit(_)
    )
}

fn is_void_expression(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Unary {
            op: HirUnaryOp::Void,
            ..
        }
    )
}

fn branch_matches_expected(expected: TypeId, candidate: TypeId, types: &TypeTable) -> bool {
    if types.resolve(expected) == types.resolve(candidate) {
        return true;
    }
    let Some(Type::Optional {
        inner: candidate_inner,
        ..
    }) = types.resolve(candidate)
    else {
        return false;
    };
    let candidate_inner = *candidate_inner;
    if matches!(types.resolve(candidate_inner), None | Some(Type::Error)) {
        return true;
    }
    expected_value_types(expected, types)
        .into_iter()
        .any(|value_ty| {
            types.resolve(value_ty) == types.resolve(candidate_inner)
                || (matches!(types.resolve(value_ty), Some(t) if is_primitive_cast_target(t))
                    && matches!(types.resolve(candidate_inner), Some(t) if is_primitive_cast_target(t)))
        })
}

fn expected_value_types(expected: TypeId, types: &TypeTable) -> Vec<TypeId> {
    match types.resolve(expected) {
        Some(Type::Optional { inner, .. }) => vec![*inner],
        Some(Type::Union { variants }) => variants
            .iter()
            .flat_map(|variant| match types.resolve(*variant) {
                Some(Type::Optional { inner, .. }) => vec![*inner],
                Some(Type::Null | Type::Void) => Vec::new(),
                _ => vec![*variant],
            })
            .collect(),
        _ => vec![expected],
    }
}

fn optional_payload_ty(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    let mut current = ty;
    let mut optional = false;
    while let Some(Type::Optional { inner, .. }) = types.resolve(current) {
        optional = true;
        current = *inner;
    }
    optional.then_some(current)
}

fn optional_depth(ty: TypeId, types: &TypeTable) -> usize {
    let mut depth = 0;
    let mut current = ty;
    while let Some(Type::Optional { inner, .. }) = types.resolve(current) {
        depth += 1;
        current = *inner;
    }
    depth
}

fn report_nested_optional_numeric_error(ctx: &mut PassContext, span: Span) -> bool {
    report_compat_error(
        ctx,
        "E0408",
        "a doubly optional numeric argument cannot reach a doubly optional numeric parameter \
         whose payload type this AOT target cannot match; the payload nested inside an optional \
         is not cast, so the generated crate would not compile. Make both payloads the same \
         numeric type, or unwrap one optional layer before the call",
        span,
    )
}

fn nested_optional_payload_needs_cast(
    value_payload: TypeId,
    target_payload: TypeId,
    types: &TypeTable,
) -> bool {
    if value_payload == target_payload {
        return false;
    }
    matches!(
        (
            types.resolve(value_payload),
            types.resolve(target_payload)
        ),
        (Some(value), Some(target))
            if is_primitive_cast_target(value) && is_primitive_cast_target(target)
    )
}

fn classify_hir(
    value: &HirExpr,
    value_ty: TypeId,
    types: &TypeTable,
    converter: &ExprConverter,
) -> TypeCategory {
    match value {
        HirExpr::String(_, _) => TypeCategory::String,
        HirExpr::Bool(_, _) => TypeCategory::Bool,
        HirExpr::Int(_, _) | HirExpr::Float(_, _) => TypeCategory::Numeric,
        HirExpr::Null(_) => TypeCategory::Null,
        HirExpr::Unit(_) | HirExpr::Undefined(_) => TypeCategory::Void,
        HirExpr::Call { .. } if converter.declared_void_result(value, types) => TypeCategory::Void,
        _ => classify(types.resolve(value_ty)),
    }
}

fn report_compat_error(ctx: &mut PassContext, code: &str, message: &str, span: Span) -> bool {
    ctx.error(code, message.to_owned(), span);
    false
}

fn report_compat_warning(ctx: &mut PassContext, code: &str, message: &str, span: Span) -> bool {
    ctx.warning(code, message.to_owned(), span);
    true
}

fn report_category_mismatch(
    target_cat: TypeCategory,
    value_cat: TypeCategory,
    span: Span,
    ctx: &mut PassContext,
) -> bool {
    match (target_cat, value_cat) {
        (TypeCategory::Void, _) => report_compat_warning(
            ctx,
            "E0409",
            "a value is assigned to a void-typed target; this AOT target has no implicit \
             value-to-Unit coercion, the value is lowered as-is",
            span,
        ),
        (TypeCategory::Numeric, TypeCategory::String)
        | (TypeCategory::String, TypeCategory::Numeric) => report_compat_error(
            ctx,
            "E0408",
            "string and numeric values cannot be assigned to each other; \
             this AOT target has no implicit string-to-number coercion",
            span,
        ),
        (TypeCategory::String, TypeCategory::Bool) | (TypeCategory::Bool, TypeCategory::String) => {
            report_compat_error(
                ctx,
                "E0410",
                "string and boolean values cannot be assigned to each other; \
             this AOT target has no implicit string-to-boolean coercion",
                span,
            )
        }
        (TypeCategory::Numeric, TypeCategory::Bool)
        | (TypeCategory::Bool, TypeCategory::Numeric) => report_compat_error(
            ctx,
            "E0410",
            "boolean value cannot be assigned to a numeric target (and vice versa); \
             this AOT target has no implicit boolean-to-number coercion",
            span,
        ),
        (TypeCategory::Numeric, TypeCategory::BigInt)
        | (TypeCategory::BigInt, TypeCategory::Numeric) => report_compat_error(
            ctx,
            "E0408",
            "bigint and numeric values cannot be assigned to each other; this AOT target has \
             no implicit bigint-to-number coercion",
            span,
        ),
        (TypeCategory::String, TypeCategory::BigInt)
        | (TypeCategory::BigInt, TypeCategory::String) => report_compat_error(
            ctx,
            "E0408",
            "string and bigint values cannot be assigned to each other; this AOT target has \
             no implicit bigint-to-string coercion",
            span,
        ),
        (TypeCategory::Bool, TypeCategory::BigInt) | (TypeCategory::BigInt, TypeCategory::Bool) => {
            report_compat_error(
                ctx,
                "E0410",
                "boolean value cannot be assigned to a bigint target (and vice versa); \
             this AOT target has no implicit boolean-to-bigint coercion",
                span,
            )
        }
        (_, TypeCategory::Null) | (TypeCategory::Null, _) => report_compat_warning(
            ctx,
            "E0410",
            "null assigned to a non-null type; this AOT target has no implicit null \
             coercion, the value is lowered as-is",
            span,
        ),
        _ => true,
    }
}

fn array_element_ty(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Array { element }) => match types.resolve(*element) {
            None | Some(Type::Error) => None,
            _ => Some(*element),
        },
        Some(Type::Optional { inner, .. }) => array_element_ty(*inner, types),
        _ => None,
    }
}

pub(crate) fn array_element_category_mismatch(
    value_ty: TypeId,
    target_ty: TypeId,
    types: &TypeTable,
) -> bool {
    let (Some(value_element), Some(target_element)) = (
        array_element_ty(value_ty, types),
        array_element_ty(target_ty, types),
    ) else {
        return false;
    };
    if value_element == target_element {
        return false;
    }
    let crosses_optional = matches!(types.resolve(value_ty), Some(Type::Optional { .. }))
        || matches!(types.resolve(target_ty), Some(Type::Optional { .. }));
    if crosses_optional {
        return true;
    }
    element_category_mismatch(value_element, target_element, types)
}

fn element_category_mismatch(
    value_element: TypeId,
    target_element: TypeId,
    types: &TypeTable,
) -> bool {
    if value_element == target_element {
        return false;
    }
    if let (
        Some(Type::Array {
            element: value_inner,
        }),
        Some(Type::Array {
            element: target_inner,
        }),
    ) = (types.resolve(value_element), types.resolve(target_element))
    {
        return element_category_mismatch(*value_inner, *target_inner, types);
    }
    let value_cat = classify(types.resolve(value_element));
    let target_cat = classify(types.resolve(target_element));
    if is_primitive_category(value_cat) && is_primitive_category(target_cat) {
        if value_cat != target_cat {
            return true;
        }
        if value_cat == TypeCategory::Numeric {
            let allowed = matches!(
                (types.resolve(value_element), types.resolve(target_element)),
                (Some(source), Some(target)) if numeric_array_element_coercion_allowed(source, target)
            );
            return !allowed;
        }
        return false;
    }
    true
}

fn literal_category(expr: &HirExpr) -> Option<TypeCategory> {
    match expr {
        HirExpr::Int(..) | HirExpr::Float(..) => Some(TypeCategory::Numeric),
        HirExpr::String(..) => Some(TypeCategory::String),
        HirExpr::Bool(..) => Some(TypeCategory::Bool),
        HirExpr::BigInt { .. } => Some(TypeCategory::BigInt),
        _ => None,
    }
}

pub(crate) fn array_element_argument_mismatch(
    arg: &HirExpr,
    element_ty: TypeId,
    types: &TypeTable,
) -> bool {
    let arg_cat = literal_category(arg).unwrap_or_else(|| classify(types.resolve(arg.ty())));
    let element_cat = classify(types.resolve(element_ty));
    is_primitive_category(arg_cat) && is_primitive_category(element_cat) && arg_cat != element_cat
}

pub(crate) fn report_array_element_mismatch(ctx: &mut PassContext, span: Span) -> bool {
    report_compat_error(
        ctx,
        "E0430",
        "this array value's element type does not match the array's element type: this AOT target \
         represents an array as one `Vec` of a single element type, so the element cannot be \
         coerced and the generated crate would not compile. Convert the elements (for example \
         `arr.map(String)`), or change the array's element type",
        span,
    )
}

pub(super) fn is_call_argument_compatible(
    value: &HirExpr,
    value_ty: TypeId,
    param_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    converter: &ExprConverter,
) -> bool {
    let param_optional = matches!(types.resolve(param_ty), Some(Type::Optional { .. }));
    let target_ty = optional_payload_ty(param_ty, types).unwrap_or(param_ty);
    if array_element_category_mismatch(value_ty, param_ty, types) {
        return report_compat_error(
            ctx,
            "E0430",
            "the array argument's element type does not match the parameter's element type: this \
             AOT target represents an array as one `Vec` of a single element type, so the argument \
             cannot be coerced and the generated crate would not compile. Convert the elements \
             (for example `arr.map(String)`), or change the parameter's element type",
            span,
        );
    }
    let value_cat = classify_hir(value, value_ty, types, converter);
    let target_cat = classify(types.resolve(target_ty));
    if matches!(target_cat, TypeCategory::Void | TypeCategory::Other) {
        return true;
    }
    if value_cat == TypeCategory::Void {
        if is_nullish_branch(value) {
            return true;
        }
        let value_is_undefined = is_void_expression(value)
            || converter.declared_void_result(value, types)
            || matches!(types.resolve(value_ty), Some(Type::Void));
        if value_is_undefined && crate::hir_to_mir::nullish::kinds_of_ty(param_ty, types).undefined
        {
            return true;
        }
        return report_compat_error(
            ctx,
            "E0410",
            "a `void` value cannot be passed to a parameter that is not `void`; this AOT target \
             has no implicit Unit-to-value coercion",
            span,
        );
    }
    if !is_primitive_category(value_cat) {
        if value_cat == TypeCategory::Other && param_optional {
            let nested_target =
                optional_depth(param_ty, types) >= 2 && matches!(target_cat, TypeCategory::Numeric);
            if nested_target && matches!(types.resolve(value_ty), None | Some(Type::Error)) {
                return report_nested_optional_numeric_error(ctx, span);
            }
            if let Some(payload_ty) = optional_payload_ty(value_ty, types) {
                let inner_cat = classify_hir(value, payload_ty, types, converter);
                if is_primitive_category(inner_cat) {
                    if nested_target
                        && optional_depth(value_ty, types) >= 2
                        && nested_optional_payload_needs_cast(payload_ty, target_ty, types)
                    {
                        return report_nested_optional_numeric_error(ctx, span);
                    }
                    return report_category_mismatch(target_cat, inner_cat, span, ctx);
                }
            }
        }
        return true;
    }
    is_assignment_compatible(value, value_ty, target_ty, types, span, ctx, converter)
}

pub(super) fn check_assignment_value(
    value: &HirExpr,
    value_ty: TypeId,
    target_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    converter: &ExprConverter,
) -> bool {
    if !crate::hir_to_mir::nullish::check_assertion_nullish_write(
        value,
        target_ty,
        types,
        span,
        ctx,
        "the assignment target",
    ) {
        return false;
    }
    is_assignment_compatible(value, value_ty, target_ty, types, span, ctx, converter)
}

pub(super) fn is_assignment_compatible(
    value: &HirExpr,
    value_ty: TypeId,
    target_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    converter: &ExprConverter,
) -> bool {
    let target_resolved = types.resolve(target_ty);
    if target_resolved.is_none() || matches!(target_resolved, Some(Type::Error)) {
        return true;
    }
    let value_cat = classify_hir(value, value_ty, types, converter);
    if value_cat == TypeCategory::Void
        && !matches!(target_resolved, Some(Type::Void))
        && !is_nullable(target_resolved, types)
    {
        return report_compat_error(
            ctx,
            "E0409",
            "a `void`/`undefined` value is assigned to a target that is neither `void` nor \
             optional; this AOT target has no implicit Unit-to-value coercion, so the generated \
             crate would not compile. Widen the target type to accept `undefined`, or use the \
             value the target expects",
            span,
        );
    }
    if !crate::hir_to_mir::nullish::check_nullish_write(
        value,
        target_ty,
        types,
        span,
        ctx,
        "the assignment target",
        true,
    ) {
        return false;
    }
    let target_cat = classify(target_resolved);

    if array_element_category_mismatch(value_ty, target_ty, types) {
        return report_compat_error(
            ctx,
            "E0430",
            "the array value's element type does not match the target's element type: this AOT \
             target represents an array as one `Vec` of a single element type, so the value cannot \
             be coerced and the generated crate would not compile. Convert the elements (for \
             example `arr.map(String)`), or change the target's element type",
            span,
        );
    }
    if target_cat == value_cat {
        return true;
    }
    if target_cat == TypeCategory::Numeric && value_cat == TypeCategory::Numeric {
        return true;
    }
    if value_cat == TypeCategory::Null && is_nullable(types.resolve(target_ty), types) {
        return true;
    }
    report_category_mismatch(target_cat, value_cat, span, ctx)
}
