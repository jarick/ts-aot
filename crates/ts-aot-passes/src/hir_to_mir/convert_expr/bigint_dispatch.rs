use std::collections::HashMap;

use ts_aot_core::{StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{HirBinaryOp, HirCallee, HirDecl, HirExpr, HirProgram, HirUnaryOp};
use ts_aot_ir_mir::{MirBlock, MirExpr, MirPlace, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::has_potential_side_effects;
use crate::hir_to_mir::converter::ExprConverter;

fn bigint_static_type(arg: &HirExpr) -> Option<TypeId> {
    arg.has_static_type().then(|| arg.ty())
}

fn value_declaration_shadows(program: &HirProgram, namespace_path: &[String], name: &str) -> bool {
    fn defines(decls: &[HirDecl], name: &str) -> bool {
        decls.iter().any(|decl| match decl {
            HirDecl::Function(function) => function.name.as_str() == name,
            HirDecl::Class(class) => class.name.as_str() == name,
            HirDecl::Enum { name: declared, .. } => declared.as_str() == name,
            HirDecl::Global { name: declared, .. } => declared.as_str() == name,
            HirDecl::Namespace { name: declared, .. } => declared.as_str() == name,
            HirDecl::TypeAlias { .. } | HirDecl::Interface { .. } => false,
        })
    }
    if defines(&program.declarations, name) {
        return true;
    }
    let mut decls = program.declarations.as_slice();
    for segment in namespace_path {
        let Some(HirDecl::Namespace { members, .. }) = decls.iter().find(
            |decl| matches!(decl, HirDecl::Namespace { name, .. } if name.as_str() == segment),
        ) else {
            break;
        };
        decls = members;
        if defines(decls, name) {
            return true;
        }
    }
    false
}

fn bigint_argument_is_number(arg: &HirExpr, types: &TypeTable) -> bool {
    match arg {
        HirExpr::Int(..) | HirExpr::Float(..) => true,
        HirExpr::Global { name, .. } => matches!(name.as_str(), "NaN" | "Infinity"),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => bigint_argument_is_number(expr, types),
        HirExpr::Bool(..)
        | HirExpr::String(..)
        | HirExpr::Null(..)
        | HirExpr::Undefined(..)
        | HirExpr::Unit(..)
        | HirExpr::BigInt { .. } => false,
        _ => bigint_static_type(arg).is_some_and(|ty| super::call::is_numeric_type(ty, types)),
    }
}

fn bigint_argument_is_bigint(arg: &HirExpr, types: &TypeTable) -> bool {
    match arg {
        HirExpr::BigInt { .. } => true,
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => bigint_argument_is_bigint(expr, types),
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
        } => bigint_argument_is_bigint(lhs, types) && bigint_argument_is_bigint(rhs, types),
        HirExpr::Bool(..)
        | HirExpr::String(..)
        | HirExpr::Null(..)
        | HirExpr::Undefined(..)
        | HirExpr::Unit(..)
        | HirExpr::Int(..)
        | HirExpr::Float(..) => false,
        _ => bigint_static_type(arg)
            .is_some_and(|ty| matches!(types.resolve(ty), Some(Type::BigInt))),
    }
}

fn bigint_argument_is_string(arg: &HirExpr, types: &TypeTable) -> bool {
    match arg {
        HirExpr::String(..) => true,
        HirExpr::Bool(..)
        | HirExpr::Null(..)
        | HirExpr::Undefined(..)
        | HirExpr::Unit(..)
        | HirExpr::Int(..)
        | HirExpr::Float(..)
        | HirExpr::BigInt { .. } => false,
        _ => bigint_static_type(arg)
            .is_some_and(|ty| matches!(types.resolve(ty), Some(Type::String))),
    }
}

fn bigint_argument_is_bool(arg: &HirExpr, types: &TypeTable) -> bool {
    match arg {
        HirExpr::Bool(..) => true,
        HirExpr::Unary {
            op: HirUnaryOp::Not,
            ..
        } => true,
        HirExpr::Binary {
            op:
                HirBinaryOp::Eq
                | HirBinaryOp::Ne
                | HirBinaryOp::StrictEq
                | HirBinaryOp::StrictNe
                | HirBinaryOp::Lt
                | HirBinaryOp::Le
                | HirBinaryOp::Gt
                | HirBinaryOp::Ge
                | HirBinaryOp::In
                | HirBinaryOp::InstanceOf,
            ..
        } => true,
        HirExpr::String(..)
        | HirExpr::Null(..)
        | HirExpr::Undefined(..)
        | HirExpr::Unit(..)
        | HirExpr::Int(..)
        | HirExpr::Float(..)
        | HirExpr::BigInt { .. } => false,
        _ => {
            bigint_static_type(arg).is_some_and(|ty| matches!(types.resolve(ty), Some(Type::Bool)))
        }
    }
}

fn bigint_argument_is_nullish(arg: &HirExpr, types: &TypeTable) -> bool {
    match arg {
        HirExpr::Null(..) | HirExpr::Undefined(..) => true,
        HirExpr::Bool(..)
        | HirExpr::String(..)
        | HirExpr::Unit(..)
        | HirExpr::Int(..)
        | HirExpr::Float(..)
        | HirExpr::BigInt { .. } => false,
        _ => bigint_static_type(arg)
            .is_some_and(|ty| matches!(types.resolve(ty), Some(Type::Null | Type::Void))),
    }
}

impl ExprConverter {
    fn convert_bigint_bool_to_number(
        &mut self,
        arg: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        let cond = self.convert_call_arg(
            arg,
            None,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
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
            cond,
            then_block: MirBlock::with(MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: MirExpr::Float {
                    value: 1.0,
                    ty: f64_ty,
                },
            }),
            else_block: Some(MirBlock::with(MirStmt::Assign {
                target: MirPlace::Local { id: dest },
                value: MirExpr::Float {
                    value: 0.0,
                    ty: f64_ty,
                },
            })),
        });
        MirExpr::Local(dest)
    }

    fn emit_bigint_from_number(
        &mut self,
        arg_mir: MirExpr,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        let bigint_ty = types.intern(&Type::BigInt);
        let dest = self.fresh_local();
        self.push_temp_local(dest, bigint_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::BigIntFromNumber,
            args: vec![arg_mir],
            dest: Some(dest),
            ty: bigint_ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    fn emit_bigint_from_string(
        &mut self,
        arg_mir: MirExpr,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
    ) -> MirExpr {
        let bigint_ty = types.intern(&Type::BigInt);
        let dest = self.fresh_local();
        self.push_temp_local(dest, bigint_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::BigIntNew,
            args: vec![arg_mir],
            dest: Some(dest),
            ty: bigint_ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    fn emit_bigint_invalid(
        &mut self,
        out: &mut Vec<MirStmt>,
        types: &mut TypeTable,
        kind: f64,
        value: Option<MirExpr>,
    ) -> MirExpr {
        let bigint_ty = types.intern(&Type::BigInt);
        let f64_ty = types.intern(&Type::F64);
        let dest = self.fresh_local();
        self.push_temp_local(dest, bigint_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::BigIntInvalidBits,
            args: vec![
                MirExpr::Float {
                    value: kind,
                    ty: f64_ty,
                },
                value.unwrap_or(MirExpr::Float {
                    value: 0.0,
                    ty: f64_ty,
                }),
            ],
            dest: Some(dest),
            ty: bigint_ty,
            target_ty: None,
        });
        MirExpr::Local(dest)
    }

    fn convert_bigint_bits_argument(
        &mut self,
        arg: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let HirExpr::String(text, _) = arg {
            let f64_ty = types.intern(&Type::F64);
            return MirExpr::Float {
                value: super::fallback_dispatch::js_string_to_number(text.as_str()),
                ty: f64_ty,
            };
        }
        if bigint_argument_is_nullish(arg, types) {
            let f64_ty = types.intern(&Type::F64);
            return MirExpr::Float {
                value: 0.0,
                ty: f64_ty,
            };
        }
        if bigint_argument_is_bool(arg, types) {
            return self.convert_bigint_bool_to_number(
                arg,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        if bigint_argument_is_string(arg, types) {
            let arg_mir = self.convert_call_arg(
                arg,
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let f64_ty = types.intern(&Type::F64);
            let dest = self.fresh_local();
            self.push_temp_local(dest, f64_ty);
            out.push(MirStmt::Runtime {
                op: RuntimeOp::StringToNumber,
                args: vec![arg_mir],
                dest: Some(dest),
                ty: f64_ty,
                target_ty: None,
            });
            return MirExpr::Local(dest);
        }
        self.convert_call_arg(
            arg,
            None,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        )
    }

    fn convert_bigint_value_argument(
        &mut self,
        arg: &HirExpr,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if bigint_argument_is_bigint(arg, types) {
            return self.convert_call_arg(
                arg,
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
        }
        let converted = if bigint_argument_is_bool(arg, types) {
            self.convert_bigint_bool_to_number(
                arg,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            )
        } else {
            self.convert_call_arg(
                arg,
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            )
        };
        if bigint_argument_is_string(arg, types) {
            self.emit_bigint_from_string(converted, out, types)
        } else {
            self.emit_bigint_from_number(converted, out, types)
        }
    }
}

impl ExprConverter {
    pub(super) fn try_bigint_new_dispatch(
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
        let HirExpr::Global { name, .. } = inner.as_ref() else {
            return None;
        };
        if name.as_str() != "BigInt" {
            return None;
        }
        if value_declaration_shadows(&self.program, &self.namespace_path, name.as_str()) {
            return None;
        }
        if args.len() != 1 {
            ctx.warning(
                "P0005",
                format!(
                    "BigInt(x) constructor takes exactly one argument, got {}",
                    args.len()
                ),
                inner.span(),
            );
            return Some(MirExpr::Unit);
        }
        let arg = &args[0];
        if bigint_argument_is_bigint(arg, types) {
            return Some(self.convert_call_arg(
                arg,
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            ));
        }
        if bigint_argument_is_string(arg, types) {
            let arg_mir = self.convert_call_arg(
                arg,
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            return Some(self.emit_bigint_from_string(arg_mir, out, types));
        }
        if bigint_argument_is_number(arg, types) || bigint_argument_is_bool(arg, types) {
            let arg_mir = if bigint_argument_is_bool(arg, types) {
                self.convert_bigint_bool_to_number(
                    arg,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )
            } else {
                self.convert_call_arg(
                    arg,
                    None,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )
            };
            return Some(self.emit_bigint_from_number(arg_mir, out, types));
        }
        if bigint_argument_is_nullish(arg, types) {
            let arg_mir = self.convert_call_arg(
                arg,
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            if has_potential_side_effects(&arg_mir) {
                out.push(MirStmt::Expr(arg_mir));
            }
            let kind = if matches!(arg, HirExpr::Null(..)) {
                3.0
            } else {
                2.0
            };
            return Some(self.emit_bigint_invalid(out, types, kind, None));
        }
        let got = if arg.has_static_type() {
            format!("{:?}", types.resolve(arg.ty()))
        } else {
            match arg {
                HirExpr::Null(..) => "Null".to_owned(),
                HirExpr::Undefined(..) | HirExpr::Unit(..) => "Undefined".to_owned(),
                HirExpr::Bool(..) => "Bool".to_owned(),
                HirExpr::String(..) => "String".to_owned(),
                HirExpr::Int(..) | HirExpr::Float(..) => "Number".to_owned(),
                _ => "an unresolved value".to_owned(),
            }
        };
        ctx.warning(
            "P0005",
            format!(
                "BigInt(x) supports string, number, and boolean arguments; got {got}, so the \
                 conversion throws a TypeError at run time"
            ),
            arg.span(),
        );
        let arg_mir = self.convert_call_arg(
            arg,
            None,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        if has_potential_side_effects(&arg_mir) {
            out.push(MirStmt::Expr(arg_mir));
        }
        Some(self.emit_bigint_invalid(out, types, 4.0, None))
    }

    pub(super) fn try_bigint_to_string_dispatch(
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
        if field_name.as_str() != "toString" {
            return None;
        }
        if !bigint_argument_is_bigint(owner, types) {
            return None;
        }
        if args.len() > 1 {
            ctx.warning(
                "P0005",
                format!(
                    "BigInt.prototype.toString() takes at most one argument, got {}",
                    args.len()
                ),
                inner.span(),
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
        let mut runtime_args = vec![owner_mir];
        if args.len() == 1 {
            let radix_mir = self.convert_call_arg(
                &args[0],
                None,
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            runtime_args.push(radix_mir);
        }
        let string_ty = types.intern(&Type::String);
        let dest = self.fresh_local();
        self.push_temp_local(dest, string_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::BigIntToString,
            args: runtime_args,
            dest: Some(dest),
            ty: string_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(super) fn try_bigint_to_number_dispatch(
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
        let HirExpr::Global { name, .. } = inner.as_ref() else {
            return None;
        };
        if name.as_str() != "Number" {
            return None;
        }
        if value_declaration_shadows(&self.program, &self.namespace_path, name.as_str()) {
            return None;
        }
        if args.len() != 1 {
            return None;
        }
        if !bigint_argument_is_bigint(&args[0], types) {
            return None;
        }
        let arg_mir = self.convert_call_arg(
            &args[0],
            None,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let number_ty = types.intern(&Type::F64);
        let dest = self.fresh_local();
        self.push_temp_local(dest, number_ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::BigIntToNumber,
            args: vec![arg_mir],
            dest: Some(dest),
            ty: number_ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(super) fn try_bigint_static_dispatch(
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
        let HirExpr::Global { name, .. } = owner.as_ref() else {
            return None;
        };
        if name.as_str() != "BigInt" {
            return None;
        }
        if value_declaration_shadows(&self.program, &self.namespace_path, name.as_str()) {
            return None;
        }
        let op = match field_name.as_str() {
            "asIntN" => RuntimeOp::BigIntAsIntN,
            "asUintN" => RuntimeOp::BigIntAsUintN,
            _ => return None,
        };
        if args.len() != 2 {
            ctx.warning(
                "P0005",
                format!(
                    "BigInt.{} takes exactly two arguments, got {}",
                    field_name.as_str(),
                    args.len()
                ),
                inner.span(),
            );
            return Some(MirExpr::Unit);
        }
        let bits_supported = bigint_argument_is_number(&args[0], types)
            || bigint_argument_is_bool(&args[0], types)
            || bigint_argument_is_nullish(&args[0], types)
            || bigint_argument_is_string(&args[0], types)
            || matches!(&args[0], HirExpr::String(..));
        let value_supported = bigint_argument_is_bigint(&args[1], types)
            || bigint_argument_is_string(&args[1], types)
            || bigint_argument_is_bool(&args[1], types);
        let bigint_ty = types.intern(&Type::BigInt);
        let dest = self.fresh_local();
        self.push_temp_local(dest, bigint_ty);
        if bits_supported && value_supported {
            let bits_mir = self.convert_bigint_bits_argument(
                &args[0],
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            let value_mir = self.convert_bigint_value_argument(
                &args[1],
                out,
                shared_struct_ids,
                shared_next_struct,
                types,
                ctx,
            );
            out.push(MirStmt::Runtime {
                op,
                args: vec![bits_mir, value_mir],
                dest: Some(dest),
                ty: bigint_ty,
                target_ty: None,
            });
        } else {
            let f64_ty = types.intern(&Type::F64);
            let mut kind = 4.0;
            let mut value = None;
            if !bits_supported {
                kind = 0.0;
                for arg in args {
                    let mir = self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    if has_potential_side_effects(&mir) {
                        out.push(MirStmt::Expr(mir));
                    }
                }
            } else {
                let bits_mir = self.convert_call_arg(
                    &args[0],
                    None,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                );
                if has_potential_side_effects(&bits_mir) {
                    out.push(MirStmt::Expr(bits_mir));
                }
                if matches!(&args[1], HirExpr::Null(..)) {
                    kind = 3.0;
                    let value_mir = self.convert_call_arg(
                        &args[1],
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    if has_potential_side_effects(&value_mir) {
                        out.push(MirStmt::Expr(value_mir));
                    }
                } else if bigint_argument_is_nullish(&args[1], types) {
                    kind = 2.0;
                    let value_mir = self.convert_call_arg(
                        &args[1],
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    if has_potential_side_effects(&value_mir) {
                        out.push(MirStmt::Expr(value_mir));
                    }
                } else if bigint_argument_is_number(&args[1], types) {
                    kind = 1.0;
                    value = Some(self.convert_call_arg(
                        &args[1],
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ));
                } else {
                    let value_mir = self.convert_call_arg(
                        &args[1],
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    );
                    if has_potential_side_effects(&value_mir) {
                        out.push(MirStmt::Expr(value_mir));
                    }
                }
            }
            out.push(MirStmt::Runtime {
                op: RuntimeOp::BigIntInvalidBits,
                args: vec![
                    MirExpr::Float {
                        value: kind,
                        ty: f64_ty,
                    },
                    value.unwrap_or(MirExpr::Float {
                        value: 0.0,
                        ty: f64_ty,
                    }),
                ],
                dest: Some(dest),
                ty: bigint_ty,
                target_ty: None,
            });
        }
        Some(MirExpr::Local(dest))
    }
}
