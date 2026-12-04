use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn refused(source: &str) -> String {
    let out = compile(source);
    let messages: Vec<String> = out
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code.as_str() == "E0515")
        .map(|diagnostic| diagnostic.message.clone())
        .collect();
    assert!(
        !messages.is_empty(),
        "a generator whose producer future would borrow the arena context must be refused with \
         E0515; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused generator must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    messages.join("\n")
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

fn run_and_normalize(package: &str, source: &str, expected: &str) {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

const GENERATOR_STRING_CATCH: &str = "function* gen(): Generator<number> { let n: number = 0; \
     try { throw \"boom\"; } catch (e: string) { n = 1; } yield n; } \
     export function got(): number { const it = gen(); const a = it.next(); \
     return a.value ?? -1; }";

const GENERATOR_UNTYPED_CATCH: &str = "function* gen(): Generator<number> { let n: number = 0; \
     try { throw \"boom\"; } catch (e) { n = 1; } yield n; } \
     export function got(): number { const it = gen(); const a = it.next(); \
     return a.value ?? -1; }";

const GENERATOR_NON_THROWING_TRY: &str = "function* gen(): Generator<number> { let n: number = 0; \
     try { n = 1; } catch (e) { n = 2; } yield n; } \
     export function got(): number { const it = gen(); const a = it.next(); \
     return a.value ?? -1; }";

const GENERATOR_USES_STRING_CATCH: &str = "function* gen(): Generator<number> { let n: number = 0; \
     try { throw \"boom\"; } catch (e: string) { n = e.length; } yield n; } \
     export function got(): number { const it = gen(); const a = it.next(); \
     return a.value ?? -1; }";

const ASYNC_GENERATOR_STRING_CATCH: &str = "async function* gen(): AsyncGenerator<number> { \
     let n: number = 0; try { throw \"boom\"; } catch (e: string) { n = 1; } yield n; } \
     export function got(): number { return 1; }";

const GENERATOR_THAT_CALLS: &str = "function add(a: number, b: number): number { return a + b; } \
     function* gen(): Generator<number> { yield add(1, 2); } \
     export function got(): number { const it = gen(); const a = it.next(); \
     return a.value ?? -1; }";

#[test]
fn a_generator_that_binds_a_caught_string_is_refused() {
    let message = refused(GENERATOR_STRING_CATCH);
    assert!(
        message.contains("'static"),
        "the refusal must name the `'static` producer bound; got: {message}"
    );
}

#[test]
fn a_generator_that_binds_a_caught_string_does_not_emit_arena_borrowing_rust() {
    let out = compile(GENERATOR_STRING_CATCH);
    assert!(
        out.rust_source.is_none(),
        "the catch binding would borrow `__ctx` inside the `'static` producer, so no Rust may be \
         emitted; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn a_generator_with_an_untyped_catch_still_runs() {
    run_and_normalize("rd16_generator_catch", GENERATOR_UNTYPED_CATCH, "1");
}

#[test]
fn a_generator_with_a_non_throwing_try_catch_still_runs() {
    run_and_normalize(
        "rd16_generator_non_throwing",
        GENERATOR_NON_THROWING_TRY,
        "1",
    );
}

#[test]
fn a_generator_that_uses_a_caught_string_is_refused() {
    refused(GENERATOR_USES_STRING_CATCH);
}

#[test]
fn an_async_generator_that_binds_a_caught_string_is_refused() {
    refused(ASYNC_GENERATOR_STRING_CATCH);
}

#[test]
fn a_generator_that_calls_a_user_function_is_still_refused() {
    refused(GENERATOR_THAT_CALLS);
}
