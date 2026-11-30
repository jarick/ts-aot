use std::collections::HashMap;

use ts_aot_core::{Atom, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::HirExpr;
use ts_aot_ir_mir::{MirExpr, MirStmt};

use crate::PassContext;
use crate::hir_to_mir::converter::{ExprConverter, build_class_index, class_at_path};

mod array_buffer_dispatch;
mod array_instance_dispatch;
mod bigint_dispatch;
mod binary;
mod call;
mod control;
mod date_dispatch;
mod extras;
mod fallback_dispatch;
mod function_dispatch;
pub(crate) mod globals;
mod json_dispatch;
mod literals;
mod place;
mod runtime_dispatch;
mod string_dispatch;
mod symbol_dispatch;
mod template;
mod typed_array_dispatch;
pub(super) mod util;
pub(crate) mod weakmap_dispatch;

impl ExprConverter {
    pub(super) fn convert_expr(
        &mut self,
        e: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        match e {
            HirExpr::Unit(_) => MirExpr::Unit,
            HirExpr::Bool(b, _) => MirExpr::Bool(*b),
            HirExpr::Int(v, _) => MirExpr::Int {
                value: i128::from(*v),
                ty: types.intern(&Type::I64),
            },
            HirExpr::Float(bits, _) => MirExpr::Float {
                value: f64::from_bits(*bits),
                ty: types.intern(&Type::F64),
            },
            HirExpr::String(id, _) => MirExpr::String {
                id: id.clone(),
                ty: types.intern(&Type::String),
            },
            HirExpr::Null(_) => MirExpr::Null {
                ty: types.intern(&Type::Null),
            },
            HirExpr::Undefined(_) => MirExpr::Unit,
            HirExpr::Local { id, .. } => self.map_local(*id),
            HirExpr::DefaultConstruct { ty, span } => self.convert_default_construct(
                *ty,
                *span,
                out,
                shared_struct_ids,
                shared_next_struct,
                ctx,
            ),
            HirExpr::Global { name, .. } => MirExpr::Global(name.clone()),
            HirExpr::Field {
                owner,
                field,
                field_name,
                ty,
                ..
            } => {
                if let Some(mir) = self.try_math_constant_dispatch(
                    owner,
                    field_name.as_str(),
                    e.span(),
                    types,
                    ctx,
                ) {
                    return mir;
                }
                if let Some(mir) = self.try_array_len_property_dispatch(
                    owner,
                    field_name.as_str(),
                    *ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                ) {
                    return mir;
                }
                if let Some(mir) = self.try_string_len_property_dispatch(
                    owner,
                    field_name.as_str(),
                    *ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                ) {
                    return mir;
                }
                if let Some(mir) = self.try_accessor_getter_dispatch(
                    owner,
                    field_name,
                    *ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                ) {
                    return mir;
                }
                let resolved_field =
                    self.resolve_field_id(owner, field_name, *field, shared_struct_ids, types, ctx);
                let gen_yield_inner = match types.resolve(owner.ty()) {
                    Some(Type::AsyncGenYield { inner }) => Some(*inner),
                    _ => None,
                };
                let field_ty = if let Some(inner) = gen_yield_inner {
                    match field_name.as_str() {
                        "value" => types.intern(&Type::Optional {
                            inner,
                            nullish: ts_aot_core::NullishKinds::UNDEFINED_ONLY,
                        }),
                        "done" => types.intern(&Type::Bool),
                        _ => *ty,
                    }
                } else if matches!(types.resolve(*ty), None | Some(Type::Error)) {
                    self.declared_field_value_ty(owner, field_name, types)
                        .unwrap_or(*ty)
                } else {
                    *ty
                };
                MirExpr::Field {
                    base: Box::new(self.convert_expr(
                        owner,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )),
                    field: resolved_field,
                    ty: field_ty,
                }
            }
            HirExpr::Index {
                owner, index, ty, ..
            } => {
                if index_base_is_tuple(owner.ty(), types) {
                    ctx.error(
                        "E0420",
                        "indexing a tuple is not supported in this AOT target: a tuple is erased \
                         to `()` and has no Rust value representation, so its elements cannot be \
                         read by index; use a homogeneous array type such as `number[]` instead"
                            .to_owned(),
                        owner.span(),
                    );
                    return MirExpr::Unit;
                }
                let resolved_index_ty = types
                    .resolve(owner.ty())
                    .and_then(|t| match t {
                        Type::Array { element } => Some(*element),
                        _ => None,
                    })
                    .unwrap_or(*ty);
                MirExpr::Index {
                    base: Box::new(self.convert_expr(
                        owner,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )),
                    index: Box::new(self.convert_expr(
                        index,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )),
                    ty: resolved_index_ty,
                }
            }
            HirExpr::Call {
                callee,
                args,
                type_args,
                ty,
                ..
            } => self.convert_call(
                callee,
                args,
                type_args,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Binary {
                op, lhs, rhs, ty, ..
            } => self.convert_binary(
                *op,
                lhs,
                rhs,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Unary { op, expr, ty, .. } => self.convert_unary(
                *op,
                expr,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::StructLiteral { ty, fields, .. } => self.convert_struct_literal(
                *ty,
                fields,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::ObjectLiteral { .. } => self.convert_object_literal(ctx),
            HirExpr::Sequence { exprs, .. } => self.convert_sequence(
                exprs,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::RegExp {
                pattern, flags, ty, ..
            } => self.convert_regexp(pattern.as_str(), flags.as_str(), *ty),
            HirExpr::BigInt { value, ty, .. } => self.convert_bigint(value.as_str(), *ty),
            HirExpr::Import { source, ty, .. } => self.convert_import(
                source,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ty,
                ..
            } => self.convert_ternary(
                cond,
                then_branch,
                else_branch,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::ArrayLiteral { elements, ty, .. } => self.convert_array_literal(
                elements,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Closure {
                ty: closure_hir_ty, ..
            } => self.convert_closure(
                e,
                *closure_hir_ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Await { expr, ty, .. } => self.convert_await(
                expr,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Yield { expr, ty, .. } => self.convert_yield(
                expr.as_deref(),
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Template {
                tag,
                expressions,
                cooked_parts,
                ty,
                ..
            } => self.convert_template(
                tag.as_deref(),
                expressions,
                cooked_parts,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::New {
                callee, args, ty, ..
            } => self.convert_new(
                callee,
                args,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::OptionalChain { base, .. } => self.convert_optional_chain(
                base,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::TypeAssertion { expr, target, .. } => self.convert_type_assertion(
                expr,
                *target,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::Assignment {
                target, value, ty, ..
            } => self.convert_assignment(
                target,
                value,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
            HirExpr::CompoundUpdate {
                target,
                op,
                rhs,
                post,
                ty,
                ..
            } => self.convert_compound_update(
                target,
                *op,
                rhs,
                *post,
                *ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ),
        }
    }

    pub(super) fn declared_field_value_ty(
        &self,
        owner: &HirExpr,
        field_name: &Atom,
        types: &mut TypeTable,
    ) -> Option<TypeId> {
        let owner_ty = if matches!(owner, HirExpr::Call { .. })
            && matches!(types.resolve(owner.ty()), Some(Type::Error) | None)
        {
            self.expr_type(owner, types).unwrap_or_else(|| owner.ty())
        } else {
            owner.ty()
        };
        let owner_ty = match types.resolve(owner_ty) {
            Some(Type::Optional { inner, .. }) => *inner,
            _ => owner_ty,
        };
        let class_index = self
            .class_index
            .get_or_init(|| build_class_index(&self.program.declarations));
        let class = class_at_path(
            &self.program.declarations,
            class_index.get(&owner_ty)?.clone(),
        )?;
        let field = class
            .fields
            .iter()
            .find(|field| field.name == *field_name)?;
        (!matches!(types.resolve(field.ty), None | Some(Type::Error))).then_some(field.ty)
    }
}

fn index_base_is_tuple(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        Some(Type::Tuple { .. }) => true,
        Some(Type::Optional { inner, .. }) => {
            matches!(types.resolve(*inner), Some(Type::Tuple { .. }))
        }
        _ => false,
    }
}
