use std::collections::HashMap;

use ts_aot_core::{Diagnostic, DiagnosticBag, Type, TypeId, TypeTable};

use crate::util::core_span_from_oxc;

use super::{TypeParamMap, resolve_simple_type, type_from_ident};

#[derive(Default)]
pub struct TypeLookup<'a> {
    pub aliases: Option<&'a HashMap<String, TypeId>>,
    pub class_types: Option<&'a HashMap<String, TypeId>>,
    pub type_params: Option<&'a TypeParamMap>,
    pub finalization_registry_shadowed: bool,
}

pub(super) fn resolve_type_reference(
    r: &oxc_ast::ast::TSTypeReference<'_>,
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    mut diagnostics: Option<&mut DiagnosticBag>,
) -> TypeId {
    match &r.type_name {
        oxc_ast::ast::TSTypeName::IdentifierReference(id) => {
            let name = id.name.as_str();
            if let Some(id) = lookup
                .type_params
                .and_then(|m| m.get(name).copied())
                .or_else(|| lookup.aliases.and_then(|m| m.get(name).copied()))
                .or_else(|| lookup.class_types.and_then(|m| m.get(name).copied()))
            {
                return id;
            }
            if let Some(id) = try_resolve_builtin_generic(name, r, types, lookup, &mut diagnostics)
            {
                return id;
            }
            if name == "FinalizationRegistry" {
                if let Some(diag) = diagnostics.as_mut() {
                    diag.push(Diagnostic::error(
                        "E0500",
                        crate::expr::FINALIZATION_REGISTRY_UNSUPPORTED.to_string(),
                        core_span_from_oxc(r.span),
                    ));
                }
                return types.intern(&Type::Error);
            }
            match type_from_ident(name) {
                Some(t) => types.intern(&t),
                None => types.intern(&Type::Error),
            }
        }
        oxc_ast::ast::TSTypeName::QualifiedName(qualified) => {
            let mut segments: Vec<String> = Vec::new();
            if !flatten_qualified_name(&qualified.left, &mut segments) {
                return types.intern(&Type::Error);
            }
            segments.push(qualified.right.name.as_str().to_owned());
            let name = segments.join("::");
            lookup
                .aliases
                .and_then(|m| m.get(&name).copied())
                .or_else(|| lookup.class_types.and_then(|m| m.get(&name).copied()))
                .unwrap_or_else(|| types.intern(&Type::Error))
        }
        oxc_ast::ast::TSTypeName::ThisExpression(_) => types.intern(&Type::Error),
    }
}

fn flatten_qualified_name(name: &oxc_ast::ast::TSTypeName<'_>, out: &mut Vec<String>) -> bool {
    match name {
        oxc_ast::ast::TSTypeName::IdentifierReference(id) => {
            out.push(id.name.as_str().to_owned());
            true
        }
        oxc_ast::ast::TSTypeName::QualifiedName(qualified) => {
            flatten_qualified_name(&qualified.left, out) && {
                out.push(qualified.right.name.as_str().to_owned());
                true
            }
        }
        oxc_ast::ast::TSTypeName::ThisExpression(_) => false,
    }
}

pub(super) fn try_resolve_builtin_generic(
    name: &str,
    r: &oxc_ast::ast::TSTypeReference<'_>,
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    diagnostics: &mut Option<&mut DiagnosticBag>,
) -> Option<TypeId> {
    for builtin in BUILTIN_GENERICS {
        if builtin.name() == name
            && let Some(id) = builtin.try_resolve(r, types, lookup, diagnostics)
        {
            return Some(id);
        }
    }
    None
}

trait BuiltInGeneric {
    fn name(&self) -> &'static str;
    fn try_resolve(
        &self,
        r: &oxc_ast::ast::TSTypeReference<'_>,
        types: &mut TypeTable,
        lookup: &TypeLookup<'_>,
        diagnostics: &mut Option<&mut DiagnosticBag>,
    ) -> Option<TypeId>;
}

fn resolve_single_arg_generic(
    name: &str,
    r: &oxc_ast::ast::TSTypeReference<'_>,
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    diagnostics: &mut Option<&mut DiagnosticBag>,
    build: impl FnOnce(TypeId) -> Type,
) -> TypeId {
    let type_args = r.type_arguments.as_ref();
    if let Some(args) = type_args {
        if args.params.len() == 1 {
            let inner_id = resolve_simple_type(
                Some(&args.params[0]),
                types,
                lookup,
                (*diagnostics).as_deref_mut(),
            )
            .unwrap_or_else(|| types.intern(&Type::Error));
            return types.intern(&build(inner_id));
        }
        if let Some(diag) = (*diagnostics).as_deref_mut() {
            diag.push(Diagnostic::warning(
                "E0403",
                format!(
                    "{name}<T> requires exactly one type argument, got {}",
                    args.params.len()
                ),
                core_span_from_oxc(r.span),
            ));
        }
        types.intern(&Type::Error)
    } else {
        if let Some(diag) = (*diagnostics).as_deref_mut() {
            diag.push(Diagnostic::warning(
                "E0403",
                format!("{name} used without type arguments"),
                core_span_from_oxc(r.span),
            ));
        }
        types.intern(&Type::Error)
    }
}

struct ArrayGeneric;

impl BuiltInGeneric for ArrayGeneric {
    fn name(&self) -> &'static str {
        "Array"
    }
    fn try_resolve(
        &self,
        r: &oxc_ast::ast::TSTypeReference<'_>,
        types: &mut TypeTable,
        lookup: &TypeLookup<'_>,
        diagnostics: &mut Option<&mut DiagnosticBag>,
    ) -> Option<TypeId> {
        Some(resolve_single_arg_generic(
            self.name(),
            r,
            types,
            lookup,
            diagnostics,
            |element_id| Type::Array {
                element: element_id,
            },
        ))
    }
}

struct PromiseGeneric;

impl BuiltInGeneric for PromiseGeneric {
    fn name(&self) -> &'static str {
        "Promise"
    }
    fn try_resolve(
        &self,
        r: &oxc_ast::ast::TSTypeReference<'_>,
        types: &mut TypeTable,
        lookup: &TypeLookup<'_>,
        diagnostics: &mut Option<&mut DiagnosticBag>,
    ) -> Option<TypeId> {
        Some(resolve_single_arg_generic(
            self.name(),
            r,
            types,
            lookup,
            diagnostics,
            |ok_id| Type::Promise {
                ok: ok_id,
                err: None,
            },
        ))
    }
}

struct WeakMapGeneric;

impl BuiltInGeneric for WeakMapGeneric {
    fn name(&self) -> &'static str {
        "WeakMap"
    }
    fn try_resolve(
        &self,
        r: &oxc_ast::ast::TSTypeReference<'_>,
        types: &mut TypeTable,
        lookup: &TypeLookup<'_>,
        diagnostics: &mut Option<&mut DiagnosticBag>,
    ) -> Option<TypeId> {
        let type_args = r.type_arguments.as_ref();
        match type_args {
            Some(args) if args.params.len() == 2 => {
                let key_id = resolve_simple_type(
                    Some(&args.params[0]),
                    types,
                    lookup,
                    (*diagnostics).as_deref_mut(),
                )
                .unwrap_or_else(|| types.intern(&Type::Error));
                let value_id = resolve_simple_type(
                    Some(&args.params[1]),
                    types,
                    lookup,
                    (*diagnostics).as_deref_mut(),
                )
                .unwrap_or_else(|| types.intern(&Type::Error));
                if !is_supported_weakmap_key_type(key_id, types) {
                    if let Some(diag) = (*diagnostics).as_deref_mut() {
                        let key_ty = types.resolve(key_id);
                        let detail = match key_ty {
                            Some(Type::Error) => "the bare `object` type is not supported as a WeakMap key until a full identity-bearing handle (an object wrapper that preserves address across function boundaries) is available; use a concrete struct type instead.".to_string(),
                            _ => format!("WeakMap keys must be concrete struct types so the compiler can emit an identity-bearing handle; got key type {key_ty:?}"),
                        };
                        diag.push(Diagnostic::warning(
                            "E0403",
                            format!("WeakMap<K, V> key must be a struct type. {detail}"),
                            core_span_from_oxc(r.span),
                        ));
                    }
                    return Some(types.intern(&Type::Error));
                }
                if !is_supported_weakmap_value_type(value_id, types) {
                    if let Some(diag) = (*diagnostics).as_deref_mut() {
                        diag.push(Diagnostic::warning(
                            "E0403",
                            format!(
                                "WeakMap<K, V> value must resolve to i64; runtime helpers take i64 by value. Got value type {:?}",
                                types.resolve(value_id)
                            ),
                            core_span_from_oxc(r.span),
                        ));
                    }
                    return Some(types.intern(&Type::Error));
                }
                Some(types.intern(&Type::WeakMap {
                    key: key_id,
                    value: value_id,
                }))
            }
            Some(args) => {
                if let Some(diag) = (*diagnostics).as_deref_mut() {
                    diag.push(Diagnostic::warning(
                        "E0403",
                        format!(
                            "WeakMap<K, V> requires exactly two type arguments, got {}",
                            args.params.len()
                        ),
                        core_span_from_oxc(r.span),
                    ));
                }
                Some(types.intern(&Type::Error))
            }
            None => {
                if let Some(diag) = (*diagnostics).as_deref_mut() {
                    diag.push(Diagnostic::warning(
                        "E0403",
                        "WeakMap<K, V> requires type arguments; bare `WeakMap` is not a valid type annotation. Use `WeakMap<K, V>` with concrete key/value types.".to_string(),
                        core_span_from_oxc(r.span),
                    ));
                }
                Some(types.intern(&Type::Error))
            }
        }
    }
}

struct WeakSetGeneric;

impl BuiltInGeneric for WeakSetGeneric {
    fn name(&self) -> &'static str {
        "WeakSet"
    }
    fn try_resolve(
        &self,
        r: &oxc_ast::ast::TSTypeReference<'_>,
        types: &mut TypeTable,
        lookup: &TypeLookup<'_>,
        diagnostics: &mut Option<&mut DiagnosticBag>,
    ) -> Option<TypeId> {
        let type_args = r.type_arguments.as_ref();
        match type_args {
            Some(args) if args.params.len() == 1 => {
                let key_id = resolve_simple_type(
                    Some(&args.params[0]),
                    types,
                    lookup,
                    (*diagnostics).as_deref_mut(),
                )
                .unwrap_or_else(|| types.intern(&Type::Error));
                if !is_supported_weakmap_key_type(key_id, types) {
                    if let Some(diag) = (*diagnostics).as_deref_mut() {
                        let key_ty = types.resolve(key_id);
                        let detail = match key_ty {
                            Some(Type::Error) => "the bare `object` type is not supported as a WeakSet key until a full identity-bearing handle is available; use a concrete struct type instead.".to_string(),
                            _ => format!("WeakSet keys must be concrete struct types so the compiler can emit an identity-bearing handle; got key type {key_ty:?}"),
                        };
                        diag.push(Diagnostic::warning(
                            "E0403",
                            format!("WeakSet<T> key must be a struct type. {detail}"),
                            core_span_from_oxc(r.span),
                        ));
                    }
                    return Some(types.intern(&Type::Error));
                }
                Some(types.intern(&Type::WeakSet { key: key_id }))
            }
            Some(args) => {
                if let Some(diag) = (*diagnostics).as_deref_mut() {
                    diag.push(Diagnostic::warning(
                        "E0403",
                        format!(
                            "WeakSet<T> requires exactly one type argument, got {}",
                            args.params.len()
                        ),
                        core_span_from_oxc(r.span),
                    ));
                }
                Some(types.intern(&Type::Error))
            }
            None => {
                if let Some(diag) = (*diagnostics).as_deref_mut() {
                    diag.push(Diagnostic::warning(
                        "E0403",
                        "WeakSet<T> requires type arguments; bare `WeakSet` is not a valid type annotation. Use `WeakSet<T>` with a concrete key type.".to_string(),
                        core_span_from_oxc(r.span),
                    ));
                }
                Some(types.intern(&Type::Error))
            }
        }
    }
}

struct WeakRefGeneric;

impl BuiltInGeneric for WeakRefGeneric {
    fn name(&self) -> &'static str {
        "WeakRef"
    }
    fn try_resolve(
        &self,
        r: &oxc_ast::ast::TSTypeReference<'_>,
        types: &mut TypeTable,
        lookup: &TypeLookup<'_>,
        diagnostics: &mut Option<&mut DiagnosticBag>,
    ) -> Option<TypeId> {
        let type_args = r.type_arguments.as_ref();
        match type_args {
            Some(args) if args.params.len() == 1 => {
                let target_id = resolve_simple_type(
                    Some(&args.params[0]),
                    types,
                    lookup,
                    (*diagnostics).as_deref_mut(),
                )
                .unwrap_or_else(|| types.intern(&Type::Error));
                if !is_supported_weakmap_key_type(target_id, types) {
                    if let Some(diag) = (*diagnostics).as_deref_mut() {
                        let target_ty = types.resolve(target_id);
                        let detail = match target_ty {
                            Some(Type::Error) => "the bare `object` type is not supported as a WeakRef target until a full identity-bearing handle is available; use a concrete struct type instead.".to_string(),
                            _ => format!("WeakRef targets must be concrete struct types so the compiler can emit an identity-bearing handle; got target type {target_ty:?}"),
                        };
                        diag.push(Diagnostic::warning(
                            "E0403",
                            format!("WeakRef<T> target must be a struct type. {detail}"),
                            core_span_from_oxc(r.span),
                        ));
                    }
                    return Some(types.intern(&Type::Error));
                }
                Some(types.intern(&Type::WeakRef { target: target_id }))
            }
            Some(args) => {
                if let Some(diag) = (*diagnostics).as_deref_mut() {
                    diag.push(Diagnostic::warning(
                        "E0403",
                        format!(
                            "WeakRef<T> requires exactly one type argument, got {}",
                            args.params.len()
                        ),
                        core_span_from_oxc(r.span),
                    ));
                }
                Some(types.intern(&Type::Error))
            }
            None => {
                if let Some(diag) = (*diagnostics).as_deref_mut() {
                    diag.push(Diagnostic::warning(
                        "E0403",
                        "WeakRef<T> requires type arguments; bare `WeakRef` is not a valid type annotation. Use `WeakRef<T>` with a concrete target type.".to_string(),
                        core_span_from_oxc(r.span),
                    ));
                }
                Some(types.intern(&Type::Error))
            }
        }
    }
}

fn is_supported_weakmap_value_type(value: TypeId, types: &TypeTable) -> bool {
    matches!(types.resolve(value), Some(Type::I64))
}

pub(crate) fn is_supported_weakmap_key_type(key: TypeId, types: &TypeTable) -> bool {
    matches!(
        types.resolve(key),
        Some(
            Type::Struct { .. }
                | Type::Array { .. }
                | Type::Fn { .. }
                | Type::Promise { .. }
                | Type::WeakMap { .. }
                | Type::WeakSet { .. }
                | Type::WeakRef { .. }
                | Type::ArrayBuffer
                | Type::Int8Array
                | Type::Uint8Array
                | Type::Uint8ClampedArray
                | Type::Int16Array
                | Type::Uint16Array
                | Type::Int32Array
                | Type::Uint32Array
                | Type::Float32Array
                | Type::Float64Array
        )
    )
}

const BUILTIN_GENERICS: &[&dyn BuiltInGeneric] = &[
    &ArrayGeneric,
    &PromiseGeneric,
    &WeakMapGeneric,
    &WeakSetGeneric,
    &WeakRefGeneric,
];
