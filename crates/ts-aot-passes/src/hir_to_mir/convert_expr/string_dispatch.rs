use std::collections::HashMap;

use ts_aot_core::{Atom, Span, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::HirCallee;
use ts_aot_ir_mir::{MirExpr, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::converter::ExprConverter;

use super::globals::is_string_typed_source;

impl ExprConverter {
    pub(in crate::hir_to_mir::convert_expr) fn try_string_len_property_dispatch(
        &mut self,
        owner: &ts_aot_ir_hir::HirExpr,
        field_name: &str,
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        if field_name != "length" {
            return None;
        }
        if !is_string_typed_source(owner, types) {
            return None;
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
        self.push_temp_local(dest, ty);
        out.push(MirStmt::Runtime {
            op: RuntimeOp::StringLen,
            args: vec![receiver_mir],
            dest: Some(dest),
            ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }

    pub(in crate::hir_to_mir::convert_expr) fn try_string_instance_method_dispatch(
        &mut self,
        callee: &HirCallee,
        args: &[ts_aot_ir_hir::HirExpr],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> Option<MirExpr> {
        use ts_aot_ir_hir::HirExpr;
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        let HirExpr::Field {
            owner: method_owner,
            field_name: method_field,
            ..
        } = inner.as_ref()
        else {
            return None;
        };
        if !is_string_typed_source(method_owner, types) {
            return None;
        }
        let op = match method_field.as_str() {
            "indexOf" => Some(RuntimeOp::StringIndexOf),
            "charAt" => Some(RuntimeOp::StringCharAt),
            "charCodeAt" => Some(RuntimeOp::StringCharCodeAt),
            "codePointAt" => Some(RuntimeOp::StringCodePointAt),
            "substring" => Some(RuntimeOp::StringSubstring),
            "slice" => Some(RuntimeOp::StringSlice),
            "normalize" => Some(RuntimeOp::StringNormalize),
            "toUpperCase" => Some(RuntimeOp::StringToUpperCase),
            "toLowerCase" => Some(RuntimeOp::StringToLowerCase),
            "toLocaleUpperCase" => Some(RuntimeOp::StringToLocaleUpperCase),
            "toLocaleLowerCase" => Some(RuntimeOp::StringToLocaleLowerCase),
            _ => None,
        }?;
        let (min_arity, max_arity) = match op {
            RuntimeOp::StringIndexOf => (1, 2),
            RuntimeOp::StringCharAt => (1, 1),
            RuntimeOp::StringCharCodeAt | RuntimeOp::StringCodePointAt => (0, 1),
            RuntimeOp::StringSubstring | RuntimeOp::StringSlice => (0, 2),
            RuntimeOp::StringNormalize => (0, 1),
            RuntimeOp::StringToUpperCase | RuntimeOp::StringToLowerCase => (0, 0),
            RuntimeOp::StringToLocaleUpperCase | RuntimeOp::StringToLocaleLowerCase => (0, 1),
            _ => unreachable!("string method arity"),
        };
        if args.len() < min_arity || args.len() > max_arity {
            ctx.warning(
                "E0406",
                format!(
                    "String.prototype.{} requires {}..={} argument(s); got {}",
                    method_field.as_str(),
                    min_arity,
                    max_arity,
                    args.len()
                ),
                Span::new(0, 0),
            );
            return Some(MirExpr::Unit);
        }
        let receiver_mir = self.convert_expr(
            method_owner,
            out,
            shared_struct_ids,
            shared_next_struct,
            types,
            ctx,
        );
        let i64_ty = types.intern(&Type::I64);
        let string_ty = types.intern(&Type::String);
        let zero = MirExpr::Int {
            value: 0,
            ty: i64_ty,
        };
        let mut full_args = Vec::with_capacity(1 + max_arity);
        full_args.push(receiver_mir);
        match op {
            RuntimeOp::StringIndexOf => {
                let needle = match args.first() {
                    Some(HirExpr::Undefined(_)) | None => MirExpr::String {
                        id: Atom::new_inline("undefined"),
                        ty: string_ty,
                    },
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(needle);
                let position = match args.get(1) {
                    Some(HirExpr::Undefined(_)) | None => zero,
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(position);
            }
            RuntimeOp::StringCharAt => {
                let index = match args.first() {
                    Some(HirExpr::Undefined(_)) | None => zero,
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(index);
            }
            RuntimeOp::StringCharCodeAt | RuntimeOp::StringCodePointAt => {
                let index = match args.first() {
                    Some(HirExpr::Undefined(_)) | None => zero,
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(index);
            }
            RuntimeOp::StringSubstring | RuntimeOp::StringSlice => {
                let start = match args.first() {
                    Some(HirExpr::Undefined(_)) | None => zero,
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                let end = match args.get(1) {
                    Some(HirExpr::Undefined(_)) | None => MirExpr::Int {
                        value: i128::from(i64::MAX),
                        ty: i64_ty,
                    },
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(start);
                full_args.push(end);
            }
            RuntimeOp::StringNormalize => {
                let form = match args.first() {
                    Some(HirExpr::Undefined(_)) | None => MirExpr::String {
                        id: Atom::new_inline("NFC"),
                        ty: string_ty,
                    },
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(form);
            }
            RuntimeOp::StringToUpperCase | RuntimeOp::StringToLowerCase => {}
            RuntimeOp::StringToLocaleUpperCase | RuntimeOp::StringToLocaleLowerCase => {
                let locale = match args.first() {
                    Some(HirExpr::Undefined(_)) | None => MirExpr::String {
                        id: Atom::new_inline("und"),
                        ty: string_ty,
                    },
                    Some(arg) => self.convert_call_arg(
                        arg,
                        None,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ),
                };
                full_args.push(locale);
            }
            _ => unreachable!("string method arity"),
        }
        let dest = self.fresh_local();
        self.push_temp_local(dest, ty);
        out.push(MirStmt::Runtime {
            op,
            args: full_args,
            dest: Some(dest),
            ty,
            target_ty: None,
        });
        Some(MirExpr::Local(dest))
    }
}
