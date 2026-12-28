use std::collections::HashMap;

use ts_aot_core::{Span, StructId, Type, TypeId, TypeTable, integer_literal_needs_f64};
use ts_aot_ir_hir::{HirExpr, HirUnaryOp};
use ts_aot_ir_mir::{MirExpr, MirStmt};

use crate::PassContext;
use crate::hir_to_mir::converter::ExprConverter;

use super::call::is_numeric_type;

fn is_constant_literal(e: &MirExpr) -> bool {
    matches!(
        e,
        MirExpr::Unit
            | MirExpr::Bool(_)
            | MirExpr::Int { .. }
            | MirExpr::Float { .. }
            | MirExpr::String { .. }
            | MirExpr::Null { .. }
    )
}

fn is_effect_free_leaf(e: &MirExpr) -> bool {
    is_constant_literal(e) || matches!(e, MirExpr::Local(_) | MirExpr::Global(_))
}

pub(super) fn has_potential_side_effects(e: &MirExpr) -> bool {
    !is_effect_free_leaf(e)
}

pub(super) fn is_weak_object_type(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        Some(
            Type::Struct { .. }
                | Type::Array { .. }
                | Type::Fn { .. }
                | Type::Promise { .. }
                | Type::WeakMap { .. }
                | Type::WeakSet { .. }
                | Type::WeakRef { .. }
                | Type::ArrayBuffer
                | Type::Int8Array
                | Type::Uint8Array
                | Type::Uint8ClampedArray
                | Type::Int16Array
                | Type::Uint16Array
                | Type::Int32Array
                | Type::Uint32Array
                | Type::Float32Array
                | Type::Float64Array
        )
    )
}

pub(super) fn is_pure_place(e: &MirExpr) -> bool {
    if is_effect_free_leaf(e) {
        return true;
    }
    match e {
        MirExpr::Field { base, .. } => is_pure_place(base),
        MirExpr::Index { base, index, .. } => is_pure_place(base) && is_pure_place(index),
        _ => false,
    }
}

pub(super) fn is_place(e: &MirExpr) -> bool {
    match e {
        MirExpr::Local(_) | MirExpr::Global(_) => true,
        MirExpr::Field { base, .. } | MirExpr::Index { base, .. } => is_place(base),
        _ => false,
    }
}

pub(super) fn mir_expr_ty(e: &MirExpr) -> TypeId {
    match e {
        MirExpr::Int { ty, .. }
        | MirExpr::Float { ty, .. }
        | MirExpr::String { ty, .. }
        | MirExpr::Null { ty }
        | MirExpr::Field { ty, .. }
        | MirExpr::Index { ty, .. }
        | MirExpr::Call { ty, .. }
        | MirExpr::StructLiteral { ty, .. }
        | MirExpr::ResultOk { ty, .. }
        | MirExpr::ResultErr { ty, .. }
        | MirExpr::Propagate { ty, .. }
        | MirExpr::Binary { ty, .. }
        | MirExpr::Unary { ty, .. }
        | MirExpr::Await { ty, .. }
        | MirExpr::Yield { ty, .. }
        | MirExpr::OptionalChain { ty, .. }
        | MirExpr::IsSome { ty, .. }
        | MirExpr::UnwrapOptional { ty, .. }
        | MirExpr::IndirectCall { ty, .. }
        | MirExpr::TypeOf { ty, .. }
        | MirExpr::Cast { ty, .. }
        | MirExpr::TemplateStringsArray { ty, .. }
        | MirExpr::RegExp { ty, .. }
        | MirExpr::BigInt { ty, .. }
        | MirExpr::Import { ty, .. } => *ty,
        MirExpr::Unit | MirExpr::Bool(_) | MirExpr::Local(_) | MirExpr::Global(_) => {
            TypeId::from_raw(0)
        }
        MirExpr::Closure { fn_ty, .. } => *fn_ty,
    }
}

pub(super) fn is_zero_array_len_literal(arg: &HirExpr) -> bool {
    match arg {
        HirExpr::Int(0, _) => true,
        HirExpr::Float(bits, _) => *bits == 0 || *bits == (-0.0_f64).to_bits(),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => is_zero_array_len_literal(expr),
        _ => false,
    }
}

pub(super) fn is_numeric_type_for_array_len(arg: &HirExpr, types: &TypeTable) -> bool {
    if matches!(arg, HirExpr::Int(_, _) | HirExpr::Float(_, _)) {
        return true;
    }
    let Some(ty) = hir_expr_type_id(arg) else {
        return false;
    };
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

pub(crate) fn static_hir_ty(expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
    Some(match expr {
        HirExpr::Int(value, _) => types.intern(&if integer_literal_needs_f64(*value) {
            Type::F64
        } else {
            Type::I64
        }),
        HirExpr::Float(..) => types.intern(&Type::F64),
        HirExpr::String(..) => types.intern(&Type::String),
        HirExpr::Bool(..) => types.intern(&Type::Bool),
        HirExpr::Null(_) => types.intern(&Type::Null),
        HirExpr::Undefined(_) | HirExpr::Unit(_) => types.intern(&Type::Void),
        _ if expr.has_static_type() => expr.ty(),
        _ => return None,
    })
}

pub(crate) fn hir_expr_type_id(owner: &HirExpr) -> Option<TypeId> {
    match owner {
        HirExpr::Local { ty, .. }
        | HirExpr::Global { ty, .. }
        | HirExpr::Field { ty, .. }
        | HirExpr::Index { ty, .. }
        | HirExpr::Call { ty, .. }
        | HirExpr::DefaultConstruct { ty, .. }
        | HirExpr::Binary { ty, .. }
        | HirExpr::Unary { ty, .. }
        | HirExpr::StructLiteral { ty, .. }
        | HirExpr::ObjectLiteral { ty, .. }
        | HirExpr::Ternary { ty, .. }
        | HirExpr::ArrayLiteral { ty, .. }
        | HirExpr::Closure { ty, .. }
        | HirExpr::Await { ty, .. }
        | HirExpr::Yield { ty, .. }
        | HirExpr::Template { ty, .. }
        | HirExpr::New { ty, .. }
        | HirExpr::OptionalChain { ty, .. }
        | HirExpr::Assignment { ty, .. }
        | HirExpr::CompoundUpdate { ty, .. }
        | HirExpr::Sequence { ty, .. }
        | HirExpr::RegExp { ty, .. }
        | HirExpr::BigInt { ty, .. }
        | HirExpr::Import { ty, .. } => Some(*ty),
        HirExpr::TypeAssertion { target, .. } => Some(*target),
        HirExpr::Int(_, _)
        | HirExpr::Float(_, _)
        | HirExpr::String(_, _)
        | HirExpr::Bool(_, _)
        | HirExpr::Null(_)
        | HirExpr::Unit(_)
        | HirExpr::Undefined(_) => None,
    }
}

impl ExprConverter {
    pub(super) fn convert_length_argument(
        &mut self,
        args: &[HirExpr],
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
        noun: &str,
        note: &str,
    ) -> MirExpr {
        if args.is_empty() {
            ctx.warning(
                "E0406",
                format!("{noun} requires exactly 1 argument; got 0 — the length defaults to 0"),
                Span::new(0, 0),
            );
        } else if args.len() > 1 {
            ctx.warning(
                "E0406",
                format!(
                    "{noun} requires exactly 1 argument; got {} — extra arguments are ignored",
                    args.len()
                ),
                Span::new(0, 0),
            );
        }
        let length_mir = if let Some(first) = args.first() {
            let converted = self.convert_expr(
                first,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            if is_numeric_type_for_array_len(first, types) {
                if is_constant_literal(&converted) {
                    converted
                } else {
                    let ty = match mir_expr_ty(&converted) {
                        t if t.raw() != 0 => t,
                        _ => hir_expr_type_id(first).unwrap_or_else(|| types.intern(&Type::I64)),
                    };
                    let dest = self.fresh_local();
                    self.push_temp_local(dest, ty);
                    out.push(MirStmt::Let {
                        local: dest,
                        ty,
                        init: Some(converted),
                        mutable: false,
                    });
                    MirExpr::Local(dest)
                }
            } else {
                ctx.warning(
                    "E0406",
                    format!(
                        "{noun} length argument must be a number; got a non-numeric \
                         expression — the length defaults to 0{note}"
                    ),
                    Span::new(0, 0),
                );
                if has_potential_side_effects(&converted) {
                    out.push(MirStmt::Expr(converted));
                }
                MirExpr::Int {
                    value: 0,
                    ty: types.intern(&Type::I64),
                }
            }
        } else {
            MirExpr::Int {
                value: 0,
                ty: types.intern(&Type::I64),
            }
        };
        for extra_hir in args.iter().skip(1) {
            let extra = self.convert_expr(
                extra_hir,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            if has_potential_side_effects(&extra) {
                out.push(MirStmt::Expr(extra));
            }
        }
        length_mir
    }

    // Capture selection before argument statements, retaining the receiver as a place.
    pub(super) fn capture_place_indices(
        &mut self,
        hir: &HirExpr,
        place: MirExpr,
        types: &mut TypeTable,
        out: &mut Vec<MirStmt>,
    ) -> MirExpr {
        match (hir, place) {
            (
                HirExpr::Index {
                    owner,
                    index: hir_index,
                    ..
                },
                MirExpr::Index { base, index, ty },
            ) => {
                let base = self.capture_place_indices(owner, *base, types, out);
                let index_ty = self
                    .value_static_ty(hir_index, types)
                    .or_else(|| self.mir_expr_static_ty(&index, types))
                    .unwrap_or_else(|| mir_expr_ty(&index));
                let temp = self.fresh_local();
                self.push_temp_local_with_mut(temp, index_ty, false);
                out.push(MirStmt::Let {
                    local: temp,
                    ty: index_ty,
                    init: Some(*index),
                    mutable: false,
                });
                MirExpr::Index {
                    base: Box::new(base),
                    index: Box::new(MirExpr::Local(temp)),
                    ty,
                }
            }
            (HirExpr::Field { owner, .. }, MirExpr::Field { base, field, ty }) => {
                let base = self.capture_place_indices(owner, *base, types, out);
                MirExpr::Field {
                    base: Box::new(base),
                    field,
                    ty,
                }
            }
            (_, other) => other,
        }
    }

    pub(super) fn hoist_effectful_place_parts(
        &mut self,
        hir: &HirExpr,
        place: MirExpr,
        types: &mut TypeTable,
        hoisted: &mut Vec<MirStmt>,
    ) -> MirExpr {
        match (hir, place) {
            (
                HirExpr::Index {
                    owner: hir_owner,
                    index: hir_index,
                    ..
                },
                MirExpr::Index { base, index, ty },
            ) => {
                let base = self.hoist_effectful_place_parts(hir_owner, *base, types, hoisted);
                let index = if is_pure_place(&index) {
                    index
                } else {
                    Box::new(self.hoist_index_component(*index, hir_index, types, hoisted))
                };
                MirExpr::Index {
                    base: Box::new(base),
                    index,
                    ty,
                }
            }
            (
                HirExpr::Field {
                    owner: hir_owner, ..
                },
                MirExpr::Field { base, field, ty },
            ) => {
                let base = self.hoist_effectful_place_parts(hir_owner, *base, types, hoisted);
                MirExpr::Field {
                    base: Box::new(base),
                    field,
                    ty,
                }
            }
            (_, other) => other,
        }
    }

    fn hoist_index_component(
        &mut self,
        index: MirExpr,
        hir_index: &HirExpr,
        types: &mut TypeTable,
        hoisted: &mut Vec<MirStmt>,
    ) -> MirExpr {
        let known = self
            .value_static_ty(hir_index, types)
            .or_else(|| self.mir_expr_static_ty(&index, types))
            .filter(|ty| is_numeric_type(*ty, types));
        let (index_ty, init) = match known {
            Some(ty) => (ty, index),
            None => {
                let ty = types.intern(&Type::U64);
                (
                    ty,
                    MirExpr::Cast {
                        expr: Box::new(index),
                        ty,
                    },
                )
            }
        };
        let temp = self.fresh_local();
        self.push_temp_local_with_mut(temp, index_ty, false);
        hoisted.push(MirStmt::Let {
            local: temp,
            ty: index_ty,
            init: Some(init),
            mutable: false,
        });
        MirExpr::Local(temp)
    }
}

#[cfg(test)]
mod receiver_index_tests {
    use super::*;
    use ts_aot_core::{Atom, LocalId};

    #[test]
    fn capturing_a_string_key_preserves_its_type_and_value() {
        let mut types = TypeTable::new();
        let string_ty = types.intern(&Type::String);
        let owner_ty = types.intern(&Type::Error);
        let owner = LocalId::from_raw(10);
        let key = Atom::from("selected");
        let hir = HirExpr::Index {
            owner: Box::new(HirExpr::Local {
                id: owner,
                ty: owner_ty,
                span: Span::default(),
            }),
            index: Box::new(HirExpr::String(key.clone(), Span::default())),
            ty: owner_ty,
            span: Span::default(),
        };
        let place = MirExpr::Index {
            base: Box::new(MirExpr::Local(owner)),
            index: Box::new(MirExpr::String {
                id: key.clone(),
                ty: string_ty,
            }),
            ty: owner_ty,
        };
        let mut converter = ExprConverter::default();
        let mut out = Vec::new();
        let captured = converter.capture_place_indices(&hir, place, &mut types, &mut out);
        let [
            MirStmt::Let {
                local,
                ty,
                init: Some(MirExpr::String { id, .. }),
                ..
            },
        ] = out.as_slice()
        else {
            panic!("string key must be captured without a numeric cast: {out:?}");
        };
        assert_eq!(*ty, string_ty);
        assert_eq!(id, &key);
        assert!(matches!(captured, MirExpr::Index { base, index, .. }
            if matches!(*base, MirExpr::Local(id) if id == owner)
                && matches!(*index, MirExpr::Local(id) if id == *local)));
    }
}
