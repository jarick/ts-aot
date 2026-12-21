use oxc_ast::ast::TSTupleElement;
use oxc_span::GetSpan;
use ts_aot_core::{Diagnostic, DiagnosticBag, NullishKinds, Type, TypeId, TypeTable};

use crate::util::core_span_from_oxc;

use super::reference::TypeLookup;
use super::resolve_simple_type;

pub(super) fn resolve_union(
    types_arena: &[oxc_ast::ast::TSType<'_>],
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    diagnostics: &mut Option<&mut DiagnosticBag>,
) -> TypeId {
    let mut variants: Vec<TypeId> = Vec::with_capacity(types_arena.len());
    for variant in types_arena {
        let id = resolve_simple_type(Some(variant), types, lookup, diagnostics.as_deref_mut())
            .unwrap_or_else(|| types.intern(&Type::Error));
        variants.push(id);
    }
    if let Some((inner, nullish)) = nullable_inner(&variants, types) {
        return types.intern(&Type::Optional { inner, nullish });
    }
    let only_nullish = !variants.is_empty()
        && variants
            .iter()
            .all(|variant| matches!(types.resolve(*variant), Some(Type::Null | Type::Void)));
    if only_nullish {
        if let Some(diag) = diagnostics.as_deref_mut() {
            let span = types_arena.first().map_or_else(
                || core_span_from_oxc(oxc_span::Span::default()),
                |ty| core_span_from_oxc(ty.span()),
            );
            diag.push(Diagnostic::error(
                "E0401",
                "a union of only `null` and `undefined` is not representable in strict AOT mode: \
                 the AOT optional collapses both nullish kinds into a single absent state, so the \
                 two members cannot be told apart. Pick one of them, or give the value a present \
                 type (`T | null`, `T | undefined`).",
                span,
            ));
        }
        return types.intern(&Type::Error);
    }
    types.intern(&Type::Union { variants })
}

fn nullable_inner(variants: &[TypeId], types: &TypeTable) -> Option<(TypeId, NullishKinds)> {
    let mut non_nullish: Option<TypeId> = None;
    let mut nullish = NullishKinds {
        null: false,
        undefined: false,
    };
    for &v in variants {
        match types.resolve(v) {
            Some(Type::Null) => nullish.null = true,
            Some(Type::Void) => nullish.undefined = true,
            Some(Type::Error) => return None,
            _ => {
                if non_nullish.is_some() {
                    return None;
                }
                non_nullish = Some(v);
            }
        }
    }
    non_nullish.map(|inner| (inner, nullish))
}

pub(super) fn resolve_intersection(
    types_arena: &[oxc_ast::ast::TSType<'_>],
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    diagnostics: &mut Option<&mut DiagnosticBag>,
) -> TypeId {
    let mut parts: Vec<TypeId> = Vec::with_capacity(types_arena.len());
    for part in types_arena {
        let id = resolve_simple_type(Some(part), types, lookup, diagnostics.as_deref_mut())
            .unwrap_or_else(|| types.intern(&Type::Error));
        parts.push(id);
    }
    parts.sort_unstable_by_key(|id| id.raw());
    parts.dedup();
    types.intern(&Type::Intersection { parts })
}

pub(super) fn resolve_tuple(
    element_types: &[oxc_ast::ast::TSTupleElement<'_>],
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    diagnostics: &mut Option<&mut DiagnosticBag>,
) -> TypeId {
    let mut elements: Vec<TypeId> = Vec::with_capacity(element_types.len());
    for element in element_types {
        if let Some(ty) = element.as_ts_type() {
            let id = resolve_simple_type(Some(ty), types, lookup, diagnostics.as_deref_mut())
                .unwrap_or_else(|| types.intern(&Type::Error));
            elements.push(id);
        } else {
            report_unsupported_tuple_element(element, diagnostics.as_deref_mut());
            elements.push(types.intern(&Type::Error));
        }
    }
    types.intern(&Type::Tuple { elements })
}

pub(super) fn resolve_array(
    element_type: &oxc_ast::ast::TSType<'_>,
    types: &mut TypeTable,
    lookup: &TypeLookup<'_>,
    diagnostics: &mut Option<&mut DiagnosticBag>,
) -> TypeId {
    let id = resolve_simple_type(
        Some(element_type),
        types,
        lookup,
        diagnostics.as_deref_mut(),
    )
    .unwrap_or_else(|| types.intern(&Type::Error));
    types.intern(&Type::Array { element: id })
}

fn report_unsupported_tuple_element(
    element: &TSTupleElement<'_>,
    diagnostics: Option<&mut DiagnosticBag>,
) {
    if let Some(diag) = diagnostics {
        let (code, message) = match element {
            TSTupleElement::TSRestType(_) => (
                "E0402",
                "rest tuple element `...T` is not supported in Phase 4".to_owned(),
            ),
            TSTupleElement::TSOptionalType(_) => (
                "E0402",
                "optional tuple element `T?` is not supported in Phase 4".to_owned(),
            ),
            _ => (
                "E0402",
                "extended tuple element is not supported in Phase 4".to_owned(),
            ),
        };
        diag.push(Diagnostic::warning(
            code,
            message,
            core_span_from_oxc(element.span()),
        ));
    }
}
