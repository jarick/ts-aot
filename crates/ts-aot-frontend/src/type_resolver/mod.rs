use std::collections::HashMap;

use oxc_ast::ast::{TSType, TSTypeOperatorOperator};
use ts_aot_core::{Diagnostic, DiagnosticBag, Type, TypeId, TypeTable};

use crate::util::core_span_from_oxc;

mod aggregate;
mod conditional;
mod function;
mod mapped;
pub(super) mod reference;

#[derive(Clone)]
pub(crate) struct TypeParamMap {
    tys: HashMap<String, TypeId>,
}

impl TypeParamMap {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tys: HashMap::new(),
        }
    }

    pub fn bind(&mut self, name: impl Into<String>, ty: TypeId) {
        self.tys.insert(name.into(), ty);
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&TypeId> {
        self.tys.get(name)
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.tys.is_empty()
    }

    pub fn iter_bindings(&self) -> impl Iterator<Item = (&str, TypeId)> + '_ {
        self.tys.iter().map(|(k, v)| (k.as_str(), *v))
    }
}

impl Default for TypeParamMap {
    fn default() -> Self {
        Self::new()
    }
}

#[must_use]
pub(crate) fn type_from_ident(s: &str) -> Option<Type> {
    match s {
        "i8" => Some(Type::I8),
        "i16" => Some(Type::I16),
        "i32" => Some(Type::I32),
        "number" => Some(Type::F64),
        "i64" => Some(Type::I64),
        "u8" => Some(Type::U8),
        "u16" => Some(Type::U16),
        "u32" => Some(Type::U32),
        "u64" => Some(Type::U64),
        "f32" => Some(Type::F32),
        "f64" => Some(Type::F64),
        "string" => Some(Type::String),
        "boolean" | "bool" => Some(Type::Bool),
        "void" | "undefined" => Some(Type::Void),
        "null" => Some(Type::Null),
        "Date" => Some(Type::Date),
        "bigint" => Some(Type::BigInt),
        "Symbol" => Some(Type::Symbol),
        "ArrayBuffer" => Some(Type::ArrayBuffer),
        "Int8Array" => Some(Type::Int8Array),
        "Uint8Array" => Some(Type::Uint8Array),
        "Uint8ClampedArray" => Some(Type::Uint8ClampedArray),
        "Int16Array" => Some(Type::Int16Array),
        "Uint16Array" => Some(Type::Uint16Array),
        "Int32Array" => Some(Type::Int32Array),
        "Uint32Array" => Some(Type::Uint32Array),
        "Float32Array" => Some(Type::Float32Array),
        "Float64Array" => Some(Type::Float64Array),
        _ => None,
    }
}

#[must_use]
pub(crate) fn resolve_simple_type(
    ty: Option<&TSType<'_>>,
    types: &mut TypeTable,
    lookup: &reference::TypeLookup<'_>,
    mut diagnostics: Option<&mut DiagnosticBag>,
) -> Option<TypeId> {
    match ty? {
        TSType::TSNeverKeyword(k) => {
            if let Some(diag) = diagnostics.as_deref_mut() {
                diag.push(Diagnostic::error(
                    "E0401",
                    "the type `never` is not supported in strict AOT mode: no value of that type \
                     exists, so nothing can be stored, passed or returned. Drop the annotation (a \
                     function that always throws can return `void`) or use a concrete type.",
                    core_span_from_oxc(k.span),
                ));
            }
            Some(types.intern(&Type::Error))
        }
        TSType::TSNumberKeyword(_) => Some(types.intern(&Type::F64)),
        TSType::TSStringKeyword(_) => Some(types.intern(&Type::String)),
        TSType::TSBooleanKeyword(_) => Some(types.intern(&Type::Bool)),
        TSType::TSVoidKeyword(_) | TSType::TSUndefinedKeyword(_) => Some(types.intern(&Type::Void)),
        TSType::TSNullKeyword(_) => Some(types.intern(&Type::Null)),
        TSType::TSSymbolKeyword(_) => Some(types.intern(&Type::Symbol)),
        TSType::TSBigIntKeyword(_) => Some(types.intern(&Type::BigInt)),
        TSType::TSTypeReference(r) => Some(reference::resolve_type_reference(
            r,
            types,
            lookup,
            diagnostics,
        )),
        TSType::TSNamedTupleMember(m) => {
            if let Some(diag) = diagnostics.as_deref_mut() {
                diag.push(Diagnostic::warning(
                    "E0402",
                    format!(
                        "named tuple element `{}:` is not supported in Phase 4 — use `[T]` instead",
                        m.label.name
                    ),
                    core_span_from_oxc(m.span),
                ));
            }
            Some(types.intern(&Type::Error))
        }
        TSType::TSUnionType(u) => Some(aggregate::resolve_union(
            &u.types,
            types,
            lookup,
            &mut diagnostics,
        )),
        TSType::TSIntersectionType(i) => Some(aggregate::resolve_intersection(
            &i.types,
            types,
            lookup,
            &mut diagnostics,
        )),
        TSType::TSTypeOperatorType(op) => {
            if matches!(op.operator, TSTypeOperatorOperator::Readonly) {
                resolve_simple_type(Some(&op.type_annotation), types, lookup, diagnostics)
            } else {
                Some(types.intern(&Type::Error))
            }
        }
        TSType::TSTupleType(t) => Some(aggregate::resolve_tuple(
            &t.element_types,
            types,
            lookup,
            &mut diagnostics,
        )),
        TSType::TSArrayType(a) => Some(aggregate::resolve_array(
            &a.element_type,
            types,
            lookup,
            &mut diagnostics,
        )),
        TSType::TSFunctionType(f) => function::resolve_function(f, types, lookup, &mut diagnostics),
        TSType::TSParenthesizedType(p) => {
            resolve_simple_type(Some(&p.type_annotation), types, lookup, diagnostics)
        }
        TSType::TSMappedType(m) => Some(mapped::resolve_mapped(m, types, lookup, &mut diagnostics)),
        TSType::TSConditionalType(c) => Some(conditional::resolve_conditional(
            c,
            types,
            lookup,
            &mut diagnostics,
        )),
        TSType::TSTypeQuery(query) => {
            if let oxc_ast::ast::TSTypeQueryExprName::IdentifierReference(id) = &query.expr_name
                && id.name.as_str() == "FinalizationRegistry"
                && !lookup
                    .class_types
                    .is_some_and(|types| types.contains_key("FinalizationRegistry"))
                && !lookup.finalization_registry_shadowed
                && let Some(diag) = diagnostics
            {
                diag.push(Diagnostic::error(
                    "E0500",
                    crate::expr::FINALIZATION_REGISTRY_UNSUPPORTED.to_string(),
                    core_span_from_oxc(query.span),
                ));
            }
            Some(types.intern(&Type::Error))
        }
        _ => Some(types.intern(&Type::Error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_from_ident_maps_primitives() {
        assert_eq!(type_from_ident("i32"), Some(Type::I32));
        assert_eq!(type_from_ident("string"), Some(Type::String));
        assert_eq!(type_from_ident("bool"), Some(Type::Bool));
        assert_eq!(type_from_ident("boolean"), Some(Type::Bool));
        assert_eq!(type_from_ident("void"), Some(Type::Void));
        assert_eq!(type_from_ident("f64"), Some(Type::F64));
        assert_eq!(type_from_ident("number"), Some(Type::F64));
    }

    #[test]
    fn type_from_ident_unknown_returns_none() {
        assert_eq!(type_from_ident("Promise"), None);
        assert_eq!(type_from_ident("MyClass"), None);
        assert_eq!(type_from_ident(""), None);
    }

    #[test]
    fn type_from_ident_uppercase_symbol_resolves_to_symbol() {
        assert_eq!(type_from_ident("Symbol"), Some(Type::Symbol));
    }

    #[test]
    fn type_from_ident_lowercase_symbol_returns_none() {
        assert_eq!(
            type_from_ident("symbol"),
            None,
            "lowercase `symbol` is the TS primitive keyword (TSSymbolKeyword) and must NOT \
             flow through type_from_ident — it resolves to Type::Symbol via the dedicated \
             TSSymbolKeyword arm in resolve_simple_type"
        );
    }

    #[test]
    fn type_param_map_binds_and_resolves() {
        let mut m = TypeParamMap::new();
        let ty = TypeId::from_raw(7);
        m.bind("T", ty);
        assert_eq!(m.get("T"), Some(&ty));
        assert_eq!(m.get("U"), None);
        assert!(!m.is_empty());
    }

    #[test]
    fn type_param_map_empty_by_default() {
        let m = TypeParamMap::default();
        assert!(m.is_empty());
        assert_eq!(m.get("anything"), None);
    }

    #[test]
    fn resolve_simple_type_returns_none_for_none_input() {
        let mut types = TypeTable::new();
        let lookup = reference::TypeLookup {
            aliases: None,
            class_types: None,
            type_params: None,
            finalization_registry_shadowed: false,
        };
        let result = resolve_simple_type(None, &mut types, &lookup, None);
        assert!(result.is_none());
        assert!(types.is_empty());
    }
}
