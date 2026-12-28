use std::collections::HashMap;

use ts_aot_core::{Atom, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirExpr, HirUnaryOp};
use ts_aot_ir_mir::{MirExpr, MirStmt, UnaryOp};

use crate::PassContext;
use crate::hir_to_mir::converter::{ExprConverter, build_class_index, class_at_path};
use globals::builtin_number_global_constant;

mod array_buffer_dispatch;
mod array_instance_dispatch;
mod bigint_dispatch;
mod binary;
mod call;
pub(crate) mod control;
mod date_dispatch;
mod extras;
mod fallback_dispatch;
mod function_dispatch;
pub(crate) mod globals;
mod json_dispatch;
mod literals;
mod place;
pub(crate) mod rebind;
mod receiver;
mod runtime_dispatch;
mod string_dispatch;
mod symbol_dispatch;
mod template;
mod typed_array_dispatch;
pub(super) mod util;
mod weak_builtins_dispatch;
pub(crate) mod weakmap_dispatch;

pub(super) const ARRAY_INDEX_DIAG: &str = "E0424";
pub(super) const ARRAY_LENGTH_DIAG: &str = "E0425";

const MAX_ARRAY_INDEX_EXCLUSIVE: f64 = 4_294_967_295.0;

pub(super) fn owner_is_array(owner_ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(owner_ty) {
        Some(Type::Array { .. }) => true,
        Some(Type::Optional { inner, .. }) => {
            matches!(types.resolve(*inner), Some(Type::Array { .. }))
        }
        _ => false,
    }
}

fn array_index_literal_value(value: &MirExpr) -> Option<f64> {
    match value {
        MirExpr::Int { value, .. } => Some(*value as f64),
        MirExpr::Float { value, .. } => Some(*value),
        MirExpr::Unary {
            op: UnaryOp::Neg,
            expr,
            ..
        } => array_index_literal_value(expr).map(|value| -value),
        _ => None,
    }
}

fn is_array_index_number(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && (0.0..MAX_ARRAY_INDEX_EXCLUSIVE).contains(&value)
}

fn array_index_key_text(index: &HirExpr) -> String {
    match index {
        HirExpr::String(text, _) => format!("\"{text}\""),
        HirExpr::Bool(value, _) => value.to_string(),
        HirExpr::Undefined(_) => "undefined".to_owned(),
        HirExpr::Null(_) => "null".to_owned(),
        HirExpr::Global { name, .. } => name.as_str().to_owned(),
        HirExpr::Int(value, _) => value.to_string(),
        HirExpr::Float(bits, _) => f64::from_bits(*bits).to_string(),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => format!("-{}", array_index_key_text(expr)),
        HirExpr::Sequence { exprs, .. } => exprs
            .last()
            .map_or_else(|| "this value".to_owned(), array_index_key_text),
        _ => "this value".to_owned(),
    }
}

fn array_index_error(index: &HirExpr, ctx: &mut PassContext) {
    let key = array_index_key_text(index);
    ctx.error(
        ARRAY_INDEX_DIAG,
        format!(
            "`{key}` is not an AOT array index: JavaScript spells an array index as an integer in \
             0..4294967295, so `{key}` addresses a non-index property, and the AOT array is a \
             dense vector that owns only its indices and `length`; use an integer index, or hold \
             the keyed data in a record or class whose fields the target can name"
        ),
        index.span(),
    );
}

impl ExprConverter {
    pub(super) fn convert_array_index(
        &mut self,
        index: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let value = self.convert_expr(
            index,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        if let Some(literal) = array_index_literal_value(&value) {
            if !is_array_index_number(literal) {
                array_index_error(index, ctx);
                return MirExpr::Unit;
            }
            return MirExpr::Int {
                value: literal as i128,
                ty: types.intern(&Type::I64),
            };
        }
        match &value {
            MirExpr::Bool(_) | MirExpr::Unit | MirExpr::Null { .. } => {
                array_index_error(index, ctx);
                return MirExpr::Unit;
            }
            MirExpr::Global(name) if name.as_str() == "NaN" || name.as_str() == "Infinity" => {
                array_index_error(index, ctx);
                return MirExpr::Unit;
            }
            MirExpr::String { id, .. } => {
                return match ts_aot_core::canonical_integer_index(id.as_str()) {
                    Some(value) => MirExpr::Int {
                        value: i128::from(value),
                        ty: types.intern(&Type::I64),
                    },
                    None => {
                        array_index_error(index, ctx);
                        MirExpr::Unit
                    }
                };
            }
            _ => {}
        }
        match self
            .effective_index_ty(index, types)
            .and_then(|ty| types.resolve(ty))
            .cloned()
        {
            Some(Type::F32 | Type::F64) => value,
            Some(Type::Error) | None => value,
            Some(
                Type::I8
                | Type::I16
                | Type::I32
                | Type::I64
                | Type::U8
                | Type::U16
                | Type::U32
                | Type::U64,
            ) => value,
            _ => {
                array_index_error(index, ctx);
                MirExpr::Unit
            }
        }
    }

    fn effective_index_ty(&self, index: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
        match index {
            HirExpr::Sequence { exprs, .. } => {
                let last = exprs.last()?;
                self.effective_index_ty(last, types)
            }
            other => self.operand_static_ty(other, types),
        }
    }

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
                value: *v,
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
            HirExpr::Global { name, ty, .. } => {
                if self.global_decl_type(name).is_none()
                    && matches!(types.resolve(*ty), None | Some(Type::Error))
                    && let Some(value) = builtin_number_global_constant(name.as_str())
                {
                    let f64_ty = types.intern(&Type::F64);
                    return MirExpr::Float { value, ty: f64_ty };
                }
                MirExpr::Global(name.clone())
            }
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
                if let Some(mir) = self.try_number_constant_dispatch(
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
                let owner_mir = self.convert_expr(
                    owner,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let owner_mir = match types.resolve(owner.ty()) {
                    Some(Type::Optional { inner, .. })
                        if !matches!(owner.as_ref(), HirExpr::OptionalChain { .. }) =>
                    {
                        MirExpr::UnwrapOptional {
                            expr: Box::new(owner_mir),
                            ty: *inner,
                        }
                    }
                    _ => owner_mir,
                };
                MirExpr::Field {
                    base: Box::new(owner_mir),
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
                let owner_mir = self.convert_expr(
                    owner,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let resolved_index_ty = types
                    .resolve(owner.ty())
                    .and_then(|t| match t {
                        Type::Array { element } => Some(*element),
                        _ => None,
                    })
                    .or_else(|| {
                        owner_mir.ty().and_then(|owner_ty| {
                            types.resolve(owner_ty).and_then(|t| match t {
                                Type::Array { element } => Some(*element),
                                _ => None,
                            })
                        })
                    })
                    .unwrap_or(*ty);
                let checkpoint = out.len();
                let index_mir = if owner_is_array(owner.ty(), types) {
                    self.convert_array_index(
                        index,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )
                } else {
                    self.convert_expr(
                        index,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    )
                };
                let (owner_mir, materialize_index, guard_snapshot) = self
                    .snapshot_receiver_before_index(
                        owner_mir, owner, index, checkpoint, out, types, ctx,
                    );
                let index_mir = if guard_snapshot {
                    let index_mir = self.materialize_index_if_needed(index_mir, out, types);
                    self.push_snapshot_read_guard(&owner_mir, &index_mir, out, types);
                    index_mir
                } else if materialize_index && !matches!(owner_mir, MirExpr::Global(_)) {
                    self.materialize_index_if_needed(index_mir, out, types)
                } else {
                    index_mir
                };
                MirExpr::Index {
                    base: Box::new(owner_mir),
                    index: Box::new(index_mir),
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
            HirExpr::Yield { expr, ty, span } => self.convert_yield(
                expr.as_deref(),
                *ty,
                *span,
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
