use std::collections::HashMap;

use ts_aot_core::{Atom, NullishKinds, Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirBinaryOp, HirCallee, HirExpr, HirUnaryOp};
use ts_aot_ir_mir::{BinaryOp, MirBlock, MirExpr, MirPlace, MirPlaceBase, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::call::is_numeric_type;
use crate::hir_to_mir::convert_expr::extras::optional_index_read;
use crate::hir_to_mir::convert_expr::place::mir_expr_to_place;
use crate::hir_to_mir::convert_expr::util::{
    has_potential_side_effects, hir_expr_type_id, is_place, mir_expr_ty,
};
use crate::hir_to_mir::converter::{ExprConverter, build_class_index, class_at_path};
use crate::hir_to_mir::nullish::{LOGICAL_DIAG, NULLISH_NARROWING_DIAG, kinds_of_hir, kinds_of_ty};
use crate::hir_to_mir::ops::{convert_binop, convert_unaryop};

fn logical_op_name(op: HirBinaryOp) -> &'static str {
    match op {
        HirBinaryOp::And => "&&",
        HirBinaryOp::Coalesce => "??",
        _ => "||",
    }
}

const DELETE_DIAG: &str = "E0423";

const IN_OBJECT_DIAG: &str = "E0426";

fn is_undeletable_place(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Index { .. }
            | HirExpr::Field { .. }
            | HirExpr::Local { .. }
            | HirExpr::Global { .. }
    )
}

fn known_type(ty: Option<TypeId>, types: &TypeTable) -> Option<TypeId> {
    ty.filter(|t| !matches!(types.resolve(*t), None | Some(Type::Error)))
}

fn operand_type_label(expr: &HirExpr, types: &TypeTable) -> Option<Type> {
    match expr {
        HirExpr::Int(value, _) => Some(if ts_aot_core::integer_literal_needs_f64(*value) {
            Type::F64
        } else {
            Type::I64
        }),
        HirExpr::Float(..) => Some(Type::F64),
        HirExpr::String(..) => Some(Type::String),
        HirExpr::Bool(..) => Some(Type::Bool),
        HirExpr::Null(_) => Some(Type::Null),
        HirExpr::Unit(_) | HirExpr::Undefined(_) => Some(Type::Void),
        other => hir_expr_type_id(other)
            .and_then(|ty| types.resolve(ty))
            .cloned(),
    }
}

impl ExprConverter {
    pub(super) fn mir_expr_static_ty(&self, expr: &MirExpr, types: &TypeTable) -> Option<TypeId> {
        let ty = match expr {
            MirExpr::Local(id) => self
                .temp_locals
                .iter()
                .rev()
                .find(|decl| decl.id == *id)
                .map(|decl| decl.ty),
            MirExpr::Global(name) => self.global_decl_type(name),
            MirExpr::Unit | MirExpr::Bool(_) => None,
            other => Some(mir_expr_ty(other)),
        };
        known_type(ty, types)
    }

    fn hir_static_ty(&self, expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
        match expr {
            HirExpr::Global { name, .. } => known_type(self.global_decl_type(name), types),
            HirExpr::Call { .. } => known_type(self.expr_type(expr, types), types),
            HirExpr::Field {
                owner,
                field_name,
                ty,
                ..
            } => known_type(Some(*ty), types).or_else(|| {
                let owner_ty = self.operand_static_ty(owner, types)?;
                self.program
                    .class_fields
                    .get(&owner_ty)?
                    .iter()
                    .find(|field| field.name == *field_name)
                    .and_then(|field| known_type(Some(field.ty), types))
            }),
            _ => None,
        }
    }

    pub(super) fn operand_static_ty(
        &self,
        expr: &HirExpr,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        known_type(hir_expr_type_id(expr), types)
            .or_else(|| self.hir_static_ty(expr, types))
            .or_else(|| self.expr_type(expr, types))
    }

    fn nullable_mir_type(
        &self,
        ty: Option<TypeId>,
        mir: &MirExpr,
        types: &TypeTable,
    ) -> Option<TypeId> {
        let mir_ty = self.mir_expr_static_ty(mir, types);
        match (ty, mir_ty) {
            (Some(current), Some(mir_ty))
                if !is_nullable_type(types.resolve(current), types)
                    && is_nullable_type(types.resolve(mir_ty), types) =>
            {
                Some(mir_ty)
            }
            (current, _) => current,
        }
    }
}

fn type_name(types: &TypeTable, ty: TypeId) -> String {
    fn is_integer(ty: &Type) -> bool {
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
        )
    }
    match types.resolve(ty) {
        Some(t) if is_integer(t) || matches!(t, Type::F32 | Type::F64) => "number".to_owned(),
        Some(Type::String) => "string".to_owned(),
        Some(Type::Bool) => "boolean".to_owned(),
        Some(Type::BigInt) => "bigint".to_owned(),
        Some(Type::Null) => "null".to_owned(),
        Some(Type::Void) => "undefined".to_owned(),
        Some(Type::Optional { inner, nullish }) => {
            let kinds = match (nullish.null, nullish.undefined) {
                (true, true) => "null | undefined",
                (false, true) => "undefined",
                _ => "null",
            };
            format!("{} | {kinds}", type_name(types, *inner))
        }
        Some(Type::Union { variants }) => variants
            .iter()
            .map(|variant| type_name(types, *variant))
            .collect::<Vec<_>>()
            .join(" | "),
        Some(Type::Error) | None => "<unknown>".to_owned(),
        Some(other) => format!("{other:?}"),
    }
}

fn operand_type_name(expr: &HirExpr, ty: Option<TypeId>, types: &TypeTable) -> String {
    if let Some(ty) = ty {
        return type_name(types, ty);
    }
    match expr {
        HirExpr::Int(..) | HirExpr::Float(..) => "number".to_owned(),
        HirExpr::String(..) => "string".to_owned(),
        HirExpr::Bool(..) => "boolean".to_owned(),
        HirExpr::Null(_) => "null".to_owned(),
        HirExpr::Undefined(_) | HirExpr::Unit(_) => "undefined".to_owned(),
        _ => "<unknown>".to_owned(),
    }
}

fn is_relational_op(op: HirBinaryOp) -> bool {
    matches!(
        op,
        HirBinaryOp::Lt | HirBinaryOp::Le | HirBinaryOp::Gt | HirBinaryOp::Ge
    )
}

fn comparison_op_name(op: HirBinaryOp) -> &'static str {
    match op {
        HirBinaryOp::Eq => "==",
        HirBinaryOp::Ne => "!=",
        HirBinaryOp::StrictEq => "===",
        HirBinaryOp::StrictNe => "!==",
        HirBinaryOp::Lt => "<",
        HirBinaryOp::Le => "<=",
        HirBinaryOp::Gt => ">",
        HirBinaryOp::Ge => ">=",
        HirBinaryOp::Add => "+",
        HirBinaryOp::Sub => "-",
        HirBinaryOp::Mul => "*",
        HirBinaryOp::Div => "/",
        HirBinaryOp::Mod => "%",
        HirBinaryOp::BitAnd => "&",
        HirBinaryOp::BitOr => "|",
        HirBinaryOp::BitXor => "^",
        HirBinaryOp::Shl => "<<",
        HirBinaryOp::Shr => ">>",
        HirBinaryOp::Usr => ">>>",
        HirBinaryOp::Exp => "**",
        _ => "?",
    }
}

fn optional_inner(ty: Option<TypeId>, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty?) {
        Some(Type::Optional { inner, .. }) => known_type(Some(*inner), types),
        _ => None,
    }
}

fn optional_value_ty_deep(ty: TypeId, types: &TypeTable) -> TypeId {
    let mut current = ty;
    while let Some(Type::Optional { inner, .. }) = types.resolve(current) {
        if matches!(types.resolve(*inner), None | Some(Type::Error)) {
            break;
        }
        current = *inner;
    }
    current
}

fn nested_optional_type(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        Some(Type::Optional { inner, .. })
            if matches!(types.resolve(*inner), Some(Type::Optional { .. }))
    )
}

fn coalesce_lhs_needs_flattening(
    lhs_ty: Option<TypeId>,
    expected_ty: Option<TypeId>,
    parameter_abi_read: bool,
    types: &TypeTable,
) -> bool {
    let Some(lhs_ty) = lhs_ty else {
        return false;
    };
    let Some(Type::Optional { inner, .. }) = types.resolve(lhs_ty).cloned() else {
        return false;
    };
    matches!(types.resolve(inner), Some(Type::Optional { .. }))
        && !(parameter_abi_read && expected_ty == Some(inner))
}

fn types_compatible(a: TypeId, b: TypeId, types: &TypeTable) -> bool {
    match (types.resolve(a), types.resolve(b)) {
        (None | Some(Type::Error), _) | (_, None | Some(Type::Error)) => true,
        (Some(x), Some(y)) => x == y || (is_numeric_type(a, types) && is_numeric_type(b, types)),
    }
}

const NO_KINDS: NullishKinds = NullishKinds {
    null: false,
    undefined: false,
};

fn union_kinds(left: NullishKinds, right: NullishKinds) -> NullishKinds {
    NullishKinds {
        null: left.null || right.null,
        undefined: left.undefined || right.undefined,
    }
}

fn common_numeric_ty(a: TypeId, b: TypeId, types: &mut TypeTable) -> Option<TypeId> {
    if a == b || !is_numeric_type(a, types) || !is_numeric_type(b, types) {
        return None;
    }
    let (a_resolved, b_resolved) = (types.resolve(a).cloned(), types.resolve(b).cloned());
    let is_float = |ty: &Option<Type>| matches!(ty, Some(Type::F32 | Type::F64));
    if !is_float(&a_resolved) && !is_float(&b_resolved) {
        return None;
    }
    let float = if matches!(a_resolved, Some(Type::F64)) || matches!(b_resolved, Some(Type::F64)) {
        Type::F64
    } else {
        Type::F32
    };
    Some(types.intern(&float))
}

fn optional_value_ty(ty: TypeId, types: &TypeTable) -> TypeId {
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => *inner,
        _ => ty,
    }
}

fn is_nullable_type(ty: Option<&Type>, types: &TypeTable) -> bool {
    match ty {
        Some(Type::Null | Type::Void | Type::Optional { .. }) => true,
        Some(Type::Union { variants }) => variants
            .iter()
            .any(|variant| is_nullable_type(types.resolve(*variant), types)),
        _ => false,
    }
}

fn is_literal(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Int(..) | HirExpr::Float(..) | HirExpr::String(..) | HirExpr::Bool(..)
    )
}

fn literal_free_ty(expr: &HirExpr, ty: Option<TypeId>) -> Option<TypeId> {
    if is_literal(expr) { None } else { ty }
}

fn literal_fits(expr: &HirExpr, ty: TypeId, types: &TypeTable) -> bool {
    match expr {
        HirExpr::Int(..) | HirExpr::Float(..) => is_numeric_type(ty, types),
        HirExpr::String(..) => matches!(types.resolve(ty), Some(Type::String)),
        HirExpr::Bool(..) => matches!(types.resolve(ty), Some(Type::Bool)),
        _ => false,
    }
}

pub(super) fn int_fits(value: i128, target: &Type) -> bool {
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

fn int_literal_fits(expr: Option<&HirExpr>, ty: TypeId, types: &TypeTable) -> bool {
    let Some(HirExpr::Int(value, _)) = expr else {
        return true;
    };
    match types.resolve(ty) {
        Some(
            target @ (Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64),
        ) => int_fits(*value, target),
        _ => true,
    }
}

fn is_nullish_variant(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        Some(Type::Null | Type::Void | Type::Optional { .. })
    )
}

fn is_bigint_type(types: &TypeTable, ty: TypeId) -> bool {
    matches!(types.resolve(ty), Some(Type::BigInt))
}

fn expr_yields_bigint(expr: &HirExpr, types: &TypeTable) -> bool {
    if expr.has_static_type() && is_bigint_type(types, expr.ty()) {
        return true;
    }
    match expr {
        HirExpr::Binary {
            op:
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
                | HirBinaryOp::Exp,
            lhs,
            rhs,
            ..
        } => expr_yields_bigint(lhs, types) && expr_yields_bigint(rhs, types),
        HirExpr::Unary { op, expr, .. } => {
            matches!(op, HirUnaryOp::Neg | HirUnaryOp::BitNot) && expr_yields_bigint(expr, types)
        }
        _ => false,
    }
}

fn bigint_op_for_binary(op: HirBinaryOp) -> Option<RuntimeOp> {
    match op {
        HirBinaryOp::Add => Some(RuntimeOp::BigIntAdd),
        HirBinaryOp::Sub => Some(RuntimeOp::BigIntSub),
        HirBinaryOp::Mul => Some(RuntimeOp::BigIntMul),
        HirBinaryOp::Div => Some(RuntimeOp::BigIntDiv),
        HirBinaryOp::Mod => Some(RuntimeOp::BigIntRem),
        HirBinaryOp::Eq => Some(RuntimeOp::BigIntEq),
        HirBinaryOp::Ne => Some(RuntimeOp::BigIntNeq),
        HirBinaryOp::StrictEq => Some(RuntimeOp::BigIntEq),
        HirBinaryOp::StrictNe => Some(RuntimeOp::BigIntNeq),
        HirBinaryOp::Lt => Some(RuntimeOp::BigIntLt),
        HirBinaryOp::Le => Some(RuntimeOp::BigIntLe),
        HirBinaryOp::Gt => Some(RuntimeOp::BigIntGt),
        HirBinaryOp::Ge => Some(RuntimeOp::BigIntGe),
        HirBinaryOp::BitAnd => Some(RuntimeOp::BigIntAnd),
        HirBinaryOp::BitOr => Some(RuntimeOp::BigIntOr),
        HirBinaryOp::BitXor => Some(RuntimeOp::BigIntXor),
        HirBinaryOp::Shl => Some(RuntimeOp::BigIntShl),
        HirBinaryOp::Shr => Some(RuntimeOp::BigIntShr),
        _ => None,
    }
}

fn is_comparison_op(op: HirBinaryOp) -> bool {
    matches!(
        op,
        HirBinaryOp::Eq
            | HirBinaryOp::Ne
            | HirBinaryOp::StrictEq
            | HirBinaryOp::StrictNe
            | HirBinaryOp::Lt
            | HirBinaryOp::Le
            | HirBinaryOp::Gt
            | HirBinaryOp::Ge
    )
}

fn is_equality_op(op: HirBinaryOp) -> bool {
    matches!(
        op,
        HirBinaryOp::Eq | HirBinaryOp::Ne | HirBinaryOp::StrictEq | HirBinaryOp::StrictNe
    )
}

fn is_arithmetic_op(op: HirBinaryOp) -> bool {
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
            | HirBinaryOp::Usr
            | HirBinaryOp::Exp
    )
}

fn is_nullish_hir_literal(expr: &HirExpr) -> bool {
    nullish_literal_kinds(expr).is_some()
}

fn nullish_literal_kinds(expr: &HirExpr) -> Option<NullishKinds> {
    match expr {
        HirExpr::Null(_) => Some(NullishKinds::NULL_ONLY),
        HirExpr::Undefined(_) | HirExpr::Unit(_) => Some(NullishKinds::UNDEFINED_ONLY),
        _ => None,
    }
}

fn op_name_for_bigint(op: HirBinaryOp) -> &'static str {
    match op {
        HirBinaryOp::Add => "+",
        HirBinaryOp::Sub => "-",
        HirBinaryOp::Mul => "*",
        HirBinaryOp::Div => "/",
        HirBinaryOp::Mod => "%",
        HirBinaryOp::Eq => "==",
        HirBinaryOp::Ne => "!=",
        HirBinaryOp::StrictEq => "===",
        HirBinaryOp::StrictNe => "!==",
        HirBinaryOp::Lt => "<",
        HirBinaryOp::Le => "<=",
        HirBinaryOp::Gt => ">",
        HirBinaryOp::Ge => ">=",
        HirBinaryOp::BitAnd => "&",
        HirBinaryOp::BitOr => "|",
        HirBinaryOp::BitXor => "^",
        HirBinaryOp::Shl => "<<",
        HirBinaryOp::Shr => ">>",
        HirBinaryOp::Usr => ">>>",
        HirBinaryOp::Exp => "**",
        _ => "?",
    }
}

fn hir_expr_may_reassign(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::DefaultConstruct { .. } => false,
        HirExpr::Assignment { .. } | HirExpr::CompoundUpdate { .. } => true,
        HirExpr::Field { owner, .. }
        | HirExpr::Unary { expr: owner, .. }
        | HirExpr::Await { expr: owner, .. }
        | HirExpr::TypeAssertion { expr: owner, .. }
        | HirExpr::OptionalChain { base: owner, .. }
        | HirExpr::Yield {
            expr: Some(owner), ..
        }
        | HirExpr::Import { source: owner, .. } => hir_expr_may_reassign(owner),
        HirExpr::Index { owner, index, .. } => {
            hir_expr_may_reassign(owner) || hir_expr_may_reassign(index)
        }
        HirExpr::Binary { lhs, rhs, .. } => {
            hir_expr_may_reassign(lhs) || hir_expr_may_reassign(rhs)
        }
        HirExpr::Call { args, .. } => args.iter().any(hir_expr_may_reassign),
        HirExpr::New { callee, args, .. } => {
            hir_expr_may_reassign(callee) || args.iter().any(hir_expr_may_reassign)
        }
        HirExpr::StructLiteral { fields, .. } => {
            fields.iter().any(|(_, v)| hir_expr_may_reassign(v))
        }
        HirExpr::ObjectLiteral { fields, .. } => {
            fields.iter().any(|f| hir_expr_may_reassign(f.value()))
        }
        HirExpr::Ternary {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            hir_expr_may_reassign(cond)
                || hir_expr_may_reassign(then_branch)
                || hir_expr_may_reassign(else_branch)
        }
        HirExpr::ArrayLiteral { elements, .. }
        | HirExpr::Sequence {
            exprs: elements, ..
        } => elements.iter().any(hir_expr_may_reassign),
        HirExpr::Template { expressions, .. } => expressions.iter().any(hir_expr_may_reassign),
        HirExpr::Unit(_)
        | HirExpr::Bool(_, _)
        | HirExpr::Int(_, _)
        | HirExpr::Float(_, _)
        | HirExpr::String(_, _)
        | HirExpr::Null(_)
        | HirExpr::Undefined(_)
        | HirExpr::Local { .. }
        | HirExpr::Global { .. }
        | HirExpr::Closure { .. }
        | HirExpr::Yield { expr: None, .. }
        | HirExpr::RegExp { .. }
        | HirExpr::BigInt { .. } => false,
    }
}

pub(super) fn hir_expr_contains_call(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::DefaultConstruct { .. } => true,
        HirExpr::Call { .. }
        | HirExpr::New { .. }
        | HirExpr::Await { .. }
        | HirExpr::Yield { expr: Some(_), .. }
        | HirExpr::Template { tag: Some(_), .. } => true,
        HirExpr::Field { owner, .. }
        | HirExpr::Unary { expr: owner, .. }
        | HirExpr::TypeAssertion { expr: owner, .. }
        | HirExpr::OptionalChain { base: owner, .. }
        | HirExpr::Import { source: owner, .. } => hir_expr_contains_call(owner),
        HirExpr::Index { owner, index, .. } => {
            hir_expr_contains_call(owner) || hir_expr_contains_call(index)
        }
        HirExpr::Binary { lhs, rhs, .. } => {
            hir_expr_contains_call(lhs) || hir_expr_contains_call(rhs)
        }
        HirExpr::Assignment { target, value, .. } => {
            hir_expr_contains_call(target) || hir_expr_contains_call(value)
        }
        HirExpr::CompoundUpdate { target, rhs, .. } => {
            hir_expr_contains_call(target) || hir_expr_contains_call(rhs)
        }
        HirExpr::StructLiteral { fields, .. } => {
            fields.iter().any(|(_, v)| hir_expr_contains_call(v))
        }
        HirExpr::ObjectLiteral { fields, .. } => {
            fields.iter().any(|f| hir_expr_contains_call(f.value()))
        }
        HirExpr::Ternary {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            hir_expr_contains_call(cond)
                || hir_expr_contains_call(then_branch)
                || hir_expr_contains_call(else_branch)
        }
        HirExpr::ArrayLiteral { elements, .. }
        | HirExpr::Sequence {
            exprs: elements, ..
        } => elements.iter().any(hir_expr_contains_call),
        HirExpr::Template { expressions, .. } => expressions.iter().any(hir_expr_contains_call),
        HirExpr::Unit(_)
        | HirExpr::Bool(_, _)
        | HirExpr::Int(_, _)
        | HirExpr::Float(_, _)
        | HirExpr::String(_, _)
        | HirExpr::Null(_)
        | HirExpr::Undefined(_)
        | HirExpr::Local { .. }
        | HirExpr::Global { .. }
        | HirExpr::Closure { .. }
        | HirExpr::Yield { expr: None, .. }
        | HirExpr::RegExp { .. }
        | HirExpr::BigInt { .. } => false,
    }
}

fn rhs_may_invalidate_lhs(rhs: &HirExpr) -> bool {
    hir_expr_may_reassign(rhs) || hir_expr_contains_call(rhs)
}

fn mir_contains_borrow_read(value: &MirExpr) -> bool {
    match value {
        MirExpr::Field { .. } | MirExpr::Index { .. } => true,
        MirExpr::Cast { expr, .. }
        | MirExpr::Unary { expr, .. }
        | MirExpr::Await { expr, .. }
        | MirExpr::OptionalChain { base: expr, .. }
        | MirExpr::IsSome { expr, .. }
        | MirExpr::UnwrapOptional { expr, .. }
        | MirExpr::TypeOf { expr, .. }
        | MirExpr::Propagate { expr, .. }
        | MirExpr::ResultOk { value: expr, .. }
        | MirExpr::ResultErr { error: expr, .. }
        | MirExpr::Import { source: expr, .. } => mir_contains_borrow_read(expr),
        MirExpr::Binary { left, right, .. } => {
            mir_contains_borrow_read(left) || mir_contains_borrow_read(right)
        }
        MirExpr::Call { args, .. } => args.iter().any(mir_contains_borrow_read),
        MirExpr::IndirectCall { callee, args, .. } => {
            mir_contains_borrow_read(callee) || args.iter().any(mir_contains_borrow_read)
        }
        MirExpr::StructLiteral { fields, .. } => fields
            .iter()
            .any(|(_, field)| mir_contains_borrow_read(field)),
        MirExpr::Yield { expr, .. } => expr.as_deref().is_some_and(mir_contains_borrow_read),
        MirExpr::Unit
        | MirExpr::Bool(_)
        | MirExpr::Int { .. }
        | MirExpr::Float { .. }
        | MirExpr::String { .. }
        | MirExpr::Null { .. }
        | MirExpr::Local(_)
        | MirExpr::Global(_)
        | MirExpr::Closure { .. }
        | MirExpr::TemplateStringsArray { .. }
        | MirExpr::RegExp { .. }
        | MirExpr::BigInt { .. } => false,
    }
}

impl ExprConverter {
    fn is_string_operand(&self, expr: &HirExpr, types: &TypeTable) -> bool {
        match expr {
            HirExpr::String(..) => true,
            HirExpr::Template { tag: None, .. } => true,
            HirExpr::Template {
                tag: Some(tag), ty, ..
            } => self
                .tagged_template_result_ty(tag, *ty, types)
                .is_some_and(|result| matches!(types.resolve(result), Some(Type::String))),
            HirExpr::Binary {
                op: HirBinaryOp::Add,
                lhs,
                rhs,
                ..
            } => self.is_string_operand(lhs, types) || self.is_string_operand(rhs, types),
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => {
                self.is_string_operand(then_branch, types)
                    && self.is_string_operand(else_branch, types)
            }
            _ => hir_expr_type_id(expr)
                .and_then(|t| types.resolve(t))
                .is_some_and(|t| matches!(t, Type::String)),
        }
    }

    fn tagged_template_arithmetic_defect<'a>(
        &self,
        op: HirBinaryOp,
        lhs: &'a HirExpr,
        rhs: &'a HirExpr,
        types: &TypeTable,
    ) -> Option<&'a HirExpr> {
        [lhs, rhs].into_iter().find(|operand| {
            let HirExpr::Template {
                tag: Some(tag), ty, ..
            } = operand
            else {
                return false;
            };
            match self.tagged_template_result_ty(tag, *ty, types) {
                Some(result) if is_numeric_type(result, types) => false,
                Some(result) => {
                    !(op == HirBinaryOp::Add && matches!(types.resolve(result), Some(Type::String)))
                }
                None => true,
            }
        })
    }
}

impl ExprConverter {
    fn deletable_field_ty(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        ty: TypeId,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        let declared = self
            .declared_field_value_ty(owner, field_name, types)
            .or_else(|| {
                (!matches!(
                    types.resolve(ty),
                    None | Some(Type::Error) | Some(Type::Void)
                ))
                .then_some(ty)
            })?;
        kinds_of_ty(declared, types).undefined.then_some(declared)
    }

    fn convert_delete(
        &mut self,
        expr: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let HirExpr::Field {
            owner,
            field,
            field_name,
            ty,
            ..
        } = expr
        else {
            return None;
        };
        let lookup_owner = match owner.as_ref() {
            HirExpr::OptionalChain { base, .. } => base.as_ref(),
            other => other,
        };
        let field_ty = self.deletable_field_ty(lookup_owner, field_name, *ty, types)?;
        let resolved = self.resolve_field_id(
            lookup_owner,
            field_name,
            *field,
            shared_struct_ids,
            types,
            ctx,
        );
        let optional_receiver = match owner.as_ref() {
            HirExpr::OptionalChain { base, .. } => {
                let base_ty = self.operand_static_ty(base, types);
                match base_ty.map(|base_ty| types.resolve(base_ty).cloned()) {
                    Some(Some(Type::Optional { inner, .. })) => Some((base.as_ref(), inner)),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some((base, inner)) = optional_receiver {
            let base_ty = self
                .operand_static_ty(base, types)
                .expect("an optional receiver has a static type");
            let receiver =
                self.convert_expr(base, out, shared_struct_ids, shared_next_struct, types, ctx);
            let slot = self.fresh_local();
            self.push_temp_local(slot, base_ty);
            out.push(MirStmt::Let {
                local: slot,
                ty: base_ty,
                init: Some(receiver),
                mutable: true,
            });
            out.push(MirStmt::Assign {
                target: MirPlace::Field {
                    base: Box::new(MirPlaceBase::Chain {
                        base: Box::new(MirExpr::OptionalChain {
                            base: Box::new(MirExpr::Local(slot)),
                            ty: base_ty,
                        }),
                        ty: inner,
                    }),
                    field: resolved,
                    ty: field_ty,
                },
                value: MirExpr::Unit,
            });
            return Some(MirExpr::Bool(true));
        }
        let owner_mir = self.convert_expr(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let target = mir_expr_to_place(
            MirExpr::Field {
                base: Box::new(owner_mir),
                field: resolved,
                ty: field_ty,
            },
            ctx,
            |non_place| self.materialize_non_place(non_place, out),
        )?;
        out.push(MirStmt::Assign {
            target,
            value: MirExpr::Unit,
        });
        Some(MirExpr::Bool(true))
    }

    pub(super) fn convert_binary(
        &mut self,
        op: HirBinaryOp,
        lhs: &HirExpr,
        rhs: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if is_equality_op(op)
            && let Some(operand) = match (is_nullish_hir_literal(lhs), is_nullish_hir_literal(rhs))
            {
                (true, false) => Some(rhs),
                (false, true) => Some(lhs),
                _ => None,
            }
        {
            if let Some(operand_ty) = hir_expr_type_id(operand)
                && matches!(types.resolve(operand_ty), Some(Type::GenericParam { .. }))
            {
                ctx.error(
                    "P0005",
                    "comparing a generic type parameter with `null`/`undefined` cannot be decided \
                     statically in this AOT target; instantiate the type parameter with a concrete \
                     type (and call the function) so the comparison can be monomorphized",
                    operand.span(),
                );
            }
            if let Some(op_name) = match op {
                HirBinaryOp::StrictEq => Some("==="),
                HirBinaryOp::StrictNe => Some("!=="),
                _ => None,
            } {
                let resolved_ty = match operand {
                    HirExpr::Call { .. } => self.expr_type(operand, types),
                    _ => None,
                };
                crate::hir_to_mir::nullish::check_nullish_comparison_ty(
                    operand,
                    resolved_ty,
                    types,
                    ctx,
                    op_name,
                );
            }
        }
        self.check_optional_operands(op, lhs, rhs, types, ctx);
        if op == HirBinaryOp::Coalesce {
            return self.convert_coalesce(
                lhs,
                rhs,
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if is_arithmetic_op(op)
            && let Some(operand) = self.tagged_template_arithmetic_defect(op, lhs, rhs, types)
        {
            ctx.error(
                "E0406",
                format!(
                    "the result of this tagged template is neither a statically known number nor \
                     a string, so `{}` cannot be lowered: the AOT target would have to guess the \
                     tag's result type and the generated crate would not compile. Give the tag a \
                     return type this target can resolve (a named function, or a method with an \
                     annotated return type), or convert the template's result explicitly",
                    comparison_op_name(op)
                ),
                operand.span(),
            );
            return MirExpr::Unit;
        }
        if op == HirBinaryOp::Add
            && (self.is_string_operand(lhs, types) || self.is_string_operand(rhs, types))
        {
            let string_ty = types.intern(&Type::String);
            let lhs_mir = match lhs {
                HirExpr::Null(_) => MirExpr::String {
                    id: Atom::from("null"),
                    ty: string_ty,
                },
                HirExpr::Undefined(_) => MirExpr::String {
                    id: Atom::from("undefined"),
                    ty: string_ty,
                },
                _ => self.convert_expr(lhs, out, shared_struct_ids, shared_next_struct, types, ctx),
            };
            let rhs_may_change_lhs = rhs_may_invalidate_lhs(rhs);
            let lhs_snapshot_ty = if rhs_may_change_lhs {
                hir_expr_type_id(lhs)
                    .filter(|t| !matches!(types.resolve(*t), None | Some(Type::Error)))
                    .or_else(|| self.is_string_operand(lhs, types).then_some(string_ty))
            } else {
                None
            };
            let lhs_operand = if let Some(lhs_temp_ty) = lhs_snapshot_ty {
                let lhs_temp = self.fresh_local();
                self.push_temp_local(lhs_temp, lhs_temp_ty);
                out.push(MirStmt::Let {
                    local: lhs_temp,
                    ty: lhs_temp_ty,
                    init: Some(lhs_mir),
                    mutable: false,
                });
                MirExpr::Local(lhs_temp)
            } else {
                lhs_mir
            };
            let rhs_start = out.len();
            let rhs_mir = match rhs {
                HirExpr::Null(_) => MirExpr::String {
                    id: Atom::from("null"),
                    ty: string_ty,
                },
                HirExpr::Undefined(_) => MirExpr::String {
                    id: Atom::from("undefined"),
                    ty: string_ty,
                },
                _ => self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx),
            };
            let place_may_change = rhs_may_change_lhs && lhs_snapshot_ty.is_none();
            let lhs_operand = self.materialize_operand_before(
                lhs_operand,
                lhs,
                rhs_start,
                out,
                types,
                place_may_change,
            );
            let dest = self.fresh_local();
            self.push_temp_local(dest, string_ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::StringConcat,
                args: vec![lhs_operand, rhs_mir],
                dest: Some(dest),
                ty: string_ty,
                target_ty: None,
            });
            return MirExpr::Local(dest);
        }
        if op == HirBinaryOp::Exp {
            return self.convert_exponentiation(
                lhs,
                rhs,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if let Some(bigint_op) = bigint_op_for_binary(op)
            && expr_yields_bigint(lhs, types)
            && expr_yields_bigint(rhs, types)
        {
            return self.convert_bigint_binary(
                bigint_op,
                op,
                lhs,
                rhs,
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        } else if bigint_op_for_binary(op).is_some()
            && (expr_yields_bigint(lhs, types) || expr_yields_bigint(rhs, types))
        {
            ctx.warning(
                "P0005",
                format!(
                    "mixed BigInt and non-BigInt operands in `{}`; the operation is lowered \
                     using the left operand as-is; rhs was {:?}, lhs was {:?}",
                    op_name_for_bigint(op),
                    operand_type_label(rhs, types),
                    operand_type_label(lhs, types),
                ),
                lhs.span(),
            );
            let lhs_mir =
                self.convert_expr(lhs, out, shared_struct_ids, shared_next_struct, types, ctx);
            let lhs_temp_ty = hir_expr_type_id(lhs).unwrap_or(ty);
            let lhs_temp = self.fresh_local();
            self.push_temp_local(lhs_temp, lhs_temp_ty);
            out.push(MirStmt::Let {
                local: lhs_temp,
                ty: lhs_temp_ty,
                init: Some(lhs_mir),
                mutable: false,
            });
            let rhs_mir =
                self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
            if has_potential_side_effects(&rhs_mir) {
                out.push(MirStmt::Expr(rhs_mir));
            }
            return MirExpr::Local(lhs_temp);
        }
        match op {
            HirBinaryOp::In => {
                let rhs_ty = self.operand_static_ty(rhs, types);
                if matches!(
                    rhs_ty.and_then(|ty| types.resolve(ty)),
                    Some(Type::Struct { .. })
                ) {
                    ctx.error(
                        IN_OBJECT_DIAG,
                        "`in` on an AOT struct cannot be decided: the struct always owns every \
                         declared field, so a declared field is always present even when its value \
                         is `undefined`, while JavaScript's `in` also consults the prototype chain \
                         and would find `toString` and the other Object.prototype members; testing \
                         the value of a declared field against `undefined` asks whether the field \
                         holds `undefined`, not whether the key is present, so it cannot stand in \
                         for `in`; use an array whose keys the target can enumerate"
                            .to_owned(),
                        rhs.span(),
                    );
                }
                let (lhs_mir, rhs_mir) = self.convert_binary_operands(
                    lhs,
                    rhs,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let bool_ty = types.intern(&Type::Bool);
                let dest = self.fresh_local();
                self.push_temp_local(dest, bool_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::OpIn,
                    args: vec![lhs_mir, rhs_mir],
                    dest: Some(dest),
                    ty: bool_ty,
                    target_ty: None,
                });
                MirExpr::Local(dest)
            }
            HirBinaryOp::InstanceOf => {
                let (value_mir, target_mir) = self.convert_binary_operands(
                    lhs,
                    rhs,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let target_type_id: u32 = match rhs {
                    HirExpr::Global { name, ty, .. } => self
                        .lookup_class_struct_by_name(name)
                        .or_else(|| types.struct_id(*ty))
                        .or_else(|| self.struct_ids.get(ty).copied())
                        .or_else(|| shared_struct_ids.get(ty).copied())
                        .map(|sid| sid.raw())
                        .unwrap_or(0),
                    _ => {
                        ctx.warning(
                            "P0005",
                            "instanceof rhs must be a class reference (HirExpr::Global); \
                             dynamic constructor expressions like getConstructor() are not \
                             yet supported (PR 1.6: identity of non-Global rhs cannot be \
                             resolved at convert time). rhs is still evaluated and its side \
                             effects preserved; runtime returns false.",
                            Span::new(0, 0),
                        );
                        0
                    }
                };
                let dest = self.fresh_local();
                let bool_ty = types.intern(&Type::Bool);
                self.push_temp_local(dest, bool_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::OpInstanceof,
                    args: vec![
                        value_mir,
                        target_mir,
                        MirExpr::Int {
                            value: target_type_id as i128,
                            ty: TypeId::from_raw(0),
                        },
                    ],
                    dest: Some(dest),
                    ty: bool_ty,
                    target_ty: None,
                });
                MirExpr::Local(dest)
            }
            _ => {
                if matches!(op, HirBinaryOp::And | HirBinaryOp::Or)
                    && let Some(logical) = self.convert_operand_logical(
                        op,
                        lhs,
                        rhs,
                        ty,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )
                {
                    return logical;
                }
                let (left, right) = self.convert_binary_operands(
                    lhs,
                    rhs,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let result_ty = if is_comparison_op(op) {
                    types.intern(&Type::Bool)
                } else {
                    ty
                };
                MirExpr::Binary {
                    op: convert_binop(op, ctx),
                    left: Box::new(left),
                    right: Box::new(right),
                    ty: result_ty,
                }
            }
        }
    }

    fn convert_binary_operands(
        &mut self,
        lhs: &HirExpr,
        rhs: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirExpr, MirExpr) {
        let lhs_mir =
            self.convert_expr(lhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let rhs_start = out.len();
        let rhs_mir =
            self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let lhs_may_change = rhs_may_invalidate_lhs(rhs);
        (
            self.materialize_operand_before(lhs_mir, lhs, rhs_start, out, types, lhs_may_change),
            rhs_mir,
        )
    }

    fn indirect_call_return_ty(&self, expr: &HirExpr, types: &TypeTable) -> Option<TypeId> {
        let HirExpr::Call {
            callee: HirCallee::Indirect(inner),
            ..
        } = expr
        else {
            return None;
        };
        let callee_ty = hir_expr_type_id(inner)?;
        match types.resolve(callee_ty) {
            Some(Type::Fn { ret, .. }) => known_type(Some(*ret), types),
            _ => None,
        }
    }

    fn declared_field_ty(&self, hir: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
        let HirExpr::Field {
            owner, field_name, ..
        } = hir
        else {
            return None;
        };
        let owner_ty = self
            .operand_static_ty(owner, types)
            .or_else(|| self.declared_field_ty(owner, types))?;
        let class_index = self
            .class_index
            .get_or_init(|| build_class_index(&self.program.declarations));
        let class = class_at_path(
            &self.program.declarations,
            class_index.get(&owner_ty)?.clone(),
        )?;
        let field = class.fields.iter().find(|f| f.name == *field_name)?;
        known_type(Some(field.ty), types)
    }

    fn known_operand_ty(
        &self,
        value: &MirExpr,
        hir: &HirExpr,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        fn known(ty: Option<TypeId>, types: &TypeTable) -> Option<TypeId> {
            ty.filter(|t| !matches!(types.resolve(*t), None | Some(Type::Error | Type::Void)))
        }
        known(self.mir_expr_static_ty(value, types), types)
            .or_else(|| self.indirect_call_return_ty(hir, types))
            .or_else(|| {
                let ty = self.operand_static_ty(hir, types);
                known(ty, types)
            })
            .or_else(|| self.declared_field_ty(hir, types))
    }

    fn materialize_operand_before(
        &mut self,
        value: MirExpr,
        hir: &HirExpr,
        index: usize,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
        rhs_may_change_lhs: bool,
    ) -> MirExpr {
        let value_may_change = has_potential_side_effects(&value);
        let borrow_read = mir_contains_borrow_read(&value);
        let place_may_change = rhs_may_change_lhs && (is_place(&value) || borrow_read);
        let borrow_may_escape = place_may_change && borrow_read;
        if !(value_may_change || place_may_change) || (out.len() == index && !borrow_may_escape) {
            return value;
        }
        let temp = self.fresh_local();
        let stmt = match self.known_operand_ty(&value, hir, types) {
            Some(ty) => {
                self.push_temp_local(temp, ty);
                MirStmt::Let {
                    local: temp,
                    ty,
                    init: Some(value),
                    mutable: false,
                }
            }
            None => {
                let unknown = types.intern(&Type::Error);
                self.push_temp_local(temp, unknown);
                MirStmt::LetInfer {
                    local: temp,
                    init: value,
                }
            }
        };
        out.insert(index, stmt);
        MirExpr::Local(temp)
    }

    fn check_optional_operands(
        &self,
        op: HirBinaryOp,
        lhs: &HirExpr,
        rhs: &HirExpr,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) {
        if (!is_comparison_op(op) && !is_arithmetic_op(op))
            || is_nullish_hir_literal(lhs)
            || is_nullish_hir_literal(rhs)
        {
            return;
        }
        let lhs_ty = self.operand_static_ty(lhs, types);
        let rhs_ty = self.operand_static_ty(rhs, types);
        let lhs_inner = optional_inner(lhs_ty, types);
        let rhs_inner = optional_inner(rhs_ty, types);
        let op_name = comparison_op_name(op);
        let left = operand_type_name(lhs, lhs_ty, types);
        let right = operand_type_name(rhs, rhs_ty, types);
        if is_arithmetic_op(op) {
            if lhs_inner.is_some() || rhs_inner.is_some() {
                ctx.error(
                    NULLISH_NARROWING_DIAG,
                    format!(
                        "`{op_name}` cannot combine an optional value: the left operand is \
                         `{left}` and the right one is `{right}`. The AOT target represents an \
                         optional value as `Option<T>` and has no arithmetic operator for it; \
                         handle the nullish case first (for example with `x!` after a check, or by \
                         narrowing the operand's type)"
                    ),
                    lhs.span(),
                );
            }
            return;
        }
        if is_relational_op(op) {
            if lhs_inner.is_some() || rhs_inner.is_some() {
                ctx.error(
                    NULLISH_NARROWING_DIAG,
                    format!(
                        "`{op_name}` cannot compare an optional value: the left operand is \
                         `{left}` and the right one is `{right}`. The AOT target represents an \
                         optional value as `Option<T>` and has no ordering operator for it; handle \
                         the nullish case first (for example with `x!` after a check, or by \
                         narrowing the operand's type)"
                    ),
                    lhs.span(),
                );
            }
            return;
        }
        let incompatible = if let (Some(a), Some(b)) = (lhs_inner, rhs_inner) {
            !types_compatible(a, b, types)
        } else if let Some(a) = lhs_inner {
            rhs_ty.is_some_and(|b| !types_compatible(a, b, types))
        } else if let Some(b) = rhs_inner {
            lhs_ty.is_some_and(|a| !types_compatible(a, b, types))
        } else {
            false
        };
        if incompatible {
            ctx.error(
                LOGICAL_DIAG,
                format!(
                    "`{op_name}` cannot compare `{left}` with `{right}`: the AOT target lowers an \
                     optional value as `Option<T>`, so a comparison against an unrelated \
                     non-optional type has no Rust representation. Narrow the optional operand \
                     first (for example with `x!` after a check), or compare it against a value of \
                     its own type"
                ),
                lhs.span(),
            );
        }
    }

    fn optional_type(&self, inner: TypeId, nullish: NullishKinds, types: &mut TypeTable) -> TypeId {
        types.intern(&Type::Optional { inner, nullish })
    }

    fn report_operand_mismatch(
        &self,
        op: HirBinaryOp,
        lhs_ty: TypeId,
        rhs_ty: TypeId,
        span: Span,
        types: &TypeTable,
        ctx: &mut PassContext,
    ) {
        ctx.error(
            LOGICAL_DIAG,
            format!(
                "`{}` needs both operands to have the same type (it yields one of them); the left \
                 operand is `{}` and the right one is `{}`",
                logical_op_name(op),
                type_name(types, lhs_ty),
                type_name(types, rhs_ty),
            ),
            span,
        );
    }

    fn report_unknown_operand(
        &self,
        op: HirBinaryOp,
        side: &str,
        name: &str,
        span: Span,
        ctx: &mut PassContext,
    ) {
        ctx.error(
            LOGICAL_DIAG,
            format!(
                "the type of the {side} operand of `{}` is not known statically (`{name}`), so the \
                 AOT target cannot lower the operator (it yields one of its operands, which Rust's \
                 own operators cannot express); annotate the value (or the function that produced \
                 it)",
                logical_op_name(op)
            ),
            span,
        );
    }

    fn report_untruthy_operand(
        &self,
        op: HirBinaryOp,
        side: &str,
        ty: TypeId,
        span: Span,
        types: &TypeTable,
        ctx: &mut PassContext,
    ) {
        ctx.error(
            LOGICAL_DIAG,
            format!(
                "the truthiness of the {side} operand of `{}` cannot be decided: its type is `{}`, \
                 which the AOT target has no Rust representation for (a union may hold variants \
                 with different truthiness). Narrow it to `T | null` (or `T | undefined`), which \
                 lowers to `Option<T>`, or split the expression",
                logical_op_name(op),
                type_name(types, ty),
            ),
            span,
        );
    }

    fn expectation_is_the_expression_inference(
        &self,
        expected: Option<TypeId>,
        expr_ty: TypeId,
    ) -> bool {
        expected == Some(expr_ty) && self.current_return_ty != expected
    }

    fn report_optional_result(
        &self,
        op: HirBinaryOp,
        dest_ty: TypeId,
        expected: Option<TypeId>,
        span: Span,
        types: &TypeTable,
        ctx: &mut PassContext,
    ) {
        let Some(Type::Optional { inner, .. }) = types.resolve(dest_ty) else {
            return;
        };
        let inner = *inner;
        let Some(expected) = expected else {
            return;
        };
        let Some(expected_resolved) = types.resolve(expected) else {
            return;
        };
        if matches!(expected_resolved, Type::Error) {
            return;
        }
        if is_nullable_type(Some(expected_resolved), types) {
            crate::hir_to_mir::nullish::check_nullish_write_kinds(
                kinds_of_ty(dest_ty, types),
                expected,
                types,
                span,
                ctx,
                &format!("the target type of this `{}` result", logical_op_name(op)),
            );
            return;
        }
        if !types_compatible(inner, expected, types) {
            return;
        }
        ctx.error(
            NULLISH_NARROWING_DIAG,
            format!(
                "the result of `{}` is `{}` (the operator yields one of its operands, and one of \
                 them may be nullish), but a non-optional `{}` is required here. Handle the \
                 nullish case first (for example with `x!` after a check, or by widening the \
                 target type)",
                logical_op_name(op),
                type_name(types, dest_ty),
                type_name(types, expected),
            ),
            span,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_without_expected(
        &mut self,
        expr: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let saved = self.expected_ty;
        self.expected_ty = None;
        let mir = self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
        self.expected_ty = saved;
        mir
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_coalesce(
        &mut self,
        lhs: &HirExpr,
        rhs: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        match lhs {
            HirExpr::Null(_) | HirExpr::Undefined(_) | HirExpr::Unit(_) => {
                return self.convert_expr(
                    rhs,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
            }
            HirExpr::Int(..) | HirExpr::Float(..) | HirExpr::String(..) | HirExpr::Bool(..) => {
                return self.convert_expr(
                    lhs,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
            }
            _ => {}
        }
        let optional_index = optional_index_read(lhs, types);
        let (left_mir, lhs_ty) = if let Some((owner, index, read_ty, op)) = optional_index {
            let saved_expected = self.expected_ty;
            self.expected_ty = None;
            let owner_mir = self.convert_expr(
                owner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let checkpoint = out.len();
            let index_mir = self.convert_array_index(
                index,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let (owner_mir, _, _) = self.snapshot_receiver_before_index(
                owner_mir, owner, index, checkpoint, out, types, ctx,
            );
            self.expected_ty = saved_expected;
            let dest = self.fresh_local();
            self.push_temp_local(dest, read_ty);
            out.push(MirStmt::Runtime {
                op,
                args: vec![owner_mir, index_mir],
                dest: Some(dest),
                ty: read_ty,
                target_ty: None,
            });
            (MirExpr::Local(dest), Some(read_ty))
        } else {
            let left_mir = self.convert_without_expected(
                lhs,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let lhs_ty = known_type(hir_expr_type_id(lhs), types)
                .or_else(|| self.mir_expr_static_ty(&left_mir, types))
                .or_else(|| self.hir_static_ty(lhs, types));
            (left_mir, lhs_ty)
        };
        let lhs_ty = self.nullable_mir_type(lhs_ty, &left_mir, types);
        let parameter_abi_read =
            matches!(lhs, HirExpr::Local { id, .. } if self.param_locals.contains(id));
        let (left_mir, lhs_ty) =
            if coalesce_lhs_needs_flattening(lhs_ty, self.expected_ty, parameter_abi_read, types) {
                self.flatten_optional_chain_lhs(left_mir, lhs_ty, out, types)
            } else {
                (left_mir, lhs_ty)
            };
        self.convert_coalesce_operand(
            left_mir,
            lhs_ty,
            lhs.span(),
            rhs,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
            None,
        )
    }

    fn flatten_optional_chain_lhs(
        &mut self,
        value: MirExpr,
        ty: Option<TypeId>,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> (MirExpr, Option<TypeId>) {
        let Some(ty) = ty else {
            return (value, ty);
        };
        let Some(Type::Optional { inner, nullish }) = types.resolve(ty).cloned() else {
            return (value, Some(ty));
        };
        let mut present_ty = inner;
        while let Some(Type::Optional { inner: next, .. }) = types.resolve(present_ty).cloned() {
            if matches!(types.resolve(next), None | Some(Type::Error)) {
                break;
            }
            present_ty = next;
        }
        if present_ty == inner {
            return (value, Some(ty));
        }
        let (left_place, mut left_stmts) = self.bind_to_temp(value, ty);
        out.append(&mut left_stmts);
        let bool_ty = types.intern(&Type::Bool);
        let mut cond = MirExpr::IsSome {
            expr: Box::new(left_place.clone()),
            ty: bool_ty,
        };
        let mut present_value = left_place.clone();
        let mut current_ty = ty;
        while current_ty != present_ty {
            let Some(Type::Optional { inner: next, .. }) = types.resolve(current_ty).cloned()
            else {
                break;
            };
            present_value = MirExpr::UnwrapOptional {
                expr: Box::new(present_value),
                ty: next,
            };
            current_ty = next;
            if current_ty != present_ty {
                cond = MirExpr::Binary {
                    op: BinaryOp::And,
                    left: Box::new(cond),
                    right: Box::new(MirExpr::IsSome {
                        expr: Box::new(present_value.clone()),
                        ty: bool_ty,
                    }),
                    ty: bool_ty,
                };
            }
        }
        let flat_ty = types.intern(&Type::Optional {
            inner: present_ty,
            nullish,
        });
        let flat = self.fresh_local();
        self.push_temp_local(flat, flat_ty);
        out.push(MirStmt::Let {
            local: flat,
            ty: flat_ty,
            init: None,
            mutable: true,
        });
        out.push(MirStmt::If {
            cond,
            then_block: MirBlock::with(MirStmt::Assign {
                target: MirPlace::Local { id: flat },
                value: present_value,
            }),
            else_block: Some(MirBlock::with(MirStmt::Assign {
                target: MirPlace::Local { id: flat },
                value: MirExpr::Unit,
            })),
        });
        (MirExpr::Local(flat), Some(flat_ty))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_coalesce_operand(
        &mut self,
        left_mir: MirExpr,
        lhs_ty: Option<TypeId>,
        lhs_span: Span,
        rhs: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
        setter: Option<(ts_aot_core::FunctionId, Vec<MirExpr>, TypeId)>,
    ) -> MirExpr {
        let expected_ty = self.expected_ty;
        let inner = match lhs_ty.and_then(|t| types.resolve(t)).cloned() {
            Some(Type::Optional { inner, .. })
                if !matches!(types.resolve(inner), None | Some(Type::Error)) =>
            {
                inner
            }
            Some(Type::Null) | Some(Type::Void) => {
                if has_potential_side_effects(&left_mir) {
                    out.push(MirStmt::Expr(left_mir));
                }
                let right_mir =
                    self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
                return self.logical_setter_value(right_mir, setter, out, types, rhs, ctx);
            }
            Some(Type::Error) | None | Some(Type::GenericParam { .. }) => {
                ctx.error(
                    LOGICAL_DIAG,
                    "the type of the left-hand side of `??` is not known statically, so the AOT \
                     target cannot decide whether the fallback must be evaluated; annotate the \
                     value (or the function that produced it)",
                    lhs_span,
                );
                return left_mir;
            }
            Some(Type::Union { variants })
                if variants.iter().any(|v| is_nullish_variant(*v, types)) =>
            {
                ctx.error(
                    LOGICAL_DIAG,
                    "the left-hand side of `??` may be nullish but its type is a union the AOT \
                     target cannot represent as an optional value; narrow it to `T | null` (or \
                     `T | undefined`) so the fallback can be lowered",
                    lhs_span,
                );
                return left_mir;
            }
            _ => return left_mir,
        };
        let mut else_stmts: Vec<MirStmt> = Vec::new();
        let right_mir = self.convert_expr(
            rhs,
            &mut else_stmts,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let right_mir =
            self.logical_setter_value(right_mir, setter.clone(), &mut else_stmts, types, rhs, ctx);
        let rhs_ty = known_type(hir_expr_type_id(rhs), types).or_else(|| {
            if is_literal(rhs) {
                None
            } else {
                self.mir_expr_static_ty(&right_mir, types)
            }
        });
        let rhs_ty = match rhs_ty {
            Some(ty) => Some(ty),
            None if is_literal(rhs) => None,
            None => self.hir_static_ty(rhs, types),
        };
        let rhs_resolved = rhs_ty.and_then(|t| types.resolve(t)).cloned();
        let nullish_fallback =
            is_nullish_hir_literal(rhs) || matches!(rhs_resolved, Some(Type::Null | Type::Void));
        let rhs_kinds = if is_nullish_hir_literal(rhs) {
            kinds_of_hir(rhs, types)
        } else {
            rhs_ty.map_or(NO_KINDS, |ty| kinds_of_ty(ty, types))
        };
        let rhs_value_ty = match rhs_ty {
            Some(ty) => Some(optional_value_ty_deep(ty, types)),
            None if is_literal(rhs) => self
                .mir_expr_static_ty(&right_mir, types)
                .map(|ty| optional_value_ty_deep(ty, types)),
            None => None,
        };
        let nullable_fallback = nullish_fallback
            || (matches!(rhs_resolved, Some(Type::Optional { .. }))
                && rhs_value_ty.is_some_and(|rhs_value| {
                    rhs_value == inner
                        || (is_numeric_type(inner, types) && is_numeric_type(rhs_value, types))
                }));
        let value_ty = rhs_value_ty
            .and_then(|rhs_value| common_numeric_ty(inner, rhs_value, types))
            .unwrap_or(inner);
        let nullish_fits_inner = nullish_fallback && (rhs_kinds.null || rhs_kinds.undefined) && {
            let inner_kinds = kinds_of_ty(inner, types);
            (!rhs_kinds.null || inner_kinds.null) && (!rhs_kinds.undefined || inner_kinds.undefined)
        };
        let negated_literal_fits = match rhs {
            HirExpr::Unary {
                op: HirUnaryOp::Neg,
                expr: operand,
                ..
            } if is_literal(operand) => {
                let target = optional_value_ty(inner, types);
                let negated = match operand.as_ref() {
                    HirExpr::Int(value, span) => {
                        value.checked_neg().map(|value| HirExpr::Int(value, *span))
                    }
                    _ => None,
                };
                literal_fits(operand, target, types)
                    && int_literal_fits(negated.as_ref().or(Some(operand.as_ref())), target, types)
            }
            _ => true,
        };
        let compatible = if nullable_fallback {
            true
        } else {
            negated_literal_fits
                && match rhs_ty {
                    None if is_literal(rhs) => {
                        let target = optional_value_ty(inner, types);
                        literal_fits(rhs, target, types)
                            && int_literal_fits(Some(rhs), target, types)
                    }
                    None => true,
                    Some(ty) => {
                        rhs_resolved.is_none()
                            || matches!(types.resolve(ty), Some(Type::Error))
                            || rhs_resolved.as_ref() == types.resolve(inner)
                            || (is_numeric_type(inner, types) && is_numeric_type(ty, types))
                    }
                }
        };
        if !compatible {
            ctx.error(
                LOGICAL_DIAG,
                format!(
                    "the fallback of `??` must have the same type as the non-nullish part of its \
                     left-hand side; the left-hand side is `{}`, the fallback is `{}`",
                    type_name(types, inner),
                    rhs_ty
                        .map(|t| type_name(types, t))
                        .unwrap_or_else(|| "<unknown>".to_owned()),
                ),
                rhs.span(),
            );
        }
        let optional_ty = lhs_ty.unwrap_or(inner);
        let (left_place, mut left_stmts) = self.bind_to_temp(left_mir, optional_ty);
        out.append(&mut left_stmts);
        let bool_ty = types.intern(&Type::Bool);
        let cond = MirExpr::IsSome {
            expr: Box::new(left_place.clone()),
            ty: bool_ty,
        };
        let (dest_ty, then_value) = if nullish_fits_inner {
            (
                value_ty,
                MirExpr::UnwrapOptional {
                    expr: Box::new(left_place),
                    ty: inner,
                },
            )
        } else if nullable_fallback {
            let then_value = if value_ty == inner {
                left_place
            } else {
                MirExpr::UnwrapOptional {
                    expr: Box::new(left_place),
                    ty: inner,
                }
            };
            let dest_ty = match rhs_ty.filter(|rhs| nested_optional_type(*rhs, types)) {
                Some(rhs) => rhs,
                None => self.optional_type(value_ty, rhs_kinds, types),
            };
            (dest_ty, then_value)
        } else {
            (
                value_ty,
                MirExpr::UnwrapOptional {
                    expr: Box::new(left_place),
                    ty: inner,
                },
            )
        };
        let else_value = if nullish_fallback {
            if has_potential_side_effects(&right_mir) {
                else_stmts.push(MirStmt::Expr(right_mir));
            }
            MirExpr::Unit
        } else {
            right_mir
        };
        if !(is_nullish_hir_literal(rhs)
            && self.expectation_is_the_expression_inference(expected_ty, ty))
        {
            self.report_optional_result(
                HirBinaryOp::Coalesce,
                dest_ty,
                expected_ty,
                lhs_span,
                types,
                ctx,
            );
        }
        self.finish_conditional_value(
            cond,
            then_value,
            Vec::new(),
            else_value,
            else_stmts,
            dest_ty,
            out,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_operand_logical(
        &mut self,
        op: HirBinaryOp,
        lhs: &HirExpr,
        rhs: &HirExpr,
        _ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let lhs_hir_ty = self.operand_static_ty(lhs, types);
        if nullish_literal_kinds(lhs).is_some() {
            if op == HirBinaryOp::And {
                if let Some(expected) = self.expected_ty {
                    crate::hir_to_mir::nullish::check_nullish_write(
                        lhs,
                        expected,
                        types,
                        lhs.span(),
                        ctx,
                        "the result of this operator",
                        false,
                    );
                }
                return Some(self.convert_expr(
                    lhs,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                ));
            }
            return Some(self.convert_expr(
                rhs,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ));
        }
        let expected_ty = self.expected_ty;
        let left_mir = self.convert_without_expected(
            lhs,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        self.convert_operand_logical_lowered(
            op,
            left_mir,
            Some(lhs),
            lhs_hir_ty,
            lhs.span(),
            rhs,
            expected_ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn select_logical_operand_ty(
        &mut self,
        op: HirBinaryOp,
        lhs: Option<&HirExpr>,
        lhs_hir_ty: Option<TypeId>,
        lhs_span: Span,
        rhs: &HirExpr,
        rhs_hir_ty: Option<TypeId>,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<TypeId> {
        match (lhs_hir_ty, rhs_hir_ty) {
            (Some(a), Some(_))
                if !int_literal_fits(lhs, a, types) || !int_literal_fits(Some(rhs), a, types) =>
            {
                ctx.error(
                    LOGICAL_DIAG,
                    format!(
                        "the literal operand of `{}` does not fit `{}`; the operator yields one of \
                         its operands, so both branches have to be representable in the same Rust \
                         type",
                        logical_op_name(op),
                        type_name(types, a)
                    ),
                    lhs_span,
                );
                None
            }
            (Some(a), Some(_)) => Some(a),
            (Some(a), None) if literal_fits(rhs, a, types) => Some(a),
            (Some(a), None) if !is_literal(rhs) => Some(a),
            (None, Some(b)) if lhs.is_some_and(|lhs| literal_fits(lhs, b, types)) => Some(b),
            (None, Some(b)) if !lhs.is_some_and(is_literal) => Some(b),
            _ => {
                let message = if lhs_hir_ty.is_none() && rhs_hir_ty.is_none() {
                    format!(
                        "the operand types of `{}` are not known statically, so the AOT target \
                         cannot lower the operator (it yields one of its operands, which Rust's own \
                         operators cannot express); annotate the operands",
                        logical_op_name(op)
                    )
                } else {
                    format!(
                        "`{}` needs both operands to have the same statically known type (it \
                         yields one of them, so the result has no single Rust type); annotate the \
                         operands or split the expression",
                        logical_op_name(op)
                    )
                };
                ctx.error(LOGICAL_DIAG, message, lhs_span);
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_operand_logical_lowered(
        &mut self,
        op: HirBinaryOp,
        left_mir: MirExpr,
        lhs: Option<&HirExpr>,
        lhs_hir_ty: Option<TypeId>,
        lhs_span: Span,
        rhs: &HirExpr,
        expected_ty: Option<TypeId>,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
        setter: Option<(ts_aot_core::FunctionId, Vec<MirExpr>, TypeId)>,
    ) -> Option<MirExpr> {
        let rhs_hir_ty = self.operand_static_ty(rhs, types);
        let lhs_bool = lhs_hir_ty.is_some_and(|t| matches!(types.resolve(t), Some(Type::Bool)))
            || lhs.is_some_and(|lhs| matches!(lhs, HirExpr::Bool(..)));
        let rhs_bool = rhs_hir_ty.is_some_and(|t| matches!(types.resolve(t), Some(Type::Bool)))
            || matches!(rhs, HirExpr::Bool(..));
        if lhs_bool && rhs_bool {
            let bool_ty = types.intern(&Type::Bool);
            let mut rhs_stmts: Vec<MirStmt> = Vec::new();
            let right_mir = self.convert_without_expected(
                rhs,
                &mut rhs_stmts,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let right_mir = self.logical_setter_value(
                right_mir,
                setter.clone(),
                &mut rhs_stmts,
                types,
                rhs,
                ctx,
            );
            if rhs_stmts.is_empty() {
                return Some(MirExpr::Binary {
                    op: convert_binop(op, ctx),
                    left: Box::new(left_mir),
                    right: Box::new(right_mir),
                    ty: bool_ty,
                });
            }
            let (then_value, then_stmts, else_value, else_stmts) = match op {
                HirBinaryOp::And => (right_mir, rhs_stmts, MirExpr::Bool(false), Vec::new()),
                _ => (MirExpr::Bool(true), Vec::new(), right_mir, rhs_stmts),
            };
            return Some(self.finish_conditional_value(
                left_mir, then_value, then_stmts, else_value, else_stmts, bool_ty, out,
            ));
        }
        if let Some(lhs_ty) = lhs_hir_ty
            && let Some(Type::Optional { inner, .. }) = types.resolve(lhs_ty)
        {
            let inner = *inner;
            return Some(self.convert_optional_operand_logical(
                op,
                left_mir,
                lhs_span,
                rhs,
                lhs_ty,
                inner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
                setter.clone(),
            ));
        }
        let Some(lhs_ty) = self
            .select_logical_operand_ty(op, lhs, lhs_hir_ty, lhs_span, rhs, rhs_hir_ty, types, ctx)
        else {
            return Some(left_mir);
        };
        if let Some(Type::Optional { inner, .. }) = types.resolve(lhs_ty) {
            let inner = *inner;
            return Some(self.convert_optional_operand_logical(
                op,
                left_mir,
                lhs_span,
                rhs,
                lhs_ty,
                inner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
                setter.clone(),
            ));
        }
        let (left_place, mut left_stmts) = self.bind_to_temp(left_mir, lhs_ty);
        out.append(&mut left_stmts);
        let Some(truthy) = self.truthy_condition(&left_place, lhs_ty, out, types) else {
            self.report_untruthy_operand(op, "left", lhs_ty, lhs_span, types, ctx);
            return Some(left_place);
        };
        if let MirExpr::Bool(lhs_truthy) = &truthy {
            let yields_right = match op {
                HirBinaryOp::Or => !*lhs_truthy,
                _ => *lhs_truthy,
            };
            if !yields_right {
                if let Some(expected) = self.expected_ty {
                    crate::hir_to_mir::nullish::check_nullish_write_kinds(
                        kinds_of_ty(lhs_ty, types),
                        expected,
                        types,
                        lhs_span,
                        ctx,
                        "the result of this operator",
                    );
                }
                return Some(left_place);
            }
            let right_mir = self.convert_without_expected(
                rhs,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let right_mir =
                self.logical_setter_value(right_mir, setter.clone(), out, types, rhs, ctx);
            return Some(right_mir);
        }
        let mut rhs_stmts: Vec<MirStmt> = Vec::new();
        let right_mir = self.convert_without_expected(
            rhs,
            &mut rhs_stmts,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let right_mir =
            self.logical_setter_value(right_mir, setter.clone(), &mut rhs_stmts, types, rhs, ctx);
        let dest_ty = if let Some(rhs_kinds) = nullish_literal_kinds(rhs) {
            let nullish = match op {
                HirBinaryOp::And => union_kinds(kinds_of_ty(lhs_ty, types), rhs_kinds),
                _ => rhs_kinds,
            };
            self.optional_type(lhs_ty, nullish, types)
        } else {
            let rhs_static = literal_free_ty(rhs, rhs_hir_ty)
                .or_else(|| self.mir_expr_static_ty(&right_mir, types));
            match rhs_static.map(|ty| (ty, types.resolve(ty).cloned())) {
                Some((rhs_ty, Some(Type::Optional { inner, nullish }))) => {
                    if !types_compatible(lhs_ty, inner, types) {
                        self.report_operand_mismatch(op, lhs_ty, rhs_ty, lhs_span, types, ctx);
                        return Some(left_place);
                    }
                    let nullish = match op {
                        HirBinaryOp::And => union_kinds(kinds_of_ty(lhs_ty, types), nullish),
                        _ => nullish,
                    };
                    let value_ty = common_numeric_ty(lhs_ty, inner, types).unwrap_or(lhs_ty);
                    self.optional_type(value_ty, nullish, types)
                }
                Some((rhs_ty, _)) => {
                    if !types_compatible(lhs_ty, rhs_ty, types) {
                        self.report_operand_mismatch(op, lhs_ty, rhs_ty, lhs_span, types, ctx);
                        return Some(left_place);
                    }
                    common_numeric_ty(lhs_ty, rhs_ty, types).unwrap_or(lhs_ty)
                }
                None => lhs_ty,
            }
        };
        self.report_optional_result(op, dest_ty, expected_ty, lhs_span, types, ctx);
        Some(if op == HirBinaryOp::And {
            self.finish_conditional_value(
                truthy,
                right_mir,
                rhs_stmts,
                left_place,
                Vec::new(),
                dest_ty,
                out,
            )
        } else {
            self.finish_conditional_value(
                truthy,
                left_place,
                Vec::new(),
                right_mir,
                rhs_stmts,
                dest_ty,
                out,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn convert_optional_operand_logical(
        &mut self,
        op: HirBinaryOp,
        left_mir: MirExpr,
        lhs_span: Span,
        rhs: &HirExpr,
        lhs_ty: TypeId,
        inner: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
        setter: Option<(ts_aot_core::FunctionId, Vec<MirExpr>, TypeId)>,
    ) -> MirExpr {
        let bool_ty = types.intern(&Type::Bool);
        let expected_ty = self.expected_ty;
        let (left_place, mut left_stmts) = self.bind_to_temp(left_mir, lhs_ty);
        out.append(&mut left_stmts);
        let mut rhs_stmts: Vec<MirStmt> = Vec::new();
        let right_mir = self.convert_without_expected(
            rhs,
            &mut rhs_stmts,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let right_mir =
            self.logical_setter_value(right_mir, setter.clone(), &mut rhs_stmts, types, rhs, ctx);
        let rhs_hir_ty = self.operand_static_ty(rhs, types);
        let rhs_static =
            literal_free_ty(rhs, rhs_hir_ty).or_else(|| self.mir_expr_static_ty(&right_mir, types));
        let rhs_fits_inner = match rhs_static {
            Some(rhs_ty) => types_compatible(inner, rhs_ty, types),
            None => literal_fits(rhs, inner, types),
        };
        let rhs_fits_lhs = rhs_static.is_some_and(|rhs_ty| {
            matches!(
                types.resolve(rhs_ty),
                Some(Type::Optional { inner: rhs_inner, .. })
                    if types_compatible(*rhs_inner, inner, types)
            )
        });
        if !rhs_fits_inner && !rhs_fits_lhs {
            let rhs_name = operand_type_name(rhs, rhs_static.or(rhs_hir_ty), types);
            if rhs_static.is_none() && !is_literal(rhs) {
                self.report_unknown_operand(op, "right", &rhs_name, rhs.span(), ctx);
            } else {
                self.report_operand_mismatch(
                    op,
                    lhs_ty,
                    rhs_static.unwrap_or(lhs_ty),
                    rhs.span(),
                    types,
                    ctx,
                );
            }
            return left_place;
        }
        let rhs_value_ty = rhs_static.map(|ty| optional_value_ty(ty, types));
        let rhs_kinds = rhs_static.map_or(NO_KINDS, |ty| kinds_of_ty(ty, types));
        let nullish = match op {
            HirBinaryOp::And => union_kinds(kinds_of_ty(lhs_ty, types), rhs_kinds),
            _ => rhs_kinds,
        };
        let value_ty = match (op, rhs_fits_inner) {
            (HirBinaryOp::And, _) => rhs_value_ty
                .and_then(|rhs_value| common_numeric_ty(inner, rhs_value, types))
                .unwrap_or(inner),
            (_, true) => rhs_value_ty
                .and_then(|rhs_value| common_numeric_ty(inner, rhs_value, types))
                .unwrap_or(inner),
            (_, false) => rhs_value_ty
                .and_then(|rhs_value| common_numeric_ty(inner, rhs_value, types))
                .unwrap_or(inner),
        };
        let dest_is_optional = nullish.null || nullish.undefined;
        let dest_ty = if dest_is_optional {
            self.optional_type(value_ty, nullish, types)
        } else {
            value_ty
        };
        self.report_optional_result(op, dest_ty, expected_ty, lhs_span, types, ctx);
        let dest = self.fresh_local();
        self.push_temp_local(dest, dest_ty);
        out.push(MirStmt::Let {
            local: dest,
            ty: dest_ty,
            init: None,
            mutable: true,
        });
        let inner_local = self.fresh_local();
        self.push_temp_local(inner_local, inner);
        let inner_mir = MirExpr::Local(inner_local);
        let mut inner_cond_stmts: Vec<MirStmt> = Vec::new();
        let Some(inner_truthy) =
            self.truthy_condition(&inner_mir, inner, &mut inner_cond_stmts, types)
        else {
            self.report_untruthy_operand(op, "left", inner, lhs_span, types, ctx);
            return left_place;
        };
        let left_inner_widened = value_ty != inner;
        let (then_stmts, else_stmts) = if op == HirBinaryOp::And {
            let mut then_stmts = rhs_stmts;
            then_stmts.push(MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: right_mir.clone(),
            });
            let value = if left_inner_widened {
                MirExpr::UnwrapOptional {
                    expr: Box::new(left_place.clone()),
                    ty: inner,
                }
            } else {
                left_place.clone()
            };
            let else_stmts = vec![MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value,
            }];
            (then_stmts, else_stmts)
        } else {
            let then_stmts = vec![MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: inner_mir.clone(),
            }];
            let mut else_stmts = rhs_stmts;
            else_stmts.push(MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: right_mir.clone(),
            });
            (then_stmts, else_stmts)
        };
        let absent_stmts = if op == HirBinaryOp::And && left_inner_widened {
            vec![MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: MirExpr::Unit,
            }]
        } else {
            else_stmts.clone()
        };
        let else_block = MirBlock { stmts: else_stmts };
        let absent_block = MirBlock {
            stmts: absent_stmts,
        };
        let mut present_stmts = vec![MirStmt::Let {
            local: inner_local,
            ty: inner,
            init: Some(MirExpr::UnwrapOptional {
                expr: Box::new(left_place.clone()),
                ty: inner,
            }),
            mutable: false,
        }];
        present_stmts.extend(inner_cond_stmts);
        present_stmts.push(MirStmt::If {
            cond: inner_truthy,
            then_block: MirBlock { stmts: then_stmts },
            else_block: Some(else_block.clone()),
        });
        out.push(MirStmt::If {
            cond: MirExpr::IsSome {
                expr: Box::new(left_place),
                ty: bool_ty,
            },
            then_block: MirBlock {
                stmts: present_stmts,
            },
            else_block: Some(absent_block),
        });
        MirExpr::Local(dest)
    }
    fn logical_setter_value(
        &mut self,
        value: MirExpr,
        setter: Option<(ts_aot_core::FunctionId, Vec<MirExpr>, TypeId)>,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
        rhs: &HirExpr,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let Some((callee, mut args, ty)) = setter else {
            return value;
        };
        let source_ty = self.mir_expr_static_ty(&value, types).unwrap_or(ty);
        if !super::control::check_assignment_value(rhs, source_ty, ty, types, rhs.span(), ctx, self)
        {
            return MirExpr::Unit;
        }
        let kinds = if is_nullish_hir_literal(rhs) {
            kinds_of_hir(rhs, types)
        } else {
            kinds_of_ty(source_ty, types)
        };
        crate::hir_to_mir::nullish::check_nullish_write_kinds(
            kinds,
            ty,
            types,
            rhs.span(),
            ctx,
            "the accessor assignment value",
        );
        let (value, mut stmts) = self.bind_to_temp(value, ty);
        out.append(&mut stmts);
        args.push(value.clone());
        out.push(MirStmt::Expr(MirExpr::Call {
            callee,
            args,
            ty: types.intern(&Type::Void),
        }));
        value
    }

    pub(super) fn truthy_condition(
        &mut self,
        value: &MirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> Option<MirExpr> {
        let bool_ty = types.intern(&Type::Bool);
        if let Some(Type::Optional { inner, .. }) = types.resolve(ty) {
            let inner = *inner;
            let dest = self.fresh_local();
            self.push_temp_local(dest, bool_ty);
            out.push(MirStmt::Let {
                local: dest,
                ty: bool_ty,
                init: None,
                mutable: true,
            });
            let mut inner_stmts: Vec<MirStmt> = Vec::new();
            let unwrapped = MirExpr::UnwrapOptional {
                expr: Box::new(value.clone()),
                ty: inner,
            };
            let inner_truthy = self.truthy_condition(&unwrapped, inner, &mut inner_stmts, types)?;
            inner_stmts.push(MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: inner_truthy,
            });
            out.push(MirStmt::If {
                cond: MirExpr::IsSome {
                    expr: Box::new(value.clone()),
                    ty: bool_ty,
                },
                then_block: MirBlock { stmts: inner_stmts },
                else_block: Some(MirBlock {
                    stmts: vec![MirStmt::Assign {
                        target: MirPlace::Local { id: dest },
                        value: MirExpr::Bool(false),
                    }],
                }),
            });
            return Some(MirExpr::Local(dest));
        }
        Some(match types.resolve(ty) {
            Some(Type::Bool) => value.clone(),
            Some(Type::String) => {
                let len_ty = types.intern(&Type::F64);
                let len = self.fresh_local();
                self.push_temp_local(len, len_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::StringLen,
                    args: vec![value.clone()],
                    dest: Some(len),
                    ty: len_ty,
                    target_ty: None,
                });
                MirExpr::Binary {
                    op: BinaryOp::Ne,
                    left: Box::new(MirExpr::Local(len)),
                    right: Box::new(MirExpr::Int {
                        value: 0,
                        ty: len_ty,
                    }),
                    ty: bool_ty,
                }
            }
            Some(Type::F32 | Type::F64) => MirExpr::Binary {
                op: BinaryOp::And,
                left: Box::new(MirExpr::Binary {
                    op: BinaryOp::Ne,
                    left: Box::new(value.clone()),
                    right: Box::new(MirExpr::Int { value: 0, ty }),
                    ty: bool_ty,
                }),
                right: Box::new(MirExpr::Binary {
                    op: BinaryOp::Eq,
                    left: Box::new(value.clone()),
                    right: Box::new(value.clone()),
                    ty: bool_ty,
                }),
                ty: bool_ty,
            },
            Some(
                Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64,
            ) => MirExpr::Binary {
                op: BinaryOp::Ne,
                left: Box::new(value.clone()),
                right: Box::new(MirExpr::Int { value: 0, ty }),
                ty: bool_ty,
            },
            Some(Type::BigInt) => {
                let bigint_ty = types.intern(&Type::BigInt);
                let dest = self.fresh_local();
                self.push_temp_local(dest, bool_ty);
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::BigIntNeq,
                    args: vec![
                        value.clone(),
                        MirExpr::BigInt {
                            value: "0".to_owned(),
                            ty: bigint_ty,
                        },
                    ],
                    dest: Some(dest),
                    ty: bool_ty,
                    target_ty: None,
                });
                MirExpr::Local(dest)
            }
            Some(Type::Fn { .. }) => MirExpr::IsSome {
                expr: Box::new(value.clone()),
                ty: bool_ty,
            },
            Some(Type::Union { .. }) => return None,
            Some(Type::Null | Type::Void) => MirExpr::Bool(false),
            _ => MirExpr::Bool(true),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_conditional_value(
        &mut self,
        cond: MirExpr,
        then_value: MirExpr,
        then_stmts: Vec<MirStmt>,
        else_value: MirExpr,
        else_stmts: Vec<MirStmt>,
        dest_ty: TypeId,
        out: &mut Vec<MirStmt>,
    ) -> MirExpr {
        let dest = self.fresh_local();
        self.push_temp_local(dest, dest_ty);
        out.push(MirStmt::Let {
            local: dest,
            ty: dest_ty,
            init: None,
            mutable: true,
        });
        let mut then_stmts = then_stmts;
        then_stmts.push(MirStmt::Assign {
            target: MirPlace::Local { id: dest },
            value: then_value,
        });
        let mut else_stmts = else_stmts;
        else_stmts.push(MirStmt::Assign {
            target: MirPlace::Local { id: dest },
            value: else_value,
        });
        out.push(MirStmt::If {
            cond,
            then_block: MirBlock { stmts: then_stmts },
            else_block: Some(MirBlock { stmts: else_stmts }),
        });
        MirExpr::Local(dest)
    }

    fn bind_to_temp(&mut self, value: MirExpr, ty: TypeId) -> (MirExpr, Vec<MirStmt>) {
        let temp = self.fresh_local();
        self.push_temp_local(temp, ty);
        (
            MirExpr::Local(temp),
            vec![MirStmt::Let {
                local: temp,
                ty,
                init: Some(value),
                mutable: false,
            }],
        )
    }
    pub(super) fn convert_compound_pow(
        &mut self,
        lhs: MirExpr,
        lhs_ty: TypeId,
        rhs: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        let lhs_bigint = matches!(types.resolve(lhs_ty), Some(Type::BigInt));
        let rhs_bigint = expr_yields_bigint(rhs, types);
        if lhs_bigint && rhs_bigint {
            let bigint_ty = types.intern(&Type::BigInt);
            let rhs_mir =
                self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
            let dest = self.fresh_local();
            self.push_temp_local(dest, bigint_ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::BigIntPow,
                args: vec![lhs, rhs_mir],
                dest: Some(dest),
                ty: bigint_ty,
                target_ty: None,
            });
            return Some(MirExpr::Local(dest));
        }
        if lhs_bigint || rhs_bigint {
            ctx.error(
                "E0406",
                "`**=` cannot combine a BigInt operand with a number operand: JavaScript throws a \
                 TypeError instead of converting either operand, so this AOT target refuses the \
                 expression rather than guessing a result",
                rhs.span(),
            );
            return None;
        }
        let f64_ty = types.intern(&Type::F64);
        let rhs_mir =
            self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let dest = self.fresh_local();
        self.push_temp_local(dest, f64_ty);
        out.push(MirStmt::Let {
            local: dest,
            ty: f64_ty,
            init: Some(MirExpr::Binary {
                op: BinaryOp::Pow,
                left: Box::new(MirExpr::Cast {
                    expr: Box::new(lhs),
                    ty: f64_ty,
                }),
                right: Box::new(MirExpr::Cast {
                    expr: Box::new(rhs_mir),
                    ty: f64_ty,
                }),
                ty: f64_ty,
            }),
            mutable: false,
        });
        Some(MirExpr::Local(dest))
    }

    fn convert_exponentiation(
        &mut self,
        lhs: &HirExpr,
        rhs: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let lhs_bigint = expr_yields_bigint(lhs, types);
        let rhs_bigint = expr_yields_bigint(rhs, types);
        if lhs_bigint && rhs_bigint {
            return self.convert_bigint_binary(
                RuntimeOp::BigIntPow,
                HirBinaryOp::Exp,
                lhs,
                rhs,
                types.intern(&Type::BigInt),
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if lhs_bigint || rhs_bigint {
            ctx.error(
                "E0406",
                "`**` cannot combine a BigInt operand with a number operand: JavaScript throws a \
                 TypeError instead of converting either operand, so this AOT target refuses the \
                 expression rather than guessing a result",
                lhs.span(),
            );
            return MirExpr::Unit;
        }
        let lhs_mir =
            self.convert_expr(lhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let Some(lhs_mir) = self.coerce_math_arg_to_f64(lhs, lhs_mir, "`**`", 0, types, ctx) else {
            return MirExpr::Unit;
        };
        let rhs_mir =
            self.convert_expr(rhs, out, shared_struct_ids, shared_next_struct, types, ctx);
        let Some(rhs_mir) = self.coerce_math_arg_to_f64(rhs, rhs_mir, "`**`", 1, types, ctx) else {
            return MirExpr::Unit;
        };
        MirExpr::Binary {
            op: BinaryOp::Pow,
            left: Box::new(lhs_mir),
            right: Box::new(rhs_mir),
            ty: types.intern(&Type::F64),
        }
    }

    fn convert_bigint_binary(
        &mut self,
        bigint_op: RuntimeOp,
        op: HirBinaryOp,
        lhs: &HirExpr,
        rhs: &HirExpr,
        _ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let (lhs_mir, rhs_mir) = self.convert_binary_operands(
            lhs,
            rhs,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let result_ty = if is_comparison_op(op) {
            types.intern(&Type::Bool)
        } else {
            types.intern(&Type::BigInt)
        };
        let dest = self.fresh_local();
        self.push_temp_local(dest, result_ty);
        out.push(MirStmt::Runtime {
            op: bigint_op,
            args: vec![lhs_mir, rhs_mir],
            dest: Some(dest),
            ty: result_ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    pub(super) fn convert_unary(
        &mut self,
        op: HirUnaryOp,
        expr: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if expr_yields_bigint(expr, types) {
            match op {
                HirUnaryOp::Neg => {
                    return self.convert_bigint_unary(
                        RuntimeOp::BigIntNeg,
                        expr,
                        ty,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                }
                HirUnaryOp::BitNot => {
                    return self.convert_bigint_unary(
                        RuntimeOp::BigIntNot,
                        expr,
                        ty,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                }
                _ => {}
            }
        }
        if op == HirUnaryOp::Neg {
            let operand_ty = self
                .operand_static_ty(expr, types)
                .unwrap_or_else(|| expr.ty());
            if matches!(types.resolve(operand_ty), Some(Type::Bool)) {
                let inner =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                let f64_ty = types.intern(&Type::F64);
                let dest = self.fresh_local();
                self.push_temp_local(dest, f64_ty);
                out.push(MirStmt::Let {
                    local: dest,
                    ty: f64_ty,
                    init: Some(MirExpr::Float {
                        value: 0.0,
                        ty: f64_ty,
                    }),
                    mutable: true,
                });
                out.push(MirStmt::If {
                    cond: inner,
                    then_block: MirBlock::with(MirStmt::Assign {
                        target: MirPlace::Local { id: dest },
                        value: MirExpr::Float {
                            value: -1.0,
                            ty: f64_ty,
                        },
                    }),
                    else_block: Some(MirBlock::with(MirStmt::Assign {
                        target: MirPlace::Local { id: dest },
                        value: MirExpr::Float {
                            value: -0.0,
                            ty: f64_ty,
                        },
                    })),
                });
                return MirExpr::Local(dest);
            }
        }
        match op {
            HirUnaryOp::TypeOf => {
                let inner =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                let string_ty = types.intern(&ts_aot_core::Type::String);
                MirExpr::TypeOf {
                    expr: Box::new(inner),
                    ty: string_ty,
                }
            }
            HirUnaryOp::Void => {
                let inner =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                if has_potential_side_effects(&inner) {
                    out.push(MirStmt::Expr(inner));
                }
                MirExpr::Unit
            }
            HirUnaryOp::Delete => {
                if let Some(mir) = self.convert_delete(
                    expr,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                ) {
                    return mir;
                }
                if is_undeletable_place(expr) {
                    ctx.error(
                        DELETE_DIAG,
                        "`delete` on this place cannot be represented in this AOT target: \
                         JavaScript removes the key and leaves a hole, but the AOT array is a dense \
                         vector that cannot hold a hole, and an AOT struct always owns every \
                         declared field, so the value would stay readable and `Object.keys` and \
                         `in` would still report the key; only a property whose declared type can \
                         hold `undefined` (a class field declared `x?: T` or `x: T | undefined`, or \
                         an object-literal field whose value has type `T | undefined`) can be \
                         deleted, because for it the removal is the `Option` field becoming `None`; \
                         deleting an array index, a binding, a computed key, or a non-optional \
                         property is refused instead of returning a result the target cannot \
                         produce"
                            .to_owned(),
                        expr.span(),
                    );
                }
                let inner =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                if has_potential_side_effects(&inner) {
                    out.push(MirStmt::Expr(inner));
                }
                MirExpr::Bool(true)
            }
            HirUnaryOp::Not => {
                if matches!(
                    expr,
                    HirExpr::Null(_) | HirExpr::Undefined(_) | HirExpr::Unit(_)
                ) {
                    return MirExpr::Bool(true);
                }
                if matches!(
                    expr,
                    HirExpr::Unary {
                        op: HirUnaryOp::Void,
                        ..
                    }
                ) {
                    let _ = self.convert_expr(
                        expr,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    return MirExpr::Bool(true);
                }
                let inner_ty = self
                    .operand_static_ty(expr, types)
                    .unwrap_or_else(|| expr.ty());
                let inner =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                let (place, mut stmts) = self.bind_to_temp(inner, inner_ty);
                out.append(&mut stmts);
                let Some(truthy) = self.truthy_condition(&place, inner_ty, out, types) else {
                    ctx.error(
                        LOGICAL_DIAG,
                        format!(
                            "the truthiness of the operand of `!` cannot be decided: its type is \
                             `{}`, which the AOT target has no Rust representation for; narrow it \
                             to a single type or split the expression",
                            type_name(types, inner_ty),
                        ),
                        expr.span(),
                    );
                    return MirExpr::Bool(false);
                };
                let bool_ty = types.intern(&Type::Bool);
                MirExpr::Unary {
                    op: convert_unaryop(HirUnaryOp::Not, ctx),
                    expr: Box::new(truthy),
                    ty: bool_ty,
                }
            }
            _ => MirExpr::Unary {
                op: convert_unaryop(op, ctx),
                expr: Box::new(self.convert_expr(
                    expr,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )),
                ty,
            },
        }
    }

    fn convert_bigint_unary(
        &mut self,
        bigint_op: RuntimeOp,
        expr: &HirExpr,
        _ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let inner_mir =
            self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
        let result_ty = types.intern(&Type::BigInt);
        let dest = self.fresh_local();
        self.push_temp_local(dest, result_ty);
        out.push(MirStmt::Runtime {
            op: bigint_op,
            args: vec![inner_mir],
            dest: Some(dest),
            ty: result_ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truthiness_of_null_and_void_is_false() {
        let mut converter = ExprConverter::new();
        let mut types = TypeTable::new();
        let value = MirExpr::Bool(false);
        for ty in [Type::Null, Type::Void] {
            let ty = types.intern(&ty);
            let mut out = Vec::new();
            let cond = converter.truthy_condition(&value, ty, &mut out, &mut types);
            assert_eq!(
                cond,
                Some(MirExpr::Bool(false)),
                "`{ty:?}` is falsy in JavaScript"
            );
            assert!(
                out.is_empty(),
                "a constant condition must not emit statements"
            );
        }
    }

    #[test]
    fn truthiness_of_an_object_is_still_true() {
        let mut converter = ExprConverter::new();
        let mut types = TypeTable::new();
        let value = MirExpr::Bool(false);
        for ty in [
            Type::Struct {
                id: StructId::from_raw(0),
            },
            Type::Array {
                element: TypeId::from_raw(0),
            },
        ] {
            let ty = types.intern(&ty);
            let mut out = Vec::new();
            let cond = converter.truthy_condition(&value, ty, &mut out, &mut types);
            assert_eq!(cond, Some(MirExpr::Bool(true)), "`{ty:?}` is always truthy");
        }
    }
}
