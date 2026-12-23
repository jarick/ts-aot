use std::collections::HashMap;
use std::collections::HashSet;

use oxc_ast::ast::{
    Declaration, Expression, Function, ModuleDeclaration, Program, Statement, TSModuleDeclaration,
    TSModuleDeclarationBody, TSModuleDeclarationName, VariableDeclarator,
};
use oxc_span::GetSpan;
use ts_aot_core::{Atom, Type, TypeId};
use ts_aot_ir_hir::{HirClass, HirDecl, HirExpr, HirField};

use crate::skeleton::{NamespaceBinding, SkeletonBuilder, SkeletonEnv, TlaMainItem};
use crate::util::binding_pattern_name;

pub(crate) const UNSUPPORTED_NAMESPACE_CODE: &str = "E0300";
pub(crate) const NAMESPACE_PATH_SEPARATOR: &str = "::";

fn namespace_name<'a>(ns: &'a TSModuleDeclaration<'_>) -> Option<&'a str> {
    match &ns.id {
        TSModuleDeclarationName::Identifier(id) => Some(id.name.as_str()),
        TSModuleDeclarationName::StringLiteral(_) => None,
    }
}

fn exported_declaration<'a, 'b>(stmt: &'b Statement<'a>) -> Option<(&'b Declaration<'a>, bool)> {
    if let Some(decl) = stmt.as_declaration() {
        return Some((decl, false));
    }
    if let Some(ModuleDeclaration::ExportNamedDeclaration(export)) = stmt.as_module_declaration()
        && let Some(decl) = export.declaration.as_ref()
    {
        return Some((decl, true));
    }
    None
}

fn declared_value_names(decl: &Declaration<'_>, out: &mut Vec<String>) {
    match decl {
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = f.id.as_ref() {
                out.push(id.name.as_str().to_owned());
            }
        }
        Declaration::ClassDeclaration(c) => {
            if let Some(id) = c.id.as_ref() {
                out.push(id.name.as_str().to_owned());
            }
        }
        Declaration::TSEnumDeclaration(e) => out.push(e.id.name.as_str().to_owned()),
        Declaration::TSModuleDeclaration(ns) => {
            if let Some(name) = namespace_name(ns) {
                out.push(name.to_owned());
            }
        }
        Declaration::VariableDeclaration(v) => {
            for declarator in &v.declarations {
                if let Some(name) = binding_pattern_name(&declarator.id) {
                    out.push(name.to_string());
                }
            }
        }
        Declaration::TSTypeAliasDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSGlobalDeclaration(_)
        | Declaration::TSImportEqualsDeclaration(_) => {}
    }
}

fn block_declaration_counts(stmts: &[Statement<'_>]) -> ScopeDeclarations {
    let mut names: Vec<String> = Vec::new();
    let mut namespaces: Vec<String> = Vec::new();
    for stmt in stmts {
        let Some((decl, _)) = exported_declaration(stmt) else {
            continue;
        };
        if let Declaration::TSModuleDeclaration(ns) = decl
            && !ns.declare
            && let Some(name) = namespace_name(ns)
        {
            namespaces.push(name.to_owned());
        }
        declared_value_names(decl, &mut names);
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for name in names {
        *counts.entry(name).or_insert(0) += 1;
    }
    ScopeDeclarations {
        counts,
        namespaces: namespaces.into_iter().collect(),
    }
}

struct ScopeDeclarations {
    counts: HashMap<String, usize>,
    namespaces: std::collections::HashSet<String>,
}

fn qualified(stack: &[String], leaf: &str) -> String {
    let mut out = String::new();
    for (index, part) in stack.iter().enumerate() {
        if index > 0 {
            out.push_str(NAMESPACE_PATH_SEPARATOR);
        }
        out.push_str(part);
    }
    if !out.is_empty() {
        out.push_str(NAMESPACE_PATH_SEPARATOR);
    }
    out.push_str(leaf);
    out
}

impl SkeletonBuilder {
    pub(crate) fn pre_register_namespaces(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        program: &Program<'_>,
    ) {
        Self::report_scope_merging(senv, &program.body);
        let mut stack: Vec<String> = Vec::new();
        self.pre_resolve_namespace_aliases(senv, &program.body, &mut stack);
        let mut stack: Vec<String> = Vec::new();
        self.register_namespace_scope(senv, &program.body, &mut stack);
    }

    fn pre_resolve_namespace_aliases(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        stmts: &[Statement<'_>],
        stack: &mut Vec<String>,
    ) {
        for stmt in stmts {
            let Some((Declaration::TSModuleDeclaration(ns), _)) = exported_declaration(stmt) else {
                continue;
            };
            self.pre_resolve_namespace_declaration_aliases(senv, ns, stack);
        }
    }

    fn pre_resolve_namespace_declaration_aliases(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        ns: &TSModuleDeclaration<'_>,
        stack: &mut Vec<String>,
    ) {
        if ns.declare {
            return;
        }
        let Some(name) = namespace_name(ns) else {
            return;
        };
        stack.push(name.to_owned());
        match &ns.body {
            Some(TSModuleDeclarationBody::TSModuleBlock(block)) => {
                self.pre_resolve_namespace_aliases(senv, &block.body, stack);
                self.pre_resolve_namespace_scope_aliases(senv, &block.body, stack);
            }
            Some(TSModuleDeclarationBody::TSModuleDeclaration(inner)) => {
                self.pre_resolve_namespace_declaration_aliases(senv, inner, stack);
            }
            None => {}
        }
        stack.pop();
    }

    fn pre_resolve_namespace_scope_aliases(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        stmts: &[Statement<'_>],
        stack: &[String],
    ) {
        let entries = Self::namespace_alias_entries(stmts);
        if entries.is_empty() {
            return;
        }
        let mut saved: Vec<(String, Option<TypeId>)> = Vec::new();
        let mut saved_classes: Vec<(String, Option<TypeId>)> = Vec::new();
        self.install_namespace_scope_class_types(senv, stmts, stack, &mut saved_classes);
        let mut visiting: HashSet<String> = HashSet::new();
        for (name, _) in &entries {
            self.resolve_namespace_alias(senv, name, &entries, stack, &mut visiting, &mut saved);
        }
        self.restore_namespace_type_aliases(saved);
        self.restore_namespace_class_aliases(saved_classes);
    }

    fn namespace_alias_entries<'a>(
        stmts: &'a [Statement<'a>],
    ) -> Vec<(String, &'a oxc_ast::ast::TSType<'a>)> {
        let mut entries = Vec::new();
        for stmt in stmts {
            let Some((decl, _)) = exported_declaration(stmt) else {
                continue;
            };
            if let Declaration::TSTypeAliasDeclaration(a) = decl {
                entries.push((a.id.name.as_str().to_owned(), &a.type_annotation));
            }
        }
        entries
    }

    fn install_namespace_scope_class_types(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        stmts: &[Statement<'_>],
        stack: &[String],
        saved: &mut Vec<(String, Option<TypeId>)>,
    ) {
        for stmt in stmts {
            let Some((decl, _)) = exported_declaration(stmt) else {
                continue;
            };
            let name = match decl {
                Declaration::ClassDeclaration(c) => c.id.as_ref().map(|id| id.name.as_str()),
                Declaration::TSInterfaceDeclaration(i) => Some(i.id.name.as_str()),
                _ => None,
            };
            let Some(name) = name else {
                continue;
            };
            let ty = self.namespace_class_type(senv, &qualified(stack, name));
            saved.push((
                name.to_owned(),
                self.class_types.insert(name.to_owned(), ty),
            ));
        }
    }

    fn resolve_namespace_alias(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        name: &str,
        entries: &[(String, &oxc_ast::ast::TSType<'_>)],
        stack: &[String],
        visiting: &mut HashSet<String>,
        saved: &mut Vec<(String, Option<TypeId>)>,
    ) {
        let qualified_name = qualified(stack, name);
        if self.namespace_aliases.contains_key(&qualified_name) {
            return;
        }
        if !visiting.insert(qualified_name.clone()) {
            let id = senv.types.intern(&Type::Error);
            if let Some((_, rhs)) = entries.iter().find(|(entry, _)| entry.as_str() == name) {
                SkeletonBuilder::report_alias_cycle_span(
                    senv,
                    name,
                    crate::util::core_span_from_oxc(rhs.span()),
                );
            }
            self.namespace_aliases.insert(qualified_name.clone(), id);
            self.resolved_aliases.insert(qualified_name, id);
            if !saved.iter().any(|(entry, _)| entry.as_str() == name) {
                saved.push((
                    name.to_owned(),
                    self.resolved_aliases.insert(name.to_owned(), id),
                ));
            }
            return;
        }
        let Some((_, rhs)) = entries
            .iter()
            .find(|(entry, _)| entry.as_str() == name)
            .map(|(entry, rhs)| (entry.clone(), *rhs))
        else {
            visiting.remove(&qualified_name);
            return;
        };
        let mut dependencies: Vec<String> = Vec::new();
        Self::collect_type_reference_names(rhs, &mut dependencies);
        for dependency in dependencies {
            if entries
                .iter()
                .any(|(entry, _)| entry.as_str() == dependency)
            {
                self.resolve_namespace_alias(senv, &dependency, entries, stack, visiting, saved);
            }
        }
        let target = self.resolve_ts_type_silently(senv, Some(rhs));
        visiting.remove(&qualified_name);
        self.namespace_aliases
            .insert(qualified_name.clone(), target);
        self.resolved_aliases.insert(qualified_name, target);
        if !saved.iter().any(|(entry, _)| entry.as_str() == name) {
            saved.push((
                name.to_owned(),
                self.resolved_aliases.insert(name.to_owned(), target),
            ));
        }
    }

    fn collect_type_reference_names(ty: &oxc_ast::ast::TSType<'_>, out: &mut Vec<String>) {
        match ty {
            oxc_ast::ast::TSType::TSTypeReference(r) => {
                if let oxc_ast::ast::TSTypeName::IdentifierReference(id) = &r.type_name {
                    out.push(id.name.as_str().to_owned());
                }
                if let Some(type_args) = &r.type_arguments {
                    for arg in &type_args.params {
                        Self::collect_type_reference_names(arg, out);
                    }
                }
            }
            oxc_ast::ast::TSType::TSUnionType(u) => {
                for variant in &u.types {
                    Self::collect_type_reference_names(variant, out);
                }
            }
            oxc_ast::ast::TSType::TSIntersectionType(i) => {
                for part in &i.types {
                    Self::collect_type_reference_names(part, out);
                }
            }
            oxc_ast::ast::TSType::TSTupleType(t) => {
                for element in &t.element_types {
                    if let Some(ty) = element.as_ts_type() {
                        Self::collect_type_reference_names(ty, out);
                    }
                }
            }
            oxc_ast::ast::TSType::TSArrayType(a) => {
                Self::collect_type_reference_names(&a.element_type, out);
            }
            oxc_ast::ast::TSType::TSFunctionType(f) => {
                for p in &f.params.items {
                    if let Some(ann) = p.type_annotation.as_deref() {
                        Self::collect_type_reference_names(&ann.type_annotation, out);
                    }
                }
                if let Some(rest) = &f.params.rest
                    && let Some(ann) = rest.type_annotation.as_deref()
                {
                    Self::collect_type_reference_names(&ann.type_annotation, out);
                }
                Self::collect_type_reference_names(&f.return_type.type_annotation, out);
            }
            _ => {}
        }
    }

    fn install_namespace_type_aliases(&mut self, path: &str) -> Vec<(String, Option<TypeId>)> {
        let prefix = format!("{path}{NAMESPACE_PATH_SEPARATOR}");
        let entries: Vec<(String, TypeId)> = self
            .namespace_aliases
            .iter()
            .filter_map(|(qualified_name, ty)| {
                let leaf = qualified_name.strip_prefix(&prefix)?;
                (!leaf.contains(NAMESPACE_PATH_SEPARATOR)).then(|| (leaf.to_owned(), *ty))
            })
            .collect();
        let mut saved: Vec<(String, Option<TypeId>)> = Vec::with_capacity(entries.len());
        for (name, ty) in entries {
            saved.push((name.clone(), self.resolved_aliases.insert(name, ty)));
        }
        saved
    }

    fn restore_namespace_type_aliases(&mut self, saved: Vec<(String, Option<TypeId>)>) {
        for (name, previous) in saved {
            match previous {
                Some(ty) => {
                    self.resolved_aliases.insert(name, ty);
                }
                None => {
                    self.resolved_aliases.remove(&name);
                }
            }
        }
    }

    fn register_namespace_scope(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        stmts: &[Statement<'_>],
        stack: &mut Vec<String>,
    ) {
        for stmt in stmts {
            let Some((Declaration::TSModuleDeclaration(ns), _)) = exported_declaration(stmt) else {
                continue;
            };
            if ns.declare {
                continue;
            }
            let Some(name) = namespace_name(ns) else {
                continue;
            };
            stack.push(name.to_owned());
            let members = self.collect_namespace_signatures(senv, ns, stack);
            self.namespace_scopes
                .insert(stack.join(NAMESPACE_PATH_SEPARATOR), members);
            stack.pop();
        }
    }

    fn collect_namespace_signatures(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        ns: &TSModuleDeclaration<'_>,
        stack: &mut Vec<String>,
    ) -> HashMap<String, NamespaceBinding> {
        let mut members: HashMap<String, NamespaceBinding> = HashMap::new();
        match &ns.body {
            None => {}
            Some(TSModuleDeclarationBody::TSModuleDeclaration(inner)) => {
                self.register_nested_namespace(senv, inner, stack);
            }
            Some(TSModuleDeclarationBody::TSModuleBlock(block)) => {
                let saved_aliases =
                    self.install_namespace_type_aliases(&stack.join(NAMESPACE_PATH_SEPARATOR));
                for stmt in &block.body {
                    if let Some((Declaration::TSModuleDeclaration(inner), _)) =
                        exported_declaration(stmt)
                    {
                        if !inner.declare {
                            self.register_nested_namespace(senv, inner, stack);
                        }
                        continue;
                    }
                    let Some((decl, exported)) = exported_declaration(stmt) else {
                        continue;
                    };
                    self.register_namespace_member_signature(
                        senv,
                        decl,
                        exported,
                        stack,
                        &mut members,
                    );
                }
                self.restore_namespace_type_aliases(saved_aliases);
            }
        }
        members
    }

    fn register_nested_namespace(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        inner: &TSModuleDeclaration<'_>,
        stack: &mut Vec<String>,
    ) {
        let Some(name) = namespace_name(inner) else {
            return;
        };
        stack.push(name.to_owned());
        let members = self.collect_namespace_signatures(senv, inner, stack);
        self.namespace_scopes
            .insert(stack.join(NAMESPACE_PATH_SEPARATOR), members);
        stack.pop();
    }

    fn register_namespace_member_signature(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        decl: &Declaration<'_>,
        exported: bool,
        stack: &mut Vec<String>,
        members: &mut HashMap<String, NamespaceBinding>,
    ) {
        match decl {
            Declaration::FunctionDeclaration(f) => {
                let Some(id) = f.id.as_ref() else {
                    return;
                };
                let name = id.name.as_str().to_owned();
                let ty = self.namespace_function_type(senv, f, stack);
                members.insert(
                    name.clone(),
                    NamespaceBinding {
                        global: Atom::from(qualified(stack, &name).as_str()),
                        ty,
                        class_ty: None,
                        exported,
                    },
                );
            }
            Declaration::ClassDeclaration(c) => {
                let Some(id) = c.id.as_ref() else {
                    return;
                };
                let name = id.name.as_str().to_owned();
                let class_ty = self.namespace_class_type(senv, &qualified(stack, &name));
                members.insert(
                    name,
                    NamespaceBinding {
                        global: Atom::from(qualified(stack, id.name.as_str()).as_str()),
                        ty: class_ty,
                        class_ty: Some(class_ty),
                        exported,
                    },
                );
            }
            Declaration::VariableDeclaration(v) => {
                for declarator in &v.declarations {
                    let Some(ident) = binding_pattern_name(&declarator.id) else {
                        continue;
                    };
                    let name = ident.to_string();
                    let ty = self.namespace_variable_type(senv, declarator);
                    members.insert(
                        name.clone(),
                        NamespaceBinding {
                            global: Atom::from(qualified(stack, &name).as_str()),
                            ty,
                            class_ty: None,
                            exported,
                        },
                    );
                }
            }
            Declaration::TSEnumDeclaration(e) => {
                let name = e.id.name.as_str().to_owned();
                let ty = senv.error_ty();
                members.insert(
                    name.clone(),
                    NamespaceBinding {
                        global: Atom::from(qualified(stack, &name).as_str()),
                        ty,
                        class_ty: None,
                        exported,
                    },
                );
            }
            Declaration::TSInterfaceDeclaration(i) => {
                if !Self::namespace_interface_supported(i) {
                    senv.report_unsupported(
                        UNSUPPORTED_NAMESPACE_CODE,
                        "an `interface` inside a namespace is lowered to the struct its own \
                         property signatures describe, because this AOT target has no structural \
                         typing; this declaration extends another interface, or declares a \
                         method, call, construct or index signature, a computed or missing \
                         property name, a missing property type, or an optional property, none \
                         of which the target can lower",
                        i.span,
                    );
                    return;
                }
                let name = i.id.name.as_str().to_owned();
                let class_ty = self.namespace_class_type(senv, &qualified(stack, &name));
                members.insert(
                    name,
                    NamespaceBinding {
                        global: Atom::from(qualified(stack, i.id.name.as_str()).as_str()),
                        ty: class_ty,
                        class_ty: Some(class_ty),
                        exported,
                    },
                );
            }
            Declaration::TSTypeAliasDeclaration(_)
            | Declaration::TSModuleDeclaration(_)
            | Declaration::TSGlobalDeclaration(_)
            | Declaration::TSImportEqualsDeclaration(_) => {}
        }
    }

    fn namespace_interface_supported(i: &oxc_ast::ast::TSInterfaceDeclaration<'_>) -> bool {
        i.extends.is_empty()
            && i.body.body.iter().all(|member| {
                matches!(
                    member,
                    oxc_ast::ast::TSSignature::TSPropertySignature(property)
                        if !property.optional
                            && property.type_annotation.is_some()
                            && matches!(
                                property.key,
                                oxc_ast::ast::PropertyKey::StaticIdentifier(_)
                            )
                )
            })
    }

    fn build_namespace_interface_class(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        i: &oxc_ast::ast::TSInterfaceDeclaration<'_>,
    ) -> Option<HirClass> {
        if !Self::namespace_interface_supported(i) {
            return None;
        }
        let name = i.id.name.as_str().to_owned();
        let ty = self.class_types.get(&name).copied()?;
        let mut fields: Vec<HirField> = Vec::new();
        for member in &i.body.body {
            let oxc_ast::ast::TSSignature::TSPropertySignature(property) = member else {
                return None;
            };
            let field_name = property.key.static_name()?;
            let annotation = property.type_annotation.as_deref()?;
            let field_ty = self.resolve_ts_type_from_annotation(senv, Some(annotation));
            fields.push(HirField {
                name: Atom::from(field_name.as_ref()),
                ty: field_ty,
                declare: false,
                inferred: false,
            });
        }
        senv.program.class_fields.insert(ty, fields.clone());
        Some(HirClass {
            name: Atom::from(name.as_str()),
            ty,
            pre_pass_ty: None,
            fields,
            methods: Vec::new(),
            extends: None,
            type_params: Vec::new(),
        })
    }

    fn namespace_class_type(&mut self, senv: &mut SkeletonEnv<'_>, qualified_name: &str) -> TypeId {
        if let Some(ty) = self.class_types.get(qualified_name) {
            return *ty;
        }
        let struct_id = ts_aot_core::StructId::from_raw(self.next_class_struct_id);
        self.next_class_struct_id = self.next_class_struct_id.saturating_add(1);
        let ty = senv.types.intern(&Type::Struct { id: struct_id });
        self.class_types.insert(qualified_name.to_owned(), ty);
        ty
    }

    fn install_namespace_class_aliases(&mut self, path: &str) -> Vec<(String, Option<TypeId>)> {
        let aliases: Vec<(String, TypeId)> = match self.namespace_scopes.get(path) {
            Some(members) => members
                .iter()
                .filter_map(|(name, binding)| {
                    binding.class_ty.map(|class_ty| (name.clone(), class_ty))
                })
                .collect(),
            None => Vec::new(),
        };
        let mut saved: Vec<(String, Option<TypeId>)> = Vec::with_capacity(aliases.len());
        for (name, class_ty) in aliases {
            saved.push((name.clone(), self.class_types.insert(name, class_ty)));
        }
        saved
    }

    fn restore_namespace_class_aliases(&mut self, saved: Vec<(String, Option<TypeId>)>) {
        for (name, previous) in saved {
            match previous {
                Some(ty) => {
                    self.class_types.insert(name, ty);
                }
                None => {
                    self.class_types.remove(&name);
                }
            }
        }
    }

    fn namespace_function_type(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        f: &Function<'_>,
        stack: &mut Vec<String>,
    ) -> TypeId {
        if f.r#async || f.generator {
            return senv.error_ty();
        }
        let (params, optional, variadic) = self.namespace_param_types(senv, f);
        let ret = match f.return_type.as_deref() {
            Some(annotation) => self.resolve_ts_type_from_annotation(senv, Some(annotation)),
            None => senv.error_ty(),
        };
        let _ = stack;
        senv.types.intern(&Type::Fn {
            params,
            optional,
            ret,
            err: None,
            variadic,
        })
    }

    fn namespace_param_types(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        f: &Function<'_>,
    ) -> (Vec<TypeId>, Vec<bool>, bool) {
        let mut params = Vec::with_capacity(f.params.items.len() + 1);
        let mut optional = Vec::with_capacity(f.params.items.len() + 1);
        for item in &f.params.items {
            let ty = match item.type_annotation.as_deref() {
                Some(annotation) => self.resolve_ts_type_from_annotation(senv, Some(annotation)),
                None => senv.error_ty(),
            };
            params.push(ty);
            optional.push(item.optional);
        }
        let mut variadic = false;
        if let Some(rest) = &f.params.rest {
            let annotation = rest.type_annotation.as_ref().map(|a| &a.type_annotation);
            let ty = self.namespace_rest_element_type(senv, annotation);
            params.push(ty);
            optional.push(false);
            variadic = true;
        }
        (params, optional, variadic)
    }

    fn namespace_rest_element_type(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        annotation: Option<&oxc_ast::ast::TSType<'_>>,
    ) -> TypeId {
        match annotation {
            Some(oxc_ast::ast::TSType::TSArrayType(array)) => {
                self.resolve_ts_type_with_params(senv, Some(&array.element_type), None)
            }
            _ => senv.error_ty(),
        }
    }

    fn namespace_variable_type(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        declarator: &VariableDeclarator<'_>,
    ) -> TypeId {
        if declarator.type_annotation.is_some() {
            return self
                .resolve_ts_type_from_annotation(senv, declarator.type_annotation.as_deref());
        }
        let Some(init) = declarator.init.as_ref() else {
            return senv.error_ty();
        };
        match init {
            Expression::NumericLiteral(n) => senv.types.intern(&if n.value.fract() == 0.0 {
                Type::I64
            } else {
                Type::F64
            }),
            Expression::BooleanLiteral(_) => senv.types.intern(&Type::Bool),
            Expression::StringLiteral(_) => senv.types.intern(&Type::String),
            _ => senv.error_ty(),
        }
    }
}

impl SkeletonBuilder {
    pub(crate) fn build_namespace_declaration(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        ns: &TSModuleDeclaration<'_>,
    ) -> Option<HirDecl> {
        if ns.declare {
            senv.report_unsupported(
                UNSUPPORTED_NAMESPACE_CODE,
                "a `declare namespace` is type-only: it emits no runtime object, so this AOT \
                 target has nothing to lower; write the namespace without `declare` and give its \
                 members bodies, or remove the declaration",
                ns.span,
            );
            return None;
        }
        let Some(name) = namespace_name(ns) else {
            senv.report_unsupported(
                UNSUPPORTED_NAMESPACE_CODE,
                "an ambient module declaration (`module \"...\"`) is not supported; only a \
                 namespace declaration with an identifier name is lowered",
                ns.span,
            );
            return None;
        };
        let name = name.to_owned();
        let Some(body) = &ns.body else {
            senv.report_unsupported(
                UNSUPPORTED_NAMESPACE_CODE,
                "a namespace declaration without a body emits no runtime object, so this AOT \
                 target cannot lower it; give the namespace a `{ ... }` body",
                ns.span,
            );
            return None;
        };
        let start = senv.program.declarations.len();
        let path = qualified(self.namespace_stack.as_slice(), &name);
        let saved_aliases = self.install_namespace_class_aliases(&path);
        let saved_type_aliases = self.install_namespace_type_aliases(&path);
        self.namespace_stack.push(name.clone());
        match body {
            TSModuleDeclarationBody::TSModuleBlock(block) => {
                Self::report_scope_merging(senv, &block.body);
                for stmt in &block.body {
                    self.walk_namespace_statement(senv, stmt);
                }
            }
            TSModuleDeclarationBody::TSModuleDeclaration(inner) => {
                if let Some(decl) = self.build_namespace_declaration(senv, inner) {
                    senv.program.declarations.push(decl);
                }
            }
        }
        self.namespace_stack.pop();
        self.restore_namespace_type_aliases(saved_type_aliases);
        self.restore_namespace_class_aliases(saved_aliases);
        let members = senv.program.declarations.split_off(start);
        Some(HirDecl::Namespace {
            name: Atom::from(name.as_str()),
            members,
        })
    }

    fn report_scope_merging(senv: &mut SkeletonEnv<'_>, stmts: &[Statement<'_>]) {
        let declarations = block_declaration_counts(stmts);
        let mut collisions: Vec<String> = declarations
            .counts
            .iter()
            .filter(|(name, count)| **count > 1 && declarations.namespaces.contains(*name))
            .map(|(name, _)| name.clone())
            .collect();
        collisions.sort();
        for declared in collisions {
            senv.report_unsupported(
                UNSUPPORTED_NAMESPACE_CODE,
                format!(
                    "declaration merging involving a namespace is not supported: `{declared}` is \
                     declared more than once in this scope, and this AOT target lowers one \
                     declaration per name; rename one of the declarations"
                )
                .as_str(),
                oxc_span::Span::default(),
            );
        }
    }

    fn walk_namespace_statement(&mut self, senv: &mut SkeletonEnv<'_>, stmt: &Statement<'_>) {
        if let Some(ModuleDeclaration::ExportNamedDeclaration(export)) =
            stmt.as_module_declaration()
        {
            if export.source.is_some() {
                senv.report_unsupported(
                    UNSUPPORTED_NAMESPACE_CODE,
                    "a re-export inside a namespace is not supported in this AOT target",
                    export.span,
                );
                return;
            }
            if let Some(decl) = export.declaration.as_ref() {
                self.walk_namespace_member(senv, decl, true);
                return;
            }
            if !export.specifiers.is_empty() {
                senv.report_unsupported(
                    UNSUPPORTED_NAMESPACE_CODE,
                    "an `export { ... }` list inside a namespace is not supported in this AOT \
                     target; mark each declaration with `export` instead",
                    export.span,
                );
            }
            return;
        }
        if let Some(decl) = stmt.as_declaration() {
            if let Declaration::TSModuleDeclaration(ns) = decl {
                if let Some(built) = self.build_namespace_declaration(senv, ns) {
                    senv.program.declarations.push(built);
                }
                return;
            }
            self.walk_namespace_member(senv, decl, false);
            return;
        }
        if matches!(stmt, Statement::EmptyStatement(_)) {
            return;
        }
        senv.report_unsupported(
            UNSUPPORTED_NAMESPACE_CODE,
            "a statement inside a namespace body is not supported in this AOT target; a namespace \
             body may hold declarations only (functions, variables, classes, interfaces, type \
             aliases and nested namespaces)",
            stmt.span(),
        );
    }

    fn walk_namespace_member(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        decl: &Declaration<'_>,
        exported: bool,
    ) {
        match decl {
            Declaration::FunctionDeclaration(f) => {
                if f.id.is_none() {
                    senv.report_unsupported(
                        UNSUPPORTED_NAMESPACE_CODE,
                        "a function declaration inside a namespace must have a name",
                        decl.span(),
                    );
                    return;
                }
                let hir_fn = self.build_function(senv, f, exported);
                senv.program.declarations.push(HirDecl::Function(hir_fn));
            }
            Declaration::ClassDeclaration(c) => {
                let hir_class = self.build_class(senv, c, true, true, None);
                let mut scratch = crate::scope::BodyScope::new(0);
                self.walk_local_class_field_inits(senv, c, hir_class.ty, &mut scratch);
                senv.program.declarations.push(HirDecl::Class(hir_class));
            }
            Declaration::TSTypeAliasDeclaration(a) => self.handle_type_alias(senv, a),
            Declaration::TSEnumDeclaration(e) => senv.handle_enum(e),
            Declaration::TSInterfaceDeclaration(i) => {
                if let Some(hir_class) = self.build_namespace_interface_class(senv, i) {
                    senv.program.declarations.push(HirDecl::Class(hir_class));
                }
            }
            Declaration::VariableDeclaration(v) => self.handle_namespace_variables(senv, v),
            Declaration::TSModuleDeclaration(ns) => {
                if let Some(built) = self.build_namespace_declaration(senv, ns) {
                    senv.program.declarations.push(built);
                }
            }
            Declaration::TSGlobalDeclaration(_) | Declaration::TSImportEqualsDeclaration(_) => {
                senv.report_unsupported(
                    UNSUPPORTED_NAMESPACE_CODE,
                    "this declaration form is not supported inside a namespace in this AOT target",
                    decl.span(),
                );
            }
        }
    }

    fn handle_namespace_variables(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        v: &oxc_ast::ast::VariableDeclaration<'_>,
    ) {
        for declarator in &v.declarations {
            let Some(ident) = binding_pattern_name(&declarator.id) else {
                senv.report_unsupported(
                    UNSUPPORTED_NAMESPACE_CODE,
                    "a destructuring declaration inside a namespace is not supported in this AOT \
                     target; declare each name separately",
                    v.span,
                );
                continue;
            };
            let name = Atom::from(ident.as_str());
            let inferred = declarator.type_annotation.is_none();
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
                && let Some(inferred) = Self::namespace_inferred_variable_type(senv, init.as_ref())
            {
                ty = inferred;
            }
            let constant = init.as_ref().is_some_and(is_namespace_const_initializer);
            let scope_key = self.namespace_stack.join(NAMESPACE_PATH_SEPARATOR);
            if let Some(scope) = self.namespace_scopes.get_mut(&scope_key)
                && let Some(binding) = scope.get_mut(name.as_str())
            {
                binding.ty = ty;
            }
            if init.is_some() && !constant {
                self.route_namespace_variable_through_tla(senv, &name, ty, v.span, init, inferred);
                continue;
            }
            senv.program.declarations.push(HirDecl::Global {
                name,
                ty,
                init,
                inferred,
            });
        }
    }

    fn namespace_inferred_variable_type(
        senv: &mut SkeletonEnv<'_>,
        init: Option<&HirExpr>,
    ) -> Option<TypeId> {
        let init = init?;
        crate::skeleton::recover_init_ty(senv.program, senv.types, init)
    }

    fn route_namespace_variable_through_tla(
        &mut self,
        senv: &mut SkeletonEnv<'_>,
        name: &Atom,
        ty: TypeId,
        span: oxc_span::Span,
        init: Option<HirExpr>,
        inferred: bool,
    ) {
        if !self.module {
            senv.report_unsupported(
                UNSUPPORTED_NAMESPACE_CODE,
                format!(
                    "the initializer of `{name}` is not a compile-time constant, and a namespace \
                     body is evaluated where it is declared rather than in `__tla_main`; wrap the \
                     source as a module (rename it to .mts or pass --module), or use a literal \
                     initializer"
                )
                .as_str(),
                span,
            );
            return;
        }
        let Some(init) = init else {
            senv.program.declarations.push(HirDecl::Global {
                name: name.clone(),
                ty,
                init: None,
                inferred,
            });
            return;
        };
        let qualified_name =
            Atom::from(qualified(self.namespace_stack.as_slice(), name.as_str()).as_str());
        senv.program.declarations.push(HirDecl::Global {
            name: name.clone(),
            ty,
            init: None,
            inferred,
        });
        let span = crate::util::core_span_from_oxc(span);
        self.tla_main_body
            .push(TlaMainItem::Expr(HirExpr::Assignment {
                target: Box::new(HirExpr::Global {
                    name: qualified_name,
                    ty,
                    span,
                }),
                value: Box::new(init),
                ty,
                span,
            }));
    }
}

fn is_namespace_const_initializer(expr: &HirExpr) -> bool {
    matches!(
        expr,
        HirExpr::Unit(_)
            | HirExpr::Bool(_, _)
            | HirExpr::Int(_, _)
            | HirExpr::Float(_, _)
            | HirExpr::Null(_)
    )
}

impl SkeletonBuilder {
    pub(crate) fn resolve_namespace_path(&self, segments: &[String]) -> Option<String> {
        if segments.is_empty() {
            return None;
        }
        let mut bases: Vec<String> = Vec::with_capacity(self.namespace_stack.len() + 1);
        for depth in (1..=self.namespace_stack.len()).rev() {
            bases.push(self.namespace_stack[..depth].join(NAMESPACE_PATH_SEPARATOR));
        }
        bases.push(String::new());
        for base in bases {
            let mut current = base;
            let mut resolved = true;
            for segment in segments {
                let candidate = if current.is_empty() {
                    segment.clone()
                } else {
                    format!("{current}{NAMESPACE_PATH_SEPARATOR}{segment}")
                };
                if self.namespace_scopes.contains_key(&candidate) {
                    current = candidate;
                } else {
                    resolved = false;
                    break;
                }
            }
            if resolved {
                return Some(current);
            }
        }
        None
    }

    pub(crate) fn report_namespace_non_value(
        &self,
        senv: &mut SkeletonEnv<'_>,
        name: &str,
        span: oxc_span::Span,
    ) -> bool {
        if self
            .resolve_namespace_path(std::slice::from_ref(&name.to_owned()))
            .is_none()
        {
            return false;
        }
        senv.report_unsupported(
            UNSUPPORTED_NAMESPACE_CODE,
            format!(
                "`{name}` is a namespace, and a namespace has no runtime value in this AOT \
                 target; reference one of its members (`{name}.member`) instead"
            )
            .as_str(),
            span,
        );
        true
    }

    pub(crate) fn namespace_path_exists(&self, path: &str) -> bool {
        self.namespace_scopes.contains_key(path)
    }

    pub(crate) fn namespace_member(&self, path: &str, name: &str) -> Option<NamespaceBinding> {
        self.namespace_scopes
            .get(path)?
            .get(name)
            .filter(|binding| binding.exported)
            .cloned()
    }

    pub(crate) fn lookup_lexical_namespace_member(&self, name: &str) -> Option<NamespaceBinding> {
        for depth in (1..=self.namespace_stack.len()).rev() {
            let path = self.namespace_stack[..depth].join(NAMESPACE_PATH_SEPARATOR);
            if let Some(binding) = self.namespace_scopes.get(&path).and_then(|m| m.get(name)) {
                return Some(binding.clone());
            }
        }
        None
    }

    pub(crate) fn namespace_segments_of_expr(expr: &Expression<'_>) -> Option<Vec<String>> {
        match expr {
            Expression::Identifier(id) => Some(vec![id.name.as_str().to_owned()]),
            Expression::StaticMemberExpression(member) => {
                let mut segments = Self::namespace_segments_of_expr(&member.object)?;
                segments.push(member.property.name.as_str().to_owned());
                Some(segments)
            }
            Expression::ParenthesizedExpression(inner) => {
                Self::namespace_segments_of_expr(&inner.expression)
            }
            _ => None,
        }
    }

    pub(crate) fn namespace_root_ident<'a>(expr: &'a Expression<'_>) -> Option<&'a str> {
        match expr {
            Expression::Identifier(id) => Some(id.name.as_str()),
            Expression::StaticMemberExpression(member) => {
                Self::namespace_root_ident(&member.object)
            }
            Expression::ParenthesizedExpression(inner) => {
                Self::namespace_root_ident(&inner.expression)
            }
            _ => None,
        }
    }
}
