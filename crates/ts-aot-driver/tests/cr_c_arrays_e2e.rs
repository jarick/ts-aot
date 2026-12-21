use ts_aot_driver::{CompileOptions, Driver, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

const RUNTIME_ARG_INDEX_REBINDS_THE_GLOBAL: &str = "class K { x: number; constructor(x: number) { this.x = x; } } \
     let a: (K | undefined)[] = [new K(1)]; \
     let b: (K | undefined)[] = [new K(9)]; \
     function rebind(x: number, i: number): number { a = b; return x; } \
     export function got(): number { const v = a[rebind(0, 0)]?.x; return v ?? -1; }";

const RUNTIME_ARG_LEAVES_THE_GLOBAL_ALONE: &str = "class K { x: number; constructor(x: number) { this.x = x; } } \
     let a: (K | undefined)[] = [new K(1)]; \
     function pick(): number { a[0] = undefined; return 0; } \
     export function got(): number { const v = a[pick()]?.x; return v ?? -1; }";

#[test]
fn a_runtime_argument_that_rebinds_the_global_forces_the_getter_to_snapshot_the_original_array() {
    let norm = run_and_normalize(
        "cr_c_runtime_arg_rebind",
        RUNTIME_ARG_INDEX_REBINDS_THE_GLOBAL,
        "1",
    );
    let snapshot_at = norm
        .find("ts_aot_runtime::__ts_aot_array_from(__ctx,&*::core::ptr::addr_of!(a))")
        .unwrap_or_else(|| {
            panic!(
                "the index runs `rebind`, whose body reassigns `a`, so the getter must read a copy \
                 of the original `a`; got:\n{norm}"
            )
        });
    let index_at = norm
        .find("rebind(__ctx,0.0,0.0)")
        .unwrap_or_else(|| panic!("the index call must survive; got:\n{norm}"));
    assert!(
        snapshot_at < index_at,
        "the getter must snapshot the original `a` into a fresh array before the index expression \
         runs, because `rebind` reassigns `a`; got:\n{norm}"
    );
}

#[test]
fn a_runtime_argument_that_only_clears_an_element_still_sees_the_clear() {
    let norm = run_and_normalize(
        "cr_c_runtime_arg_clear",
        RUNTIME_ARG_LEAVES_THE_GLOBAL_ALONE,
        "-1",
    );
    assert!(
        norm.contains("let__ts_array=unsafe{&*::core::ptr::addr_of!(a)};"),
        "the index only writes an element of `a`, so the read must observe the live global rather \
         than a snapshot taken before the index ran; got:\n{norm}"
    );
    assert!(
        !norm.contains("__ts_aot_array_from(__ctx,&*::core::ptr::addr_of!(a))"),
        "the index only writes an element of `a`, so the read must observe the element it cleared \
         and must not work on a stale copy; got:\n{norm}"
    );
}
