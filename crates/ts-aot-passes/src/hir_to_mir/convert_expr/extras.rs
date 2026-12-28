use std::collections::HashMap;

use ts_aot_core::{FunctionId, LocalId, Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::HirExpr;
use ts_aot_ir_mir::{MirExpr, MirLocalDecl, MirParam, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::globals::is_string_typed_source;
use crate::hir_to_mir::convert_expr::rebind::declares_name;
use crate::hir_to_mir::convert_expr::util::{
    has_potential_side_effects, is_numeric_type_for_array_len, is_zero_array_len_literal,
    mir_expr_ty,
};
use crate::hir_to_mir::convert_expr::{ARRAY_LENGTH_DIAG, owner_is_array};
use crate::hir_to_mir::converter::{ClassAllocTarget, ExprConverter};

fn optional_chain_index_element_ty(
    base: &HirExpr,
    types: &mut TypeTable,
) -> Option<(TypeId, TypeId)> {
    let HirExpr::Index { owner, .. } = base else {
        return None;
    };
    let owner_ty = crate::monomorphize::hir_expr_ty(owner, types)?;
    let element = match types.resolve(owner_ty) {
        Some(Type::Array { element }) => *element,
        _ => return None,
    };
    let inner = match types.resolve(element) {
        Some(Type::Optional { inner, .. }) => *inner,
        _ => return None,
    };
    let opt_ty = types.intern(&Type::Optional {
        inner,
        nullish: ts_aot_core::NullishKinds::UNDEFINED_ONLY,
    });
    Some((element, opt_ty))
}

pub(super) fn optional_index_read<'a>(
    lhs: &'a HirExpr,
    types: &mut TypeTable,
) -> Option<(&'a HirExpr, &'a HirExpr, TypeId, RuntimeOp)> {
    let HirExpr::Index { owner, index, .. } = lhs else {
        return None;
    };
    let element = match types.resolve(owner.ty()) {
        Some(Type::Array { element }) => *element,
        _ => return None,
    };
    if matches!(types.resolve(element), None | Some(Type::Error)) {
        return None;
    }
    let (read_ty, op) = match types.resolve(element) {
        Some(Type::Optional { .. }) => (element, RuntimeOp::ArrayGetOrDefault),
        _ => (
            types.intern(&Type::Optional {
                inner: element,
                nullish: ts_aot_core::NullishKinds::UNDEFINED_ONLY,
            }),
            RuntimeOp::ArrayGetOptional,
        ),
    };
    Some((owner.as_ref(), index.as_ref(), read_ty, op))
}

fn optional_index_init_position(
    local: LocalId,
    out: &[MirStmt],
    types: &TypeTable,
) -> Option<usize> {
    out.iter().position(|stmt| {
        let MirStmt::Let {
            local: declared,
            ty,
            init: Some(MirExpr::Index { ty: element_ty, .. }),
            ..
        } = stmt
        else {
            return false;
        };
        *declared == local
            && *ty == *element_ty
            && matches!(types.resolve(*ty), Some(Type::Optional { .. }))
    })
}

impl ExprConverter {
    fn propagate_constructor_throws(
        &mut self,
        ctor: FunctionId,
        call: MirExpr,
        ty: TypeId,
        span: Span,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let Some((name, callee_throws)) = self.function_id_throws(ctor) else {
            return call;
        };
        let ctor_name = name
            .strip_suffix("::constructor")
            .unwrap_or(name.as_str())
            .to_owned();
        let message = match self.current_throws {
            None => format!(
                "the constructor of `{ctor_name}` may throw, but the enclosing context cannot \
                 propagate it (a generator, a closure body or top-level code does not return a \
                 `Result`)"
            ),
            Some(current) if current != callee_throws => format!(
                "the constructor of `{ctor_name}` throws an error type the enclosing function does \
                 not propagate; make both throw the same type"
            ),
            Some(_) if self.try_depth > 0 => format!(
                "the constructor of `{ctor_name}` may throw, and this AOT target cannot catch an \
                 error raised inside a constructor: call `new` outside the `try`"
            ),
            Some(_) => {
                return MirExpr::Propagate {
                    expr: Box::new(call),
                    ty,
                };
            }
        };
        ctx.error(
            crate::hir_to_mir::convert_expr::call::THROW_PROPAGATION_DIAG,
            message,
            span,
        );
        call
    }

    pub(crate) fn class_literal_local(
        &mut self,
        ty: TypeId,
        target: ClassAllocTarget<'_>,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> ts_aot_core::LocalId {
        let ClassAllocTarget {
            struct_id,
            out,
            shared_struct_ids,
            shared_next_struct,
        } = target;
        let mut lit_fields: Vec<(ts_aot_core::FieldId, MirExpr)> = Vec::new();
        let init_names: Vec<(ts_aot_core::Atom, ts_aot_ir_hir::HirExpr)> = {
            let found = crate::hir_to_mir::convert_expr::rebind::find_class_by_type(
                &self.program.declarations,
                &mut Vec::new(),
                types,
                ty,
            );
            found.map_or_else(Vec::new, |(class, _)| {
                crate::hir_to_mir::converter::class_field_init_chain(
                    &self.program.declarations,
                    &self.program.class_field_inits,
                    class,
                )
            })
        };
        let hoist_through = init_names
            .iter()
            .enumerate()
            .filter(|(index, (fname, _))| {
                init_names[index + 1..]
                    .iter()
                    .any(|(later, _)| later == fname)
            })
            .map(|(index, _)| index)
            .max();
        for (index, (fname, init)) in init_names.iter().enumerate() {
            let Some(&fid) = self.field_id_lookup.get(&(struct_id, fname.clone())) else {
                continue;
            };
            let value =
                self.convert_expr(init, out, shared_struct_ids, shared_next_struct, types, ctx);
            let overridden_later = init_names[index + 1..]
                .iter()
                .any(|(later, _)| later == fname);
            if overridden_later {
                if has_potential_side_effects(&value) {
                    out.push(MirStmt::Expr(value));
                }
            } else if hoist_through.is_some_and(|cutoff| index <= cutoff) {
                let temp = self.fresh_local();
                let declared = crate::hir_to_mir::convert_expr::util::hir_expr_type_id(init)
                    .filter(|ty| !matches!(types.resolve(*ty), None | Some(Type::Error)));
                match declared {
                    Some(ty) => {
                        self.push_temp_local(temp, ty);
                        out.push(MirStmt::Let {
                            local: temp,
                            ty,
                            init: Some(value),
                            mutable: false,
                        });
                    }
                    None => {
                        let unknown = types.intern(&Type::Error);
                        self.push_temp_local(temp, unknown);
                        out.push(MirStmt::LetInfer {
                            local: temp,
                            init: value,
                        });
                    }
                }
                lit_fields.push((fid, MirExpr::Local(temp)));
            } else {
                lit_fields.push((fid, value));
            }
        }
        let alloc_id = self.fresh_local();
        self.push_temp_local(alloc_id, ty);
        out.push(MirStmt::Let {
            local: alloc_id,
            ty,
            init: Some(MirExpr::StructLiteral {
                struct_id,
                fields: lit_fields,
                ty,
            }),
            mutable: true,
        });
        alloc_id
    }

    pub(super) fn alloc_class_instance(
        &mut self,
        ty: TypeId,
        target: ClassAllocTarget<'_>,
        span: Span,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> ts_aot_core::LocalId {
        if self.class_alloc_in_progress.contains(&ty) {
            let alloc_id = self.fresh_local();
            self.push_temp_local(alloc_id, ty);
            let callee = self.class_alloc_helper(ty, target.struct_id);
            let throws = self.class_field_init_throws(ty, types);
            let call = MirExpr::Call {
                callee,
                args: Vec::new(),
                ty,
            };
            let init = match throws {
                Some(callee_throws) => {
                    if self.class_field_init_throws_conflict(ty, callee_throws, span, ctx, types) {
                        call
                    } else {
                        MirExpr::Propagate {
                            expr: Box::new(call),
                            ty,
                        }
                    }
                }
                None => call,
            };
            target.out.push(MirStmt::Let {
                local: alloc_id,
                ty,
                init: Some(init),
                mutable: true,
            });
            return alloc_id;
        }
        let conflict = match self.class_field_init_throws(ty, types) {
            Some(throws) => self.class_field_init_throws_conflict(ty, throws, span, ctx, types),
            None => false,
        };
        if conflict {
            let alloc_id = self.fresh_local();
            self.push_temp_local(alloc_id, ty);
            target.out.push(MirStmt::Let {
                local: alloc_id,
                ty,
                init: Some(MirExpr::StructLiteral {
                    struct_id: target.struct_id,
                    fields: Vec::new(),
                    ty,
                }),
                mutable: true,
            });
            return alloc_id;
        }
        self.class_alloc_in_progress.push(ty);
        let alloc_id = self.class_literal_local(ty, target, types, ctx);
        self.class_alloc_in_progress.pop();
        alloc_id
    }

    fn class_field_init_throws_conflict(
        &mut self,
        ty: TypeId,
        callee_throws: TypeId,
        span: Span,
        ctx: &mut PassContext,
        types: &TypeTable,
    ) -> bool {
        let class_name = self
            .class_key_for_ty(ty)
            .map_or_else(String::new, |key| key.as_str().to_owned());
        let callee_name = crate::hir_to_mir::program::throw_type_name(types, callee_throws);
        let message = if self.try_depth > 0 {
            format!(
                "the field initializer of `{class_name}` may throw `{callee_name}`, and this AOT \
                 target cannot catch an error raised inside a callee: a `try`/`catch` only handles \
                 the enclosing function's own `throw`s. Construct it outside the `try`, or handle \
                 the error in the field initializer"
            )
        } else {
            match self.current_throws {
                Some(current) if types.resolve(current) == types.resolve(callee_throws) => {
                    return false;
                }
                Some(current) => {
                    let current_name = crate::hir_to_mir::program::throw_type_name(types, current);
                    format!(
                        "the field initializer of `{class_name}` throws `{callee_name}`, but the \
                         enclosing function propagates `{current_name}`: this AOT target keeps one \
                         error type per function. Make both throw the same type, or handle the \
                         error in the field initializer"
                    )
                }
                None => format!(
                    "the field initializer of `{class_name}` may throw `{callee_name}`, so \
                     constructing it needs a context that propagates `{callee_name}`, and this one \
                     propagates no error type. Construct it from a function whose own body throws \
                     `{callee_name}`, or handle the error in the field initializer"
                ),
            }
        };
        ctx.error(
            crate::hir_to_mir::convert_expr::call::THROW_PROPAGATION_DIAG,
            message,
            span,
        );
        true
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn convert_default_construct(
        &mut self,
        ty: TypeId,
        span: ts_aot_core::Span,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let Some(class) = self
            .program
            .declarations
            .iter()
            .find_map(|decl| match decl {
                ts_aot_ir_hir::HirDecl::Class(c) if c.ty == ty => Some(c),
                _ => None,
            })
            && !class.type_params.is_empty()
        {
            ctx.error(
                "E0300",
                format!(
                    "`{}` is a generic class expression; generic classes are not specialized \
                     yet, so its fields would name a type the generated crate does not declare",
                    class.name.as_str()
                ),
                span,
            );
            return MirExpr::Unit;
        }
        let struct_id = self.lookup_or_alloc_struct_id(ty, shared_struct_ids, shared_next_struct);
        let alloc_id = self.fresh_local();
        self.push_temp_local(alloc_id, ty);
        out.push(MirStmt::Let {
            local: alloc_id,
            ty,
            init: Some(MirExpr::StructLiteral {
                struct_id,
                fields: Vec::new(),
                ty,
            }),
            mutable: true,
        });
        MirExpr::Local(alloc_id)
    }
    pub(super) fn convert_new(
        &mut self,
        callee: &HirExpr,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let HirExpr::Global { name, .. } = callee
            && name.as_str() == "Array"
            && !declares_name(&self.program.declarations, name)
            && matches!(
                types.resolve(ty),
                None | Some(Type::Error | Type::Array { .. })
            )
        {
            return self.convert_new_array(
                callee,
                args,
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if matches!(callee, HirExpr::Global { name, .. } if name.as_str() == "Date") {
            return self.convert_new_date(
                callee,
                args,
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if matches!(callee, HirExpr::Global { name, .. } if name.as_str() == "ArrayBuffer") {
            return self.convert_new_array_buffer(
                callee,
                args,
                ty,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if let Some(mir) = self.try_typed_array_new_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_weakmap_new_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_weakref_new_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        if let Some(mir) = self.try_weakset_new_dispatch(
            callee,
            args,
            ty,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        ) {
            return mir;
        }
        let callee_mir = self.convert_expr(
            callee,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        if has_potential_side_effects(&callee_mir) {
            out.push(MirStmt::Expr(callee_mir));
        }
        let struct_id = self.lookup_or_alloc_struct_id(ty, shared_struct_ids, shared_next_struct);
        let class_name = match callee {
            HirExpr::Global { name, .. } => Some(name.as_str().to_owned()),
            _ => None,
        };
        let is_user_class = match callee {
            HirExpr::Global { name, .. } => self.lookup_class_struct_by_name(name).is_some(),
            _ => false,
        };
        if let Some(name) = class_name.as_deref()
            && let Some(class) = self
                .program
                .declarations
                .iter()
                .find_map(|decl| match decl {
                    ts_aot_ir_hir::HirDecl::Class(c) if c.name.as_str() == name => Some(c),
                    _ => None,
                })
            && !class.type_params.is_empty()
        {
            ctx.error(
                "E0300",
                format!(
                    "`new {name}()` instantiates a generic class; generic classes are not \
                     specialized yet, so its fields would name a type the generated crate does \
                     not declare"
                ),
                callee.span(),
            );
            return MirExpr::Unit;
        }
        let ctor_key = (
            struct_id,
            ts_aot_core::Atom::new_inline("constructor"),
            false,
        );
        let ctor = self.method_map.get(&ctor_key).copied();
        let ctor_args: Option<Vec<MirExpr>> = if ctor.is_some() {
            let param_tys = self.method_param_tys.get(&ctor_key).cloned();
            let param_optional = self.method_param_optional.get(&ctor_key).cloned();
            let ctor_rest = self
                .method_param_rest
                .get(&ctor_key)
                .copied()
                .unwrap_or(false);
            let offset = 1;
            let declared_all = param_optional.as_ref().map_or(0, Vec::len);
            let fixed = if ctor_rest {
                declared_all.saturating_sub(1)
            } else {
                declared_all
            };
            let declared = fixed.saturating_sub(offset);
            let rest_element = if ctor_rest {
                param_tys
                    .as_ref()
                    .and_then(|tys| tys.get(fixed).copied())
                    .and_then(|ty| super::call::rest_element_ty(ty, types))
            } else {
                None
            };
            let expected_at = |i: usize| -> Option<TypeId> {
                let index = i.saturating_add(offset);
                if index < fixed {
                    return param_tys.as_ref().and_then(|tys| tys.get(index).copied());
                }
                rest_element
            };
            if let Some(optional) = &param_optional {
                let required = optional
                    .iter()
                    .skip(offset)
                    .take(declared)
                    .rposition(|optional| !*optional)
                    .map_or(0, |last| last.saturating_add(1));
                if args.len() < required || (!ctor_rest && args.len() > declared) {
                    let declares = if ctor_rest {
                        format!("at least {declared} plus a rest parameter")
                    } else {
                        format!("{declared}")
                    };
                    ctx.error(
                        "P0004",
                        format!(
                            "`new` passes {passed} argument(s) to the constructor of `{}`, \
                             which requires {required} and declares {declares} parameter(s)",
                            class_name.as_deref().unwrap_or("<anonymous class>"),
                            passed = args.len(),
                        ),
                        callee.span(),
                    );
                }
            }
            let mut materialized: Vec<MirExpr> = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                let expected = expected_at(i);
                if let Some(param_ty) = expected {
                    crate::hir_to_mir::nullish::check_argument_nullish_write(
                        a,
                        param_ty,
                        types,
                        a.span(),
                        ctx,
                        "this constructor parameter",
                    );
                    super::control::is_call_argument_compatible(
                        a,
                        self.call_argument_effective_ty(a, types),
                        param_ty,
                        types,
                        a.span(),
                        ctx,
                        self,
                    );
                }
                let value = self.convert_call_arg(
                    a,
                    expected,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                if has_potential_side_effects(&value) {
                    let mut value_ty = mir_expr_ty(&value);
                    if matches!(types.resolve(value_ty), None | Some(Type::Error))
                        && let Some(param_ty) = expected
                    {
                        value_ty = param_ty;
                    }
                    let temp = self.fresh_local();
                    self.push_temp_local(temp, value_ty);
                    out.push(MirStmt::Let {
                        local: temp,
                        ty: value_ty,
                        init: Some(value),
                        mutable: false,
                    });
                    materialized.push(MirExpr::Local(temp));
                } else {
                    materialized.push(value);
                }
            }
            while materialized.len() < declared {
                materialized.push(MirExpr::Unit);
            }
            if ctor_rest
                && let Some(tys) = &param_tys
                && let Some(rest_ty) = tys.get(fixed).copied()
            {
                let extras = materialized.split_off(declared);
                let packed = self.pack_rest_values(extras, &[], rest_ty, out);
                materialized.push(packed);
            }
            Some(materialized)
        } else {
            None
        };
        let alloc_id = self.alloc_class_instance(
            ty,
            ClassAllocTarget {
                struct_id,
                out,
                shared_struct_ids,
                shared_next_struct,
            },
            callee.span(),
            types,
            ctx,
        );
        match (ctor, ctor_args) {
            (Some(ctor), Some(ctor_args)) => {
                let mut mir_args: Vec<MirExpr> = Vec::with_capacity(ctor_args.len() + 1);
                mir_args.push(MirExpr::Local(alloc_id));
                mir_args.extend(ctor_args);
                let void_ty = types.intern(&ts_aot_core::Type::Void);
                let call = MirExpr::Call {
                    callee: ctor,
                    args: mir_args,
                    ty: void_ty,
                };
                out.push(MirStmt::Expr(self.propagate_constructor_throws(
                    ctor,
                    call,
                    void_ty,
                    callee.span(),
                    ctx,
                )));
            }
            _ if !args.is_empty() && is_user_class => {
                ctx.error(
                    "P0004",
                    format!(
                        "`new` passes {} argument(s) but `{}` declares no constructor; a class \
                         without a constructor takes no arguments",
                        args.len(),
                        class_name.as_deref().unwrap_or("<anonymous class>"),
                    ),
                    callee.span(),
                );
            }
            _ if !args.is_empty() => {
                ctx.warning(
                    "E0406",
                    "constructor arguments are not supported for this `new`; the arguments are \
                     evaluated for their side effects only and the constructor is not invoked",
                    callee.span(),
                );
                for a in args {
                    let arg = self.convert_call_arg(
                        a,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    if has_potential_side_effects(&arg) {
                        out.push(MirStmt::Expr(arg));
                    }
                }
            }
            _ => {}
        }
        MirExpr::Local(alloc_id)
    }

    fn convert_new_array(
        &mut self,
        callee: &HirExpr,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let _ = callee;
        let alloc_id = self.fresh_local();
        self.push_temp_local(alloc_id, ty);
        if args.is_empty() {
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayCreate,
                args: Vec::new(),
                dest: Some(alloc_id),
                ty,
                target_ty: None,
            });
            return MirExpr::Local(alloc_id);
        }
        if args.len() == 1 && is_numeric_type_for_array_len(&args[0], types) {
            if is_zero_array_len_literal(&args[0]) {
                out.push(MirStmt::Runtime {
                    op: RuntimeOp::ArrayCreate,
                    args: Vec::new(),
                    dest: Some(alloc_id),
                    ty,
                    target_ty: None,
                });
                return MirExpr::Local(alloc_id);
            }
            ctx.error(
                ARRAY_LENGTH_DIAG,
                "`new Array(n)` creates n holes, and the AOT array is a dense vector that must \
                 hold one Rust value per index, so the holes would be emitted as present elements \
                 and `Object.keys`, `for...in` and `in` would report n own keys instead of none; \
                 build the array from a literal or a loop, and note that `Array.from({length: n})` \
                 is also refused because its element type is `unknown`"
                    .to_owned(),
                args[0].span(),
            );
            let len_mir = self.convert_expr(
                &args[0],
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayCreateWithLen,
                args: vec![len_mir],
                dest: Some(alloc_id),
                ty,
                target_ty: None,
            });
            return MirExpr::Local(alloc_id);
        }
        let element_ty = match types.resolve(ty) {
            Some(ts_aot_core::Type::Array { element }) => Some(*element),
            _ => None,
        };
        if let Some(element_ty) = element_ty {
            for arg in args {
                if super::control::array_element_argument_mismatch(arg, element_ty, types) {
                    super::control::report_array_element_mismatch(ctx, arg.span());
                }
                let arg_ty = self.expr_type(arg, types).unwrap_or(TypeId::from_raw(0));
                if !super::control::integer_element_sink_allowed(arg, arg_ty, element_ty, types) {
                    super::control::report_integer_element_mismatch(ctx, arg.span());
                }
            }
        }
        let elements: Vec<MirExpr> = args
            .iter()
            .map(|a| {
                self.convert_call_arg(
                    a,
                    element_ty,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )
            })
            .collect();
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArrayCreate,
            args: elements,
            dest: Some(alloc_id),
            ty,
            target_ty: None,
        });
        MirExpr::Local(alloc_id)
    }

    pub(super) fn convert_optional_chain(
        &mut self,
        base: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let HirExpr::Index { owner, index, .. } = base
            && let Some((element_ty, opt_ty)) = optional_chain_index_element_ty(base, types)
        {
            let owner_mir = self.convert_expr(
                owner,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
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
            let (owner_mir, _, _) = self.snapshot_receiver_before_index(
                owner_mir, owner, index, checkpoint, out, types, ctx,
            );
            let dest = self.fresh_local();
            self.push_temp_local(dest, opt_ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::ArrayGetOrDefault,
                args: vec![owner_mir, index_mir],
                dest: Some(dest),
                ty: element_ty,
                target_ty: None,
            });
            return MirExpr::OptionalChain {
                base: Box::new(MirExpr::Local(dest)),
                ty: opt_ty,
            };
        }
        let inner = self.convert_expr(base, out, shared_struct_ids, shared_next_struct, types, ctx);
        if let MirExpr::Local(local) = &inner
            && let Some(position) = optional_index_init_position(*local, out, types)
        {
            let (owner, index, binding_ty) = match &out[position] {
                MirStmt::Let {
                    ty,
                    init: Some(MirExpr::Index { base, index, .. }),
                    ..
                } => ((**base).clone(), (**index).clone(), *ty),
                _ => unreachable!(),
            };
            let dest = self.fresh_local();
            self.push_temp_local(dest, binding_ty);
            out.insert(
                position,
                MirStmt::Runtime {
                    op: RuntimeOp::ArrayGetOrDefault,
                    args: vec![owner, index],
                    dest: Some(dest),
                    ty: binding_ty,
                    target_ty: None,
                },
            );
            if let MirStmt::Let { init, .. } = &mut out[position + 1] {
                *init = Some(MirExpr::Local(dest));
            }
        }
        let base_ty = crate::monomorphize::hir_expr_ty(base, types)
            .or_else(|| self.mir_expr_static_ty(&inner, types))
            .unwrap_or_else(|| types.intern(&Type::Error));
        if let Some(resolved) = types.resolve(base_ty)
            && !matches!(resolved, Type::Null | Type::Void | Type::Optional { .. })
        {
            return inner;
        }
        let inner_ty = match types.resolve(base_ty) {
            Some(Type::Optional { inner, .. }) => *inner,
            _ => base_ty,
        };
        let opt_ty = types.intern(&Type::Optional {
            inner: inner_ty,
            nullish: ts_aot_core::NullishKinds::UNDEFINED_ONLY,
        });
        MirExpr::OptionalChain {
            base: Box::new(inner),
            ty: opt_ty,
        }
    }

    fn convert_new_date(
        &mut self,
        _callee: &HirExpr,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if args.is_empty() {
            let dest = self.fresh_local();
            self.push_temp_local(dest, ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::DateNow,
                args: Vec::new(),
                dest: Some(dest),
                ty,
                target_ty: None,
            });
            return MirExpr::Local(dest);
        }
        if args.len() == 1 {
            let op = if is_string_typed_source(&args[0], types) {
                RuntimeOp::DateParse
            } else {
                RuntimeOp::DateNewFromMs
            };
            let arg = self.convert_expr(
                &args[0],
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let result_ty = types.intern(&Type::Date);
            let dest = self.fresh_local();
            self.push_temp_local(dest, result_ty);
            out.push(MirStmt::Runtime {
                op,
                args: vec![arg],
                dest: Some(dest),
                ty: result_ty,
                target_ty: None,
            });
            return MirExpr::Local(dest);
        }
        ctx.warning(
            "E0406",
            format!(
                "new Date(year, month, ...rest) constructor with {} positional args is not yet \
                 supported in this AOT target; only `new Date()` and `new Date(value: number | string)` \
                 are currently lowered. Pass a single epoch-millisecond value (number) or an ISO 8601 \
                 string to construct a Date from components or a timestamp.",
                args.len()
            ),
            Span::new(0, 0),
        );
        MirExpr::Unit
    }

    fn convert_new_array_buffer(
        &mut self,
        callee: &HirExpr,
        args: &[HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let _ = callee;
        let byte_length_mir = self.convert_length_argument(
            args,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
            "new ArrayBuffer(byteLength)",
            " (per ECMAScript spec the byte length must be a non-negative integer)",
        );
        let array_buffer_ty = types.intern(&Type::ArrayBuffer);
        let dest = self.fresh_local();
        self.push_temp_local(dest, array_buffer_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::ArrayBufferNew,
            args: vec![byte_length_mir],
            dest: Some(dest),
            ty: array_buffer_ty,
            target_ty: None,
        });
        let _ = ty;
        MirExpr::Local(dest)
    }

    pub(super) fn convert_type_assertion(
        &mut self,
        expr: &HirExpr,
        target: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let value = self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
        let value_ty = crate::hir_to_mir::convert_expr::util::hir_expr_type_id(expr)
            .or_else(|| self.mir_expr_static_ty(&value, types));
        if let Some(value_ty) = value_ty
            && super::control::array_element_category_mismatch(value_ty, target, types)
        {
            super::control::report_array_element_mismatch(ctx, expr.span());
            return MirExpr::Unit;
        }
        if matches!(value_ty.and_then(|ty| types.resolve(ty)), Some(Type::Error))
            && matches!(
                types.resolve(target),
                Some(
                    Type::Bool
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
                )
            )
        {
            return MirExpr::Cast {
                expr: Box::new(value),
                ty: target,
            };
        }
        let value_is_optional = matches!(
            value_ty.and_then(|t| types.resolve(t)),
            Some(Type::Optional { .. })
        );
        let target_is_optional = matches!(
            types.resolve(target),
            Some(Type::Optional { .. } | Type::Error) | None
        );
        if value_is_optional && !target_is_optional {
            if let MirExpr::Local(id) = &value
                && self.nullish_fixed_locals.contains(id)
            {
                let name = self
                    .local_names
                    .get(id)
                    .map_or_else(|| format!("#{}", id.raw()), |name| name.to_string());
                ctx.error(
                    crate::hir_to_mir::nullish::NULLISH_NARROWING_DIAG,
                    format!(
                        "`{name}` is `null` on every path (it is initialized with a nullish \
                         literal and is never assigned again), so this type assertion is always \
                         false; JavaScript keeps the `null` at runtime, and the AOT target cannot \
                         store it in the asserted type. Handle the nullish case first, or widen \
                         the asserted type to the nullish kind the value keeps"
                    ),
                    expr.span(),
                );
            }
            let mut value = value;
            let mut current = value_ty;
            while let Some(Type::Optional { inner, .. }) =
                current.and_then(|ty| types.resolve(ty)).cloned()
            {
                value = MirExpr::UnwrapOptional {
                    expr: Box::new(value),
                    ty: inner,
                };
                current = Some(inner);
            }
            return value;
        }
        value
    }

    pub(super) fn convert_closure(
        &mut self,
        hir: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let HirExpr::Closure {
            id: closure_id,
            params,
            captures,
            body,
            ty: closure_ty,
            ..
        } = hir
        else {
            ctx.error(
                "P0005",
                "convert_closure called with non-closure",
                Span::new(0, 0),
            );
            return MirExpr::Unit;
        };
        let capture_ids: Vec<LocalId> = captures
            .iter()
            .filter_map(|c| match c {
                HirExpr::Local { id, .. } => Some(self.map_local_id(*id)),
                HirExpr::Global { name, .. } => self
                    .local_names
                    .iter()
                    .filter(|(_, n)| n.as_str() == name.as_str())
                    .map(|(id, _)| *id)
                    .max_by_key(|id| id.raw()),
                _ => None,
            })
            .collect();
        let closure_ret_ty = [Some(*closure_ty), self.expected_ty]
            .into_iter()
            .flatten()
            .find_map(|ty| match types.resolve(ty) {
                Some(Type::Fn { ret, .. })
                    if !matches!(types.resolve(*ret), None | Some(Type::Error)) =>
                {
                    Some(*ret)
                }
                _ => None,
            });
        let ret_ty = closure_ret_ty.unwrap_or(ty);
        let mut mir_params: Vec<MirParam> = Vec::with_capacity(params.len());
        let param_ids: Vec<LocalId> = params.iter().map(|p| p.id).collect();
        let snapshot: std::collections::HashMap<LocalId, LocalId> = self.local_map.clone();
        let temp_locals_snapshot: Vec<MirLocalDecl> = std::mem::take(&mut self.temp_locals);
        for (hir_param_id, p) in param_ids.iter().zip(params.iter()) {
            let new_id = self.fresh_local();
            self.map_local_id_inplace(*hir_param_id, new_id);
            self.register_source_name(*hir_param_id, p.name.clone());
            let name = self.unique_synth_local_name(new_id, "__closure_param");
            mir_params.push(MirParam {
                id: new_id,
                name,
                ty: p.ty,
                rest: p.rest,
                source_name: Some(p.name.clone()),
            });
        }
        let saved_return_ty = self.current_return_ty;
        let saved_expected_ty = self.expected_ty;
        self.current_return_ty = closure_ret_ty
            .filter(|ret| !matches!(types.resolve(*ret), None | Some(ts_aot_core::Type::Error)))
            .or_else(|| {
                self.expected_ty
                    .and_then(|expected| match types.resolve(expected) {
                        Some(ts_aot_core::Type::Fn { ret, .. }) => Some(*ret),
                        _ => None,
                    })
                    .filter(|ret| {
                        !matches!(types.resolve(*ret), None | Some(ts_aot_core::Type::Error))
                    })
            });
        self.expected_ty = None;
        let saved_throws = self.current_throws;
        self.current_throws = None;
        let (mir_body, body_locals) = self.convert_block_with_shared_struct_ids(
            body,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        self.current_return_ty = saved_return_ty;
        self.expected_ty = saved_expected_ty;
        self.current_throws = saved_throws;
        self.local_map = snapshot;
        self.temp_locals = temp_locals_snapshot;
        let closure_expr = MirExpr::Closure {
            id: closure_id.raw(),
            params: mir_params,
            captures: capture_ids,
            locals: body_locals,
            body: mir_body,
            ret_ty,
            fn_ty: *closure_ty,
        };
        let dest = self.fresh_local();
        self.push_temp_local_with_mut(dest, *closure_ty, false);
        out.push(MirStmt::Let {
            local: dest,
            ty: *closure_ty,
            init: Some(closure_expr),
            mutable: false,
        });
        MirExpr::Local(dest)
    }

    pub(super) fn convert_await(
        &mut self,
        expr: &HirExpr,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let inner = self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
        MirExpr::Await {
            expr: Box::new(inner),
            ty,
        }
    }

    pub(super) fn convert_yield(
        &mut self,
        expr: Option<&HirExpr>,
        ty: TypeId,
        span: Span,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let yield_ty = self.current_return_ty.map(|ty| match types.resolve(ty) {
            Some(Type::Generator { inner, .. }) => *inner,
            _ => ty,
        });
        let compatible = match (expr, yield_ty) {
            (Some(value), Some(target)) => self.check_declared_nullish_write(
                value,
                target,
                types,
                value.span(),
                ctx,
                "the declared item type of this generator",
            ),
            (None, Some(target)) => {
                let absent = HirExpr::Undefined(span);
                self.check_declared_nullish_write(
                    &absent,
                    target,
                    types,
                    span,
                    ctx,
                    "the declared item type of this generator",
                )
            }
            _ => true,
        };
        let inner = if compatible {
            expr.map(|e| {
                let saved = self.expected_ty;
                self.expected_ty = yield_ty;
                let value =
                    self.convert_expr(e, out, shared_struct_ids, shared_next_struct, types, ctx);
                self.expected_ty = saved;
                match yield_ty {
                    Some(target) => {
                        let value_ty = self.mir_expr_static_ty(&value, types);
                        super::control::cast_numeric_branch_to_dest(value, value_ty, target, types)
                    }
                    None => value,
                }
            })
            .map(Box::new)
        } else {
            None
        };
        MirExpr::Yield { expr: inner, ty }
    }
}
