use std::fmt::Write as _;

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

fn refused_with_e0515(source: &str) -> String {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0515"),
        "a generator whose item type borrows from the arena context must be refused with E0515; \
         got {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused generator must not emit Rust; got:\n{:?}",
        out.rust_source
    );
    out.diagnostics
        .errors()
        .find(|diagnostic| diagnostic.code.as_str() == "E0515")
        .map_or_else(String::new, |diagnostic| diagnostic.message.clone())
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

fn main_that_prints(package: &str, rust: &str, entries: &[&str]) -> String {
    let tla = if rust.contains("__ts_aot_dispatch_ts_aot_tla_main") {
        format!("{package}::__ts_aot_dispatch_ts_aot_tla_main(&ctx, &[]);")
    } else {
        String::new()
    };
    let mut prints = String::new();
    for entry in entries {
        let _ = writeln!(prints, "    println!(\"{{}}\", {package}::{entry}(&ctx));");
    }
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         {tla}\n{prints}}}\n"
    )
}

fn run_sequence(package: &str, source: &str, entries: &[&str], expected: &[&str]) {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust, entries);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed: Vec<String> = stdout
        .lines()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect();
    let expected: Vec<String> = expected.iter().map(|value| (*value).to_owned()).collect();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected:?} for this source, so the \
         generated crate must print the same; got {printed:?} with stdout:\n{stdout}"
    );
}

const GENERATOR_OF_STRING: &str = "function* g(): Generator<string> { yield \"a\"; } \
     export function got(): number { let n = 0; for (const v of g()) { n = n + v.length; } return n; }";

const GENERATOR_OF_ARRAY: &str = "function* g(): Generator<number[]> { yield [1, 2]; } \
     export function got(): number { let n = 0; for (const v of g()) { n = n + v[0]; } return n; }";

const GENERATOR_OF_OPTIONAL_STRING: &str = "function* g(): Generator<string | undefined> { yield \"a\"; } \
     export function got(): number { let n = 0; for (const v of g()) { n = n + (v ?? \"\").length; } return n; }";

const ASYNC_GENERATOR_OF_STRING: &str = "async function* g(): AsyncGenerator<string> { yield \"a\"; } \
     export function got(): number { return 1; }";

const GENERATOR_OF_AN_OBJECT_LITERAL: &str = "function* g(): Generator<{ a: number }> { yield { a: 3 }; } \
     export function got(): number { let n = 0; for (const v of g()) { n = n + v.a; } return n; }";

const LIFETIME_FREE_GENERATORS: &str = "function* numbers(): Generator<number> { yield 1; yield 2; } \
     function* flags(): Generator<boolean> { yield true; } \
     function* optional(): Generator<number | undefined> { yield 1; yield undefined; } \
     function* empty(): Generator<void> { yield; } \
     export function genNumber(): number { let n = 0; for (const v of numbers()) { n = n + v; } return n; } \
     export function genBool(): number { let n = 0; for (const v of flags()) { if (v) { n = n + 1; } } return n; } \
     export function genOptional(): number { let n = 0; for (const v of optional()) { n = n + (v ?? 7); } return n; } \
     export function genVoid(): number { let n = 0; for (const v of empty()) { n = n + 1; } return n; }";

#[test]
fn a_generator_of_string_is_accepted_and_runs() {
    run_sequence(
        "cr104_generator_of_string",
        GENERATOR_OF_STRING,
        &["got"],
        &["1"],
    );
}

#[test]
fn a_generator_of_an_array_is_refused_by_its_item_type() {
    refused_with_e0515(GENERATOR_OF_ARRAY);
}

#[test]
fn a_generator_of_an_optional_string_is_accepted_and_runs() {
    run_sequence(
        "cr104_generator_of_optional_string",
        GENERATOR_OF_OPTIONAL_STRING,
        &["got"],
        &["1"],
    );
}

#[test]
fn an_async_generator_of_string_is_accepted_and_runs() {
    run_sequence(
        "cr104_async_generator_of_string",
        ASYNC_GENERATOR_OF_STRING,
        &["got"],
        &["1"],
    );
}

#[test]
fn a_generator_of_an_object_literal_is_refused() {
    let out = compile(GENERATOR_OF_AN_OBJECT_LITERAL);
    assert!(
        out.has_errors(),
        "a generator whose item type is an object literal must be refused rather than emitted as \
         invalid Rust; got diagnostics {:?} and Rust:\n{:?}",
        out.diagnostics,
        out.rust_source
    );
    assert!(
        out.rust_source.is_none(),
        "a refused generator must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn lifetime_free_generator_item_types_still_compile_and_run() {
    run_sequence(
        "cr104_lifetime_free_generators",
        LIFETIME_FREE_GENERATORS,
        &["genNumber", "genBool", "genOptional", "genVoid"],
        &["3", "1", "8", "1"],
    );
}
