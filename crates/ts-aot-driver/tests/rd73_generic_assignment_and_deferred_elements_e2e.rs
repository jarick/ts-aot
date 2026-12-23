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
        "ts_aot_rd73_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(String(got()));\n"))
        .expect("write the node fixture");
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

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

#[track_caller]
fn assert_matches_node(label: &str, source: &str) -> String {
    let expected = node_prints(label, source);
    let rust = emitted(source);
    assert!(
        !compact(&rust).contains("__generic"),
        "{label}: no generic placeholder may reach the emitted Rust; got:\n{rust}"
    );
    check_generated_crate(label, &rust);
    let stdout = run_generated_crate(label, &rust, &main_that_prints(label));
    assert_eq!(
        stdout.trim(),
        expected,
        "{label}: the generated crate must print what node --experimental-strip-types prints; \
         rust:\n{rust}"
    );
    rust
}

const CONCRETE_GENERATOR_ACCUMULATOR: &str = "
let n: i64 = 0;
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { for (const x of gen()) { n = n + x; } return n; }
";

const INFERRED_CONCRETE_GENERATOR_ACCUMULATOR: &str = "
let n = 0;
function* gen(): Generator<number> { yield 1.5; }
export function got(): number { for (const x of gen()) { n = n + x; } return n; }
";

const GENERIC_GENERATOR_ACCUMULATOR: &str = "
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { for (const x of gen(1.5)) { n = n + x; } return n; }
";

const BARE_GENERIC_ELEMENT: &str = "
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { for (const x of gen(1.5)) { n = x; } return n; }
";

const ALIASED_GENERIC_ELEMENT: &str = "
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { for (const x of gen(1.5)) { const t = x; n = t; } return n; }
";

const ARRAY_REBUILT_GENERIC_ELEMENT: &str = "
let n: i64 = 0;
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { for (const x of gen(1.5)) { for (const y of [x]) { n = y; } } return n; }
";

const GENERATOR_INTO_ARRAY_PLACE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { const arr: number[] = gen(1.5); return arr.length; }
";

const GENERATOR_REASSIGNED_INTO_ARRAY_PLACE: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let arr: number[] = []; arr = gen(1.5); return arr.length; }
";

const GENERATOR_REASSIGNED_WITHOUT_A_READ: &str = "
function* gen<T>(x: T): Generator<T> { yield x; }
export function got(): number { let arr: number[] = []; arr = gen(1.5); return 0; }
";

#[test]
fn a_concrete_float_generator_element_widens_an_annotated_integer_accumulator() {
    let expected = node_prints("rd73_concrete_float", CONCRETE_GENERATOR_ACCUMULATOR);
    assert_eq!(
        expected, "1.5",
        "the fixture must be fractional so a truncating accumulator prints 1"
    );
    let rust = emitted(CONCRETE_GENERATOR_ACCUMULATOR);
    let flat = compact(&rust);
    assert!(
        flat.contains("staticmutn:f64=0.0;"),
        "an annotated integer accumulator that receives a for-of element of a concrete \
         `Generator<number>` must widen to f64; got:\n{rust}"
    );
    assert!(
        !flat.contains("asi64"),
        "the accumulator must not truncate the element through `as i64`; got:\n{rust}"
    );
    check_generated_crate("rd73_concrete_float", &rust);
    let stdout = run_generated_crate(
        "rd73_concrete_float",
        &rust,
        &main_that_prints("rd73_concrete_float"),
    );
    assert_eq!(
        stdout.trim(),
        expected,
        "the widened accumulator must print node's value; rust:\n{rust}"
    );
}

#[test]
fn an_inferred_concrete_float_generator_element_also_widens_the_accumulator() {
    let expected = node_prints(
        "rd73_inferred_concrete_float",
        INFERRED_CONCRETE_GENERATOR_ACCUMULATOR,
    );
    assert_eq!(expected, "1.5");
    let rust = emitted(INFERRED_CONCRETE_GENERATOR_ACCUMULATOR);
    assert!(
        compact(&rust).contains("staticmutn:f64=0.0;"),
        "an inferred accumulator over a concrete float generator element must widen; got:\n{rust}"
    );
    let stdout = run_generated_crate(
        "rd73_inferred_concrete_float",
        &rust,
        &main_that_prints("rd73_inferred_concrete_float"),
    );
    assert_eq!(stdout.trim(), expected, "rust:\n{rust}");
}

#[test]
fn a_generic_float_generator_element_widens_an_annotated_integer_accumulator() {
    let expected = node_prints("rd73_generic_float", GENERIC_GENERATOR_ACCUMULATOR);
    assert_eq!(expected, "1.5");
    let rust = assert_matches_node("rd73_generic_float", GENERIC_GENERATOR_ACCUMULATOR);
    assert!(
        compact(&rust).contains("staticmutn:f64=0.0;"),
        "a generic generator instantiated at `number` must widen the annotated accumulator to \
         f64 like the deferred path does; got:\n{rust}"
    );
}

#[test]
fn a_bare_generic_element_resolves_to_the_instantiated_type() {
    let expected = node_prints("rd73_bare_generic", BARE_GENERIC_ELEMENT);
    assert_eq!(expected, "1.5");
    let rust = assert_matches_node("rd73_bare_generic", BARE_GENERIC_ELEMENT);
    assert!(
        compact(&rust).contains("staticmutn:f64=0.0;"),
        "the place receiving the instantiated element must widen with the element type; \
         got:\n{rust}"
    );
}

#[test]
fn an_aliased_generic_element_resolves_to_the_instantiated_type() {
    let expected = node_prints("rd73_aliased_generic", ALIASED_GENERIC_ELEMENT);
    assert_eq!(expected, "1.5");
    let rust = assert_matches_node("rd73_aliased_generic", ALIASED_GENERIC_ELEMENT);
    assert!(
        compact(&rust).contains("lett:f64"),
        "the alias of the element must carry the instantiated `f64` type; got:\n{rust}"
    );
}

#[test]
fn an_array_rebuilt_generic_element_resolves_to_the_instantiated_type() {
    let expected = node_prints("rd73_array_rebuilt", ARRAY_REBUILT_GENERIC_ELEMENT);
    assert_eq!(expected, "1.5");
    let rust = assert_matches_node("rd73_array_rebuilt", ARRAY_REBUILT_GENERIC_ELEMENT);
    assert!(
        compact(&rust).contains("Array<'a,f64>"),
        "the array rebuilt from the element must carry the instantiated `f64` element type; \
         got:\n{rust}"
    );
}

#[test]
fn a_generator_stored_in_an_array_typed_place_is_refused() {
    for (label, source, node_expected) in [
        (
            "rd73_refused_array_place",
            GENERATOR_INTO_ARRAY_PLACE,
            "undefined",
        ),
        (
            "rd73_refused_array_reassign",
            GENERATOR_REASSIGNED_INTO_ARRAY_PLACE,
            "undefined",
        ),
        (
            "rd73_refused_array_reassign_unused",
            GENERATOR_REASSIGNED_WITHOUT_A_READ,
            "0",
        ),
    ] {
        let out = compile(source);
        assert!(
            out.has_errors(),
            "{label}: storing a generator in an array-typed place must be refused; got {:?}",
            out.diagnostics
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit a crate; got:\n{:?}",
            out.rust_source
        );
        let diagnostic = out
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code.as_str() == "E0517")
            .unwrap_or_else(|| {
                panic!(
                    "{label}: the refusal must be reported as E0517; got {:?}",
                    out.diagnostics
                )
            });
        assert!(
            diagnostic.message.contains("Generator")
                && diagnostic.message.contains("for...of")
                && diagnostic.message.contains(".next()"),
            "{label}: the diagnostic must explain how to consume the generator; got {:?}",
            diagnostic.message
        );
        assert_eq!(
            node_prints(label, source),
            node_expected,
            "{label}: `Generator<number>` is not assignable to `number[]` in TypeScript, so node \
             erases the annotation and reads an absent array length; refusing the ill-typed source \
             is the honest outcome rather than emitting a crate that does not build"
        );
    }
}
