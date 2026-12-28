use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn compile(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn node_output(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd91_weak_{}_{}_{}",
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

fn node_value(label: &str, source: &str) -> String {
    let output = node_output(label, source);
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn main_that_prints(package: &str, rust: &str) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn assert_accepted_matches_node(label: &str, source: &str, expected: &str, check: bool) -> String {
    assert_eq!(
        node_value(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 must print {expected}, so an \
         accepted source must print {expected}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must keep accepting this source; got {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("an accepted source must emit Rust");
    if check {
        check_generated_crate(label, &rust);
    }
    let stdout = run_generated_crate(label, &rust, &main_that_prints(label, &rust));
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    rust
}

fn assert_throws_like_node(label: &str, source: &str, needle: &str) -> String {
    let node = node_output(label, source);
    assert!(
        !node.status.success(),
        "{label}: node --experimental-strip-types must reject the fixture"
    );
    let node_stderr = String::from_utf8_lossy(&node.stderr);
    assert!(
        node_stderr.contains(needle),
        "{label}: node must report {needle:?}; stderr:\n{node_stderr}"
    );
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "{label}: the AOT compiler must accept the fixture and raise the error at runtime; got \
         {:?}",
        out.diagnostics
    );
    let rust = out.rust_source.expect("the fixture must emit Rust");
    let generated = run_generated_crate_output(label, &rust, &main_that_prints(label, &rust));
    let stderr = String::from_utf8_lossy(&generated.stderr);
    assert!(
        !generated.status.success(),
        "{label}: the generated crate must abort with the TypeError; stdout:\n{}stderr:\n{stderr}",
        String::from_utf8_lossy(&generated.stdout)
    );
    assert!(
        stderr.contains(needle),
        "{label}: the generated crate must report {needle:?}; stderr:\n{stderr}"
    );
    rust
}

fn assert_finalization_registry_refused(label: &str, source: &str) {
    let out = compile(source);
    let errors: Vec<(&str, &str)> = out
        .diagnostics
        .errors()
        .map(|diagnostic| (diagnostic.code.as_str(), diagnostic.message.as_str()))
        .collect();
    assert!(
        errors.iter().any(|(code, message)| {
            code == &"E0500"
                && message.contains("FinalizationRegistry")
                && message.contains("not supported")
        }),
        "{label}: referencing FinalizationRegistry must produce an E0500 unsupported-feature \
         diagnostic naming it; got {errors:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused FinalizationRegistry reference must not emit Rust"
    );
}

const WEAK_SET_SOURCE: &str = "class K { n: number = 0; } \
     export function got(): number { \
         const ws: WeakSet<K> = new WeakSet(); \
         const a = new K(); \
         const b = new K(); \
         ws.add(a); \
         ws.add(a); \
         let r = 0; \
         if (ws.has(a)) { r = r + 1; } \
         if (!ws.has(b)) { r = r + 2; } \
         if (ws.delete(a)) { r = r + 4; } \
         if (!ws.has(a)) { r = r + 8; } \
         if (!ws.delete(a)) { r = r + 16; } \
         if (!ws.has(1)) { r = r + 64; } \
         if (!ws.delete(1)) { r = r + 128; } \
         return r; \
     }";

const WEAK_REF_SOURCE: &str = "class K { n: number = 0; } \
     export function got(): number { \
         const k = new K(); \
         k.n = 7; \
         const wr: WeakRef<K> = new WeakRef(k); \
         const back: K = wr.deref(); \
         back.n = 9; \
         const again: K = wr.deref(); \
         return k.n * 100 + back.n * 10 + again.n; \
     }";

const WEAK_MAP_SOURCE: &str = "class K { n: number = 0; } \
     export function got(): number { \
         const wm: WeakMap<K, i64> = new WeakMap(); \
         const a = new K(); \
         const b = new K(); \
         wm.set(a, 5); \
         let r = 0; \
         const hasA: boolean = wm.has(a); \
         const hasB: boolean = wm.has(b); \
         const value: i64 = wm.get(a); \
         if (hasA) { r = r + 1; } \
         if (!hasB) { r = r + 2; } \
         if (value === 5) { r = r + 4; } \
         wm.set(a, 7); \
         const updated: i64 = wm.get(a); \
         if (updated === 7) { r = r + 8; } \
         const deleted: boolean = wm.delete(a); \
         if (deleted) { r = r + 16; } \
         const still: boolean = wm.has(a); \
         if (!still) { r = r + 32; } \
         return r; \
     }";

const WEAK_SET_PRIMITIVE_SOURCE: &str = "class K { n: number = 0; } \
     export function got(): number { \
         const ws: WeakSet<K> = new WeakSet(); \
         ws.add(1); \
         return 1; \
     }";

const WEAK_REF_PRIMITIVE_SOURCE: &str = "class K { n: number = 0; } \
     export function got(): number { \
         const wr: WeakRef<K> = new WeakRef(1); \
         return 1; \
     }";

const FINALIZATION_NEW_SOURCE: &str = "export function got(): number { \
     const r = new FinalizationRegistry((held: number): void => {}); \
     return 1; \
     }";

const FINALIZATION_REF_SOURCE: &str = "export function got(): number { \
     const x = FinalizationRegistry; \
     return 1; \
     }";

const FINALIZATION_TYPE_SOURCE: &str = "export function got(r: FinalizationRegistry): number { \
     return 1; \
     }";

const WEAK_ARRAY_SOURCE: &str = "export function got(): number { \
     const a: number[] = [10, 20]; \
     const b: number[] = [10, 20]; \
     const ws: WeakSet<number[]> = new WeakSet(); \
     ws.add(a); \
     ws.add(a); \
     let r = 0; \
     if (ws.has(a)) { r = r + 1; } \
     if (!ws.has(b)) { r = r + 2; } \
     const wr: WeakRef<number[]> = new WeakRef(a); \
     const back: number[] = wr.deref(); \
     if (back[0] === 10) { r = r + 4; } \
     if (back === a) { r = r + 8; } \
     const wm: WeakMap<number[], i64> = new WeakMap(); \
     wm.set(a, 7); \
     if (wm.has(a)) { r = r + 16; } \
     if (wm.get(a) === 7) { r = r + 32; } \
     if (!wm.has(b)) { r = r + 64; } \
     return r; \
     }";

const WEAK_NON_IDENTITY_SOURCE: &str = "\
     export function badArraySet(w: WeakSet<number>): number { return 1; } \
     export function badArrayRef(w: WeakRef<number>): number { return 1; } \
     export function badArrayMap(w: WeakMap<number, i64>): number { return 1; } \
     export function badDateSet(w: WeakSet<Date>): number { return 1; } \
     export function badDateRef(w: WeakRef<Date>): number { return 1; } \
     export function badDateMap(w: WeakMap<Date, i64>): number { return 1; }";

#[test]
fn weak_containers_accept_array_targets_like_node() {
    let rust =
        assert_accepted_matches_node("rd91_weak_array_targets", WEAK_ARRAY_SOURCE, "127", true);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    for needle in [
        "__ts_aot_weak_set_add",
        "__ts_aot_weak_set_has",
        "__ts_aot_weak_ref_new",
        "__ts_aot_weak_ref_deref",
        "__ts_aot_weak_map_set",
        "__ts_aot_weak_map_get",
    ] {
        assert!(
            compact.contains(needle),
            "the generated crate must call {needle}; got:\n{rust}"
        );
    }
}

#[test]
fn weak_containers_reject_non_identity_types_at_compile_time() {
    let out = compile(WEAK_NON_IDENTITY_SOURCE);
    let errors: Vec<(&str, &str)> = out
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "E0403")
        .map(|diagnostic| (diagnostic.code.as_str(), diagnostic.message.as_str()))
        .collect();
    for needle in ["WeakSet<T>", "WeakRef<T>", "WeakMap<K, V>"] {
        assert!(
            errors.iter().any(|(code, message)| *code == "E0403"
                && message.contains(needle)
                && message.contains("Some(F64)")),
            "weak type arguments must keep rejecting number ({needle}); got {errors:?}"
        );
        assert!(
            errors.iter().any(|(code, message)| *code == "E0403"
                && message.contains(needle)
                && message.contains("Some(Date)")),
            "weak type arguments must reject Date ({needle}); got {errors:?}"
        );
    }
}

#[test]
fn weak_set_observable_operations_match_node() {
    let rust = assert_accepted_matches_node("rd91_weak_set", WEAK_SET_SOURCE, "223", true);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    for needle in [
        "__ts_aot_weak_set_new",
        "__ts_aot_weak_set_add",
        "__ts_aot_weak_set_has",
        "__ts_aot_weak_set_delete",
    ] {
        assert!(
            compact.contains(needle),
            "the generated crate must call {needle}; got:\n{rust}"
        );
    }
}

#[test]
fn weak_ref_observable_operations_match_node() {
    let rust = assert_accepted_matches_node("rd91_weak_ref", WEAK_REF_SOURCE, "999", false);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    for needle in [
        "WeakRefHandle",
        "__ts_aot_weak_ref_new",
        "__ts_aot_weak_ref_deref",
    ] {
        assert!(
            compact.contains(needle),
            "the generated crate must use {needle}; got:\n{rust}"
        );
    }
}

#[test]
fn weak_map_observable_operations_match_node() {
    let rust = assert_accepted_matches_node("rd91_weak_map", WEAK_MAP_SOURCE, "63", false);
    let compact: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
    for needle in [
        "WeakMapHandle",
        "__ts_aot_weak_map_new",
        "__ts_aot_weak_map_set",
        "__ts_aot_weak_map_get",
        "__ts_aot_weak_map_has",
        "__ts_aot_weak_map_delete",
    ] {
        assert!(
            compact.contains(needle),
            "the generated crate must use {needle}; got:\n{rust}"
        );
    }
}

#[test]
fn weak_set_add_rejects_a_primitive_key_like_node() {
    let rust = assert_throws_like_node(
        "rd91_weak_set_primitive",
        WEAK_SET_PRIMITIVE_SOURCE,
        "TypeError: Invalid value used in weak set",
    );
    assert!(
        rust.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .contains("WeakSetKey::Primitive"),
        "the generated crate must pass the primitive-key marker to the runtime; got:\n{rust}"
    );
}

#[test]
fn weak_ref_rejects_a_primitive_target_like_node() {
    let rust = assert_throws_like_node(
        "rd91_weak_ref_primitive",
        WEAK_REF_PRIMITIVE_SOURCE,
        "TypeError: WeakRef: invalid target",
    );
    assert!(
        rust.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .contains("WeakRefTarget::Primitive"),
        "the generated crate must pass the primitive-target marker to the runtime; got:\n{rust}"
    );
}

#[test]
fn finalization_registry_is_refused_at_new() {
    assert_finalization_registry_refused("rd91_finalization_new", FINALIZATION_NEW_SOURCE);
}

#[test]
fn finalization_registry_is_refused_as_a_value() {
    assert_finalization_registry_refused("rd91_finalization_ref", FINALIZATION_REF_SOURCE);
}

#[test]
fn finalization_registry_is_refused_as_a_type() {
    assert_finalization_registry_refused("rd91_finalization_type", FINALIZATION_TYPE_SOURCE);
}
