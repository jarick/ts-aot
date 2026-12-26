use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct NodeFixtureDirectory(std::path::PathBuf);

impl Drop for NodeFixtureDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Crate,
            module: true,
        },
    )
}

fn emitted(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile through the full pipeline; got {:?}",
        out.diagnostics
    );
    out.rust_source
        .expect("emit-crate must populate rust_source")
}

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd74_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    let suffix = if source.contains("Promise<number> {") {
        "Promise.resolve(got()).then((v) => console.log(String(v)));"
    } else {
        "console.log(String(got()));"
    };
    std::fs::write(&file, format!("{source}\n{suffix}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn async_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let promise = ts_aot_runtime::__ts_aot_run_or_poll({package}::got(&ctx));\n    \
         println!(\"{{}}\", ts_aot_runtime::__ts_aot_await_value::<f64>(&promise));\n}}\n"
    )
}

fn promise_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         let promise = {package}::got(&ctx);\n    \
         println!(\"{{}}\", ts_aot_runtime::__ts_aot_await_value::<f64>(&promise));\n}}\n"
    )
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str, expected: &str) -> String {
    let node = node_prints(label, source);
    assert_eq!(
        node, expected,
        "{label}: the node oracle must produce the fixture's documented value"
    );
    let rust = emitted(source);
    assert!(
        !compact(&rust).contains("__generic"),
        "{label}: no generic placeholder may reach the emitted Rust; got:\n{rust}"
    );
    check_generated_crate(label, &rust);
    let main = if compact(&rust).contains("asyncfngot") {
        async_main(label)
    } else if source.contains("Promise<number> {") {
        promise_main(label)
    } else {
        sync_main(label)
    };
    let stdout = run_generated_crate(label, &rust, &main);
    assert_eq!(
        stdout.trim(),
        node,
        "{label}: the generated crate must print what node --experimental-strip-types prints; \
         rust:\n{rust}"
    );
    rust
}

#[track_caller]
fn assert_refused(label: &str, source: &str) -> DriverOutput {
    let out = compile(source);
    assert!(
        out.has_errors(),
        "{label}: the source must be refused; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "{label}: a refused source must not emit a crate; got:\n{:?}",
        out.rust_source
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E0517"),
        "{label}: the refusal must be reported as E0517; got {:?}",
        out.diagnostics
    );
    out
}

const GENERATOR_INTO_STRING_PLACE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let s: string = \"\"; s = gen(1.5); return 0; }
";

const GENERATOR_INTO_NUMBER_PLACE_READ: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let n: number = 0; n = gen(1.5); return n.next().value ?? 0; }
";

const GENERATOR_INTO_BOOLEAN_PLACE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let b: boolean = false; b = gen(1.5); return 0; }
";

const GENERATOR_PLACE_READ: &str = "
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let g: Generator<number> = gen(); return g.next().value ?? 0; }
";

const GENERATOR_ALIAS_PLACE_READ: &str = "
type G = Generator<number>;
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { let g: G = gen(); return g.next().value ?? 0; }
";

const NESTED_GENERIC_COALESCE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number {
  let s: i64 = 0;
  for (const v of gen(gen(1.5).next().value ?? 2)) { s = s + v; }
  return s;
}
";

const NESTED_GENERIC_COALESCE_LITERAL_FALLBACK: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number {
  let s: i64 = 0;
  for (const v of gen(gen(1.5).next().value ?? 0.5)) { s = s + v; }
  return s;
}
";

const FOR_AWAIT_ASYNC_GENERATOR: &str = "
async function* agen<T>(x: T): AsyncGenerator<T> { yield x; }
export async function got(): Promise<number> { let s: i64 = 0; for await (const v of agen(1.5)) { s = s + v; } return s; }
";

const FOR_AWAIT_INFERRED_ACCUMULATOR: &str = "
async function* agen<T>(x: T): AsyncGenerator<T> { yield x; }
export async function got(): Promise<number> { let s = 0; for await (const v of agen(1.5)) { s = s + v; } return s; }
";

const FOR_AWAIT_ASYNC_GENERATOR_METHOD: &str = "
class Box {
  async *agen(x: number): AsyncGenerator<number> { yield x; }
}
export async function got(): Promise<number> { let s: i64 = 0; for await (const v of new Box().agen(1.5)) { s = s + v; } return s; }
";

const FOR_AWAIT_ARRAY_ITERAND: &str = "
export async function got(): Promise<number> { let s: i64 = 0; for await (const v of [1.5]) { s = s + v; } return s; }
";

const FOR_AWAIT_GENERIC_BODY: &str = "
async function* agen<T>(x: T): AsyncGenerator<T> { yield x; }
async function sum<T>(x: T): Promise<number> { let s: i64 = 0; for await (const v of agen(x)) { s = s + v; } return s; }
export function got(): Promise<number> { return sum(1.5); }
";

const FOR_AWAIT_INTEGER_ELEMENT_STAYS_INTEGER: &str = "
function* gen(): Generator<i64> { yield 1; }
export function got(): number { let s: i64 = 0; for (const v of gen()) { s = s + v; } return s; }
";

#[test]
fn a_generator_assigned_into_a_declared_scalar_place_is_refused() {
    for (label, source) in [
        ("rd74_refused_string_place", GENERATOR_INTO_STRING_PLACE),
        (
            "rd74_refused_number_place",
            GENERATOR_INTO_NUMBER_PLACE_READ,
        ),
        ("rd74_refused_boolean_place", GENERATOR_INTO_BOOLEAN_PLACE),
    ] {
        let out = assert_refused(label, source);
        let diagnostic = out
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code.as_str() == "E0517")
            .expect("assert_refused already proved the code");
        assert!(
            diagnostic.message.contains("Generator")
                && diagnostic.message.contains("for...of")
                && diagnostic.message.contains(".next()"),
            "{label}: the diagnostic must explain how to consume the generator; got {:?}",
            diagnostic.message
        );
    }
}

#[test]
fn a_generator_typed_place_accepts_a_generator_and_matches_node() {
    let rust = assert_matches_node("rd74_generator_place", GENERATOR_PLACE_READ, "1.5");
    assert!(
        compact(&rust).contains("Generator<f64>"),
        "a `Generator<number>` place must stay a generator in the emitted Rust; got:\n{rust}"
    );
    let aliased = assert_matches_node(
        "rd74_generator_alias_place",
        GENERATOR_ALIAS_PLACE_READ,
        "1.5",
    );
    assert!(
        compact(&aliased).contains("Generator<f64>"),
        "a `type G = Generator<number>` place must stay a generator in the emitted Rust; \
         got:\n{aliased}"
    );
}

#[test]
fn a_nested_generic_generator_call_specializes_at_the_argument_type() {
    let rust = assert_matches_node(
        "rd74_nested_generic_coalesce",
        NESTED_GENERIC_COALESCE,
        "1.5",
    );
    let flat = compact(&rust);
    assert!(
        !flat.contains("asi64"),
        "the outer generator must not receive the coalesce result through `as i64`; \
         got:\n{rust}"
    );
    assert!(
        !flat.contains("Generator<i64>"),
        "the outer generator must not be specialized at `i64` while its argument is `f64`; \
         got:\n{rust}"
    );
    let literal = assert_matches_node(
        "rd74_nested_generic_coalesce_literal",
        NESTED_GENERIC_COALESCE_LITERAL_FALLBACK,
        "1.5",
    );
    assert!(
        !compact(&literal).contains("Generator<i64>"),
        "an `f64` coalesce fallback must specialize the outer generator at `f64`; \
         got:\n{literal}"
    );
}

#[test]
fn a_declared_place_fed_by_for_await_widens_like_an_inferred_one() {
    let rust = assert_matches_node("rd74_for_await_declared", FOR_AWAIT_ASYNC_GENERATOR, "1.5");
    assert!(
        compact(&rust).contains("letmuts:f64=0.0"),
        "a declared `i64` accumulator fed by `for await` must widen to f64; got:\n{rust}"
    );
    let inferred = assert_matches_node(
        "rd74_for_await_inferred",
        FOR_AWAIT_INFERRED_ACCUMULATOR,
        "1.5",
    );
    assert!(
        compact(&inferred).contains("letmuts:f64=0.0"),
        "the inferred accumulator must keep widening; got:\n{inferred}"
    );
}

#[test]
fn for_await_over_an_async_generator_method_widens_the_declared_accumulator() {
    let rust = assert_matches_node(
        "rd74_for_await_method",
        FOR_AWAIT_ASYNC_GENERATOR_METHOD,
        "1.5",
    );
    assert!(
        compact(&rust).contains("letmuts:f64=0.0"),
        "a declared `i64` accumulator fed by an async generator method must widen; \
         got:\n{rust}"
    );
}

#[test]
fn for_await_over_a_plain_array_widens_the_declared_accumulator() {
    let rust = assert_matches_node("rd74_for_await_array", FOR_AWAIT_ARRAY_ITERAND, "1.5");
    assert!(
        compact(&rust).contains("letmuts:f64=0.0"),
        "a declared `i64` accumulator fed by `for await` over a plain array must widen to f64 \
         instead of emitting `i64 + f64`; got:\n{rust}"
    );
}

#[test]
fn for_await_inside_a_generic_body_widens_the_declared_accumulator() {
    let rust = assert_matches_node("rd74_for_await_generic_body", FOR_AWAIT_GENERIC_BODY, "1.5");
    assert!(
        compact(&rust).contains("letmuts:f64=0.0"),
        "a declared `i64` accumulator fed by `for await` in a generic body must widen; \
         got:\n{rust}"
    );
}

#[test]
fn an_integer_generator_element_keeps_the_declared_accumulator_integer() {
    let rust = assert_matches_node(
        "rd74_integer_element",
        FOR_AWAIT_INTEGER_ELEMENT_STAYS_INTEGER,
        "1",
    );
    assert!(
        compact(&rust).contains("letmuts:i64=0"),
        "an `i64` element must not widen the declared accumulator; got:\n{rust}"
    );
}
