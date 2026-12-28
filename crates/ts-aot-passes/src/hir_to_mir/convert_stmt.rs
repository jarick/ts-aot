use std::collections::{HashMap, HashSet};

use ts_aot_core::{Atom, LocalId, NullishKinds, Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirBinaryOp, HirCallee, HirExpr, HirStmt, Visitor, walk_expr, walk_stmt};
use ts_aot_ir_mir::{
    BinaryOp, ConstValue, MirBlock, MirExpr, MirLocalDecl, MirPlace, MirStmt, RuntimeOp,
    SwitchCase, UnaryOp,
};

use crate::PassContext;
use crate::hir_to_mir::converter::ExprConverter;

fn switch_case_const_value(expr: &MirExpr) -> Option<ConstValue> {
    match expr {
        MirExpr::Int { value, .. } => Some(ConstValue::Int(*value)),
        MirExpr::Float { value, .. } if *value == 0.0 => Some(ConstValue::Int(0)),
        MirExpr::Float { value, .. } => Some(ConstValue::Float(*value)),
        MirExpr::Unary {
            op: UnaryOp::Neg,
            expr,
            ..
        } => match switch_case_const_value(expr)? {
            ConstValue::Int(value) => value.checked_neg().map(ConstValue::Int),
            ConstValue::Float(value) => Some(ConstValue::Float(-value)),
            ConstValue::String(_) => None,
        },
        MirExpr::Binary {
            op, left, right, ..
        } => {
            let left = switch_case_const_value(left)?;
            let right = switch_case_const_value(right)?;
            fold_const_binary(*op, left, right)
        }
        _ => None,
    }
}

fn switch_case_const_string(expr: &HirExpr) -> Option<Atom> {
    match expr {
        HirExpr::String(text, _) => Some(text.clone()),
        HirExpr::Template {
            tag: None,
            expressions,
            cooked_parts,
            ..
        } if expressions.is_empty() => {
            let mut text = String::new();
            for part in cooked_parts {
                text.push_str(part.as_ref()?.as_str());
            }
            Some(Atom::from(text))
        }
        _ => None,
    }
}

fn is_integer_case_target(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::U8 | Type::U16 | Type::U32 | Type::U64
    )
}

fn integer_case_value_fits(value: i128, target: &Type) -> bool {
    match target {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 => i64::try_from(value).is_ok(),
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 => u64::try_from(value).is_ok(),
        _ => true,
    }
}

fn integral_case_value(value: f64) -> Option<i128> {
    if !value.is_finite() || value.fract() != 0.0 {
        return None;
    }
    format!("{value:.0}").parse::<i128>().ok()
}

fn const_number(value: &ConstValue) -> Option<f64> {
    match value {
        ConstValue::Int(value) => Some(*value as f64),
        ConstValue::Float(value) => Some(*value),
        ConstValue::String(_) => None,
    }
}

fn fold_const_binary(op: BinaryOp, left: ConstValue, right: ConstValue) -> Option<ConstValue> {
    if let (ConstValue::Int(left), ConstValue::Int(right)) = (&left, &right) {
        let (left, right) = (*left, *right);
        return match op {
            BinaryOp::Add => left.checked_add(right).map(ConstValue::Int),
            BinaryOp::Sub => left.checked_sub(right).map(ConstValue::Int),
            BinaryOp::Mul => left.checked_mul(right).map(ConstValue::Int),
            BinaryOp::Div if right != 0 && left % right == 0 => Some(ConstValue::Int(left / right)),
            BinaryOp::Mod if right != 0 => Some(ConstValue::Int(left % right)),
            BinaryOp::Div => Some(ConstValue::Float((left as f64) / (right as f64))),
            _ => None,
        };
    }
    let (left, right) = (const_number(&left)?, const_number(&right)?);
    let folded = match op {
        BinaryOp::Add => left + right,
        BinaryOp::Sub => left - right,
        BinaryOp::Mul => left * right,
        BinaryOp::Div => left / right,
        BinaryOp::Mod => left % right,
        _ => return None,
    };
    Some(ConstValue::Float(folded))
}

impl ExprConverter {
    fn mir_value_static_ty(
        &self,
        expr: &MirExpr,
        locals: &[MirLocalDecl],
        types: &TypeTable,
    ) -> Option<TypeId> {
        let ty = match expr {
            MirExpr::Local(id) => locals
                .iter()
                .rev()
                .find(|decl| decl.id == *id)
                .or_else(|| self.temp_locals.iter().rev().find(|decl| decl.id == *id))
                .map(|decl| decl.ty),
            MirExpr::Global(name) => self.global_decl_type(name),
            MirExpr::Unit | MirExpr::Bool(_) => None,
            other => other.ty(),
        };
        ty.filter(|ty| !matches!(types.resolve(*ty), None | Some(Type::Error)))
    }

    fn recover_local_ty(
        &self,
        name: &str,
        declared: TypeId,
        init: Option<&HirExpr>,
        init_mir: Option<&MirExpr>,
        locals: &[MirLocalDecl],
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> TypeId {
        let declared_known = !matches!(types.resolve(declared), None | Some(Type::Error));
        if declared_known
            && !matches!(types.resolve(declared), Some(Type::Optional { .. }))
            && let Some(init) = init
            && is_nullish_coalesce(init)
            && let Some(init_mir) = init_mir
            && let Some(recovered) = self.mir_value_static_ty(init_mir, locals, types)
            && matches!(types.resolve(recovered), Some(Type::Optional { .. }))
        {
            return recovered;
        }
        if declared_known {
            return declared;
        }
        if let Some(init_mir) = init_mir
            && let Some(recovered) = self.mir_value_static_ty(init_mir, locals, types)
        {
            return recovered;
        }
        if let Some(init) = init {
            if let Some(recovered) = self.expr_type(init, types)
                && !matches!(types.resolve(recovered), None | Some(Type::Error))
            {
                return recovered;
            }
            let dynamic_place = match init {
                HirExpr::Local { ty, .. } | HirExpr::Global { ty, .. } => {
                    matches!(types.resolve(*ty), Some(Type::Error))
                }
                _ => false,
            };
            if dynamic_place {
                return declared;
            }
        }
        ctx.error(
            "E0414",
            format!("cannot infer the type of local `{name}`; add an explicit type annotation"),
            Span::new(0, 0),
        );
        declared
    }

    pub(super) fn check_declared_nullish_write(
        &self,
        value: &HirExpr,
        target_ty: TypeId,
        types: &TypeTable,
        span: Span,
        ctx: &mut PassContext,
        site: &str,
    ) -> bool {
        if self.declared_void_result(value, types) {
            return crate::hir_to_mir::nullish::check_nullish_write_kinds(
                NullishKinds::UNDEFINED_ONLY,
                target_ty,
                types,
                span,
                ctx,
                site,
            );
        }
        if !crate::hir_to_mir::nullish::check_assertion_nullish_write(
            value, target_ty, types, span, ctx, site,
        ) {
            return false;
        }
        crate::hir_to_mir::nullish::check_nullish_write(
            value, target_ty, types, span, ctx, site, false,
        )
    }

    pub fn convert_block(
        &mut self,
        block: &[HirStmt],
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirBlock, Vec<MirLocalDecl>) {
        let mut out = MirBlock::new();
        let mut final_locals: Vec<MirLocalDecl> = Vec::new();
        let mut interim: Vec<MirStmt> = Vec::new();
        let mut shared_struct_ids: HashMap<TypeId, StructId> = HashMap::new();
        let mut shared_next_struct: u32 = 1;
        let mutable_locals = collect_mutable_locals(block, types);
        for s in block.iter() {
            self.convert_stmt_into(
                s,
                &mutable_locals,
                &mut interim,
                &mut final_locals,
                &mut shared_struct_ids,
                &mut shared_next_struct,
                types,
                ctx,
            );
        }
        out.stmts.extend(interim);
        final_locals.extend(self.take_temp_locals());
        (out, final_locals)
    }

    pub fn convert_block_with_shared_struct_ids(
        &mut self,
        block: &[HirStmt],
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirBlock, Vec<MirLocalDecl>) {
        let mutable_locals = collect_mutable_locals(block, types);
        self.convert_block_with_shared_struct_ids_inner(
            block,
            &mutable_locals,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        )
    }

    fn convert_block_with_shared_struct_ids_inner(
        &mut self,
        block: &[HirStmt],
        mutable_locals: &HashSet<LocalId>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirBlock, Vec<MirLocalDecl>) {
        let mut out = MirBlock::new();
        let mut final_locals: Vec<MirLocalDecl> = Vec::new();
        let mut interim: Vec<MirStmt> = Vec::new();
        for s in block.iter() {
            if let HirStmt::Let { id, name, .. } = s {
                let mir = self.map_local_id(*id);
                self.register_local_name(mir, name.clone());
                self.register_source_name(*id, name.clone());
            }
        }
        for s in block.iter() {
            self.convert_stmt_into(
                s,
                mutable_locals,
                &mut interim,
                &mut final_locals,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        out.stmts.extend(interim);
        final_locals.extend(self.take_temp_locals());
        (out, final_locals)
    }

    pub fn convert_single_stmt_with_shared_struct_ids(
        &mut self,
        s: &HirStmt,
        mutable_locals: &HashSet<LocalId>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirBlock, Vec<MirLocalDecl>) {
        let mut out = MirBlock::new();
        let mut final_locals: Vec<MirLocalDecl> = Vec::new();
        let mut interim: Vec<MirStmt> = Vec::new();
        self.convert_stmt_into(
            s,
            mutable_locals,
            &mut interim,
            &mut final_locals,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        out.stmts.extend(interim);
        final_locals.extend(self.take_temp_locals());
        (out, final_locals)
    }
    pub(super) fn convert_stmt_into(
        &mut self,
        s: &HirStmt,
        mutable_locals: &HashSet<LocalId>,
        out: &mut Vec<MirStmt>,
        final_locals: &mut Vec<MirLocalDecl>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) {
        match s {
            HirStmt::Block(stmts) => {
                for inner in stmts.iter() {
                    self.convert_stmt_into(
                        inner,
                        mutable_locals,
                        out,
                        final_locals,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                }
            }
            HirStmt::Let {
                id,
                name,
                ty,
                init,
                narrowed,
                inferred: _,
            } => {
                let new_id = self.map_local_id(*id);
                let name = name.clone();
                self.register_local_name(new_id, name.clone());
                let source_name = if *narrowed {
                    let derived = narrowed_binding_source_name(init.as_ref(), &self.source_names);
                    if let Some(derived) = derived.clone() {
                        self.register_source_name(*id, derived);
                    }
                    derived
                } else {
                    self.register_source_name(*id, name.clone());
                    self.source_local_name(*id)
                };
                let mutable = mutable_locals.contains(id);
                let declared_known = !matches!(types.resolve(*ty), None | Some(Type::Error));
                let mut init_compatible = match init.as_ref() {
                    Some(init_expr) if declared_known => self.check_declared_nullish_write(
                        init_expr,
                        *ty,
                        types,
                        init_expr.span(),
                        ctx,
                        &format!("the annotation of `{}`", name.as_str()),
                    ),
                    _ => true,
                };
                if let Some(init_expr) = init.as_ref()
                    && init_compatible
                    && super::convert_expr::control::array_element_category_mismatch(
                        crate::hir_to_mir::convert_expr::util::hir_expr_type_id(init_expr)
                            .unwrap_or(*ty),
                        *ty,
                        types,
                    )
                {
                    super::convert_expr::control::report_array_element_mismatch(
                        ctx,
                        init_expr.span(),
                    );
                    init_compatible = false;
                }
                let init_expected_ty = declared_known.then_some(*ty);
                let init_mir = if init_compatible {
                    init.as_ref().map(|e| {
                        let saved_expected_ty = self.expected_ty;
                        self.expected_ty = init_expected_ty;
                        let mir = self.convert_expr(
                            e,
                            out,
                            shared_struct_ids,
                            shared_next_struct,
                            types,
                            ctx,
                        );
                        self.expected_ty = saved_expected_ty;
                        mir
                    })
                } else {
                    None
                };
                let effective_ty = self.recover_local_ty(
                    name.as_str(),
                    *ty,
                    init.as_ref(),
                    init_mir.as_ref(),
                    final_locals,
                    types,
                    ctx,
                );
                if !mutable && init.as_ref().is_some_and(is_nullish_assertion_operand) {
                    self.nullish_fixed_locals.insert(new_id);
                }
                final_locals.push(MirLocalDecl {
                    id: new_id,
                    name,
                    ty: effective_ty,
                    mutable,
                    narrowed: *narrowed,
                    source_name,
                });
                self.local_tys.insert(new_id, effective_ty);
                out.push(MirStmt::Let {
                    local: new_id,
                    ty: effective_ty,
                    init: init_mir,
                    mutable,
                });
            }
            HirStmt::Expr { expr } => {
                let mir =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                out.push(MirStmt::Expr(mir));
            }
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                let cond_mir = self.convert_condition(
                    cond,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let (then_mir, then_locals) = self.convert_stmt_block(
                    then,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(then_locals);
                let else_mir = otherwise.as_ref().map(|b| {
                    let (m, l) = self.convert_stmt_block(
                        b,
                        mutable_locals,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    final_locals.extend(l);
                    m
                });
                out.push(MirStmt::If {
                    cond: cond_mir,
                    then_block: then_mir,
                    else_block: else_mir,
                });
            }
            HirStmt::While { cond, body } => {
                let mut cond_stmts: Vec<MirStmt> = Vec::new();
                let cond_mir = self.convert_condition(
                    cond,
                    &mut cond_stmts,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                let (body_mir, body_locals) = self.convert_stmt_block(
                    body,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(body_locals);

                let bool_ty = types.intern(&Type::Bool);
                let is_break = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: is_break,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });
                let continue_flag = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: continue_flag,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });
                let pending_continue = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: pending_continue,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });
                let saved_break = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: saved_break,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });

                let mut inner_stmts = vec![
                    MirStmt::Let {
                        local: continue_flag,
                        ty: bool_ty,
                        init: Some(MirExpr::Bool(false)),
                        mutable: true,
                    },
                    MirStmt::Let {
                        local: pending_continue,
                        ty: bool_ty,
                        init: Some(MirExpr::Bool(false)),
                        mutable: true,
                    },
                    MirStmt::Let {
                        local: saved_break,
                        ty: bool_ty,
                        init: Some(MirExpr::Bool(false)),
                        mutable: true,
                    },
                ];
                let continue_count = std::cell::Cell::new(0u32);
                inner_stmts.extend(rewrite_break_continue_for_loop(
                    body_mir.stmts,
                    is_break,
                    continue_flag,
                    pending_continue,
                    saved_break,
                    0,
                    &continue_count,
                    false,
                ));
                inner_stmts.push(MirStmt::Break);

                let mut loop_body = Vec::with_capacity(inner_stmts.len() + cond_stmts.len() + 3);
                loop_body.extend(cond_stmts);
                loop_body.push(MirStmt::If {
                    cond: negated_condition(cond_mir, bool_ty),
                    then_block: MirBlock::with(MirStmt::Break),
                    else_block: None,
                });
                loop_body.push(MirStmt::While {
                    cond: MirExpr::Bool(true),
                    body: MirBlock { stmts: inner_stmts },
                });
                loop_body.push(MirStmt::If {
                    cond: MirExpr::Local(is_break),
                    then_block: MirBlock::with(MirStmt::Break),
                    else_block: None,
                });

                out.push(MirStmt::Let {
                    local: is_break,
                    ty: bool_ty,
                    init: Some(MirExpr::Bool(false)),
                    mutable: true,
                });
                out.push(MirStmt::While {
                    cond: MirExpr::Bool(true),
                    body: MirBlock { stmts: loop_body },
                });
            }
            HirStmt::DoWhile { body, cond } => {
                let (body_mir, body_locals) = self.convert_stmt_block(
                    body,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(body_locals);
                let mut cond_stmts: Vec<MirStmt> = Vec::new();
                let cond_mir = self.convert_condition(
                    cond,
                    &mut cond_stmts,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );

                let bool_ty = types.intern(&Type::Bool);
                let is_break = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: is_break,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });
                let continue_flag = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: continue_flag,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });
                let pending_continue = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: pending_continue,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });
                let saved_break = self.fresh_local();
                final_locals.push(MirLocalDecl {
                    id: saved_break,
                    name: Atom::from(""),
                    ty: bool_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: None,
                });

                let mut inner_stmts = vec![
                    MirStmt::Let {
                        local: continue_flag,
                        ty: bool_ty,
                        init: Some(MirExpr::Bool(false)),
                        mutable: true,
                    },
                    MirStmt::Let {
                        local: pending_continue,
                        ty: bool_ty,
                        init: Some(MirExpr::Bool(false)),
                        mutable: true,
                    },
                    MirStmt::Let {
                        local: saved_break,
                        ty: bool_ty,
                        init: Some(MirExpr::Bool(false)),
                        mutable: true,
                    },
                ];
                let continue_count = std::cell::Cell::new(0u32);
                inner_stmts.extend(rewrite_break_continue_for_loop(
                    body_mir.stmts,
                    is_break,
                    continue_flag,
                    pending_continue,
                    saved_break,
                    0,
                    &continue_count,
                    false,
                ));
                inner_stmts.push(MirStmt::Break);

                let mut loop_body = Vec::with_capacity(inner_stmts.len() + cond_stmts.len() + 3);
                loop_body.push(MirStmt::While {
                    cond: MirExpr::Bool(true),
                    body: MirBlock { stmts: inner_stmts },
                });
                loop_body.push(MirStmt::If {
                    cond: MirExpr::Local(is_break),
                    then_block: MirBlock::with(MirStmt::Break),
                    else_block: None,
                });
                loop_body.extend(cond_stmts);
                loop_body.push(MirStmt::If {
                    cond: negated_condition(cond_mir, bool_ty),
                    then_block: MirBlock::with(MirStmt::Break),
                    else_block: None,
                });

                out.push(MirStmt::Let {
                    local: is_break,
                    ty: bool_ty,
                    init: Some(MirExpr::Bool(false)),
                    mutable: true,
                });
                out.push(MirStmt::While {
                    cond: MirExpr::Bool(true),
                    body: MirBlock { stmts: loop_body },
                });
            }
            HirStmt::ForOf {
                binding,
                name,
                iter,
                body,
                ..
            } => {
                let mut iter_mir =
                    self.convert_expr(iter, out, shared_struct_ids, shared_next_struct, types, ctx);
                let new_binding = self.map_local_id(*binding);
                let binding_name = self.unique_synth_local_name(new_binding, "__for_of");
                self.register_source_name(*binding, name.clone());
                let iter_span = iter.span();
                let iter_expr_ty = super::convert_expr::util::static_hir_ty(iter, types)
                    .unwrap_or_else(|| iter.ty());
                let optional_iterand =
                    matches!(types.resolve(iter_expr_ty), Some(Type::Optional { .. }));
                let mut iter_ty = match types.resolve(iter_expr_ty) {
                    Some(Type::Optional { inner, .. }) => *inner,
                    _ => iter_expr_ty,
                };
                if matches!(
                    types.resolve(iter_ty),
                    Some(Type::Generator { is_async: true, .. })
                ) {
                    ctx.error(
                        "E0413",
                        "`for...of` over an async generator is not supported; \
                         use `for await...of` instead",
                        iter_span,
                    );
                    return;
                }
                if !optional_iterand && matches!(types.resolve(iter_ty), Some(Type::String)) {
                    let string_ty = types.intern(&Type::String);
                    let array_ty = types.intern(&Type::Array { element: string_ty });
                    let dest = self.fresh_local();
                    self.push_temp_local(dest, array_ty);
                    out.push(MirStmt::Runtime {
                        op: RuntimeOp::ArrayFromString,
                        args: vec![iter_mir],
                        dest: Some(dest),
                        ty: array_ty,
                        target_ty: None,
                    });
                    iter_mir = MirExpr::Local(dest);
                    iter_ty = array_ty;
                }
                let item_ty = match types.resolve(iter_ty) {
                    Some(Type::Array { element })
                    | Some(Type::Generator { inner: element, .. }) => *element,
                    Some(Type::Error) => types.intern(&Type::Error),
                    None => {
                        ctx.warning(
                            "E0406",
                            "for-of iterable type could not be resolved in this AOT target; \
                             AOT for-of requires a concrete Array<T> or Generator<T>",
                            iter_span,
                        );
                        types.intern(&Type::Error)
                    }
                    Some(unsupported) => {
                        let message = match unsupported {
                            Type::String => "for-of over String is not yet supported in \
                                this AOT target; AOT for-of requires Array<T> or \
                                Generator<T> — convert the string to an array of code \
                                points (e.g. Array.from(s)) first"
                                .to_string(),
                            Type::ArrayBuffer
                            | Type::Int8Array
                            | Type::Uint8Array
                            | Type::Uint8ClampedArray
                            | Type::Int16Array
                            | Type::Uint16Array
                            | Type::Int32Array
                            | Type::Uint32Array
                            | Type::Float32Array
                            | Type::Float64Array => format!(
                                "for-of over TypedArray (`{unsupported:?}`) is not yet \
                                 supported in this AOT target; AOT for-of requires \
                                 Array<T> or Generator<T> — convert the TypedArray to \
                                 an Array first (e.g. Array.from(...))"
                            ),
                            other => format!(
                                "for-of iterables must be Array<T> or Generator<T> in this \
                                 AOT target; got unsupported iterable type `{other:?}`"
                            ),
                        };
                        if optional_iterand {
                            ctx.error("E0406", message, iter_span);
                        } else {
                            ctx.warning("E0406", message, iter_span);
                        }
                        types.intern(&Type::Error)
                    }
                };
                final_locals.push(MirLocalDecl {
                    id: new_binding,
                    name: binding_name,
                    ty: item_ty,
                    mutable: false,
                    narrowed: false,
                    source_name: self.source_local_name(*binding),
                });
                let (body_mir, body_locals) = self.convert_stmt_block(
                    body,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(body_locals);
                out.push(MirStmt::ForOf {
                    item: new_binding,
                    iterable: iter_mir,
                    iter_ty,
                    body: body_mir,
                });
            }
            HirStmt::ForAwaitOf {
                binding,
                name,
                iter,
                body,
                ..
            } => {
                let iter_mir =
                    self.convert_expr(iter, out, shared_struct_ids, shared_next_struct, types, ctx);
                let new_binding = self.map_local_id(*binding);
                let binding_name = self.unique_synth_local_name(new_binding, "__for_await_of");
                self.register_source_name(*binding, name.clone());
                let iter_span = iter.span();
                let item_ty = match types.resolve(iter.ty()) {
                    Some(Type::Generator { inner: element, .. }) => *element,
                    Some(Type::Error) => types.intern(&Type::Error),
                    None => {
                        ctx.warning(
                            "E0406",
                            "for-await-of iterable type could not be resolved in this AOT \
                             target; AOT for-await-of requires a concrete Generator<T>",
                            iter_span,
                        );
                        types.intern(&Type::Error)
                    }
                    Some(unsupported) => {
                        let message = match unsupported {
                            Type::String => "for-await-of over String is not yet supported in \
                                this AOT target; AOT for-await-of requires Generator<T> — \
                                convert the string to an array of code points (e.g. \
                                Array.from(s)) first"
                                .to_string(),
                            other => format!(
                                "for-await-of iterables must be Generator<T> in this \
                                 AOT target; got unsupported iterable type `{other:?}`"
                            ),
                        };
                        ctx.warning("E0406", message, iter_span);
                        types.intern(&Type::Error)
                    }
                };
                final_locals.push(MirLocalDecl {
                    id: new_binding,
                    name: binding_name,
                    ty: item_ty,
                    mutable: true,
                    narrowed: false,
                    source_name: self.source_local_name(*binding),
                });
                let (body_mir, body_locals) = self.convert_stmt_block(
                    body,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(body_locals);
                out.push(MirStmt::ForAwaitOf {
                    item: new_binding,
                    iterable: iter_mir,
                    iter_ty: iter.ty(),
                    body: body_mir,
                });
            }
            HirStmt::ForIn {
                binding,
                name,
                iter,
                body,
                ..
            } => {
                let iter_mir =
                    self.convert_expr(iter, out, shared_struct_ids, shared_next_struct, types, ctx);
                let new_binding = self.map_local_id(*binding);
                let binding_name = self.unique_synth_local_name(new_binding, "__for_in");
                self.register_source_name(*binding, name.clone());
                let string_ty = types.intern(&Type::String);
                final_locals.push(MirLocalDecl {
                    id: new_binding,
                    name: binding_name,
                    ty: string_ty,
                    mutable: false,
                    narrowed: false,
                    source_name: self.source_local_name(*binding),
                });
                let (body_mir, body_locals) = self.convert_stmt_block(
                    body,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(body_locals);
                out.push(MirStmt::ForIn {
                    key: new_binding,
                    object: iter_mir,
                    body: body_mir,
                });
            }
            HirStmt::Switch { disc, cases } => {
                let disc_integer_ty = types
                    .resolve(disc.ty())
                    .filter(|ty| is_integer_case_target(ty))
                    .cloned();
                let disc =
                    self.convert_expr(disc, out, shared_struct_ids, shared_next_struct, types, ctx);
                let mut mir_cases: Vec<SwitchCase> = Vec::new();
                let mut default_block: Option<MirBlock> = None;
                for case in cases {
                    let (mut case_body, body_locals) = self
                        .convert_block_with_shared_struct_ids_inner(
                            &case.body,
                            mutable_locals,
                            shared_struct_ids,
                            shared_next_struct,
                            types,
                            ctx,
                        );
                    final_locals.extend(body_locals);
                    if !ends_with_terminator(&case_body) {
                        ctx.warning(
                            "P0005",
                            "switch case fall-through is not yet supported, inserting implicit break at end of case body (no control flow into next case)",
                            Span::new(0, 0),
                        );
                        case_body.push(MirStmt::Break);
                    }
                    let Some(test) = &case.test else {
                        default_block = Some(case_body);
                        continue;
                    };
                    let const_value = if let Some(text) = switch_case_const_string(test) {
                        ConstValue::String(text)
                    } else {
                        if matches!(
                            test,
                            HirExpr::Template {
                                tag: None,
                                expressions,
                                ..
                            } if !expressions.is_empty()
                        ) {
                            ctx.error(
                                "E0406",
                                "a switch case template literal with substitutions cannot be \
                                 lowered: this AOT target lowers a switch case to a constant, and \
                                 the generated crate would otherwise fall through to the default \
                                 branch at runtime. Compare the substituted text explicitly \
                                 instead",
                                test.span(),
                            );
                        }
                        let test_mir = self.convert_expr(
                            test,
                            out,
                            shared_struct_ids,
                            shared_next_struct,
                            types,
                            ctx,
                        );
                        match switch_case_const_value(&test_mir) {
                            Some(value) => value,
                            None => match test_mir {
                                MirExpr::String { id, .. } => ConstValue::String(id),
                                other => {
                                    ctx.warning(
                                        "P0006",
                                        "switch case value must be a const int or string literal; \
                                         non-const expressions (Local, Field, Binary, Call, etc.) are not \
                                         yet supported in HIR→MIR - case body will not be reachable at runtime",
                                        Span::new(0, 0),
                                    );
                                    let _ = other;
                                    continue;
                                }
                            },
                        }
                    };
                    let const_value = match (disc_integer_ty.as_ref(), const_value) {
                        (Some(_), ConstValue::Float(value)) => match integral_case_value(value) {
                            Some(value) => ConstValue::Int(value),
                            None => {
                                ctx.warning(
                                    "P0006",
                                    format!(
                                        "switch case value {value} is not an integer, so no value \
                                         of the discriminant's integer type can ever equal it - the \
                                         case body will not be reachable at runtime"
                                    ),
                                    test.span(),
                                );
                                continue;
                            }
                        },
                        (Some(_), ConstValue::String(value)) => {
                            ctx.warning(
                                "P0006",
                                format!(
                                    "switch case value \"{value}\" is a string, so no value of the \
                                     discriminant's integer type can ever equal it - the case body \
                                     will not be reachable at runtime"
                                ),
                                test.span(),
                            );
                            continue;
                        }
                        (_, value) => value,
                    };
                    if let (Some(target), ConstValue::Int(value)) =
                        (disc_integer_ty.as_ref(), &const_value)
                        && !integer_case_value_fits(*value, target)
                    {
                        ctx.warning(
                            "P0006",
                            format!(
                                "switch case value {value} is outside the integer type of the \
                                 discriminant, so no value of that type can ever equal it - the \
                                 case body will not be reachable at runtime"
                            ),
                            test.span(),
                        );
                        continue;
                    }
                    mir_cases.push(SwitchCase {
                        value: const_value,
                        body: case_body,
                    });
                }
                out.push(MirStmt::Switch {
                    disc: Box::new(disc),
                    cases: mir_cases,
                    default: default_block,
                });
            }
            HirStmt::Return { value } => {
                let mut return_compatible = match (value.as_ref(), self.current_return_ty) {
                    (Some(expr), Some(return_ty)) => self.check_declared_nullish_write(
                        expr,
                        return_ty,
                        types,
                        expr.span(),
                        ctx,
                        "the declared return type of this function",
                    ),
                    _ => true,
                };
                if let (Some(expr), Some(return_ty)) = (value.as_ref(), self.current_return_ty)
                    && return_compatible
                    && super::convert_expr::control::array_element_category_mismatch(
                        crate::hir_to_mir::convert_expr::util::hir_expr_type_id(expr)
                            .unwrap_or(return_ty),
                        return_ty,
                        types,
                    )
                {
                    super::convert_expr::control::report_array_element_mismatch(ctx, expr.span());
                    return_compatible = false;
                }
                let value_mir = if return_compatible {
                    value.as_ref().map(|e| {
                        let saved_expected_ty = self.expected_ty;
                        self.expected_ty = self.current_return_ty;
                        let mir = self.convert_expr(
                            e,
                            out,
                            shared_struct_ids,
                            shared_next_struct,
                            types,
                            ctx,
                        );
                        self.expected_ty = saved_expected_ty;
                        mir
                    })
                } else {
                    None
                };
                let mir_compatible =
                    match (value_mir.as_ref(), value.as_ref(), self.current_return_ty) {
                        (Some(MirExpr::Local(id)), Some(expr), Some(return_ty)) => {
                            match final_locals
                                .iter()
                                .rev()
                                .find(|decl| decl.id == *id)
                                .map(|decl| decl.ty)
                                .filter(|ty| {
                                    !matches!(types.resolve(*ty), None | Some(Type::Error))
                                }) {
                                Some(value_ty) if value_ty != return_ty => {
                                    crate::hir_to_mir::nullish::check_nullish_write_kinds(
                                        crate::hir_to_mir::nullish::kinds_of_ty(value_ty, types),
                                        return_ty,
                                        types,
                                        expr.span(),
                                        ctx,
                                        "the declared return type of this function",
                                    )
                                }
                                _ => true,
                            }
                        }
                        _ => true,
                    };
                out.push(MirStmt::Return(if mir_compatible {
                    value_mir
                } else {
                    None
                }));
            }
            HirStmt::Break { .. } => out.push(MirStmt::Break),
            HirStmt::Continue { .. } => out.push(MirStmt::Continue),
            HirStmt::Throw { expr } => {
                let error_ty = expr.ty();
                let err_mir =
                    self.convert_expr(expr, out, shared_struct_ids, shared_next_struct, types, ctx);
                out.push(MirStmt::Throw {
                    error: err_mir,
                    error_ty,
                });
            }
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.try_depth = self.try_depth.saturating_add(1);
                let (mir_body, body_locals) = self.convert_single_stmt_with_shared_struct_ids(
                    body,
                    mutable_locals,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                final_locals.extend(body_locals);
                let (catch_param, mir_catch) = if let Some(c) = catch {
                    let param = c.binding.as_ref().map(|binding| {
                        let new_id = self.map_local_id(binding.id);
                        self.register_local_name(new_id, binding.name.clone());
                        self.register_source_name(binding.id, binding.name.clone());
                        final_locals.push(MirLocalDecl {
                            id: new_id,
                            name: binding.name.clone(),
                            ty: binding.ty,
                            mutable: false,
                            narrowed: false,
                            source_name: Some(binding.name.clone()),
                        });
                        new_id
                    });
                    let (catch_body, catch_locals) = self
                        .convert_single_stmt_with_shared_struct_ids(
                            &c.body,
                            mutable_locals,
                            shared_struct_ids,
                            shared_next_struct,
                            types,
                            ctx,
                        );
                    final_locals.extend(catch_locals);
                    (param, Some(catch_body))
                } else {
                    (None, None)
                };
                self.try_depth = self.try_depth.saturating_sub(1);
                let mir_finally = if let Some(fin) = finally {
                    let (fbody, flocals) = self.convert_single_stmt_with_shared_struct_ids(
                        fin,
                        mutable_locals,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    final_locals.extend(flocals);
                    Some(fbody)
                } else {
                    None
                };
                out.push(MirStmt::Try {
                    body: mir_body,
                    catch_param,
                    catch: mir_catch,
                    finally: mir_finally,
                });
            }
            HirStmt::Decl(_) => {}
        }
    }

    pub(super) fn convert_stmt_block(
        &mut self,
        s: &HirStmt,
        mutable_locals: &HashSet<LocalId>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> (MirBlock, Vec<MirLocalDecl>) {
        let mut out = MirBlock::new();
        let mut final_locals: Vec<MirLocalDecl> = Vec::new();
        self.convert_stmt_into(
            s,
            mutable_locals,
            &mut out.stmts,
            &mut final_locals,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        (out, final_locals)
    }
}

fn is_nullish_coalesce(init: &HirExpr) -> bool {
    matches!(
        init,
        HirExpr::Binary {
            op: HirBinaryOp::Coalesce,
            rhs,
            ..
        } if crate::hir_to_mir::nullish::is_nullish_literal(rhs)
    )
}

#[cfg(test)]
pub(crate) fn is_local_reassigned(target: LocalId, body: &[HirStmt], types: &TypeTable) -> bool {
    collect_mutable_locals(body, types).contains(&target)
}

pub(crate) fn collect_mutable_locals(body: &[HirStmt], types: &TypeTable) -> HashSet<LocalId> {
    let mut out: HashSet<LocalId> = HashSet::new();
    {
        let mut visitor = CollectMutableVisitor {
            types,
            out: &mut out,
        };
        visitor.visit_block(body);
    }
    out
}

fn narrowed_binding_source_name(
    init: Option<&HirExpr>,
    names: &HashMap<LocalId, Atom>,
) -> Option<Atom> {
    let mut init = init?;
    while let HirExpr::TypeAssertion { expr, .. } = init {
        init = expr;
    }
    match init {
        HirExpr::Local { id, .. } => names.get(id).cloned(),
        _ => None,
    }
}

fn collect_mutable_root(e: &HirExpr) -> Option<LocalId> {
    match e {
        HirExpr::Local { id, .. } => Some(*id),
        HirExpr::Field { owner, .. } | HirExpr::OptionalChain { base: owner, .. } => {
            collect_mutable_root(owner)
        }
        HirExpr::Index { owner, .. } => collect_mutable_root(owner),
        HirExpr::TypeAssertion { expr, .. } => collect_mutable_root(expr),
        _ => None,
    }
}

fn is_deferred_generator_method(name: &Atom) -> bool {
    matches!(name.as_str(), "next" | "return" | "throw")
}

fn iter_is_generator(types: &TypeTable, iter: &HirExpr) -> bool {
    matches!(types.resolve(iter.ty()), Some(Type::Generator { .. }))
}

struct CollectMutableVisitor<'a> {
    types: &'a TypeTable,
    out: &'a mut HashSet<LocalId>,
}

impl<'a> Visitor for CollectMutableVisitor<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match stmt {
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                if iter_is_generator(self.types, iter)
                    && let Some(root) = collect_mutable_root(iter)
                {
                    self.out.insert(root);
                }
                self.visit_expr(iter);
                self.visit_stmt(body);
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, value, .. } => {
                if let Some(root) = collect_mutable_root(target) {
                    self.out.insert(root);
                }
                self.visit_expr(target);
                self.visit_expr(value);
            }
            HirExpr::CompoundUpdate { target, rhs, .. } => {
                if let Some(root) = collect_mutable_root(target) {
                    self.out.insert(root);
                }
                self.visit_expr(target);
                self.visit_expr(rhs);
            }
            HirExpr::Call { callee, args, .. } => {
                if let HirCallee::Indirect(inner) = callee {
                    if let HirExpr::Field {
                        owner, field_name, ..
                    } = inner.as_ref()
                        && is_deferred_generator_method(field_name)
                        && let Some(root) = collect_mutable_root(owner)
                    {
                        let owner_resolved = self.types.resolve(owner.ty());
                        if matches!(owner_resolved, Some(Type::Generator { .. }))
                            || owner_resolved.is_none()
                        {
                            self.out.insert(root);
                        }
                    }
                    self.visit_expr(inner);
                }
                for a in args {
                    self.visit_expr(a);
                }
            }
            _ => walk_expr(self, expr),
        }
    }
}

fn is_nullish_assertion_operand(expr: &HirExpr) -> bool {
    let mut current = expr;
    while let HirExpr::TypeAssertion { expr, .. } = current {
        current = expr;
    }
    matches!(
        current,
        HirExpr::Null(_) | HirExpr::Undefined(_) | HirExpr::Unit(_)
    )
}

fn assign_bool(local: LocalId, value: bool) -> MirStmt {
    MirStmt::Assign {
        target: MirPlace::Local { id: local },
        value: MirExpr::Bool(value),
    }
}

fn restore_pending_break(
    is_break_local: LocalId,
    saved_break_local: LocalId,
    pending_continue_local: LocalId,
) -> MirStmt {
    MirStmt::If {
        cond: MirExpr::Local(pending_continue_local),
        then_block: MirBlock {
            stmts: vec![
                MirStmt::Assign {
                    target: MirPlace::Local { id: is_break_local },
                    value: MirExpr::Local(saved_break_local),
                },
                assign_bool(pending_continue_local, false),
            ],
        },
        else_block: None,
    }
}

fn negated_condition(cond: MirExpr, bool_ty: TypeId) -> MirExpr {
    match cond {
        MirExpr::Unary {
            op: UnaryOp::Not,
            expr,
            ..
        } => *expr,
        other => MirExpr::Unary {
            op: UnaryOp::Not,
            expr: Box::new(other),
            ty: bool_ty,
        },
    }
}

fn rewrite_break_continue_for_loop(
    stmts: Vec<MirStmt>,
    is_break_local: LocalId,
    continue_flag_local: LocalId,
    pending_continue_local: LocalId,
    saved_break_local: LocalId,
    switch_depth: usize,
    continue_count: &std::cell::Cell<u32>,
    in_finally: bool,
) -> Vec<MirStmt> {
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            MirStmt::Continue => {
                if in_finally {
                    out.push(MirStmt::Assign {
                        target: MirPlace::Local {
                            id: saved_break_local,
                        },
                        value: MirExpr::Local(is_break_local),
                    });
                    out.push(assign_bool(is_break_local, false));
                    out.push(assign_bool(pending_continue_local, true));
                }
                if switch_depth > 0 {
                    continue_count.set(continue_count.get() + 1);
                    out.push(assign_bool(continue_flag_local, true));
                }
                out.push(MirStmt::Break);
            }
            MirStmt::Break if switch_depth == 0 => {
                out.push(assign_bool(is_break_local, true));
                out.push(MirStmt::Break);
            }
            MirStmt::Throw { .. } | MirStmt::Return(_) | MirStmt::ReturnResultErr { .. }
                if in_finally =>
            {
                out.push(restore_pending_break(
                    is_break_local,
                    saved_break_local,
                    pending_continue_local,
                ));
                out.push(s);
            }
            MirStmt::If {
                cond,
                then_block,
                else_block,
            } => {
                let new_then = rewrite_break_continue_for_loop(
                    then_block.stmts,
                    is_break_local,
                    continue_flag_local,
                    pending_continue_local,
                    saved_break_local,
                    switch_depth,
                    continue_count,
                    in_finally,
                );
                let new_else = else_block.map(|b| MirBlock {
                    stmts: rewrite_break_continue_for_loop(
                        b.stmts,
                        is_break_local,
                        continue_flag_local,
                        pending_continue_local,
                        saved_break_local,
                        switch_depth,
                        continue_count,
                        in_finally,
                    ),
                });
                out.push(MirStmt::If {
                    cond,
                    then_block: MirBlock { stmts: new_then },
                    else_block: new_else,
                });
            }
            MirStmt::Switch {
                disc,
                cases,
                default,
            } => {
                let before = continue_count.get();
                let new_cases: Vec<ts_aot_ir_mir::SwitchCase> = cases
                    .into_iter()
                    .map(|case| {
                        let ts_aot_ir_mir::SwitchCase { value, body } = case;
                        ts_aot_ir_mir::SwitchCase {
                            value,
                            body: MirBlock {
                                stmts: rewrite_break_continue_for_loop(
                                    body.stmts,
                                    is_break_local,
                                    continue_flag_local,
                                    pending_continue_local,
                                    saved_break_local,
                                    switch_depth + 1,
                                    continue_count,
                                    in_finally,
                                ),
                            },
                        }
                    })
                    .collect();
                let new_default = default.map(|b| MirBlock {
                    stmts: rewrite_break_continue_for_loop(
                        b.stmts,
                        is_break_local,
                        continue_flag_local,
                        pending_continue_local,
                        saved_break_local,
                        switch_depth + 1,
                        continue_count,
                        in_finally,
                    ),
                });
                let has_continue = continue_count.get() > before;
                out.push(MirStmt::Switch {
                    disc,
                    cases: new_cases,
                    default: new_default,
                });
                if has_continue {
                    out.push(MirStmt::If {
                        cond: MirExpr::Local(continue_flag_local),
                        then_block: MirBlock::with(MirStmt::Break),
                        else_block: None,
                    });
                }
            }
            MirStmt::Try {
                body,
                catch_param,
                catch,
                finally,
            } => {
                let new_body = MirBlock {
                    stmts: rewrite_break_continue_for_loop(
                        body.stmts,
                        is_break_local,
                        continue_flag_local,
                        pending_continue_local,
                        saved_break_local,
                        switch_depth,
                        continue_count,
                        in_finally,
                    ),
                };
                let new_catch = catch.map(|c| MirBlock {
                    stmts: rewrite_break_continue_for_loop(
                        c.stmts,
                        is_break_local,
                        continue_flag_local,
                        pending_continue_local,
                        saved_break_local,
                        switch_depth,
                        continue_count,
                        in_finally,
                    ),
                });
                let new_finally = finally.map(|f| MirBlock {
                    stmts: rewrite_break_continue_for_loop(
                        f.stmts,
                        is_break_local,
                        continue_flag_local,
                        pending_continue_local,
                        saved_break_local,
                        switch_depth,
                        continue_count,
                        true,
                    ),
                });
                out.push(MirStmt::Try {
                    body: new_body,
                    catch_param,
                    catch: new_catch,
                    finally: new_finally,
                });
            }
            other => out.push(other),
        }
    }
    out
}

fn ends_with_terminator(block: &MirBlock) -> bool {
    block.stmts.last().is_some_and(terminator_stmt)
}

fn terminator_stmt(stmt: &MirStmt) -> bool {
    matches!(
        stmt,
        MirStmt::Return(_)
            | MirStmt::ReturnResultErr { .. }
            | MirStmt::Throw { .. }
            | MirStmt::Break
            | MirStmt::Continue
    )
}
