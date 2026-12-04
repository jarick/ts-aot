use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};

fn compile(source: &str, emit: EmitStage) -> DriverOutput {
    Driver::new().compile_source("deep_nesting.ts", source, &CompileOptions::with_emit(emit))
}

fn nested_if(depth: usize) -> String {
    let mut s = String::new();
    s.push_str("export function f(c: boolean): number {\n");
    s.push_str("    while (true) {\n");
    for _ in 0..depth {
        s.push_str("        if (c) {\n");
    }
    for _ in 0..depth {
        s.push_str("        }\n");
    }
    s.push_str("    }\n");
    s.push_str("    return 1;\n");
    s.push_str("}\n");
    s
}

fn nested_if_with_break(depth: usize) -> String {
    let mut s = String::new();
    s.push_str("export function f(c: boolean): number {\n");
    s.push_str("    while (true) {\n");
    for _ in 0..depth {
        s.push_str("        if (c) {\n");
    }
    s.push_str("            break;\n");
    for _ in 0..depth {
        s.push_str("        }\n");
    }
    s.push_str("        return 0;\n");
    s.push_str("    }\n");
    s.push_str("    return 1;\n");
    s.push_str("}\n");
    s
}

fn nested_arrow(depth: usize) -> String {
    let mut s = String::new();
    s.push_str("export function f(): number {\n    return ");
    for _ in 0..depth {
        s.push_str("(() => ");
    }
    s.push('1');
    for _ in 0..depth {
        s.push_str(")()");
    }
    s.push_str(";\n}\n");
    s
}

fn assert_mir_ok(label: &str, source: &str) {
    let out = compile(source, EmitStage::Mir);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    assert!(
        out.artifact(EmitStage::Mir).is_some(),
        "{label}: emit-mir must populate mir_text"
    );
}

#[test]
fn mir_compiles_nested_if_at_depth_100() {
    assert_mir_ok("nested if", &nested_if(100));
}

#[test]
fn mir_compiles_break_bearing_nest_at_depth_100() {
    assert_mir_ok("nested if with break", &nested_if_with_break(100));
}

#[test]
fn hir_compiles_nested_arrow_at_depth_100() {
    let out = compile(&nested_arrow(100), EmitStage::Hir);
    assert!(
        !out.has_errors(),
        "nested arrow: the AOT compiler must accept this source; got {:?}",
        out.diagnostics
    );
    assert!(
        out.artifact(EmitStage::Hir).is_some(),
        "nested arrow: emit-hir must populate hir_text"
    );
}
