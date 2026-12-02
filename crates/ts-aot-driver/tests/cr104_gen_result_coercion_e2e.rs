use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate};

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
        "ts_aot_cr104_gen_result_{}_{}_{}_{}",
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
    out.rust_source.expect("rust_source")
}

const GENERATOR_RESULT_COERCION_SHAPES: &str = r"
function* one(): Generator<number> { yield 1; }
function* two(): Generator<number> { yield 1; yield 2; }
function* opt(): Generator<number | undefined> { yield 7; yield undefined; }
class Counter { *m(): Generator<number> { yield 3; yield 4; } }
export function repro(): number {
  const it = one();
  const a = it.next(); const av = a.value ?? 0;
  const b = it.next(); const bv = b.value ?? 0;
  return av + bv + (b.done ? 1000 : 0);
}
export function valueAlone(): number { const it = one(); const a = it.next(); return a.value ?? -1; }
export function doneAlone(): boolean { const it = one(); const a = it.next(); return a.done; }
export function storedPlus(): number { const it = two(); const a = it.next(); const av = a.value ?? 0; return av + 1.5; }
export function storedCompare(): boolean { const it = two(); const a = it.next(); const av = a.value ?? -1; return av > 0; }
export function storedTernary(): number { const it = two(); const a = it.next(); const av = a.value ?? -1; return true ? av + 10 : 0; }
export function coalescePlus(): number { const it = two(); const c = it.next(); return (c.value ?? -1) + 1; }
export function coalesceCompare(): boolean { const it = two(); const c = it.next(); return (c.value ?? -1) > 0; }
export function coalesceMixed(): number { const it = two(); const c = it.next(); return (c.value ?? -1) + 1.5; }
export function donePlus(): number { const it = two(); const c = it.next(); return (c.done ? 1000 : 0) + 1; }
export function doneCompare(): boolean { const it = two(); const c = it.next(); return (c.done ? 1000 : 0) > 0; }
export function forOfSum(): number { const it = two(); let s = 0; for (const v of it) { s = s + v; } return s; }
export function forOfThenRepro(): number { const it = two(); let s = 0; for (const v of it) { s = s + v; } const c = it.next(); const cv = c.value ?? 0; return s + cv + (c.done ? 1000 : 0); }
export function optionalItem(): number { const it = opt(); const a = it.next(); const av = a.value ?? -1; const b = it.next(); const bv = b.value ?? -1; return av + bv; }
export function methodPlus(): number { const c = new Counter(); const a = c.m().next(); const av = a.value ?? -1; return av + 1.5; }
export function methodDone(): number { const c = new Counter(); const a = c.m().next(); const ad = a.done; return ad ? 1000 : 0; }
";

const GENERATOR_RESULT_COERCION_TAIL: &str = "console.log([repro(), valueAlone(), doneAlone(), \
     storedPlus(), storedCompare(), storedTernary(), coalescePlus(), coalesceCompare(), \
     coalesceMixed(), donePlus(), doneCompare(), forOfSum(), forOfThenRepro(), optionalItem(), \
     methodPlus(), methodDone()].join(\",\"));";

const GENERATOR_RESULT_COERCION_EXPECTED: &str =
    "1001,1,false,2.5,true,11,2,true,2.5,1,false,3,1003,6,4.5,0";

const GENERATOR_RESULT_COERCION_MAIN: &str = r#"use ts_aot_runtime::{Bump, Ctx, Host};

struct NoHost;
impl Host for NoHost {}

fn main() {
    let host = NoHost;
    let bump = Bump::new();
    let ctx = Ctx { arena: &bump, host: &host };
    assert_eq!(cr104_gen_result_coercion::repro(&ctx), 1001.0, "repro");
    assert_eq!(cr104_gen_result_coercion::valueAlone(&ctx), 1.0, "valueAlone");
    assert_eq!(cr104_gen_result_coercion::doneAlone(&ctx), false, "doneAlone");
    assert_eq!(cr104_gen_result_coercion::storedPlus(&ctx), 2.5, "storedPlus");
    assert_eq!(cr104_gen_result_coercion::storedCompare(&ctx), true, "storedCompare");
    assert_eq!(cr104_gen_result_coercion::storedTernary(&ctx), 11.0, "storedTernary");
    assert_eq!(cr104_gen_result_coercion::coalescePlus(&ctx), 2.0, "coalescePlus");
    assert_eq!(cr104_gen_result_coercion::coalesceCompare(&ctx), true, "coalesceCompare");
    assert_eq!(cr104_gen_result_coercion::coalesceMixed(&ctx), 2.5, "coalesceMixed");
    assert_eq!(cr104_gen_result_coercion::donePlus(&ctx), 1.0, "donePlus");
    assert_eq!(cr104_gen_result_coercion::doneCompare(&ctx), false, "doneCompare");
    assert_eq!(cr104_gen_result_coercion::forOfSum(&ctx), 3.0, "forOfSum");
    assert_eq!(cr104_gen_result_coercion::forOfThenRepro(&ctx), 1003.0, "forOfThenRepro");
    assert_eq!(cr104_gen_result_coercion::optionalItem(&ctx), 6.0, "optionalItem");
    assert_eq!(cr104_gen_result_coercion::methodPlus(&ctx), 4.5, "methodPlus");
    assert_eq!(cr104_gen_result_coercion::methodDone(&ctx), 0.0, "methodDone");
    println!("ok");
}
"#;

#[test]
fn a_coalesced_generator_result_field_reaches_its_enclosing_expression() {
    let expected = node_script_output(
        "coercion",
        GENERATOR_RESULT_COERCION_SHAPES,
        GENERATOR_RESULT_COERCION_TAIL,
    );
    assert_eq!(
        expected, GENERATOR_RESULT_COERCION_EXPECTED,
        "node --experimental-strip-types must report the reference values for every shape"
    );

    let rust = compile_rust(GENERATOR_RESULT_COERCION_SHAPES);
    let norm = normalized(&rust);
    assert!(
        norm.contains("GeneratorResult::Yielded(__ts_aot_value)"),
        "`.value` must lower to a match on `GeneratorResult::Yielded`; got:\n{norm}"
    );
    let stdout = run_generated_crate(
        "cr104_gen_result_coercion",
        &rust,
        GENERATOR_RESULT_COERCION_MAIN,
    );
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn the_repro_shape_emits_rust_that_compiles() {
    const SOURCE: &str = "function* g(): Generator<number> { yield 1; }\n\
         export function got(): number {\n\
           const it = g();\n\
           const a = it.next(); const av = a.value ?? 0;\n\
           const b = it.next(); const bv = b.value ?? 0;\n\
           return av + bv + (b.done ? 1000 : 0);\n\
         }";
    let rust = compile_rust(SOURCE);
    check_generated_crate("cr104_gen_result_repro", &rust);
}

const ASYNC_GENERATOR_RESULT_SHAPES: &str = "async function* ag(): number { yield 1; yield 2; }\n\
     export async function asyncValue(): Promise<number> { const y = await ag().next(); \
     const yv = y.value ?? -1; return yv + 0.5; }\n\
     export async function asyncDone(): Promise<boolean> { const y = await ag().next(); \
     const yd = y.done; return yd; }";

const ASYNC_GENERATOR_RESULT_MAIN: &str = "use ts_aot_runtime::{Bump, Ctx, Host};\n\n\
     struct NoHost;\nimpl Host for NoHost {}\n\n\
     fn main() {\n    let host = NoHost;\n    let bump = Bump::new();\n    \
     let ctx = Ctx { arena: &bump, host: &host };\n    \
     let value = ts_aot_runtime::__ts_aot_run_or_poll(\
     cr104_async_gen_result::asyncValue(&ctx));\n    \
     assert_eq!(ts_aot_runtime::__ts_aot_await_value::<f64>(&value), 1.5, \"value\");\n    \
     let done = ts_aot_runtime::__ts_aot_run_or_poll(\
     cr104_async_gen_result::asyncDone(&ctx));\n    \
     assert_eq!(ts_aot_runtime::__ts_aot_await_value::<bool>(&done), false, \"done\");\n    \
     println!(\"ok\");\n}\n";

#[test]
fn an_async_generator_result_field_reaches_its_enclosing_expression() {
    let expected = node_script_output(
        "async",
        ASYNC_GENERATOR_RESULT_SHAPES,
        "asyncValue().then((v) => asyncDone().then((d) => console.log(v + \",\" + d)));",
    );
    assert_eq!(
        expected, "1.5,false",
        "node must report the awaited async generator result"
    );
    let rust = compile_rust(ASYNC_GENERATOR_RESULT_SHAPES);
    let stdout = run_generated_crate("cr104_async_gen_result", &rust, ASYNC_GENERATOR_RESULT_MAIN);
    assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
}

#[test]
fn generator_return_and_throw_stay_refused() {
    const RETURN_SOURCE: &str = "function* one(): Generator<number> { yield 1; }\n\
         export function ret(): number { const it = one(); const c = it.return(5); \
         return c.value ?? -1; }";
    const THROW_SOURCE: &str = "function* one(): Generator<number> { yield 1; }\n\
         export function thr(): number { const it = one(); const c = it.throw(1); \
         return c.value ?? -1; }";
    for (label, source) in [("return", RETURN_SOURCE), ("throw", THROW_SOURCE)] {
        let out = compile(source);
        let codes: Vec<&str> = out
            .diagnostics
            .errors()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect();
        assert!(
            codes.contains(&"E0502"),
            "`{label}` on a generator is deferred and must stay an error; got {codes:?}"
        );
        assert!(
            out.rust_source.is_none(),
            "a refused `{label}` must not emit rust"
        );
    }
}
