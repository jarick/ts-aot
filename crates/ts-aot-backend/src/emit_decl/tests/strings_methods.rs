use super::super::emit_decls;
use super::{empty_func, norm};
use ts_aot_core::{Atom, LocalId, ModuleId, NullishKinds, Type, TypeTable};
use ts_aot_ir_mir::{
    MirBlock, MirBody, MirDecl, MirExpr, MirLocalDecl, MirProgram, MirStmt, RuntimeOp,
};

fn emit_runtime_call(
    types: &mut TypeTable,
    op: RuntimeOp,
    args: Vec<MirExpr>,
    result_ty: ts_aot_core::TypeId,
) -> String {
    let dest = LocalId::from_raw(0);
    let mut prog = MirProgram::new(ModuleId::from_raw(0));
    let mut f = empty_func("call");
    f.ret = result_ty;
    f.body = MirBody {
        locals: vec![MirLocalDecl {
            id: dest,
            name: Atom::from(""),
            ty: result_ty,
            mutable: false,
            narrowed: false,
            source_name: None,
        }],
        block: MirBlock {
            stmts: vec![
                MirStmt::Runtime {
                    op,
                    args,
                    dest: Some(dest),
                    ty: result_ty,
                    target_ty: None,
                },
                MirStmt::Return(Some(MirExpr::Local(dest))),
            ],
        },
    };
    prog.push_decl(MirDecl::Function(f));
    emit_decls(&prog, types)
        .expect("the string method call must emit")
        .to_string()
}

#[test]
fn substring_with_an_undefined_index_emits_zero_instead_of_a_unit_cast() {
    let mut types = TypeTable::new();
    let string_ty = types.intern(&Type::String);
    let i64_ty = types.intern(&Type::I64);
    let s = emit_runtime_call(
        &mut types,
        RuntimeOp::StringSubstring,
        vec![
            MirExpr::String {
                id: Atom::from("abc"),
                ty: string_ty,
            },
            MirExpr::Unit,
            MirExpr::Int {
                value: i128::from(i64::MAX),
                ty: i64_ty,
            },
        ],
        string_ty,
    );
    let compact = norm(&s);
    assert!(
        compact.contains("__ts_aot_string_substring_utf16"),
        "the call must reach the substring helper, got: {s}"
    );
    assert!(
        compact.contains("0_i64"),
        "an undefined start index must lower to JavaScript's ToInteger default 0, got: {s}"
    );
    assert!(
        !compact.contains("(()asi64)"),
        "an undefined start index must not be cast out of `()`, got: {s}"
    );
}

#[test]
fn optional_end_index_maps_none_to_the_string_length() {
    let mut types = TypeTable::new();
    let string_ty = types.intern(&Type::String);
    let i64_ty = types.intern(&Type::I64);
    let f64_ty = types.intern(&Type::F64);
    let optional_ty = types.intern(&Type::Optional {
        inner: f64_ty,
        nullish: NullishKinds::UNDEFINED_ONLY,
    });
    let dest = LocalId::from_raw(0);
    let arg = LocalId::from_raw(1);
    let mut prog = MirProgram::new(ModuleId::from_raw(0));
    let mut f = empty_func("call");
    f.ret = string_ty;
    f.body = MirBody {
        locals: vec![
            MirLocalDecl {
                id: dest,
                name: Atom::from(""),
                ty: string_ty,
                mutable: false,
                narrowed: false,
                source_name: None,
            },
            MirLocalDecl {
                id: arg,
                name: Atom::from("i"),
                ty: optional_ty,
                mutable: false,
                narrowed: false,
                source_name: None,
            },
        ],
        block: MirBlock {
            stmts: vec![
                MirStmt::Let {
                    local: arg,
                    ty: optional_ty,
                    init: None,
                    mutable: false,
                },
                MirStmt::Runtime {
                    op: RuntimeOp::StringSubstring,
                    args: vec![
                        MirExpr::String {
                            id: Atom::from("abc"),
                            ty: string_ty,
                        },
                        MirExpr::Int {
                            value: 1,
                            ty: i64_ty,
                        },
                        MirExpr::Local(arg),
                    ],
                    dest: Some(dest),
                    ty: string_ty,
                    target_ty: None,
                },
                MirStmt::Return(Some(MirExpr::Local(dest))),
            ],
        },
    };
    prog.push_decl(MirDecl::Function(f));
    let s = emit_decls(&prog, &types)
        .expect("the optional end substring call must emit")
        .to_string();
    let compact = norm(&s);
    assert!(
        compact.contains("Option::None=>i64::MAX"),
        "an optional end position must map None to the string length sentinel, got: {s}"
    );
}

#[test]
fn symbol_search_string_emits_the_tostring_type_error() {
    let mut types = TypeTable::new();
    let string_ty = types.intern(&Type::String);
    let symbol_ty = types.intern(&Type::Symbol);
    let i64_ty = types.intern(&Type::I64);
    let dest = LocalId::from_raw(0);
    let sym = LocalId::from_raw(1);
    let mut prog = MirProgram::new(ModuleId::from_raw(0));
    let mut f = empty_func("call");
    f.ret = i64_ty;
    f.body = MirBody {
        locals: vec![
            MirLocalDecl {
                id: dest,
                name: Atom::from(""),
                ty: i64_ty,
                mutable: false,
                narrowed: false,
                source_name: None,
            },
            MirLocalDecl {
                id: sym,
                name: Atom::from("sym"),
                ty: symbol_ty,
                mutable: false,
                narrowed: false,
                source_name: None,
            },
        ],
        block: MirBlock {
            stmts: vec![
                MirStmt::Let {
                    local: sym,
                    ty: symbol_ty,
                    init: None,
                    mutable: false,
                },
                MirStmt::Runtime {
                    op: RuntimeOp::StringIndexOf,
                    args: vec![
                        MirExpr::String {
                            id: Atom::from("abc"),
                            ty: string_ty,
                        },
                        MirExpr::Local(sym),
                        MirExpr::Int {
                            value: 0,
                            ty: i64_ty,
                        },
                    ],
                    dest: Some(dest),
                    ty: i64_ty,
                    target_ty: None,
                },
                MirStmt::Return(Some(MirExpr::Local(dest))),
            ],
        },
    };
    prog.push_decl(MirDecl::Function(f));
    let s = emit_decls(&prog, &types)
        .expect("a Symbol search string must emit its TypeError")
        .to_string();
    let compact = norm(&s);
    assert!(
        compact.contains("CannotconvertaSymbolvaluetoastring"),
        "a Symbol string argument must throw the ToString TypeError, got: {s}"
    );
}

#[test]
fn normalize_and_locale_with_an_undefined_optional_use_the_omitted_defaults() {
    let mut types = TypeTable::new();
    let string_ty = types.intern(&Type::String);
    let normalize = emit_runtime_call(
        &mut types,
        RuntimeOp::StringNormalize,
        vec![
            MirExpr::String {
                id: Atom::from("e"),
                ty: string_ty,
            },
            MirExpr::Unit,
        ],
        string_ty,
    );
    let compact = norm(&normalize);
    assert!(
        compact.contains("__ts_aot_string_normalize")
            && compact.contains("JsString::from(\"NFC\")"),
        "an undefined normalize form must default to NFC, got: {normalize}"
    );
    let locale = emit_runtime_call(
        &mut types,
        RuntimeOp::StringToLocaleUpperCase,
        vec![
            MirExpr::String {
                id: Atom::from("i"),
                ty: string_ty,
            },
            MirExpr::Unit,
        ],
        string_ty,
    );
    let compact = norm(&locale);
    assert!(
        compact.contains("__ts_aot_string_to_locale_upper_case")
            && compact.contains("JsString::from(\"und\")"),
        "an undefined locale must default to the runtime's unknown locale, got: {locale}"
    );
}
