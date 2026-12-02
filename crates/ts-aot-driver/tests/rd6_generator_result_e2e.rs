use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

static NODE_FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
            emit: EmitStage::Rust,
            module: true,
        },
    )
}

fn node_script_output(label: &str, source: &str, tail: &str) -> String {
    let counter = NODE_FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd6_gen_result_{}_{}_{}_{}",
        std::process::id(),
        label,
        counter,
        nanos
    ));
    std::fs::create_dir(&dir).expect("create the node fixture directory exclusively");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\n{tail}\n")).expect("write the node fixture");
    let output = std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types");
    assert!(
        output.status.success(),
        "node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn normalized(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
}

fn compile_rust(source: &str) -> String {
    let out = compile(source);
    assert!(
        !out.has_errors(),
        "the source must compile; got {:?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "P0013"),
        "reading a `GeneratorResult` field must not fall back to the erroneous-owner warning; \
         got {:?}",
        out.diagnostics
    );
    out.rust_source.expect("rust_source")
}

fn assert_no_enum_field_access(rust: &str) {
    let norm = normalized(rust);
    assert!(
        !norm.contains(".value.clone()"),
        "a `GeneratorResult` is a runtime enum, so `.value` must not lower to a field access; \
         got:\n{norm}"
    );
    assert!(
        !norm.contains(".done)") && !norm.contains(".done;") && !norm.contains(".done."),
        "a `GeneratorResult` is a runtime enum, so `.done` must not lower to a field access; \
         got:\n{norm}"
    );
}

const GENERATOR_RESULT_SHAPES: &str = r"
function* g(): Generator<number> { yield 1; yield 2; }
function* e(): Generator<number> { }
function* o(): Generator<number | undefined> { yield undefined; yield 7; }
export function firstValue(): number { return g().next().value ?? -1; }
export function firstDone(): number { return g().next().done ? 1 : 0; }
export function storedValue(): number { const it = g(); const a = it.next(); return a.value ?? -1; }
export function storedDone(): number { const it = g(); const a = it.next(); return a.done ? 1 : 0; }
export function secondValue(): number { const it = g(); it.next(); const b = it.next(); return b.value ?? -1; }
export function thirdValue(): number { const it = g(); it.next(); it.next(); const c = it.next(); return c.value ?? -1; }
export function thirdDone(): number { const it = g(); it.next(); it.next(); const c = it.next(); return c.done ? 1 : 0; }
export function fourthDone(): number { const it = g(); it.next(); it.next(); it.next(); const c = it.next(); return c.done ? 1 : 0; }
export function emptyValue(): number { const it = e(); const a = it.next(); return a.value ?? -1; }
export function emptyDone(): number { const it = e(); const a = it.next(); return a.done ? 1 : 0; }
export function valueThenDone(): number { const it = g(); const a = it.next(); const v = a.value ?? -1; const d = a.done; if (d) { return v + 10; } return v; }
export function doneIsBoolean(): boolean { const it = g(); const a = it.next(); return a.done; }
export function valueIsUndefined(): boolean { const it = g(); const a = it.next(); return a.value === undefined; }
export function optionalYield(): number { const it = o(); const a = it.next(); return a.value ?? -1; }
export function optionalYieldSecond(): number { const it = o(); it.next(); const b = it.next(); return b.value ?? -1; }
export function optionalYieldDone(): number { const it = o(); it.next(); const b = it.next(); return b.done ? 1 : 0; }
export function forOfStaysCorrect(): number { const it = g(); let s = 0; for (const v of it) { s = s + v; } return s; }
export function forOfThenNextDone(): number { const it = g(); let s = 0; for (const v of it) { s = s + v; } const c = it.next(); return s + (c.done ? 1 : 0); }
";

const GENERATOR_RESULT_MAIN: &str = r#"use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    assert_eq!(rd6_generator_result_shapes::firstValue(&ctx), 1.0, "firstValue");
    assert_eq!(rd6_generator_result_shapes::firstDone(&ctx), 0.0, "firstDone");
    assert_eq!(rd6_generator_result_shapes::storedValue(&ctx), 1.0, "storedValue");
    assert_eq!(rd6_generator_result_shapes::storedDone(&ctx), 0.0, "storedDone");
    assert_eq!(rd6_generator_result_shapes::secondValue(&ctx), 2.0, "secondValue");
    assert_eq!(rd6_generator_result_shapes::thirdValue(&ctx), -1.0, "thirdValue");
    assert_eq!(rd6_generator_result_shapes::thirdDone(&ctx), 1.0, "thirdDone");
    assert_eq!(rd6_generator_result_shapes::fourthDone(&ctx), 1.0, "fourthDone");
    assert_eq!(rd6_generator_result_shapes::emptyValue(&ctx), -1.0, "emptyValue");
    assert_eq!(rd6_generator_result_shapes::emptyDone(&ctx), 1.0, "emptyDone");
    assert_eq!(rd6_generator_result_shapes::valueThenDone(&ctx), 1.0, "valueThenDone");
    assert_eq!(rd6_generator_result_shapes::doneIsBoolean(&ctx), false, "doneIsBoolean");
    assert_eq!(rd6_generator_result_shapes::valueIsUndefined(&ctx), false, "valueIsUndefined");
    assert_eq!(rd6_generator_result_shapes::optionalYield(&ctx), -1.0, "optionalYield");
    assert_eq!(rd6_generator_result_shapes::optionalYieldSecond(&ctx), 7.0, "optionalYieldSecond");
    assert_eq!(rd6_generator_result_shapes::optionalYieldDone(&ctx), 0.0, "optionalYieldDone");
    assert_eq!(rd6_generator_result_shapes::forOfStaysCorrect(&ctx), 3.0, "forOfStaysCorrect");
    assert_eq!(rd6_generator_result_shapes::forOfThenNextDone(&ctx), 4.0, "forOfThenNextDone");
    println!("ok");
}
"#;

#[test]
fn a_generator_result_field_lowers_to_a_match_and_matches_node() {
    let node_tail = "console.log([firstValue(), firstDone(), storedValue(), storedDone(), \
                     secondValue(), thirdValue(), thirdDone(), fourthDone(), emptyValue(), \
                     emptyDone(), valueThenDone(), doneIsBoolean(), valueIsUndefined(), \
                     optionalYield(), optionalYieldSecond(), optionalYieldDone(), \
                     forOfStaysCorrect(), forOfThenNextDone()].join(\",\"));";
    let expected = node_script_output("shapes", GENERATOR_RESULT_SHAPES, node_tail);
    assert_eq!(
        expected, "1,0,1,0,2,-1,1,1,-1,1,1,false,false,-1,7,0,3,4",
        "node --experimental-strip-types must report the reference values for every shape"
    );

    let rust = compile_rust(GENERATOR_RESULT_SHAPES);
    assert_no_enum_field_access(&rust);
    let norm = normalized(&rust);
    assert!(
        norm.contains("GeneratorResult::Yielded(__ts_aot_value)"),
        "`.value` must lower to a match on `GeneratorResult::Yielded`; got:\n{norm}"
    );
    assert!(
        norm.contains("GeneratorResult::Done(_)"),
        "`.done` must lower to a match on `GeneratorResult::Done`; got:\n{norm}"
    );
    let stdout = run_generated_crate("rd6_generator_result_shapes", &rust, GENERATOR_RESULT_MAIN);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn a_generator_result_value_is_optional() {
    const SOURCE: &str = "function* g(): Generator<number> { yield 1; }\n\
         export function got(): number { const it = g(); const a = it.next(); return a.value; }";
    let out = compile(SOURCE);
    let diagnostic = out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "P0018")
        .unwrap_or_else(|| {
            panic!(
                "returning `a.value` into `number` must be refused as an optional value; got {:?}",
                out.diagnostics
            )
        });
    assert!(
        diagnostic.message.contains("optional value"),
        "the refusal must name the optional value; got: {}",
        diagnostic.message
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust"
    );
}

#[test]
fn a_generator_result_field_on_an_annotated_local_resolves() {
    const SOURCE: &str = "function* g(): Generator<number> { yield 1; }\n\
         export function got(): number { const it = g(); const a = it.next(); \
         const v: number | undefined = a.value; return v ?? -1; }";
    let out = compile(SOURCE);
    assert!(
        !out.has_errors(),
        "an annotated `GeneratorResult` local must keep its field readable; got {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_some(),
        "the annotated shape must emit rust"
    );
}

#[test]
fn a_generator_method_result_matches_node() {
    const SOURCE: &str = "class Counter { *m(): Generator<number> { yield 3; yield 4; } }\n\
         export function methodValue(): number { const c = new Counter(); const a = c.m().next(); \
         return a.value ?? -1; }\n\
         export function methodDone(): number { const c = new Counter(); const a = c.m().next(); \
         return a.done ? 1 : 0; }";
    let expected = node_script_output(
        "method",
        SOURCE,
        "console.log([methodValue(), methodDone()].join(\",\"));",
    );
    assert_eq!(
        expected, "3,0",
        "node must report the method generator values"
    );
    let rust = compile_rust(SOURCE);
    assert_no_enum_field_access(&rust);
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         assert_eq!(rd6_generator_method::methodValue(&ctx), 3.0, \"methodValue\");\n    \
         assert_eq!(rd6_generator_method::methodDone(&ctx), 0.0, \"methodDone\");\n    \
         println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("rd6_generator_method", &rust, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn an_async_generator_next_result_still_matches_node() {
    const SOURCE: &str = "async function* ag(): number { yield 1; yield 2; }\n\
         export async function asyncNextDone(): Promise<boolean> { const y = await ag().next(); \
         return y.done; }\n\
         export async function asyncNextValue(): Promise<number> { const y = await ag().next(); \
         return y.value ?? -1; }";
    let expected = node_script_output(
        "async",
        SOURCE,
        "asyncNextDone().then((v) => console.log(\"done=\" + v));\n\
         asyncNextValue().then((v) => console.log(\"value=\" + v));",
    );
    assert_eq!(
        expected, "done=false\nvalue=1",
        "node must report the awaited async generator result"
    );
    let rust = compile_rust(SOURCE);
    let norm = normalized(&rust);
    assert!(
        norm.contains("AsyncGenYield"),
        "the awaited async generator result stays `AsyncGenYield`; got:\n{norm}"
    );
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         let done = ts_aot_runtime::__ts_aot_run_or_poll(\
         rd6_async_generator_result::asyncNextDone(&ctx));\n    \
         assert_eq!(ts_aot_runtime::__ts_aot_await_value::<bool>(&done), false, \"done\");\n    \
         let value = ts_aot_runtime::__ts_aot_run_or_poll(\
         rd6_async_generator_result::asyncNextValue(&ctx));\n    \
         assert_eq!(ts_aot_runtime::__ts_aot_await_value::<f64>(&value), 1.0, \"value\");\n    \
         println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("rd6_async_generator_result", &rust, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn generator_return_and_throw_stay_refused() {
    const SOURCE: &str = "function* g(): Generator<number> { yield 1; }\n\
         export function ret(): number { const it = g(); const c = it.return(5); \
         return c.value ?? -1; }\n\
         export function thr(): number { const it = g(); const c = it.throw(1); \
         return c.value ?? -1; }";
    let out = compile(SOURCE);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0502"),
        "`return`/`throw` on a generator are deferred and must stay an error; got {codes:?}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused `return`/`throw` must not emit rust"
    );
}

#[test]
fn a_generator_for_of_binding_keeps_its_element_type() {
    const SOURCE: &str = "function* g(): Generator<number | undefined> { yield 1; yield undefined; }\n\
         export function generatorBinding(): number { const it = g(); let n = 0; \
         for (const v of it) { const w = v ?? 0; n = n + w; } return n; }\n\
         export function arrayBinding(): number { const xs: (number | undefined)[] = [1, 2]; \
         let n = 0; for (const v of xs) { const w = v ?? 0; n = n + w; } return n; }";
    let expected = node_script_output(
        "forof",
        SOURCE,
        "console.log([generatorBinding(), arrayBinding()].join(\",\"));",
    );
    assert_eq!(
        expected, "1,3",
        "node must report the for-of coalesce values for both iterables"
    );
    let rust = compile_rust(SOURCE);
    let main = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
         struct NoHost;\nimpl Host for NoHost {}\n\n\
         fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx { arena: &bump, host: &host };\n    \
         assert_eq!(rd6_generator_for_of_binding::generatorBinding(&ctx), 1.0);\n    \
         assert_eq!(rd6_generator_for_of_binding::arrayBinding(&ctx), 3.0);\n    \
         println!(\"ok\");\n}\n";
    let stdout = run_generated_crate("rd6_generator_for_of_binding", &rust, main);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}
