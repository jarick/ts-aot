use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, EmitStage};
use ts_aot_test_support::run_generated_crate;

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn compile(source: &str) -> ts_aot_driver::DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn node_stdout(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rv5_arrays_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    let _ = std::fs::remove_dir_all(&dir);
    output
}

fn node_text(label: &str, source: &str) -> String {
    let output = node_stdout(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn rust_of(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-rust must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn run_and_normalize(package: &str, source: &str, expected: &str) -> String {
    assert_eq!(
        node_text(package, source),
        expected,
        "{package}: `node --experimental-strip-types` must print {expected} for this source, so \
         the generated crate must print {expected}"
    );
    let rust = rust_of(source);
    let stdout = run_generated_crate(package, &rust, &main_that_prints(package));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    compact(&rust)
}

const GLOBAL_LITERAL_INDEX: &str = "class K { m(): number { return 5; } } \
     const g: (K | undefined)[] = [new K()]; \
     export function got(): number { return g[0]?.m() ?? -1; }";

const GLOBAL_INDEX_GROWS_THE_ARRAY: &str = "class K { m(): number { return 5; } } \
     const g: (K | undefined)[] = []; \
     function grow(): number { g.push(new K()); return 0; } \
     export function got(): number { return g[grow()]?.m() ?? -1; }";

const GLOBAL_INDEX_CLOBBERS_THE_ELEMENT: &str = "class K { m(): number { return 5; } } \
     const g: (K | undefined)[] = [new K()]; \
     function clobber(): number { g[0] = undefined; return 0; } \
     export function got(): number { return g[clobber()]?.m() ?? -1; }";

const GLOBAL_SEQUENCE_INDEX: &str = "const g = [1, 2, 3]; \
     export function got(): number { let i = 0; return g[(i = 2, i)]; }";

const GLOBAL_INDEX_PUSHES: &str = "const g = [1, 2, 3]; \
     export function got(): number { return g[(g.push(9), 3)]; }";

const GLOBAL_INDEX_PUSHES_FIRST_SLOT: &str = "const g = [1, 2, 3]; \
     export function got(): number { return g[(g.push(9), 0)]; }";

const GLOBAL_INDEX_WRITES_THE_ELEMENT: &str = "const g = [1, 2, 3]; \
     export function got(): number { return g[(g[0] = 99, 0)]; }";

const GLOBAL_INDEX_REBINDS_THE_GLOBAL: &str = "class C { x: number; constructor(x: number) { this.x = x; } } \
     let a: (C | undefined)[] = []; \
     let b: (C | undefined)[] = []; \
     function swap(): number { a = b; return 0; } \
     export function got(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[swap()]; const w = v?.x; return w ?? -1; }";

const GLOBAL_INDEX_REBINDS_THE_GLOBAL_THROUGH_A_CALL: &str = "class C { x: number; constructor(x: number) { this.x = x; } } \
     let a: (C | undefined)[] = []; \
     let b: (C | undefined)[] = []; \
     function inner(): number { a = b; return 0; } \
     function outer(): number { return inner(); } \
     export function got(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[outer()]; const w = v?.x; return w ?? -1; }";

const GLOBAL_INDEX_REBINDS_THE_GLOBAL_FROM_AN_ASSIGNMENT_TARGET: &str = "class C { x: number; constructor(x: number) { this.x = x; } } \
     let a: (C | undefined)[] = []; \
     let b: (C | undefined)[] = []; \
     let tmp: number[] = [0]; \
     function rebind(): number { a = b; return 0; } \
     function f(): number { tmp[rebind()] = 1; return 0; } \
     export function got(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[f()]; const w = v?.x; return w ?? -1; }";

const GLOBAL_INDEX_REBINDS_THE_GLOBAL_FROM_EVERY_ASSIGNMENT_TARGET_SHAPE: &str = "class C { x: number; constructor(x: number) { this.x = x; } } \
     class P { n: number; constructor(n: number) { this.n = n; } } \
     let a: (C | undefined)[] = []; \
     let b: (C | undefined)[] = []; \
     let tmp: number[] = [0]; \
     function rebind(): number { a = b; return 0; } \
     function viaGlobal(): number { tmp[rebind()] = 1; return 0; } \
     function viaLocal(): number { const t: number[] = [0]; t[rebind()] = 1; return 0; } \
     function viaNested(): number { const nested: number[][] = [[0]]; nested[rebind()][0] = 1; return 0; } \
     function viaField(): number { const holders: P[] = [new P(0)]; holders[rebind()].n = 1; return 0; } \
     function viaClosure(): number { tmp[((): number => rebind())()] = 1; return 0; } \
     function readThroughGlobal(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[viaGlobal()]; const w = v?.x; return w ?? -1; } \
     function readThroughLocal(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[viaLocal()]; const w = v?.x; return w ?? -1; } \
     function readThroughNested(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[viaNested()]; const w = v?.x; return w ?? -1; } \
     function readThroughField(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[viaField()]; const w = v?.x; return w ?? -1; } \
     function readThroughClosure(): number { \
         const one: (C | undefined)[] = [new C(1)]; \
         const nine: (C | undefined)[] = [new C(9)]; \
         a = one; b = nine; \
         const v = a[viaClosure()]; const w = v?.x; return w ?? -1; } \
     export function got(): number { \
         return readThroughGlobal() * 10000 + readThroughLocal() * 1000 + \
             readThroughNested() * 100 + readThroughField() * 10 + readThroughClosure(); }";

#[test]
fn an_owned_global_array_getter_borrows_the_global_instead_of_copying_it_into_the_arena() {
    let norm = run_and_normalize("rv5_global_borrow", GLOBAL_LITERAL_INDEX, "5");
    assert!(
        norm.contains("let__ts_array=unsafe{&*::core::ptr::addr_of!(g)};"),
        "an owned global array must be borrowed for the getter, because the getter only reads it; \
         got:\n{norm}"
    );
    assert!(
        !norm.contains("from_iter_in"),
        "the getter must not clone the owned global into the arena; got:\n{norm}"
    );
}

#[test]
fn an_owned_global_array_getter_binds_the_index_before_it_binds_the_array() {
    let norm = run_and_normalize("rv5_global_grow", GLOBAL_INDEX_GROWS_THE_ARRAY, "5");
    let index_at = norm
        .find("let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((grow(__ctx))asf64)asi64;")
        .expect("the index expression must be bound before the array");
    let array_at = norm
        .find("let__ts_array=unsafe{&*::core::ptr::addr_of!(g)};")
        .expect("the global array must be borrowed");
    assert!(
        index_at < array_at,
        "`arr[i]` reads the array only after the index expression has run, so an index expression \
         that pushes onto the array must run before the array is bound; got:\n{norm}"
    );
}

#[test]
fn an_owned_global_array_getter_observes_element_writes_done_by_the_index_expression() {
    run_and_normalize(
        "rv5_global_clobber",
        GLOBAL_INDEX_CLOBBERS_THE_ELEMENT,
        "-1",
    );
}

#[test]
fn an_owned_global_array_getter_snapshots_the_global_before_an_index_that_may_rebind_it() {
    let norm = run_and_normalize("rv5_global_rebind", GLOBAL_INDEX_REBINDS_THE_GLOBAL, "1");
    let array_at = norm
        .find("from_iter_in((*::core::ptr::addr_of!(a)).iter().cloned(),__ctx.arena)")
        .expect("a rebinding index forces the global to be copied before the index runs");
    let index_at = norm
        .find("let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((swap(__ctx))asf64)asi64;")
        .expect("the rebinding index must still be evaluated");
    assert!(
        array_at < index_at,
        "`arr[i]` reads the array the binding held before the index expression runs, so an index \
         that reassigns the global must be preceded by the copy; got:\n{norm}"
    );
}

#[test]
fn an_owned_global_array_getter_snapshots_the_global_before_an_index_that_rebinds_it_through_a_call()
 {
    let norm = run_and_normalize(
        "rv5_global_rebind_chain",
        GLOBAL_INDEX_REBINDS_THE_GLOBAL_THROUGH_A_CALL,
        "1",
    );
    let array_at = norm
        .find("from_iter_in((*::core::ptr::addr_of!(a)).iter().cloned(),__ctx.arena)")
        .expect("a rebinding reached through a call chain still forces the earlier copy");
    let index_at = norm
        .find("let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((outer(__ctx))asf64)asi64;")
        .expect("the rebinding index must still be evaluated");
    assert!(
        array_at < index_at,
        "the copy must precede an index whose callee chain reassigns the global; got:\n{norm}"
    );
}

#[test]
fn an_owned_global_array_getter_snapshots_the_global_before_an_index_that_rebinds_it_through_an_assignment_target()
 {
    let norm = run_and_normalize(
        "rv5_global_rebind_write_target",
        GLOBAL_INDEX_REBINDS_THE_GLOBAL_FROM_AN_ASSIGNMENT_TARGET,
        "1",
    );
    let array_at = norm
        .find("from_iter_in((*::core::ptr::addr_of!(a)).iter().cloned(),__ctx.arena)")
        .expect(
            "the index expression writes an element of another array, so it can reassign the \
                 global and must force the earlier copy",
        );
    let index_at = norm
        .find("let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((f(__ctx))asf64)asi64;")
        .expect("the rebinding index must still be evaluated");
    assert!(
        array_at < index_at,
        "the assignment target `tmp[rebind()]` runs a call whose body rebinds `a`, so the array \
         reference must be copied before the index expression runs; got:\n{norm}"
    );
}

#[test]
fn an_owned_global_array_getter_snapshots_the_global_before_an_index_that_rebinds_it_from_any_assignment_target_shape()
 {
    let norm = run_and_normalize(
        "rv5_global_rebind_write_shapes",
        GLOBAL_INDEX_REBINDS_THE_GLOBAL_FROM_EVERY_ASSIGNMENT_TARGET_SHAPE,
        "11111",
    );
    for index_call in [
        "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((viaGlobal(__ctx))asf64)asi64;",
        "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((viaLocal(__ctx))asf64)asi64;",
        "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((viaNested(__ctx))asf64)asi64;",
        "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((viaField(__ctx))asf64)asi64;",
        "let__ts_index=ts_aot_runtime::__ts_aot_array_index_or_absent((viaClosure(__ctx))asf64)asi64;",
    ] {
        assert!(
            norm.contains(index_call),
            "the index of `a[...]` must be evaluated as `{index_call}`; got:\n{norm}"
        );
    }
    assert_eq!(
        norm.matches("from_iter_in((*::core::ptr::addr_of!(a)).iter().cloned(),__ctx.arena)")
            .count(),
        5,
        "every one of the five assignment-target shapes rebinds `a`, so all five reads must copy \
         the global before the index runs; got:\n{norm}"
    );
}

#[test]
fn a_plain_index_read_of_an_owned_global_keeps_evaluating_the_index_before_the_array() {
    let norm = run_and_normalize("rv5_global_sequence", GLOBAL_SEQUENCE_INDEX, "3");
    let index_at = norm
        .find("__ts_index=ts_aot_runtime::__ts_aot_array_index((i)asf64)asusize")
        .expect("the sequence index must be evaluated");
    let array_at = norm
        .find("addr_of!(g)")
        .expect("the global array must be borrowed for the read");
    assert!(
        index_at < array_at,
        "an index expression that rebinds a local must still be evaluated before the global array \
         is borrowed; got:\n{norm}"
    );
}

#[test]
fn a_plain_index_read_of_an_owned_global_sees_a_push_done_by_the_index_expression() {
    let norm = run_and_normalize("rv5_global_push", GLOBAL_INDEX_PUSHES, "9");
    assert!(
        norm.contains("addr_of!(g)"),
        "the read must go through the global; got:\n{norm}"
    );
}

#[test]
fn a_plain_index_read_of_an_owned_global_sees_a_push_before_the_pushed_slot() {
    let norm = run_and_normalize("rv5_global_push_first", GLOBAL_INDEX_PUSHES_FIRST_SLOT, "1");
    assert!(
        norm.contains("addr_of!(g)"),
        "the read must go through the global; got:\n{norm}"
    );
}

#[test]
fn a_plain_index_read_of_an_owned_global_sees_an_element_write_done_by_the_index_expression() {
    run_and_normalize(
        "rv5_global_element_write",
        GLOBAL_INDEX_WRITES_THE_ELEMENT,
        "99",
    );
}
