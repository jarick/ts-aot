use oxc_ast::ast::{
    BindingPattern, Directive, FormalParameter, FormalParameters, FunctionBody, TSType, TSTypeName,
};
use oxc_span::{SourceType, Span as OxcSpan};
use ts_aot_core::{
    Atom, Diagnostic, FieldId, LocalId, NullishKinds, Span as CoreSpan, Type, TypeId, TypeTable,
};
use ts_aot_ir_hir::{
    HirCallee, HirDecl, HirExpr, HirParam, HirProgram, HirStmt, Visitor, walk_expr,
};

use crate::scope::BodyScope;
use crate::skeleton::{SkeletonBuilder, SkeletonEnv};
use crate::type_resolver::TypeParamMap;

fn generator_wrapper_name_is_shadowed(
    builder: &SkeletonBuilder,
    scope: Option<&BodyScope>,
    name: &str,
) -> bool {
    builder.resolved_aliases.contains_key(name)
        || builder.class_types.contains_key(name)
        || scope.is_some_and(|scope| scope.visible_class(name).is_some())
        || builder
            .merged_type_params()
            .is_some_and(|params| params.get(name).is_some())
}

fn generator_wrapper_reference_name<'a>(
    ty: &'a TSType<'a>,
    builder: &SkeletonBuilder,
    scope: Option<&BodyScope>,
) -> Option<&'a str> {
    match ty {
        TSType::TSTypeReference(reference) => {
            let TSTypeName::IdentifierReference(id) = &reference.type_name else {
                return None;
            };
            let name = id.name.as_str();
            let is_wrapper = matches!(
                name,
                "Generator"
                    | "IterableIterator"
                    | "Iterator"
                    | "AsyncGenerator"
                    | "AsyncIterableIterator"
                    | "AsyncIterator"
            ) && !generator_wrapper_name_is_shadowed(builder, scope, name);
            (is_wrapper
                && reference
                    .type_arguments
                    .as_ref()
                    .is_some_and(|arguments| !arguments.params.is_empty()))
            .then_some(name)
        }
        TSType::TSUnionType(union) => union
            .types
            .iter()
            .find_map(|ty| generator_wrapper_reference_name(ty, builder, scope)),
        _ => None,
    }
}

fn body_mentions_local(body: &[HirStmt], id: LocalId) -> bool {
    struct LocalUseScan {
        id: LocalId,
        used: bool,
    }
    impl Visitor for LocalUseScan {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.used {
                return;
            }
            if matches!(expr, HirExpr::Local { id, .. } if *id == self.id) {
                self.used = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = LocalUseScan { id, used: false };
    for stmt in body {
        scan.visit_stmt(stmt);
    }
    scan.used
}

pub(crate) fn report_generator_wrapper_parameters(
    builder: &SkeletonBuilder,
    scope: Option<&BodyScope>,
    senv: &mut SkeletonEnv<'_>,
    items: &[FormalParameter<'_>],
    params: &[HirParam],
    item_offset: usize,
    body: &[HirStmt],
) {
    for (index, item) in items.iter().enumerate() {
        let Some(annotation) = item.type_annotation.as_deref() else {
            continue;
        };
        let Some(name) =
            generator_wrapper_reference_name(&annotation.type_annotation, builder, scope)
        else {
            continue;
        };
        let Some(param) = params.get(index + item_offset) else {
            continue;
        };
        if !body_mentions_local(body, param.id) {
            continue;
        }
        senv.diagnostics.push(Diagnostic::error(
            "E0401",
            format!(
                "a `{name}<...>` parameter is not supported: a generator value has no clone, so the \
                 AOT target cannot pass one into a function; consume the generator where it is created \
                 with `.next()` or `for...of`, and pass the values it yields instead"
            ),
            core_span_from_oxc(item.span),
        ));
    }
}

pub(crate) fn binding_pattern_name(pattern: &BindingPattern<'_>) -> Option<oxc_str::CompactStr> {
    match pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.to_compact_str()),
        BindingPattern::AssignmentPattern(ap) => binding_pattern_name(&ap.left),
        BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_) => None,
    }
}

pub(crate) fn collect_binding_names(pattern: &BindingPattern<'_>, out: &mut Vec<Atom>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(Atom::from(id.name.as_str())),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for pattern in arr.elements.iter().flatten() {
                collect_binding_names(pattern, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(ap) => collect_binding_names(&ap.left, out),
    }
}

pub(crate) fn directives_have_use_strict(directives: &[Directive<'_>]) -> bool {
    directives
        .iter()
        .any(|d| d.directive.as_str() == "use strict")
}

pub(crate) fn body_has_use_strict(body: Option<&FunctionBody<'_>>) -> bool {
    body.is_some_and(|b| directives_have_use_strict(&b.directives))
}

pub(crate) fn validate_unique_param_bindings(
    senv: &mut SkeletonEnv,
    params: &FormalParameters<'_>,
    strict: bool,
) {
    let non_simple = params.rest.is_some()
        || params.items.iter().any(|param| {
            param.initializer.is_some()
                || !matches!(param.pattern, BindingPattern::BindingIdentifier(_))
        });
    if !strict && !non_simple {
        return;
    }
    let mut names: Vec<Atom> = Vec::new();
    for param in &params.items {
        collect_binding_names(&param.pattern, &mut names);
    }
    if let Some(rest) = &params.rest {
        collect_binding_names(&rest.rest.argument, &mut names);
    }
    let mut seen: std::collections::HashSet<Atom> = std::collections::HashSet::new();
    for name in &names {
        if !seen.insert(name.clone()) {
            senv.diagnostics.push(Diagnostic::error(
                "E0200",
                format!("parse error: duplicate parameter name `{name}`"),
                core_span_from_oxc(params.span),
            ));
        }
    }
}

impl SkeletonBuilder {
    pub(crate) fn build_params_and_locals(
        &mut self,
        senv: &mut SkeletonEnv,
        params: &FormalParameters<'_>,
        first_param_index: u32,
        type_param_map: Option<&TypeParamMap>,
        hints: Option<&crate::param_infer::ParamHints>,
        scope: Option<&crate::scope::BodyScope>,
    ) -> (Vec<HirParam>, Vec<(Atom, TypeId, HirExpr)>) {
        let items = &params.items;
        let mut params_out = Vec::with_capacity(items.len() + usize::from(params.rest.is_some()));
        let mut extra_locals: Vec<(Atom, TypeId, HirExpr)> = Vec::new();
        for (offset, param) in items.iter().enumerate() {
            let ty = self.resolve_param_ty(senv, param, type_param_map, hints, scope);
            let index = first_param_index.saturating_add(u32::try_from(offset).unwrap_or(u32::MAX));
            let name = binding_pattern_name(&param.pattern);
            let has_default = param.initializer.is_some() && name.is_some();
            if param.initializer.is_some() && name.is_none() {
                senv.report_unwalked(
                    "a default value on a destructured parameter is not supported by the AOT \
                     target; the default is ignored and the argument stays required",
                    param.span,
                );
            }
            let default_name = name.clone();
            if has_default {
                if param.optional {
                    senv.diagnostics.push(Diagnostic::error(
                        "E0200",
                        "parse error: a parameter cannot have both a question mark and an \
                         initializer; use `x: T = <default>` (the argument becomes optional)",
                        core_span_from_oxc(param.span),
                    ));
                }
                let abi_ty = wrap_optional_param(senv.types, ty);
                params_out.push(HirParam {
                    id: LocalId::from_raw(index),
                    name: default_name
                        .clone()
                        .map_or_else(|| Atom::from("_"), Atom::from),
                    ty: abi_ty,
                    optional: true,
                    rest: false,
                });
            } else if let Some(name) = name {
                params_out.push(HirParam {
                    id: LocalId::from_raw(index),
                    name: Atom::from(name),
                    ty,
                    optional: param.optional,
                    rest: false,
                });
            } else {
                params_out.push(HirParam {
                    id: LocalId::from_raw(index),
                    name: Atom::from("_"),
                    ty,
                    optional: param.optional,
                    rest: false,
                });
                let span = core_span_from_oxc(param.span);
                let base = HirExpr::Local {
                    id: LocalId::from_raw(index),
                    ty,
                    span,
                };
                destructure(senv, &param.pattern, &base, ty, span, &mut extra_locals);
            }
        }
        if let Some(rest) = &params.rest {
            let offset = u32::try_from(items.len()).unwrap_or(u32::MAX);
            let index = first_param_index.saturating_add(offset);
            let ty = self.resolve_rest_param_ty(senv, rest, type_param_map, scope);
            let name = if let BindingPattern::BindingIdentifier(id) = &rest.rest.argument {
                Atom::from(id.name.as_str())
            } else {
                senv.report_unsupported(
                    "E0500",
                    "a destructured rest parameter (`...{a}` or `...[a]`) is not supported in \
                     this AOT target; bind a plain name and destructure the array in the body",
                    rest.span,
                );
                Atom::from("_")
            };
            params_out.push(HirParam {
                id: LocalId::from_raw(index),
                name,
                ty,
                optional: false,
                rest: true,
            });
        }
        (params_out, extra_locals)
    }

    fn resolve_rest_param_ty(
        &mut self,
        senv: &mut SkeletonEnv,
        rest: &oxc_ast::ast::FormalParameterRest<'_>,
        type_param_map: Option<&TypeParamMap>,
        scope: Option<&crate::scope::BodyScope>,
    ) -> TypeId {
        if rest.type_annotation.is_none() {
            let subject = match binding_pattern_name(&rest.rest.argument) {
                Some(name) => format!("rest parameter `{name}`"),
                None => "rest parameter".to_string(),
            };
            senv.diagnostics.push(Diagnostic::error(
                "E0405",
                format!(
                    "{subject} has no type annotation; strict AOT mode requires an explicit array \
                     type (`...rest: T[]`)"
                ),
                core_span_from_oxc(rest.span),
            ));
            return senv.error_ty();
        }
        let ann = rest.type_annotation.as_deref();
        let ty = match type_param_map {
            Some(map) => self.resolve_ts_type_from_annotation_with_params_in_scope(
                senv,
                ann,
                Some(map),
                scope,
            ),
            None => self.resolve_ts_type_from_annotation_in_scope(senv, ann, scope),
        };
        let annotated_is_array = matches!(
            senv.types.resolve(ty),
            Some(Type::Array { .. } | Type::Error)
        );
        if annotated_is_array {
            ty
        } else {
            senv.diagnostics.push(Diagnostic::error(
                "E0405",
                "a rest parameter must be declared with an array type (`...rest: T[]`); the \
                 remaining arguments are collected into that array",
                core_span_from_oxc(rest.span),
            ));
            senv.error_ty()
        }
    }

    fn resolve_param_ty(
        &mut self,
        senv: &mut SkeletonEnv,
        param: &FormalParameter<'_>,
        type_param_map: Option<&TypeParamMap>,
        hints: Option<&crate::param_infer::ParamHints>,
        scope: Option<&crate::scope::BodyScope>,
    ) -> TypeId {
        if param.type_annotation.is_none() {
            if let Some(name) = binding_pattern_name(&param.pattern)
                && let Some(ty) = hints.and_then(|hints| hints.get(name.as_str()).copied())
            {
                return if param.optional {
                    wrap_optional_param(senv.types, ty)
                } else {
                    ty
                };
            }
            let subject = match binding_pattern_name(&param.pattern) {
                Some(name) => format!("parameter `{name}`"),
                None => "parameter".to_string(),
            };
            senv.diagnostics.push(Diagnostic::error(
                "E0405",
                format!(
                    "{subject} has no type annotation; strict AOT mode requires an explicit type"
                ),
                core_span_from_oxc(param.span),
            ));
            return senv.error_ty();
        }
        let ann = param.type_annotation.as_deref();
        let ty = match type_param_map {
            Some(map) => self.resolve_ts_type_from_annotation_with_params_in_scope(
                senv,
                ann,
                Some(map),
                scope,
            ),
            None => self.resolve_ts_type_from_annotation_in_scope(senv, ann, scope),
        };
        if param.optional {
            wrap_optional_param(senv.types, ty)
        } else {
            ty
        }
    }
}

pub(crate) fn wrap_optional_param(types: &mut TypeTable, ty: TypeId) -> TypeId {
    types.intern(&Type::Optional {
        inner: ty,
        nullish: NullishKinds::UNDEFINED_ONLY,
    })
}

pub(crate) fn with_undefined(types: &mut TypeTable, ty: TypeId) -> TypeId {
    match types.resolve(ty).cloned() {
        Some(Type::Optional { inner, nullish }) => types.intern(&Type::Optional {
            inner,
            nullish: NullishKinds {
                null: nullish.null,
                undefined: true,
            },
        }),
        None | Some(Type::Error | Type::Void | Type::Null) => ty,
        Some(_) => wrap_optional_param(types, ty),
    }
}

fn destructure(
    senv: &mut SkeletonEnv,
    pattern: &BindingPattern<'_>,
    base: &HirExpr,
    base_ty: TypeId,
    span: CoreSpan,
    out: &mut Vec<(Atom, TypeId, HirExpr)>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            let name = Atom::from(id.name.to_compact_str());
            if !out
                .iter()
                .any(|(existing, _, _)| existing.as_str() == name.as_str())
            {
                out.push((name, base_ty, base.clone()));
            }
        }
        BindingPattern::AssignmentPattern(ap) => {
            senv.diagnostics.push(Diagnostic::warning(
                "P0016",
                "default values in destructured parameters are not supported in this AOT \
                 target and are ignored; the default expression is not evaluated",
                core_span_from_oxc(ap.span),
            ));
            destructure(senv, &ap.left, base, base_ty, span, out);
        }
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                if prop.computed {
                    continue;
                }
                let Some(key) = prop.key.static_name() else {
                    continue;
                };
                let field_name = Atom::from(key.as_ref());
                let owner = match senv.types.resolve(base_ty) {
                    Some(Type::Optional { inner, .. }) => *inner,
                    _ => base_ty,
                };
                let field_ty = struct_field_ty(senv, owner, field_name.as_str())
                    .unwrap_or_else(|| senv.error_ty());
                let field = HirExpr::Field {
                    owner: Box::new(base.clone()),
                    field: FieldId::from_raw(0),
                    field_name,
                    ty: field_ty,
                    span,
                };
                destructure(senv, &prop.value, &field, field_ty, span, out);
            }
            if let Some(rest) = &obj.rest {
                declare_rest_binding(senv, &rest.argument, base, base_ty, span, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            let element_ty = match senv.types.resolve(base_ty) {
                Some(Type::Array { element }) => *element,
                _ => senv.error_ty(),
            };
            for (i, element) in arr.elements.iter().enumerate() {
                let Some(element) = element else {
                    continue;
                };
                let index = HirExpr::Index {
                    owner: Box::new(base.clone()),
                    index: Box::new(HirExpr::Int(
                        i128::try_from(i).unwrap_or(i128::from(i64::MAX)),
                        span,
                    )),
                    ty: element_ty,
                    span,
                };
                destructure(senv, element, &index, element_ty, span, out);
            }
            if let Some(rest) = &arr.rest {
                declare_rest_binding(senv, &rest.argument, base, base_ty, span, out);
            }
        }
    }
}

fn declare_rest_binding(
    senv: &mut SkeletonEnv,
    pattern: &BindingPattern<'_>,
    base: &HirExpr,
    base_ty: TypeId,
    span: CoreSpan,
    out: &mut Vec<(Atom, TypeId, HirExpr)>,
) {
    senv.diagnostics.push(Diagnostic::warning(
        "P0015",
        "rest elements in destructuring are not supported in this AOT target; the rest \
         binding aliases the whole destructured value (it still includes the destructured \
         keys and shares storage with the source)",
        span,
    ));
    let owner_ty = match senv.types.resolve(base_ty) {
        Some(Type::Optional { inner, .. }) => *inner,
        _ => base_ty,
    };
    destructure(senv, pattern, base, owner_ty, span, out);
}

pub(crate) fn struct_field_ty(senv: &SkeletonEnv, owner_ty: TypeId, name: &str) -> Option<TypeId> {
    fn walk(decls: &[HirDecl], owner_ty: TypeId, name: &str) -> Option<TypeId> {
        for decl in decls {
            match decl {
                HirDecl::Class(c) => {
                    if (c.ty == owner_ty || c.pre_pass_ty == Some(owner_ty))
                        && let Some(field) = c.fields.iter().find(|f| f.name.as_str() == name)
                    {
                        return Some(field.ty);
                    }
                }
                HirDecl::Namespace { members, .. } => {
                    if let Some(ty) = walk(members, owner_ty, name) {
                        return Some(ty);
                    }
                }
                _ => {}
            }
        }
        None
    }
    walk(&senv.program.declarations, owner_ty, name)
}
pub(crate) fn source_type_for(name: &str, module: bool) -> SourceType {
    SourceType::from_path(name).map_or_else(
        |_| {
            let mut s = SourceType::default().with_typescript(true);
            if module {
                s = s.with_module(true);
            }
            s
        },
        |s| if module { s.with_module(true) } else { s },
    )
}

pub(crate) fn core_span_from_oxc(span: OxcSpan) -> CoreSpan {
    CoreSpan::new(span.start, span.end)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReturnInference {
    Inferred(TypeId),
    Void,
    Unknown,
}

#[derive(Default)]
struct ReturnScan {
    returns: Vec<TypeId>,
    value_returns: bool,
    bare_return: bool,
    unknown: bool,
}

pub(crate) fn infer_function_return_ty(
    stmts: &[HirStmt],
    types: &mut TypeTable,
    program: &HirProgram,
) -> ReturnInference {
    let mut scan = ReturnScan::default();
    collect_return_tys_slice(stmts, types, program, &mut scan);
    if scan.unknown || (scan.value_returns && scan.bare_return) {
        return ReturnInference::Unknown;
    }
    if !scan.value_returns {
        return ReturnInference::Void;
    }
    if !stmts.last().is_some_and(HirStmt::is_terminal) {
        return ReturnInference::Unknown;
    }
    let first = scan.returns[0];
    if scan.returns.iter().all(|ty| *ty == first) {
        ReturnInference::Inferred(first)
    } else {
        ReturnInference::Unknown
    }
}

fn return_expr_ty(expr: &HirExpr, types: &mut TypeTable, program: &HirProgram) -> Option<TypeId> {
    if let Some(literal) = crate::expr::literal_hir_ty(types, expr) {
        return Some(literal);
    }
    if !expr.has_static_type() {
        return None;
    }
    let ty = expr.ty();
    match types.resolve(ty) {
        None | Some(Type::Error) => {
            let declared = match expr {
                HirExpr::Call { callee, .. } => callee_declared_ret(callee, program),
                HirExpr::Global { name, .. } => global_declared_ty(name, program),
                _ => None,
            };
            declared.and_then(|declared| match types.resolve(declared) {
                None | Some(Type::Error) => None,
                Some(_) => Some(declared),
            })
        }
        Some(_) => Some(ty),
    }
}

fn callee_declared_ret(callee: &HirCallee, program: &HirProgram) -> Option<TypeId> {
    let HirCallee::Indirect(inner) = callee else {
        return None;
    };
    let HirExpr::Global { name, .. } = inner.as_ref() else {
        return None;
    };
    program.find_function_by_name(name).map(|f| f.ret)
}

fn global_declared_ty(name: &Atom, program: &HirProgram) -> Option<TypeId> {
    fn scan(decls: &[HirDecl], name: &Atom) -> Option<TypeId> {
        for decl in decls {
            match decl {
                HirDecl::Global {
                    name: decl_name,
                    ty,
                    ..
                } if decl_name == name => {
                    return Some(*ty);
                }
                HirDecl::Namespace { members, .. } => {
                    if let Some(ty) = scan(members, name) {
                        return Some(ty);
                    }
                }
                _ => {}
            }
        }
        None
    }
    scan(&program.declarations, name)
}

fn collect_return_tys_slice(
    stmts: &[HirStmt],
    types: &mut TypeTable,
    program: &HirProgram,
    scan: &mut ReturnScan,
) {
    for stmt in stmts {
        collect_return_tys(stmt, types, program, scan);
    }
}

fn collect_return_tys(
    stmt: &HirStmt,
    types: &mut TypeTable,
    program: &HirProgram,
    scan: &mut ReturnScan,
) {
    match stmt {
        HirStmt::Return { value: Some(expr) } => match expr {
            HirExpr::Undefined(_) | HirExpr::Unit(_) => scan.bare_return = true,
            HirExpr::Null(_) => {
                scan.value_returns = true;
                let null_ty = types.intern(&Type::Null);
                scan.returns.push(null_ty);
            }
            _ => {
                scan.value_returns = true;
                let Some(ty) = return_expr_ty(expr, types, program) else {
                    scan.unknown = true;
                    return;
                };
                scan.returns.push(ty);
            }
        },
        HirStmt::Return { value: None } => scan.bare_return = true,
        HirStmt::Block(stmts) => collect_return_tys_slice(stmts, types, program, scan),
        HirStmt::If {
            then, otherwise, ..
        } => {
            collect_return_tys(then, types, program, scan);
            if let Some(otherwise) = otherwise {
                collect_return_tys(otherwise, types, program, scan);
            }
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => collect_return_tys(body, types, program, scan),
        HirStmt::Switch { cases, .. } => {
            for case in cases {
                collect_return_tys_slice(&case.body, types, program, scan);
            }
        }
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            collect_return_tys(body, types, program, scan);
            if let Some(catch) = catch {
                collect_return_tys(&catch.body, types, program, scan);
            }
            if let Some(finally) = finally {
                collect_return_tys(finally, types, program, scan);
            }
        }
        _ => {}
    }
}
