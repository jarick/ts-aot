use std::collections::{HashMap, HashSet};

use ts_aot_core::{Atom, GenericParamId, NullishKinds, Type, TypeId, TypeTable};
use ts_aot_ir_hir::{
    HirBinaryOp, HirCallee, HirClass, HirDecl, HirExpr, HirFunction, HirProgram, HirUnaryOp,
};

use crate::hir_to_mir::ExprConverter;

use super::substitute::TypeParamMap;

pub fn infer_type_args(
    generic_fn: &HirFunction,
    args: &[HirExpr],
    explicit_type_args: &[TypeId],
    types: &mut TypeTable,
    converter: &ExprConverter,
    program: &HirProgram,
) -> Vec<TypeId> {
    if !explicit_type_args.is_empty() {
        if explicit_type_args.len() == generic_fn.type_params.len() {
            return explicit_type_args.to_vec();
        }
        return generic_fn
            .type_params
            .iter()
            .map(|id| types.intern(&Type::GenericParam { id: *id }))
            .collect();
    }
    let mut found: HashMap<GenericParamId, TypeId> = HashMap::new();
    let mut conflicted: HashSet<GenericParamId> = HashSet::new();
    let mut has_resolved_non_generic_param = false;
    for (param, arg) in generic_fn.params.iter().zip(args.iter()) {
        let arg_ty = argument_ty(arg, converter, types, program);
        if let Some(param_resolved) = types.resolve(param.ty) {
            if !matches!(param_resolved, Type::GenericParam { .. }) {
                has_resolved_non_generic_param = true;
            }
            bind_param_ty_resolved(
                param_resolved.clone(),
                arg_ty,
                &mut found,
                &mut conflicted,
                types,
            );
        }
    }
    generic_fn
        .type_params
        .iter()
        .enumerate()
        .map(|(i, id)| {
            found
                .get(id)
                .copied()
                .or_else(|| {
                    if !has_resolved_non_generic_param
                        && generic_fn.type_params.len() == 1
                        && !conflicted.contains(id)
                    {
                        args.get(i)
                            .and_then(|a| argument_ty(a, converter, types, program))
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| types.intern(&Type::GenericParam { id: *id }))
        })
        .collect()
}

fn argument_ty(
    arg: &HirExpr,
    converter: &ExprConverter,
    types: &mut TypeTable,
    program: &HirProgram,
) -> Option<TypeId> {
    if let HirExpr::Binary {
        op: HirBinaryOp::Coalesce,
        lhs,
        rhs,
        ..
    } = arg
        && let Some(ty) = coalesce_argument_ty(lhs, rhs, types, program)
    {
        return Some(ty);
    }
    let ty = hir_expr_ty(arg, types);
    if let Some(ty) = ty
        && !matches!(types.resolve(ty), Some(Type::Error))
    {
        return Some(ty);
    }
    converter
        .expr_type(arg, types)
        .filter(|resolved| {
            !matches!(types.resolve(*resolved), Some(Type::Error) | None)
                && type_resolved(*resolved, types)
        })
        .or(ty)
}

fn unoptional(ty: TypeId, types: &TypeTable) -> TypeId {
    let mut current = ty;
    let mut steps = 0;
    while let Some(Type::Optional { inner, .. }) = types.resolve(current) {
        current = *inner;
        steps += 1;
        if steps > 16 {
            break;
        }
    }
    current
}

fn static_ty(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        None | Some(Type::Error | Type::GenericParam { .. }) => None,
        _ => Some(ty),
    }
}

fn find_class_by_ty(decls: &[HirDecl], ty: TypeId) -> Option<&HirClass> {
    for decl in decls {
        match decl {
            HirDecl::Class(class) if class.ty == ty => return Some(class),
            HirDecl::Namespace { members, .. } => {
                if let Some(found) = find_class_by_ty(members, ty) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn find_class_by_name<'a>(decls: &'a [HirDecl], name: &Atom) -> Option<&'a HirClass> {
    for decl in decls {
        match decl {
            HirDecl::Class(class) if class.name == *name => return Some(class),
            HirDecl::Namespace { members, .. } => {
                if let Some(found) = find_class_by_name(members, name) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn class_method<'a>(
    program: &'a HirProgram,
    owner: TypeId,
    method: &Atom,
) -> Option<&'a HirFunction> {
    let mut current = owner;
    let mut steps = 0;
    loop {
        let class = find_class_by_ty(&program.declarations, current)?;
        if let Some(found) = class.methods.iter().find(|m| m.name == *method) {
            return Some(found);
        }
        let parent = class
            .extends
            .as_ref()
            .and_then(|name| find_class_by_name(&program.declarations, name))?;
        current = parent.ty;
        steps += 1;
        if steps > 64 {
            return None;
        }
    }
}

fn generator_element_ty(ret: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ret) {
        Some(Type::Generator { inner, .. }) => Some(*inner),
        _ => static_ty(ret, types),
    }
}

fn static_call_hint(
    callee: &HirCallee,
    args: &[HirExpr],
    types: &mut TypeTable,
    program: &HirProgram,
) -> Option<TypeId> {
    let HirCallee::Indirect(inner) = callee else {
        return None;
    };
    match inner.as_ref() {
        HirExpr::Global { name, .. } => {
            let function = program
                .find_function_by_name(name)
                .or_else(|| program.find_function_by_qualified_name(name))?;
            if function.is_generator {
                let inner = args
                    .first()
                    .and_then(|arg| static_type_hint(arg, types, program))
                    .or_else(|| static_ty(function.ret, types))?;
                return Some(types.intern(&Type::Generator {
                    inner,
                    is_async: function.is_async,
                }));
            }
            static_ty(function.ret, types)
        }
        HirExpr::Field {
            owner, field_name, ..
        } => {
            let owner_ty = static_type_hint(owner, types, program).or_else(|| {
                let HirExpr::Global { name, .. } = owner.as_ref() else {
                    return None;
                };
                find_class_by_name(&program.declarations, name).map(|class| class.ty)
            })?;
            let method = class_method(program, unoptional(owner_ty, types), field_name)?;
            if !method.is_generator {
                return None;
            }
            let inner = args
                .first()
                .and_then(|arg| static_type_hint(arg, types, program))
                .or_else(|| generator_element_ty(method.ret, types))?;
            Some(types.intern(&Type::Generator {
                inner,
                is_async: method.is_async,
            }))
        }
        _ => None,
    }
}

fn static_type_hint(expr: &HirExpr, types: &mut TypeTable, program: &HirProgram) -> Option<TypeId> {
    match expr {
        HirExpr::Int(value, _) => Some(types.intern(&if ts_aot_core::integer_literal_needs_f64(
            *value,
        ) {
            Type::F64
        } else {
            Type::I64
        })),
        HirExpr::Float(..) => Some(types.intern(&Type::F64)),
        HirExpr::String(..) => Some(types.intern(&Type::String)),
        HirExpr::Bool(..) => Some(types.intern(&Type::Bool)),
        HirExpr::Null(_) => Some(types.intern(&Type::Null)),
        HirExpr::Unit(_) | HirExpr::Undefined(_) => Some(types.intern(&Type::Void)),
        HirExpr::Local { ty, .. } | HirExpr::Global { ty, .. } => static_ty(*ty, types),
        HirExpr::Call {
            callee, args, ty, ..
        } => {
            if let HirCallee::Indirect(inner) = callee
                && let HirExpr::Field {
                    owner, field_name, ..
                } = inner.as_ref()
                && field_name.as_str() == "next"
                && let Some(inner_ty) = static_type_hint(owner, types, program)
                && let Some(Type::Generator { inner, .. }) = types.resolve(inner_ty).cloned()
            {
                return Some(types.intern(&Type::GeneratorResult { inner }));
            }
            let direct = static_ty(*ty, types);
            if let Some(direct) = direct
                && matches!(types.resolve(direct), Some(Type::Generator { .. }))
            {
                return Some(direct);
            }
            if matches!(
                callee,
                HirCallee::Indirect(inner) if matches!(inner.as_ref(), HirExpr::Field { .. })
            ) {
                return static_call_hint(callee, args, types, program).or(direct);
            }
            direct.or_else(|| static_call_hint(callee, args, types, program))
        }
        HirExpr::Field {
            owner, field_name, ..
        } => {
            let owner_ty = static_type_hint(owner, types, program)?;
            let result = types.resolve(owner_ty).cloned();
            let result = match result {
                Some(Type::Optional { inner, .. }) => types.resolve(inner).cloned(),
                other => other,
            };
            match result {
                Some(Type::GeneratorResult { inner }) => match field_name.as_str() {
                    "value" => Some(match types.resolve(inner) {
                        Some(Type::Optional { .. }) => inner,
                        _ => types.intern(&Type::Optional {
                            inner,
                            nullish: NullishKinds::UNDEFINED_ONLY,
                        }),
                    }),
                    "done" => Some(types.intern(&Type::Bool)),
                    _ => None,
                },
                _ => None,
            }
        }
        HirExpr::Binary {
            op: HirBinaryOp::Coalesce,
            lhs,
            rhs,
            ..
        } => coalesce_argument_ty(lhs, rhs, types, program),
        _ => static_ty(expr.ty(), types),
    }
}

fn join_operand_tys(a: TypeId, b: TypeId, types: &TypeTable) -> Option<TypeId> {
    if a == b {
        return Some(a);
    }
    let nullish = |ty: TypeId| matches!(types.resolve(ty), Some(Type::Null | Type::Void));
    let optional = |ty: TypeId| {
        matches!(
            types.resolve(ty),
            Some(Type::Optional { .. } | Type::Union { .. })
        )
    };
    if nullish(b) && optional(a) {
        return Some(a);
    }
    if nullish(a) && optional(b) {
        return Some(b);
    }
    let rank = |ty: TypeId| -> Option<u8> {
        match types.resolve(ty) {
            Some(Type::F32 | Type::F64) => Some(4),
            Some(Type::I64 | Type::U64) => Some(3),
            Some(Type::I32 | Type::U32) => Some(2),
            Some(Type::I16 | Type::U16) => Some(1),
            Some(Type::I8 | Type::U8) => Some(0),
            _ => None,
        }
    };
    match (rank(a), rank(b)) {
        (Some(ra), Some(rb)) => Some(if ra >= rb { a } else { b }),
        _ => None,
    }
}

fn nullish_fallback_kinds(
    rhs: &HirExpr,
    rhs_hint: Option<TypeId>,
    inner: TypeId,
    types: &mut TypeTable,
) -> Option<NullishKinds> {
    match rhs {
        HirExpr::Null(_) => return Some(NullishKinds::NULL_ONLY),
        HirExpr::Undefined(_) | HirExpr::Unit(_) => return Some(NullishKinds::UNDEFINED_ONLY),
        HirExpr::Unary {
            op: HirUnaryOp::Void,
            ..
        } => return Some(NullishKinds::UNDEFINED_ONLY),
        _ => {}
    }
    let declared = if rhs.has_static_type() {
        Some(rhs.ty())
    } else {
        None
    };
    if let Some(hint) = rhs_hint.or(declared) {
        match types.resolve(hint) {
            Some(Type::Optional {
                inner: rhs_inner,
                nullish,
            }) if *rhs_inner == inner => return Some(*nullish),
            Some(Type::Null) => return Some(NullishKinds::NULL_ONLY),
            Some(Type::Void) => return Some(NullishKinds::UNDEFINED_ONLY),
            _ => {}
        }
    }
    None
}

fn coalesce_argument_ty(
    lhs: &HirExpr,
    rhs: &HirExpr,
    types: &mut TypeTable,
    program: &HirProgram,
) -> Option<TypeId> {
    let hint = static_type_hint(lhs, types, program)?;
    let lhs_ty = static_ty(unoptional(hint, types), types)?;
    let rhs_hint = static_type_hint(rhs, types, program);
    let rhs_ty = rhs_hint.and_then(|hint| static_ty(hint, types));
    if matches!(types.resolve(lhs_ty), Some(Type::Null | Type::Void)) {
        return rhs_ty;
    }
    if matches!(types.resolve(hint), Some(Type::Optional { .. }))
        && let Some(nullish) = nullish_fallback_kinds(rhs, rhs_hint, lhs_ty, types)
    {
        return Some(types.intern(&Type::Optional {
            inner: lhs_ty,
            nullish,
        }));
    }
    Some(match rhs_ty {
        Some(rhs_ty) => join_operand_tys(lhs_ty, rhs_ty, types).unwrap_or(lhs_ty),
        None => lhs_ty,
    })
}

pub fn bind_param_ty_resolved(
    param_resolved: Type,
    arg_ty: Option<TypeId>,
    found: &mut HashMap<GenericParamId, TypeId>,
    conflicted: &mut HashSet<GenericParamId>,
    types: &TypeTable,
) {
    let Some(arg_ty) = arg_ty else {
        return;
    };
    match param_resolved {
        Type::GenericParam { id } => {
            if conflicted.contains(&id) {
                return;
            }
            if let Some(existing) = found.get(&id) {
                if *existing != arg_ty {
                    found.remove(&id);
                    conflicted.insert(id);
                }
            } else {
                found.insert(id, arg_ty);
            }
        }
        Type::Optional { inner, .. } => {
            let Some(inner_resolved) = types.resolve(inner).cloned() else {
                return;
            };
            match types.resolve(arg_ty).cloned() {
                Some(Type::Optional {
                    inner: arg_inner, ..
                }) => {
                    bind_param_ty_resolved(
                        inner_resolved,
                        Some(arg_inner),
                        found,
                        conflicted,
                        types,
                    );
                }
                Some(Type::Null | Type::Void | Type::Error) | None => {}
                Some(_) => {
                    bind_param_ty_resolved(inner_resolved, Some(arg_ty), found, conflicted, types);
                }
            }
        }
        Type::Array { element } => {
            if let Some(Type::Array {
                element: arg_element,
            }) = types.resolve(arg_ty).cloned()
                && let Some(element_resolved) = types.resolve(element).cloned()
            {
                bind_param_ty_resolved(
                    element_resolved,
                    Some(arg_element),
                    found,
                    conflicted,
                    types,
                );
            }
        }
        Type::Fn {
            params: fn_params,
            ret,
            err,
            ..
        } => {
            if let Some(Type::Fn {
                params: arg_params,
                ret: arg_ret,
                err: arg_err,
                ..
            }) = types.resolve(arg_ty).cloned()
            {
                for (p, a) in fn_params.iter().zip(arg_params.iter()) {
                    if let Some(pr) = types.resolve(*p).cloned() {
                        bind_param_ty_resolved(pr, Some(*a), found, conflicted, types);
                    }
                }
                if let Some(rr) = types.resolve(ret).cloned() {
                    bind_param_ty_resolved(rr, Some(arg_ret), found, conflicted, types);
                }
                if let (Some(e1), Some(e2)) = (err, arg_err)
                    && let Some(er) = types.resolve(e1).cloned()
                {
                    bind_param_ty_resolved(er, Some(e2), found, conflicted, types);
                }
            }
        }
        Type::Promise { ok, err } => {
            if let Some(Type::Promise {
                ok: arg_ok,
                err: arg_err,
            }) = types.resolve(arg_ty).cloned()
            {
                if let Some(or) = types.resolve(ok).cloned() {
                    bind_param_ty_resolved(or, Some(arg_ok), found, conflicted, types);
                }
                if let (Some(e1), Some(e2)) = (err, arg_err)
                    && let Some(er) = types.resolve(e1).cloned()
                {
                    bind_param_ty_resolved(er, Some(e2), found, conflicted, types);
                }
            }
        }
        Type::Result { ok, err } => {
            if let Some(Type::Result {
                ok: arg_ok,
                err: arg_err,
            }) = types.resolve(arg_ty).cloned()
            {
                if let Some(or) = types.resolve(ok).cloned() {
                    bind_param_ty_resolved(or, Some(arg_ok), found, conflicted, types);
                }
                if let Some(er) = types.resolve(err).cloned() {
                    bind_param_ty_resolved(er, Some(arg_err), found, conflicted, types);
                }
            }
        }
        _ => {}
    }
}

pub fn build_mapping(generic_fn: &HirFunction, type_args: &[TypeId]) -> TypeParamMap {
    let mut mapping = TypeParamMap::new();
    for (param_id, ty) in generic_fn.type_params.iter().zip(type_args.iter()) {
        mapping.insert(*param_id, *ty);
    }
    mapping
}

pub fn type_args_resolved(type_args: &[TypeId], types: &TypeTable) -> bool {
    type_args.iter().all(|t| type_resolved(*t, types))
}

pub fn type_resolved(ty: TypeId, types: &TypeTable) -> bool {
    let Some(resolved) = types.resolve(ty) else {
        return false;
    };
    match resolved {
        Type::GenericParam { .. } => false,
        Type::Optional { inner, .. } => type_resolved(*inner, types),
        Type::Array { element } => type_resolved(*element, types),
        Type::Fn {
            params, ret, err, ..
        } => {
            params.iter().all(|p| type_resolved(*p, types))
                && type_resolved(*ret, types)
                && err.is_none_or(|e| type_resolved(e, types))
        }
        Type::Promise { ok, err } => {
            type_resolved(*ok, types) && err.is_none_or(|e| type_resolved(e, types))
        }
        Type::Result { ok, err } => type_resolved(*ok, types) && type_resolved(*err, types),
        _ => true,
    }
}

pub fn format_type_args(type_args: &[TypeId]) -> String {
    if type_args.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = type_args.iter().map(|t| format!("t{}", t.raw())).collect();
    format!("_{}", parts.join("_"))
}

pub fn hir_expr_ty(expr: &HirExpr, types: &mut TypeTable) -> Option<TypeId> {
    match expr {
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
        | HirExpr::Sequence { ty, .. }
        | HirExpr::ArrayLiteral { ty, .. }
        | HirExpr::Closure { ty, .. }
        | HirExpr::Await { ty, .. }
        | HirExpr::Yield { ty, .. }
        | HirExpr::Template { ty, .. }
        | HirExpr::New { ty, .. }
        | HirExpr::OptionalChain { ty, .. }
        | HirExpr::Assignment { ty, .. }
        | HirExpr::CompoundUpdate { ty, .. }
        | HirExpr::RegExp { ty, .. }
        | HirExpr::BigInt { ty, .. }
        | HirExpr::Import { ty, .. } => Some(*ty),
        HirExpr::TypeAssertion { target, .. } => Some(*target),
        HirExpr::Int(value, _) => Some(types.intern(&if ts_aot_core::integer_literal_needs_f64(
            *value,
        ) {
            Type::F64
        } else {
            Type::I64
        })),
        HirExpr::Float(_, _) => Some(types.intern(&Type::F64)),
        HirExpr::String(_, _) => Some(types.intern(&Type::String)),
        HirExpr::Bool(_, _) => Some(types.intern(&Type::Bool)),
        HirExpr::Null(_) => Some(types.intern(&Type::Null)),
        HirExpr::Unit(_) | HirExpr::Undefined(_) => None,
    }
}
