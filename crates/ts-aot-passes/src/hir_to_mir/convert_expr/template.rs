use std::collections::HashMap;

use ts_aot_core::{Atom, FunctionId, StructId, Type, TypeId, TypeTable};
use ts_aot_ir_hir::HirExpr;
use ts_aot_ir_mir::{MirExpr, MirStmt, RuntimeOp};

use crate::PassContext;
use crate::hir_to_mir::convert_expr::util::has_potential_side_effects;
use crate::hir_to_mir::converter::ExprConverter;

enum TaggedTemplateCallee {
    Named(Atom),
    Direct(FunctionId),
}

struct TaggedTemplateSignature {
    callee: TaggedTemplateCallee,
    params: Vec<(TypeId, bool, bool)>,
    ret: Option<TypeId>,
}

impl ExprConverter {
    fn tagged_template_function(
        &self,
        tag: &HirExpr,
        types: &TypeTable,
    ) -> Option<TaggedTemplateSignature> {
        let (callee, params) = match tag {
            HirExpr::Global { name, .. } => {
                if let Some(named) = self.tagged_template_named_function(name) {
                    return Some(named);
                }
                let fid = self.tagged_template_static_method_id(name)?;
                let params = self.function_params.get(&fid)?.clone();
                (TaggedTemplateCallee::Direct(fid), params)
            }
            HirExpr::Field {
                owner, field_name, ..
            } => {
                let HirExpr::Global { name, .. } = owner.as_ref() else {
                    return None;
                };
                let sid = self.lookup_class_struct_by_name(name)?;
                let fid = *self.method_map.get(&(sid, field_name.clone(), true))?;
                let params = self.function_params.get(&fid)?.clone();
                (TaggedTemplateCallee::Direct(fid), params)
            }
            _ => return None,
        };
        Some(TaggedTemplateSignature {
            callee,
            params,
            ret: self.indirect_callee_result_ty(tag, types),
        })
    }

    fn tagged_template_named_function(&self, name: &Atom) -> Option<TaggedTemplateSignature> {
        for depth in (0..=self.namespace_path.len()).rev() {
            let probe =
                crate::hir_to_mir::qualified_name(&self.namespace_path[..depth], name.as_str());
            if let Some(function) = self.program.find_function_by_qualified_name(&probe) {
                let params = function
                    .params
                    .iter()
                    .map(|param| (param.ty, param.optional, param.rest))
                    .collect();
                return Some(TaggedTemplateSignature {
                    callee: TaggedTemplateCallee::Named(probe),
                    params,
                    ret: Some(function.ret),
                });
            }
        }
        None
    }

    fn tagged_template_static_method_id(&self, name: &Atom) -> Option<FunctionId> {
        for depth in (0..=self.namespace_path.len()).rev() {
            let probe =
                crate::hir_to_mir::qualified_name(&self.namespace_path[..depth], name.as_str());
            if let Some(&fid) = self.name_to_function.get(&probe) {
                return Some(fid);
            }
        }
        None
    }

    pub(super) fn tagged_template_result_ty(
        &self,
        tag: &HirExpr,
        ty: TypeId,
        types: &TypeTable,
    ) -> Option<TypeId> {
        let signature = self.tagged_template_function(tag, types);
        let result_ty = match &signature {
            Some(TaggedTemplateSignature { ret: Some(ret), .. })
                if matches!(types.resolve(ty), None | Some(Type::Error))
                    && !matches!(types.resolve(*ret), None | Some(Type::Error | Type::Void)) =>
            {
                *ret
            }
            _ => ty,
        };
        (!matches!(
            types.resolve(result_ty),
            None | Some(Type::Error | Type::Void)
        ))
        .then_some(result_ty)
    }

    pub(super) fn convert_template(
        &mut self,
        tag: Option<&HirExpr>,
        expressions: &[HirExpr],
        cooked_parts: &[Option<Atom>],
        ty: TypeId,
        out: &mut Vec<MirStmt>,
        shared_struct_ids: &mut HashMap<TypeId, StructId>,
        shared_next_struct: &mut u32,
        types: &mut TypeTable,
        ctx: &mut PassContext,
    ) -> MirExpr {
        if let Some(tag_expr) = tag {
            let signature = self.tagged_template_function(tag_expr, types);
            let mut tag_mir = match &signature {
                Some(TaggedTemplateSignature {
                    callee: TaggedTemplateCallee::Named(name),
                    ..
                }) => Some(MirExpr::Global(name.clone())),
                Some(TaggedTemplateSignature {
                    callee: TaggedTemplateCallee::Direct(_),
                    ..
                }) => None,
                None => Some(self.convert_expr(
                    tag_expr,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                )),
            };
            let mut cooked_atoms: Vec<Atom> = Vec::with_capacity(cooked_parts.len());
            for cooked_opt in cooked_parts.iter() {
                let cooked_text = cooked_opt.as_ref().map_or("", ts_aot_core::Atom::as_str);
                cooked_atoms.push(Atom::from(cooked_text));
            }
            let mut call_args: Vec<MirExpr> = Vec::with_capacity(1 + expressions.len());
            call_args.push(MirExpr::TemplateStringsArray {
                cooked: cooked_atoms,
                ty,
            });
            for e in expressions.iter() {
                call_args.push(self.convert_call_arg(
                    e,
                    None,
                    out,
                    shared_struct_ids,
                    shared_next_struct,
                    types,
                    ctx,
                ));
            }
            if let Some(signature) = &signature {
                let fixed = signature
                    .params
                    .iter()
                    .position(|param| param.2)
                    .unwrap_or(signature.params.len());
                if fixed == 0 && !signature.params.is_empty() {
                    ctx.error(
                        "E0406",
                        "a tagged template always passes its template strings array, so a tag \
                         must declare that array as a fixed first parameter; a tag whose only \
                         parameter is a rest parameter cannot receive it",
                        tag_expr.span(),
                    );
                    return MirExpr::Unit;
                }
                if let Some((first_ty, _, _)) = signature.params.first()
                    && !matches!(
                        types.resolve(*first_ty),
                        None | Some(
                            Type::Array { .. }
                                | Type::Error
                                | Type::GenericParam { .. }
                                | Type::Union { .. }
                        )
                    )
                {
                    ctx.error(
                        "E0406",
                        "a tagged template passes its template strings array as the first \
                         argument, but this tag's first parameter is not a string array, so the \
                         generated crate would not compile. Declare the first parameter as \
                         `string[]`",
                        tag_expr.span(),
                    );
                    return MirExpr::Unit;
                }
                if call_args.len() > fixed {
                    if fixed == signature.params.len() {
                        let extras = call_args.split_off(fixed);
                        for extra in extras {
                            if !matches!(extra, MirExpr::TemplateStringsArray { .. })
                                && has_potential_side_effects(&extra)
                            {
                                out.push(MirStmt::Expr(extra));
                            }
                        }
                    } else {
                        let rest_ty = signature.params[fixed].0;
                        let extras = call_args.split_off(fixed);
                        let packed = self.pack_rest_values(extras, &[], rest_ty, out);
                        call_args.push(packed);
                    }
                }
                while call_args.len() < fixed {
                    if !signature.params[call_args.len()].1 {
                        ctx.error(
                            "E0406",
                            "a tagged template supplies the template strings array plus one \
                             argument per substitution, but this tag declares more required \
                             parameters; the generated crate would not compile",
                            tag_expr.span(),
                        );
                        return MirExpr::Unit;
                    }
                    call_args.push(MirExpr::Unit);
                }
                if fixed < signature.params.len() && call_args.len() == fixed {
                    let rest_ty = signature.params[fixed].0;
                    let packed = self.pack_rest_values(Vec::new(), &[], rest_ty, out);
                    call_args.push(packed);
                }
            }
            let result_ty = self
                .tagged_template_result_ty(tag_expr, ty, types)
                .unwrap_or(ty);
            let init = match &signature {
                Some(TaggedTemplateSignature {
                    callee: TaggedTemplateCallee::Direct(fid),
                    ..
                }) => MirExpr::Call {
                    callee: *fid,
                    args: call_args,
                    ty: result_ty,
                },
                _ => MirExpr::IndirectCall {
                    callee: Box::new(tag_mir.take().expect("a named or computed tag")),
                    args: call_args,
                    ty: result_ty,
                },
            };
            let dest = self.fresh_local();
            self.push_temp_local(dest, result_ty);
            out.push(MirStmt::Let {
                local: dest,
                ty: result_ty,
                init: Some(init),
                mutable: false,
            });
            MirExpr::Local(dest)
        } else {
            let ty = types.intern(&ts_aot_core::Type::String);
            let mut parts: Vec<MirExpr> = Vec::with_capacity(expressions.len() * 2 + 1);
            for (i, cooked_opt) in cooked_parts.iter().enumerate() {
                let cooked_text = cooked_opt.as_ref().map_or("", ts_aot_core::Atom::as_str);
                parts.push(MirExpr::String {
                    id: Atom::from(cooked_text),
                    ty,
                });
                if let Some(e) = expressions.get(i) {
                    parts.push(self.convert_expr(
                        e,
                        out,
                        shared_struct_ids,
                        shared_next_struct,
                        types,
                        ctx,
                    ));
                }
            }
            if parts.is_empty() {
                MirExpr::Unit
            } else if parts.len() == 1 {
                let part = parts.into_iter().next().expect("len 1");
                let dest = self.fresh_local();
                self.push_temp_local(dest, ty);
                out.push(MirStmt::Let {
                    local: dest,
                    ty,
                    init: Some(part),
                    mutable: false,
                });
                MirExpr::Local(dest)
            } else {
                let (first, rest) = parts.split_first().expect("len >= 2");
                let first_dest = self.fresh_local();
                self.push_temp_local(first_dest, ty);
                out.push(MirStmt::Let {
                    local: first_dest,
                    ty,
                    init: Some(first.clone()),
                    mutable: false,
                });
                let mut current = MirExpr::Local(first_dest);
                for part in rest.iter() {
                    let dest = self.fresh_local();
                    self.push_temp_local(dest, ty);
                    out.push(MirStmt::Runtime {
                        op: RuntimeOp::StringConcat,
                        args: vec![current, part.clone()],
                        dest: Some(dest),
                        ty,
                        target_ty: None,
                    });
                    current = MirExpr::Local(dest);
                }
                current
            }
        }
    }
}
