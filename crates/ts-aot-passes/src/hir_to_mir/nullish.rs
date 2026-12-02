use ts_aot_core::{NullishKinds, Span, Type, TypeId, TypeTable};
use ts_aot_ir_hir::HirExpr;

use super::convert_expr::util::hir_expr_type_id;
use crate::PassContext;

pub(super) const NULLISH_NARROWING_DIAG: &str = "P0018";

pub(super) const NULLISH_KIND_MISMATCH_DIAG: &str = "P0019";

pub(super) const NULLISH_UNDECIDABLE_DIAG: &str = "P0020";

pub(super) const LOGICAL_DIAG: &str = "P0021";

pub(super) fn kinds_of_ty(ty: TypeId, types: &TypeTable) -> NullishKinds {
    match types.resolve(ty) {
        Some(Type::Optional { nullish, .. }) => *nullish,
        Some(Type::Union { variants }) => {
            let mut kinds = NullishKinds {
                null: false,
                undefined: false,
            };
            for variant in variants {
                let variant_kinds = kinds_of_ty(*variant, types);
                kinds.null |= variant_kinds.null;
                kinds.undefined |= variant_kinds.undefined;
            }
            kinds
        }
        Some(Type::Null) => NullishKinds::NULL_ONLY,
        Some(Type::Void) => NullishKinds::UNDEFINED_ONLY,
        _ => NullishKinds {
            null: false,
            undefined: false,
        },
    }
}

pub(super) fn kinds_of_hir(value: &HirExpr, types: &TypeTable) -> NullishKinds {
    match value {
        HirExpr::Null(_) => NullishKinds::NULL_ONLY,
        HirExpr::Unit(_) | HirExpr::Undefined(_) => NullishKinds::UNDEFINED_ONLY,
        HirExpr::Ternary {
            then_branch,
            else_branch,
            ..
        } => {
            let then_kinds = kinds_of_hir(then_branch, types);
            let else_kinds = kinds_of_hir(else_branch, types);
            NullishKinds {
                null: then_kinds.null || else_kinds.null,
                undefined: then_kinds.undefined || else_kinds.undefined,
            }
        }
        _ => hir_expr_type_id(value).map_or(
            NullishKinds {
                null: false,
                undefined: false,
            },
            |ty| kinds_of_ty(ty, types),
        ),
    }
}

pub(super) fn is_nullish_literal(value: &HirExpr) -> bool {
    matches!(
        value,
        HirExpr::Null(_) | HirExpr::Unit(_) | HirExpr::Undefined(_)
    )
}

fn describe(kinds: NullishKinds) -> &'static str {
    match (kinds.null, kinds.undefined) {
        (true, true) => "`null | undefined`",
        (true, false) => "`null`",
        (false, true) => "`undefined`",
        (false, false) => "a non-nullish value",
    }
}

fn nullish_kinds_unknown(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        None | Some(Type::Error | Type::GenericParam { .. }) => true,
        Some(Type::Optional { inner, .. }) => nullish_kinds_unknown(*inner, types),
        Some(Type::Union { variants }) => variants
            .iter()
            .any(|variant| nullish_kinds_unknown(*variant, types)),
        _ => false,
    }
}

fn flatten_undefined_optional(value: TypeId, types: &mut TypeTable) -> TypeId {
    let Some(Type::Optional { inner, nullish }) = types.resolve(value).cloned() else {
        return value;
    };
    types.intern(&Type::Optional {
        inner,
        nullish: with_undefined(nullish),
    })
}

fn with_undefined(nullish: NullishKinds) -> NullishKinds {
    NullishKinds {
        null: nullish.null,
        undefined: true,
    }
}

fn wrap_optional(value: TypeId, types: &mut TypeTable) -> TypeId {
    types.intern(&Type::Optional {
        inner: value,
        nullish: NullishKinds::UNDEFINED_ONLY,
    })
}

pub(crate) fn optional_chain_result(value: TypeId, types: &mut TypeTable) -> TypeId {
    let flattens = matches!(
        types.resolve(value),
        Some(Type::Optional { nullish, .. }) if nullish.undefined
    );
    if flattens {
        flatten_undefined_optional(value, types)
    } else {
        wrap_optional(value, types)
    }
}

pub(super) fn argument_check_ty(target_ty: TypeId, types: &mut TypeTable) -> TypeId {
    let Some(Type::Optional { inner, nullish }) = types.resolve(target_ty).cloned() else {
        return target_ty;
    };
    if !nullish.undefined || nullish.null {
        return target_ty;
    }
    if !matches!(types.resolve(inner), Some(Type::Optional { .. })) {
        return target_ty;
    }
    flatten_undefined_optional(inner, types)
}

fn nested_optional(ty: TypeId, types: &TypeTable) -> bool {
    match types.resolve(ty) {
        Some(Type::Optional { inner, .. }) => {
            matches!(types.resolve(*inner), Some(Type::Optional { .. }))
        }
        _ => false,
    }
}

fn nested_into_single_optional(value: &HirExpr, target_ty: TypeId, types: &TypeTable) -> bool {
    matches!(types.resolve(target_ty), Some(Type::Optional { .. }))
        && !nested_optional(target_ty, types)
        && hir_expr_type_id(value).is_some_and(|source| nested_optional(source, types))
}

fn report_nested_into_single_optional(site: &str, span: Span, ctx: &mut PassContext) {
    ctx.error(
        NULLISH_NARROWING_DIAG,
        format!(
            "an optional value whose own value type is also optional is used where a single \
             optional type is required ({site}); the AOT target represents the outer \
             `undefined` and the value's own nullish kinds as two nested `Option`s, so the \
             write has no Rust representation. Narrow the inner nullish case first, or use a \
             target type that keeps the nesting"
        ),
        span,
    );
}

pub(super) fn check_nullish_write(
    value: &HirExpr,
    target_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    site: &str,
    allow_nullish_literal: bool,
) -> bool {
    if nested_into_single_optional(value, target_ty, types) {
        report_nested_into_single_optional(site, span, ctx);
        return false;
    }
    check_nullish_kinds(
        kinds_of_hir(value, types),
        is_nullish_literal(value),
        target_ty,
        types,
        span,
        ctx,
        site,
        allow_nullish_literal,
    )
}

fn strip_assertions(value: &HirExpr) -> &HirExpr {
    match value {
        HirExpr::TypeAssertion { expr, .. } => strip_assertions(expr),
        _ => value,
    }
}

pub(super) fn check_assertion_nullish_write(
    value: &HirExpr,
    target_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    site: &str,
) -> bool {
    let HirExpr::TypeAssertion { .. } = value else {
        return true;
    };
    let operand = strip_assertions(value);
    if !is_nullish_literal(operand) {
        return true;
    }
    let source = kinds_of_hir(operand, types);
    let Some(target) = types.resolve(target_ty) else {
        return true;
    };
    if nullish_kinds_unknown(target_ty, types) || matches!(target, Type::Void | Type::Null) {
        return true;
    }
    let target_kinds = kinds_of_ty(target_ty, types);
    if (source.null && target_kinds.null) || (source.undefined && target_kinds.undefined) {
        return true;
    }
    let what = format!("a {} value", describe(source));
    ctx.error(
        NULLISH_NARROWING_DIAG,
        format!(
            "{what} is asserted to a type that cannot hold {} ({site}); a type assertion is \
             erased at runtime, so the asserted nullish value stays nullish and the AOT target \
             has no value to store in the asserted type. Handle the nullish case first (for \
             example with an `!== null` check), or widen the target type to the nullish kind the \
             value keeps",
            describe(source)
        ),
        span,
    );
    false
}

pub(super) fn check_argument_nullish_write(
    value: &HirExpr,
    declared_ty: TypeId,
    types: &mut TypeTable,
    span: Span,
    ctx: &mut PassContext,
    site: &str,
) -> bool {
    let check_ty = argument_check_ty(declared_ty, types);
    if !check_assertion_nullish_write(value, check_ty, types, span, ctx, site) {
        return false;
    }
    if nested_into_single_optional(value, declared_ty, types) {
        report_nested_into_single_optional(site, span, ctx);
        return false;
    }
    check_nullish_kinds(
        kinds_of_hir(value, types),
        is_nullish_literal(value),
        check_ty,
        types,
        span,
        ctx,
        site,
        false,
    )
}

pub(super) fn check_nullish_write_kinds(
    source: NullishKinds,
    target_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    site: &str,
) -> bool {
    check_nullish_kinds(source, false, target_ty, types, span, ctx, site, false)
}

#[allow(clippy::too_many_arguments)]
fn check_nullish_kinds(
    source: NullishKinds,
    source_is_literal: bool,
    target_ty: TypeId,
    types: &TypeTable,
    span: Span,
    ctx: &mut PassContext,
    site: &str,
    allow_nullish_literal: bool,
) -> bool {
    let Some(target) = types.resolve(target_ty) else {
        return true;
    };
    if nullish_kinds_unknown(target_ty, types) {
        return true;
    }
    if !source.null && !source.undefined {
        return true;
    }
    if matches!(target, Type::Void | Type::Null) {
        return true;
    }
    let target_kinds = kinds_of_ty(target_ty, types);
    if !target_kinds.null && !target_kinds.undefined {
        if allow_nullish_literal && source_is_literal {
            return true;
        }
        let what = if source_is_literal {
            format!("a {} value", describe(source))
        } else {
            format!("an optional value (it may be {})", describe(source))
        };
        ctx.error(
            NULLISH_NARROWING_DIAG,
            format!(
                "{what} is used where a non-optional value is required ({site}); the AOT target \
                 represents optional values as `Option<T>` and has no implicit \
                 nullish-to-value unwrapping. Handle the nullish case first (for example with \
                 `x!` after a check, or by widening the target type)"
            ),
            span,
        );
        return false;
    }
    let missing = NullishKinds {
        null: source.null && !target_kinds.null,
        undefined: source.undefined && !target_kinds.undefined,
    };
    if missing.null || missing.undefined {
        ctx.error(
            NULLISH_KIND_MISMATCH_DIAG,
            format!(
                "a {} value is written into a type that only allows {} ({site}); `null` and \
                 `undefined` share one `Option::None` representation, so accepting this write \
                 would make `=== null` / `=== undefined` answer incorrectly. Widen the target \
                 type to `T | null | undefined`, or use the literal the target allows",
                describe(source),
                describe(target_kinds)
            ),
            span,
        );
        return false;
    }
    true
}

#[cfg(test)]
pub(super) fn check_nullish_comparison(
    operand: &HirExpr,
    types: &TypeTable,
    ctx: &mut PassContext,
    op_name: &str,
) -> bool {
    check_nullish_comparison_ty(operand, None, types, ctx, op_name)
}

pub(super) fn check_nullish_comparison_ty(
    operand: &HirExpr,
    resolved_ty: Option<TypeId>,
    types: &TypeTable,
    ctx: &mut PassContext,
    op_name: &str,
) -> bool {
    let Some(ty) = resolved_ty.or_else(|| hir_expr_type_id(operand)) else {
        return true;
    };
    let kinds = kinds_of_ty(ty, types);
    if !(kinds.null && kinds.undefined) {
        return true;
    }
    ctx.error(
        NULLISH_UNDECIDABLE_DIAG,
        format!(
            "`{op_name}` compares against a `null`/`undefined` literal, but the other operand's \
             type allows both `null` and `undefined`; the AOT representation stores both as \
             `Option::None`, so this strict comparison cannot be decided. Use a loose comparison \
             (`== null` / `!= null`), narrow the value's type, or split the type so only one \
             nullish kind remains"
        ),
        operand.span(),
    );
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use ts_aot_core::TypeTable;
    use ts_aot_ir_hir::HirExpr;

    fn span() -> Span {
        Span::new(0, 1)
    }

    fn assertion(operand: HirExpr, target: TypeId) -> HirExpr {
        HirExpr::TypeAssertion {
            expr: Box::new(operand),
            target,
            span: span(),
        }
    }

    #[test]
    fn a_null_literal_assertion_into_a_non_optional_target_is_rejected() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let value = assertion(HirExpr::Null(span()), number);
        let mut ctx = PassContext::new();
        assert!(
            !check_assertion_nullish_write(&value, number, &types, span(), &mut ctx, "test target"),
            "`null as number` must be rejected: the assertion is erased and the `null` stays"
        );
        assert!(
            ctx.diagnostics()
                .iter()
                .any(|d| d.code.as_str() == NULLISH_NARROWING_DIAG),
            "{:?}",
            ctx.diagnostics()
        );
    }

    #[test]
    fn a_null_literal_assertion_into_a_nullable_target_is_accepted() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let null_only = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::NULL_ONLY,
        });
        let value = assertion(HirExpr::Null(span()), null_only);
        let mut ctx = PassContext::new();
        assert!(
            check_assertion_nullish_write(
                &value,
                null_only,
                &types,
                span(),
                &mut ctx,
                "test target"
            ),
            "a nullable target can hold the asserted `null`"
        );
        assert!(ctx.diagnostics().is_empty(), "{:?}", ctx.diagnostics());
    }

    #[test]
    fn an_assertion_of_a_nullable_local_keeps_the_escape_hatch() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let null_only = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::NULL_ONLY,
        });
        let local = HirExpr::Local {
            id: ts_aot_core::LocalId::from_raw(0),
            ty: null_only,
            span: span(),
        };
        let value = assertion(local, number);
        let mut ctx = PassContext::new();
        assert!(
            check_assertion_nullish_write(&value, number, &types, span(), &mut ctx, "test target"),
            "a `!`/`as` assertion on a nullable operand is the documented escape hatch and stays \
             accepted"
        );
        assert!(ctx.diagnostics().is_empty(), "{:?}", ctx.diagnostics());
    }

    #[test]
    fn kinds_cover_optional_union_and_plain_types() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let null_only = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::NULL_ONLY,
        });
        let undefined_only = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::UNDEFINED_ONLY,
        });
        let both = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::BOTH,
        });
        let null_ty = types.intern(&Type::Null);
        let union = types.intern(&Type::Union {
            variants: vec![number, null_ty],
        });
        assert_eq!(kinds_of_ty(null_only, &types), NullishKinds::NULL_ONLY);
        assert_eq!(
            kinds_of_ty(undefined_only, &types),
            NullishKinds::UNDEFINED_ONLY
        );
        assert_eq!(kinds_of_ty(both, &types), NullishKinds::BOTH);
        assert_eq!(
            kinds_of_ty(union, &types),
            NullishKinds::NULL_ONLY,
            "a union with a `null` variant is nullable"
        );
        assert_eq!(
            kinds_of_ty(number, &types),
            NullishKinds {
                null: false,
                undefined: false
            }
        );
    }

    #[test]
    fn nullish_literals_map_to_their_kind() {
        let types = TypeTable::new();
        assert_eq!(
            kinds_of_hir(&HirExpr::Null(span()), &types),
            NullishKinds::NULL_ONLY
        );
        assert_eq!(
            kinds_of_hir(&HirExpr::Undefined(span()), &types),
            NullishKinds::UNDEFINED_ONLY
        );
        assert_eq!(
            kinds_of_hir(&HirExpr::Unit(span()), &types),
            NullishKinds::UNDEFINED_ONLY
        );
    }

    #[test]
    fn a_literal_of_the_other_kind_is_rejected() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let undefined_only = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::UNDEFINED_ONLY,
        });
        let mut ctx = PassContext::new();
        assert!(
            !check_nullish_write(
                &HirExpr::Null(span()),
                undefined_only,
                &types,
                span(),
                &mut ctx,
                "test target",
                false
            ),
            "`null` written into `number | undefined` must be rejected"
        );
        let mismatch = ctx
            .diagnostics()
            .iter()
            .find(|d| d.code.as_str() == NULLISH_KIND_MISMATCH_DIAG)
            .expect("expected a kind-mismatch diagnostic");
        assert!(
            mismatch.message.contains("only allows `undefined`"),
            "got: {}",
            mismatch.message
        );
    }

    #[test]
    fn a_literal_of_the_same_kind_is_accepted() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        for nullish in [NullishKinds::NULL_ONLY, NullishKinds::BOTH] {
            let target = types.intern(&Type::Optional {
                inner: number,
                nullish,
            });
            let mut ctx = PassContext::new();
            assert!(
                check_nullish_write(
                    &HirExpr::Null(span()),
                    target,
                    &types,
                    span(),
                    &mut ctx,
                    "test target",
                    false
                ),
                "`null` written into a target that allows `null` must be accepted ({nullish:?})"
            );
            assert!(ctx.diagnostics().is_empty(), "{:?}", ctx.diagnostics());
        }
    }

    #[test]
    fn an_optional_value_needs_a_non_optional_target_check() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let optional = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::NULL_ONLY,
        });
        let value = HirExpr::Local {
            id: ts_aot_core::LocalId::from_raw(0),
            ty: optional,
            span: span(),
        };
        let mut ctx = PassContext::new();
        assert!(
            !check_nullish_write(
                &value,
                number,
                &types,
                span(),
                &mut ctx,
                "test target",
                false
            ),
            "an optional value must not be written into a non-optional target"
        );
        assert!(
            ctx.diagnostics()
                .iter()
                .any(|d| d.code.as_str() == NULLISH_NARROWING_DIAG),
            "{:?}",
            ctx.diagnostics()
        );
    }

    #[test]
    fn a_bare_nullish_literal_into_a_declaration_or_argument_is_rejected() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let mut ctx = PassContext::new();
        assert!(
            !check_nullish_write(
                &HirExpr::Null(span()),
                number,
                &types,
                span(),
                &mut ctx,
                "the annotation of `x`",
                false
            ),
            "a bare `null` literal written into a non-optional declaration/argument must be \
             rejected (it used to emit `()` where `T` is expected)"
        );
        let diag = ctx
            .diagnostics()
            .iter()
            .find(|d| d.code.as_str() == NULLISH_NARROWING_DIAG)
            .expect("expected a narrowing diagnostic");
        assert!(
            diag.message.contains("a `null` value"),
            "the message must name the literal; got: {}",
            diag.message
        );
    }

    #[test]
    fn a_bare_nullish_literal_into_a_non_optional_target_keeps_the_relaxed_path() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let mut ctx = PassContext::new();
        assert!(
            check_nullish_write(
                &HirExpr::Null(span()),
                number,
                &types,
                span(),
                &mut ctx,
                "test target",
                true
            ),
            "a bare `null` literal keeps the pre-existing relaxed E0410 warning path"
        );
        assert!(ctx.diagnostics().is_empty(), "{:?}", ctx.diagnostics());
    }

    #[test]
    fn strict_comparison_of_a_both_kinds_operand_is_rejected() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        let both = types.intern(&Type::Optional {
            inner: number,
            nullish: NullishKinds::BOTH,
        });
        let operand = HirExpr::Local {
            id: ts_aot_core::LocalId::from_raw(0),
            ty: both,
            span: span(),
        };
        let mut ctx = PassContext::new();
        assert!(
            !check_nullish_comparison(&operand, &types, &mut ctx, "==="),
            "`x === null` cannot be decided when x allows both null and undefined"
        );
        assert!(
            ctx.diagnostics()
                .iter()
                .any(|d| d.code.as_str() == NULLISH_UNDECIDABLE_DIAG),
            "{:?}",
            ctx.diagnostics()
        );
    }

    #[test]
    fn strict_comparison_of_a_single_kind_operand_is_allowed() {
        let mut types = TypeTable::new();
        let number = types.intern(&Type::F64);
        for nullish in [NullishKinds::NULL_ONLY, NullishKinds::UNDEFINED_ONLY] {
            let operand_ty = types.intern(&Type::Optional {
                inner: number,
                nullish,
            });
            let operand = HirExpr::Local {
                id: ts_aot_core::LocalId::from_raw(0),
                ty: operand_ty,
                span: span(),
            };
            let mut ctx = PassContext::new();
            assert!(
                check_nullish_comparison(&operand, &types, &mut ctx, "==="),
                "a single-kind optional can be compared strictly ({nullish:?})"
            );
            assert!(ctx.diagnostics().is_empty(), "{:?}", ctx.diagnostics());
        }
    }
}
