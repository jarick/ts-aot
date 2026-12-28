use std::collections::HashMap;

use ts_aot_core::{Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirCallee, HirExpr};
use ts_aot_ir_mir::{MirExpr, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::{
    has_potential_side_effects, hir_expr_type_id, is_weak_object_type,
};
use crate::hir_to_mir::converter::ExprConverter;

impl ExprConverter {
    pub(in crate::hir_to_mir::convert_expr) fn try_weakref_new_dispatch(
        &mut self,
        callee: &HirExpr,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        if !is_global_named(callee, "WeakRef") {
            return None;
        }
        let Some(target_ty) = weak_ref_target_ty(ty, self.expected_ty, args.first(), types) else {
            ctx.warning(
                "E0406",
                "WeakRef constructor requires a resolved WeakRef<T> target type; annotate the \
                 WeakRef with a concrete struct target type"
                    .to_string(),
                Span::new(0, 0),
            );
            return Some(MirExpr::Unit);
        };
        let weak_ref_ty = types.intern(&Type::WeakRef { target: target_ty });
        let target = match args.first() {
            Some(arg) => {
                self.convert_expr(arg, out, shared_struct_ids, shared_next_struct, types, ctx)
            }
            None => MirExpr::Unit,
        };
        for arg in args.iter().skip(1) {
            let mir =
                self.convert_expr(arg, out, shared_struct_ids, shared_next_struct, types, ctx);
            if has_potential_side_effects(&mir) {
                out.push(MirStmt::Expr(mir));
            }
        }
        let dest = self.fresh_local();
        self.push_temp_local(dest, weak_ref_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::WeakRefNew,
            args: vec![target],
            dest: Some(dest),
            ty: weak_ref_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_weakref_instance_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        _ty: TypeId,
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
            owner, field_name, ..
        } = inner.as_ref()
        else {
            return None;
        };
        if field_name.as_str() != "deref" {
            return None;
        }
        let owner_ty = hir_expr_type_id(owner)?;
        let Type::WeakRef { target } = types.resolve(owner_ty)? else {
            return None;
        };
        let target = *target;
        if !args.is_empty() {
            ctx.warning(
                "E0406",
                format!(
                    "WeakRef.prototype.deref requires exactly 0 argument(s); got {}",
                    args.len()
                ),
                Span::new(0, 0),
            );
            return Some(MirExpr::Unit);
        }
        let receiver_mir = self.convert_expr(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let dest = self.fresh_local();
        self.push_temp_local(dest, target);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::WeakRefDeref,
            args: vec![receiver_mir],
            dest: Some(dest),
            ty: target,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_weakset_new_dispatch(
        &mut self,
        callee: &HirExpr,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        if !is_global_named(callee, "WeakSet") {
            return None;
        }
        let weak_set_ty = match weak_set_key_ty(ty, self.expected_ty, types) {
            Some(key) => types.intern(&Type::WeakSet { key }),
            None => types.intern(&Type::WeakSet {
                key: TypeId::from_raw(0),
            }),
        };
        if !args.is_empty() {
            ctx.error(
                "E0406",
                format!(
                    "WeakSet constructor iterable initializer is not lowered to MIR yet; \
                     constructing a WeakSet with an iterable is refused instead of silently \
                     ignoring the initializer (got {} argument(s)), so create an empty WeakSet \
                     and add each key explicitly",
                    args.len()
                ),
                Span::new(0, 0),
            );
            for arg in args {
                let mir =
                    self.convert_expr(arg, out, shared_struct_ids, shared_next_struct, types, ctx);
                if has_potential_side_effects(&mir) {
                    out.push(MirStmt::Expr(mir));
                }
            }
        }
        let dest = self.fresh_local();
        self.push_temp_local(dest, weak_set_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::WeakSetNew,
            args: Vec::new(),
            dest: Some(dest),
            ty: weak_set_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_weakset_instance_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        _ty: TypeId,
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
            owner, field_name, ..
        } = inner.as_ref()
        else {
            return None;
        };
        let owner_ty = hir_expr_type_id(owner)?;
        let Type::WeakSet { key: _owner_key } = types.resolve(owner_ty)? else {
            return None;
        };
        let (op, expected_arity) = match field_name.as_str() {
            "add" => (RuntimeOp::WeakSetAdd, 1usize),
            "has" => (RuntimeOp::WeakSetHas, 1usize),
            "delete" => (RuntimeOp::WeakSetDelete, 1usize),
            _ => return None,
        };
        if args.len() != expected_arity {
            ctx.warning(
                "E0406",
                format!(
                    "WeakSet.prototype.{} requires exactly {} argument(s); got {}",
                    field_name.as_str(),
                    expected_arity,
                    args.len()
                ),
                Span::new(0, 0),
            );
            return Some(MirExpr::Unit);
        }
        let key_is_object =
            hir_expr_type_id(&args[0]).is_some_and(|ty| is_weak_object_type(ty, types));
        if key_is_object && !weak_key_root_supported(&args[0]) {
            ctx.warning(
                "E0406",
                "WeakSet keys must be local variables; field access (a.b) and index access (a[i]) \
                 expressions are not supported as WeakSet keys because the runtime tracks key \
                 identity via a per-key Rc binding allocated at the call site, which requires a \
                 local root."
                    .to_string(),
                args[0].span(),
            );
            return Some(MirExpr::Unit);
        }
        let receiver_mir = self.convert_expr(
            owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let arg_mir = self.convert_call_arg(
            &args[0],
            None,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let result_ty = match op {
            RuntimeOp::WeakSetAdd => owner_ty,
            _ => types.intern(&Type::Bool),
        };
        let dest = self.fresh_local();
        self.push_temp_local(dest, result_ty);
        out.push(MirStmt::Runtime {
            op,
            args: vec![receiver_mir, arg_mir],
            dest: Some(dest),
            ty: result_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }
}

fn is_global_named(expr: &HirExpr, name: &str) -> bool {
    matches!(expr, HirExpr::Global { name: n, .. } if n.as_str() == name)
}

fn weak_key_root_supported(expr: &HirExpr) -> bool {
    matches!(expr, HirExpr::Local { .. } | HirExpr::Global { .. })
}

fn weak_ref_target_ty(
    ty: TypeId,
    expected: Option<TypeId>,
    first: Option<&HirExpr>,
    types: &TypeTable,
) -> Option<TypeId> {
    if let Some(Type::WeakRef { target }) = types.resolve(ty) {
        return Some(*target);
    }
    if let Some(expected) = expected
        && let Some(Type::WeakRef { target }) = types.resolve(expected)
    {
        return Some(*target);
    }
    first
        .and_then(hir_expr_type_id)
        .filter(|ty| is_weak_object_type(*ty, types))
}

fn weak_set_key_ty(ty: TypeId, expected: Option<TypeId>, types: &TypeTable) -> Option<TypeId> {
    if let Some(Type::WeakSet { key }) = types.resolve(ty) {
        return Some(*key);
    }
    if let Some(expected) = expected
        && let Some(Type::WeakSet { key }) = types.resolve(expected)
    {
        return Some(*key);
    }
    None
}
