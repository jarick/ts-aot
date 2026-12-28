use super::super::emit_decls;
use super::{empty_func, norm};
use crate::BackendError;
use ts_aot_core::{Atom, LocalId, ModuleId, Type, TypeId, TypeTable};
use ts_aot_ir_mir::{
    MirBlock, MirBody, MirDecl, MirExpr, MirLocalDecl, MirParam, MirProgram, MirStmt, RuntimeOp,
};

fn weak_ref_new_emission(types: &mut TypeTable, target: TypeId) -> Result<String, BackendError> {
    let weakref_ty = types.intern(&Type::WeakRef { target });
    let source = LocalId::from_raw(0);
    let dest = LocalId::from_raw(1);
    let mut prog = MirProgram::new(ModuleId::from_raw(0));
    let mut f = empty_func("hold");
    f.ret = weakref_ty;
    f.params = vec![MirParam {
        id: source,
        name: Atom::from("target"),
        ty: target,
        rest: false,
        source_name: None,
    }];
    f.body = MirBody {
        locals: vec![MirLocalDecl {
            id: dest,
            name: Atom::from(""),
            ty: weakref_ty,
            mutable: false,
            narrowed: false,
            source_name: None,
        }],
        block: MirBlock {
            stmts: vec![
                MirStmt::Runtime {
                    op: RuntimeOp::WeakRefNew,
                    args: vec![MirExpr::Local(source)],
                    dest: Some(dest),
                    ty: weakref_ty,
                    target_ty: None,
                },
                MirStmt::Return(Some(MirExpr::Local(dest))),
            ],
        },
    };
    prog.push_decl(MirDecl::Function(f));
    Ok(emit_decls(&prog, types)?.to_string())
}

fn weak_set_add_emission(types: &mut TypeTable, key_ty: TypeId) -> Result<String, BackendError> {
    let weakset_ty = types.intern(&Type::WeakSet { key: key_ty });
    let receiver = LocalId::from_raw(0);
    let key = LocalId::from_raw(1);
    let dest = LocalId::from_raw(2);
    let mut prog = MirProgram::new(ModuleId::from_raw(0));
    let mut f = empty_func("add");
    f.ret = weakset_ty;
    f.params = vec![
        MirParam {
            id: receiver,
            name: Atom::from("ws"),
            ty: weakset_ty,
            rest: false,
            source_name: None,
        },
        MirParam {
            id: key,
            name: Atom::from("key"),
            ty: key_ty,
            rest: false,
            source_name: None,
        },
    ];
    f.body = MirBody {
        locals: vec![MirLocalDecl {
            id: dest,
            name: Atom::from(""),
            ty: weakset_ty,
            mutable: false,
            narrowed: false,
            source_name: None,
        }],
        block: MirBlock {
            stmts: vec![
                MirStmt::Runtime {
                    op: RuntimeOp::WeakSetAdd,
                    args: vec![MirExpr::Local(receiver), MirExpr::Local(key)],
                    dest: Some(dest),
                    ty: weakset_ty,
                    target_ty: None,
                },
                MirStmt::Return(Some(MirExpr::Local(dest))),
            ],
        },
    };
    prog.push_decl(MirDecl::Function(f));
    Ok(emit_decls(&prog, types)?.to_string())
}

#[test]
fn weak_ref_retains_an_array_target_as_an_object() {
    let mut types = TypeTable::new();
    let f64_ty = types.intern(&Type::F64);
    let arr_ty = types.intern(&Type::Array { element: f64_ty });
    let s = weak_ref_new_emission(&mut types, arr_ty).expect("an array is a valid WeakRef target");
    let compact = norm(&s);
    assert!(
        compact.contains("WeakRefTarget::Object"),
        "a WeakRef over an array must retain the target as an object, got: {s}"
    );
    assert!(
        compact.contains("WeakRefHandle<ts_aot_runtime::Array<'a,f64>>"),
        "the WeakRef handle must be generic over the array target type, got: {s}"
    );
    assert!(
        !compact.contains("WeakRefTarget::Primitive"),
        "an array is a valid JavaScript weak target and must not be emitted as a primitive, got: {s}"
    );
}

#[test]
fn weak_ref_retains_function_promise_and_handle_targets_as_objects() {
    let mut types = TypeTable::new();
    let f64_ty = types.intern(&Type::F64);
    let fn_ty = types.intern(&Type::Fn {
        params: Vec::new(),
        optional: Vec::new(),
        ret: f64_ty,
        err: None,
        variadic: false,
    });
    let promise_ty = types.intern(&Type::Promise {
        ok: f64_ty,
        err: None,
    });
    let array_buffer_ty = types.intern(&Type::ArrayBuffer);
    let typed_array_ty = types.intern(&Type::Uint8Array);
    let weak_set_ty = types.intern(&Type::WeakSet { key: f64_ty });
    let targets = [
        fn_ty,
        promise_ty,
        array_buffer_ty,
        typed_array_ty,
        weak_set_ty,
    ];
    for target in targets {
        let s = weak_ref_new_emission(&mut types, target)
            .expect("functions, promises, and runtime handles are valid WeakRef targets");
        let compact = norm(&s);
        assert!(
            compact.contains("WeakRefTarget::Object"),
            "a WeakRef over a function, promise, or runtime handle must retain the target as an \
             object, got: {s}"
        );
        assert!(
            !compact.contains("WeakRefTarget::Primitive"),
            "a function, promise, or runtime handle is a valid JavaScript weak target and must \
             not be emitted as a primitive, got: {s}"
        );
    }
}

#[test]
fn weak_ref_rejects_a_date_target_instead_of_emitting_a_primitive() {
    let mut types = TypeTable::new();
    let date_ty = types.intern(&Type::Date);
    let err = weak_ref_new_emission(&mut types, date_ty).expect_err(
        "a Date is represented as a number in this target, so its object identity cannot be \
         tracked; the backend must reject it instead of emitting a primitive weak target",
    );
    let message = err.to_string();
    assert!(
        message.contains("WeakRef target") && message.contains("identity-bearing"),
        "the rejection must explain the missing identity-bearing representation, got: {message}"
    );
}

#[test]
fn weak_set_accepts_an_array_key_as_an_object() {
    let mut types = TypeTable::new();
    let f64_ty = types.intern(&Type::F64);
    let arr_ty = types.intern(&Type::Array { element: f64_ty });
    let s = weak_set_add_emission(&mut types, arr_ty).expect("an array is a valid WeakSet key");
    let compact = norm(&s);
    assert!(
        compact.contains("WeakSetKey")
            && compact.contains("liveness:")
            && compact.contains(".identity()"),
        "a WeakSet over an array must track the key as an object by the array handle identity, got: {s}"
    );
    assert!(
        !compact.contains("let_=&(key)"),
        "an array key must use the object identity path, not the primitive fallback, got: {s}"
    );
}

#[test]
fn weak_set_rejects_a_date_key_instead_of_emitting_a_primitive() {
    let mut types = TypeTable::new();
    let date_ty = types.intern(&Type::Date);
    let err = weak_set_add_emission(&mut types, date_ty).expect_err(
        "a Date is represented as a number in this target, so its object identity cannot be \
         tracked; the backend must reject it instead of emitting a primitive weak key",
    );
    let message = err.to_string();
    assert!(
        message.contains("WeakSet key") && message.contains("identity-bearing"),
        "the rejection must explain the missing identity-bearing representation, got: {message}"
    );
}
