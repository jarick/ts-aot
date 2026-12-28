use std::collections::{HashMap, HashSet};

use oxc_ast::ast::{
    Class, Declaration, Expression, Function, MemberExpression, MethodDefinitionKind, Program,
    TSType, TSTypeName, match_member_expression,
};
use oxc_span::GetSpan;
use oxc_syntax::operator::UnaryOperator;
use ts_aot_core::{
    Atom, Diagnostic, FieldId, GenericParamId, LocalId, NullishKinds, Severity, Span as CoreSpan,
    Type, TypeId, TypeTable,
};
use ts_aot_ir_hir::{
    Completion, HirBinaryOp, HirCallee, HirCatchClause, HirClass, HirDecl, HirEnumVariant, HirExpr,
    HirField, HirFunction, HirParam, HirProgram, HirStmt, HirSwitchCase, HirUnaryOp, Visitor,
    VisitorMut, walk_expr, walk_expr_mut, walk_stmt,
};

use crate::body::FunctionBodyInput;
use crate::scope::{BodyScope, ClassLookup};
use crate::skeleton::{
    CaptureRecord, ClassCaptureFields, PrivateClassFrame, PrivateMember, SkeletonBuilder,
    SkeletonEnv, StaticMethodCapture, SwitchCaseEventKind, TlaMainItem, private_member_hir_name,
    rust_ident_escape,
};
use crate::type_resolver::reference::TypeLookup;
use crate::type_resolver::{TypeParamMap, resolve_simple_type};
use crate::util::{binding_pattern_name, core_span_from_oxc};

const TYPE_RESOLUTION_FAILURE_CODE: &str = "E0400";

pub(crate) const RETURN_TYPE_INFERENCE_CODE: &str = "E0415";
const UNSUPPORTED_DECL_CODE: &str = "E0300";
const COMPUTED_CLASS_KEY_MESSAGE: &str =
    "a computed class field key is not supported; declare the field with a literal name";
const STATIC_CAPTURE_PARAM_BASE: u32 = 0x1000_0000;
const CLOSURE_CAPTURE_LOCAL_BASE: u32 = 0x1000_8000;
const FIELD_INIT_RECEIVER_ID: u32 = 0x2000_0000;
const OBJECT_TOKEN_BASE: u32 = 0x3000_0000;
const MIN_TYPE_ASSERTION_CLAUSE_LEN: u32 = 5;
const ARRAY_CONCAT_RUNTIME: &str = "__ts_aot_array_concat";

fn object_token(expr: &HirExpr) -> LocalId {
    LocalId::from_raw(OBJECT_TOKEN_BASE | (expr.span().start & 0x0fff_ffff))
}

fn static_capture_param_id(index: usize) -> LocalId {
    LocalId::from_raw(STATIC_CAPTURE_PARAM_BASE.saturating_add(u32::try_from(index).unwrap_or(0)))
}

fn closure_capture_local_id(index: usize) -> LocalId {
    LocalId::from_raw(CLOSURE_CAPTURE_LOCAL_BASE.saturating_add(u32::try_from(index).unwrap_or(0)))
}

fn member_chain_root(expr: &HirExpr) -> &HirExpr {
    let mut current = expr;
    loop {
        match current {
            HirExpr::Field { owner, .. } | HirExpr::Index { owner, .. } => current = owner.as_ref(),
            _ => return current,
        }
    }
}

fn is_mutable_reference_type(types: &TypeTable, ty: TypeId) -> bool {
    match types.resolve(ty) {
        Some(
            Type::Struct { .. }
            | Type::Array { .. }
            | Type::Date
            | Type::WeakMap { .. }
            | Type::WeakSet { .. }
            | Type::WeakRef { .. }
            | Type::ArrayBuffer,
        ) => true,
        Some(Type::Optional { inner, .. }) => is_mutable_reference_type(types, *inner),
        Some(Type::Union { variants }) => variants
            .iter()
            .any(|variant| is_mutable_reference_type(types, *variant)),
        _ => false,
    }
}

fn mutation_root_entry(root: &HirExpr) -> Option<(Option<LocalId>, Option<String>)> {
    match root {
        HirExpr::Local { id, .. } => Some((Some(*id), None)),
        HirExpr::Global { name, .. } => Some((None, Some(name.as_str().to_owned()))),
        _ => None,
    }
}

fn mutation_matches_entry(
    id: Option<LocalId>,
    name: Option<&str>,
    span: CoreSpan,
    binding: Option<LocalId>,
    source: &Atom,
    exempt: &[(String, CoreSpan)],
) -> bool {
    (binding.is_some_and(|binding| id == Some(binding)) || name == Some(source.as_str()))
        && !exempt.iter().any(|(exempt_name, exempt_span)| {
            exempt_name.as_str() == source.as_str() && *exempt_span == span
        })
}

fn iter_definitely_non_empty(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::ArrayLiteral { elements, .. } => !elements.is_empty(),
        HirExpr::String(value, _) => !value.as_str().is_empty(),
        _ => false,
    }
}

fn is_loop_stmt(stmt: &HirStmt) -> bool {
    matches!(
        stmt,
        HirStmt::While { .. }
            | HirStmt::DoWhile { .. }
            | HirStmt::ForOf { .. }
            | HirStmt::ForAwaitOf { .. }
            | HirStmt::ForIn { .. }
    )
}

fn loop_identity(stmt: &HirStmt) -> u32 {
    match stmt {
        HirStmt::While { cond, .. } | HirStmt::DoWhile { cond, .. } => cond.span().start,
        HirStmt::ForOf { iter, .. }
        | HirStmt::ForAwaitOf { iter, .. }
        | HirStmt::ForIn { iter, .. } => iter.span().start,
        HirStmt::Block(_)
        | HirStmt::Let { .. }
        | HirStmt::Expr { .. }
        | HirStmt::If { .. }
        | HirStmt::Switch { .. }
        | HirStmt::Return { .. }
        | HirStmt::Break { .. }
        | HirStmt::Continue { .. }
        | HirStmt::Throw { .. }
        | HirStmt::Try { .. }
        | HirStmt::Decl(_) => 0,
    }
}

fn collect_for_header_writes(
    stmts: &[oxc_ast::ast::Statement<'_>],
    out: &mut Vec<(String, CoreSpan)>,
) {
    use oxc_ast::ast::{ForStatementInit, Statement, VariableDeclarationKind};
    for stmt in stmts {
        match stmt {
            Statement::BlockStatement(block) => collect_for_header_writes(&block.body, out),
            Statement::IfStatement(it) => {
                collect_for_header_writes(std::slice::from_ref(&it.consequent), out);
                if let Some(alternate) = &it.alternate {
                    collect_for_header_writes(std::slice::from_ref(alternate), out);
                }
            }
            Statement::WhileStatement(while_stmt) => {
                collect_for_header_writes(std::slice::from_ref(&while_stmt.body), out);
            }
            Statement::DoWhileStatement(do_stmt) => {
                collect_for_header_writes(std::slice::from_ref(&do_stmt.body), out);
            }
            Statement::ForStatement(for_stmt) => {
                if let Some(update) = &for_stmt.update
                    && let Some(ForStatementInit::VariableDeclaration(decl)) = &for_stmt.init
                    && matches!(
                        decl.kind,
                        VariableDeclarationKind::Let | VariableDeclarationKind::Const
                    )
                {
                    let span = core_span_from_oxc(update.span());
                    for declarator in &decl.declarations {
                        if let Some(name) = binding_pattern_name(&declarator.id) {
                            out.push((name.to_string(), span));
                        }
                    }
                }
                collect_for_header_writes(std::slice::from_ref(&for_stmt.body), out);
            }
            Statement::ForInStatement(for_stmt) => {
                collect_for_header_writes(std::slice::from_ref(&for_stmt.body), out);
            }
            Statement::ForOfStatement(for_stmt) => {
                collect_for_header_writes(std::slice::from_ref(&for_stmt.body), out);
            }
            Statement::SwitchStatement(switch_stmt) => {
                for case in &switch_stmt.cases {
                    collect_for_header_writes(&case.consequent, out);
                }
            }
            Statement::TryStatement(try_stmt) => {
                collect_for_header_writes(&try_stmt.block.body, out);
                if let Some(handler) = &try_stmt.handler {
                    collect_for_header_writes(&handler.body.body, out);
                }
                if let Some(finalizer) = &try_stmt.finalizer {
                    collect_for_header_writes(&finalizer.body, out);
                }
            }
            Statement::LabeledStatement(labeled) => {
                collect_for_header_writes(std::slice::from_ref(&labeled.body), out);
            }
            _ => {}
        }
    }
}

impl SkeletonEnv<'_> {
    pub(crate) fn report_unsupported(
        &mut self,
        code: &'static str,
        message: &str,
        span: oxc_span::Span,
    ) {
        self.diagnostics
            .push(Diagnostic::error(code, message, core_span_from_oxc(span)));
    }

    pub(crate) fn report_unsupported_warning(
        &mut self,
        code: &'static str,
        message: &str,
        span: oxc_span::Span,
    ) {
        self.diagnostics
            .push(Diagnostic::warning(code, message, core_span_from_oxc(span)));
    }

    pub(crate) fn resolve_superclass_name(&mut self, expr: &Expression<'_>) -> Option<Atom> {
        match expr {
            Expression::Identifier(id) => Some(Atom::from(id.name.as_str())),
            match_member_expression!(Expression) => {
                if let Some(s) = expr.as_member_expression().and_then(|m| match m {
                    MemberExpression::StaticMemberExpression(s) => Some(s),
                    _ => None,
                }) {
                    Some(Atom::from(s.property.name.as_str()))
                } else {
                    self.report_unsupported_warning(
                        UNSUPPORTED_DECL_CODE,
                        "extends must be an identifier or static member access expression; \
                         the class is lowered without its parent",
                        expr.span(),
                    );
                    None
                }
            }
            other => {
                self.report_unsupported_warning(
                    UNSUPPORTED_DECL_CODE,
                    "extends must be an identifier or static member access expression; \
                     the class is lowered without its parent",
                    other.span(),
                );
                None
            }
        }
    }

    pub(crate) fn handle_enum(&mut self, e: &oxc_ast::ast::TSEnumDeclaration<'_>) {
        let name = Atom::from(e.id.name.as_str());
        let variants = e
            .body
            .members
            .iter()
            .map(|m| HirEnumVariant {
                name: match &m.id {
                    oxc_ast::ast::TSEnumMemberName::Identifier(ident) => {
                        Atom::from(ident.name.as_str())
                    }
                    oxc_ast::ast::TSEnumMemberName::String(lit) => Atom::from(lit.value.as_str()),
                    oxc_ast::ast::TSEnumMemberName::ComputedString(_)
                    | oxc_ast::ast::TSEnumMemberName::ComputedTemplateString(_) => Atom::from(""),
                },
                value: None,
            })
            .collect();
        self.program.push_decl(HirDecl::Enum { name, variants });
    }

    pub(crate) fn handle_interface(&mut self, i: &oxc_ast::ast::TSInterfaceDeclaration<'_>) {
        let name = Atom::from(i.id.name.as_str());
        self.program.push_decl(HirDecl::Interface { name });
    }
}

impl SkeletonBuilder {
    pub(crate) fn walk_declaration(&mut self, senv: &mut SkeletonEnv, decl: &Declaration<'_>) {
        match decl {
            Declaration::FunctionDeclaration(f) => {
                let span = CoreSpan::new(f.span.start, f.span.end);
                let hir_fn = self.build_function(senv, f, false);
                self.top_level_function_spans
                    .insert(hir_fn.name.clone(), span);
                senv.program
                    .push_decl(ts_aot_ir_hir::HirDecl::Function(hir_fn));
            }
            Declaration::ClassDeclaration(c) => {
                let hir_class = self.build_class(senv, c, true, true, None);
                let mut scratch = BodyScope::new(0);
                self.walk_local_class_field_inits(senv, c, hir_class.ty, &mut scratch);
                senv.program
                    .push_decl(ts_aot_ir_hir::HirDecl::Class(hir_class));
            }
            Declaration::TSTypeAliasDeclaration(a) => {
                self.handle_type_alias(senv, a);
            }
            Declaration::TSEnumDeclaration(e) => {
                senv.handle_enum(e);
            }
            Declaration::TSInterfaceDeclaration(i) => {
                senv.handle_interface(i);
            }
            Declaration::VariableDeclaration(v) => {
                self.handle_variable_declaration(senv, v);
            }
            Declaration::TSModuleDeclaration(ns) => {
                if let Some(decl) = self.build_namespace_declaration(senv, ns) {
                    senv.program.push_decl(decl);
                }
            }
            Declaration::TSGlobalDeclaration(g) => {
                senv.report_unsupported(
                    UNSUPPORTED_DECL_CODE,
                    "a `declare global` block is type-only and emits no runtime object, so this \
                     AOT target cannot lower it",
                    g.span,
                );
            }
            Declaration::TSImportEqualsDeclaration(_) => {
                senv.report_unsupported(
                    UNSUPPORTED_DECL_CODE,
                    "TS import-equals declarations are not supported by foundation pass",
                    decl.span(),
                );
            }
        }
    }

    pub(crate) fn handle_export_named_declaration(
        &mut self,
        senv: &mut SkeletonEnv,
        decl: &Declaration<'_>,
    ) {
        match decl {
            Declaration::FunctionDeclaration(f) => {
                let name = Atom::from(f.id.as_ref().map_or("", |id| id.name.as_str()));
                let hir_fn = self.build_function(senv, f, true);
                if f.id.is_none() {
                    senv.report_unsupported(
                        UNSUPPORTED_DECL_CODE,
                        "exported function declaration must have a name",
                        decl.span(),
                    );
                }
                senv.program
                    .push_decl(ts_aot_ir_hir::HirDecl::Function(hir_fn));
                if !name.as_str().is_empty() {
                    senv.record_export(name.as_str());
                }
            }
            Declaration::ClassDeclaration(c) => {
                let name = Atom::from(c.id.as_ref().map_or("", |id| id.name.as_str()));
                let hir_class = self.build_class(senv, c, true, true, None);
                let mut scratch = BodyScope::new(0);
                self.walk_local_class_field_inits(senv, c, hir_class.ty, &mut scratch);
                senv.program
                    .push_decl(ts_aot_ir_hir::HirDecl::Class(hir_class));
                if !name.as_str().is_empty() {
                    senv.record_export(name.as_str());
                }
            }
            Declaration::TSTypeAliasDeclaration(a) => {
                let name = a.id.name.as_str().to_string();
                self.handle_type_alias(senv, a);
                senv.record_export(&name);
            }
            Declaration::TSEnumDeclaration(e) => {
                let name = e.id.name.as_str().to_string();
                senv.handle_enum(e);
                senv.record_export(&name);
            }
            Declaration::TSInterfaceDeclaration(i) => {
                let name = i.id.name.as_str().to_string();
                senv.handle_interface(i);
                senv.record_export(&name);
            }
            Declaration::VariableDeclaration(v) => {
                for declarator in &v.declarations {
                    if let Some(ident) = binding_pattern_name(&declarator.id) {
                        senv.record_export(ident.as_str());
                    }
                }
                self.handle_variable_declaration(senv, v);
            }
            Declaration::TSModuleDeclaration(ns) => {
                let name = match &ns.id {
                    oxc_ast::ast::TSModuleDeclarationName::Identifier(id) => {
                        Some(id.name.as_str().to_owned())
                    }
                    oxc_ast::ast::TSModuleDeclarationName::StringLiteral(_) => None,
                };
                if let Some(decl) = self.build_namespace_declaration(senv, ns) {
                    senv.program.push_decl(decl);
                }
                if let Some(name) = name {
                    senv.record_export(&name);
                }
            }
            _ => senv.report_unsupported(
                UNSUPPORTED_DECL_CODE,
                "exported declaration form is not supported",
                decl.span(),
            ),
        }
    }

    pub(crate) fn build_function(
        &mut self,
        senv: &mut SkeletonEnv,
        func: &Function<'_>,
        is_exported: bool,
    ) -> HirFunction {
        let name = func
            .id
            .as_ref()
            .map_or_else(|| Atom::from(""), |id| Atom::from(id.name.as_str()));

        let (type_param_ids, type_param_map) = build_type_param_context(
            senv.types,
            &mut self.next_generic_param,
            func.type_parameters.as_deref(),
        );

        let strict = self.strict || crate::util::body_has_use_strict(func.body.as_deref());
        crate::util::validate_unique_param_bindings(senv, &func.params, strict);
        let prev_strict = self.strict;
        self.strict = strict;

        let ret = if func.return_type.is_some() {
            if func.generator {
                self.resolve_generator_ret_ty(
                    senv,
                    func.return_type.as_deref(),
                    Some(&type_param_map),
                    func.r#async,
                )
            } else {
                self.resolve_ts_type_from_annotation_with_params(
                    senv,
                    func.return_type.as_deref(),
                    Some(&type_param_map),
                )
            }
        } else {
            senv.error_ty()
        };
        let ret_hint = crate::param_infer::return_hint_ty(
            senv,
            func.return_type.is_some().then_some(ret),
            func.r#async,
            func.generator,
        );
        let hints = Self::infer_param_hints(
            senv,
            func.body.as_deref(),
            &func.params.items,
            ret_hint,
            None,
            false,
            None,
        );
        let (params, extra_locals) = self.build_params_and_locals(
            senv,
            &func.params,
            0,
            Some(&type_param_map),
            Some(&hints),
            None,
        );

        self.type_param_stack.push(type_param_map.clone());
        let (body, _) = self.walk_function_body(
            senv,
            &FunctionBodyInput {
                body: func.body.as_deref(),
                params: &params,
                extra_locals: &extra_locals,
                items: &func.params.items,
                item_offset: 0,
                param_base: 0,
                outer_classes: None,
            },
            func.generator,
            false,
            true,
        );
        self.type_param_stack.pop();
        self.strict = prev_strict;

        report_calls_of_values_that_are_not_callable(senv, &body);

        let ret = if func.return_type.is_none() {
            Self::infer_or_report_return_ty(
                &body,
                core_span_from_oxc(func.span()),
                func.r#async,
                func.generator,
                senv,
            )
        } else if func.generator {
            ret
        } else {
            crate::expr::widen_absent_optional_return(ret, &body, senv.types)
        };

        HirFunction {
            name,
            params,
            ret,
            throws: None,
            body,
            is_async: func.r#async,
            is_generator: func.generator,
            is_exported,
            type_params: type_param_ids,
            async_info: None,
        }
    }

    pub(crate) fn build_class(
        &mut self,
        senv: &mut SkeletonEnv,
        class: &Class<'_>,
        reuse: bool,
        top_level: bool,
        mut scope: Option<&mut BodyScope>,
    ) -> HirClass {
        let name = class
            .id
            .as_ref()
            .map_or_else(|| Atom::from(""), |id| Atom::from(id.name.as_str()));

        let ty = if reuse && let Some(pre_ty) = self.class_types.get(name.as_str()).copied() {
            pre_ty
        } else {
            let struct_id = ts_aot_core::StructId::from_raw(self.next_class_struct_id);
            self.next_class_struct_id = self.next_class_struct_id.saturating_add(1);
            senv.types.intern(&Type::Struct { id: struct_id })
        };
        let prior_binding = self.class_types.insert(name.as_str().to_owned(), ty);
        let saved_own_class_ty = self.current_class_ty.replace(ty);
        self.private_class_stack.push(PrivateClassFrame {
            ty,
            class_name: name.clone(),
            members: collect_private_members(class, ty),
        });
        self.register_static_fields(senv, class, ty, scope.as_deref());

        let (class_type_param_ids, class_type_param_map) = build_type_param_context(
            senv.types,
            &mut self.next_generic_param,
            class.type_parameters.as_deref(),
        );

        let already_processed = senv.program.class_field_inits.contains_key(&ty);
        let mut fields: Vec<HirField> =
            if let Some(cached) = senv.program.class_fields.get(&ty).cloned() {
                cached
            } else {
                let computed = self.collect_class_fields(
                    senv,
                    class,
                    ty,
                    Some(&class_type_param_map),
                    scope.as_deref(),
                );
                senv.program.class_fields.insert(ty, computed.clone());
                computed
            };
        let mut field_inits: Vec<(Atom, HirExpr)> = Vec::new();
        let mut emitted_statics: HashSet<Atom> = HashSet::new();
        for element in &class.body.body {
            let oxc_ast::ast::ClassElement::PropertyDefinition(p) = element else {
                continue;
            };
            let field_name = self.lowered_class_key_hir_name(ty, &p.key);
            if p.r#static {
                if p.declare
                    && !field_name.as_ref().is_some_and(|field_name| {
                        self.static_field_globals
                            .get(&ty)
                            .is_some_and(|statics| statics.contains_key(field_name))
                    })
                {
                    continue;
                }
                let Some(field_name) = field_name else {
                    if !matches!(p.key, oxc_ast::ast::PropertyKey::PrivateIdentifier(_)) {
                        senv.report_unsupported(
                            UNSUPPORTED_DECL_CODE,
                            COMPUTED_CLASS_KEY_MESSAGE,
                            p.key.span(),
                        );
                    }
                    continue;
                };
                if !already_processed {
                    let is_redeclaration = !emitted_statics.insert(field_name.clone());
                    let field_ty = self
                        .static_field_globals
                        .get(&ty)
                        .and_then(|statics| statics.get(&field_name))
                        .map_or_else(|| senv.error_ty(), |(_, field_ty)| *field_ty);
                    let span = p.value.as_ref().map_or_else(
                        || core_span_from_oxc(p.span),
                        |value| core_span_from_oxc(value.span()),
                    );
                    let global = static_field_global_name(name.as_str(), field_name.as_str(), ty);
                    let literal = p
                        .value
                        .as_ref()
                        .and_then(|value| field_init_hir(value, Some(field_ty), senv.types, span));
                    let seedable = self.module
                        && (top_level || self.module_init_depth > 0)
                        && p.value.is_some();
                    let goes_to_module = is_redeclaration
                        || literal.is_none()
                        || matches!(literal, Some(HirExpr::String(..)));
                    let const_init = if is_redeclaration || goes_to_module || seedable {
                        None
                    } else {
                        literal.clone()
                    };
                    let module_init = if seedable {
                        match literal {
                            Some(value) => Some(value),
                            None => p
                                .value
                                .as_ref()
                                .map(|value| self.walk_top_level_init(senv, value)),
                        }
                    } else {
                        None
                    };
                    let mut class_value_init = false;
                    let module_init = match module_init {
                        Some(HirExpr::DefaultConstruct { .. }) => {
                            class_value_init = true;
                            senv.report_unsupported(
                                "E0419",
                                format!(
                                    "static field `{}.{}` holds a class value, which this target \
                                     cannot store in a static field; name the class directly",
                                    name.as_str(),
                                    field_name.as_str()
                                )
                                .as_str(),
                                span,
                            );
                            None
                        }
                        other => other,
                    };
                    if p.value.is_some()
                        && const_init.is_none()
                        && module_init.is_none()
                        && !class_value_init
                    {
                        senv.diagnostics.push(Diagnostic::warning(
                            "E0406",
                            format!(
                                "static field initializer for `{}.{}` is not supported here; the \
                                 field will default to its zero value",
                                name.as_str(),
                                field_name.as_str()
                            ),
                            span,
                        ));
                    }
                    if !is_redeclaration {
                        senv.program.push_decl(HirDecl::Global {
                            name: global.clone(),
                            ty: field_ty,
                            init: const_init,
                            inferred: false,
                        });
                    }
                    if let Some(value) = module_init {
                        self.tla_main_body
                            .push(TlaMainItem::Expr(HirExpr::Assignment {
                                target: Box::new(HirExpr::Global {
                                    name: global,
                                    ty: field_ty,
                                    span,
                                }),
                                value: Box::new(value),
                                ty: field_ty,
                                span,
                            }));
                    }
                }
                continue;
            }
            let field_name = field_name.unwrap_or_else(|| Atom::from(""));
            let Some(value) = &p.value else {
                continue;
            };
            let span = core_span_from_oxc(value.span());
            let field_ty = fields.iter().find(|f| f.name == field_name).map(|f| f.ty);
            let init = field_init_hir(value, field_ty, senv.types, span);
            match init {
                Some(init) => field_inits.push((field_name.clone(), init)),
                None => {
                    if let Expression::ClassExpression(class_expr) = value {
                        let holds_tag = field_ty
                            .is_some_and(|ty| matches!(senv.types.resolve(ty), Some(Type::I64)));
                        if already_processed {
                        } else if holds_tag {
                            let prebuilt = self
                                .class_value_fields
                                .get(&ty)
                                .and_then(|fields| fields.get(&field_name))
                                .and_then(|classes| classes.first().copied());
                            let class_ty = if let Some(class_ty) = prebuilt {
                                Some(class_ty)
                            } else {
                                let mut scratch = crate::scope::BodyScope::new(0);
                                let walk_scope = match scope.as_deref_mut() {
                                    Some(scope) => scope,
                                    None => &mut scratch,
                                };
                                let built =
                                    self.walk_class_expression(senv, class_expr, walk_scope);
                                match built {
                                    HirExpr::DefaultConstruct { ty: class_ty, .. } => {
                                        self.class_value_fields
                                            .entry(ty)
                                            .or_default()
                                            .entry(field_name.clone())
                                            .or_default()
                                            .push(class_ty);
                                        self.class_value_field_initials
                                            .entry(ty)
                                            .or_default()
                                            .entry(field_name.clone())
                                            .or_default()
                                            .push(class_ty);
                                        Some(class_ty)
                                    }
                                    _ => None,
                                }
                            };
                            if let Some(class_ty) = class_ty {
                                let tag = self.class_value_tag(class_ty);
                                let span = core_span_from_oxc(value.span());
                                field_inits.push((
                                    field_name.clone(),
                                    HirExpr::Int(i128::from(tag), span),
                                ));
                            }
                        } else {
                            senv.report_unsupported(
                                "E0419",
                                "a class value in an instance field is only supported when the \
                                 field has no type annotation, because the field stores the \
                                 class-value tag; drop the annotation, or name the class \
                                 directly at the use site",
                                value.span(),
                            );
                        }
                    }
                }
            }
        }
        let extends = class
            .super_class
            .as_ref()
            .and_then(|expr| Self::resolve_class_parent_name(senv, expr, scope.as_deref()));

        let own_method_names = collect_own_method_names(class, ty);
        let saved_own_method_names =
            std::mem::replace(&mut self.current_class_own_methods, own_method_names);
        let mut methods = Vec::new();
        let mut accessor_names = HashSet::new();
        let mut ordinary_names = HashSet::new();
        let capture_frame = scope
            .as_deref()
            .map(|scope| crate::expr::capture_type_map(scope, &HashMap::new()));
        if let Some(frame) = capture_frame.clone() {
            senv.capture_types.push(frame);
        }
        for element in &class.body.body {
            let oxc_ast::ast::ClassElement::MethodDefinition(md) = element else {
                continue;
            };
            let is_accessor = matches!(
                md.kind,
                MethodDefinitionKind::Get | MethodDefinitionKind::Set
            );
            let saved_super = std::mem::replace(&mut self.current_super_class, extends.clone());
            let func = self.build_method(senv, md, ty, &class_type_param_map, scope.as_deref());
            self.current_super_class = saved_super;
            if is_accessor {
                accessor_names.insert(func.name.clone());
            } else {
                ordinary_names.insert(func.name.clone());
            }
            methods.push(func);
        }
        if capture_frame.is_some() {
            senv.capture_types.pop();
        }
        self.class_accessor_names.insert(ty, accessor_names.clone());
        self.current_class_own_methods = saved_own_method_names;
        if let Some(scope) = scope.as_deref() {
            self.rewrite_local_class_method_captures(
                senv,
                ty,
                scope,
                &mut fields,
                &mut field_inits,
                &mut methods,
                already_processed,
            );
        }
        for colliding in accessor_names.intersection(&ordinary_names) {
            senv.diagnostics.push(Diagnostic::error(
                UNSUPPORTED_DECL_CODE,
                format!(
                    "class method `{name}` collides with the lowered HIR name of an accessor \
                     (`get`/`set`); rename the method or the accessor so their names stay distinct",
                    name = colliding.as_str()
                ),
                core_span_from_oxc(class.span),
            ));
        }

        if !already_processed {
            senv.program.class_field_inits.insert(ty, field_inits);
        }

        match prior_binding {
            Some(prior) => {
                self.class_types.insert(name.as_str().to_owned(), prior);
            }
            None => {
                self.class_types.remove(name.as_str());
            }
        }

        let hir_class = HirClass {
            name,
            ty,
            pre_pass_ty: None,
            fields,
            methods,
            extends,
            type_params: class_type_param_ids,
        };
        self.register_static_methods(senv, &hir_class, &hir_class.name.clone());
        self.private_class_stack.pop();
        self.current_class_ty = saved_own_class_ty;
        hir_class
    }

    pub(crate) fn walk_local_class_decl(
        &mut self,
        senv: &mut SkeletonEnv,
        class: &Class<'_>,
        out: &mut Vec<HirStmt>,
        scope: &mut BodyScope,
    ) {
        let Some(id) = class.id.as_ref() else {
            senv.report_unsupported(
                UNSUPPORTED_DECL_CODE,
                "a class declaration in a function body must be named",
                class.span,
            );
            return;
        };
        let name = Atom::from(id.name.as_str());
        for element in &class.body.body {
            let oxc_ast::ast::ClassElement::PropertyDefinition(p) = element else {
                continue;
            };
            if !p.r#static {
                continue;
            }
            let Some(value) = &p.value else {
                continue;
            };
            if crate::expr::static_field_initializer_is_supported(
                value,
                p.type_annotation.as_deref(),
            ) {
                continue;
            }
            senv.report_unsupported(
                "E0419",
                format!(
                    "the static field `{}.{}` of a class declared inside a function cannot be \
                     initialized here: a local class is lowered to one module-level global that is \
                     seeded before the function runs, so a non-literal initializer would silently \
                     become the field's zero value; move the class to the top level, make the \
                     initializer a literal, or drop the static field",
                    name.as_str(),
                    p.key
                        .static_name()
                        .map_or_else(|| "<computed>".to_owned(), std::borrow::Cow::into_owned)
                )
                .as_str(),
                value.span(),
            );
        }
        let mut hir_class = self.build_class(senv, class, false, false, Some(&mut *scope));
        let class_ty = hir_class.ty;
        self.walk_local_class_field_inits(senv, class, class_ty, scope);
        let unique = self.fresh_anon_class_name(senv);
        hir_class.name = unique.clone();
        self.register_static_methods(senv, &hir_class, &unique);
        senv.program.push_decl(HirDecl::Class(hir_class));
        let tag = self.class_value_tag(class_ty);
        let int_ty = senv.types.intern(&Type::I64);
        let span = core_span_from_oxc(class.span);
        let local = scope.declare(name.as_str(), int_ty);
        scope.declare_class(name.as_str(), class_ty, unique);
        self.class_value_locals.insert(local, vec![class_ty]);
        self.constant_int_locals.remove(&local);
        self.note_switch_case_declaration(local, &name, scope.depth(), SwitchCaseEventKind::Decl);
        out.push(HirStmt::Let {
            id: local,
            name,
            ty: int_ty,
            init: Some(HirExpr::Int(i128::from(tag), span)),
            narrowed: false,
            inferred: true,
        });
    }

    fn rewrite_local_class_method_captures(
        &mut self,
        senv: &mut SkeletonEnv,
        class_ty: TypeId,
        scope: &BodyScope,
        fields: &mut Vec<HirField>,
        field_inits: &mut Vec<(Atom, HirExpr)>,
        methods: &mut [HirFunction],
        already_processed: bool,
    ) {
        struct CaptureRewrite<'a> {
            scope: &'a BodyScope,
            class_ty: TypeId,
            is_static: bool,
            in_closure: bool,
            static_accessor: bool,
            closure_bindings: &'a HashMap<String, (LocalId, TypeId)>,
            outer_captured: &'a HashSet<String>,
            reference_names: &'a HashSet<String>,
            declared_fields: &'a HashSet<Atom>,
            captures: &'a mut Vec<(Atom, Atom, CoreSpan)>,
            static_params: &'a mut Vec<(Atom, StaticMethodCapture)>,
            closure_names: &'a mut Vec<(Atom, CoreSpan)>,
            touched: &'a mut Vec<Atom>,
            unsupported: Option<&'static str>,
            unsupported_source: Option<Atom>,
        }
        impl VisitorMut for CaptureRewrite<'_> {
            fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
                if let HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } =
                    expr
                    && let HirExpr::Global { name, .. } = target.as_ref()
                    && self.scope.type_of_visible(name.as_str()).is_some()
                {
                    self.unsupported = Some("write");
                    self.unsupported_source = Some(name.clone());
                    return;
                }
                if let HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } =
                    expr
                    && !matches!(target.as_ref(), HirExpr::Global { .. })
                    && let HirExpr::Global { name, .. } = member_chain_root(target)
                    && self.reference_names.contains(name.as_str())
                {
                    self.unsupported = Some("mutate");
                    self.unsupported_source = Some(name.clone());
                    return;
                }
                if let HirExpr::Unary {
                    op: HirUnaryOp::Delete,
                    expr: deleted,
                    ..
                } = expr
                    && let HirExpr::Global { name, .. } = member_chain_root(deleted)
                    && self.reference_names.contains(name.as_str())
                {
                    self.unsupported = Some("mutate");
                    self.unsupported_source = Some(name.clone());
                    return;
                }
                if let HirExpr::Call {
                    callee: HirCallee::Indirect(callee),
                    ..
                } = expr
                    && let HirExpr::Field { owner, .. } = callee.as_ref()
                    && let HirExpr::Global { name, .. } = member_chain_root(owner)
                    && self.reference_names.contains(name.as_str())
                {
                    self.unsupported = Some("mutate");
                    self.unsupported_source = Some(name.clone());
                    return;
                }
                if let HirExpr::Global { name, ty, span, .. } = expr {
                    let visible = self.scope.type_of_visible(name.as_str()).is_some();
                    let outer = if visible {
                        None
                    } else {
                        self.closure_bindings.get(name.as_str()).copied()
                    };
                    if visible || outer.is_some() {
                        if self.is_static {
                            if self.scope.visible_class(name.as_str()).is_some() {
                                return;
                            }
                            if self.static_accessor || !visible {
                                self.unsupported = Some("static");
                                self.unsupported_source = Some(name.clone());
                                return;
                            }
                            let index = if let Some(index) = self
                                .static_params
                                .iter()
                                .position(|(_, capture)| capture.source == *name)
                            {
                                index
                            } else {
                                let Some((id, capture_ty)) = self.scope.lookup(name.as_str())
                                else {
                                    self.unsupported = Some("static");
                                    self.unsupported_source = Some(name.clone());
                                    return;
                                };
                                let mut candidate =
                                    Atom::from(format!("__capture_{}", name.as_str()));
                                let mut suffix = 0u32;
                                while self
                                    .static_params
                                    .iter()
                                    .any(|(param, _)| *param == candidate)
                                    || self.declared_fields.contains(&candidate)
                                {
                                    suffix = suffix.saturating_add(1);
                                    candidate =
                                        Atom::from(format!("__capture_{}_{suffix}", name.as_str()));
                                }
                                self.static_params.push((
                                    candidate,
                                    StaticMethodCapture {
                                        source: name.clone(),
                                        local: id,
                                        body_id: self.scope.body_id(),
                                        ty: capture_ty,
                                    },
                                ));
                                self.static_params.len().saturating_sub(1)
                            };
                            if self.in_closure {
                                self.closure_names.push((name.clone(), *span));
                                return;
                            }
                            *expr = HirExpr::Local {
                                id: static_capture_param_id(index),
                                ty: *ty,
                                span: *span,
                            };
                            return;
                        }
                        if self.scope.visible_class(name.as_str()).is_some() {
                            return;
                        }
                        if self.in_closure {
                            self.closure_names.push((name.clone(), *span));
                            return;
                        }
                        self.touched.push(name.clone());
                        let field_name = if let Some((_, field, _)) =
                            self.captures.iter().find(|(source, _, _)| source == name)
                        {
                            field.clone()
                        } else {
                            let mut candidate = Atom::from(format!("__capture_{}", name.as_str()));
                            let mut suffix = 0u32;
                            while self
                                .captures
                                .iter()
                                .any(|(_, field, _)| *field == candidate)
                                || self.declared_fields.contains(&candidate)
                            {
                                suffix = suffix.saturating_add(1);
                                candidate =
                                    Atom::from(format!("__capture_{}_{suffix}", name.as_str()));
                            }
                            self.captures.push((name.clone(), candidate.clone(), *span));
                            candidate
                        };
                        *expr = HirExpr::Field {
                            owner: Box::new(HirExpr::Local {
                                id: LocalId::from_raw(0),
                                ty: self.class_ty,
                                span: *span,
                            }),
                            field: FieldId::from_raw(0),
                            field_name,
                            ty: *ty,
                            span: *span,
                        };
                        return;
                    }
                    if self.outer_captured.contains(name.as_str()) {
                        self.unsupported = Some("outer");
                        self.unsupported_source = Some(name.clone());
                        return;
                    }
                }
                if matches!(expr, HirExpr::Closure { .. }) {
                    let saved = self.in_closure;
                    self.in_closure = true;
                    walk_expr_mut(self, expr);
                    self.in_closure = saved;
                    return;
                }
                walk_expr_mut(self, expr);
            }
        }
        struct InjectClosureCaptures<'a> {
            names: &'a [(Atom, LocalId, TypeId, CoreSpan)],
        }
        impl VisitorMut for InjectClosureCaptures<'_> {
            fn visit_expr_mut(&mut self, expr: &mut HirExpr) {
                if let HirExpr::Closure { captures, .. } = expr {
                    for (_, id, ty, span) in self.names {
                        if !captures.iter().any(
                            |capture| matches!(capture, HirExpr::Local { id: capture_id, .. } if capture_id == id),
                        ) {
                            captures.push(HirExpr::Local {
                                id: *id,
                                ty: *ty,
                                span: *span,
                            });
                        }
                    }
                }
                if let HirExpr::Global { name, ty, span, .. } = expr
                    && let Some((_, id, _, _)) =
                        self.names.iter().find(|(source, _, _, _)| source == name)
                {
                    *expr = HirExpr::Local {
                        id: *id,
                        ty: *ty,
                        span: *span,
                    };
                    return;
                }
                walk_expr_mut(self, expr);
            }
        }
        let mut captures: Vec<(Atom, Atom, CoreSpan)> = Vec::new();
        let mut non_ctor_sources: HashSet<Atom> = HashSet::new();
        let closure_bindings: HashMap<String, (LocalId, TypeId)> = self
            .pending_closure_captures
            .last()
            .filter(|frame| frame.closure_depth == self.body_depth)
            .map_or_else(HashMap::new, |frame| frame.enclosing_bindings.clone());
        let outer_captured: HashSet<String> = senv
            .capture_types
            .iter()
            .flat_map(|frame| frame.keys().cloned())
            .collect();
        let reference_names: HashSet<String> = scope
            .names()
            .into_iter()
            .chain(closure_bindings.keys().cloned())
            .filter(|name| {
                scope
                    .type_of_visible(name)
                    .or_else(|| closure_bindings.get(name).map(|(_, ty)| *ty))
                    .is_some_and(|ty| is_mutable_reference_type(senv.types, ty))
            })
            .collect();
        let declared_fields: HashSet<Atom> =
            fields.iter().map(|field| field.name.clone()).collect();
        for method in methods.iter_mut() {
            let is_static = method
                .params
                .first()
                .is_none_or(|param| param.name.as_str() != "this");
            let mut static_params: Vec<(Atom, StaticMethodCapture)> = Vec::new();
            let mut closure_names: Vec<(Atom, CoreSpan)> = Vec::new();
            let mut touched: Vec<Atom> = Vec::new();
            let static_accessor = is_static
                && self
                    .class_accessor_names
                    .get(&class_ty)
                    .is_some_and(|names| names.contains(&method.name));
            let mut rewriter = CaptureRewrite {
                scope,
                class_ty,
                is_static,
                in_closure: false,
                static_accessor,
                closure_bindings: &closure_bindings,
                outer_captured: &outer_captured,
                reference_names: &reference_names,
                declared_fields: &declared_fields,
                captures: &mut captures,
                static_params: &mut static_params,
                closure_names: &mut closure_names,
                touched: &mut touched,
                unsupported: None,
                unsupported_source: None,
            };
            for stmt in &mut method.body {
                rewriter.visit_stmt_mut(stmt);
            }
            let mut unsupported = rewriter.unsupported;
            let unsupported_source = rewriter.unsupported_source.clone();
            let reads_at_construction = !is_static && method.name.as_str() == "constructor";
            if !reads_at_construction {
                for name in &touched {
                    non_ctor_sources.insert(name.clone());
                }
            }
            for (source, _) in &closure_names {
                non_ctor_sources.insert(source.clone());
            }
            if unsupported.is_none() && !closure_names.is_empty() {
                let mut closure_locals: Vec<(Atom, Atom, LocalId, TypeId)> = Vec::new();
                let mut injections: Vec<(Atom, LocalId, TypeId, CoreSpan)> = Vec::new();
                for (source, span) in &closure_names {
                    if is_static {
                        let Some(index) = static_params
                            .iter()
                            .position(|(_, capture)| capture.source == *source)
                        else {
                            unsupported = Some("static");
                            break;
                        };
                        injections.push((
                            source.clone(),
                            static_capture_param_id(index),
                            static_params[index].1.ty,
                            *span,
                        ));
                        continue;
                    }
                    let Some((_id, ty)) = scope
                        .lookup(source.as_str())
                        .or_else(|| closure_bindings.get(source.as_str()).copied())
                    else {
                        unsupported = Some("closure");
                        break;
                    };
                    let field_name = if let Some((_, field, _)) =
                        captures.iter().find(|(name, _, _)| name == source)
                    {
                        field.clone()
                    } else {
                        let mut candidate = Atom::from(format!("__capture_{}", source.as_str()));
                        let mut suffix = 0u32;
                        while captures.iter().any(|(_, field, _)| *field == candidate)
                            || declared_fields.contains(&candidate)
                        {
                            suffix = suffix.saturating_add(1);
                            candidate =
                                Atom::from(format!("__capture_{}_{suffix}", source.as_str()));
                        }
                        captures.push((source.clone(), candidate.clone(), *span));
                        candidate
                    };
                    let entry_id = closure_capture_local_id(closure_locals.len());
                    closure_locals.push((
                        field_name,
                        Atom::from(format!("__capture_{}", source.as_str())),
                        entry_id,
                        ty,
                    ));
                    injections.push((source.clone(), entry_id, ty, *span));
                }
                if unsupported.is_none() && !injections.is_empty() {
                    let mut injector = InjectClosureCaptures { names: &injections };
                    for stmt in &mut method.body {
                        injector.visit_stmt_mut(stmt);
                    }
                    if !closure_locals.is_empty() {
                        let mut prefix: Vec<HirStmt> = Vec::with_capacity(closure_locals.len());
                        for (field_name, local_name, id, ty) in &closure_locals {
                            prefix.push(HirStmt::Let {
                                id: *id,
                                name: local_name.clone(),
                                ty: *ty,
                                init: Some(HirExpr::Field {
                                    owner: Box::new(HirExpr::Local {
                                        id: LocalId::from_raw(0),
                                        ty: class_ty,
                                        span: CoreSpan::new(0, 0),
                                    }),
                                    field: FieldId::from_raw(0),
                                    field_name: field_name.clone(),
                                    ty: *ty,
                                    span: CoreSpan::new(0, 0),
                                }),
                                narrowed: false,
                                inferred: true,
                            });
                        }
                        prefix.append(&mut method.body);
                        method.body = prefix;
                    }
                }
            }
            if is_static && !static_params.is_empty() {
                for (index, (param, capture)) in static_params.iter().enumerate() {
                    method.params.push(HirParam {
                        id: static_capture_param_id(index),
                        name: param.clone(),
                        ty: capture.ty,
                        optional: false,
                        rest: false,
                    });
                }
                self.pending_static_captures
                    .insert((class_ty, method.name.clone()), static_params);
            }
            match unsupported {
                Some("static") => senv.diagnostics.push(Diagnostic::error(
                    "E0419",
                    format!(
                        "the static method `{}` of a local class cannot reference a local \
                         variable of the enclosing function; pass the value as a parameter",
                        method.name.as_str()
                    ),
                    CoreSpan::new(0, 0),
                )),
                Some("outer") => senv.diagnostics.push(Diagnostic::error(
                    "E0419",
                    format!(
                        "the method `{}` of a local class reads `{}`, a local variable of an \
                         enclosing function that is only reachable through a closure or through \
                         the method of another local class; the class is lifted out of that body, \
                         so the variable cannot be bound there; pass the value as a parameter",
                        method.name.as_str(),
                        unsupported_source
                            .as_ref()
                            .map_or("<local>", |source| source.as_str())
                    ),
                    CoreSpan::new(0, 0),
                )),
                Some("mutate") => senv.diagnostics.push(Diagnostic::error(
                    "E0419",
                    format!(
                        "the method `{}` of a local class modifies the object held by `{}`, a local \
                         variable of the enclosing function; the class keeps a copy of the value \
                         taken at construction, so the modification would be lost; pass the object \
                         as a parameter instead of capturing it",
                        method.name.as_str(),
                        unsupported_source
                            .as_ref()
                            .map_or("<local>", |source| source.as_str())
                    ),
                    CoreSpan::new(0, 0),
                )),
                Some(_) => senv.diagnostics.push(Diagnostic::error(
                    "E0419",
                    "a method of a local class cannot assign to a local variable of the enclosing \
                     function, and a closure inside such a method cannot capture one; keep the \
                     variable read-only or pass the value through the class",
                    CoreSpan::new(0, 0),
                )),
                None => {}
            }
        }
        if captures.is_empty() {
            return;
        }
        let mut resolved: Vec<(Atom, Atom, CoreSpan, LocalId, TypeId)> = Vec::new();
        for (source, field_name, span) in &captures {
            let from_scope = scope.lookup(source.as_str());
            let from_closure = if from_scope.is_none() {
                closure_bindings.get(source.as_str()).copied()
            } else {
                None
            };
            let Some((binding, binding_ty)) = from_scope.or(from_closure) else {
                continue;
            };
            if from_closure.is_some()
                && let Some(frame) = self.pending_closure_captures.last_mut()
            {
                frame.require(binding, binding_ty, *span);
            }
            resolved.push((
                source.clone(),
                field_name.clone(),
                *span,
                binding,
                binding_ty,
            ));
        }
        for (_, field_name, span, binding, binding_ty) in &resolved {
            if fields.iter().any(|field| field.name == *field_name) {
                continue;
            }
            fields.push(HirField {
                name: field_name.clone(),
                ty: *binding_ty,
                declare: false,
                inferred: true,
            });
            field_inits.push((
                field_name.clone(),
                HirExpr::Local {
                    id: *binding,
                    ty: *binding_ty,
                    span: *span,
                },
            ));
        }
        self.class_capture_fields.insert(
            class_ty,
            resolved
                .iter()
                .map(|(source, field_name, span, binding, binding_ty)| {
                    (
                        field_name.clone(),
                        source.clone(),
                        *binding,
                        *binding_ty,
                        *span,
                    )
                })
                .collect(),
        );
        self.class_decl_body.insert(class_ty, scope.body_id());
        if let Some(frame) = self.capture_check_frames.last_mut() {
            for (source, _, span, binding, binding_ty) in &resolved {
                frame.record(CaptureRecord {
                    binding: *binding,
                    source: source.clone(),
                    span: *span,
                    construction_only: !non_ctor_sources.contains(source),
                    mutable_reference: is_mutable_reference_type(senv.types, *binding_ty),
                });
            }
        }
        if !already_processed {
            senv.program.class_fields.insert(class_ty, fields.clone());
        }
    }

    pub(crate) fn check_local_class_construction(
        &mut self,
        senv: &mut SkeletonEnv,
        ty: TypeId,
        scope: &BodyScope,
        span: CoreSpan,
    ) {
        if self.class_capture_fields.is_empty() {
            return;
        }
        let parents = collect_class_parents(&senv.program.declarations);
        let mut chain: Vec<TypeId> = Vec::new();
        let mut current = Some(ty);
        while let Some(class_ty) = current {
            if chain.contains(&class_ty) {
                break;
            }
            chain.push(class_ty);
            current = parents.get(&class_ty).copied();
        }
        let body_id = scope.body_id();
        let mut missing: Vec<Atom> = Vec::new();
        for class_ty in chain {
            let Some(decl_body) = self.class_decl_body.get(&class_ty).copied() else {
                continue;
            };
            let needed = self
                .class_capture_fields
                .get(&class_ty)
                .cloned()
                .unwrap_or_default();
            if needed.is_empty() || decl_body == body_id {
                continue;
            }
            let in_declaring_closure = self.pending_closure_captures.last().is_some_and(|frame| {
                frame.closure_depth == self.body_depth && frame.enclosing_body_id == decl_body
            });
            if in_declaring_closure {
                if let Some(frame) = self.pending_closure_captures.last_mut() {
                    for (_, _, binding, binding_ty, capture_span) in needed {
                        frame.require(binding, binding_ty, capture_span);
                    }
                }
                continue;
            }
            for (_, source, _, _, _) in needed {
                if !missing.iter().any(|name| name.as_str() == source.as_str()) {
                    missing.push(source);
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let capture_list = missing
            .iter()
            .map(|source| format!("`{}`", source.as_str()))
            .collect::<Vec<_>>()
            .join(", ");
        senv.report_unsupported(
            "E0419",
            format!(
                "a local class constructed here captures the local variable {capture_list} of the \
                 function that declares the class; the construction happens in a different body, \
                 where that variable is not in scope; construct the class where it is declared or \
                 pass the value as a parameter"
            )
            .as_str(),
            span,
        );
    }

    pub(crate) fn finish_capture_check_frame(
        &mut self,
        senv: &mut SkeletonEnv,
        body: &[HirStmt],
        ast: &[oxc_ast::ast::Statement<'_>],
    ) {
        #[derive(Clone)]
        struct WriteEntry {
            id: Option<LocalId>,
            name: Option<String>,
            span: CoreSpan,
            in_closure: bool,
            loops: Vec<u32>,
        }
        impl WriteEntry {
            fn new(
                id: Option<LocalId>,
                name: Option<String>,
                span: CoreSpan,
                in_closure: bool,
                loops: &[u32],
            ) -> Self {
                Self {
                    id,
                    name,
                    span,
                    in_closure,
                    loops: loops.to_vec(),
                }
            }
        }
        struct WriteScan {
            writes: Vec<WriteEntry>,
            closure_depth: u32,
            loops: Vec<u32>,
        }
        impl Visitor for WriteScan {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if is_loop_stmt(stmt) {
                    self.loops.push(loop_identity(stmt));
                    walk_stmt(self, stmt);
                    self.loops.pop();
                    return;
                }
                walk_stmt(self, stmt);
            }

            fn visit_expr(&mut self, expr: &HirExpr) {
                let in_closure = self.closure_depth > 0;
                let loops = self.loops.clone();
                if let HirExpr::Assignment { target, span, .. }
                | HirExpr::CompoundUpdate { target, span, .. } = expr
                {
                    match target.as_ref() {
                        HirExpr::Local { id, .. } => {
                            self.writes.push(WriteEntry::new(
                                Some(*id),
                                None,
                                *span,
                                in_closure,
                                &loops,
                            ));
                        }
                        HirExpr::Global { name, .. } => {
                            self.writes.push(WriteEntry::new(
                                None,
                                Some(name.as_str().to_owned()),
                                *span,
                                in_closure,
                                &loops,
                            ));
                        }
                        _ => {}
                    }
                }
                if matches!(expr, HirExpr::Closure { .. }) {
                    self.closure_depth = self.closure_depth.saturating_add(1);
                    walk_expr(self, expr);
                    self.closure_depth = self.closure_depth.saturating_sub(1);
                    return;
                }
                walk_expr(self, expr);
            }
        }
        struct ConstructionScan<'a> {
            capture_fields: &'a ClassCaptureFields,
            bases: &'a HashMap<TypeId, TypeId>,
            first: HashMap<LocalId, (u32, Vec<u32>)>,
            loops: Vec<u32>,
        }
        impl Visitor for ConstructionScan<'_> {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if is_loop_stmt(stmt) {
                    self.loops.push(loop_identity(stmt));
                    walk_stmt(self, stmt);
                    self.loops.pop();
                    return;
                }
                walk_stmt(self, stmt);
            }

            fn visit_expr(&mut self, expr: &HirExpr) {
                let construction = match expr {
                    HirExpr::New { ty, span, .. } | HirExpr::DefaultConstruct { ty, span } => {
                        Some((*ty, *span))
                    }
                    _ => None,
                };
                if let Some((ty, span)) = construction {
                    let mut current = Some(ty);
                    let mut seen: HashSet<TypeId> = HashSet::new();
                    while let Some(class_ty) = current {
                        if !seen.insert(class_ty) {
                            break;
                        }
                        if let Some(entries) = self.capture_fields.get(&class_ty) {
                            for (field_name, _, binding, _, _) in entries {
                                if is_field_initializer_capture(field_name) {
                                    continue;
                                }
                                let replace = self
                                    .first
                                    .get(binding)
                                    .is_none_or(|(first, _)| span.start < *first);
                                if replace {
                                    self.first
                                        .insert(*binding, (span.start, self.loops.clone()));
                                }
                            }
                        }
                        current = self.bases.get(&class_ty).copied();
                    }
                }
                walk_expr(self, expr);
            }
        }
        #[derive(Clone, Default, PartialEq, Eq)]
        struct AliasState {
            edges: HashMap<LocalId, Vec<LocalId>>,
        }
        impl AliasState {
            fn roots(&self, id: LocalId) -> Vec<LocalId> {
                match self.edges.get(&id) {
                    Some(roots) => {
                        let mut roots = roots.clone();
                        roots.sort_by_key(|id| id.raw());
                        roots.dedup();
                        roots
                    }
                    None => vec![id],
                }
            }

            fn bind(&mut self, id: LocalId, source: LocalId) {
                let roots = self.roots(source);
                self.edges.insert(id, roots);
            }

            fn forget(&mut self, id: LocalId) {
                self.edges.remove(&id);
            }

            fn set_object(&mut self, id: LocalId, token: LocalId) {
                self.edges.insert(id, vec![token]);
            }

            fn shares(&self, left: LocalId, right: LocalId) -> bool {
                let left = self.roots(left);
                let right = self.roots(right);
                left.iter().any(|id| right.contains(id))
            }

            fn join(&mut self, other: &Self) {
                let ids: Vec<LocalId> = self
                    .edges
                    .keys()
                    .chain(other.edges.keys())
                    .copied()
                    .collect();
                for id in ids {
                    let mut roots = self.roots(id);
                    for root in other.roots(id) {
                        if !roots.contains(&root) {
                            roots.push(root);
                        }
                    }
                    self.edges.insert(id, roots);
                }
            }

            fn same_facts(&self, other: &Self) -> bool {
                self.edges.len() == other.edges.len()
                    && self.edges.iter().all(|(id, roots)| {
                        other.edges.get(id).is_some_and(|other_roots| {
                            roots.len() == other_roots.len()
                                && roots.iter().all(|root| other_roots.contains(root))
                        })
                    })
            }
        }
        #[derive(Clone, Default, PartialEq, Eq)]
        struct ClosureEffect {
            aliases: Vec<(LocalId, Vec<LocalId>)>,
            deps: Vec<(LocalId, Vec<LocalId>)>,
            ints: Vec<(LocalId, Option<i128>)>,
        }
        fn alias_effect(
            entry: &AliasState,
            exit: &AliasState,
            assigned: &HashSet<LocalId>,
        ) -> Vec<(LocalId, Vec<LocalId>)> {
            let mut effect: Vec<(LocalId, Vec<LocalId>)> = Vec::new();
            for (id, roots) in &exit.edges {
                if entry.edges.get(id) != Some(roots) {
                    effect.push((*id, roots.clone()));
                }
            }
            for id in assigned {
                if !effect.iter().any(|(existing, _)| existing == id) {
                    effect.push((*id, exit.roots(*id)));
                }
            }
            for id in entry.edges.keys() {
                if !exit.edges.contains_key(id)
                    && !effect.iter().any(|(existing, _)| existing == id)
                {
                    effect.push((*id, Vec::new()));
                }
            }
            effect
        }
        fn int_effect(
            entry: &HashMap<LocalId, i128>,
            exit: &HashMap<LocalId, i128>,
        ) -> Vec<(LocalId, Option<i128>)> {
            let mut effect: Vec<(LocalId, Option<i128>)> = Vec::new();
            for (id, value) in exit {
                if entry.get(id) != Some(value) {
                    effect.push((*id, Some(*value)));
                }
            }
            for id in entry.keys() {
                if !exit.contains_key(id) {
                    effect.push((*id, None));
                }
            }
            effect
        }
        fn closure_effect_int(effect: Option<&ClosureEffect>, id: LocalId) -> Option<i128> {
            effect?
                .ints
                .iter()
                .find(|(existing, _)| *existing == id)
                .and_then(|(_, value)| *value)
        }
        fn closure_effect_roots(
            effect: Option<&ClosureEffect>,
            id: LocalId,
        ) -> Option<&Vec<LocalId>> {
            effect?
                .aliases
                .iter()
                .find(|(existing, _)| *existing == id)
                .map(|(_, roots)| roots)
        }
        fn merge_closure_effects(
            left: &HashMap<LocalId, ClosureEffect>,
            right: &HashMap<LocalId, ClosureEffect>,
            entry_aliases: &AliasState,
        ) -> HashMap<LocalId, ClosureEffect> {
            let mut merged: HashMap<LocalId, ClosureEffect> = HashMap::new();
            for id in left.keys().chain(right.keys()) {
                if merged.contains_key(id) {
                    continue;
                }
                let mut target = ClosureEffect::default();
                let mut alias_ids: Vec<LocalId> = Vec::new();
                for effect in [left.get(id), right.get(id)].into_iter().flatten() {
                    for (alias_id, _) in &effect.aliases {
                        if !alias_ids.contains(alias_id) {
                            alias_ids.push(*alias_id);
                        }
                    }
                }
                for alias_id in alias_ids {
                    let left_roots = closure_effect_roots(left.get(id), alias_id);
                    let right_roots = closure_effect_roots(right.get(id), alias_id);
                    let mut roots: Vec<LocalId> = Vec::new();
                    if (left_roots.is_none() || right_roots.is_none())
                        && let Some(entry) = entry_aliases.edges.get(&alias_id)
                    {
                        roots.extend(entry.iter().copied());
                    }
                    for source in [left_roots, right_roots].into_iter().flatten() {
                        for root in source {
                            if !roots.contains(root) {
                                roots.push(*root);
                            }
                        }
                    }
                    target.aliases.push((alias_id, roots));
                }
                let mut int_ids: Vec<LocalId> = Vec::new();
                for effect in [left.get(id), right.get(id)].into_iter().flatten() {
                    for (int_id, _) in &effect.ints {
                        if !int_ids.contains(int_id) {
                            int_ids.push(*int_id);
                        }
                    }
                }
                for int_id in int_ids {
                    let value = match (
                        closure_effect_int(left.get(id), int_id),
                        closure_effect_int(right.get(id), int_id),
                    ) {
                        (Some(left_value), Some(right_value)) if left_value == right_value => {
                            Some(left_value)
                        }
                        _ => None,
                    };
                    target.ints.push((int_id, value));
                }
                let mut dep_targets: Vec<LocalId> = Vec::new();
                for effect in [left.get(id), right.get(id)].into_iter().flatten() {
                    for (dep_id, _) in &effect.deps {
                        if !dep_targets.contains(dep_id) {
                            dep_targets.push(*dep_id);
                        }
                    }
                }
                for dep_id in dep_targets {
                    let mut sources: Vec<LocalId> = Vec::new();
                    for effect in [left.get(id), right.get(id)].into_iter().flatten() {
                        for (existing, list) in &effect.deps {
                            if *existing != dep_id {
                                continue;
                            }
                            for source in list {
                                if !sources.contains(source) {
                                    sources.push(*source);
                                }
                            }
                        }
                    }
                    target.deps.push((dep_id, sources));
                }
                merged.insert(*id, target);
            }
            merged
        }
        struct MutationEntry {
            id: Option<LocalId>,
            name: Option<String>,
            span: CoreSpan,
            in_closure: bool,
            loops: Vec<u32>,
            aliases: AliasState,
        }
        #[derive(Default)]
        struct ThrowScan {
            may_throw: bool,
        }
        impl Visitor for ThrowScan {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if matches!(stmt, HirStmt::Throw { .. }) {
                    self.may_throw = true;
                }
                walk_stmt(self, stmt);
            }

            fn visit_expr(&mut self, expr: &HirExpr) {
                if matches!(
                    expr,
                    HirExpr::Call { .. }
                        | HirExpr::New { .. }
                        | HirExpr::Await { .. }
                        | HirExpr::Yield { .. }
                ) {
                    self.may_throw = true;
                }
                if matches!(expr, HirExpr::Closure { .. }) {
                    return;
                }
                walk_expr(self, expr);
            }
        }
        fn stmt_may_throw(stmt: &HirStmt) -> bool {
            let mut scan = ThrowScan::default();
            scan.visit_stmt(stmt);
            scan.may_throw
        }
        fn stmt_may_return(stmt: &HirStmt) -> bool {
            match stmt {
                HirStmt::Return { .. } => true,
                HirStmt::Block(stmts) => stmts.iter().any(stmt_may_return),
                HirStmt::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    if is_literal_true(cond) {
                        stmt_may_return(then)
                    } else if is_literal_false(cond) {
                        otherwise.as_deref().is_some_and(stmt_may_return)
                    } else {
                        stmt_may_return(then) || otherwise.as_deref().is_some_and(stmt_may_return)
                    }
                }
                HirStmt::While { body, .. }
                | HirStmt::DoWhile { body, .. }
                | HirStmt::ForOf { body, .. }
                | HirStmt::ForAwaitOf { body, .. }
                | HirStmt::ForIn { body, .. } => stmt_may_return(body),
                HirStmt::Switch { cases, .. } => cases
                    .iter()
                    .any(|case| case.body.iter().any(stmt_may_return)),
                HirStmt::Try {
                    body,
                    catch,
                    finally,
                } => {
                    stmt_may_return(body)
                        || catch
                            .as_ref()
                            .is_some_and(|catch| stmt_may_return(&catch.body))
                        || finally.as_deref().is_some_and(stmt_may_return)
                }
                HirStmt::Let { .. }
                | HirStmt::Expr { .. }
                | HirStmt::Break { .. }
                | HirStmt::Continue { .. }
                | HirStmt::Throw { .. }
                | HirStmt::Decl(_) => false,
            }
        }
        fn always_completes_abruptly(stmt: &HirStmt) -> bool {
            match stmt {
                HirStmt::Return { .. }
                | HirStmt::Throw { .. }
                | HirStmt::Break { .. }
                | HirStmt::Continue { .. } => true,
                HirStmt::Block(stmts) => stmts.iter().any(always_completes_abruptly),
                HirStmt::If {
                    then, otherwise, ..
                } => otherwise.as_deref().is_some_and(|otherwise| {
                    always_completes_abruptly(then) && always_completes_abruptly(otherwise)
                }),
                HirStmt::While { cond, body } | HirStmt::DoWhile { body, cond } => {
                    is_literal_true(cond) && !contains_break(body)
                }
                _ => false,
            }
        }
        fn is_literal_true(expr: &HirExpr) -> bool {
            match expr {
                HirExpr::Bool(value, _) => *value,
                HirExpr::Int(value, _) => *value != 0,
                HirExpr::Float(bits, _) => {
                    let value = f64::from_bits(*bits);
                    value != 0.0 && !value.is_nan()
                }
                _ => false,
            }
        }
        fn is_literal_false(expr: &HirExpr) -> bool {
            match expr {
                HirExpr::Bool(value, _) => !*value,
                HirExpr::Int(value, _) => *value == 0,
                HirExpr::Float(bits, _) => {
                    let value = f64::from_bits(*bits);
                    value == 0.0 || value.is_nan()
                }
                _ => false,
            }
        }
        fn completes_by_transfer(stmt: &HirStmt) -> bool {
            match stmt {
                HirStmt::Break { .. } | HirStmt::Continue { .. } => true,
                HirStmt::Block(stmts) => stmts.iter().any(completes_by_transfer),
                HirStmt::If {
                    then, otherwise, ..
                } => {
                    completes_by_transfer(then)
                        || otherwise.as_deref().is_some_and(completes_by_transfer)
                }
                _ => false,
            }
        }
        fn contains_break(stmt: &HirStmt) -> bool {
            match stmt {
                HirStmt::Break { .. } => true,
                HirStmt::Block(stmts) => stmts.iter().any(contains_break),
                HirStmt::If {
                    then, otherwise, ..
                } => contains_break(then) || otherwise.as_deref().is_some_and(contains_break),
                HirStmt::While { .. }
                | HirStmt::DoWhile { .. }
                | HirStmt::ForOf { .. }
                | HirStmt::ForAwaitOf { .. }
                | HirStmt::ForIn { .. } => false,
                HirStmt::Switch { .. } => false,
                HirStmt::Try {
                    body,
                    catch,
                    finally,
                } => {
                    contains_break(body)
                        || catch
                            .as_ref()
                            .is_some_and(|catch| contains_break(&catch.body))
                        || finally.as_deref().is_some_and(contains_break)
                }
                HirStmt::Return { .. }
                | HirStmt::Continue { .. }
                | HirStmt::Throw { .. }
                | HirStmt::Let { .. }
                | HirStmt::Expr { .. }
                | HirStmt::Decl(_) => false,
            }
        }
        struct MutationScan {
            mutations: Vec<MutationEntry>,
            aliases: AliasState,
            ints: HashMap<LocalId, i128>,
            closure_effects: HashMap<LocalId, ClosureEffect>,
            closure_depth: u32,
            closure_assigned: Vec<HashSet<LocalId>>,
            closure_bound: Vec<HashMap<LocalId, (u32, Vec<LocalId>)>>,
            bound_arm: u32,
            loops: Vec<u32>,
            collect_throws: bool,
            throw_states: Vec<(AliasState, HashMap<LocalId, i128>)>,
        }
        impl MutationScan {
            fn record(&mut self, id: Option<LocalId>, name: Option<String>, span: CoreSpan) {
                self.mutations.push(MutationEntry {
                    id,
                    name,
                    span,
                    in_closure: self.closure_depth > 0,
                    loops: self.loops.clone(),
                    aliases: self.aliases.clone(),
                });
            }

            fn note_alias_write(&mut self, id: LocalId) {
                if let Some(frame) = self.closure_assigned.last_mut() {
                    frame.insert(id);
                }
            }

            fn note_local_bind(&mut self, target: LocalId, source: LocalId) {
                let arm = self.bound_arm;
                if let Some(frame) = self.closure_bound.last_mut() {
                    match frame.entry(target) {
                        std::collections::hash_map::Entry::Occupied(mut entry) => {
                            let (recorded_arm, sources) = entry.get_mut();
                            if *recorded_arm == arm {
                                sources.clear();
                            }
                            *recorded_arm = arm;
                            if !sources.contains(&source) {
                                sources.push(source);
                            }
                        }
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            entry.insert((arm, vec![source]));
                        }
                    }
                }
            }

            fn forget_local_bind(&mut self, target: LocalId) {
                if let Some(frame) = self.closure_bound.last_mut() {
                    frame.remove(&target);
                }
            }

            fn note_throw(&mut self) {
                if self.collect_throws && self.closure_depth == 0 {
                    let aliases = self.aliases.clone();
                    let ints = self.ints.clone();
                    self.throw_states.push((aliases, ints));
                }
            }

            fn visit_stmts(&mut self, stmts: &[HirStmt]) {
                for stmt in stmts {
                    let abrupt = self.stmt_completes_abruptly(stmt);
                    self.visit_stmt(stmt);
                    if abrupt {
                        break;
                    }
                }
            }

            fn stmt_completes_abruptly(&self, stmt: &HirStmt) -> bool {
                match stmt {
                    HirStmt::If {
                        cond,
                        then,
                        otherwise,
                    } => match self.eval_cond(cond) {
                        Some(true) => always_completes_abruptly(then),
                        Some(false) => otherwise.as_deref().is_some_and(always_completes_abruptly),
                        None => otherwise.as_deref().is_some_and(|otherwise| {
                            always_completes_abruptly(then) && always_completes_abruptly(otherwise)
                        }),
                    },
                    HirStmt::While { cond, body } => is_literal_true(cond) && !contains_break(body),
                    _ => always_completes_abruptly(stmt),
                }
            }

            fn set_let(&mut self, id: LocalId, narrowed: bool, init: Option<&HirExpr>) {
                self.note_alias_write(id);
                match init {
                    Some(HirExpr::Local { id: source, .. }) => {
                        self.aliases.bind(id, *source);
                        self.note_local_bind(id, *source);
                    }
                    Some(HirExpr::TypeAssertion { expr, .. }) if narrowed => match expr.as_ref() {
                        HirExpr::Local { id: source, .. } => {
                            self.aliases.bind(id, *source);
                            self.note_local_bind(id, *source);
                        }
                        other => {
                            self.aliases.set_object(id, object_token(other));
                            self.forget_local_bind(id);
                        }
                    },
                    Some(init) => {
                        self.aliases.set_object(id, object_token(init));
                        self.forget_local_bind(id);
                    }
                    None => {
                        self.aliases.forget(id);
                        self.forget_local_bind(id);
                    }
                }
                self.ints.remove(&id);
                if let Some(HirExpr::Int(value, _)) = init {
                    self.ints.insert(id, *value);
                }
                if let Some(init) = init {
                    self.inherit_closure_effect(id, init);
                }
            }

            fn set_int(&mut self, id: LocalId, value: Option<i128>) {
                match value {
                    Some(value) => {
                        self.ints.insert(id, value);
                    }
                    None => {
                        self.ints.remove(&id);
                    }
                }
            }

            fn eval_int(&self, expr: &HirExpr) -> Option<i128> {
                literal_int(expr, &|id| self.ints.get(&id).copied())
            }

            fn eval_cond(&self, expr: &HirExpr) -> Option<bool> {
                literal_cond_with(expr, &|id| self.ints.get(&id).copied())
            }

            fn join_ints(&mut self, other: &HashMap<LocalId, i128>) {
                self.ints.retain(|id, value| other.get(id) == Some(value));
            }

            fn scan_closure(&mut self, expr: &HirExpr) -> ClosureEffect {
                let HirExpr::Closure { captures, body, .. } = expr else {
                    return ClosureEffect::default();
                };
                for capture in captures {
                    self.visit_expr(capture);
                }
                let entry_aliases = self.aliases.clone();
                let entry_ints = self.ints.clone();
                self.closure_depth = self.closure_depth.saturating_add(1);
                self.closure_assigned.push(HashSet::new());
                self.closure_bound.push(HashMap::new());
                self.visit_stmts(body);
                self.closure_depth = self.closure_depth.saturating_sub(1);
                let assigned = self.closure_assigned.pop().unwrap_or_default();
                let bound = self.closure_bound.pop().unwrap_or_default();
                let effect = ClosureEffect {
                    aliases: alias_effect(&entry_aliases, &self.aliases, &assigned),
                    deps: bound
                        .into_iter()
                        .map(|(id, (_, sources))| (id, sources))
                        .collect(),
                    ints: int_effect(&entry_ints, &self.ints),
                };
                self.aliases = entry_aliases;
                self.ints = entry_ints;
                effect
            }

            fn apply_effect(&mut self, effect: &ClosureEffect) {
                let entry_aliases = self.aliases.clone();
                for (id, roots) in &effect.aliases {
                    if roots.is_empty() {
                        self.aliases.forget(*id);
                    } else {
                        let mut merged = roots.clone();
                        for (target, sources) in &effect.deps {
                            if target != id {
                                continue;
                            }
                            for source in sources {
                                for root in entry_aliases.roots(*source) {
                                    if !merged.contains(&root) {
                                        merged.push(root);
                                    }
                                }
                            }
                        }
                        self.aliases.edges.insert(*id, merged);
                    }
                }
                for (id, value) in &effect.ints {
                    self.set_int(*id, *value);
                }
            }

            fn bind_closure(&mut self, id: LocalId, expr: &HirExpr) {
                let effect = self.scan_closure(expr);
                self.note_alias_write(id);
                self.aliases.set_object(id, object_token(expr));
                self.ints.remove(&id);
                self.closure_effects.insert(id, effect);
            }

            fn inherit_closure_effect(&mut self, id: LocalId, value: &HirExpr) {
                let inherited = match value {
                    HirExpr::Local { id: source, .. } => self.closure_effects.get(source).cloned(),
                    _ => None,
                };
                if let Some(effect) = inherited {
                    self.closure_effects.insert(id, effect);
                }
            }

            fn drop_closure_effect(&mut self, effect: &ClosureEffect) {
                for (id, _) in &effect.ints {
                    self.ints.remove(id);
                }
            }

            fn apply_closure(&mut self, id: LocalId) {
                if let Some(effect) = self.closure_effects.get(&id).cloned() {
                    self.apply_effect(&effect);
                }
            }

            fn begin_loop(&mut self, stmt: &HirStmt) {
                self.loops.push(loop_identity(stmt));
            }

            fn end_loop(&mut self) {
                self.loops.pop();
            }

            fn run_loop_body(
                &mut self,
                binding: Option<LocalId>,
                iter: Option<&HirExpr>,
                cond_before: Option<&HirExpr>,
                body: &HirStmt,
                cond_after: Option<&HirExpr>,
            ) {
                if let Some(iter) = iter {
                    self.visit_expr(iter);
                }
                if let Some(binding) = binding {
                    self.aliases.forget(binding);
                    self.ints.remove(&binding);
                    self.forget_local_bind(binding);
                }
                if let Some(cond) = cond_before {
                    self.visit_expr(cond);
                }
                self.bound_arm = self.bound_arm.wrapping_add(1);
                self.visit_stmt(body);
                if let Some(cond) = cond_after {
                    self.visit_expr(cond);
                }
            }

            fn merge_replayed_mutations(&mut self, base: usize, count: usize) -> bool {
                let start = base + count;
                if self.mutations.len() != start + count {
                    return false;
                }
                let aligned = (0..count).all(|offset| {
                    let base_entry = &self.mutations[base + offset];
                    let replay_entry = &self.mutations[start + offset];
                    base_entry.span == replay_entry.span
                        && base_entry.id == replay_entry.id
                        && base_entry.name == replay_entry.name
                });
                if !aligned {
                    return false;
                }
                for offset in 0..count {
                    let aliases = self.mutations[start + offset].aliases.clone();
                    self.mutations[base + offset].aliases.join(&aliases);
                }
                self.mutations.truncate(start);
                true
            }

            fn run_loop(
                &mut self,
                binding: Option<LocalId>,
                iter: Option<&HirExpr>,
                cond_before: Option<&HirExpr>,
                body: &HirStmt,
                cond_after: Option<&HirExpr>,
            ) {
                if let Some(cond) = cond_before
                    && self.eval_cond(cond) == Some(false)
                {
                    self.visit_expr(cond);
                    return;
                }
                let may_skip = match iter {
                    Some(iter) => !iter_definitely_non_empty(iter),
                    None => match cond_before {
                        Some(cond) => self.eval_cond(cond) != Some(true),
                        None => false,
                    },
                };
                let entry_aliases = self.aliases.clone();
                let entry_ints = self.ints.clone();
                let mutation_base = self.mutations.len();
                self.run_loop_body(binding, iter, cond_before, body, cond_after);
                let mut exit_aliases = self.aliases.clone();
                let mut exit_ints = self.ints.clone();
                if !exit_aliases.same_facts(&entry_aliases) || exit_ints != entry_ints {
                    let observed = self.mutations.len() - mutation_base;
                    let mut merge_site = Some((mutation_base, observed));
                    loop {
                        self.aliases = exit_aliases.clone();
                        self.ints = exit_ints.clone();
                        self.run_loop_body(binding, iter, cond_before, body, cond_after);
                        if let Some((base, count)) = merge_site
                            && !self.merge_replayed_mutations(base, count)
                        {
                            merge_site = None;
                        }
                        let mut merged_aliases = exit_aliases.clone();
                        merged_aliases.join(&self.aliases);
                        let mut merged_ints = exit_ints.clone();
                        merged_ints.retain(|id, value| self.ints.get(id) == Some(value));
                        let stable =
                            merged_aliases.same_facts(&exit_aliases) && merged_ints == exit_ints;
                        exit_aliases = merged_aliases;
                        exit_ints = merged_ints;
                        if stable {
                            break;
                        }
                    }
                }
                if may_skip {
                    let mut merged_aliases = entry_aliases;
                    merged_aliases.join(&exit_aliases);
                    self.aliases = merged_aliases;
                    let mut merged_ints = entry_ints;
                    merged_ints.retain(|id, value| exit_ints.get(id) == Some(value));
                    self.ints = merged_ints;
                } else {
                    self.aliases = exit_aliases;
                    self.ints = exit_ints;
                }
            }
        }
        impl Visitor for MutationScan {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                match stmt {
                    HirStmt::Block(stmts) => self.visit_stmts(stmts),
                    HirStmt::Let {
                        id, narrowed, init, ..
                    } => {
                        if let Some(init @ HirExpr::Closure { .. }) = init {
                            self.bind_closure(*id, init);
                        } else if let Some(init) = init {
                            self.visit_expr(init);
                            self.closure_effects.remove(id);
                            self.set_let(*id, *narrowed, Some(init));
                        } else {
                            self.set_let(*id, *narrowed, None);
                            self.closure_effects.remove(id);
                        }
                    }
                    HirStmt::Expr { expr } => self.visit_expr(expr),
                    HirStmt::If {
                        cond,
                        then,
                        otherwise,
                    } => {
                        self.visit_expr(cond);
                        let before_aliases = self.aliases.clone();
                        let before_ints = self.ints.clone();
                        let entry_aliases = self.aliases.clone();
                        match self.eval_cond(cond) {
                            Some(true) => {
                                self.bound_arm = self.bound_arm.wrapping_add(1);
                                self.visit_stmt(then);
                            }
                            Some(false) => {
                                if let Some(otherwise) = otherwise {
                                    self.bound_arm = self.bound_arm.wrapping_add(1);
                                    self.visit_stmt(otherwise);
                                }
                            }
                            None => {
                                let before_effects = self.closure_effects.clone();
                                self.bound_arm = self.bound_arm.wrapping_add(1);
                                self.visit_stmt(then);
                                let then_aliases =
                                    std::mem::replace(&mut self.aliases, before_aliases);
                                let then_ints = std::mem::replace(&mut self.ints, before_ints);
                                let then_effects =
                                    std::mem::replace(&mut self.closure_effects, before_effects);
                                if let Some(otherwise) = otherwise {
                                    self.bound_arm = self.bound_arm.wrapping_add(1);
                                    self.visit_stmt(otherwise);
                                }
                                let else_aliases = self.aliases.clone();
                                let else_ints = self.ints.clone();
                                let else_effects = std::mem::take(&mut self.closure_effects);
                                self.aliases = then_aliases;
                                self.aliases.join(&else_aliases);
                                self.ints = then_ints;
                                self.join_ints(&else_ints);
                                self.closure_effects = merge_closure_effects(
                                    &then_effects,
                                    &else_effects,
                                    &entry_aliases,
                                );
                            }
                        }
                    }
                    HirStmt::While { cond, body } => {
                        self.begin_loop(stmt);
                        self.run_loop(None, None, Some(cond), body, None);
                        self.end_loop();
                    }
                    HirStmt::DoWhile { body, cond } => {
                        self.begin_loop(stmt);
                        self.run_loop(None, None, None, body, Some(cond));
                        self.end_loop();
                    }
                    HirStmt::ForOf {
                        binding,
                        iter,
                        body,
                        ..
                    }
                    | HirStmt::ForAwaitOf {
                        binding,
                        iter,
                        body,
                        ..
                    }
                    | HirStmt::ForIn {
                        binding,
                        iter,
                        body,
                        ..
                    } => {
                        self.begin_loop(stmt);
                        self.run_loop(Some(*binding), Some(iter), None, body, None);
                        self.end_loop();
                    }
                    HirStmt::Switch { disc, cases } => {
                        self.visit_expr(disc);
                        let entry = self.aliases.clone();
                        let entry_ints = self.ints.clone();
                        let has_default = cases.iter().any(|case| case.test.is_none());
                        let mut reaching: Option<AliasState> = None;
                        let mut reaching_ints: Option<HashMap<LocalId, i128>> = None;
                        let mut exits: Vec<(AliasState, HashMap<LocalId, i128>)> = Vec::new();
                        for case in cases {
                            self.aliases = reaching.clone().unwrap_or_default();
                            self.aliases.join(&entry);
                            self.ints = match &reaching_ints {
                                Some(reaching_ints) => {
                                    let mut merged = reaching_ints.clone();
                                    merged.retain(|id, value| entry_ints.get(id) == Some(value));
                                    merged
                                }
                                None => entry_ints.clone(),
                            };
                            if let Some(test) = &case.test {
                                self.visit_expr(test);
                            }
                            self.bound_arm = self.bound_arm.wrapping_add(1);
                            self.visit_stmts(&case.body);
                            exits.push((self.aliases.clone(), self.ints.clone()));
                            let mut next = reaching.clone().unwrap_or_default();
                            next.join(&self.aliases);
                            reaching = Some(next);
                            reaching_ints = Some(match &reaching_ints {
                                Some(reaching_ints) => {
                                    let mut merged = reaching_ints.clone();
                                    merged.retain(|id, value| self.ints.get(id) == Some(value));
                                    merged
                                }
                                None => self.ints.clone(),
                            });
                        }
                        let mut result = if has_default {
                            AliasState::default()
                        } else {
                            entry
                        };
                        let mut result_ints = entry_ints;
                        for (state, ints) in &exits {
                            result.join(state);
                            result_ints.retain(|id, value| ints.get(id) == Some(value));
                        }
                        if let Some(reaching) = &reaching {
                            result.join(reaching);
                        }
                        if let Some(reaching_ints) = &reaching_ints {
                            result_ints.retain(|id, value| reaching_ints.get(id) == Some(value));
                        }
                        self.aliases = result;
                        self.ints = result_ints;
                    }
                    HirStmt::Return { value } => {
                        if let Some(value) = value {
                            self.visit_expr(value);
                        }
                    }
                    HirStmt::Throw { expr } => {
                        self.visit_expr(expr);
                        self.note_throw();
                    }
                    HirStmt::Try {
                        body,
                        catch,
                        finally,
                    } => {
                        let entry = self.aliases.clone();
                        let entry_ints = self.ints.clone();
                        let outer_collect = self.collect_throws;
                        let mut outer_throw_states = std::mem::take(&mut self.throw_states);
                        self.collect_throws = true;
                        self.bound_arm = self.bound_arm.wrapping_add(1);
                        self.visit_stmt(body);
                        let body_throw_states = std::mem::take(&mut self.throw_states);
                        self.collect_throws = outer_collect;
                        let abrupt = always_completes_abruptly(body);
                        let transfers = completes_by_transfer(body);
                        let mut after = self.aliases.clone();
                        let mut after_ints = self.ints.clone();
                        let mut escaping: Vec<(AliasState, HashMap<LocalId, i128>)> = Vec::new();
                        let mut handled = false;
                        let mut caught: Option<(AliasState, HashMap<LocalId, i128>)> = None;
                        if let Some(catch) = catch
                            && stmt_may_throw(body)
                        {
                            handled = true;
                            if let Some(((first_aliases, first_ints), rest)) =
                                body_throw_states.split_first()
                            {
                                self.aliases = first_aliases.clone();
                                self.ints.clone_from(first_ints);
                                for (aliases, ints) in rest {
                                    self.aliases.join(aliases);
                                    self.join_ints(ints);
                                }
                            } else {
                                self.aliases = entry;
                                self.ints = entry_ints;
                            }
                            if let Some(binding) = &catch.binding {
                                self.aliases.forget(binding.id);
                                self.ints.remove(&binding.id);
                                self.forget_local_bind(binding.id);
                            }
                            self.collect_throws = true;
                            self.bound_arm = self.bound_arm.wrapping_add(1);
                            self.visit_stmt(&catch.body);
                            escaping.extend(std::mem::take(&mut self.throw_states));
                            self.collect_throws = outer_collect;
                            let catch_aliases = self.aliases.clone();
                            let catch_ints = self.ints.clone();
                            after.join(&catch_aliases);
                            after_ints.retain(|id, value| catch_ints.get(id) == Some(value));
                            caught = Some((catch_aliases, catch_ints));
                        }
                        if !handled {
                            escaping.extend(body_throw_states);
                        }
                        if let Some(finally) = finally {
                            let mut normal_aliases = after.clone();
                            let mut normal_ints = after_ints.clone();
                            if handled
                                && abrupt
                                && !transfers
                                && !stmt_may_return(body)
                                && let Some((catch_aliases, catch_ints)) = &caught
                            {
                                normal_aliases = catch_aliases.clone();
                                normal_ints.clone_from(catch_ints);
                            }
                            self.aliases = normal_aliases.clone();
                            self.ints.clone_from(&normal_ints);
                            let escaping_is_empty = escaping.is_empty();
                            for (aliases, ints) in &escaping {
                                self.aliases.join(aliases);
                                self.join_ints(ints);
                            }
                            self.collect_throws = true;
                            self.bound_arm = self.bound_arm.wrapping_add(1);
                            self.visit_stmt(finally);
                            let finally_throw_states = std::mem::take(&mut self.throw_states);
                            self.collect_throws = outer_collect;
                            let escaping_aliases = self.aliases.clone();
                            let escaping_ints = self.ints.clone();
                            if always_completes_abruptly(finally) {
                                escaping.clear();
                            } else {
                                for (aliases, ints) in &mut escaping {
                                    aliases.clone_from(&escaping_aliases);
                                    ints.clone_from(&escaping_ints);
                                }
                            }
                            escaping.extend(finally_throw_states);
                            if escaping_is_empty {
                                after = escaping_aliases;
                                after_ints = escaping_ints;
                            } else {
                                self.aliases = normal_aliases;
                                self.ints = normal_ints;
                                self.collect_throws = true;
                                self.bound_arm = self.bound_arm.wrapping_add(1);
                                self.visit_stmt(finally);
                                let _ = std::mem::take(&mut self.throw_states);
                                self.collect_throws = outer_collect;
                                after = self.aliases.clone();
                                after_ints.clone_from(&self.ints);
                            }
                        } else if abrupt && !transfers {
                            if let Some((aliases, ints)) = caught {
                                after = aliases;
                                after_ints = ints;
                            } else {
                                after = AliasState::default();
                                after_ints = HashMap::new();
                            }
                        }
                        if outer_collect {
                            outer_throw_states.extend(escaping);
                        }
                        self.throw_states = outer_throw_states;
                        self.aliases = after;
                        self.ints = after_ints;
                    }
                    HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => {}
                }
            }

            fn visit_expr(&mut self, expr: &HirExpr) {
                if matches!(
                    expr,
                    HirExpr::Call { .. }
                        | HirExpr::New { .. }
                        | HirExpr::Await { .. }
                        | HirExpr::Yield { .. }
                ) {
                    self.note_throw();
                }
                match expr {
                    HirExpr::Closure { .. } => {
                        let effect = self.scan_closure(expr);
                        self.drop_closure_effect(&effect);
                    }
                    HirExpr::Assignment { target, value, .. } => match target.as_ref() {
                        HirExpr::Local { id, .. } => {
                            if let HirExpr::Closure { .. } = value.as_ref() {
                                self.bind_closure(*id, value);
                                self.forget_local_bind(*id);
                            } else {
                                self.visit_expr(value);
                                self.closure_effects.remove(id);
                                self.note_alias_write(*id);
                                match value.as_ref() {
                                    HirExpr::Local { id: source, .. } => {
                                        self.aliases.bind(*id, *source);
                                        self.note_local_bind(*id, *source);
                                        self.inherit_closure_effect(*id, value);
                                    }
                                    other => {
                                        self.aliases.set_object(*id, object_token(other));
                                        self.forget_local_bind(*id);
                                    }
                                }
                                self.set_int(*id, None);
                                if let HirExpr::Int(value, _) = value.as_ref() {
                                    self.ints.insert(*id, *value);
                                }
                            }
                        }
                        HirExpr::Global { .. } => {
                            self.visit_expr(target);
                            self.visit_expr(value);
                        }
                        other => {
                            if let Some((id, name)) = mutation_root_entry(member_chain_root(other))
                            {
                                self.record(id, name, expr.span());
                            }
                            self.visit_expr(target);
                            self.visit_expr(value);
                        }
                    },
                    HirExpr::CompoundUpdate {
                        target, op, rhs, ..
                    } => {
                        if !matches!(
                            target.as_ref(),
                            HirExpr::Local { .. } | HirExpr::Global { .. }
                        ) && let Some((id, name)) =
                            mutation_root_entry(member_chain_root(target))
                        {
                            self.record(id, name, expr.span());
                        }
                        let updated = match target.as_ref() {
                            HirExpr::Local { id, .. } => {
                                let current = self.ints.get(id).copied();
                                let rhs = self.eval_int(rhs);
                                match (current, rhs) {
                                    (Some(current), Some(rhs)) => match op {
                                        HirBinaryOp::Add => current.checked_add(rhs),
                                        HirBinaryOp::Sub => current.checked_sub(rhs),
                                        HirBinaryOp::Mul => current.checked_mul(rhs),
                                        _ => None,
                                    },
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        self.visit_expr(target);
                        self.visit_expr(rhs);
                        if let HirExpr::Local { id, .. } = target.as_ref() {
                            self.set_int(*id, updated);
                        }
                    }
                    HirExpr::Unary {
                        op: HirUnaryOp::Delete,
                        expr: deleted,
                        ..
                    } => {
                        if let Some((id, name)) = mutation_root_entry(member_chain_root(deleted)) {
                            self.record(id, name, expr.span());
                        }
                        self.visit_expr(deleted);
                    }
                    HirExpr::Call { callee, args, .. } => {
                        if let HirCallee::Indirect(callee) = callee
                            && let HirExpr::Field { owner, .. } = callee.as_ref()
                            && let Some((id, name)) = mutation_root_entry(member_chain_root(owner))
                        {
                            self.record(id, name, expr.span());
                        }
                        for arg in args {
                            self.visit_expr(arg);
                        }
                        if let HirCallee::Indirect(callee) = callee {
                            match callee.as_ref() {
                                HirExpr::Closure { .. } => {
                                    let effect = self.scan_closure(callee);
                                    self.apply_effect(&effect);
                                }
                                HirExpr::Local { id, .. } => {
                                    self.visit_expr(callee);
                                    self.apply_closure(*id);
                                }
                                _ => self.visit_expr(callee),
                            }
                        }
                    }
                    _ => walk_expr(self, expr),
                }
            }
        }
        let Some(frame) = self.capture_check_frames.pop() else {
            return;
        };
        if frame.captures.is_empty() && frame.inherited.is_empty() {
            return;
        }
        let mut exempt: Vec<(String, CoreSpan)> = Vec::new();
        collect_for_header_writes(ast, &mut exempt);
        let mut scan = WriteScan {
            writes: Vec::new(),
            closure_depth: 0,
            loops: Vec::new(),
        };
        for stmt in body {
            scan.visit_stmt(stmt);
        }
        let mut mutation_scan = MutationScan {
            mutations: Vec::new(),
            aliases: AliasState::default(),
            ints: HashMap::new(),
            closure_effects: HashMap::new(),
            closure_depth: 0,
            closure_assigned: Vec::new(),
            closure_bound: Vec::new(),
            bound_arm: 0,
            loops: Vec::new(),
            collect_throws: false,
            throw_states: Vec::new(),
        };
        mutation_scan.visit_stmts(body);
        let mutations = mutation_scan.mutations;
        let bases = collect_class_parents(&senv.program.declarations);
        let mut constructions = ConstructionScan {
            capture_fields: &self.class_capture_fields,
            bases: &bases,
            first: HashMap::new(),
            loops: Vec::new(),
        };
        for stmt in body {
            constructions.visit_stmt(stmt);
        }
        let first_construction = constructions.first;
        let before_construction =
            |binding: Option<LocalId>, span: CoreSpan, in_closure: bool, loops: &[u32]| {
                !in_closure
                    && binding.is_some_and(|binding| {
                        first_construction
                            .get(&binding)
                            .is_some_and(|(first, first_loops)| {
                                span.end <= *first
                                    && !loops.iter().any(|id| first_loops.contains(id))
                            })
                    })
            };
        let written = |binding: Option<LocalId>, source: &Atom| {
            scan.writes.iter().any(|entry| {
                mutation_matches_entry(
                    entry.id,
                    entry.name.as_deref(),
                    entry.span,
                    binding,
                    source,
                    &exempt,
                ) && !before_construction(binding, entry.span, entry.in_closure, &entry.loops)
            })
        };
        let mutated = |binding: Option<LocalId>, source: &Atom| {
            mutations.iter().any(|entry| {
                let through_alias = binding.is_some_and(|binding| {
                    entry.id.is_some_and(|id| entry.aliases.shares(id, binding))
                });
                (through_alias
                    || mutation_matches_entry(
                        entry.id,
                        entry.name.as_deref(),
                        entry.span,
                        binding,
                        source,
                        &exempt,
                    ))
                    && !before_construction(binding, entry.span, entry.in_closure, &entry.loops)
            })
        };
        let mut reported: Vec<Atom> = Vec::new();
        let report_write = |source: &Atom, span: CoreSpan, senv: &mut SkeletonEnv| {
            senv.diagnostics.push(Diagnostic::error(
                "E0419",
                format!(
                    "the local `{}` is read by a method of a local class but is assigned in the \
                     enclosing function; the class keeps a snapshot taken at construction, so the \
                     method could read a stale value; declare the variable `const`, keep it \
                     unassigned, or pass the value as a parameter",
                    source.as_str()
                ),
                span,
            ));
        };
        let report_mutate = |source: &Atom, span: CoreSpan, senv: &mut SkeletonEnv| {
            senv.diagnostics.push(Diagnostic::error(
                "E0419",
                format!(
                    "the local `{}` is read by a method of a local class but the object it holds is \
                     modified in the enclosing function after the class is constructed; the class \
                     keeps a copy taken at construction, so the method could read stale contents; \
                     modify the object before constructing the class or pass it as a parameter",
                    source.as_str()
                ),
                span,
            ));
        };
        for record in &frame.captures {
            if record.construction_only {
                continue;
            }
            if written(Some(record.binding), &record.source) {
                report_write(&record.source, record.span, senv);
                reported.push(record.source.clone());
            } else if record.mutable_reference && mutated(Some(record.binding), &record.source) {
                report_mutate(&record.source, record.span, senv);
                reported.push(record.source.clone());
            }
        }
        for (source, span) in &frame.inherited {
            if written(None, source) {
                report_write(source, *span, senv);
                reported.push(source.clone());
            }
        }
        if let Some(parent) = self.capture_check_frames.last_mut() {
            for record in &frame.captures {
                if !reported
                    .iter()
                    .any(|name| name.as_str() == record.source.as_str())
                {
                    parent.inherit(record.source.clone(), record.span);
                }
            }
            for (source, span) in &frame.inherited {
                if !reported.iter().any(|name| name.as_str() == source.as_str()) {
                    parent.inherit(source.clone(), *span);
                }
            }
        }
    }

    pub(crate) fn walk_local_class_field_inits(
        &mut self,
        senv: &mut SkeletonEnv,
        class: &Class<'_>,
        ty: TypeId,
        scope: &mut BodyScope,
    ) {
        let fields = senv
            .program
            .class_fields
            .get(&ty)
            .cloned()
            .unwrap_or_default();
        let class_name = class
            .id
            .as_ref()
            .map_or_else(|| Atom::from(""), |id| Atom::from(id.name.as_str()));
        self.private_class_stack.push(PrivateClassFrame {
            ty,
            class_name,
            members: collect_private_members(class, ty),
        });
        scope.push();
        scope.declare_param("this", LocalId::from_raw(FIELD_INIT_RECEIVER_ID), ty);
        let body_id = scope.body_id();
        let mut enclosing_reads: Vec<(Atom, LocalId, TypeId, CoreSpan)> = Vec::new();
        let mut walked_inits: Vec<(Atom, HirExpr)> = Vec::new();
        for element in &class.body.body {
            let oxc_ast::ast::ClassElement::PropertyDefinition(p) = element else {
                continue;
            };
            if p.r#static {
                continue;
            }
            let Some(value) = &p.value else {
                continue;
            };
            let Some(field_name) = self.lowered_class_key_hir_name(ty, &p.key) else {
                continue;
            };
            let display_name = p.key.private_name().map_or_else(
                || field_name.as_str().to_owned(),
                |private| format!("#{}", private.as_str()),
            );
            let span = core_span_from_oxc(value.span());
            let field_ty = fields.iter().find(|f| f.name == field_name).map(|f| f.ty);
            if field_init_hir(value, field_ty, senv.types, span).is_some() {
                continue;
            }
            if matches!(value, Expression::ClassExpression(_)) {
                continue;
            }
            if field_ty.is_none_or(|ty| matches!(senv.types.resolve(ty), None | Some(Type::Error)))
            {
                senv.diagnostics.push(Diagnostic::warning(
                    "E0406",
                    format!(
                        "class field initializer for `{display_name}` is not supported in AOT \
                         (only literal number/string/bool initializers are); the field will \
                         default to its zero value"
                    ),
                    span,
                ));
                continue;
            }
            let declaration_count = senv.program.decl_count();
            let diagnostic_count = senv.diagnostics.len();
            let declared_element_ty =
                field_ty.and_then(|field_ty| match senv.types.resolve(field_ty) {
                    Some(Type::Array { element }) => Some(*element),
                    _ => None,
                });
            let walked = if let (Some(element_ty), Expression::ArrayExpression(array)) =
                (declared_element_ty, value)
                && matches!(senv.types.resolve(element_ty), Some(Type::Fn { .. }))
            {
                self.walk_array_expression_with_element(senv, array, scope, Some(element_ty))
            } else {
                self.walk_expr(senv, value, scope)
            };
            let mut walked = walked;
            if let Some(field_ty) = field_ty {
                if let Some(Type::Array { element }) = senv.types.resolve(field_ty) {
                    self.array_literal_hints
                        .insert(value.span().start, *element);
                }
                crate::skeleton::coerce_array_literal_to_declared(
                    &mut walked,
                    field_ty,
                    senv.types,
                );
            }
            if field_init_throw_escapes(&walked, senv.types) {
                senv.report_unsupported(
                    "E0416",
                    format!(
                        "the initializer of `{display_name}` contains a closure that throws, and a \
                         field initializer cannot propagate an error; move the initializer into the \
                         constructor, or handle the error inside the closure"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            if field_init_calls_a_closure_without_a_return_type(&walked, senv.types) {
                senv.report_unsupported(
                    "E0416",
                    format!(
                        "the initializer of `{display_name}` calls a closure whose return type \
                         cannot be inferred, so the AOT lowering cannot type the error slots of its \
                         `try` statements and the generated crate would not compile; annotate the \
                         closure's return type, or move the initializer into the constructor"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            if field_init_iterates_over_an_untyped_value(&walked, senv.types) {
                senv.report_unsupported(
                    "E0416",
                    format!(
                        "the initializer of `{display_name}` iterates over a value the AOT \
                         frontend cannot type (for example an array spread whose element type is \
                         unknown), so the generated crate would not compile; give the iterated \
                         value a concrete array type, or move the loop into the constructor"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            let unannotated_arrows: Vec<CoreSpan> = senv
                .diagnostics
                .iter()
                .skip(diagnostic_count)
                .filter(|diagnostic| {
                    diagnostic.code.as_str() == RETURN_TYPE_INFERENCE_CODE
                        && diagnostic.severity == Severity::Warning
                })
                .map(|diagnostic| diagnostic.span)
                .collect();
            if let Some(defect) = field_init_declares_a_closure_without_a_return_type(
                &walked,
                senv.types,
                senv.program,
                &unannotated_arrows,
            ) {
                let message = match defect {
                    DeclarationDefect::UninferrableReturnType => format!(
                        "the initializer of `{display_name}` declares a closure whose return type \
                         cannot be inferred, so the AOT lowering cannot type the error slots of its \
                         `try` statements and the generated crate would not compile; annotate the \
                         closure's return type, or move the initializer into the constructor"
                    ),
                    DeclarationDefect::ReturnValueDoesNotFitTheReturnType => format!(
                        "the initializer of `{display_name}` selects between closures with a ternary, \
                         and one of them returns a value its annotated return type cannot hold, so \
                         the generated crate would not compile; make every returned value match the \
                         annotated return type, or move the initializer into the constructor"
                    ),
                    DeclarationDefect::VoidValueWrapperUse => format!(
                        "the initializer of `{display_name}` selects between closures with a ternary, \
                         and the value of that closure is used even though its return type is `void`, \
                         so the generated crate would not compile; call it as a statement and return a \
                         value of the declared type instead"
                    ),
                    DeclarationDefect::NullishResultDoesNotFitTheDeclaredType { source } => {
                        match describe_nullish_kinds(nullish_kinds_of(senv.types, source)) {
                            Some(kinds) => format!(
                                "the initializer of `{display_name}` stores a closure value whose \
                                 declared return type may be {kinds}, where the surrounding type \
                                 cannot hold {kinds} or cannot be represented in Rust, so the \
                                 generated crate would not compile; handle the nullish case first, \
                                 or declare the local with a type the AOT frontend can represent"
                            ),
                            None => format!(
                                "the initializer of `{display_name}` stores a closure value whose \
                                 declared return type cannot be represented in Rust, so the \
                                 generated crate would not compile; declare the local with a type \
                                 the AOT frontend can represent"
                            ),
                        }
                    }
                    DeclarationDefect::NullishKindDoesNotMatchTheDeclaredType {
                        source,
                        target,
                        can_produce,
                    } => {
                        let source_desc =
                            describe_nullish_kinds(source).unwrap_or("a nullish value");
                        let missing = describe_nullish_kinds(missing_nullish_kinds(source, target))
                            .unwrap_or("the nullish value");
                        let stored_as =
                            describe_nullish_kinds(target).unwrap_or("the other nullish kind");
                        if can_produce {
                            format!(
                                "the initializer of `{display_name}` stores a closure value whose \
                                 declared return type may be {source_desc}, where the declared \
                                 local's type cannot hold {missing} as the same nullish kind, so a \
                                 stored {missing} would be represented as {stored_as} and the \
                                 generated crate would compute a different result; handle the \
                                 nullish case first, or declare the local with the same nullish kind"
                            )
                        } else {
                            format!(
                                "the initializer of `{display_name}` stores a closure value whose \
                                 declared return type may be {source_desc}, where the declared \
                                 local's type cannot hold {missing} as the same nullish kind, so a \
                                 stored {missing} cannot be represented correctly; the closure's \
                                 body never produces {missing}, so the generated crate would \
                                 compute the same result; handle the nullish case first, or declare \
                                 the local with the same nullish kind"
                            )
                        }
                    }
                    DeclarationDefect::ValueThatIsNotCallable(defect) => callee_defect_message(
                        defect,
                        &format!("the initializer of `{display_name}`"),
                    ),
                };
                senv.report_unsupported("E0416", message.as_str(), value.span());
                continue;
            }
            if field_init_returns_a_nullish_value_the_ret_cannot_hold(&walked, senv.types) {
                senv.report_unsupported(
                    "E0416",
                    format!(
                        "the initializer of `{display_name}` returns a `void` or possibly-`undefined` \
                         value where the enclosing closure's annotated return type cannot hold it, so \
                         the generated crate would not compile; return a value of the declared type \
                         instead"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            let lifts_a_throwing_generator = field_init_lifts_a_throwing_generator(
                &senv.program.declarations[declaration_count..],
                senv.types,
            );
            let async_marks: Vec<CoreSpan> = senv
                .diagnostics
                .iter()
                .skip(diagnostic_count)
                .filter(|diagnostic| {
                    diagnostic.code.as_str() == "E0502" && diagnostic.severity == Severity::Warning
                })
                .map(|diagnostic| diagnostic.span)
                .collect();
            let lowers_an_unannotated_async_closure =
                field_init_lowers_an_unannotated_async_closure(&walked, &async_marks, senv.types);
            if lifts_a_throwing_generator {
                senv.report_unsupported(
                    "E0416",
                    format!(
                        "the initializer of `{display_name}` declares a generator whose body \
                         throws; this AOT target lowers such a generator into a wrapper the field \
                         initializer cannot represent, so the generated crate would not compile; \
                         move the generator out of the initializer, or handle the error inside it"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            if lowers_an_unannotated_async_closure {
                senv.report_unsupported(
                    "E0416",
                    format!(
                        "the initializer of `{display_name}` declares an async function whose \
                         return type cannot be inferred; this AOT target lowers such a function \
                         into a closure value the field initializer cannot represent, so the \
                         generated crate would not compile; annotate the async function's return \
                         type, or move it out of the initializer"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            if field_init_reads_the_instance(&walked) {
                senv.report_unsupported(
                    "E0419",
                    format!(
                        "the initializer of `{display_name}` reads the instance it is stored in \
                         (`this` or one of its members); a field initializer is evaluated before \
                         that instance exists in this AOT target, so the initializer cannot be \
                         represented; compute the value in the constructor instead"
                    )
                    .as_str(),
                    value.span(),
                );
                continue;
            }
            collect_enclosing_local_reads(&walked, scope, &mut enclosing_reads);
            walked_inits.push((field_name, walked));
        }
        scope.pop();
        self.private_class_stack.pop();
        if !enclosing_reads.is_empty() {
            self.class_decl_body.entry(ty).or_insert(body_id);
            let entries = self.class_capture_fields.entry(ty).or_default();
            for (source, binding, binding_ty, capture_span) in enclosing_reads {
                if entries
                    .iter()
                    .any(|(_, _, existing, _, _)| existing.raw() == binding.raw())
                {
                    continue;
                }
                entries.push((Atom::from(""), source, binding, binding_ty, capture_span));
            }
        }
        if walked_inits.is_empty() {
            return;
        }
        let inits = senv.program.class_field_inits.entry(ty).or_default();
        for init in walked_inits {
            if inits.iter().any(|(name, _)| *name == init.0) {
                continue;
            }
            inits.push(init);
        }
    }

    pub(crate) fn fresh_anon_class_name(&mut self, senv: &SkeletonEnv<'_>) -> Atom {
        let module_id = senv.program.module.raw();
        let seq = self.next_anon_class_id;
        self.next_anon_class_id = self.next_anon_class_id.saturating_add(1);
        Atom::from(format!("__class_m{module_id}_{seq}"))
    }

    pub(crate) fn register_static_methods(
        &mut self,
        senv: &mut SkeletonEnv,
        hir_class: &HirClass,
        class_name: &Atom,
    ) {
        if class_name.as_str().is_empty() {
            return;
        }
        let mut methods: HashMap<Atom, (Atom, TypeId, TypeId)> = HashMap::new();
        for method in &hir_class.methods {
            let is_static = method
                .params
                .first()
                .is_none_or(|param| param.name.as_str() != "this");
            if !is_static {
                continue;
            }
            if self
                .class_accessor_names
                .get(&hir_class.ty)
                .is_some_and(|names| names.contains(&method.name))
            {
                continue;
            }
            let fn_ty = senv.types.intern(&Type::Fn {
                params: method.params.iter().map(|param| param.ty).collect(),
                optional: method.params.iter().map(|param| param.optional).collect(),
                ret: method.ret,
                err: None,
                variadic: method.params.last().is_some_and(|param| param.rest),
            });
            methods.insert(
                method.name.clone(),
                (
                    Atom::from(format!("{}::{}", class_name.as_str(), method.name.as_str())),
                    method.ret,
                    fn_ty,
                ),
            );
        }
        if !methods.is_empty() {
            for (method_name, (global, _, _)) in &methods {
                if let Some(captures) = self
                    .pending_static_captures
                    .get(&(hir_class.ty, method_name.clone()))
                {
                    let captured = captures
                        .iter()
                        .map(|(_, capture)| capture.clone())
                        .collect();
                    self.static_method_captures.insert(global.clone(), captured);
                }
            }
            self.static_method_globals.insert(hir_class.ty, methods);
        }
    }

    fn resolve_class_parent_name(
        senv: &mut SkeletonEnv,
        expr: &Expression<'_>,
        scope: Option<&BodyScope>,
    ) -> Option<Atom> {
        if let Some(scope) = scope
            && let Expression::Identifier(id) = expr
        {
            match scope.nearest_class_binding(id.name.as_str()) {
                ClassLookup::Class(binding) => return Some(binding.unique),
                ClassLookup::Shadowed => {
                    senv.report_unsupported(
                        UNSUPPORTED_DECL_CODE,
                        format!(
                            "the class extends `{name}`, but the nearest `{name}` in scope is not \
                             a class value; the local binding shadows any outer class of that \
                             name, so the parent cannot be resolved",
                            name = id.name.as_str()
                        )
                        .as_str(),
                        id.span,
                    );
                    return None;
                }
                ClassLookup::Missing => {}
            }
        }
        if let Expression::Identifier(id) = expr {
            let shadowed = senv.value_declaration_defines(id.name.as_str());
            if senv.refuse_finalization_registry_value(
                id.name.as_str(),
                shadowed,
                core_span_from_oxc(id.span),
            ) {
                return None;
            }
        }
        senv.resolve_superclass_name(expr)
    }

    fn static_property_ty(
        &mut self,
        senv: &mut SkeletonEnv,
        p: &oxc_ast::ast::PropertyDefinition<'_>,
        scope: Option<&BodyScope>,
    ) -> TypeId {
        let ty = self.class_property_ty(senv, p, None, scope);
        if p.optional && p.value.is_none() {
            return crate::util::with_undefined(senv.types, ty);
        }
        ty
    }

    fn class_property_ty(
        &mut self,
        senv: &mut SkeletonEnv,
        p: &oxc_ast::ast::PropertyDefinition<'_>,
        type_params: Option<&TypeParamMap>,
        scope: Option<&BodyScope>,
    ) -> TypeId {
        let mut ty = self.resolve_ts_type_from_annotation_with_params_in_scope(
            senv,
            p.type_annotation.as_deref(),
            type_params,
            scope,
        );
        if p.type_annotation.is_none()
            && matches!(senv.types.resolve(ty), None | Some(Type::Error))
            && let Some(value) = &p.value
        {
            if matches!(value, Expression::ClassExpression(_)) {
                return senv.types.intern(&Type::I64);
            }
            if let Some(init) = literal_value_hir(value, core_span_from_oxc(value.span()))
                && let Some(inferred) = crate::expr::literal_hir_ty(senv.types, &init)
            {
                ty = inferred;
            } else if let Some(numeric) = folded_numeric_literal(value) {
                let span = core_span_from_oxc(value.span());
                ty = senv.types.intern(&match folded_number_hir(numeric, span) {
                    HirExpr::Float(..) => Type::F64,
                    _ => Type::I64,
                });
            } else if let Expression::Identifier(id) = value
                && let Some(scope) = scope
                && let Some(binding_ty) = scope
                    .type_of_visible(id.name.as_str())
                    .or_else(|| global_decl_ty(senv, id.name.as_str()))
                && !matches!(senv.types.resolve(binding_ty), None | Some(Type::Error))
            {
                ty = binding_ty;
            }
        }
        ty
    }

    fn collect_class_fields(
        &mut self,
        senv: &mut SkeletonEnv,
        class: &Class<'_>,
        class_ty: TypeId,
        type_params: Option<&TypeParamMap>,
        scope: Option<&BodyScope>,
    ) -> Vec<HirField> {
        class
            .body
            .body
            .iter()
            .filter_map(|m| {
                let oxc_ast::ast::ClassElement::PropertyDefinition(p) = m else {
                    return None;
                };
                if p.r#static {
                    return None;
                }
                let Some(name) = self.lowered_class_key_hir_name(class_ty, &p.key) else {
                    if !matches!(p.key, oxc_ast::ast::PropertyKey::PrivateIdentifier(_)) {
                        senv.report_unsupported(
                            UNSUPPORTED_DECL_CODE,
                            COMPUTED_CLASS_KEY_MESSAGE,
                            p.key.span(),
                        );
                    }
                    return None;
                };
                let ty = self.class_property_ty(senv, p, type_params, scope);
                let ty = if p.optional {
                    crate::util::with_undefined(senv.types, ty)
                } else {
                    ty
                };
                Some(HirField {
                    name,
                    ty,
                    declare: p.declare,
                    inferred: p.type_annotation.is_none(),
                })
            })
            .collect()
    }

    pub(crate) fn register_static_fields(
        &mut self,
        senv: &mut SkeletonEnv,
        class: &Class<'_>,
        ty: TypeId,
        scope: Option<&BodyScope>,
    ) {
        let class_name = class.id.as_ref().map_or("", |id| id.name.as_str());
        let mut statics: HashMap<Atom, (Atom, TypeId)> = HashMap::new();
        for element in &class.body.body {
            let oxc_ast::ast::ClassElement::PropertyDefinition(p) = element else {
                continue;
            };
            if !p.r#static {
                continue;
            }
            if p.declare {
                let Some(field_name) = self.lowered_class_key_hir_name(ty, &p.key) else {
                    continue;
                };
                let field_ty = self.static_property_ty(senv, p, scope);
                self.declared_static_fields
                    .entry(ty)
                    .or_default()
                    .insert(field_name.clone(), field_ty);
                if nullish_kinds_of(senv.types, field_ty).undefined {
                    statics.insert(
                        field_name.clone(),
                        (
                            static_field_global_name(class_name, field_name.as_str(), ty),
                            field_ty,
                        ),
                    );
                }
                continue;
            }
            let Some(field_name) = self.lowered_class_key_hir_name(ty, &p.key) else {
                continue;
            };
            let field_ty = self.static_property_ty(senv, p, scope);
            statics.insert(
                field_name.clone(),
                (
                    static_field_global_name(class_name, field_name.as_str(), ty),
                    field_ty,
                ),
            );
        }
        if !statics.is_empty() {
            self.static_field_globals.insert(ty, statics);
        }
    }

    pub(crate) fn pre_register_class_fields(
        &mut self,
        senv: &mut SkeletonEnv,
        program: &Program<'_>,
    ) {
        for stmt in &program.body {
            let class_opt: Option<&Class<'_>> = if let Some(decl) = stmt.as_declaration() {
                if let Declaration::ClassDeclaration(c) = decl {
                    Some(c)
                } else {
                    None
                }
            } else if let Some(m) = stmt.as_module_declaration() {
                if let oxc_ast::ast::ModuleDeclaration::ExportNamedDeclaration(e) = m
                    && let Some(Declaration::ClassDeclaration(c)) = e.declaration.as_ref()
                {
                    Some(c)
                } else {
                    None
                }
            } else {
                None
            };
            let Some(class) = class_opt else {
                continue;
            };
            let Some(id) = class.id.as_ref() else {
                continue;
            };
            let Some(ty) = self.class_types.get(id.name.as_str()).copied() else {
                continue;
            };
            self.register_static_fields(senv, class, ty, None);
            if class
                .type_parameters
                .as_ref()
                .is_some_and(|p| !p.params.is_empty())
            {
                continue;
            }
            if senv.program.class_fields.contains_key(&ty) {
                continue;
            }
            let fields = {
                self.private_class_stack.push(PrivateClassFrame {
                    ty,
                    class_name: Atom::from(id.name.as_str()),
                    members: collect_private_members(class, ty),
                });
                let fields = self.collect_class_fields(senv, class, ty, None, None);
                self.private_class_stack.pop();
                fields
            };
            for element in &class.body.body {
                let oxc_ast::ast::ClassElement::PropertyDefinition(p) = element else {
                    continue;
                };
                if p.r#static {
                    continue;
                }
                let (Some(value), Some(key_name)) = (&p.value, p.key.static_name()) else {
                    continue;
                };
                let Expression::ClassExpression(class_expr) = value else {
                    continue;
                };
                let field_name = Atom::from(key_name.as_ref());
                let holds_tag = fields
                    .iter()
                    .find(|f| f.name == field_name)
                    .is_some_and(|f| matches!(senv.types.resolve(f.ty), Some(Type::I64)));
                if !holds_tag {
                    continue;
                }
                let mut scratch = crate::scope::BodyScope::new(0);
                let built = self.walk_class_expression(senv, class_expr, &mut scratch);
                if let HirExpr::DefaultConstruct { ty: class_ty, .. } = built {
                    self.class_value_fields
                        .entry(ty)
                        .or_default()
                        .entry(field_name.clone())
                        .or_default()
                        .push(class_ty);
                    self.class_value_field_initials
                        .entry(ty)
                        .or_default()
                        .entry(field_name)
                        .or_default()
                        .push(class_ty);
                }
            }
            senv.program.class_fields.insert(ty, fields);
        }
    }

    fn build_method(
        &mut self,
        senv: &mut SkeletonEnv,
        md: &oxc_ast::ast::MethodDefinition<'_>,
        class_ty: TypeId,
        class_type_param_map: &TypeParamMap,
        scope: Option<&BodyScope>,
    ) -> HirFunction {
        let value = &*md.value;
        let base_name = self
            .lowered_class_key_hir_name(class_ty, &md.key)
            .unwrap_or_else(|| Atom::from(""));
        let method_name = match md.kind {
            MethodDefinitionKind::Get => Atom::from(format!("__get_{base_name}")),
            MethodDefinitionKind::Set => Atom::from(format!("__set_{base_name}")),
            _ => base_name.clone(),
        };

        let (method_type_param_ids, method_param_map) = build_type_param_context(
            senv.types,
            &mut self.next_generic_param,
            value.type_parameters.as_deref(),
        );
        let mut combined_map = TypeParamMap::new();
        for (k, v) in class_type_param_map
            .iter_bindings()
            .chain(method_param_map.iter_bindings())
        {
            combined_map.bind(k, v);
        }

        let needs_synthetic_this = !md.r#static;
        let strict = true;
        crate::util::validate_unique_param_bindings(senv, &value.params, strict);
        let prev_strict = self.strict;
        self.strict = strict;
        let ret = if value.return_type.is_some() {
            if value.generator {
                self.resolve_generator_ret_ty(
                    senv,
                    value.return_type.as_deref(),
                    Some(&combined_map),
                    value.r#async,
                )
            } else {
                self.resolve_ts_type_from_annotation_with_params_in_scope(
                    senv,
                    value.return_type.as_deref(),
                    Some(&combined_map),
                    scope,
                )
            }
        } else {
            senv.error_ty()
        };
        let ret_hint = crate::param_infer::return_hint_ty(
            senv,
            value.return_type.is_some().then_some(ret),
            value.r#async,
            value.generator,
        );
        let hints = Self::infer_param_hints(
            senv,
            value.body.as_deref(),
            &value.params.items,
            ret_hint,
            Some(class_ty),
            false,
            scope,
        );
        let (method_params, extra_locals) = self.build_params_and_locals(
            senv,
            &value.params,
            u32::from(needs_synthetic_this),
            Some(&combined_map),
            Some(&hints),
            scope,
        );
        let mut params = Vec::with_capacity(method_params.len() + 1);
        if needs_synthetic_this {
            params.push(HirParam {
                id: LocalId::from_raw(0),
                name: Atom::from("this"),
                ty: class_ty,
                optional: false,
                rest: false,
            });
        }
        params.extend(method_params);
        self.type_param_stack.push(combined_map.clone());
        let saved_static = self.in_static_method;
        self.in_static_method = md.r#static;
        let (body, _) = self.walk_function_body(
            senv,
            &FunctionBodyInput {
                body: value.body.as_deref(),
                params: &params,
                extra_locals: &extra_locals,
                items: &value.params.items,
                item_offset: usize::from(needs_synthetic_this),
                param_base: 0,
                outer_classes: scope,
            },
            value.generator,
            true,
            true,
        );
        self.in_static_method = saved_static;
        self.type_param_stack.pop();
        self.strict = prev_strict;

        report_calls_of_values_that_are_not_callable(senv, &body);

        let ret = if value.return_type.is_none() {
            Self::infer_or_report_return_ty(
                &body,
                core_span_from_oxc(value.span()),
                value.r#async,
                value.generator,
                senv,
            )
        } else if value.generator {
            ret
        } else {
            crate::expr::widen_absent_optional_return(ret, &body, senv.types)
        };
        self.class_method_rets
            .insert((class_ty, method_name.clone(), md.r#static), ret);
        if matches!(md.kind, MethodDefinitionKind::Get) {
            self.class_method_rets
                .entry((class_ty, base_name.clone(), md.r#static))
                .or_insert(ret);
        }

        HirFunction {
            name: method_name,
            params,
            ret,
            throws: None,
            body,
            is_async: value.r#async,
            is_generator: value.generator,
            is_exported: false,
            type_params: method_type_param_ids,
            async_info: None,
        }
    }

    pub(crate) fn handle_type_alias(
        &mut self,
        senv: &mut SkeletonEnv,
        a: &oxc_ast::ast::TSTypeAliasDeclaration<'_>,
    ) {
        let name = Atom::from(a.id.name.as_str());
        let target = self.resolve_ts_type(senv, Some(&a.type_annotation));
        senv.program
            .push_decl(ts_aot_ir_hir::HirDecl::TypeAlias { name, target });
    }

    fn handle_variable_declaration(
        &mut self,
        senv: &mut SkeletonEnv,
        v: &oxc_ast::ast::VariableDeclaration<'_>,
    ) {
        for declarator in &v.declarations {
            let Some(ident) = binding_pattern_name(&declarator.id) else {
                senv.report_unsupported(
                    UNSUPPORTED_DECL_CODE,
                    "variable declaration with destructuring is not supported in foundation",
                    v.span,
                );
                continue;
            };
            let name = Atom::from(ident.as_str());
            let mut ty = if declarator.type_annotation.is_some() {
                self.resolve_ts_type_from_annotation(senv, declarator.type_annotation.as_deref())
            } else {
                senv.error_ty()
            };
            let init = declarator
                .init
                .as_ref()
                .map(|init_expr| self.walk_top_level_init(senv, init_expr));
            if declarator.type_annotation.is_none()
                && matches!(senv.types.resolve(ty), None | Some(Type::Error))
                && let Some(t) = init
                    .as_ref()
                    .and_then(|e| crate::skeleton::recover_init_ty(senv.program, senv.types, e))
            {
                ty = t;
            }
            match v.kind {
                oxc_ast::ast::VariableDeclarationKind::Let => {
                    self.module_lets.insert(name.as_str().to_owned());
                }
                oxc_ast::ast::VariableDeclarationKind::Var => {
                    self.module_vars.insert(name.as_str().to_owned());
                }
                oxc_ast::ast::VariableDeclarationKind::Const
                | oxc_ast::ast::VariableDeclarationKind::Using
                | oxc_ast::ast::VariableDeclarationKind::AwaitUsing => {
                    if let Some(init_expr) = init.as_ref().filter(|e| is_const_initializer(e)) {
                        let facts = self.class_value_poison_facts(0, init_expr);
                        self.class_value_poisoned_globals
                            .insert(name.as_str().to_owned(), facts);
                    }
                }
            }
            self.emit_top_level_let(
                senv,
                name,
                ty,
                init,
                v.span,
                declarator.type_annotation.is_none(),
            );
        }
    }

    fn emit_top_level_let(
        &mut self,
        senv: &mut SkeletonEnv,
        name: Atom,
        ty: TypeId,
        init: Option<HirExpr>,
        span: oxc_span::Span,
        inferred: bool,
    ) {
        let mut ty = ty;
        let mut init = init;
        if matches!(
            senv.types.resolve(ty),
            Some(ts_aot_core::Type::Array { .. })
        ) && let Some(init_expr) = init.as_mut()
        {
            crate::skeleton::coerce_array_literal_to_declared(init_expr, ty, senv.types);
        }
        let generic_class = matches!(
            &init,
            Some(HirExpr::DefaultConstruct { ty, .. })
                if senv.program.declarations.iter().any(|d| matches!(
                    d,
                    ts_aot_ir_hir::HirDecl::Class(c)
                        if c.ty == *ty && !c.type_params.is_empty()
                ))
        );
        if let Some(HirExpr::DefaultConstruct {
            ty: class_ty, span, ..
        }) = &init
            && !generic_class
        {
            let (class_ty, class_span) = (*class_ty, *span);
            self.class_types.insert(name.as_str().to_owned(), class_ty);
            self.class_value_globals
                .insert(name.as_str().to_owned(), vec![class_ty]);
            let tag = self.class_value_tag(class_ty);
            init = Some(HirExpr::Int(i128::from(tag), class_span));
            ty = senv.types.intern(&ts_aot_core::Type::I64);
        }
        if let Some(init_expr) = init {
            if is_const_initializer(&init_expr) {
                senv.program.push_decl(HirDecl::Global {
                    name,
                    ty,
                    init: Some(init_expr),
                    inferred,
                });
            } else if self.module {
                senv.program.push_decl(HirDecl::Global {
                    name: name.clone(),
                    ty,
                    init: None,
                    inferred,
                });
                let span = core_span_from_oxc(span);
                let assign = HirExpr::Assignment {
                    target: Box::new(HirExpr::Global { name, ty, span }),
                    value: Box::new(init_expr),
                    ty,
                    span,
                };
                self.tla_main_body.push(TlaMainItem::Expr(assign));
            } else {
                senv.diagnostics.push(Diagnostic::error(
                    UNSUPPORTED_DECL_CODE,
                    format!(
                        "top-level `let {name} = ...` with a non-constant initializer is not \
                         supported in script mode. Wrap the source as a module (e.g. rename \
                         to .mts or pass --module) so the initializer runs inside __tla_main, \
                         or use a const literal initializer (number, bool)."
                    ),
                    core_span_from_oxc(span),
                ));
            }
        } else {
            senv.program.push_decl(HirDecl::Global {
                name,
                ty,
                init: None,
                inferred,
            });
        }
    }

    pub(crate) fn resolve_ts_type(
        &mut self,
        senv: &mut SkeletonEnv,
        ty: Option<&oxc_ast::ast::TSType<'_>>,
    ) -> TypeId {
        self.resolve_ts_type_with_params(senv, ty, None)
    }

    pub(crate) fn resolve_ts_type_silently(
        &mut self,
        senv: &mut SkeletonEnv,
        ty: Option<&oxc_ast::ast::TSType<'_>>,
    ) -> TypeId {
        self.resolve_ts_type_with_params_in_scope(senv, ty, None, None, false, false)
    }

    pub(crate) fn resolve_ts_type_from_annotation(
        &mut self,
        senv: &mut SkeletonEnv,
        ann: Option<&oxc_ast::ast::TSTypeAnnotation<'_>>,
    ) -> TypeId {
        self.resolve_ts_type(senv, ann.map(|a| &a.type_annotation))
    }

    fn resolve_generator_ret_ty(
        &mut self,
        senv: &mut SkeletonEnv,
        ann: Option<&oxc_ast::ast::TSTypeAnnotation<'_>>,
        type_params: Option<&TypeParamMap>,
        is_async: bool,
    ) -> TypeId {
        let inner = ann.map(|a| &a.type_annotation);
        if let Some(TSType::TSTypeReference(reference)) = inner
            && let TSTypeName::IdentifierReference(id) = &reference.type_name
            && is_generator_wrapper(id.name.as_str(), is_async)
            && let Some(arguments) = &reference.type_arguments
            && let Some(yield_ty) = arguments.params.first()
        {
            return self.resolve_ts_type_with_params(senv, Some(yield_ty), type_params);
        }
        self.resolve_ts_type_with_params(senv, inner, type_params)
    }
    pub(crate) fn resolve_ts_type_with_params(
        &mut self,
        senv: &mut SkeletonEnv,
        ty: Option<&TSType<'_>>,
        type_params: Option<&TypeParamMap>,
    ) -> TypeId {
        self.resolve_ts_type_with_params_in_scope(senv, ty, type_params, None, false, true)
    }

    pub(crate) fn resolve_ts_type_with_params_in_scope(
        &mut self,
        senv: &mut SkeletonEnv,
        ty: Option<&TSType<'_>>,
        type_params: Option<&TypeParamMap>,
        scope: Option<&BodyScope>,
        lexical_class_priority: bool,
        report: bool,
    ) -> TypeId {
        if let Some(ts_type) = ty
            && let Some(name) = banned_type_name(ts_type)
        {
            if report {
                let span = core_span_from_oxc(ts_type.span());
                let detail = if name == "never" {
                    ": no value of that type exists, so nothing can be stored, passed or returned. \
                     Drop the annotation (a function that always throws can return `void`) or use \
                     a concrete type."
                } else {
                    ". Use explicit types like `i64`, `string`, or a named struct instead."
                };
                senv.diagnostics.push(Diagnostic::error(
                    "E0401",
                    format!("the type `{name}` is not supported in strict AOT mode{detail}"),
                    span,
                ));
            }
            return senv.types.intern(&Type::Error);
        }
        let scoped_classes = scope.and_then(|scope| {
            let mut merged = scope.visible_class_types();
            if merged.is_empty() {
                return None;
            }
            for (name, ty) in &self.class_types {
                let prefer_scope = lexical_class_priority
                    && merged
                        .get(name)
                        .is_some_and(|scope_ty| *scope_ty != *ty && scope_ty.raw() > ty.raw());
                if prefer_scope || Some(*ty) != self.current_class_ty {
                    merged.entry(name.clone()).or_insert(*ty);
                } else {
                    merged.insert(name.clone(), *ty);
                }
            }
            Some(merged)
        });
        let class_types = scoped_classes.as_ref().unwrap_or(&self.class_types);
        let finalization_registry_shadowed = senv.value_declaration_defines("FinalizationRegistry")
            || senv.capture_type("FinalizationRegistry").is_some()
            || scope.is_some_and(|scope| scope.lookup("FinalizationRegistry").is_some());
        if let Some(id) = {
            let lookup = TypeLookup {
                aliases: Some(&self.resolved_aliases),
                class_types: Some(class_types),
                type_params,
                finalization_registry_shadowed,
            };
            let diagnostics = report.then_some(&mut *senv.diagnostics);
            resolve_simple_type(ty, senv.types, &lookup, diagnostics)
        } {
            id
        } else {
            if report {
                let span = ty.map_or_else(
                    || CoreSpan::new(0, self.source_len),
                    |t| core_span_from_oxc(t.span()),
                );
                senv.diagnostics.push(Diagnostic::warning(
                    TYPE_RESOLUTION_FAILURE_CODE,
                    "could not resolve type annotation",
                    span,
                ));
            }
            senv.types.intern(&Type::Error)
        }
    }

    pub(crate) fn resolve_ts_type_from_annotation_in_scope(
        &mut self,
        senv: &mut SkeletonEnv,
        ann: Option<&oxc_ast::ast::TSTypeAnnotation<'_>>,
        scope: Option<&BodyScope>,
    ) -> TypeId {
        self.resolve_ts_type_with_params_in_scope(
            senv,
            ann.map(|a| &a.type_annotation),
            None,
            scope,
            true,
            true,
        )
    }

    pub(crate) fn resolve_ts_type_from_annotation_in_declaration_scope(
        &mut self,
        senv: &mut SkeletonEnv,
        ann: Option<&oxc_ast::ast::TSTypeAnnotation<'_>>,
        scope: Option<&BodyScope>,
    ) -> TypeId {
        let type_params = self.merged_type_params();
        self.resolve_ts_type_with_params_in_scope(
            senv,
            ann.map(|a| &a.type_annotation),
            type_params.as_ref(),
            scope,
            true,
            true,
        )
    }

    pub(crate) fn resolve_ts_type_from_annotation_with_params(
        &mut self,
        senv: &mut SkeletonEnv,
        ann: Option<&oxc_ast::ast::TSTypeAnnotation<'_>>,
        type_params: Option<&TypeParamMap>,
    ) -> TypeId {
        self.resolve_ts_type_with_params(senv, ann.map(|a| &a.type_annotation), type_params)
    }

    pub(crate) fn resolve_ts_type_from_annotation_with_params_in_scope(
        &mut self,
        senv: &mut SkeletonEnv,
        ann: Option<&oxc_ast::ast::TSTypeAnnotation<'_>>,
        type_params: Option<&TypeParamMap>,
        scope: Option<&BodyScope>,
    ) -> TypeId {
        self.resolve_ts_type_with_params_in_scope(
            senv,
            ann.map(|a| &a.type_annotation),
            type_params,
            scope,
            true,
            true,
        )
    }
}

impl SkeletonBuilder {
    fn infer_or_report_return_ty(
        body: &[HirStmt],
        span: CoreSpan,
        is_async: bool,
        is_generator: bool,
        senv: &mut SkeletonEnv,
    ) -> TypeId {
        use crate::util::ReturnInference;

        if is_async && is_generator {
            senv.diagnostics.push(Diagnostic::warning(
                RETURN_TYPE_INFERENCE_CODE,
                "an async generator has no return type annotation, so its element type cannot be \
                 inferred from the body; annotate the return type explicitly",
                span,
            ));
            return senv.error_ty();
        }
        match crate::util::infer_function_return_ty(body, senv.types, senv.program) {
            ReturnInference::Void if is_async => {
                let ok = senv.types.intern(&Type::Void);
                senv.types.intern(&Type::Promise { ok, err: None })
            }
            ReturnInference::Inferred(ty) if is_async => {
                let ok = match senv.types.resolve(ty).cloned() {
                    Some(Type::Promise { ok, .. }) => ok,
                    _ => ty,
                };
                senv.types.intern(&Type::Promise { ok, err: None })
            }
            ReturnInference::Inferred(ty) if !is_generator => ty,
            ReturnInference::Void if !is_generator => senv.types.intern(&Type::Void),
            ReturnInference::Void | ReturnInference::Inferred(_) => {
                senv.diagnostics.push(Diagnostic::warning(
                    RETURN_TYPE_INFERENCE_CODE,
                    "a generator has no return type annotation, so its element type cannot be \
                     inferred from the body; annotate the return type explicitly",
                    span,
                ));
                senv.error_ty()
            }
            ReturnInference::Unknown => {
                senv.diagnostics.push(Diagnostic::error(
                    RETURN_TYPE_INFERENCE_CODE,
                    "this function has no return type annotation and its return type cannot be \
                     inferred from the body; add an explicit return type annotation (the AOT \
                     target does not guess a type it cannot see)",
                    span,
                ));
                senv.error_ty()
            }
        }
    }
}
fn global_decl_ty(senv: &SkeletonEnv<'_>, name: &str) -> Option<TypeId> {
    senv.program
        .declarations
        .iter()
        .find_map(|decl| match decl {
            HirDecl::Global {
                name: declared, ty, ..
            } if declared.as_str() == name => Some(*ty),
            _ => None,
        })
}

fn field_init_hir(
    value: &Expression<'_>,
    field_ty: Option<TypeId>,
    types: &TypeTable,
    span: CoreSpan,
) -> Option<HirExpr> {
    match value {
        Expression::ParenthesizedExpression(inner) => {
            field_init_hir(&inner.expression, field_ty, types, span)
        }
        Expression::NumericLiteral(n) => Some(field_init_number(
            n.raw.as_deref(),
            n.value,
            false,
            field_ty,
            types,
            span,
        )),
        Expression::UnaryExpression(u) => match u.operator {
            UnaryOperator::UnaryNegation => {
                let Expression::NumericLiteral(n) = &u.argument else {
                    return None;
                };
                Some(field_init_number(
                    n.raw.as_deref(),
                    -n.value,
                    true,
                    field_ty,
                    types,
                    span,
                ))
            }
            UnaryOperator::UnaryPlus => {
                let Expression::NumericLiteral(n) = &u.argument else {
                    return None;
                };
                Some(field_init_number(
                    n.raw.as_deref(),
                    n.value,
                    false,
                    field_ty,
                    types,
                    span,
                ))
            }
            UnaryOperator::BitwiseNot => {
                let Expression::NumericLiteral(n) = &u.argument else {
                    return None;
                };
                Some(field_init_number(
                    None,
                    bitwise_not_literal(n.value),
                    false,
                    field_ty,
                    types,
                    span,
                ))
            }
            _ => None,
        },
        Expression::BooleanLiteral(b) => Some(HirExpr::Bool(b.value, span)),
        Expression::StringLiteral(s) => Some(HirExpr::String(Atom::from(s.value.as_str()), span)),
        _ => None,
    }
}

fn bitwise_not_literal(value: f64) -> f64 {
    if !value.is_finite() {
        return -1.0;
    }
    let wrapped = value.trunc().rem_euclid(4_294_967_296.0);
    let signed = if wrapped >= 2_147_483_648.0 {
        wrapped - 4_294_967_296.0
    } else {
        wrapped
    };
    -(signed + 1.0)
}

fn folded_number_hir(value: f64, span: CoreSpan) -> HirExpr {
    if value == 0.0 && value.is_sign_negative() {
        HirExpr::Float(value.to_bits(), span)
    } else {
        crate::ops::number_to_hir(value, span)
    }
}

fn field_init_number(
    raw: Option<&str>,
    value: f64,
    negated: bool,
    field_ty: Option<TypeId>,
    types: &TypeTable,
    span: CoreSpan,
) -> HirExpr {
    if field_ty.is_some_and(|t| matches!(types.resolve(t), Some(Type::F64 | Type::F32))) {
        return HirExpr::Float(value.to_bits(), span);
    }
    if value == 0.0 && value.is_sign_negative() {
        return HirExpr::Float(value.to_bits(), span);
    }
    if let Some(exact) = raw.and_then(crate::ops::exact_integer_literal) {
        return HirExpr::Int(if negated { -exact } else { exact }, span);
    }
    crate::ops::number_to_hir(value, span)
}

fn collect_class_parents(decls: &[HirDecl]) -> HashMap<TypeId, TypeId> {
    fn collect_names(decls: &[HirDecl], out: &mut HashMap<Atom, TypeId>) {
        for decl in decls {
            match decl {
                HirDecl::Class(class) => {
                    out.insert(class.name.clone(), class.ty);
                }
                HirDecl::Namespace { members, .. } => collect_names(members, out),
                _ => {}
            }
        }
    }
    fn collect_parents(
        decls: &[HirDecl],
        by_name: &HashMap<Atom, TypeId>,
        out: &mut HashMap<TypeId, TypeId>,
    ) {
        for decl in decls {
            match decl {
                HirDecl::Class(class) => {
                    if let Some(base) = &class.extends
                        && let Some(base_ty) = by_name.get(base)
                    {
                        out.insert(class.ty, *base_ty);
                    }
                }
                HirDecl::Namespace { members, .. } => collect_parents(members, by_name, out),
                _ => {}
            }
        }
    }
    let mut by_name: HashMap<Atom, TypeId> = HashMap::new();
    collect_names(decls, &mut by_name);
    let mut out: HashMap<TypeId, TypeId> = HashMap::new();
    collect_parents(decls, &by_name, &mut out);
    out
}

fn field_init_returns_a_nullish_value_the_ret_cannot_hold(
    expr: &HirExpr,
    types: &TypeTable,
) -> bool {
    struct NullishReturnScan<'a> {
        types: &'a TypeTable,
        wrappers: HashMap<LocalId, TypeId>,
        found: bool,
    }
    impl Visitor for NullishReturnScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if let HirExpr::Closure { ty, body, .. } = expr {
                if let Some(ret) = closure_ret(*ty, self.types)
                    && !matches!(self.types.resolve(ret), Some(Type::Void))
                    && body_returns_a_nullish_value_the_ret_cannot_hold(
                        body,
                        ret,
                        self.types,
                        &mut self.wrappers,
                    )
                {
                    self.found = true;
                    return;
                }
                for stmt in body {
                    self.visit_stmt(stmt);
                    if self.found {
                        return;
                    }
                }
                return;
            }
            walk_expr(self, expr);
        }

        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if !self.found {
                walk_stmt(self, stmt);
            }
        }
    }
    let mut scan = NullishReturnScan {
        types,
        wrappers: HashMap::new(),
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

fn body_returns_a_nullish_value_the_ret_cannot_hold(
    stmts: &[HirStmt],
    ret: TypeId,
    types: &TypeTable,
    wrappers: &mut HashMap<LocalId, TypeId>,
) -> bool {
    stmts
        .iter()
        .any(|stmt| stmt_returns_a_nullish_value_the_ret_cannot_hold(stmt, ret, types, wrappers))
}

fn stmt_returns_a_nullish_value_the_ret_cannot_hold(
    stmt: &HirStmt,
    ret: TypeId,
    types: &TypeTable,
    wrappers: &mut HashMap<LocalId, TypeId>,
) -> bool {
    match stmt {
        HirStmt::Let {
            id,
            init: Some(init),
            ..
        } => {
            if let Some(source) = nullish_wrapper_ret(init, types) {
                wrappers.insert(*id, source);
            }
            false
        }
        HirStmt::Return {
            value: Some(value), ..
        } => returned_value_carries_a_nullish_the_ret_cannot_hold(types, ret, value, wrappers),
        HirStmt::Block(stmts) => {
            body_returns_a_nullish_value_the_ret_cannot_hold(stmts, ret, types, wrappers)
        }
        HirStmt::If {
            then, otherwise, ..
        } => {
            stmt_returns_a_nullish_value_the_ret_cannot_hold(then, ret, types, wrappers)
                || otherwise.as_deref().is_some_and(|otherwise| {
                    stmt_returns_a_nullish_value_the_ret_cannot_hold(
                        otherwise, ret, types, wrappers,
                    )
                })
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => {
            stmt_returns_a_nullish_value_the_ret_cannot_hold(body, ret, types, wrappers)
        }
        HirStmt::Switch { cases, .. } => cases.iter().any(|case| {
            body_returns_a_nullish_value_the_ret_cannot_hold(&case.body, ret, types, wrappers)
        }),
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            stmt_returns_a_nullish_value_the_ret_cannot_hold(body, ret, types, wrappers)
                || catch.as_ref().is_some_and(|clause| {
                    stmt_returns_a_nullish_value_the_ret_cannot_hold(
                        &clause.body,
                        ret,
                        types,
                        wrappers,
                    )
                })
                || finally.as_deref().is_some_and(|finally| {
                    stmt_returns_a_nullish_value_the_ret_cannot_hold(finally, ret, types, wrappers)
                })
        }
        HirStmt::Expr { .. }
        | HirStmt::Let { .. }
        | HirStmt::Return { value: None }
        | HirStmt::Break { .. }
        | HirStmt::Continue { .. }
        | HirStmt::Throw { .. }
        | HirStmt::Decl(_) => false,
    }
}

fn returned_value_carries_a_nullish_the_ret_cannot_hold(
    types: &TypeTable,
    ret: TypeId,
    value: &HirExpr,
    wrappers: &HashMap<LocalId, TypeId>,
) -> bool {
    let value_ty = call_of_a_nullish_wrapper(value, wrappers).unwrap_or_else(|| value.ty());
    if types.resolve(ret) == types.resolve(value_ty) || ret_admits_a_void_value(types, ret) {
        return false;
    }
    matches!(value, HirExpr::Undefined(_)) || ret_admits_a_void_value(types, value_ty)
}

fn ret_admits_a_void_value(types: &TypeTable, ret: TypeId) -> bool {
    match types.resolve(ret) {
        Some(Type::Void) => true,
        Some(Type::Optional { nullish, .. }) => nullish.undefined,
        Some(Type::Union { variants }) => variants
            .iter()
            .any(|variant| ret_admits_a_void_value(types, *variant)),
        _ => false,
    }
}

fn body_references_a_local(body: &HirStmt, binding: LocalId) -> bool {
    struct BindingScan {
        binding: LocalId,
        found: bool,
    }
    impl Visitor for BindingScan {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(expr, HirExpr::Local { id, .. } if id.raw() == self.binding.raw()) {
                self.found = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = BindingScan {
        binding,
        found: false,
    };
    scan.visit_stmt(body);
    scan.found
}

fn field_init_reads_the_instance(expr: &HirExpr) -> bool {
    struct ReceiverScan {
        found: bool,
    }
    impl Visitor for ReceiverScan {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(expr, HirExpr::Local { id, .. } if id.raw() == FIELD_INIT_RECEIVER_ID)
                || matches!(expr, HirExpr::Global { name, .. } if name.as_str() == "this")
            {
                self.found = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = ReceiverScan { found: false };
    scan.visit_expr(expr);
    scan.found
}

fn field_init_throw_escapes(expr: &HirExpr, types: &TypeTable) -> bool {
    let mut scan = ThrowEscapeScan::new(types);
    scan.expr_throws(expr) || scan.stores_a_throwing_closure(expr)
}

fn field_init_iterates_over_an_untyped_value(expr: &HirExpr, types: &TypeTable) -> bool {
    struct IterableScan<'a> {
        types: &'a TypeTable,
        sparse: HashSet<LocalId>,
        found: bool,
    }
    impl IterableScan<'_> {
        fn element_is_aggregate(&self, iter: &HirExpr) -> bool {
            matches!(
                self.types.resolve(iter.ty()),
                Some(Type::Array { element })
                    if matches!(self.types.resolve(*element), Some(Type::Array { .. }))
            )
        }
    }
    impl Visitor for IterableScan<'_> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if self.found {
                return;
            }
            if let HirStmt::Let {
                id,
                init: Some(init),
                ..
            } = stmt
                && is_a_sparse_array_literal(init)
            {
                self.sparse.insert(*id);
            }
            if let HirStmt::ForOf {
                binding,
                iter,
                body,
                ..
            }
            | HirStmt::ForAwaitOf {
                binding,
                iter,
                body,
                ..
            }
            | HirStmt::ForIn {
                binding,
                iter,
                body,
                ..
            } = stmt
            {
                let untyped = match iter {
                    HirExpr::Unit(_) | HirExpr::Sequence { .. } => true,
                    HirExpr::ArrayLiteral { elements, .. } => {
                        elements.is_empty() || elements_hold_a_hole(elements)
                    }
                    HirExpr::Local { id, .. } => self.sparse.contains(id),
                    _ => false,
                };
                let aggregate_binding = matches!(iter, HirExpr::ArrayLiteral { .. })
                    && self.element_is_aggregate(iter)
                    && body_references_a_local(body, *binding);
                let array_iterable = match iter {
                    HirExpr::ArrayLiteral { elements, .. } => !elements_hold_a_hole(elements),
                    _ => matches!(self.types.resolve(iter.ty()), Some(Type::Array { .. })),
                };
                let for_in_refused = matches!(stmt, HirStmt::ForIn { .. })
                    && (!array_iterable || body_references_a_local(body, *binding));
                if untyped || aggregate_binding || for_in_refused {
                    self.found = true;
                    return;
                }
            }
            walk_stmt(self, stmt);
        }
    }
    let mut scan = IterableScan {
        types,
        sparse: HashSet::new(),
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

fn elements_hold_a_hole(elements: &[HirExpr]) -> bool {
    elements
        .iter()
        .any(|element| matches!(element, HirExpr::Undefined(_) | HirExpr::Unit(_)))
}

fn is_a_sparse_array_literal(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::ArrayLiteral { elements, .. } => elements_hold_a_hole(elements),
        HirExpr::TypeAssertion { expr, .. } => is_a_sparse_array_literal(expr),
        _ => false,
    }
}

fn field_init_calls_a_closure_without_a_return_type(expr: &HirExpr, types: &TypeTable) -> bool {
    struct UninferredCalleeScan<'a> {
        types: &'a TypeTable,
        inits: &'a LocalInits<'a>,
        found: bool,
    }
    impl UninferredCalleeScan<'_> {
        fn cannot_be_typed(&self, expr: &HirExpr, seen: &mut Vec<LocalId>) -> bool {
            match expr {
                HirExpr::Closure { .. } => closure_call_cannot_be_typed(expr, self.types),
                HirExpr::Local { id, .. } => self.local_cannot_be_typed(*id, seen),
                HirExpr::TypeAssertion { expr, .. } => self.cannot_be_typed(expr, seen),
                HirExpr::Sequence { exprs, .. } => exprs
                    .last()
                    .is_some_and(|last| self.cannot_be_typed(last, seen)),
                HirExpr::OptionalChain { base, .. } => self.cannot_be_typed(base, seen),
                _ => false,
            }
        }

        fn local_cannot_be_typed(&self, id: LocalId, seen: &mut Vec<LocalId>) -> bool {
            if seen.contains(&id) {
                return false;
            }
            let Some(init) = self.inits.get(&id) else {
                return false;
            };
            seen.push(id);
            let untypable = self.cannot_be_typed(init, seen);
            seen.pop();
            untypable
        }

        fn callee_cannot_be_typed(&self, callee: &HirCallee, seen: &mut Vec<LocalId>) -> bool {
            match callee {
                HirCallee::Indirect(inner) => self.cannot_be_typed(inner, seen),
                HirCallee::Closure(id) => self.local_cannot_be_typed(*id, seen),
                HirCallee::Function(_) | HirCallee::Runtime { .. } => false,
            }
        }
    }
    impl Visitor for UninferredCalleeScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if let HirExpr::Call { callee, .. } = expr
                && self.callee_cannot_be_typed(callee, &mut Vec::new())
            {
                self.found = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut local_inits = LocalInitCollector::new();
    local_inits.expr(expr);
    let mut scan = UninferredCalleeScan {
        types,
        inits: &local_inits.inits,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclarationDefect {
    UninferrableReturnType,
    ReturnValueDoesNotFitTheReturnType,
    VoidValueWrapperUse,
    NullishResultDoesNotFitTheDeclaredType {
        source: TypeId,
    },
    NullishKindDoesNotMatchTheDeclaredType {
        source: NullishKinds,
        target: NullishKinds,
        can_produce: bool,
    },
    ValueThatIsNotCallable(CalleeDefect),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalleeDefect {
    NotAFunction,
    NotAConstructor,
    ConstructsACallResult,
    StringKeyedCallee,
    OptionalIndexedCallee,
    OptionalIndexOutOfBounds,
    IndexedNullishCallee,
    UntypedIndexedCallee,
    UntypedCallee,
    UnresolvedGlobal,
}

fn callee_defect_message(defect: CalleeDefect, subject: &str) -> String {
    match defect {
        CalleeDefect::NotAFunction => format!(
            "{subject} calls a value that is not a function, so the generated crate would not \
             compile; call a function directly, or give the callee an explicit function type"
        ),
        CalleeDefect::NotAConstructor => format!(
            "{subject} constructs a value that is not a constructor, so the generated crate would \
             not compile; construct a class directly"
        ),
        CalleeDefect::ConstructsACallResult => format!(
            "{subject} constructs the result of a call, so the generated crate would not compile; \
             construct a class directly"
        ),
        CalleeDefect::StringKeyedCallee => format!(
            "{subject} calls a member through a string key, which this AOT target cannot resolve \
             to a function, so the generated crate would not compile; call the member with a static \
             name, or store the function in a local"
        ),
        CalleeDefect::OptionalIndexedCallee => format!(
            "{subject} calls through an optional index whose result may be nullish (the indexed \
             value is not known to be present, or the element may be nullish), which this AOT \
             target cannot represent, so the generated crate would not compile; handle the nullish \
             case first, or read the element into a local of a non-optional type"
        ),
        CalleeDefect::OptionalIndexOutOfBounds => format!(
            "{subject} calls through an optional index of an array that is known to hold fewer \
             elements than the index reads, which this AOT target cannot represent without a \
             bounds panic, so the generated crate would panic; handle the missing element first, \
             or pass an array that holds the indexed element"
        ),
        CalleeDefect::IndexedNullishCallee => format!(
            "{subject} calls an index of a value that may be nullish, which this AOT target cannot \
             represent, so the generated crate would not compile; handle the nullish case first, or \
             read the element into a local of a non-optional type"
        ),
        CalleeDefect::UntypedIndexedCallee => format!(
            "{subject} reads an element of a value whose type the AOT frontend cannot determine, \
             so the generated crate would not compile; annotate the value with the array type it \
             holds (an object-literal field or a parameter needs an explicit type)"
        ),
        CalleeDefect::UntypedCallee => format!(
            "{subject} calls a local whose value the AOT frontend cannot type, so the generated \
             crate would not compile; call the function directly, or give the callee an explicit \
             function type"
        ),
        CalleeDefect::UnresolvedGlobal => format!(
            "{subject} calls a name the AOT frontend cannot resolve to a function, so the \
             generated crate would not compile; declare the function, or call a function directly"
        ),
    }
}

fn field_init_declares_a_closure_without_a_return_type(
    expr: &HirExpr,
    types: &TypeTable,
    program: &HirProgram,
    unannotated_arrows: &[CoreSpan],
) -> Option<DeclarationDefect> {
    struct DeclarationScan<'a> {
        types: &'a TypeTable,
        program: &'a HirProgram,
        enclosing_arrow_unannotated: bool,
        void_wrappers: HashMap<LocalId, TypeId>,
        void_locals: HashSet<LocalId>,
        nullish_wrappers: HashMap<LocalId, TypeId>,
        nullish_can_produce: HashMap<LocalId, bool>,
        defect: Option<DeclarationDefect>,
    }
    impl Visitor for DeclarationScan<'_> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if self.defect.is_some() {
                return;
            }
            if let HirStmt::Let {
                id,
                ty,
                init: Some(init),
                ..
            } = stmt
            {
                if let Some(defect) = declaration_holds_a_closure_that_cannot_be_typed(
                    init,
                    self.types,
                    self.enclosing_arrow_unannotated,
                ) {
                    self.defect = Some(defect);
                    return;
                }
                let nullish_ret = nullish_wrapper_ret(init, self.types).or_else(|| {
                    stored_closure_ret(init, self.types)
                        .filter(|ret| closure_ret_needs_a_store_check(self.types, *ret))
                });
                if let Some(ret) = nullish_ret {
                    self.nullish_wrappers.insert(*id, ret);
                    self.nullish_can_produce.insert(
                        *id,
                        nullish_wrapper_can_produce(
                            init,
                            nullish_kinds_of(self.types, ret),
                            self.types,
                            self.program,
                        ),
                    );
                }
                if let Some(ret) = void_wrapper_ret(init, self.types) {
                    self.void_wrappers.insert(*id, ret);
                }
                if matches!(self.types.resolve(*ty), Some(Type::Void)) {
                    self.void_locals.insert(*id);
                }
            }
            if stmt_uses_a_void_wrapper_as_a_value(
                stmt,
                &self.void_wrappers,
                &self.nullish_wrappers,
                &self.void_locals,
                self.types,
            ) {
                self.defect = Some(DeclarationDefect::VoidValueWrapperUse);
                return;
            }
            if let HirStmt::Let {
                ty,
                init: Some(init),
                ..
            } = stmt
                && let Some(ret) = call_of_a_nullish_wrapper(init, &self.nullish_wrappers)
                && declared_type_cannot_hold(self.types, *ty, ret)
            {
                let can_produce = nullish_wrapper_local(init, &self.nullish_wrappers)
                    .and_then(|wrapper| self.nullish_can_produce.get(&wrapper).copied())
                    .unwrap_or(true);
                let defect =
                    if let Some((source, target)) = nullish_kind_mismatch(self.types, *ty, ret) {
                        DeclarationDefect::NullishKindDoesNotMatchTheDeclaredType {
                            source,
                            target,
                            can_produce,
                        }
                    } else {
                        DeclarationDefect::NullishResultDoesNotFitTheDeclaredType { source: ret }
                    };
                self.defect = Some(defect);
                return;
            }
            walk_stmt(self, stmt);
        }
    }
    let enclosing_arrow_unannotated = enclosing_arrow_is_unannotated(expr, unannotated_arrows);
    let mut scan = DeclarationScan {
        types,
        program,
        enclosing_arrow_unannotated,
        void_wrappers: HashMap::new(),
        void_locals: HashSet::new(),
        nullish_wrappers: HashMap::new(),
        nullish_can_produce: HashMap::new(),
        defect: None,
    };
    scan.visit_expr(expr);
    if let Some(defect) = scan.defect {
        return Some(defect);
    }
    field_init_calls_a_value_that_is_not_callable(expr, types, program, enclosing_arrow_unannotated)
        .map(DeclarationDefect::ValueThatIsNotCallable)
}

fn callable_value(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        None | Some(Type::Error | Type::GenericParam { .. }) => true,
        Some(Type::Fn { .. }) => true,
        Some(Type::Optional { inner, .. }) => callable_value(*inner, types),
        _ => false,
    }
}

fn optional_call_result_ty(expr: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    let HirExpr::Call {
        callee: HirCallee::Indirect(inner),
        ..
    } = expr
    else {
        return None;
    };
    let HirExpr::OptionalChain { base, .. } = inner.as_ref() else {
        return None;
    };
    let fn_ty = match types.resolve(base.ty()) {
        Some(Type::Fn { .. }) => base.ty(),
        Some(Type::Optional { inner: fn_ty, .. }) => *fn_ty,
        _ => return None,
    };
    match types.resolve(fn_ty) {
        Some(Type::Fn { ret, .. }) => Some(*ret),
        _ => None,
    }
}

fn indirect_callee_defect(
    inner: &HirExpr,
    types: &TypeTable,
    program: &HirProgram,
    inits: &LocalInits<'_>,
    reassigned: &HashSet<LocalId>,
    value_is_discarded: bool,
) -> Option<CalleeDefect> {
    if let Some(defect) =
        optional_chain_index_defect(inner, types, program, inits, reassigned, value_is_discarded)
    {
        return Some(defect);
    }
    match inner {
        HirExpr::Undefined(_)
        | HirExpr::Null(_)
        | HirExpr::Unit(_)
        | HirExpr::Bool(..)
        | HirExpr::Int(..)
        | HirExpr::Float(..)
        | HirExpr::String(..)
        | HirExpr::ArrayLiteral { .. }
        | HirExpr::ObjectLiteral { .. }
        | HirExpr::Template { .. }
        | HirExpr::RegExp { .. }
        | HirExpr::BigInt { .. } => Some(CalleeDefect::NotAFunction),
        HirExpr::Index { owner, index, .. } => indexed_callee_defect(inner, owner, index, types),
        HirExpr::TypeAssertion { expr, .. } => {
            if let HirExpr::Index { owner, index, .. } = strip_assertions(expr) {
                if string_keyed_callee(index, types) {
                    return Some(CalleeDefect::StringKeyedCallee);
                }
                if index_owner_is_a_nullable_array(owner, types) {
                    return Some(indexed_nullable_owner_defect(owner));
                }
            }
            callable_or_not(inner.ty(), types)
        }
        HirExpr::Local { id, ty, .. } => local_callee_defect(*id, *ty, types, inits),
        HirExpr::Call { .. } => match optional_call_result_ty(inner, types) {
            Some(result) => callable_or_not(result, types),
            None => callable_or_not(inner.ty(), types),
        },
        HirExpr::Global { name, ty, .. } => {
            let name = name.as_str();
            if name.contains("::") {
                return None;
            }
            if name.starts_with("__") {
                let known = (callable_value(*ty, types)
                    && !matches!(types.resolve(*ty), None | Some(Type::Error)))
                    || program.declares_hoisted_function(&Atom::from(name))
                    || program
                        .find_function_by_qualified_name(&Atom::from(name))
                        .is_some();
                if known {
                    None
                } else {
                    Some(CalleeDefect::UnresolvedGlobal)
                }
            } else {
                callable_or_not(*ty, types)
            }
        }
        _ => callable_or_not(inner.ty(), types),
    }
}

fn callable_or_not(ty: TypeId, types: &TypeTable) -> Option<CalleeDefect> {
    if callable_value(ty, types) {
        None
    } else {
        Some(CalleeDefect::NotAFunction)
    }
}

fn strip_assertions(expr: &HirExpr) -> &HirExpr {
    match expr {
        HirExpr::TypeAssertion { expr, .. } => strip_assertions(expr),
        _ => expr,
    }
}

fn optional_chain_index_defect(
    inner: &HirExpr,
    types: &TypeTable,
    program: &HirProgram,
    inits: &LocalInits<'_>,
    reassigned: &HashSet<LocalId>,
    value_is_discarded: bool,
) -> Option<CalleeDefect> {
    let HirExpr::OptionalChain { base, ty, .. } = strip_assertions(inner) else {
        return None;
    };
    let HirExpr::Index { owner, index, .. } = strip_assertions(base) else {
        return None;
    };
    if index_owner_is_a_nullable_array(owner, types) {
        return Some(CalleeDefect::OptionalIndexedCallee);
    }
    let context = ArrayLiteralContext { program, inits };
    if literal_index_is_out_of_bounds(owner, index, &context, reassigned) {
        return Some(CalleeDefect::OptionalIndexOutOfBounds);
    }
    match types.resolve(*ty) {
        None | Some(Type::Error) => untyped_index_defect(owner, types, inits),
        Some(Type::Optional { .. } | Type::Null | Type::Void) if !value_is_discarded => {
            Some(CalleeDefect::OptionalIndexedCallee)
        }
        _ => None,
    }
}

fn untyped_index_defect(
    owner: &HirExpr,
    types: &TypeTable,
    inits: &LocalInits<'_>,
) -> Option<CalleeDefect> {
    if matches!(
        types.resolve(index_owner_static_ty(owner, types)),
        Some(Type::Tuple { .. })
    ) {
        return None;
    }
    if let Some(id) = owner_local_id(owner)
        && inits.contains_key(&id)
    {
        return None;
    }
    Some(CalleeDefect::UntypedIndexedCallee)
}

fn owner_local_id(owner: &HirExpr) -> Option<LocalId> {
    match strip_assertions(owner) {
        HirExpr::Local { id, .. } => Some(*id),
        HirExpr::OptionalChain { base, .. } => owner_local_id(base),
        _ => None,
    }
}

fn index_owner_static_ty(owner: &HirExpr, types: &TypeTable) -> TypeId {
    let ty = match owner {
        HirExpr::OptionalChain { base, .. } => base.ty(),
        other => other.ty(),
    };
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => *inner,
        _ => ty,
    }
}

fn literal_index_is_out_of_bounds(
    owner: &HirExpr,
    index: &HirExpr,
    context: &ArrayLiteralContext<'_>,
    reassigned: &HashSet<LocalId>,
) -> bool {
    let HirExpr::Int(index, _) = index else {
        return false;
    };
    if owner_has_a_reassigned_local(owner, reassigned) {
        return false;
    }
    match array_elements(owner, context, &mut Vec::new(), &mut Vec::new()) {
        Some(ArrayElements::Absent) => true,
        Some(ArrayElements::Known(elements)) => {
            usize::try_from(*index).map_or(true, |index| index >= elements.len())
        }
        None => false,
    }
}

fn owner_has_a_reassigned_local(owner: &HirExpr, reassigned: &HashSet<LocalId>) -> bool {
    match strip_assertions(owner) {
        HirExpr::Local { id, .. } => reassigned.contains(id),
        HirExpr::OptionalChain { base, .. } => owner_has_a_reassigned_local(base, reassigned),
        HirExpr::Index { owner, .. } => owner_has_a_reassigned_local(owner, reassigned),
        _ => false,
    }
}

struct ArrayLiteralContext<'a> {
    program: &'a HirProgram,
    inits: &'a LocalInits<'a>,
}

enum ArrayElements<'a> {
    Known(&'a [HirExpr]),
    Absent,
}

fn array_literal_elements<'a>(
    owner: &'a HirExpr,
    context: &ArrayLiteralContext<'a>,
) -> Option<&'a [HirExpr]> {
    match array_elements(owner, context, &mut Vec::new(), &mut Vec::new())? {
        ArrayElements::Known(elements) => Some(elements),
        ArrayElements::Absent => None,
    }
}

fn declared_callee_name(callee: &HirCallee) -> Option<&str> {
    let HirCallee::Indirect(inner) = callee else {
        return None;
    };
    match strip_assertions(inner) {
        HirExpr::Global { name, .. } => Some(name.as_str()),
        _ => None,
    }
}

fn array_elements<'a>(
    owner: &'a HirExpr,
    context: &ArrayLiteralContext<'a>,
    seen: &mut Vec<LocalId>,
    seen_functions: &mut Vec<&'a str>,
) -> Option<ArrayElements<'a>> {
    match owner {
        HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
            array_elements(expr, context, seen, seen_functions)
        }
        HirExpr::Local { id, .. } => {
            if seen.contains(id) {
                return None;
            }
            seen.push(*id);
            array_elements(context.inits.get(id)?, context, seen, seen_functions)
        }
        HirExpr::ArrayLiteral { elements, .. } => Some(ArrayElements::Known(elements)),
        HirExpr::Index { owner, index, .. } => {
            let elements = match array_elements(owner, context, seen, seen_functions)? {
                ArrayElements::Known(elements) => elements,
                ArrayElements::Absent => return Some(ArrayElements::Absent),
            };
            let HirExpr::Int(index, _) = strip_assertions(index) else {
                return None;
            };
            let Some(index) = usize::try_from(*index).ok() else {
                return Some(ArrayElements::Absent);
            };
            let Some(element) = elements.get(index) else {
                return Some(ArrayElements::Absent);
            };
            array_elements(element, context, seen, seen_functions)
        }
        HirExpr::Field {
            owner,
            field,
            field_name,
            ..
        } => {
            let value = literal_field_value(owner, *field, field_name, context)?;
            array_elements(value, context, seen, seen_functions)
        }
        HirExpr::Call { callee, .. } => {
            let Some(name) = declared_callee_name(callee) else {
                let value = returned_value(callee, context)?;
                return array_elements(value, context, seen, seen_functions);
            };
            if seen_functions.contains(&name) {
                return None;
            }
            seen_functions.push(name);
            let result = returned_value(callee, context)
                .and_then(|value| array_elements(value, context, seen, seen_functions));
            seen_functions.pop();
            result
        }
        HirExpr::Binary {
            op: HirBinaryOp::Coalesce,
            lhs,
            rhs,
            ..
        } => {
            if is_nullish_literal(lhs) {
                return array_elements(rhs, context, seen, seen_functions);
            }
            if is_nullish_literal(rhs) {
                return array_elements(lhs, context, seen, seen_functions);
            }
            None
        }
        _ => None,
    }
}

fn is_nullish_literal(expr: &HirExpr) -> bool {
    matches!(
        strip_assertions(expr),
        HirExpr::Null(_) | HirExpr::Undefined(_) | HirExpr::Unit(_)
    )
}

fn literal_field_value<'a>(
    owner: &'a HirExpr,
    field: FieldId,
    field_name: &Atom,
    context: &ArrayLiteralContext<'a>,
) -> Option<&'a HirExpr> {
    match resolve_init_chain(owner, context.inits, &mut Vec::new())? {
        HirExpr::StructLiteral { fields, .. } => fields
            .iter()
            .find_map(|(id, value)| (*id == field).then_some(value)),
        HirExpr::ObjectLiteral { fields, .. } => fields.iter().find_map(|entry| match entry {
            ts_aot_ir_hir::ObjectLiteralField::Property { name, value } if name == field_name => {
                Some(value)
            }
            _ => None,
        }),
        HirExpr::New { ty, .. } => context
            .program
            .class_field_inits
            .get(ty)?
            .iter()
            .find_map(|(name, value)| (name == field_name).then_some(value)),
        _ => None,
    }
}

fn returned_value<'a>(
    callee: &'a HirCallee,
    context: &ArrayLiteralContext<'a>,
) -> Option<&'a HirExpr> {
    let body = match callee {
        HirCallee::Indirect(inner) => match strip_assertions(inner) {
            HirExpr::Closure { body, .. } => body.as_slice(),
            HirExpr::Global { name, .. } => declared_function_body(context.program, name)?,
            HirExpr::Local { id, .. } => {
                resolve_closure_body(context.inits.get(id)?, context.inits, context.program)?
            }
            _ => return None,
        },
        _ => return None,
    };
    single_return_value(body)
}

fn declared_function_body<'a>(program: &'a HirProgram, name: &Atom) -> Option<&'a [HirStmt]> {
    program
        .find_function_by_name(name)
        .or_else(|| program.find_function_by_qualified_name(name))
        .map(|function| function.body.as_slice())
}

fn single_return_value(body: &[HirStmt]) -> Option<&HirExpr> {
    match body {
        [HirStmt::Return { value: Some(value) }] => Some(value),
        _ => None,
    }
}

fn indexed_nullable_owner_defect(owner: &HirExpr) -> CalleeDefect {
    if matches!(owner, HirExpr::OptionalChain { .. }) {
        CalleeDefect::OptionalIndexedCallee
    } else {
        CalleeDefect::IndexedNullishCallee
    }
}

fn indexed_callee_defect(
    inner: &HirExpr,
    owner: &HirExpr,
    index: &HirExpr,
    types: &TypeTable,
) -> Option<CalleeDefect> {
    if string_keyed_callee(index, types) {
        return Some(CalleeDefect::StringKeyedCallee);
    }
    if index_owner_is_a_nullable_array(owner, types) {
        return Some(indexed_nullable_owner_defect(owner));
    }
    if indexed_callee_is_callable(inner, owner, index, types) {
        None
    } else {
        Some(CalleeDefect::NotAFunction)
    }
}

fn string_keyed_callee(index: &HirExpr, types: &TypeTable) -> bool {
    matches!(index, HirExpr::String(..) | HirExpr::Template { .. })
        || (index.has_static_type() && matches!(types.resolve(index.ty()), Some(Type::String)))
}

fn index_owner_is_a_nullable_array(owner: &HirExpr, types: &TypeTable) -> bool {
    match owner {
        HirExpr::TypeAssertion { expr, .. } => index_owner_is_a_nullable_array(expr, types),
        HirExpr::OptionalChain { base, .. } => {
            matches!(types.resolve(base.ty()), Some(Type::Optional { .. }))
        }
        other => matches!(
            types.resolve(other.ty()),
            Some(Type::Optional { inner, .. })
                if matches!(types.resolve(*inner), Some(Type::Array { .. }))
        ),
    }
}

fn local_callee_defect(
    id: LocalId,
    ty: TypeId,
    types: &TypeTable,
    inits: &LocalInits<'_>,
) -> Option<CalleeDefect> {
    match types.resolve(ty) {
        None | Some(Type::Error) => {
            if !inits.contains_key(&id) {
                return Some(CalleeDefect::UntypedCallee);
            }
            let mut seen = Vec::new();
            if local_holds_a_callable_value(id, types, inits, &mut seen) {
                None
            } else {
                Some(CalleeDefect::UntypedCallee)
            }
        }
        _ if callable_value(ty, types) => None,
        _ => Some(CalleeDefect::NotAFunction),
    }
}

fn local_holds_a_callable_value(
    id: LocalId,
    types: &TypeTable,
    inits: &LocalInits<'_>,
    seen: &mut Vec<LocalId>,
) -> bool {
    if seen.contains(&id) {
        return false;
    }
    let Some(init) = inits.get(&id) else {
        return true;
    };
    seen.push(id);
    let holds = init_holds_a_callable_value(init, types, inits, seen);
    seen.pop();
    holds
}

fn init_holds_a_callable_value(
    init: &HirExpr,
    types: &TypeTable,
    inits: &LocalInits<'_>,
    seen: &mut Vec<LocalId>,
) -> bool {
    match init {
        HirExpr::Closure { .. } => true,
        HirExpr::Local { id, .. } => local_holds_a_callable_value(*id, types, inits, seen),
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => {
            init_holds_a_callable_value(then_branch, types, inits, seen)
                && init_holds_a_callable_value(else_branch, types, inits, seen)
        }
        HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
            init_holds_a_callable_value(expr, types, inits, seen)
        }
        HirExpr::Sequence { exprs, .. } => exprs
            .last()
            .is_some_and(|last| init_holds_a_callable_value(last, types, inits, seen)),
        _ => {
            callable_value(init.ty(), types)
                && !matches!(types.resolve(init.ty()), None | Some(Type::Error))
        }
    }
}

type LocalInits<'a> = HashMap<LocalId, &'a HirExpr>;

struct LocalInitCollector<'a> {
    inits: LocalInits<'a>,
    reassigned: HashSet<LocalId>,
}

impl<'a> LocalInitCollector<'a> {
    fn new() -> Self {
        Self {
            inits: HashMap::new(),
            reassigned: HashSet::new(),
        }
    }

    fn block(&mut self, stmts: &'a [HirStmt]) {
        for stmt in stmts {
            self.stmt(stmt);
        }
    }

    fn switch_case(&mut self, case: &'a HirSwitchCase) {
        if let Some(test) = &case.test {
            self.expr(test);
        }
        self.block(&case.body);
    }

    fn stmt(&mut self, stmt: &'a HirStmt) {
        match stmt {
            HirStmt::Block(stmts) => self.block(stmts),
            HirStmt::Let { id, init, .. } => {
                if let Some(init) = init {
                    self.inits.insert(*id, init);
                    self.expr(init);
                }
            }
            HirStmt::Expr { expr } => self.expr(expr),
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => {
                self.expr(cond);
                self.stmt(then);
                if let Some(otherwise) = otherwise {
                    self.stmt(otherwise);
                }
            }
            HirStmt::While { cond, body } => {
                self.expr(cond);
                self.stmt(body);
            }
            HirStmt::DoWhile { body, cond } => {
                self.stmt(body);
                self.expr(cond);
            }
            HirStmt::ForOf { iter, body, .. }
            | HirStmt::ForAwaitOf { iter, body, .. }
            | HirStmt::ForIn { iter, body, .. } => {
                self.expr(iter);
                self.stmt(body);
            }
            HirStmt::Switch { disc, cases } => {
                self.expr(disc);
                for case in cases {
                    self.switch_case(case);
                }
            }
            HirStmt::Return { value } => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => {}
            HirStmt::Throw { expr } => self.expr(expr),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.stmt(body);
                if let Some(catch) = catch {
                    self.stmt(&catch.body);
                }
                if let Some(finally) = finally {
                    self.stmt(finally);
                }
            }
        }
    }

    fn expr(&mut self, expr: &'a HirExpr) {
        match expr {
            HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } => {
                if let HirExpr::Local { id, .. } = strip_assertions(target) {
                    self.reassigned.insert(*id);
                }
            }
            _ => {}
        }
        match expr {
            HirExpr::Unit(_)
            | HirExpr::Bool(_, _)
            | HirExpr::Int(_, _)
            | HirExpr::Float(_, _)
            | HirExpr::String(_, _)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::RegExp { .. }
            | HirExpr::BigInt { .. }
            | HirExpr::Local { .. }
            | HirExpr::Global { .. }
            | HirExpr::DefaultConstruct { .. } => {}
            HirExpr::Field { owner, .. } => self.expr(owner),
            HirExpr::Index { owner, index, .. } => {
                self.expr(owner);
                self.expr(index);
            }
            HirExpr::Call { callee, args, .. } => {
                for arg in args {
                    self.expr(arg);
                }
                if let HirCallee::Indirect(inner) = callee {
                    self.expr(inner);
                }
            }
            HirExpr::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            HirExpr::Unary { expr, .. } => self.expr(expr),
            HirExpr::StructLiteral { fields, .. } => {
                for (_, value) in fields {
                    self.expr(value);
                }
            }
            HirExpr::ObjectLiteral { fields, .. } => {
                for field in fields {
                    self.expr(field.value());
                }
            }
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ..
            } => {
                self.expr(cond);
                self.expr(then_branch);
                self.expr(else_branch);
            }
            HirExpr::ArrayLiteral { elements, .. } => {
                for element in elements {
                    self.expr(element);
                }
            }
            HirExpr::Closure { captures, body, .. } => {
                for capture in captures {
                    self.expr(capture);
                }
                self.block(body);
            }
            HirExpr::Await { expr, .. } => self.expr(expr),
            HirExpr::Yield { expr, .. } => {
                if let Some(expr) = expr {
                    self.expr(expr);
                }
            }
            HirExpr::Template {
                tag, expressions, ..
            } => {
                if let Some(tag) = tag {
                    self.expr(tag);
                }
                for expression in expressions {
                    self.expr(expression);
                }
            }
            HirExpr::New { callee, args, .. } => {
                self.expr(callee);
                for arg in args {
                    self.expr(arg);
                }
            }
            HirExpr::OptionalChain { base, .. } => self.expr(base),
            HirExpr::TypeAssertion { expr, .. } => self.expr(expr),
            HirExpr::Assignment { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            HirExpr::CompoundUpdate { target, rhs, .. } => {
                self.expr(target);
                self.expr(rhs);
            }
            HirExpr::Sequence { exprs, .. } => {
                for expr in exprs {
                    self.expr(expr);
                }
            }
            HirExpr::Import { source, .. } => self.expr(source),
        }
    }
}

fn indexed_callee_is_callable(
    inner: &HirExpr,
    owner: &HirExpr,
    index: &HirExpr,
    types: &TypeTable,
) -> bool {
    if matches!(index, HirExpr::String(..))
        || (index.has_static_type() && matches!(types.resolve(index.ty()), Some(Type::String)))
    {
        return false;
    }
    let owner_ty = match owner {
        HirExpr::OptionalChain { base, .. } => {
            if matches!(types.resolve(base.ty()), Some(Type::Optional { .. })) {
                return false;
            }
            base.ty()
        }
        _ => owner.ty(),
    };
    let owner_ty = match types.resolve(owner_ty) {
        Some(Type::Optional { inner, .. }) => *inner,
        _ => owner_ty,
    };
    match types.resolve(owner_ty) {
        Some(Type::Array { element }) => callable_value(*element, types),
        Some(Type::Tuple { .. }) => callable_value(inner.ty(), types),
        None | Some(Type::Error) => true,
        _ => false,
    }
}

fn new_callee_defect(
    new_ty: TypeId,
    callee: &HirExpr,
    types: &TypeTable,
    inits: &LocalInits<'_>,
) -> Option<CalleeDefect> {
    if constructs_a_call_result(callee) {
        return Some(CalleeDefect::ConstructsACallResult);
    }
    if !matches!(types.resolve(new_ty), None | Some(Type::Error)) {
        return None;
    }
    if new_callee_holds_a_plain_value(callee, types, inits) {
        return Some(CalleeDefect::NotAConstructor);
    }
    None
}

fn new_callee_holds_a_plain_value(
    callee: &HirExpr,
    types: &TypeTable,
    inits: &LocalInits<'_>,
) -> bool {
    match callee {
        HirExpr::Local { id, .. } => inits.get(id).is_some_and(|init| holds_a_plain_value(init)),
        HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
            new_callee_holds_a_plain_value(expr, types, inits)
        }
        HirExpr::Sequence { exprs, .. } => exprs
            .last()
            .is_some_and(|last| new_callee_holds_a_plain_value(last, types, inits)),
        HirExpr::Index { owner, index, .. } => {
            !string_keyed_callee(index, types)
                && !indexed_callee_is_callable(callee, owner, index, types)
        }
        other => is_a_plain_literal(other),
    }
}

fn is_a_plain_literal(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Unit(_)
            | HirExpr::Bool(..)
            | HirExpr::Int(..)
            | HirExpr::Float(..)
            | HirExpr::String(..)
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::ArrayLiteral { .. }
            | HirExpr::ObjectLiteral { .. }
            | HirExpr::Template { .. }
            | HirExpr::RegExp { .. }
            | HirExpr::BigInt { .. }
    )
}

fn holds_a_plain_value(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::TypeAssertion { expr, .. } => holds_a_plain_value(expr),
        HirExpr::Sequence { exprs, .. } => exprs.last().is_some_and(holds_a_plain_value),
        HirExpr::Closure { .. } => true,
        other => is_a_plain_literal(other),
    }
}

fn callee_kind_is_checked(inner: &HirExpr) -> bool {
    match inner {
        HirExpr::Global { name, .. } => !name.as_str().contains("::"),
        HirExpr::TypeAssertion { .. }
        | HirExpr::Call { .. }
        | HirExpr::OptionalChain { .. }
        | HirExpr::Sequence { .. }
        | HirExpr::Local { .. }
        | HirExpr::Index { .. }
        | HirExpr::Undefined(_)
        | HirExpr::Null(_)
        | HirExpr::Unit(_)
        | HirExpr::Bool(..)
        | HirExpr::Int(..)
        | HirExpr::Float(..)
        | HirExpr::String(..)
        | HirExpr::ArrayLiteral { .. }
        | HirExpr::ObjectLiteral { .. }
        | HirExpr::Template { .. }
        | HirExpr::RegExp { .. }
        | HirExpr::BigInt { .. } => true,
        _ => false,
    }
}

fn constructs_a_call_result(callee: &HirExpr) -> bool {
    match callee {
        HirExpr::Call { .. } => true,
        HirExpr::TypeAssertion { expr, .. } => constructs_a_call_result(expr),
        HirExpr::Sequence { exprs, .. } => exprs.last().is_some_and(constructs_a_call_result),
        HirExpr::OptionalChain { base, .. } => constructs_a_call_result(base),
        _ => false,
    }
}

fn stmt_uses_a_called_non_null_assertion(stmt: &HirStmt) -> bool {
    struct AssertionCallScan {
        found: bool,
    }
    impl Visitor for AssertionCallScan {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if let HirExpr::Call {
                callee: HirCallee::Indirect(inner),
                ..
            } = expr
                && let HirExpr::TypeAssertion {
                    expr: operand,
                    target,
                    span,
                } = inner.as_ref()
                && is_non_null_assertion(operand, *target, *span)
            {
                self.found = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = AssertionCallScan { found: false };
    scan.visit_stmt(stmt);
    scan.found
}

fn field_init_calls_a_value_that_is_not_callable(
    expr: &HirExpr,
    types: &TypeTable,
    program: &HirProgram,
    enclosing_arrow_unannotated: bool,
) -> Option<CalleeDefect> {
    struct CallableScan<'a> {
        types: &'a TypeTable,
        program: &'a HirProgram,
        inits: &'a LocalInits<'a>,
        reassigned: &'a HashSet<LocalId>,
        enclosing_arrow_unannotated: bool,
        value_is_discarded: bool,
        found: Option<CalleeDefect>,
    }
    impl CallableScan<'_> {
        fn walk_children(&mut self, expr: &HirExpr) {
            let outer = std::mem::replace(&mut self.value_is_discarded, false);
            match expr {
                HirExpr::Sequence { exprs, .. } => {
                    let last = exprs.len().saturating_sub(1);
                    for (index, item) in exprs.iter().enumerate() {
                        self.value_is_discarded = index != last || outer;
                        self.visit_expr(item);
                    }
                }
                _ => walk_expr(self, expr),
            }
            self.value_is_discarded = outer;
        }
    }
    impl Visitor for CallableScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found.is_some() {
                return;
            }
            match expr {
                HirExpr::Call {
                    callee: HirCallee::Indirect(inner),
                    ..
                } => {
                    if let Some(defect) = indirect_callee_defect(
                        inner,
                        self.types,
                        self.program,
                        self.inits,
                        self.reassigned,
                        self.value_is_discarded,
                    ) {
                        self.found = Some(defect);
                        return;
                    }
                }
                HirExpr::New { ty, callee, .. } => {
                    if let Some(defect) = new_callee_defect(*ty, callee, self.types, self.inits) {
                        self.found = Some(defect);
                        return;
                    }
                }
                _ => {}
            }
            self.walk_children(expr);
        }

        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if self.found.is_some() {
                return;
            }
            if self.enclosing_arrow_unannotated && stmt_uses_a_called_non_null_assertion(stmt) {
                self.found = Some(CalleeDefect::NotAFunction);
                return;
            }
            if let HirStmt::Expr { expr } = stmt {
                let outer = std::mem::replace(&mut self.value_is_discarded, true);
                self.visit_expr(expr);
                self.value_is_discarded = outer;
                return;
            }
            let outer = std::mem::replace(&mut self.value_is_discarded, false);
            walk_stmt(self, stmt);
            self.value_is_discarded = outer;
        }
    }
    let mut collector = LocalInitCollector::new();
    collector.expr(expr);
    let mut scan = CallableScan {
        types,
        program,
        inits: &collector.inits,
        reassigned: &collector.reassigned,
        enclosing_arrow_unannotated,
        value_is_discarded: false,
        found: None,
    };
    scan.visit_expr(expr);
    scan.found
}

pub(crate) fn report_calls_of_values_that_are_not_callable(
    senv: &mut SkeletonEnv,
    body: &[HirStmt],
) {
    let Some((span, defect)) =
        first_call_of_a_value_that_is_not_callable(body, senv.types, senv.program)
    else {
        return;
    };
    let message = callee_defect_message(defect, "this call site");
    senv.report_unsupported("E0416", message.as_str(), span);
}

pub(crate) fn report_optional_index_calls_over_a_known_empty_array(senv: &mut SkeletonEnv) {
    let Some((span, defect)) =
        first_optional_index_call_over_a_known_empty_array(senv.program, senv.types)
    else {
        return;
    };
    let message = callee_defect_message(defect, "this call site");
    senv.report_unsupported("E0416", message.as_str(), span);
}

fn first_optional_index_call_over_a_known_empty_array(
    program: &HirProgram,
    types: &TypeTable,
) -> Option<(CoreSpan, CalleeDefect)> {
    for decl in &program.declarations {
        let HirDecl::Function(function) = decl else {
            continue;
        };
        let mut collector = LocalInitCollector::new();
        collector.block(&function.body);
        let mut scan = EmptyArrayCallScan {
            program,
            types,
            inits: &collector.inits,
            found: None,
        };
        scan.visit_block(&function.body);
        if let Some(found) = scan.found {
            return Some(found);
        }
    }
    None
}

struct EmptyArrayCallScan<'a> {
    program: &'a HirProgram,
    types: &'a TypeTable,
    inits: &'a LocalInits<'a>,
    found: Option<(CoreSpan, CalleeDefect)>,
}

impl Visitor for EmptyArrayCallScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_some() {
            return;
        }
        if let HirExpr::Call {
            callee: HirCallee::Indirect(inner),
            args,
            span,
            ..
        } = expr
            && let Some(function) = resolve_called_function(inner, self.program)
            && call_reads_an_absent_element(
                function,
                args,
                &ArrayLiteralContext {
                    program: self.program,
                    inits: self.inits,
                },
                self.types,
            )
        {
            self.found = Some((*span, CalleeDefect::OptionalIndexOutOfBounds));
            return;
        }
        walk_expr(self, expr);
    }
}

fn resolve_called_function<'a>(
    inner: &HirExpr,
    program: &'a HirProgram,
) -> Option<&'a HirFunction> {
    let HirExpr::Global { name, .. } = strip_assertions(inner) else {
        return None;
    };
    program
        .find_function_by_name(name)
        .or_else(|| program.find_function_by_qualified_name(name))
}

fn call_reads_an_absent_element<'a>(
    function: &'a HirFunction,
    args: &'a [HirExpr],
    context: &ArrayLiteralContext<'a>,
    types: &TypeTable,
) -> bool {
    for (param, arg) in function.params.iter().zip(args) {
        if !matches!(types.resolve(param.ty), Some(Type::Array { .. })) {
            continue;
        }
        let Some(elements) = array_literal_elements(arg, context) else {
            continue;
        };
        let mut scan = ParamOptionalIndexScan {
            param: param.id,
            elements,
            context,
            found: false,
        };
        scan.visit_block(&function.body);
        if scan.found {
            return true;
        }
    }
    false
}

struct ParamOptionalIndexScan<'a, 'b> {
    param: LocalId,
    elements: &'a [HirExpr],
    context: &'b ArrayLiteralContext<'a>,
    found: bool,
}

impl Visitor for ParamOptionalIndexScan<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExpr::OptionalChain { base, .. } = strip_assertions(expr)
            && let Some(path) = optional_index_path(base, self.param)
            && path_is_out_of_bounds(self.elements, &path, self.context)
        {
            self.found = true;
            return;
        }
        walk_expr(self, expr);
    }
}

fn optional_index_path(expr: &HirExpr, param: LocalId) -> Option<Vec<Option<i64>>> {
    match strip_assertions(expr) {
        HirExpr::OptionalChain { base, .. } => optional_index_path(base, param),
        HirExpr::Index { owner, index, .. } => {
            let mut path = optional_index_path(owner, param)?;
            path.push(literal_int(index, &|_| None).and_then(|value| i64::try_from(value).ok()));
            Some(path)
        }
        HirExpr::Local { id, .. } if *id == param => Some(Vec::new()),
        _ => None,
    }
}

fn path_is_out_of_bounds<'a>(
    elements: &'a [HirExpr],
    path: &[Option<i64>],
    context: &ArrayLiteralContext<'a>,
) -> bool {
    let mut current = elements;
    let last = path.len().saturating_sub(1);
    for (position, index) in path.iter().enumerate() {
        let Some(index) = index.and_then(|index| usize::try_from(index).ok()) else {
            return true;
        };
        let Some(element) = current.get(index) else {
            return true;
        };
        if position == last {
            return false;
        }
        match array_elements(element, context, &mut Vec::new(), &mut Vec::new()) {
            Some(ArrayElements::Known(elements)) => current = elements,
            Some(ArrayElements::Absent) => return true,
            None => return false,
        }
    }
    false
}

pub(crate) fn report_array_literals_that_do_not_fit_their_declared_type(senv: &mut SkeletonEnv) {
    let Some(span) = first_array_literal_that_does_not_fit(senv.program, senv.types) else {
        return;
    };
    senv.report_unsupported(
        "E0416",
        "this array literal contains an element of a different type than the declared element \
         type, so the generated crate would not compile; give every element the declared element \
         type, or declare the array with a type that admits the elements",
        span,
    );
}

struct ArrayLiteralFitScan<'a> {
    types: &'a TypeTable,
    parents: &'a HashMap<TypeId, TypeId>,
    found: Option<oxc_span::Span>,
}

impl Visitor for ArrayLiteralFitScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found.is_some() {
            return;
        }
        if let HirExpr::ArrayLiteral { elements, ty, .. } = expr
            && let Some(element) = declared_array_element(self.types, *ty)
            && let Some(span) =
                array_literal_elements_mismatch(elements, element, self.types, self.parents)
        {
            self.found = Some(span);
            return;
        }
        walk_expr(self, expr);
    }
}

fn first_array_literal_that_does_not_fit(
    program: &HirProgram,
    types: &TypeTable,
) -> Option<oxc_span::Span> {
    let parents = collect_class_parents(&program.declarations);
    let mut scan = ArrayLiteralFitScan {
        types,
        parents: &parents,
        found: None,
    };
    for inits in program.class_field_inits.values() {
        for (_, value) in inits {
            scan.visit_expr(value);
            if scan.found.is_some() {
                return scan.found;
            }
        }
    }
    scan_declarations(&program.declarations, &mut scan);
    scan.found
}

fn scan_declarations(decls: &[HirDecl], scan: &mut ArrayLiteralFitScan<'_>) {
    for decl in decls {
        if scan.found.is_some() {
            return;
        }
        match decl {
            HirDecl::Function(function) => scan.visit_block(&function.body),
            HirDecl::Class(class) => {
                for method in &class.methods {
                    scan.visit_block(&method.body);
                }
            }
            HirDecl::Global {
                init: Some(init), ..
            } => scan.visit_expr(init),
            HirDecl::Namespace { members, .. } => scan_declarations(members, scan),
            _ => {}
        }
    }
}

fn declared_array_element(types: &TypeTable, ty: TypeId) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Array { element }) => Some(*element),
        _ => None,
    }
}

fn array_literal_elements_mismatch(
    elements: &[HirExpr],
    expected_element: TypeId,
    types: &TypeTable,
    parents: &HashMap<TypeId, TypeId>,
) -> Option<oxc_span::Span> {
    for element in elements {
        if let Some(span) = array_element_mismatch(element, expected_element, types, parents) {
            return Some(span);
        }
    }
    None
}

fn array_element_mismatch(
    element: &HirExpr,
    expected: TypeId,
    types: &TypeTable,
    parents: &HashMap<TypeId, TypeId>,
) -> Option<oxc_span::Span> {
    if let HirExpr::ArrayLiteral { elements, .. } = element {
        if let Some(inner) = declared_array_element(types, expected) {
            return array_literal_elements_mismatch(elements, inner, types, parents);
        }
        if matches!(types.resolve(expected), Some(Type::Tuple { .. })) {
            return None;
        }
    }
    if matches!(types.resolve(expected), Some(Type::Tuple { .. })) {
        return None;
    }
    if !array_element_fits(element, expected, types) {
        return Some(element.span());
    }
    if element.has_static_type() && !element_type_can_fit(types, parents, expected, element.ty()) {
        return Some(element.span());
    }
    None
}

fn element_type_can_fit(
    types: &TypeTable,
    parents: &HashMap<TypeId, TypeId>,
    expected: TypeId,
    actual: TypeId,
) -> bool {
    if expected == actual {
        return true;
    }
    match (types.resolve(expected), types.resolve(actual)) {
        (None | Some(Type::Error), _) | (_, None | Some(Type::Error)) => true,
        (Some(Type::GenericParam { .. }), _) | (_, Some(Type::GenericParam { .. })) => true,
        (Some(expected), Some(actual)) if is_numeric_type(expected) && is_numeric_type(actual) => {
            true
        }
        (Some(Type::Array { element }), Some(Type::Array { element: actual })) => {
            element_type_can_fit(types, parents, *element, *actual)
        }
        (Some(Type::Tuple { elements }), Some(Type::Tuple { elements: actual })) => {
            elements.len() == actual.len()
                && elements.iter().zip(actual).all(|(expected, actual)| {
                    element_type_can_fit(types, parents, *expected, *actual)
                })
        }
        (Some(Type::Struct { .. }), Some(Type::Struct { .. })) => {
            is_ancestor_or_self(parents, actual, expected)
                || is_ancestor_or_self(parents, expected, actual)
        }
        (Some(Type::Fn { .. }), Some(Type::Fn { .. })) => true,
        (Some(Type::Named { .. }), _) | (_, Some(Type::Named { .. })) => true,
        (Some(Type::Intersection { .. }), _) | (_, Some(Type::Intersection { .. })) => true,
        (_, Some(Type::Union { variants })) => variants
            .iter()
            .all(|variant| element_type_can_fit(types, parents, expected, *variant)),
        (Some(Type::Union { variants }), _) => variants
            .iter()
            .any(|variant| element_type_can_fit(types, parents, *variant, actual)),
        _ => declared_type_admits(types, expected, actual),
    }
}

fn is_ancestor_or_self(parents: &HashMap<TypeId, TypeId>, ty: TypeId, ancestor: TypeId) -> bool {
    let mut current = ty;
    for _ in 0..64 {
        if current == ancestor {
            return true;
        }
        match parents.get(&current) {
            Some(parent) => current = *parent,
            None => return false,
        }
    }
    false
}

fn is_numeric_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8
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
}

fn is_scalar_literal(element: &HirExpr) -> bool {
    matches!(
        element,
        HirExpr::Bool(..)
            | HirExpr::Int(..)
            | HirExpr::Float(..)
            | HirExpr::String(..)
            | HirExpr::Template { tag: None, .. }
            | HirExpr::BigInt { .. }
            | HirExpr::Null(_)
            | HirExpr::Undefined(_)
            | HirExpr::Unit(_)
    )
}

fn is_aggregate_literal(element: &HirExpr) -> bool {
    matches!(
        element,
        HirExpr::ArrayLiteral { .. } | HirExpr::ObjectLiteral { .. } | HirExpr::Closure { .. }
    )
}

fn array_element_fits(element: &HirExpr, expected: TypeId, types: &TypeTable) -> bool {
    let Some(expected) = types.resolve(expected) else {
        return true;
    };
    match expected {
        Type::Error => true,
        Type::Optional { inner, nullish } => match element {
            HirExpr::Null(_) => nullish.null,
            HirExpr::Undefined(_) | HirExpr::Unit(_) => nullish.undefined,
            _ => array_element_fits(element, *inner, types),
        },
        Type::Union { variants } => variants
            .iter()
            .any(|variant| array_element_fits(element, *variant, types)),
        Type::Array { element: inner } => match element {
            HirExpr::ArrayLiteral { elements, .. } => elements
                .iter()
                .all(|element| array_element_fits(element, *inner, types)),
            other if is_scalar_literal(other) || is_aggregate_literal(other) => false,
            _ => true,
        },
        Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::F32
        | Type::F64 => match element {
            HirExpr::Int(..) | HirExpr::Float(..) => true,
            other if is_scalar_literal(other) || is_aggregate_literal(other) => false,
            _ => true,
        },
        Type::String => match element {
            HirExpr::String(..) | HirExpr::Template { .. } => true,
            other if is_scalar_literal(other) || is_aggregate_literal(other) => false,
            _ => true,
        },
        Type::Bool => match element {
            HirExpr::Bool(..) => true,
            other if is_scalar_literal(other) || is_aggregate_literal(other) => false,
            _ => true,
        },
        _ => true,
    }
}

fn first_call_of_a_value_that_is_not_callable(
    body: &[HirStmt],
    types: &TypeTable,
    program: &HirProgram,
) -> Option<(oxc_span::Span, CalleeDefect)> {
    struct CallableScan<'a> {
        types: &'a TypeTable,
        program: &'a HirProgram,
        inits: &'a LocalInits<'a>,
        reassigned: &'a HashSet<LocalId>,
        value_is_discarded: bool,
        found: Option<(oxc_span::Span, CalleeDefect)>,
    }
    impl CallableScan<'_> {
        fn walk_children(&mut self, expr: &HirExpr) {
            let outer = std::mem::replace(&mut self.value_is_discarded, false);
            match expr {
                HirExpr::Sequence { exprs, .. } => {
                    let last = exprs.len().saturating_sub(1);
                    for (index, item) in exprs.iter().enumerate() {
                        self.value_is_discarded = index != last || outer;
                        self.visit_expr(item);
                    }
                }
                _ => walk_expr(self, expr),
            }
            self.value_is_discarded = outer;
        }
    }
    impl Visitor for CallableScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found.is_some() {
                return;
            }
            match expr {
                HirExpr::Call {
                    callee: HirCallee::Indirect(inner),
                    span,
                    ..
                } => {
                    if callee_kind_is_checked(inner)
                        && let Some(defect) = indirect_callee_defect(
                            inner,
                            self.types,
                            self.program,
                            self.inits,
                            self.reassigned,
                            self.value_is_discarded,
                        )
                    {
                        self.found = Some((*span, defect));
                        return;
                    }
                }
                HirExpr::New {
                    ty, callee, span, ..
                } => {
                    if let Some(defect) = new_callee_defect(*ty, callee, self.types, self.inits) {
                        self.found = Some((*span, defect));
                        return;
                    }
                }
                _ => {}
            }
            self.walk_children(expr);
        }

        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if self.found.is_some() {
                return;
            }
            if let HirStmt::Expr { expr } = stmt {
                let outer = std::mem::replace(&mut self.value_is_discarded, true);
                self.visit_expr(expr);
                self.value_is_discarded = outer;
                return;
            }
            let outer = std::mem::replace(&mut self.value_is_discarded, false);
            walk_stmt(self, stmt);
            self.value_is_discarded = outer;
        }
    }
    let mut collector = LocalInitCollector::new();
    collector.block(body);
    let mut scan = CallableScan {
        types,
        program,
        inits: &collector.inits,
        reassigned: &collector.reassigned,
        value_is_discarded: false,
        found: None,
    };
    scan.visit_block(body);
    scan.found
}

fn declared_type_cannot_hold(types: &TypeTable, ty: TypeId, source: TypeId) -> bool {
    !matches!(types.resolve(ty), None | Some(Type::Error))
        && !declared_type_admits(types, ty, source)
}

fn nullish_kind_mismatch(
    types: &TypeTable,
    ty: TypeId,
    source: TypeId,
) -> Option<(NullishKinds, NullishKinds)> {
    let (
        Some(Type::Optional {
            inner: target_inner,
            nullish: target_kinds,
        }),
        Some(Type::Optional {
            inner: source_inner,
            nullish: source_kinds,
        }),
    ) = (types.resolve(ty), types.resolve(source))
    else {
        return None;
    };
    (target_kinds != source_kinds && declared_type_admits(types, *target_inner, *source_inner))
        .then_some((*source_kinds, *target_kinds))
}

pub(crate) fn nullish_kinds_of(types: &TypeTable, ty: TypeId) -> NullishKinds {
    match types.resolve(ty) {
        Some(Type::Optional { nullish, .. }) => *nullish,
        Some(Type::Null) => NullishKinds::NULL_ONLY,
        Some(Type::Void) => NullishKinds::UNDEFINED_ONLY,
        Some(Type::Union { variants }) => variants.iter().fold(
            NullishKinds {
                null: false,
                undefined: false,
            },
            |acc, variant| {
                let kinds = nullish_kinds_of(types, *variant);
                NullishKinds {
                    null: acc.null || kinds.null,
                    undefined: acc.undefined || kinds.undefined,
                }
            },
        ),
        _ => NullishKinds {
            null: false,
            undefined: false,
        },
    }
}

fn describe_nullish_kinds(kinds: NullishKinds) -> Option<&'static str> {
    match (kinds.null, kinds.undefined) {
        (true, true) => Some("`null` or `undefined`"),
        (true, false) => Some("`null`"),
        (false, true) => Some("`undefined`"),
        (false, false) => None,
    }
}

fn missing_nullish_kinds(source: NullishKinds, target: NullishKinds) -> NullishKinds {
    NullishKinds {
        null: source.null && !target.null,
        undefined: source.undefined && !target.undefined,
    }
}

fn nullish_wrapper_can_produce(
    init: &HirExpr,
    kinds: NullishKinds,
    types: &TypeTable,
    program: &HirProgram,
) -> bool {
    match init {
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => {
            closure_can_produce(then_branch, kinds, types, program)
                || closure_can_produce(else_branch, kinds, types, program)
        }
        _ => closure_can_produce(init, kinds, types, program),
    }
}

struct NullishLiteralScan {
    kinds: NullishKinds,
    found: bool,
}

impl Visitor for NullishLiteralScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        match expr {
            HirExpr::Closure { .. } => return,
            HirExpr::Undefined(_) | HirExpr::Unit(_) => {
                if self.kinds.undefined {
                    self.found = true;
                }
                return;
            }
            HirExpr::Null(_) => {
                if self.kinds.null {
                    self.found = true;
                }
                return;
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

fn resolve_init_chain<'a>(
    expr: &'a HirExpr,
    inits: &'a LocalInits<'a>,
    seen: &mut Vec<LocalId>,
) -> Option<&'a HirExpr> {
    match expr {
        HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
            resolve_init_chain(expr, inits, seen)
        }
        HirExpr::Local { id, .. } => {
            if seen.contains(id) {
                return None;
            }
            seen.push(*id);
            resolve_init_chain(inits.get(id)?, inits, seen)
        }
        other => Some(other),
    }
}

fn object_literal_field<'a>(
    owner: &'a HirExpr,
    field_name: &Atom,
    inits: &'a LocalInits<'a>,
) -> Option<&'a HirExpr> {
    let HirExpr::ObjectLiteral { fields, .. } = resolve_init_chain(owner, inits, &mut Vec::new())?
    else {
        return None;
    };
    fields.iter().find_map(|field| match field {
        ts_aot_ir_hir::ObjectLiteralField::Property { name, value } if name == field_name => {
            Some(value)
        }
        _ => None,
    })
}

fn resolve_closure_body<'a>(
    expr: &'a HirExpr,
    inits: &'a LocalInits<'a>,
    program: &'a HirProgram,
) -> Option<&'a [HirStmt]> {
    match strip_assertions(expr) {
        HirExpr::Closure { body, .. } => Some(body),
        HirExpr::Global { name, .. } => program
            .find_function_by_name(name)
            .map(|function| function.body.as_slice()),
        HirExpr::Local { id, .. } => resolve_closure_body(inits.get(id)?, inits, program),
        _ => None,
    }
}

fn generator_element_ty(types: &TypeTable, ty: TypeId) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Generator { inner, .. } | Type::AsyncGenYield { inner }) => Some(*inner),
        _ => None,
    }
}

struct NullishValueScan<'a> {
    kinds: NullishKinds,
    types: &'a TypeTable,
    program: &'a HirProgram,
    inits: &'a LocalInits<'a>,
    bindings: &'a HashSet<LocalId>,
    map_writes: &'a MapWrites,
    in_loops: bool,
    seen: Vec<LocalId>,
}

#[derive(Clone)]
struct MapWrite {
    key: HirExpr,
    value: HirExpr,
    position: u32,
    looped: bool,
}

type MapWrites = HashMap<LocalId, Vec<MapWrite>>;

fn map_receiver_local(owner: &HirExpr) -> Option<LocalId> {
    match strip_assertions(owner) {
        HirExpr::Local { id, .. } => Some(*id),
        HirExpr::OptionalChain { base, .. } => map_receiver_local(base),
        _ => None,
    }
}

fn is_a_map_constructor(callee: &HirExpr) -> bool {
    matches!(
        strip_assertions(callee),
        HirExpr::Global { name, .. }
            if matches!(name.as_str(), "Map" | "WeakMap" | "ReadonlyMap")
    )
}

fn collect_map_writes(stmts: &[HirStmt]) -> MapWrites {
    struct MapWriteScan {
        writes: MapWrites,
        loops: usize,
    }
    impl Visitor for MapWriteScan {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExpr::Call {
                callee: HirCallee::Indirect(inner),
                args,
                span,
                ..
            } = expr
                && let HirExpr::Field {
                    owner, field_name, ..
                } = strip_assertions(inner)
                && field_name.as_str() == "set"
                && let Some(id) = map_receiver_local(owner)
                && args.len() >= 2
            {
                self.writes.entry(id).or_default().push(MapWrite {
                    key: args[0].clone(),
                    value: args[1].clone(),
                    position: span.start,
                    looped: self.loops > 0,
                });
            }
            walk_expr(self, expr);
        }

        fn visit_stmt(&mut self, stmt: &HirStmt) {
            match stmt {
                HirStmt::If {
                    cond,
                    then,
                    otherwise,
                } => match literal_cond_with(cond, &|_| None) {
                    Some(true) => self.visit_stmt(then),
                    Some(false) => {
                        if let Some(otherwise) = otherwise {
                            self.visit_stmt(otherwise);
                        }
                    }
                    None => walk_stmt(self, stmt),
                },
                HirStmt::While { cond, .. } => {
                    if literal_cond_with(cond, &|_| None) != Some(false) {
                        self.loops += 1;
                        walk_stmt(self, stmt);
                        self.loops -= 1;
                    }
                }
                HirStmt::DoWhile { .. }
                | HirStmt::ForOf { .. }
                | HirStmt::ForAwaitOf { .. }
                | HirStmt::ForIn { .. } => {
                    self.loops += 1;
                    walk_stmt(self, stmt);
                    self.loops -= 1;
                }
                HirStmt::Switch { disc, cases } => match constant_value(disc) {
                    Some(disc) => {
                        let live = live_switch_cases(&disc, cases);
                        for (index, case) in cases.iter().enumerate() {
                            if !live[index] {
                                continue;
                            }
                            for stmt in &case.body {
                                self.visit_stmt(stmt);
                            }
                        }
                    }
                    None => walk_stmt(self, stmt),
                },
                _ => walk_stmt(self, stmt),
            }
        }
    }
    let mut scan = MapWriteScan {
        writes: HashMap::new(),
        loops: 0,
    };
    for stmt in stmts {
        scan.visit_stmt(stmt);
    }
    scan.writes
}

impl NullishValueScan<'_> {
    fn may_produce(&mut self, value: &HirExpr) -> bool {
        match value {
            HirExpr::Null(_) => self.kinds.null,
            HirExpr::Undefined(_) | HirExpr::Unit(_) => self.kinds.undefined,
            HirExpr::Local { id, ty, .. } => self.local_may_produce(*id, *ty),
            HirExpr::Field {
                owner,
                field_name,
                ty,
                ..
            } => {
                if let Some(field) = object_literal_field(owner, field_name, self.inits)
                    && self.may_produce(field)
                {
                    return true;
                }
                self.type_may_produce(*ty)
            }
            HirExpr::Index {
                owner, index, ty, ..
            } => {
                match resolve_init_chain(owner, self.inits, &mut Vec::new()) {
                    Some(HirExpr::ArrayLiteral { elements, .. }) => {
                        let produced = if let HirExpr::Int(index, _) = index.as_ref() {
                            usize::try_from(*index)
                                .ok()
                                .and_then(|index| elements.get(index))
                                .is_some_and(|element| self.may_produce(element))
                        } else {
                            elements.iter().any(|element| self.may_produce(element))
                        };
                        if produced {
                            return true;
                        }
                    }
                    Some(resolved) if self.may_produce(resolved) => return true,
                    Some(_) | None => {}
                }
                self.type_may_produce(*ty)
            }
            HirExpr::Closure { body, .. } => {
                closure_body_can_produce(body, self.kinds, self.types, self.program)
            }
            HirExpr::Call {
                callee,
                args,
                ty,
                span,
                ..
            } => {
                if self.map_call_may_produce(callee, args)
                    || self.called_closure_may_produce(callee)
                {
                    return true;
                }
                if let Some(produced) = self.map_get_may_produce(callee, args, span.start) {
                    return produced;
                }
                self.literal_may_produce(value) || self.type_may_produce(*ty)
            }
            HirExpr::Yield {
                expr: Some(inner), ..
            } => self.may_produce(inner),
            HirExpr::Ternary {
                cond,
                then_branch,
                else_branch,
                ..
            } => match literal_cond_with(cond, &|_| None) {
                Some(true) => self.may_produce(then_branch),
                Some(false) => self.may_produce(else_branch),
                None => self.may_produce(then_branch) || self.may_produce(else_branch),
            },
            HirExpr::Binary {
                op: HirBinaryOp::And | HirBinaryOp::Or | HirBinaryOp::Coalesce,
                lhs,
                rhs,
                ..
            } => self.may_produce(lhs) || self.may_produce(rhs),
            HirExpr::Sequence { exprs, .. } => {
                exprs.last().is_some_and(|last| self.may_produce(last))
            }
            HirExpr::TypeAssertion { expr, .. } | HirExpr::OptionalChain { base: expr, .. } => {
                self.may_produce(expr)
            }
            other => self.literal_may_produce(other) || self.type_may_produce(other.ty()),
        }
    }

    fn local_may_produce(&mut self, id: LocalId, ty: TypeId) -> bool {
        if self.bindings.contains(&id) || self.type_may_produce(ty) {
            return true;
        }
        if self.seen.contains(&id) {
            return false;
        }
        let inits = self.inits;
        let Some(init) = inits.get(&id) else {
            return matches!(self.types.resolve(ty), None | Some(Type::Error));
        };
        self.seen.push(id);
        let produced = self.may_produce(init);
        self.seen.pop();
        produced
    }

    fn map_get_may_produce(
        &mut self,
        callee: &HirCallee,
        args: &[HirExpr],
        position: u32,
    ) -> Option<bool> {
        let HirCallee::Indirect(inner) = callee else {
            return None;
        };
        let HirExpr::Field {
            owner, field_name, ..
        } = strip_assertions(inner)
        else {
            return None;
        };
        if field_name.as_str() != "get" || !self.is_a_known_map_source(owner) {
            return None;
        }
        if self.kinds.undefined {
            return Some(true);
        }
        let Some(key) = args.first().and_then(constant_value) else {
            return Some(true);
        };
        let Some(values) = self.map_get_values(owner, &key, position) else {
            return Some(true);
        };
        Some(values.iter().any(|value| self.may_produce(value)))
    }

    fn is_a_known_map_source(&self, owner: &HirExpr) -> bool {
        match resolve_init_chain(owner, self.inits, &mut Vec::new()) {
            Some(HirExpr::New { callee, .. }) => is_a_map_constructor(callee),
            Some(HirExpr::Call {
                callee: HirCallee::Indirect(inner),
                args,
                ..
            }) => {
                let HirExpr::Field {
                    owner, field_name, ..
                } = strip_assertions(inner)
                else {
                    return false;
                };
                field_name.as_str() == "get"
                    && !args.is_empty()
                    && self.is_a_known_map_source(owner)
            }
            _ => false,
        }
    }

    fn map_get_values(
        &self,
        owner: &HirExpr,
        key: &ConstantValue,
        position: u32,
    ) -> Option<Vec<HirExpr>> {
        match resolve_init_chain(owner, self.inits, &mut Vec::new())? {
            HirExpr::New { callee, .. } => {
                if !is_a_map_constructor(callee) {
                    return None;
                }
                let id = map_receiver_local(owner)?;
                self.stored_map_values(id, key, position)
            }
            HirExpr::Call {
                callee: HirCallee::Indirect(inner),
                args,
                ..
            } => {
                let HirExpr::Field {
                    owner, field_name, ..
                } = strip_assertions(inner)
                else {
                    return None;
                };
                if field_name.as_str() != "get" {
                    return None;
                }
                let inner_key = args.first().and_then(constant_value)?;
                let maps = self.map_get_values(owner, &inner_key, position)?;
                let mut values = Vec::new();
                for map in &maps {
                    values.extend(self.map_get_values(map, key, position)?);
                }
                Some(values)
            }
            _ => None,
        }
    }

    fn stored_map_values(
        &self,
        id: LocalId,
        key: &ConstantValue,
        position: u32,
    ) -> Option<Vec<HirExpr>> {
        let writes = match self.map_writes.get(&id) {
            Some(writes) => writes.as_slice(),
            None => &[],
        };
        let mut values = Vec::new();
        for write in writes {
            if !self.in_loops && !write.looped && write.position >= position {
                continue;
            }
            let write_key = constant_value(&write.key)?;
            if write_key == *key {
                values.push(write.value.clone());
            }
        }
        Some(values)
    }

    fn called_closure_may_produce(&mut self, callee: &HirCallee) -> bool {
        let HirCallee::Indirect(inner) = callee else {
            return false;
        };
        let mut seen = Vec::new();
        self.closure_value_may_produce(inner, &mut seen)
    }

    fn closure_value_may_produce(&mut self, value: &HirExpr, seen: &mut Vec<LocalId>) -> bool {
        match strip_assertions(value) {
            HirExpr::Closure { body, .. } => {
                closure_body_can_produce(body, self.kinds, self.types, self.program)
            }
            HirExpr::Local { id, .. } => {
                if seen.contains(id) {
                    return false;
                }
                let inits = self.inits;
                let Some(init) = inits.get(id) else {
                    return false;
                };
                seen.push(*id);
                let produced = self.closure_value_may_produce(init, seen);
                seen.pop();
                produced
            }
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => {
                self.closure_value_may_produce(then_branch, seen)
                    || self.closure_value_may_produce(else_branch, seen)
            }
            HirExpr::Sequence { exprs, .. } => exprs
                .last()
                .is_some_and(|last| self.closure_value_may_produce(last, seen)),
            _ => false,
        }
    }

    fn map_call_may_produce(&mut self, callee: &HirCallee, args: &[HirExpr]) -> bool {
        let HirCallee::Indirect(inner) = callee else {
            return false;
        };
        let HirExpr::Field { field_name, .. } = strip_assertions(inner) else {
            return false;
        };
        if field_name.as_str() != "map" {
            return false;
        }
        let Some(mapper) = args.first() else {
            return false;
        };
        let Some(body) = resolve_closure_body(mapper, self.inits, self.program) else {
            return false;
        };
        closure_body_can_produce(body, self.kinds, self.types, self.program)
    }

    fn literal_may_produce(&self, value: &HirExpr) -> bool {
        let mut scan = NullishLiteralScan {
            kinds: self.kinds,
            found: false,
        };
        scan.visit_expr(value);
        scan.found
    }

    fn type_may_produce(&self, ty: TypeId) -> bool {
        value_type_may_be_nullish_of(ty, self.kinds, self.types)
    }
}

fn value_type_may_be_nullish_of(ty: TypeId, kinds: NullishKinds, types: &TypeTable) -> bool {
    let produced = nullish_kinds_of(types, ty);
    (kinds.null && produced.null) || (kinds.undefined && produced.undefined)
}

struct NullishReturnScan<'a> {
    kinds: NullishKinds,
    types: &'a TypeTable,
    program: &'a HirProgram,
    inits: LocalInits<'a>,
    bindings: HashSet<LocalId>,
    map_writes: MapWrites,
    in_loops: bool,
    returns_a_value: bool,
    may_produce: bool,
}

impl NullishReturnScan<'_> {
    fn block(&mut self, stmts: &[HirStmt]) -> bool {
        for stmt in stmts {
            if self.stmt(stmt) {
                return true;
            }
        }
        false
    }

    fn loop_body(&mut self, body: &HirStmt) {
        let outer = std::mem::replace(&mut self.in_loops, true);
        self.stmt(body);
        self.in_loops = outer;
    }

    fn stmt(&mut self, stmt: &HirStmt) -> bool {
        match stmt {
            HirStmt::Return { value } => {
                self.returns_a_value = true;
                match value {
                    Some(value) => {
                        if self.value_may_produce(value) {
                            self.may_produce = true;
                        }
                    }
                    None => self.may_produce = true,
                }
                true
            }
            HirStmt::Throw { .. } => true,
            HirStmt::Break { .. } | HirStmt::Continue { .. } => true,
            HirStmt::Block(stmts) => self.block(stmts),
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => match literal_cond_with(cond, &|_| None) {
                Some(false) => otherwise
                    .as_ref()
                    .is_some_and(|otherwise| self.stmt(otherwise)),
                Some(true) => self.stmt(then),
                None => {
                    let then_transfers = self.stmt(then);
                    let otherwise_transfers = otherwise
                        .as_ref()
                        .is_some_and(|otherwise| self.stmt(otherwise));
                    then_transfers && otherwise_transfers
                }
            },
            HirStmt::ForOf {
                binding,
                iter,
                body,
                ..
            } => {
                let nullable = self.iter_may_produce(iter);
                if nullable {
                    self.bindings.insert(*binding);
                }
                self.loop_body(body);
                if nullable {
                    self.bindings.remove(binding);
                }
                false
            }
            HirStmt::While { cond, body } => {
                if literal_cond_with(cond, &|_| None) == Some(false) {
                    return false;
                }
                self.loop_body(body);
                false
            }
            HirStmt::DoWhile { body, .. }
            | HirStmt::ForAwaitOf { body, .. }
            | HirStmt::ForIn { body, .. } => {
                self.loop_body(body);
                false
            }
            HirStmt::Switch { disc, cases } => {
                let live = constant_value(disc).map(|disc| live_switch_cases(&disc, cases));
                for (index, case) in cases.iter().enumerate() {
                    if live.as_ref().is_none_or(|live| live[index]) && self.block(&case.body) {
                        return true;
                    }
                }
                false
            }
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                let body_transfers = self.stmt(body);
                let marked_binding = catch
                    .as_ref()
                    .and_then(|clause| clause.binding.as_ref())
                    .filter(|_| self.throw_may_produce(body))
                    .map(|binding| binding.id);
                if let Some(id) = marked_binding {
                    self.bindings.insert(id);
                }
                let catch_transfers = catch.as_ref().is_some_and(|clause| self.stmt(&clause.body));
                if let Some(id) = marked_binding {
                    self.bindings.remove(&id);
                }
                let finally_transfers = finally.as_ref().is_some_and(|stmt| self.stmt(stmt));
                finally_transfers || (body_transfers && catch_transfers)
            }
            HirStmt::Let { .. } | HirStmt::Expr { .. } | HirStmt::Decl(_) => false,
        }
    }

    fn value_may_produce(&self, value: &HirExpr) -> bool {
        let mut scan = NullishValueScan {
            kinds: self.kinds,
            types: self.types,
            program: self.program,
            inits: &self.inits,
            bindings: &self.bindings,
            map_writes: &self.map_writes,
            in_loops: self.in_loops,
            seen: Vec::new(),
        };
        scan.may_produce(value)
    }

    fn iter_may_produce(&self, iter: &HirExpr) -> bool {
        if let Some(inner) = generator_element_ty(self.types, iter.ty())
            && value_type_may_be_nullish_of(inner, self.kinds, self.types)
        {
            return true;
        }
        self.value_may_produce(iter)
    }

    fn throw_may_produce(&self, stmt: &HirStmt) -> bool {
        let mut scan = ThrowValueScan {
            kinds: self.kinds,
            types: self.types,
            program: self.program,
            inits: &self.inits,
            bindings: &self.bindings,
            map_writes: &self.map_writes,
            in_loops: self.in_loops,
            found: false,
        };
        scan.visit_stmt(stmt);
        scan.found
    }
}

struct ThrowValueScan<'a> {
    kinds: NullishKinds,
    types: &'a TypeTable,
    program: &'a HirProgram,
    inits: &'a LocalInits<'a>,
    bindings: &'a HashSet<LocalId>,
    map_writes: &'a MapWrites,
    in_loops: bool,
    found: bool,
}

impl Visitor for ThrowValueScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found || matches!(expr, HirExpr::Closure { .. }) {
            return;
        }
        walk_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        if let HirStmt::Throw { expr } = stmt {
            let mut scan = NullishValueScan {
                kinds: self.kinds,
                types: self.types,
                program: self.program,
                inits: self.inits,
                bindings: self.bindings,
                map_writes: self.map_writes,
                in_loops: self.in_loops,
                seen: Vec::new(),
            };
            self.found = scan.may_produce(expr);
            return;
        }
        walk_stmt(self, stmt);
    }
}

fn closure_body_can_produce(
    body: &[HirStmt],
    kinds: NullishKinds,
    types: &TypeTable,
    program: &HirProgram,
) -> bool {
    let mut collector = LocalInitCollector::new();
    collector.block(body);
    let mut scan = NullishReturnScan {
        kinds,
        types,
        program,
        inits: collector.inits,
        bindings: HashSet::new(),
        map_writes: collect_map_writes(body),
        in_loops: false,
        returns_a_value: false,
        may_produce: false,
    };
    scan.block(body);
    !scan.returns_a_value || scan.may_produce
}

fn closure_can_produce(
    expr: &HirExpr,
    kinds: NullishKinds,
    types: &TypeTable,
    program: &HirProgram,
) -> bool {
    let HirExpr::Closure { body, .. } = expr else {
        return true;
    };
    closure_body_can_produce(body, kinds, types, program)
}

fn declared_type_admits(types: &TypeTable, ty: TypeId, source: TypeId) -> bool {
    if ty == source
        && !matches!(
            types.resolve(source),
            Some(Type::Union { .. } | Type::Tuple { .. })
        )
    {
        return true;
    }
    match types.resolve(source) {
        None | Some(Type::Error) => false,
        Some(Type::Null) => admits_null(types, ty),
        Some(Type::Void) => ret_admits_a_void_value(types, ty),
        Some(Type::Optional { inner, nullish }) => {
            let inner_ok = declared_type_admits(types, ty, *inner);
            inner_ok
                && (!nullish.null || admits_null(types, ty))
                && (!nullish.undefined || ret_admits_a_void_value(types, ty))
        }
        Some(Type::Union { variants }) => variants
            .iter()
            .all(|variant| declared_type_admits(types, ty, *variant)),
        _ => match types.resolve(ty) {
            Some(Type::Optional { inner, .. }) => declared_type_admits(types, *inner, source),
            Some(Type::Union { variants }) if emits_a_unit_value(types, source) => variants
                .iter()
                .any(|variant| declared_type_admits(types, *variant, source)),
            _ => false,
        },
    }
}

fn emits_a_unit_value(types: &TypeTable, ty: TypeId) -> bool {
    matches!(
        types.resolve(ty),
        Some(
            Type::Void
                | Type::Null
                | Type::Error
                | Type::Union { .. }
                | Type::Intersection { .. }
                | Type::Tuple { .. }
        )
    )
}

fn admits_null(types: &TypeTable, ty: TypeId) -> bool {
    match types.resolve(ty) {
        Some(Type::Null) => true,
        Some(Type::Optional { nullish, .. }) => nullish.null,
        Some(Type::Union { variants }) => {
            variants.iter().any(|variant| admits_null(types, *variant))
        }
        _ => false,
    }
}

fn void_wrapper_ret(init: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    let ret = nullish_wrapper_ret(init, types)?;
    matches!(types.resolve(ret), Some(Type::Void)).then_some(ret)
}

fn nullish_wrapper_ret(init: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    let HirExpr::Ternary {
        then_branch,
        else_branch,
        ..
    } = init
    else {
        return None;
    };
    let then_ret = nullish_closure_ret(then_branch, types)?;
    let else_ret = nullish_closure_ret(else_branch, types)?;
    (then_ret == else_ret).then_some(then_ret)
}

fn nullish_closure_ret(expr: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    let HirExpr::Closure { ty, .. } = expr else {
        return None;
    };
    let ret = closure_ret(*ty, types)?;
    closure_ret_needs_a_store_check(types, ret).then_some(ret)
}

fn stored_closure_ret(init: &HirExpr, types: &TypeTable) -> Option<TypeId> {
    match init {
        HirExpr::Closure { ty, .. } => closure_ret(*ty, types),
        HirExpr::TypeAssertion { expr, .. } => stored_closure_ret(expr, types),
        HirExpr::Sequence { exprs, .. } => exprs
            .last()
            .and_then(|last| stored_closure_ret(last, types)),
        _ => None,
    }
}

fn closure_ret_needs_a_store_check(types: &TypeTable, ret: TypeId) -> bool {
    matches!(types.resolve(ret), Some(Type::Union { .. }))
        || ret_admits_a_void_value(types, ret)
        || admits_null(types, ret)
        || matches!(types.resolve(ret), Some(Type::Tuple { .. }))
}

fn is_a_void_value_wrapper(init: &HirExpr, types: &TypeTable) -> bool {
    void_wrapper_ret(init, types).is_some()
}

fn stmt_uses_a_void_wrapper_as_a_value(
    stmt: &HirStmt,
    wrappers: &HashMap<LocalId, TypeId>,
    nullish_wrappers: &HashMap<LocalId, TypeId>,
    void_locals: &HashSet<LocalId>,
    types: &TypeTable,
) -> bool {
    match stmt {
        HirStmt::Expr { expr } => {
            expr_uses_a_void_wrapper_as_a_value(expr, wrappers, void_locals, types, false)
        }
        HirStmt::Let {
            id,
            ty,
            init: Some(init),
            ..
        } => {
            if wrappers.contains_key(id) && is_a_void_value_wrapper(init, types) {
                false
            } else {
                expr_uses_a_void_wrapper_as_a_value(
                    init,
                    wrappers,
                    void_locals,
                    types,
                    wrappers_hold_a_value(init, *ty, types, nullish_wrappers),
                )
            }
        }
        HirStmt::Let { .. } => false,
        HirStmt::Return { value } => value.as_ref().is_some_and(|value| {
            expr_uses_a_void_wrapper_as_a_value(value, wrappers, void_locals, types, true)
        }),
        HirStmt::Throw { expr } => {
            expr_uses_a_void_wrapper_as_a_value(expr, wrappers, void_locals, types, true)
        }
        HirStmt::Block(stmts) => stmts.iter().any(|stmt| {
            stmt_uses_a_void_wrapper_as_a_value(
                stmt,
                wrappers,
                nullish_wrappers,
                void_locals,
                types,
            )
        }),
        HirStmt::If {
            cond,
            then,
            otherwise,
        } => {
            expr_uses_a_void_wrapper_as_a_value(cond, wrappers, void_locals, types, true)
                || stmt_uses_a_void_wrapper_as_a_value(
                    then,
                    wrappers,
                    nullish_wrappers,
                    void_locals,
                    types,
                )
                || otherwise.as_deref().is_some_and(|otherwise| {
                    stmt_uses_a_void_wrapper_as_a_value(
                        otherwise,
                        wrappers,
                        nullish_wrappers,
                        void_locals,
                        types,
                    )
                })
        }
        HirStmt::While { cond, body } => {
            expr_uses_a_void_wrapper_as_a_value(cond, wrappers, void_locals, types, true)
                || stmt_uses_a_void_wrapper_as_a_value(
                    body,
                    wrappers,
                    nullish_wrappers,
                    void_locals,
                    types,
                )
        }
        HirStmt::DoWhile { body, cond } => {
            stmt_uses_a_void_wrapper_as_a_value(
                body,
                wrappers,
                nullish_wrappers,
                void_locals,
                types,
            ) || expr_uses_a_void_wrapper_as_a_value(cond, wrappers, void_locals, types, true)
        }
        HirStmt::ForOf { iter, body, .. }
        | HirStmt::ForAwaitOf { iter, body, .. }
        | HirStmt::ForIn { iter, body, .. } => {
            expr_uses_a_void_wrapper_as_a_value(iter, wrappers, void_locals, types, true)
                || stmt_uses_a_void_wrapper_as_a_value(
                    body,
                    wrappers,
                    nullish_wrappers,
                    void_locals,
                    types,
                )
        }
        HirStmt::Switch { disc, cases } => {
            expr_uses_a_void_wrapper_as_a_value(disc, wrappers, void_locals, types, true)
                || cases.iter().any(|case| {
                    case.test.as_ref().is_some_and(|test| {
                        expr_uses_a_void_wrapper_as_a_value(
                            test,
                            wrappers,
                            void_locals,
                            types,
                            true,
                        )
                    }) || case.body.iter().any(|stmt| {
                        stmt_uses_a_void_wrapper_as_a_value(
                            stmt,
                            wrappers,
                            nullish_wrappers,
                            void_locals,
                            types,
                        )
                    })
                })
        }
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            stmt_uses_a_void_wrapper_as_a_value(
                body,
                wrappers,
                nullish_wrappers,
                void_locals,
                types,
            ) || catch.as_ref().is_some_and(|clause| {
                stmt_uses_a_void_wrapper_as_a_value(
                    &clause.body,
                    wrappers,
                    nullish_wrappers,
                    void_locals,
                    types,
                )
            }) || finally.as_deref().is_some_and(|stmt| {
                stmt_uses_a_void_wrapper_as_a_value(
                    stmt,
                    wrappers,
                    nullish_wrappers,
                    void_locals,
                    types,
                )
            })
        }
        HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => false,
    }
}

fn wrappers_hold_a_value(
    init: &HirExpr,
    ty: TypeId,
    types: &TypeTable,
    nullish_wrappers: &HashMap<LocalId, TypeId>,
) -> bool {
    let target = types.resolve(ty);
    if matches!(target, None | Some(Type::Error)) {
        return false;
    }
    if let Some(source) = call_of_a_nullish_wrapper(init, nullish_wrappers) {
        target != types.resolve(source)
    } else {
        !matches!(target, Some(Type::Void))
    }
}

fn call_of_a_nullish_wrapper(
    init: &HirExpr,
    wrappers: &HashMap<LocalId, TypeId>,
) -> Option<TypeId> {
    nullish_wrapper_local(init, wrappers).and_then(|id| wrappers.get(&id).copied())
}

fn nullish_wrapper_local(init: &HirExpr, wrappers: &HashMap<LocalId, TypeId>) -> Option<LocalId> {
    let HirExpr::Call { callee, .. } = init else {
        return None;
    };
    let id = match callee {
        HirCallee::Closure(id) => *id,
        HirCallee::Indirect(inner) => match inner.as_ref() {
            HirExpr::Local { id, .. } => *id,
            _ => return None,
        },
        HirCallee::Function(_) | HirCallee::Runtime { .. } => return None,
    };
    wrappers.contains_key(&id).then_some(id)
}

fn binary_operands_need_a_plain_value(op: HirBinaryOp, lhs: &HirExpr, rhs: &HirExpr) -> bool {
    match op {
        HirBinaryOp::Coalesce => false,
        HirBinaryOp::Eq | HirBinaryOp::Ne | HirBinaryOp::StrictEq | HirBinaryOp::StrictNe => {
            !matches!(lhs, HirExpr::Null(_) | HirExpr::Undefined(_))
                && !matches!(rhs, HirExpr::Null(_) | HirExpr::Undefined(_))
        }
        _ => true,
    }
}

fn expr_uses_a_void_wrapper_as_a_value(
    expr: &HirExpr,
    wrappers: &HashMap<LocalId, TypeId>,
    void_locals: &HashSet<LocalId>,
    types: &TypeTable,
    value_used: bool,
) -> bool {
    match expr {
        HirExpr::Local { id, .. } if wrappers.contains_key(id) || void_locals.contains(id) => {
            value_used
        }
        HirExpr::Sequence { exprs, .. } => exprs.iter().enumerate().any(|(index, expr)| {
            let is_last = index + 1 == exprs.len();
            expr_uses_a_void_wrapper_as_a_value(
                expr,
                wrappers,
                void_locals,
                types,
                value_used && is_last,
            )
        }),
        HirExpr::TypeAssertion { expr, .. } => {
            expr_uses_a_void_wrapper_as_a_value(expr, wrappers, void_locals, types, value_used)
        }
        HirExpr::Call { callee, args, .. } => {
            let callee_used = match callee {
                HirCallee::Indirect(inner) => {
                    expr_uses_a_void_wrapper_as_a_value(
                        inner,
                        wrappers,
                        void_locals,
                        types,
                        value_used,
                    ) || matches!(inner.as_ref(), HirExpr::Local { id, .. } if void_locals.contains(id))
                }
                HirCallee::Closure(id) => {
                    (wrappers.contains_key(id) && value_used) || void_locals.contains(id)
                }
                HirCallee::Function(_) | HirCallee::Runtime { .. } => false,
            };
            callee_used
                || args.iter().any(|arg| {
                    expr_uses_a_void_wrapper_as_a_value(arg, wrappers, void_locals, types, true)
                })
        }
        HirExpr::Binary { op, lhs, rhs, .. } => {
            let operands_used = binary_operands_need_a_plain_value(*op, lhs, rhs);
            expr_uses_a_void_wrapper_as_a_value(lhs, wrappers, void_locals, types, operands_used)
                || expr_uses_a_void_wrapper_as_a_value(
                    rhs,
                    wrappers,
                    void_locals,
                    types,
                    operands_used,
                )
        }
        HirExpr::Ternary {
            cond,
            then_branch,
            else_branch,
            ..
        } => {
            expr_uses_a_void_wrapper_as_a_value(cond, wrappers, void_locals, types, true)
                || expr_uses_a_void_wrapper_as_a_value(
                    then_branch,
                    wrappers,
                    void_locals,
                    types,
                    value_used,
                )
                || expr_uses_a_void_wrapper_as_a_value(
                    else_branch,
                    wrappers,
                    void_locals,
                    types,
                    value_used,
                )
        }
        HirExpr::Unary { op, expr, .. } => expr_uses_a_void_wrapper_as_a_value(
            expr,
            wrappers,
            void_locals,
            types,
            matches!(op, HirUnaryOp::Not) || value_used,
        ),
        HirExpr::Template { expressions, .. } => expressions.iter().any(|expr| {
            expr_uses_a_void_wrapper_as_a_value(expr, wrappers, void_locals, types, true)
        }),
        _ if value_used => expr_mentions_a_void_wrapper(expr, wrappers, void_locals, types),
        _ => false,
    }
}

fn expr_mentions_a_void_wrapper(
    expr: &HirExpr,
    wrappers: &HashMap<LocalId, TypeId>,
    void_locals: &HashSet<LocalId>,
    types: &TypeTable,
) -> bool {
    struct MentionScan<'a> {
        wrappers: &'a HashMap<LocalId, TypeId>,
        void_locals: &'a HashSet<LocalId>,
        types: &'a TypeTable,
        found: bool,
    }
    impl Visitor for MentionScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if matches!(expr, HirExpr::Local { id, .. }
                if self.wrappers.contains_key(id) || self.void_locals.contains(id))
                || is_a_void_value_wrapper(expr, self.types)
            {
                self.found = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = MentionScan {
        wrappers,
        void_locals,
        types,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

fn enclosing_arrow_is_unannotated(expr: &HirExpr, unannotated_arrows: &[CoreSpan]) -> bool {
    match expr {
        HirExpr::Call {
            callee: HirCallee::Indirect(inner),
            ..
        } => matches!(
            inner.as_ref(),
            HirExpr::Closure { span, .. } if unannotated_arrows.contains(span)
        ),
        _ => false,
    }
}

fn closure_call_cannot_be_typed(expr: &HirExpr, types: &TypeTable) -> bool {
    let HirExpr::Closure { ty, body, .. } = expr else {
        return false;
    };
    body.iter().any(stmt_contains_a_try) && closure_ret_cannot_be_typed(*ty, types)
}

fn closure_ret_cannot_be_typed(ty: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(ty),
        Some(Type::Fn { ret, .. })
            if matches!(types.resolve(*ret), None | Some(Type::Error))
    )
}

fn closure_ret(ty: TypeId, types: &TypeTable) -> Option<TypeId> {
    match types.resolve(ty) {
        Some(Type::Fn { ret, .. }) => Some(*ret),
        _ => None,
    }
}

fn closure_body_returns_a_value_the_ret_cannot_hold(
    body: &[HirStmt],
    ty: TypeId,
    types: &TypeTable,
) -> bool {
    let Some(ret) = closure_ret(ty, types) else {
        return false;
    };
    body.iter()
        .any(|stmt| stmt_returns_a_value_the_ret_cannot_hold(stmt, ret, types))
}

fn stmt_returns_a_value_the_ret_cannot_hold(
    stmt: &HirStmt,
    ret: TypeId,
    types: &TypeTable,
) -> bool {
    match stmt {
        HirStmt::Return {
            value: Some(value), ..
        } => !returned_value_fits_ret(types, ret, value),
        HirStmt::Block(stmts) => stmts
            .iter()
            .any(|stmt| stmt_returns_a_value_the_ret_cannot_hold(stmt, ret, types)),
        HirStmt::If {
            then, otherwise, ..
        } => {
            stmt_returns_a_value_the_ret_cannot_hold(then, ret, types)
                || otherwise.as_deref().is_some_and(|otherwise| {
                    stmt_returns_a_value_the_ret_cannot_hold(otherwise, ret, types)
                })
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => stmt_returns_a_value_the_ret_cannot_hold(body, ret, types),
        HirStmt::Switch { cases, .. } => cases.iter().any(|case| {
            case.body
                .iter()
                .any(|stmt| stmt_returns_a_value_the_ret_cannot_hold(stmt, ret, types))
        }),
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            stmt_returns_a_value_the_ret_cannot_hold(body, ret, types)
                || catch.as_ref().is_some_and(|clause| {
                    stmt_returns_a_value_the_ret_cannot_hold(&clause.body, ret, types)
                })
                || finally.as_deref().is_some_and(|finally| {
                    stmt_returns_a_value_the_ret_cannot_hold(finally, ret, types)
                })
        }
        HirStmt::Let { .. }
        | HirStmt::Expr { .. }
        | HirStmt::Return { value: None }
        | HirStmt::Break { .. }
        | HirStmt::Continue { .. }
        | HirStmt::Throw { .. }
        | HirStmt::Decl(_) => false,
    }
}

#[derive(Clone, Copy)]
enum LiteralKind {
    Number,
    Text,
    Boolean,
}

fn literal_kind(value: &HirExpr) -> Option<LiteralKind> {
    match value {
        HirExpr::Int(..) | HirExpr::Float(..) => Some(LiteralKind::Number),
        HirExpr::String(..) => Some(LiteralKind::Text),
        HirExpr::Bool(..) => Some(LiteralKind::Boolean),
        _ => None,
    }
}

fn literal_fits_ret(types: &TypeTable, ret: TypeId, literal: LiteralKind) -> bool {
    match types.resolve(ret) {
        Some(Type::Void) => true,
        Some(
            Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::F32
            | Type::F64,
        ) => matches!(literal, LiteralKind::Number),
        Some(Type::String) => matches!(literal, LiteralKind::Text),
        Some(Type::Bool) => matches!(literal, LiteralKind::Boolean),
        Some(Type::Optional { inner, .. }) => literal_fits_ret(types, *inner, literal),
        Some(Type::Union { variants }) => variants
            .iter()
            .any(|variant| literal_fits_ret(types, *variant, literal)),
        _ => true,
    }
}

fn returned_value_fits_ret(types: &TypeTable, ret: TypeId, value: &HirExpr) -> bool {
    if value.ty() == ret {
        return true;
    }
    if let Some(literal) = literal_kind(value) {
        return literal_fits_ret(types, ret, literal);
    }
    if !value.has_static_type() {
        return true;
    }
    match (types.resolve(ret), types.resolve(value.ty())) {
        (None | Some(Type::Error), _) | (_, None | Some(Type::Error)) => true,
        (Some(Type::Void), _) => true,
        (Some(Type::Optional { inner, .. }), _) if *inner == value.ty() => true,
        (Some(Type::Union { variants }), _) => variants.contains(&value.ty()),
        _ => false,
    }
}

fn declaration_holds_a_closure_that_cannot_be_typed(
    init: &HirExpr,
    types: &TypeTable,
    enclosing_arrow_unannotated: bool,
) -> Option<DeclarationDefect> {
    let mut walk = DeclarationWalk {
        types,
        seen: Vec::new(),
        enclosing_arrow_unannotated,
        defect: None,
    };
    if walk.holds(init, false) {
        walk.defect
            .or(Some(DeclarationDefect::UninferrableReturnType))
    } else {
        None
    }
}

struct DeclarationWalk<'a> {
    types: &'a TypeTable,
    seen: Vec<*const HirExpr>,
    enclosing_arrow_unannotated: bool,
    defect: Option<DeclarationDefect>,
}

impl DeclarationWalk<'_> {
    fn holds(&mut self, expr: &HirExpr, inside_value_wrapper: bool) -> bool {
        let address = std::ptr::from_ref(expr);
        if self.seen.contains(&address) {
            return false;
        }
        self.seen.push(address);
        let types = self.types;
        let found = match expr {
            HirExpr::TypeAssertion { expr, .. } => self.holds(expr, inside_value_wrapper),
            HirExpr::Sequence { exprs, .. } => exprs
                .last()
                .is_some_and(|last| self.holds(last, inside_value_wrapper)),
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => self.holds(then_branch, true) || self.holds(else_branch, true),
            HirExpr::Binary {
                op: HirBinaryOp::And | HirBinaryOp::Or | HirBinaryOp::Coalesce,
                lhs,
                rhs,
                ..
            } => self.holds(lhs, inside_value_wrapper) || self.holds(rhs, inside_value_wrapper),
            HirExpr::ArrayLiteral { elements, .. } => elements
                .iter()
                .any(|element| self.holds(element, inside_value_wrapper)),
            HirExpr::Index { owner, .. } => self.holds(owner, inside_value_wrapper),
            HirExpr::Closure { body, ty, .. } if inside_value_wrapper => {
                if !body.iter().any(stmt_contains_a_try) {
                    false
                } else if self.enclosing_arrow_unannotated
                    || closure_ret_cannot_be_typed(*ty, types)
                {
                    self.defect = Some(DeclarationDefect::UninferrableReturnType);
                    true
                } else if closure_body_returns_a_value_the_ret_cannot_hold(body, *ty, types) {
                    self.defect = Some(DeclarationDefect::ReturnValueDoesNotFitTheReturnType);
                    true
                } else {
                    false
                }
            }
            _ => {
                if closure_call_cannot_be_typed(expr, types) {
                    self.defect = Some(DeclarationDefect::UninferrableReturnType);
                    true
                } else {
                    false
                }
            }
        };
        self.seen.pop();
        found
    }
}

fn copies_a_local(expr: &HirExpr) -> bool {
    match expr {
        HirExpr::Local { .. } => true,
        HirExpr::TypeAssertion { expr, .. } => copies_a_local(expr),
        _ => false,
    }
}

fn stmt_contains_a_try(stmt: &HirStmt) -> bool {
    match stmt {
        HirStmt::Try { .. } => true,
        HirStmt::Block(stmts) => stmts.iter().any(stmt_contains_a_try),
        HirStmt::If {
            then, otherwise, ..
        } => stmt_contains_a_try(then) || otherwise.as_deref().is_some_and(stmt_contains_a_try),
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => stmt_contains_a_try(body),
        HirStmt::Switch { cases, .. } => cases
            .iter()
            .any(|case| case.body.iter().any(stmt_contains_a_try)),
        HirStmt::Let { .. }
        | HirStmt::Expr { .. }
        | HirStmt::Return { .. }
        | HirStmt::Break { .. }
        | HirStmt::Continue { .. }
        | HirStmt::Throw { .. }
        | HirStmt::Decl(_) => false,
    }
}

fn field_init_lifts_a_throwing_generator(decls: &[HirDecl], types: &TypeTable) -> bool {
    decls.iter().any(|decl| match decl {
        HirDecl::Function(function) => {
            function.is_generator && body_has_uncaught_throw(&function.body, types)
        }
        _ => false,
    })
}

fn body_has_uncaught_throw(stmts: &[HirStmt], types: &TypeTable) -> bool {
    stmts
        .iter()
        .any(|stmt| stmt_has_uncaught_throw(stmt, types))
}

fn stmt_has_uncaught_throw(stmt: &HirStmt, types: &TypeTable) -> bool {
    match stmt {
        HirStmt::Throw { .. } => true,
        HirStmt::Block(stmts) => body_has_uncaught_throw(stmts, types),
        HirStmt::If {
            then, otherwise, ..
        } => {
            stmt_has_uncaught_throw(then, types)
                || otherwise
                    .as_deref()
                    .is_some_and(|otherwise| stmt_has_uncaught_throw(otherwise, types))
        }
        HirStmt::While { body, .. }
        | HirStmt::DoWhile { body, .. }
        | HirStmt::ForOf { body, .. }
        | HirStmt::ForAwaitOf { body, .. }
        | HirStmt::ForIn { body, .. } => stmt_has_uncaught_throw(body, types),
        HirStmt::Switch { cases, .. } => cases
            .iter()
            .any(|case| body_has_uncaught_throw(&case.body, types)),
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            (catch.is_none() && stmt_has_uncaught_throw(body, types))
                || catch
                    .as_ref()
                    .is_some_and(|clause| stmt_has_uncaught_throw(&clause.body, types))
                || finally
                    .as_deref()
                    .is_some_and(|finally| stmt_has_uncaught_throw(finally, types))
        }
        HirStmt::Let { init, .. } => init
            .as_ref()
            .is_some_and(|init| expr_has_uncaught_throw(init, types)),
        HirStmt::Expr { expr } => expr_has_uncaught_throw(expr, types),
        HirStmt::Return { value } => value
            .as_ref()
            .is_some_and(|value| expr_has_uncaught_throw(value, types)),
        HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => false,
    }
}

fn expr_has_uncaught_throw(expr: &HirExpr, types: &TypeTable) -> bool {
    let mut scan = ThrowEscapeScan::new(types);
    scan.expr_throws(expr)
}

fn field_init_lowers_an_unannotated_async_closure(
    expr: &HirExpr,
    async_marks: &[CoreSpan],
    types: &TypeTable,
) -> bool {
    struct AsyncClosureScan<'a> {
        marks: &'a [CoreSpan],
        types: &'a TypeTable,
        found: bool,
    }
    impl Visitor for AsyncClosureScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if let HirExpr::Closure { ty, span, .. } = expr
                && self.marks.contains(span)
                && matches!(
                    self.types.resolve(*ty),
                    Some(Type::Fn { ret, .. })
                        if matches!(self.types.resolve(*ret), None | Some(Type::Error))
                )
            {
                self.found = true;
                return;
            }
            walk_expr(self, expr);
        }
    }
    let mut scan = AsyncClosureScan {
        marks: async_marks,
        types,
        found: false,
    };
    scan.visit_expr(expr);
    scan.found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClosureKind {
    Throws,
    Thrower,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct LocalClosureKind {
    kind: ClosureKind,
    copied: bool,
    loses_static_type: bool,
}

struct ThrowEscapeScan<'a> {
    types: &'a TypeTable,
    closure_kinds: HashMap<LocalId, LocalClosureKind>,
    ints: HashMap<LocalId, i128>,
}

impl<'a> ThrowEscapeScan<'a> {
    fn new(types: &'a TypeTable) -> Self {
        Self {
            types,
            closure_kinds: HashMap::new(),
            ints: HashMap::new(),
        }
    }
}

impl ThrowEscapeScan<'_> {
    fn body_escapes(&mut self, stmts: &[HirStmt]) -> bool {
        let saved = self.closure_kinds.clone();
        let escapes = self.stmts_escape(stmts);
        self.closure_kinds = saved;
        escapes
    }

    fn closure_kind(&mut self, body: &[HirStmt]) -> Option<ClosureKind> {
        let saved = self.closure_kinds.clone();
        let escapes = self.stmts_escape(body);
        let returns_thrower = self.stmts_return_a_throwing_closure(body);
        self.closure_kinds = saved;
        if escapes {
            Some(ClosureKind::Throws)
        } else if returns_thrower {
            Some(ClosureKind::Thrower)
        } else {
            None
        }
    }

    fn stmts_escape(&mut self, stmts: &[HirStmt]) -> bool {
        let mut escapes = false;
        for stmt in stmts {
            if self.stmt_escapes(stmt) {
                escapes = true;
            }
            if stmt_abruptly_transfers(stmt) {
                break;
            }
        }
        escapes
    }

    fn nested_body_escapes(&mut self, stmt: &HirStmt) -> bool {
        match stmt {
            HirStmt::Block(stmts) => self.body_escapes(stmts),
            other => self.stmt_escapes(other),
        }
    }

    fn stmt_escapes(&mut self, stmt: &HirStmt) -> bool {
        let mut writes = IntWriteScan { scan: self };
        walk_stmt(&mut writes, stmt);
        match stmt {
            HirStmt::Throw { .. } => true,
            HirStmt::Block(stmts) => self.body_escapes(stmts),
            HirStmt::Let { id, ty, init, .. } => {
                let Some(init) = init else {
                    self.closure_kinds.remove(id);
                    self.ints.remove(id);
                    return false;
                };
                match self.aliased_kind(init) {
                    Some(kind) => {
                        let copied = copies_a_local(init);
                        let loses_static_type = self.loses_static_type(init)
                            || !self.type_can_be_restored_to_a_closure(*ty);
                        self.closure_kinds.insert(
                            *id,
                            LocalClosureKind {
                                kind,
                                copied,
                                loses_static_type,
                            },
                        );
                    }
                    None => {
                        self.closure_kinds.remove(id);
                    }
                }
                match self.eval_int(init) {
                    Some(value) => {
                        self.ints.insert(*id, value);
                    }
                    None => {
                        self.ints.remove(id);
                    }
                }
                self.expr_throws(init)
            }
            HirStmt::Expr { expr } => self.expr_throws(expr),
            HirStmt::Return { value } => {
                value.as_ref().is_some_and(|value| self.expr_throws(value))
            }
            HirStmt::If {
                cond,
                then,
                otherwise,
            } => match self.eval_cond(cond) {
                Some(true) => self.stmt_escapes(then),
                Some(false) => otherwise
                    .as_ref()
                    .is_some_and(|otherwise| self.stmt_escapes(otherwise)),
                None => {
                    self.expr_throws(cond)
                        || self.stmt_escapes(then)
                        || otherwise
                            .as_ref()
                            .is_some_and(|otherwise| self.stmt_escapes(otherwise))
                }
            },
            HirStmt::While { cond, body } => {
                if self.eval_cond(cond) == Some(false) {
                    false
                } else {
                    self.expr_throws(cond) || self.stmt_escapes(body)
                }
            }
            HirStmt::DoWhile { body, cond } => self.stmt_escapes(body) || self.expr_throws(cond),
            HirStmt::ForOf {
                binding,
                iter,
                body,
                ..
            }
            | HirStmt::ForAwaitOf {
                binding,
                iter,
                body,
                ..
            }
            | HirStmt::ForIn {
                binding,
                iter,
                body,
                ..
            } => {
                self.closure_kinds.remove(binding);
                self.ints.remove(binding);
                self.expr_throws(iter)
                    || self.iterates_a_type_losing_closure(iter)
                    || self.stmt_escapes(body)
            }
            HirStmt::Switch { disc, cases } => self.switch_escapes(disc, cases),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => self.try_escapes(body, catch.as_ref(), finally.as_deref()),
            HirStmt::Break { .. } | HirStmt::Continue { .. } | HirStmt::Decl(_) => false,
        }
    }

    fn eval_int(&self, expr: &HirExpr) -> Option<i128> {
        literal_int(expr, &|id| self.ints.get(&id).copied())
    }

    fn eval_cond(&self, expr: &HirExpr) -> Option<bool> {
        literal_cond_with(expr, &|id| self.ints.get(&id).copied())
    }

    fn note_int_write(&mut self, expr: &HirExpr) {
        match expr {
            HirExpr::Assignment { target, .. } | HirExpr::CompoundUpdate { target, .. } => {
                if let HirExpr::Local { id, .. } = target.as_ref() {
                    self.ints.remove(id);
                }
            }
            _ => {}
        }
    }

    fn switch_escapes(&mut self, disc: &HirExpr, cases: &[HirSwitchCase]) -> bool {
        if self.expr_throws(disc) {
            return true;
        }
        let Some(disc) = literal_int(disc, &|_| None) else {
            return cases.iter().any(|case| {
                case.test
                    .as_ref()
                    .is_some_and(|test| self.expr_throws(test))
                    || self.stmts_escape(&case.body)
            });
        };
        let disc = ConstantValue::Int(disc);
        let live = live_switch_cases(&disc, cases);
        let definite_match = cases
            .iter()
            .position(|case| case.test.as_ref().and_then(constant_value).as_ref() == Some(&disc));
        cases.iter().enumerate().any(|(index, case)| {
            let selector_runs = definite_match.is_none_or(|match_index| index <= match_index);
            let selector_escapes = selector_runs
                && case
                    .test
                    .as_ref()
                    .is_some_and(|test| self.expr_throws(test));
            selector_escapes || (live[index] && self.stmts_escape(&case.body))
        })
    }

    fn try_escapes(
        &mut self,
        body: &HirStmt,
        catch: Option<&HirCatchClause>,
        finally: Option<&HirStmt>,
    ) -> bool {
        let saved = self.closure_kinds.clone();
        let body_escapes = self.nested_body_escapes(body);
        let catch_escapes = catch.is_some_and(|clause| self.nested_body_escapes(&clause.body));
        let (finally_escapes, finally_returns) = match finally {
            Some(stmt) => {
                let escapes = self.nested_body_escapes(stmt);
                (escapes, stmt_always_returns(stmt))
            }
            None => (false, false),
        };
        self.closure_kinds = saved;
        if finally_escapes {
            return true;
        }
        if finally_returns {
            return false;
        }
        let catch_reachable = body_escapes;
        (body_escapes && catch.is_none()) || (catch_reachable && catch_escapes)
    }

    fn expr_throws(&mut self, expr: &HirExpr) -> bool {
        match expr {
            HirExpr::Closure { .. } => false,
            HirExpr::Call { callee, args, .. } => {
                if args.iter().any(|arg| self.holds_a_throwing_closure(arg)) {
                    return true;
                }
                self.callee_throws(callee)
            }
            HirExpr::New { callee, args, .. } => {
                if args.iter().any(|arg| self.holds_a_throwing_closure(arg)) {
                    return true;
                }
                self.expr_throws(callee)
            }
            _ => {
                let mut nested = NestedEscapeScan {
                    scan: self,
                    escapes: false,
                };
                walk_expr(&mut nested, expr);
                nested.escapes
            }
        }
    }

    fn callee_throws(&mut self, callee: &HirCallee) -> bool {
        match callee {
            HirCallee::Closure(id) => self.local_throws(*id),
            HirCallee::Indirect(inner) => self.indirect_callee_throws(inner),
            HirCallee::Function(_) | HirCallee::Runtime { .. } => false,
        }
    }

    fn indirect_callee_throws(&mut self, inner: &HirExpr) -> bool {
        match inner {
            HirExpr::Closure { body, .. } => self.closure_kind(body) == Some(ClosureKind::Throws),
            HirExpr::Local { id, .. } => self.local_throws(*id),
            HirExpr::OptionalChain { base, .. } => self.indirect_callee_throws(base),
            HirExpr::Index { owner, .. } => {
                self.iterates_a_type_losing_closure(owner) || self.expr_throws(inner)
            }
            HirExpr::TypeAssertion { expr, target, span } => {
                if !self.asserted_callee_keeps_a_callable_type(expr, *target)
                    || is_non_null_assertion(expr, *target, *span)
                {
                    self.aliased_kind(expr) == Some(ClosureKind::Throws)
                        && !self.assertion_restores_a_callable_type(expr)
                } else {
                    let mut nested = NestedEscapeScan {
                        scan: self,
                        escapes: false,
                    };
                    nested.visit_expr(expr);
                    nested.escapes
                }
            }
            other => self.expr_throws(other),
        }
    }

    fn local_throws(&self, id: LocalId) -> bool {
        self.closure_kinds.get(&id).is_some_and(|kind| {
            kind.kind == ClosureKind::Throws && (!kind.copied || kind.loses_static_type)
        })
    }

    fn iterates_a_type_losing_closure(&mut self, iter: &HirExpr) -> bool {
        match iter {
            HirExpr::ArrayLiteral { elements, .. } => elements
                .iter()
                .any(|element| self.holds_a_type_losing_closure(element)),
            HirExpr::TypeAssertion { expr, .. } => self.iterates_a_type_losing_closure(expr),
            HirExpr::Index { owner, .. } => self.iterates_a_type_losing_closure(owner),
            HirExpr::Sequence { exprs, .. } => exprs
                .last()
                .is_some_and(|last| self.iterates_a_type_losing_closure(last)),
            HirExpr::Call {
                callee: HirCallee::Runtime { name, .. },
                args,
                ..
            } if name.as_str() == ARRAY_CONCAT_RUNTIME => {
                args.iter().any(|arg| self.holds_a_type_losing_closure(arg))
            }
            _ => false,
        }
    }

    fn holds_a_type_losing_closure(&mut self, element: &HirExpr) -> bool {
        match element {
            HirExpr::ArrayLiteral { .. }
            | HirExpr::TypeAssertion { .. }
            | HirExpr::Index { .. }
            | HirExpr::Sequence { .. } => self.iterates_a_type_losing_closure(element),
            HirExpr::Call {
                callee: HirCallee::Runtime { name, .. },
                ..
            } if name.as_str() == ARRAY_CONCAT_RUNTIME => {
                self.iterates_a_type_losing_closure(element)
            }
            _ => {
                self.aliased_kind(element) == Some(ClosureKind::Throws)
                    && self.loses_static_type(element)
            }
        }
    }

    fn value_kind(&mut self, expr: &HirExpr) -> Option<ClosureKind> {
        match expr {
            HirExpr::Closure { body, .. } => self.closure_kind(body),
            HirExpr::TypeAssertion { expr, .. } => self.value_kind(expr),
            HirExpr::Sequence { exprs, .. } => {
                exprs.last().and_then(|last| self.aliased_kind(last))
            }
            HirExpr::Ternary {
                then_branch,
                else_branch,
                ..
            } => {
                let then_kind = self.aliased_kind(then_branch);
                let else_kind = self.aliased_kind(else_branch);
                match (then_kind, else_kind) {
                    (Some(ClosureKind::Throws), _) | (_, Some(ClosureKind::Throws)) => {
                        Some(ClosureKind::Throws)
                    }
                    (Some(ClosureKind::Thrower), Some(ClosureKind::Thrower)) => {
                        Some(ClosureKind::Thrower)
                    }
                    _ => None,
                }
            }
            HirExpr::Call { callee, .. } => match self.callee_kind(callee) {
                Some(ClosureKind::Thrower) => Some(ClosureKind::Throws),
                _ => None,
            },
            _ => None,
        }
    }

    fn callee_kind(&mut self, callee: &HirCallee) -> Option<ClosureKind> {
        match callee {
            HirCallee::Indirect(inner) => self.aliased_kind(inner),
            HirCallee::Closure(id) => self.closure_kinds.get(id).map(|kind| kind.kind),
            HirCallee::Function(_) | HirCallee::Runtime { .. } => None,
        }
    }

    fn loses_static_type(&mut self, expr: &HirExpr) -> bool {
        match expr {
            HirExpr::Local { id, .. } => self
                .closure_kinds
                .get(id)
                .is_some_and(|kind| kind.loses_static_type),
            HirExpr::TypeAssertion {
                expr: inner,
                target,
                span,
            } => self.assertion_loses_static_type(inner, *target, *span),
            HirExpr::Sequence { .. } | HirExpr::Ternary { .. } => true,
            HirExpr::Call { callee, .. } => self.callee_kind(callee) == Some(ClosureKind::Thrower),
            _ => false,
        }
    }

    fn assertion_loses_static_type(
        &mut self,
        inner: &HirExpr,
        target: TypeId,
        span: CoreSpan,
    ) -> bool {
        if self.type_is_callable(target) {
            return !self.type_can_be_restored_to_a_closure(inner.ty());
        }
        is_non_null_assertion(inner, target, span)
            && (target != inner.ty() || self.loses_static_type(inner))
    }

    fn type_is_callable(&self, ty: TypeId) -> bool {
        matches!(self.types.resolve(ty), Some(Type::Fn { .. }))
    }

    fn type_can_be_restored_to_a_closure(&self, ty: TypeId) -> bool {
        match self.types.resolve(ty) {
            None | Some(Type::Error | Type::Fn { .. }) => true,
            Some(Type::Optional { inner, .. }) => self.type_can_be_restored_to_a_closure(*inner),
            _ => false,
        }
    }

    fn asserted_operand_loses_the_static_type(&mut self, value: &HirExpr) -> bool {
        match value {
            HirExpr::TypeAssertion { expr, .. } => self.loses_static_type(expr),
            _ => false,
        }
    }

    fn returns_a_nullable_closure_value(&self, value: &HirExpr) -> bool {
        match value {
            HirExpr::TypeAssertion { expr, target, span }
                if is_non_null_assertion(expr, *target, *span) =>
            {
                self.type_is_a_nullable_closure(expr.ty())
            }
            _ => self.type_is_a_nullable_closure(value.ty()),
        }
    }

    fn type_is_a_nullable_closure(&self, ty: TypeId) -> bool {
        matches!(self.types.resolve(ty), Some(Type::Optional { .. }))
            && self.type_can_be_restored_to_a_closure(ty)
    }

    fn asserted_callee_keeps_a_callable_type(&self, inner: &HirExpr, target: TypeId) -> bool {
        if self.type_is_callable(target) && assertion_over_an_optional_operand(inner, self.types) {
            return false;
        }
        let operand = self.types.resolve(inner.ty());
        let operand_fits =
            operand.is_none() || matches!(operand, Some(Type::Error | Type::Fn { .. }));
        operand_fits && self.type_is_callable(target)
    }

    fn assertion_restores_a_callable_type(&self, operand: &HirExpr) -> bool {
        let ty = operand.ty();
        self.type_is_callable(ty) || self.type_is_a_nullable_closure(ty)
    }

    fn aliased_kind(&mut self, expr: &HirExpr) -> Option<ClosureKind> {
        match expr {
            HirExpr::Local { id, .. } => self.closure_kinds.get(id).map(|kind| kind.kind),
            HirExpr::TypeAssertion { expr, .. } => self.aliased_kind(expr),
            other => self.value_kind(other),
        }
    }

    fn is_throwing_closure(&mut self, expr: &HirExpr) -> bool {
        self.value_kind(expr) == Some(ClosureKind::Throws)
    }

    fn stores_a_throwing_closure(&mut self, expr: &HirExpr) -> bool {
        match expr {
            HirExpr::TypeAssertion { expr, .. } => self.stores_a_throwing_closure(expr),
            HirExpr::Sequence { exprs, .. } => exprs
                .last()
                .is_some_and(|last| self.stores_a_throwing_closure(last)),
            _ => self.is_throwing_closure(expr),
        }
    }

    fn holds_a_throwing_closure(&mut self, expr: &HirExpr) -> bool {
        if self.is_throwing_closure(expr) {
            return true;
        }
        let mut nested = NestedEscapeScan {
            scan: self,
            escapes: false,
        };
        nested.visit_expr(expr);
        nested.escapes
    }

    fn stmts_return_a_throwing_closure(&mut self, stmts: &[HirStmt]) -> bool {
        stmts
            .iter()
            .any(|stmt| self.stmt_returns_a_throwing_closure(stmt))
    }

    fn stmt_returns_a_throwing_closure(&mut self, stmt: &HirStmt) -> bool {
        match stmt {
            HirStmt::Return {
                value: Some(value), ..
            } => {
                self.aliased_kind(value) == Some(ClosureKind::Throws)
                    && (self.loses_static_type(value)
                        || self.asserted_operand_loses_the_static_type(value)
                        || self.returns_a_nullable_closure_value(value))
            }
            HirStmt::Block(stmts) => self.stmts_return_a_throwing_closure(stmts),
            HirStmt::If {
                then, otherwise, ..
            } => {
                self.stmt_returns_a_throwing_closure(then)
                    || otherwise
                        .as_ref()
                        .is_some_and(|otherwise| self.stmt_returns_a_throwing_closure(otherwise))
            }
            HirStmt::While { body, .. }
            | HirStmt::DoWhile { body, .. }
            | HirStmt::ForOf { body, .. }
            | HirStmt::ForAwaitOf { body, .. }
            | HirStmt::ForIn { body, .. } => self.stmt_returns_a_throwing_closure(body),
            HirStmt::Switch { cases, .. } => cases
                .iter()
                .any(|case| self.stmts_return_a_throwing_closure(&case.body)),
            HirStmt::Try {
                body,
                catch,
                finally,
            } => {
                self.stmt_returns_a_throwing_closure(body)
                    || catch
                        .as_ref()
                        .is_some_and(|clause| self.stmt_returns_a_throwing_closure(&clause.body))
                    || finally
                        .as_ref()
                        .is_some_and(|stmt| self.stmt_returns_a_throwing_closure(stmt))
            }
            _ => false,
        }
    }
}

struct IntWriteScan<'s, 'a> {
    scan: &'s mut ThrowEscapeScan<'a>,
}

impl Visitor for IntWriteScan<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.scan.note_int_write(expr);
        walk_expr(self, expr);
    }
}

struct NestedEscapeScan<'s, 'a> {
    scan: &'s mut ThrowEscapeScan<'a>,
    escapes: bool,
}

impl Visitor for NestedEscapeScan<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.escapes {
            return;
        }
        match expr {
            HirExpr::Closure { body, .. } => {
                if self.scan.body_escapes(body) {
                    self.escapes = true;
                    return;
                }
                walk_expr(self, expr);
            }
            HirExpr::Call { callee, args, .. } => {
                if args
                    .iter()
                    .any(|arg| self.scan.holds_a_throwing_closure(arg))
                    || self.scan.callee_throws(callee)
                {
                    self.escapes = true;
                    return;
                }
                walk_expr(self, expr);
            }
            HirExpr::New { callee, args, .. } => {
                if args
                    .iter()
                    .any(|arg| self.scan.holds_a_throwing_closure(arg))
                    || self.scan.expr_throws(callee)
                {
                    self.escapes = true;
                    return;
                }
                walk_expr(self, expr);
            }
            _ => walk_expr(self, expr),
        }
    }
}

fn is_non_null_assertion(inner: &HirExpr, target: TypeId, span: CoreSpan) -> bool {
    let operand_end = inner.span().end;
    span.end > operand_end
        && (target == inner.ty() || span.end - operand_end < MIN_TYPE_ASSERTION_CLAUSE_LEN)
}

fn assertion_over_an_optional_operand(expr: &HirExpr, types: &TypeTable) -> bool {
    match expr {
        HirExpr::TypeAssertion { expr, .. } => {
            matches!(types.resolve(expr.ty()), Some(Type::Optional { .. }))
        }
        _ => false,
    }
}

fn literal_cond_with<F: Fn(LocalId) -> Option<i128>>(expr: &HirExpr, ints: &F) -> Option<bool> {
    match expr {
        HirExpr::Bool(value, _) => Some(*value),
        HirExpr::Int(value, _) => Some(*value != 0),
        HirExpr::Float(value, _) => {
            let value = f64::from_bits(*value);
            Some(value != 0.0 && !value.is_nan())
        }
        HirExpr::String(value, _) => Some(!value.as_str().is_empty()),
        HirExpr::Null(_) | HirExpr::Unit(_) | HirExpr::Undefined(_) => Some(false),
        HirExpr::Global { name, .. } if name.as_str() == "NaN" => Some(false),
        HirExpr::BigInt { value, .. } => bigint_truthiness(value.as_str()),
        HirExpr::Local { id, .. } => ints(*id).map(|value| value != 0),
        HirExpr::TypeAssertion { expr, .. } => literal_cond_with(expr, ints),
        HirExpr::Unary {
            op: HirUnaryOp::Not,
            expr,
            ..
        } => Some(!literal_cond_with(expr, ints)?),
        HirExpr::Unary {
            op: HirUnaryOp::Void,
            ..
        } => Some(false),
        HirExpr::Binary { op, lhs, rhs, .. } => match op {
            HirBinaryOp::And => {
                Some(literal_cond_with(lhs, ints)? && literal_cond_with(rhs, ints)?)
            }
            HirBinaryOp::Or => Some(literal_cond_with(lhs, ints)? || literal_cond_with(rhs, ints)?),
            HirBinaryOp::Lt
            | HirBinaryOp::Le
            | HirBinaryOp::Gt
            | HirBinaryOp::Ge
            | HirBinaryOp::Eq
            | HirBinaryOp::Ne
            | HirBinaryOp::StrictEq
            | HirBinaryOp::StrictNe => {
                if is_nan_global(lhs) || is_nan_global(rhs) {
                    return Some(matches!(op, HirBinaryOp::Ne | HirBinaryOp::StrictNe));
                }
                let lhs = literal_int(lhs, ints)?;
                let rhs = literal_int(rhs, ints)?;
                Some(match op {
                    HirBinaryOp::Lt => lhs < rhs,
                    HirBinaryOp::Le => lhs <= rhs,
                    HirBinaryOp::Gt => lhs > rhs,
                    HirBinaryOp::Ge => lhs >= rhs,
                    HirBinaryOp::Eq | HirBinaryOp::StrictEq => lhs == rhs,
                    _ => lhs != rhs,
                })
            }
            _ => literal_int(expr, ints).map(|value| value != 0),
        },
        _ => literal_int(expr, ints).map(|value| value != 0),
    }
}

fn bigint_truthiness(value: &str) -> Option<bool> {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(digits.bytes().any(|byte| byte != b'0'))
}

fn is_nan_global(expr: &HirExpr) -> bool {
    matches!(strip_assertions(expr), HirExpr::Global { name, .. } if name.as_str() == "NaN")
}

fn literal_int<F: Fn(LocalId) -> Option<i128>>(expr: &HirExpr, ints: &F) -> Option<i128> {
    match expr {
        HirExpr::Int(value, _) => Some(*value),
        HirExpr::Local { id, .. } => ints(*id),
        HirExpr::TypeAssertion { expr, .. } => literal_int(expr, ints),
        HirExpr::Unary {
            op: HirUnaryOp::Neg,
            expr,
            ..
        } => literal_int(expr, ints)?.checked_neg(),
        HirExpr::Binary { op, lhs, rhs, .. } => {
            let lhs = literal_int(lhs, ints)?;
            let rhs = literal_int(rhs, ints)?;
            match op {
                HirBinaryOp::Add => lhs.checked_add(rhs),
                HirBinaryOp::Sub => lhs.checked_sub(rhs),
                HirBinaryOp::Mul => lhs.checked_mul(rhs),
                _ => None,
            }
        }
        _ => None,
    }
}

fn stmt_abruptly_transfers(stmt: &HirStmt) -> bool {
    match stmt {
        HirStmt::Break { .. } | HirStmt::Continue { .. } => true,
        HirStmt::Block(stmts) => stmts.last().is_some_and(stmt_abruptly_transfers),
        HirStmt::Try {
            body,
            catch,
            finally,
        } => {
            if finally.as_deref().is_some_and(stmt_abruptly_transfers) {
                true
            } else if !stmt_abruptly_transfers(body) {
                false
            } else if !matches!(body.completion(), Completion::Throws) {
                true
            } else {
                catch
                    .as_ref()
                    .is_none_or(|clause| stmt_abruptly_transfers(&clause.body))
            }
        }
        _ => stmt.is_terminal(),
    }
}

#[derive(Clone, PartialEq)]
enum ConstantValue {
    Int(i128),
    Str(Atom),
    Bool(bool),
    Null,
    Undefined,
}

fn constant_value(expr: &HirExpr) -> Option<ConstantValue> {
    match strip_assertions(expr) {
        HirExpr::Int(value, _) => Some(ConstantValue::Int(*value)),
        HirExpr::String(value, _) => Some(ConstantValue::Str(value.clone())),
        HirExpr::Bool(value, _) => Some(ConstantValue::Bool(*value)),
        HirExpr::Null(_) => Some(ConstantValue::Null),
        HirExpr::Undefined(_) | HirExpr::Unit(_) => Some(ConstantValue::Undefined),
        _ => None,
    }
}

fn live_switch_cases(disc: &ConstantValue, cases: &[HirSwitchCase]) -> Vec<bool> {
    let mut live = vec![false; cases.len()];
    let mut entries: Vec<usize> = Vec::new();
    let mut constant_match = None;
    for (index, case) in cases.iter().enumerate() {
        match case.test.as_ref().map(constant_value) {
            Some(Some(value)) => {
                if value == *disc && constant_match.is_none() {
                    constant_match = Some(index);
                }
            }
            Some(None) => entries.push(index),
            None => {}
        }
    }
    if let Some(index) = constant_match {
        entries.push(index);
    } else if let Some(index) = cases.iter().position(HirSwitchCase::is_default) {
        entries.push(index);
    }
    for entry in entries {
        for index in entry..cases.len() {
            live[index] = true;
            if cases[index]
                .body
                .last()
                .is_some_and(stmt_abruptly_transfers)
            {
                break;
            }
        }
    }
    live
}

fn stmt_always_returns(stmt: &HirStmt) -> bool {
    match stmt {
        HirStmt::Return { .. } | HirStmt::Throw { .. } => true,
        HirStmt::Block(stmts) => stmts.last().is_some_and(stmt_always_returns),
        _ => false,
    }
}

fn is_field_initializer_capture(field_name: &Atom) -> bool {
    field_name.as_str().is_empty()
}

fn collect_enclosing_local_reads(
    expr: &HirExpr,
    scope: &BodyScope,
    out: &mut Vec<(Atom, LocalId, TypeId, CoreSpan)>,
) {
    struct ReadScan<'a> {
        scope: &'a BodyScope,
        out: &'a mut Vec<(Atom, LocalId, TypeId, CoreSpan)>,
    }
    impl Visitor for ReadScan<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExpr::Local { id, ty, span } = expr
                && id.raw() != FIELD_INIT_RECEIVER_ID
                && !self
                    .out
                    .iter()
                    .any(|(_, existing, _, _)| existing.raw() == id.raw())
                && let Some(name) = self.scope.name_of_local(*id)
            {
                self.out.push((Atom::from(name), *id, *ty, *span));
            }
            walk_expr(self, expr);
        }
    }
    ReadScan { scope, out }.visit_expr(expr);
}

fn static_field_global_name(class: &str, field: &str, ty: TypeId) -> Atom {
    Atom::from(format!(
        "{}__{}_{}",
        rust_ident_escape(class),
        rust_ident_escape(field),
        ty.raw()
    ))
}

fn class_key_hir_name(class_ty: TypeId, key: &oxc_ast::ast::PropertyKey<'_>) -> Option<Atom> {
    if let Some(private) = key.private_name() {
        return Some(private_member_hir_name(class_ty, private.as_str()));
    }
    key.static_name().map(|name| Atom::from(name.as_ref()))
}

fn collect_own_method_names(class: &Class<'_>, class_ty: TypeId) -> Vec<Atom> {
    let mut names = Vec::new();
    for element in &class.body.body {
        let oxc_ast::ast::ClassElement::MethodDefinition(md) = element else {
            continue;
        };
        if md.r#static {
            continue;
        }
        let Some(base) = class_key_hir_name(class_ty, &md.key) else {
            continue;
        };
        let name = match md.kind {
            MethodDefinitionKind::Get => Atom::from(format!("__get_{base}")),
            MethodDefinitionKind::Set => Atom::from(format!("__set_{base}")),
            _ => base,
        };
        names.push(name);
    }
    names
}

fn reserve_private_lowered_name(
    public_names: &mut HashSet<Atom>,
    class_ty: TypeId,
    private_name: &str,
) -> Atom {
    let mut lowered = private_member_hir_name(class_ty, private_name);
    loop {
        let getter = Atom::from(format!("__get_{}", lowered.as_str()));
        let setter = Atom::from(format!("__set_{}", lowered.as_str()));
        if !public_names.contains(&lowered)
            && !public_names.contains(&getter)
            && !public_names.contains(&setter)
        {
            public_names.insert(lowered.clone());
            public_names.insert(getter);
            public_names.insert(setter);
            return lowered;
        }
        lowered = Atom::from(format!("{}__dup", lowered.as_str()));
    }
}

fn collect_private_members(class: &Class<'_>, class_ty: TypeId) -> HashMap<Atom, PrivateMember> {
    let mut public_names: HashSet<Atom> = HashSet::new();
    for element in &class.body.body {
        let (key, kind) = match element {
            oxc_ast::ast::ClassElement::MethodDefinition(md) => (&md.key, Some(md.kind)),
            oxc_ast::ast::ClassElement::PropertyDefinition(p) => (&p.key, None),
            _ => continue,
        };
        if key.private_name().is_some() {
            continue;
        }
        match kind {
            Some(kind) => {
                if let Some(base) = class_key_hir_name(class_ty, key) {
                    let name = match kind {
                        MethodDefinitionKind::Get => format!("__get_{base}"),
                        MethodDefinitionKind::Set => format!("__set_{base}"),
                        _ => base.to_string(),
                    };
                    public_names.insert(Atom::from(name));
                }
            }
            None => {
                if let Some(name) = key.static_name() {
                    public_names.insert(Atom::from(name.as_ref()));
                }
            }
        }
    }
    let mut members = HashMap::new();
    for element in &class.body.body {
        let (key, is_static, brand_is_field) = match element {
            oxc_ast::ast::ClassElement::PropertyDefinition(p) => (&p.key, p.r#static, true),
            oxc_ast::ast::ClassElement::MethodDefinition(md) => (&md.key, md.r#static, false),
            _ => continue,
        };
        let Some(private) = key.private_name() else {
            continue;
        };
        let private_name = private.as_str();
        let name = Atom::from(private_name);
        if let std::collections::hash_map::Entry::Vacant(slot) = members.entry(name) {
            let lowered = reserve_private_lowered_name(&mut public_names, class_ty, private_name);
            slot.insert(PrivateMember {
                lowered,
                is_static,
                brand_is_field,
            });
        }
    }
    members
}

fn literal_value_hir(value: &Expression<'_>, span: CoreSpan) -> Option<HirExpr> {
    Some(match value {
        Expression::NumericLiteral(n) => {
            crate::ops::number_literal_to_hir(n.raw.as_deref(), n.value, span)
        }
        Expression::BooleanLiteral(b) => HirExpr::Bool(b.value, span),
        Expression::StringLiteral(s) => HirExpr::String(Atom::from(s.value.as_str()), span),
        _ => return None,
    })
}

fn folded_numeric_literal(value: &Expression<'_>) -> Option<f64> {
    match value {
        Expression::ParenthesizedExpression(inner) => folded_numeric_literal(&inner.expression),
        Expression::NumericLiteral(n) => Some(n.value),
        Expression::UnaryExpression(u) => {
            let Expression::NumericLiteral(n) = &u.argument else {
                return None;
            };
            match u.operator {
                UnaryOperator::UnaryNegation => Some(-n.value),
                UnaryOperator::UnaryPlus => Some(n.value),
                UnaryOperator::BitwiseNot => Some(bitwise_not_literal(n.value)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn build_type_param_context(
    types: &mut TypeTable,
    next_id: &mut u32,
    params: Option<&oxc_ast::ast::TSTypeParameterDeclaration<'_>>,
) -> (Vec<GenericParamId>, TypeParamMap) {
    let mut ids = Vec::new();
    let mut map = TypeParamMap::new();
    let Some(params) = params else {
        return (ids, map);
    };
    for p in &params.params {
        let id = GenericParamId::from_raw(*next_id);
        *next_id = next_id.saturating_add(1);
        let type_id = types.intern(&Type::GenericParam { id });
        map.bind(p.name.name.as_str(), type_id);
        ids.push(id);
    }
    (ids, map)
}

fn banned_type_name(ty: &TSType<'_>) -> Option<&'static str> {
    match ty {
        TSType::TSAnyKeyword(_) => Some("any"),
        TSType::TSUnknownKeyword(_) => Some("unknown"),
        TSType::TSNeverKeyword(_) => Some("never"),
        TSType::TSTypeReference(r) => {
            if let TSTypeName::IdentifierReference(id) = &r.type_name
                && id.name.as_str() == "Object"
            {
                return Some("Object");
            }
            r.type_arguments
                .as_ref()
                .and_then(|args| args.params.iter().find_map(banned_type_name))
        }
        TSType::TSArrayType(element) => banned_type_name(&element.element_type),
        _ => None,
    }
}

fn is_generator_wrapper(name: &str, is_async: bool) -> bool {
    match name {
        "Generator" | "IterableIterator" | "Iterator" => !is_async,
        "AsyncGenerator" | "AsyncIterableIterator" | "AsyncIterator" => is_async,
        _ => false,
    }
}
fn is_const_initializer(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Unit(_)
            | HirExpr::Bool(_, _)
            | HirExpr::Int(_, _)
            | HirExpr::Float(_, _)
            | HirExpr::Null(_)
    )
}
#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{private_member_hir_name, reserve_private_lowered_name, static_field_global_name};
    use ts_aot_core::{Atom, TypeId};

    #[test]
    fn static_field_global_name_separates_underscore_segments() {
        let a_underscore = static_field_global_name("A_", "b", TypeId::from_raw(5));
        let underscore_b = static_field_global_name("A", "_b", TypeId::from_raw(5));
        assert_ne!(a_underscore.as_str(), underscore_b.as_str());
    }

    #[test]
    fn static_field_global_name_keeps_anonymous_class_shape() {
        let anonymous = static_field_global_name("", "k", TypeId::from_raw(5));
        assert_eq!(anonymous.as_str(), "__k_5");
    }

    #[test]
    fn a_private_lowered_name_reserves_its_accessor_names() {
        let class_ty = TypeId::from_raw(7);
        let mut public_names: HashSet<Atom> = HashSet::new();
        let base = private_member_hir_name(class_ty, "v");
        let getter = Atom::from(format!("__get_{}", base.as_str()));
        public_names.insert(getter.clone());
        let lowered = reserve_private_lowered_name(&mut public_names, class_ty, "v");
        assert_ne!(
            lowered, base,
            "a public method named `{getter}` must push the private lowering off that name"
        );
        let emitted_getter = Atom::from(format!("__get_{}", lowered.as_str()));
        assert_ne!(emitted_getter, getter);
        assert!(
            public_names.contains(&emitted_getter),
            "the chosen lowering must reserve its emitted accessor names"
        );
    }

    struct VisitorLocalInitCollector {
        inits: std::collections::HashMap<ts_aot_core::LocalId, ts_aot_ir_hir::HirExpr>,
        reassigned: HashSet<ts_aot_core::LocalId>,
        addresses: HashSet<usize>,
    }

    impl ts_aot_ir_hir::Visitor for VisitorLocalInitCollector {
        fn visit_expr(&mut self, expr: &ts_aot_ir_hir::HirExpr) {
            match expr {
                ts_aot_ir_hir::HirExpr::Assignment { target, .. }
                | ts_aot_ir_hir::HirExpr::CompoundUpdate { target, .. } => {
                    if let ts_aot_ir_hir::HirExpr::Local { id, .. } =
                        super::strip_assertions(target)
                    {
                        self.reassigned.insert(*id);
                    }
                }
                _ => {}
            }
            ts_aot_ir_hir::walk_expr(self, expr);
        }

        fn visit_stmt(&mut self, stmt: &ts_aot_ir_hir::HirStmt) {
            if let ts_aot_ir_hir::HirStmt::Let {
                id,
                init: Some(init),
                ..
            } = stmt
            {
                self.inits.insert(*id, init.clone());
                self.addresses.insert(std::ptr::from_ref(init) as usize);
            }
            ts_aot_ir_hir::walk_stmt(self, stmt);
        }
    }

    fn outer_function<'a>(
        output: &'a crate::FrontendOutput,
        name: &str,
    ) -> &'a ts_aot_ir_hir::HirFunction {
        output
            .program
            .declarations
            .iter()
            .find_map(|decl| match decl {
                ts_aot_ir_hir::HirDecl::Function(function) if function.name.as_str() == name => {
                    Some(function)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{name}` must lower to a function declaration"))
    }

    fn assert_collector_matches_reference(
        collector: &super::LocalInitCollector<'_>,
        reference: &VisitorLocalInitCollector,
    ) {
        assert!(
            !reference.inits.is_empty(),
            "the fixture must declare locals"
        );
        assert_eq!(collector.inits.len(), reference.inits.len());
        for (id, expected) in &reference.inits {
            let stored = collector
                .inits
                .get(id)
                .copied()
                .unwrap_or_else(|| panic!("local {id:?} must be collected"));
            assert_eq!(stored, expected, "the collected initializer must match");
            assert!(
                reference
                    .addresses
                    .contains(&(std::ptr::from_ref(stored) as usize)),
                "the collected initializer must be the original HIR node, not a copy"
            );
        }
    }

    #[test]
    fn local_init_collector_keeps_references_into_the_original_hir() {
        let source = "function outer(): i32 {
  let nested = (() => { let inner = 1; return inner; })();
  let arrow = () => nested;
  let expression = function () { return arrow; };
  let object = { run: () => expression };
  let array = [nested, object.run];
  let choice = true ? array : [arrow];
  let sequenced = (nested, arrow);
  let unary = -nested;
  let binary = nested + 1;
  let indexed = array[0];
  let templated = `value ${nested}`;
  for (const item of array) { let iterated = item; }
  for (const key in object) { let keyed = key; }
  while (nested > 0) { let looped = 1; break; }
  do { let repeated = 1; } while (false);
  switch (nested) { case 1: { let cased = 1; break; } default: { let defaulted = 2; } }
  try { let tried = 1; } catch (error) { let caught = 2; } finally { let finalized = 3; }
  if (nested > 0) { throw nested; }
  nested = 2;
  nested += 1;
  return choice[0] + sequenced[0] + unary + binary + indexed + templated.length + array.length;
}
";
        let output = crate::FrontendPass::new().run("test.ts", source);
        let function = outer_function(&output, "outer");

        let mut reference = VisitorLocalInitCollector {
            inits: std::collections::HashMap::new(),
            reassigned: HashSet::new(),
            addresses: HashSet::new(),
        };
        for stmt in &function.body {
            ts_aot_ir_hir::Visitor::visit_stmt(&mut reference, stmt);
        }

        let mut collector = super::LocalInitCollector::new();
        collector.block(&function.body);

        assert_collector_matches_reference(&collector, &reference);
        assert!(
            reference.inits.len() >= 20,
            "the fixture must cover the walker's statement and expression arms"
        );
        assert_eq!(collector.reassigned, reference.reassigned);
        assert!(
            !collector.reassigned.is_empty(),
            "the fixture must reassign a local"
        );
    }

    #[test]
    fn local_init_collector_keeps_references_from_an_initializer_expression() {
        let source = "function outer(): i32 {
  let field = (() => { let held = 2; let nested = (() => { let deep = 3; return deep; })(); return held + nested; })();
  return field;
}
";
        let output = crate::FrontendPass::new().run("test.ts", source);
        let function = outer_function(&output, "outer");
        let init = function
            .body
            .iter()
            .find_map(|stmt| match stmt {
                ts_aot_ir_hir::HirStmt::Let {
                    init: Some(init), ..
                } => Some(init),
                _ => None,
            })
            .expect("the fixture must declare a local with an initializer");

        let mut reference = VisitorLocalInitCollector {
            inits: std::collections::HashMap::new(),
            reassigned: HashSet::new(),
            addresses: HashSet::new(),
        };
        ts_aot_ir_hir::Visitor::visit_expr(&mut reference, init);

        let mut collector = super::LocalInitCollector::new();
        collector.expr(init);

        assert_collector_matches_reference(&collector, &reference);
        assert_eq!(collector.inits.len(), 3);
    }

    #[test]
    fn local_init_collector_keeps_references_from_a_class_field_initializer() {
        let source = "class Holder {
  field: number = (() => { let held = 1; let nested = (() => { let deep = 2; return deep; })(); return held + nested; })();
}
";
        let output = crate::FrontendPass::new().run("test.ts", source);
        let init = output
            .program
            .class_field_inits
            .values()
            .flatten()
            .find_map(|(name, value)| (name.as_str() == "field").then_some(value))
            .expect("the class field initializer must be lowered");

        let mut reference = VisitorLocalInitCollector {
            inits: std::collections::HashMap::new(),
            reassigned: HashSet::new(),
            addresses: HashSet::new(),
        };
        ts_aot_ir_hir::Visitor::visit_expr(&mut reference, init);

        let mut collector = super::LocalInitCollector::new();
        collector.expr(init);

        assert_collector_matches_reference(&collector, &reference);
        assert_eq!(collector.inits.len(), 3);
    }

    #[test]
    fn a_private_lowered_name_reserves_an_ordinary_method_name() {
        let class_ty = TypeId::from_raw(7);
        let mut public_names: HashSet<Atom> = HashSet::new();
        let base = private_member_hir_name(class_ty, "v");
        public_names.insert(base.clone());
        let lowered = reserve_private_lowered_name(&mut public_names, class_ty, "v");
        assert_ne!(lowered, base);
    }
}
