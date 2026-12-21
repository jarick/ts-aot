use super::common::*;

#[test]
fn convert_program_empty_keeps_module() {
    let hir = empty_hir();
    let mut cx = ctx();
    let mir = convert_program(&hir, &mut empty_types(), &mut cx);
    assert_eq!(mir.module, hir.module);
    assert_eq!(mir.decl_count(), 0);
}

#[test]
fn convert_program_assigns_distinct_function_ids() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    for i in 0..3 {
        prog.push_decl(HirDecl::Function(HirFunction {
            name: Atom::from(format!("fn{}", i)),
            params: Vec::new(),
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        }));
    }
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let functions: Vec<_> = mir.functions().collect();
    assert_eq!(functions.len(), 3);
    let ids: std::collections::HashSet<_> = functions.iter().map(|f| f.id).collect();
    assert_eq!(
        ids.len(),
        3,
        "FunctionIds must be distinct across top-level decls"
    );
}

#[test]
fn convert_program_resolves_indirect_global_callee_to_function_id() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("callee"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Return { value: None }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("caller"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Expr {
            expr: HirExpr::Call {
                callee: HirCallee::Indirect(Box::new(HirExpr::Global {
                    name: Atom::new_inline("callee"),
                    ty: unit_ty(),

                    span: Span::default(),
                })),
                args: Vec::new(),
                ty: unit_ty(),
                type_args: vec![],

                span: Span::default(),
            },
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let p0005: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.code.as_str() == "P0005")
        .collect();
    assert!(
        p0005.is_empty(),
        "expected no P0005 (indirect callee) errors, got {}: {:?}",
        p0005.len(),
        p0005
    );
    let caller = mir
        .functions()
        .find(|f| f.name == Atom::new_inline("caller"))
        .expect("caller function present in MIR");
    let stmt = caller
        .body
        .block
        .stmts
        .first()
        .expect("caller has at least one stmt");
    let MirStmt::Expr(MirExpr::Call { callee, .. }) = stmt else {
        panic!("expected MirStmt::Expr(MirExpr::Call), got {stmt:?}");
    };
    assert_eq!(
        *callee,
        FunctionId::from_raw(0),
        "caller's call to global 'callee' must resolve to FunctionId::from_raw(0); got {callee:?}"
    );
}

#[test]
fn convert_program_assigns_distinct_struct_ids() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    for i in 0..2 {
        prog.push_decl(HirDecl::Class(HirClass {
            name: Atom::from(format!("cls{}", i)),
            ty: TypeId::from_raw(100 + i),
            fields: vec![HirField {
                name: Atom::from(format!("f{}", i)),
                ty: unit_ty(),
                declare: false,
                inferred: true,
            }],
            methods: Vec::new(),
            extends: None,
            type_params: Vec::new(),
            ..Default::default()
        }));
    }
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let structs: Vec<_> = mir.structs().collect();
    assert_eq!(structs.len(), 2);
    let ids: std::collections::HashSet<_> = structs.iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), 2, "StructIds must be distinct across classes");
}

#[test]
fn convert_program_struct_id_consistent_across_functions_for_same_type() {
    let shared_ty = TypeId::from_raw(99);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    let make_fn = |name: u32, ty: TypeId| HirFunction {
        name: Atom::from(format!("f{}", name)),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Return {
            value: Some(HirExpr::StructLiteral {
                ty,
                fields: Vec::new(),

                span: Span::default(),
            }),
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    };
    prog.push_decl(HirDecl::Function(make_fn(1, shared_ty)));
    prog.push_decl(HirDecl::Function(make_fn(2, shared_ty)));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let mut struct_literal_ids: Vec<ts_aot_core::StructId> = Vec::new();
    for func in mir.functions() {
        for s in &func.body.block.stmts {
            let sl = match s {
                MirStmt::Return(Some(MirExpr::StructLiteral { struct_id, .. })) => Some(*struct_id),
                MirStmt::Expr(MirExpr::StructLiteral { struct_id, .. }) => Some(*struct_id),
                _ => None,
            };
            if let Some(id) = sl {
                struct_literal_ids.push(id);
            }
        }
    }
    assert_eq!(
        struct_literal_ids.len(),
        2,
        "expected 2 StructLiteral exprs, got {struct_literal_ids:?}"
    );
    assert_eq!(
        struct_literal_ids[0], struct_literal_ids[1],
        "same HIR TypeId must yield same MIR StructId across functions (got {:?})",
        struct_literal_ids
    );
}

#[test]
fn convert_program_class_methods_use_method_function_kind() {
    use ts_aot_ir_hir::{HirClass, HirParam};
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("42"),
        ty: TypeId::from_raw(4242),
        fields: Vec::new(),
        methods: vec![HirFunction {
            name: Atom::new_inline("100"),
            params: vec![
                HirParam {
                    optional: false,
                    id: ts_aot_core::LocalId::from_raw(0),
                    name: Atom::new_inline("this"),
                    ty: unit_ty(),
                    rest: false,
                },
                HirParam {
                    optional: false,
                    id: ts_aot_core::LocalId::from_raw(1),
                    name: Atom::new_inline("200"),
                    ty: unit_ty(),
                    rest: false,
                },
            ],
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        }],
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let struct_decl = mir.structs().next().expect("expected one struct");
    let expected_owner = struct_decl.id;
    assert_eq!(struct_decl.methods.len(), 1);
    let method = &struct_decl.methods[0];
    let (owner, self_param) = match method.kind {
        FunctionKind::Method { owner, self_param } => (owner, self_param),
        ref other => panic!("expected FunctionKind::Method, got {other:?}"),
    };
    assert_eq!(
        owner, expected_owner,
        "Method.owner must match owning struct"
    );
    assert_eq!(
        self_param, method.params[0].id,
        "Method.self_param must be the first param's LocalId"
    );
}

#[test]
fn convert_program_overloaded_constructors_do_not_collide() {
    use ts_aot_ir_hir::{HirClass, HirParam};
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("Date_"),
        ty: TypeId::from_raw(4242),
        fields: vec![],
        methods: vec![
            HirFunction {
                name: Atom::new_inline("constructor"),
                params: vec![HirParam {
                    optional: false,
                    id: ts_aot_core::LocalId::from_raw(0),
                    name: Atom::new_inline("this"),
                    ty: unit_ty(),
                    rest: false,
                }],
                ret: unit_ty(),
                throws: None,
                body: vec![HirStmt::Return { value: None }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            },
            HirFunction {
                name: Atom::new_inline("constructor"),
                params: vec![
                    HirParam {
                        optional: false,
                        id: ts_aot_core::LocalId::from_raw(1),
                        name: Atom::new_inline("this"),
                        ty: unit_ty(),
                        rest: false,
                    },
                    HirParam {
                        optional: false,
                        id: ts_aot_core::LocalId::from_raw(2),
                        name: Atom::new_inline("v"),
                        ty: unit_ty(),
                        rest: false,
                    },
                ],
                ret: unit_ty(),
                throws: None,
                body: vec![HirStmt::Return { value: None }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            },
        ],
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    assert!(
        !cx.has_errors(),
        "overloaded ctors must not emit E0503 collision, got: {:?}",
        cx.diagnostics()
    );
    let struct_decl = mir.structs().next().expect("expected one struct");
    assert_eq!(
        struct_decl.methods.len(),
        2,
        "both constructor overloads must be kept: {:?}",
        struct_decl
            .methods
            .iter()
            .map(|m| &m.name)
            .collect::<Vec<_>>()
    );
    let names: Vec<_> = struct_decl
        .methods
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert!(
        names[0] != names[1],
        "constructor overloads must get distinct MIR names, got {names:?}"
    );
    for m in &struct_decl.methods {
        assert!(
            matches!(m.kind, FunctionKind::Constructor { .. }),
            "a constructor emits with the `Constructor` kind so the backend takes the receiver by \
             mutable reference (`&mut self`) and `new` can invoke it, got {:?}",
            m.kind
        );
    }
}

#[test]
fn convert_program_class_struct_id_shared_with_new_and_struct_literal() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let class_ty = TypeId::from_raw(7777);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("1"),
        ty: class_ty,
        fields: vec![HirField {
            name: Atom::new_inline("10"),
            ty: unit_ty(),
            declare: false,
            inferred: true,
        }],
        methods: Vec::new(),
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("2"),
        params: Vec::new(),
        ret: class_ty,
        throws: None,
        body: vec![
            HirStmt::Expr {
                expr: HirExpr::New {
                    callee: Box::new(HirExpr::Global {
                        name: Atom::new_inline("1"),
                        ty: class_ty,

                        span: Span::default(),
                    }),
                    args: Vec::new(),
                    ty: class_ty,

                    span: Span::default(),
                },
            },
            HirStmt::Return {
                value: Some(HirExpr::StructLiteral {
                    ty: class_ty,
                    fields: vec![(FieldId::from_raw(0), int_lit(1))],

                    span: Span::default(),
                }),
            },
        ],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let struct_decl = mir.structs().next().expect("expected one struct");
    let class_struct_id = struct_decl.id;
    let mut new_id: Option<ts_aot_core::StructId> = None;
    let mut literal_id: Option<ts_aot_core::StructId> = None;
    let mut new_seen = false;
    for func in mir.functions() {
        for s in &func.body.block.stmts {
            if let MirStmt::Let {
                init: Some(MirExpr::StructLiteral { struct_id, .. }),
                ..
            } = s
                && !new_seen
            {
                new_id = Some(*struct_id);
                new_seen = true;
            }
            if let MirStmt::Return(Some(MirExpr::StructLiteral { struct_id, .. })) = s {
                literal_id = Some(*struct_id);
            }
        }
    }
    let new_id = new_id.expect("expected New expression to lower");
    let literal_id = literal_id.expect("expected StructLiteral expression to lower");
    assert_eq!(
        new_id, class_struct_id,
        "new Foo() must use class's StructId"
    );
    assert_eq!(
        literal_id, class_struct_id,
        "StructLiteral with class TypeId must use class's StructId"
    );
}

#[test]
fn convert_program_class_struct_id_shared_even_when_function_decl_comes_first() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let class_ty = TypeId::from_raw(8888);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("2"),
        params: Vec::new(),
        ret: class_ty,
        throws: None,
        body: vec![HirStmt::Expr {
            expr: HirExpr::New {
                callee: Box::new(HirExpr::Global {
                    name: Atom::new_inline("1"),
                    ty: class_ty,

                    span: Span::default(),
                }),
                args: Vec::new(),
                ty: class_ty,

                span: Span::default(),
            },
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("1"),
        ty: class_ty,
        fields: vec![HirField {
            name: Atom::new_inline("10"),
            ty: unit_ty(),
            declare: false,
            inferred: true,
        }],
        methods: Vec::new(),
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let struct_decl = mir.structs().next().expect("expected one struct");
    let class_struct_id = struct_decl.id;
    let func = mir.functions().next().expect("expected one function");
    let mut found_new_id: Option<ts_aot_core::StructId> = None;
    for s in &func.body.block.stmts {
        if let MirStmt::Let {
            init: Some(MirExpr::StructLiteral { struct_id, .. }),
            ..
        } = s
        {
            found_new_id = Some(*struct_id);
        }
    }
    let new_id = found_new_id.expect("expected New expression to lower");
    assert_eq!(
        new_id, class_struct_id,
        "new Foo() must use class's StructId even when class decl follows function decl"
    );
}

#[test]
fn convert_program_preserves_import_module_path_from_atom() {
    use ts_aot_ir_hir::{HirExport, HirImport};
    let module_id = Atom::new_inline("./other");
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.imports.push(HirImport {
        module: module_id,
        name: Atom::new_inline("7"),
        alias: None,
    });
    prog.exports.push(HirExport {
        name: Atom::new_inline("9"),
        alias: None,
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    assert_eq!(mir.imports.len(), 1);
    assert_eq!(mir.imports[0].module, "./other");
    assert_eq!(mir.imports[0].symbol, Atom::new_inline("7"));
    assert_eq!(mir.exports.len(), 1);
    assert_eq!(mir.exports[0].symbol, Atom::new_inline("9"));
}

#[test]
fn convert_program_class_method_with_no_params_is_static() {
    use ts_aot_ir_hir::HirClass;
    let class_ty = TypeId::from_raw(5555);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("1"),
        ty: class_ty,
        fields: Vec::new(),
        methods: vec![HirFunction {
            name: Atom::new_inline("100"),
            params: Vec::new(),
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        }],
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let struct_decl = mir.structs().next().expect("expected one struct");
    assert_eq!(struct_decl.methods.len(), 1);
    assert!(
        matches!(struct_decl.methods[0].kind, FunctionKind::Plain),
        "method without a `this` parameter must be lowered as a static Plain method, got {:?}",
        struct_decl.methods[0].kind
    );
}

#[test]
fn convert_program_exported_function_uses_atom_name_as_export_name() {
    let name_id = Atom::new_inline("render");
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: name_id,
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Return { value: None }],
        is_async: false,
        is_generator: false,
        is_exported: true,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let func = mir.functions().next().expect("expected one function");
    assert_eq!(
        func.export_name.as_deref(),
        Some("render"),
        "export_name must come from the function name (Atom), not FunctionId"
    );
}

#[test]
fn convert_program_resolves_field_id_for_non_first_field() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let class_ty = TypeId::from_raw(7777);
    let field_a_ty = TypeId::from_raw(8888);
    let field_b_ty = TypeId::from_raw(8889);
    let field_c_ty = TypeId::from_raw(8890);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("Foo"),
        ty: class_ty,
        fields: vec![
            HirField {
                name: Atom::new_inline("a"),
                ty: field_a_ty,
                declare: false,
                inferred: true,
            },
            HirField {
                name: Atom::new_inline("b"),
                ty: field_b_ty,
                declare: false,
                inferred: true,
            },
            HirField {
                name: Atom::new_inline("c"),
                ty: field_c_ty,
                declare: false,
                inferred: true,
            },
        ],
        methods: Vec::new(),
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("getB"),
        params: vec![HirParam {
            optional: false,
            id: ts_aot_core::LocalId::from_raw(0),
            name: Atom::new_inline("o"),
            ty: class_ty,
            rest: false,
        }],
        ret: field_b_ty,
        throws: None,
        body: vec![HirStmt::Return {
            value: Some(HirExpr::Field {
                owner: Box::new(HirExpr::Local {
                    id: LocalId::from_raw(0),
                    ty: class_ty,

                    span: Span::default(),
                }),
                field: FieldId::from_raw(0),
                field_name: Atom::new_inline("b"),
                ty: field_b_ty,

                span: Span::default(),
            }),
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let func = mir.functions().next().expect("expected one function");
    let ret = match &func.body.block.stmts[0] {
        MirStmt::Return(Some(v)) => v,
        other => panic!("expected Return, got {other:?}"),
    };
    let MirExpr::Field { field, .. } = ret else {
        panic!("expected MirExpr::Field, got {ret:?}");
    };
    assert_eq!(
        *field,
        FieldId::from_raw(1),
        "field `b` must resolve to its post-flatten index in the class, not the placeholder 0"
    );
}

#[test]
fn convert_program_resolves_field_id_after_lower_classes_flatten() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let parent_ty = TypeId::from_raw(100);
    let child_ty = TypeId::from_raw(200);
    let parent_field_ty = TypeId::from_raw(101);
    let child_field_ty = TypeId::from_raw(201);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("Parent"),
        ty: parent_ty,
        fields: vec![HirField {
            name: Atom::new_inline("p"),
            ty: parent_field_ty,
            declare: false,
            inferred: true,
        }],
        methods: Vec::new(),
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("Child"),
        ty: child_ty,
        fields: vec![HirField {
            name: Atom::new_inline("c"),
            ty: child_field_ty,
            declare: false,
            inferred: true,
        }],
        methods: Vec::new(),
        extends: Some(Atom::new_inline("Parent")),
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("getC"),
        params: vec![HirParam {
            optional: false,
            id: ts_aot_core::LocalId::from_raw(0),
            name: Atom::new_inline("o"),
            ty: child_ty,
            rest: false,
        }],
        ret: child_field_ty,
        throws: None,
        body: vec![HirStmt::Return {
            value: Some(HirExpr::Field {
                owner: Box::new(HirExpr::Local {
                    id: LocalId::from_raw(0),
                    ty: child_ty,

                    span: Span::default(),
                }),
                field: FieldId::from_raw(0),
                field_name: Atom::new_inline("c"),
                ty: child_field_ty,

                span: Span::default(),
            }),
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));

    let mut cx = ctx();
    let mut types = TypeTable::new();
    lower_classes(&mut prog, &mut types, &mut cx);
    let mir = convert_program(&prog, &mut types, &mut cx);
    let func = mir.functions().next().expect("expected one function");
    let ret = match &func.body.block.stmts[0] {
        MirStmt::Return(Some(v)) => v,
        other => panic!("expected Return, got {other:?}"),
    };
    let MirExpr::Field { field, .. } = ret else {
        panic!("expected MirExpr::Field, got {ret:?}");
    };
    assert_eq!(
        *field,
        FieldId::from_raw(1),
        "post-lower_classes, Child's `c` lives at index 1 (after inherited `p`)"
    );
}

#[test]
fn convert_program_resolves_field_id_preserves_placeholder_for_unknown_field() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let class_ty = TypeId::from_raw(300);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("OnlyA"),
        ty: class_ty,
        fields: vec![HirField {
            name: Atom::new_inline("a"),
            ty: TypeId::from_raw(0),
            declare: false,
            inferred: true,
        }],
        methods: Vec::new(),
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("getMissing"),
        params: vec![HirParam {
            optional: false,
            id: ts_aot_core::LocalId::from_raw(0),
            name: Atom::new_inline("o"),
            ty: class_ty,
            rest: false,
        }],
        ret: TypeId::from_raw(0),
        throws: None,
        body: vec![HirStmt::Return {
            value: Some(HirExpr::Field {
                owner: Box::new(HirExpr::Local {
                    id: LocalId::from_raw(0),
                    ty: class_ty,

                    span: Span::default(),
                }),
                field: FieldId::from_raw(0),
                field_name: Atom::new_inline("missing"),
                ty: TypeId::from_raw(0),

                span: Span::default(),
            }),
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let func = mir.functions().next().expect("expected one function");
    let ret = match &func.body.block.stmts[0] {
        MirStmt::Return(Some(v)) => v,
        other => panic!("expected Return, got {other:?}"),
    };
    let MirExpr::Field { field, .. } = ret else {
        panic!("expected MirExpr::Field, got {ret:?}");
    };
    assert_eq!(
        *field,
        FieldId::from_raw(u32::MAX),
        "an unknown field must not resolve to a real field id of the struct"
    );
    assert!(
        cx.diagnostics().iter().any(|d| d.code.as_str() == "P0010"),
        "P0010 must be reported for an unknown field, diagnostics: {:?}",
        cx.diagnostics()
    );
}

#[test]
fn convert_program_emits_function_inside_namespace() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("outer"),
        members: vec![HirDecl::Function(HirFunction {
            name: Atom::new_inline("nested_fn"),
            params: Vec::new(),
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        })],
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let names: Vec<_> = mir
        .functions()
        .map(|f| f.name.as_str().to_owned())
        .collect();
    assert!(
        names.iter().any(|n| n == "outer::nested_fn"),
        "function inside namespace must be emitted with qualified name in MIR, got functions: {:?}",
        names
    );
    assert!(
        !names.iter().any(|n| n == "nested_fn"),
        "bare name must not be emitted for namespace-contained function, got: {:?}",
        names
    );
    assert_eq!(
        names.len(),
        1,
        "only the namespace-contained function should be emitted, got: {:?}",
        names
    );
}

#[test]
fn convert_program_qualifies_nested_namespaces() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("ns1"),
        members: vec![HirDecl::Namespace {
            name: Atom::new_inline("ns2"),
            members: vec![HirDecl::Function(HirFunction {
                name: Atom::new_inline("deep_fn"),
                params: Vec::new(),
                ret: unit_ty(),
                throws: None,
                body: vec![HirStmt::Return { value: None }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            })],
        }],
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let names: Vec<_> = mir
        .functions()
        .map(|f| f.name.as_str().to_owned())
        .collect();
    assert!(
        names.iter().any(|n| n == "ns1::ns2::deep_fn"),
        "nested-namespace function must be emitted with full qualified name, got: {:?}",
        names
    );
    assert!(
        !names.iter().any(|n| n == "ns2::deep_fn"),
        "ns2::deep_fn must NOT be emitted — qualified_name must produce the full path from root, not just the parent namespace, got: {:?}",
        names
    );
    assert!(
        !names.iter().any(|n| n == "deep_fn"),
        "deep_fn must NOT be emitted bare — namespace functions must always be qualified, got: {:?}",
        names
    );
}

#[test]
fn convert_namespace_scoped_global_call_resolves_to_qualified_name() {
    let i64_ty = TypeId::from_raw(0);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("outer"),
        members: vec![
            HirDecl::Function(HirFunction {
                name: Atom::new_inline("g"),
                params: Vec::new(),
                ret: i64_ty,
                throws: None,
                body: vec![HirStmt::Expr {
                    expr: HirExpr::Int(42, Span::default()),
                }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            }),
            HirDecl::Function(HirFunction {
                name: Atom::new_inline("main"),
                params: Vec::new(),
                ret: i64_ty,
                throws: None,
                body: vec![HirStmt::Return {
                    value: Some(HirExpr::Call {
                        callee: HirCallee::Indirect(Box::new(HirExpr::Global {
                            name: Atom::new_inline("g"),
                            ty: i64_ty,

                            span: Span::default(),
                        })),
                        args: Vec::new(),
                        ty: i64_ty,
                        type_args: vec![],

                        span: Span::default(),
                    }),
                }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            }),
        ],
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let p0005: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.code.as_str() == "P0005")
        .collect();
    assert!(
        p0005.is_empty(),
        "indirect call to namespace-scoped `outer.g()` from inside the namespace must NOT \
         emit P0005 (placeholder-resolution warning); got {} diagnostics: {:?}",
        p0005.len(),
        p0005
    );
    let functions: Vec<_> = mir.functions().collect();
    let outer_g = functions
        .iter()
        .find(|f| f.name == Atom::new_inline("outer::g"))
        .expect("MIR must contain function `outer::g` with the namespace-qualified name");
    let outer_g_id = outer_g.id;
    let outer_main = functions
        .iter()
        .find(|f| f.name == Atom::new_inline("outer::main"))
        .expect("MIR must contain function `outer::main` with the namespace-qualified name");
    let main_stmt = outer_main
        .body
        .block
        .stmts
        .first()
        .expect("main has at least one stmt");
    let MirStmt::Return(Some(MirExpr::Call { callee, .. })) = main_stmt else {
        panic!("expected MirStmt::Return(Some(MirExpr::Call {{..}})), got {main_stmt:?}");
    };
    assert_eq!(
        *callee, outer_g_id,
        "namespace-scoped indirect call `outer.g()` from `outer.main` must resolve to \
         FunctionId of `outer::g` (qualified), not a bare `g` lookup. \
         bare-name `g` is not in the name_to_function map (only `outer::g` is), so a \
         bare lookup would have produced PLACEHOLDER_FUNCTION; the qualified lookup must win."
    );
    let bare_g: Vec<_> = functions
        .iter()
        .filter(|f| f.name == Atom::new_inline("g"))
        .collect();
    assert!(
        bare_g.is_empty(),
        "no bare `g` function should be emitted; the only MIR function for `g` is `outer::g`. \
         found: {bare_g:?}"
    );
}

#[test]
fn convert_program_emits_collision_diagnostic_for_namespace_path_collision() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("a"),
        members: vec![HirDecl::Namespace {
            name: Atom::new_inline("b"),
            members: vec![HirDecl::Function(HirFunction {
                name: Atom::new_inline("c"),
                params: Vec::new(),
                ret: unit_ty(),
                throws: None,
                body: vec![HirStmt::Return { value: None }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            })],
        }],
    });
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("a::b"),
        members: vec![HirDecl::Function(HirFunction {
            name: Atom::new_inline("c"),
            params: Vec::new(),
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        })],
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let e0503: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.severity == ts_aot_core::Severity::Error && d.code.as_str() == "E0503")
        .collect();
    assert_eq!(
        e0503.len(),
        1,
        "expected exactly one E0503 collision diagnostic, got diagnostics: {:?}",
        cx.diagnostics()
    );
    let d = e0503[0];
    assert!(
        d.message.contains("a::b::c"),
        "E0503 must include the colliding qualified name `a::b::c`, got: {:?}",
        d.message
    );
    assert!(
        d.message.contains("namespace path collision"),
        "E0503 must identify the failure mode, got: {:?}",
        d.message
    );
    assert!(
        d.message.contains("rename"),
        "E0503 must suggest renaming a namespace, got: {:?}",
        d.message
    );
    let functions: Vec<_> = mir.functions().collect();
    let names: Vec<String> = functions
        .iter()
        .map(|f| f.name.as_str().to_owned())
        .collect();
    assert!(
        names.iter().any(|n| n == "a::b::c"),
        "the non-colliding first declaration must be emitted with qualified name `a::b::c`, got: {:?}",
        names
    );
    assert_eq!(
        functions.len(),
        1,
        "exactly one function must be emitted (the colliding one is skipped), got: {:?}",
        names
    );
}

#[test]
fn convert_program_emits_collision_diagnostic_for_two_functions_in_namespace() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("ns"),
        members: vec![
            HirDecl::Function(HirFunction {
                name: Atom::new_inline("f"),
                params: Vec::new(),
                ret: unit_ty(),
                throws: None,
                body: vec![HirStmt::Return { value: None }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            }),
            HirDecl::Function(HirFunction {
                name: Atom::new_inline("f"),
                params: Vec::new(),
                ret: unit_ty(),
                throws: None,
                body: vec![HirStmt::Return { value: None }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            }),
        ],
    });
    let mut cx = ctx();
    let _mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let e0503: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.severity == ts_aot_core::Severity::Error && d.code.as_str() == "E0503")
        .collect();
    assert_eq!(
        e0503.len(),
        1,
        "expected exactly one E0503 collision diagnostic for two same-name functions in the same namespace, got diagnostics: {:?}",
        cx.diagnostics()
    );
    let d = e0503[0];
    assert!(
        d.message.contains("ns::f"),
        "E0503 must include the colliding qualified name `ns::f`, got: {:?}",
        d.message
    );
    assert!(
        d.message.contains("namespace path collision"),
        "E0503 must identify the failure mode, got: {:?}",
        d.message
    );
    assert!(
        d.message.contains("rename"),
        "E0503 must suggest renaming one of the colliding declarations, got: {:?}",
        d.message
    );
}

#[test]
fn convert_program_resolves_ancestor_namespace_function_from_descendant() {
    let i64_ty = TypeId::from_raw(0);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("ns1"),
        members: vec![
            HirDecl::Function(HirFunction {
                name: Atom::new_inline("foo"),
                params: Vec::new(),
                ret: i64_ty,
                throws: None,
                body: vec![HirStmt::Expr {
                    expr: HirExpr::Int(42, Span::default()),
                }],
                is_async: false,
                is_generator: false,
                is_exported: false,
                type_params: Vec::new(),
                async_info: None,
            }),
            HirDecl::Namespace {
                name: Atom::new_inline("ns2"),
                members: vec![HirDecl::Function(HirFunction {
                    name: Atom::new_inline("caller"),
                    params: Vec::new(),
                    ret: i64_ty,
                    throws: None,
                    body: vec![HirStmt::Return {
                        value: Some(HirExpr::Call {
                            callee: HirCallee::Indirect(Box::new(HirExpr::Global {
                                name: Atom::new_inline("foo"),
                                ty: i64_ty,
                                span: Span::default(),
                            })),
                            args: Vec::new(),
                            ty: i64_ty,
                            type_args: vec![],
                            span: Span::default(),
                        }),
                    }],
                    is_async: false,
                    is_generator: false,
                    is_exported: false,
                    type_params: Vec::new(),
                    async_info: None,
                })],
            },
        ],
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let p0005: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.code.as_str() == "P0005")
        .collect();
    assert!(
        p0005.is_empty(),
        "indirect call to ancestor-namespace `foo()` from `ns1::ns2::caller` must NOT emit \
         P0005 (placeholder-resolution warning); the outward namespace probe must locate \
         `ns1::foo`. Got {} diagnostics: {:?}",
        p0005.len(),
        p0005
    );
    let functions: Vec<_> = mir.functions().collect();
    let foo = functions
        .iter()
        .find(|f| f.name == Atom::new_inline("ns1::foo"))
        .expect("MIR must contain function `ns1::foo` with the namespace-qualified name");
    let foo_id = foo.id;
    let caller = functions
        .iter()
        .find(|f| f.name == Atom::new_inline("ns1::ns2::caller"))
        .expect("MIR must contain function `ns1::ns2::caller` with the namespace-qualified name");
    let stmt = caller
        .body
        .block
        .stmts
        .first()
        .expect("caller has at least one stmt");
    let MirStmt::Return(Some(MirExpr::Call { callee, .. })) = stmt else {
        panic!("expected MirStmt::Return(Some(MirExpr::Call {{..}})), got {stmt:?}");
    };
    assert_eq!(
        *callee, foo_id,
        "bare-name `foo()` called from `ns1::ns2::caller` (namespace_path=[ns1,ns2]) must \
         resolve to FunctionId of `ns1::foo` via the outward ancestor probe at depth=1. \
         Without the fix, only the full-qualified `ns1::ns2::foo` (not in name_to_function) \
         and the bare `foo` (not in name_to_function, only `ns1::foo` is) are probed, so the \
         call would fall through to PLACEHOLDER_FUNCTION. Got callee={callee:?}, expected={foo_id:?}"
    );
}

#[test]
fn convert_program_methods_of_different_classes_do_not_collide() {
    use ts_aot_ir_hir::{HirClass, HirParam};
    let class_a_ty = TypeId::from_raw(200);
    let class_b_ty = TypeId::from_raw(201);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("ns"),
        members: vec![
            HirDecl::Class(HirClass {
                name: Atom::new_inline("A"),
                ty: class_a_ty,
                fields: Vec::new(),
                methods: vec![HirFunction {
                    name: Atom::new_inline("foo"),
                    params: vec![HirParam {
                        optional: false,
                        id: ts_aot_core::LocalId::from_raw(0),
                        name: Atom::new_inline("self"),
                        ty: class_a_ty,
                        rest: false,
                    }],
                    ret: unit_ty(),
                    throws: None,
                    body: vec![HirStmt::Return { value: None }],
                    is_async: false,
                    is_generator: false,
                    is_exported: false,
                    type_params: Vec::new(),
                    async_info: None,
                }],
                extends: None,
                type_params: Vec::new(),
                ..Default::default()
            }),
            HirDecl::Class(HirClass {
                name: Atom::new_inline("B"),
                ty: class_b_ty,
                fields: Vec::new(),
                methods: vec![HirFunction {
                    name: Atom::new_inline("foo"),
                    params: vec![HirParam {
                        optional: false,
                        id: ts_aot_core::LocalId::from_raw(1),
                        name: Atom::new_inline("self"),
                        ty: class_b_ty,
                        rest: false,
                    }],
                    ret: unit_ty(),
                    throws: None,
                    body: vec![HirStmt::Return { value: None }],
                    is_async: false,
                    is_generator: false,
                    is_exported: false,
                    type_params: Vec::new(),
                    async_info: None,
                }],
                extends: None,
                type_params: Vec::new(),
                ..Default::default()
            }),
        ],
    });
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let e0503: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.code.as_str() == "E0503")
        .collect();
    assert!(
        e0503.is_empty(),
        "two classes A and B in the same namespace `ns`, each with method `foo`, must NOT \
         produce an E0503 collision; the method key must include the owning class name. \
         Got {} diagnostics: {:?}",
        e0503.len(),
        e0503
    );
    let structs: Vec<_> = mir.structs().collect();
    assert_eq!(
        structs.len(),
        2,
        "expected two structs A and B, got: {:?}",
        structs
            .iter()
            .map(|s| s.name.as_str().to_owned())
            .collect::<Vec<_>>()
    );
    let struct_a = structs
        .iter()
        .find(|s| s.name == Atom::new_inline("ns::A"))
        .expect("MIR must contain struct `ns::A`");
    let struct_b = structs
        .iter()
        .find(|s| s.name == Atom::new_inline("ns::B"))
        .expect("MIR must contain struct `ns::B`");
    assert_eq!(
        struct_a.methods.len(),
        1,
        "class A must emit its `foo` method to MIR"
    );
    assert_eq!(
        struct_b.methods.len(),
        1,
        "class B must emit its `foo` method to MIR (pre-fix bug: B's foo was skipped because \
         method_key `ns::foo` collided with A's foo)"
    );
    let a_foo_id = struct_a.methods[0].id;
    let b_foo_id = struct_b.methods[0].id;
    assert_ne!(
        a_foo_id, b_foo_id,
        "A::foo and B::foo must have distinct FunctionIds; got A::foo={a_foo_id:?}, \
         B::foo={b_foo_id:?}. Pre-fix, both mapped to `ns::foo` and the second was dropped."
    );
    let a_foo_name = struct_a.methods[0].name.as_str();
    let b_foo_name = struct_b.methods[0].name.as_str();
    assert_eq!(
        a_foo_name, "ns::A::foo",
        "A's foo method must be named `ns::A::foo` (owning class included), got `{a_foo_name}`"
    );
    assert_eq!(
        b_foo_name, "ns::B::foo",
        "B's foo method must be named `ns::B::foo` (owning class included), got `{b_foo_name}`"
    );
}

#[test]
fn convert_program_emits_collision_for_qualified_and_literal_underscore_names() {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("outer"),
        members: vec![HirDecl::Function(HirFunction {
            name: Atom::new_inline("ns_identity"),
            params: Vec::new(),
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        })],
    });
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("outer__ns_identity"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Return { value: None }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let _mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let e0503: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.severity == ts_aot_core::Severity::Error && d.code.as_str() == "E0503")
        .collect();
    assert_eq!(
        e0503.len(),
        1,
        "expected exactly one E0503 for qualified-vs-literal name collision, got: {:?}",
        cx.diagnostics()
    );
}

#[test]
fn convert_program_qualified_and_literal_underscore_names_get_distinct_mir_names_via_disambiguation()
 {
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Namespace {
        name: Atom::new_inline("outer"),
        members: vec![HirDecl::Function(HirFunction {
            name: Atom::new_inline("ns_identity"),
            params: Vec::new(),
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: true,
            type_params: Vec::new(),
            async_info: None,
        })],
    });
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("outer__ns_identity"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Return { value: None }],
        is_async: false,
        is_generator: false,
        is_exported: true,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let functions: Vec<_> = mir.functions().collect();
    assert_eq!(
        functions.len(),
        2,
        "both functions must be emitted to MIR after disambiguation, got: {:?}",
        functions
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
    );
    let ns_fn = functions
        .iter()
        .find(|f| f.name == Atom::new_inline("outer::ns_identity"))
        .expect(
            "namespace function must be emitted with its original mir_name `outer::ns_identity`",
        );
    let literal_fn = functions
        .iter()
        .find(|f| f.name == Atom::new_inline("outer__ns_identity_2"))
        .expect("literal-underscore function must be disambiguated to `outer__ns_identity_2`");
    assert_ne!(
        ns_fn.id, literal_fn.id,
        "namespace and disambiguated literal functions must have distinct FunctionIds; \
         got ns_fn.id={:?}, literal_fn.id={:?}",
        ns_fn.id, literal_fn.id
    );
    assert_eq!(
        ns_fn.export_name.as_deref(),
        Some("outer::ns_identity"),
        "namespace function's export_name must be the ORIGINAL qualified name, got: {:?}",
        ns_fn.export_name
    );
    assert_eq!(
        literal_fn.export_name.as_deref(),
        Some("outer__ns_identity"),
        "literal-underscore function's export_name must be the ORIGINAL name (NOT the \
         disambiguated `outer__ns_identity_2`) to preserve host dispatch, got: {:?}",
        literal_fn.export_name
    );
    let e0503: Vec<_> = cx
        .diagnostics()
        .iter()
        .filter(|d| d.severity == ts_aot_core::Severity::Error && d.code.as_str() == "E0503")
        .collect();
    assert_eq!(
        e0503.len(),
        1,
        "pre-assign pass must still emit exactly one E0503 collision diagnostic even though \
         the convert pass disambiguated the second function, got: {:?}",
        cx.diagnostics()
    );
}

#[test]
fn convert_program_duplicate_class_consumes_method_function_ids_for_alignment() {
    use ts_aot_ir_hir::{HirClass, HirParam};
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("Foo"),
        ty: TypeId::from_raw(100),
        fields: Vec::new(),
        methods: vec![HirFunction {
            name: Atom::new_inline("m"),
            params: vec![HirParam {
                optional: false,
                id: ts_aot_core::LocalId::from_raw(0),
                name: Atom::new_inline("x"),
                ty: unit_ty(),
                rest: false,
            }],
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        }],
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("Foo"),
        ty: TypeId::from_raw(101),
        fields: Vec::new(),
        methods: vec![HirFunction {
            name: Atom::new_inline("m"),
            params: vec![HirParam {
                optional: false,
                id: ts_aot_core::LocalId::from_raw(0),
                name: Atom::new_inline("x"),
                ty: unit_ty(),
                rest: false,
            }],
            ret: unit_ty(),
            throws: None,
            body: vec![HirStmt::Return { value: None }],
            is_async: false,
            is_generator: false,
            is_exported: false,
            type_params: Vec::new(),
            async_info: None,
        }],
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("bar"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Return { value: None }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let structs: Vec<_> = mir.structs().collect();
    assert_eq!(
        structs.len(),
        1,
        "duplicate class `Foo` must not emit a second struct; got: {:?}",
        structs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>()
    );
    let bar = mir
        .functions()
        .find(|f| f.name == Atom::new_inline("bar"))
        .expect("free function `bar` must be present in MIR after duplicate-class skip");
    assert_eq!(
        bar.id,
        FunctionId::from_raw(2),
        "FunctionId alignment must be preserved across the duplicate-class skip: \
         Foo::m consumes id 0, duplicate Foo::m's id (reserved 1 by pre_assign) must be \
         consumed by skip_class_method_ids so `bar` gets id 2. \
         Pre-fix bug: convert_decl::Class returned None without skipping the method ids, so \
         `bar` would have been allocated id 1 and the next pre-assigned declaration would \
         see a misaligned counter. Got bar.id={:?}",
        bar.id
    );
}

#[test]
fn convert_program_first_class_struct_id_starts_at_one() {
    use ts_aot_ir_hir::{HirClass, HirField};
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Class(HirClass {
        name: Atom::new_inline("K"),
        ty: TypeId::from_raw(100),
        fields: vec![HirField {
            name: Atom::new_inline("v"),
            ty: unit_ty(),
            declare: false,
            inferred: true,
        }],
        methods: Vec::new(),
        extends: None,
        type_params: Vec::new(),
        ..Default::default()
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let first = mir
        .structs()
        .next()
        .expect("program with one class must produce one MirStructDecl");
    assert_eq!(
        first.id,
        StructId::from_raw(1),
        "first user class in convert_program must be assigned StructId(1), not StructId(0) — \
         StructId(0) is reserved for the placeholder Type::Void / Type::Error path; got {:?}",
        first.id
    );
}

#[test]
fn collect_mutated_globals_covers_field_index_and_call_receivers() {
    let g_ty = TypeId::from_raw(0);
    let span = Span::default();
    let global = |name: &str| HirExpr::Global {
        name: Atom::new_inline(name),
        ty: g_ty,
        span,
    };
    let assign = |target: HirExpr| HirStmt::Expr {
        expr: HirExpr::Assignment {
            target: Box::new(target),
            value: Box::new(HirExpr::Int(1, span)),
            ty: g_ty,
            span,
        },
    };
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    for name in ["holder", "arr", "callee", "untouched"] {
        prog.push_decl(HirDecl::Global {
            name: Atom::new_inline(name),
            ty: g_ty,
            init: None,
            inferred: false,
        });
    }
    let body = vec![
        assign(HirExpr::Field {
            owner: Box::new(global("holder")),
            field: FieldId::from_raw(0),
            field_name: Atom::new_inline("x"),
            ty: g_ty,
            span,
        }),
        assign(HirExpr::Index {
            owner: Box::new(global("arr")),
            index: Box::new(HirExpr::Int(0, span)),
            ty: g_ty,
            span,
        }),
        HirStmt::Expr {
            expr: HirExpr::Call {
                callee: HirCallee::Function(FunctionId::from_raw(0)),
                args: vec![global("callee"), HirExpr::Int(1, span)],
                type_args: Vec::new(),
                ty: g_ty,
                span,
            },
        },
    ];
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("__tla_main"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body,
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    for name in ["holder", "arr", "callee"] {
        let g = mir
            .globals()
            .find(|g| g.name == Atom::new_inline(name))
            .unwrap_or_else(|| panic!("`{name}` global must be present in MIR"));
        assert!(
            g.mutable,
            "`{name}` is mutated through a field, an index or a call receiver, so it must be \
             `static mut`"
        );
    }
    let untouched = mir
        .globals()
        .find(|g| g.name == Atom::new_inline("untouched"))
        .expect("untouched global must be present in MIR");
    assert!(
        !untouched.mutable,
        "a global that is only read must stay immutable"
    );
}
#[test]
fn collect_mutated_globals_marks_direct_reassignment() {
    let g_ty = TypeId::from_raw(0);
    let mut prog = HirProgram::new(ModuleId::from_raw(0));
    prog.push_decl(HirDecl::Global {
        name: Atom::new_inline("counter"),
        ty: g_ty,
        init: Some(HirExpr::Int(0, Span::default())),
        inferred: false,
    });
    prog.push_decl(HirDecl::Global {
        name: Atom::new_inline("untouched"),
        ty: g_ty,
        init: Some(HirExpr::Int(0, Span::default())),
        inferred: false,
    });
    prog.push_decl(HirDecl::Function(HirFunction {
        name: Atom::new_inline("__tla_main"),
        params: Vec::new(),
        ret: unit_ty(),
        throws: None,
        body: vec![HirStmt::Expr {
            expr: HirExpr::Assignment {
                target: Box::new(HirExpr::Global {
                    name: Atom::new_inline("counter"),
                    ty: g_ty,
                    span: Span::default(),
                }),
                value: Box::new(HirExpr::Int(1, Span::default())),
                ty: g_ty,
                span: Span::default(),
            },
        }],
        is_async: false,
        is_generator: false,
        is_exported: false,
        type_params: Vec::new(),
        async_info: None,
    }));
    let mut cx = ctx();
    let mir = convert_program(&prog, &mut empty_types(), &mut cx);
    let counter = mir
        .globals()
        .find(|g| g.name == Atom::new_inline("counter"))
        .expect("counter global must be present in MIR");
    let untouched = mir
        .globals()
        .find(|g| g.name == Atom::new_inline("untouched"))
        .expect("untouched global must be present in MIR");
    assert!(
        counter.mutable,
        "direct reassignment `counter = 1` must mark the global mutable"
    );
    assert!(
        !untouched.mutable,
        "a global that is never directly reassigned must stay immutable"
    );
}
