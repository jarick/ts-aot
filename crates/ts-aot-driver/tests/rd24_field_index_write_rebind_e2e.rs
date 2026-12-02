use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate;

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

fn main_that_prints(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\n\
         struct NoHost;\n\
         impl Host for NoHost {{}}\n\n\
         fn main() {{\n    \
         let host = NoHost;\n    \
         let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx));\n}}\n"
    )
}

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd24_field_write_{}_{}_{}",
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

fn run_and_normalize(label: &str, source: &str, expected: &str) {
    assert_eq!(
        node_prints(label, source),
        expected,
        "{label}: `node --experimental-strip-types` v26.13.1 prints {expected} for this source"
    );
    let rust = rust_of(source);
    let main = main_that_prints(label);
    let stdout = run_generated_crate(label, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "{label}: the generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
}

fn assert_refused_with_e0516(source: &str) {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0516"),
        "an index call that may reassign the receiver field must be refused with E0516; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused index update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

const METHOD_CALL_IN_INDEX: &str = "class Holder { \
     a: number[] = [1, 2, 3]; pure(): number { return 1; } \
     run(): number { this.a[this.pure()] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const FREE_CALL_IN_INDEX: &str = "function freePure(): number { return 1; } \
     class Holder { a: number[] = [1, 2, 3]; \
     run(): number { this.a[freePure()] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const GETTER_IN_INDEX: &str = "class Holder { a: number[] = [1, 2, 3]; \
     get pureGetter(): number { return 1; } \
     run(): number { this.a[this.pureGetter] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const STATIC_CALL_IN_INDEX: &str = "class Holder { a: number[] = [1, 2, 3]; \
     static staticPure(): number { return 1; } \
     run(): number { this.a[Holder.staticPure()] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const CALL_ON_ANOTHER_OBJECT: &str = "class Other { a: number[] = [9, 9, 9]; \
     pure(): number { this.a[0] = 8; return 1; } } \
     class Holder { a: number[] = [1, 2, 3]; other: Other = new Other(); \
     run(): number { this.a[this.other.pure()] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const NESTED_FIELD_RECEIVER: &str = "class Box { a: number[] = [1, 2, 3]; } \
     class Holder { box: Box = new Box(); pure(): number { return 1; } \
     run(): number { this.box.a[this.pure()] = 5; return this.box.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const LOCAL_INSTANCE_FIELD: &str = "class Holder { a: number[] = [1, 2, 3]; pure(): number { return 1; } } \
     export function got(): number { const h = new Holder(); h.a[h.pure()] = 5; return h.a[1] * 10; }";

const ALIAS_METHOD_INDEX: &str = "class Holder { a: number[] = [1, 2, 3]; pure(): number { return 1; } \
     run(): number { const t = this; t.a[t.pure()] = 5; return t.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const ALIAS_FREE_INDEX: &str = "function freePure(): number { return 1; } \
     class Holder { a: number[] = [1, 2, 3]; \
     run(): number { const t = this; t.a[freePure()] = 5; return t.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const SWAP_ON_FIELD: &str = "class Holder { a: number[] = [1, 2, 3]; b: number[] = [9, 9, 9]; \
     swap(): number { this.a = this.b; return 0; } \
     run(): number { this.a[this.swap()] = 5; return this.a[0]; } } \
     export function got(): number { return new Holder().run(); }";

const SWAP_THROUGH_ALIAS: &str = "class Holder { a: number[] = [1, 2, 3]; b: number[] = [9, 9, 9]; \
     swap(): number { this.a = this.b; return 0; } \
     run(): number { const t = this; t.a[t.swap()] = 5; return t.a[0]; } } \
     export function got(): number { return new Holder().run(); }";

const SWAP_ON_A_LOCAL_INSTANCE: &str = "class Holder { a: number[] = [1, 2, 3]; b: number[] = [9, 9, 9]; \
     swap(): number { this.a = this.b; return 0; } } \
     export function got(): number { const h = new Holder(); h.a[h.swap()] = 5; return h.a[0]; }";

const SWAP_REACHED_THROUGH_HELPER: &str = "class Holder { a: number[] = [1, 2, 3]; b: number[] = [9, 9, 9]; \
     swap(): number { this.a = this.b; return 0; } \
     helper(): number { this.swap(); return 0; } \
     run(): number { this.a[this.helper()] = 5; return this.a[0]; } } \
     export function got(): number { return new Holder().run(); }";

const READ_ONLY_FIELD_RECEIVER: &str = "class Holder { a: number[] = [1, 2, 3]; b: number[] = [9, 9, 9]; \
     readOther(): number { this.b[0] = 8; return 1; } \
     run(): number { this.a[this.readOther()] = 5; return this.a[1] * 10; } } \
     export function got(): number { return new Holder().run(); }";

const PARAMETER_RECEIVER_WRITING_THE_FIELD: &str = "class Holder { a: number[] = [1, 2, 3]; \
     swap(): number { this.a = [9, 9, 9]; return 0; } } \
     function touch(t: Holder): number { t.a = [7, 7, 7]; return 0; } \
     export function got(): number { const h = new Holder(); h.a[touch(h)] = 5; return h.a[0]; }";

const PARAMETER_RECEIVER_WRITING_NOTHING: &str = "class Holder { a: number[] = [1, 2, 3]; } \
     function pure(t: Holder): number { return 1; } \
     export function got(): number { const h = new Holder(); h.a[pure(h)] = 5; return h.a[1] * 10; }";

#[test]
fn an_index_call_that_cannot_reassign_the_receiver_field_writes() {
    run_and_normalize("rd24_field_method", METHOD_CALL_IN_INDEX, "50");
}

#[test]
fn a_free_function_in_the_index_of_a_class_field_writes() {
    run_and_normalize("rd24_field_free", FREE_CALL_IN_INDEX, "50");
}

#[test]
fn a_getter_in_the_index_of_a_class_field_writes() {
    run_and_normalize("rd24_field_getter", GETTER_IN_INDEX, "50");
}

#[test]
fn a_static_method_in_the_index_of_a_class_field_writes() {
    run_and_normalize("rd24_field_static", STATIC_CALL_IN_INDEX, "50");
}

#[test]
fn a_call_on_another_object_in_the_index_writes_the_class_field() {
    run_and_normalize("rd24_field_other", CALL_ON_ANOTHER_OBJECT, "50");
}

#[test]
fn a_nested_field_receiver_still_writes() {
    run_and_normalize("rd24_field_nested", NESTED_FIELD_RECEIVER, "50");
}

#[test]
fn a_local_instance_field_receiver_still_writes() {
    run_and_normalize("rd24_field_local", LOCAL_INSTANCE_FIELD, "50");
}

#[test]
fn a_receiver_reached_through_a_this_alias_still_writes() {
    run_and_normalize("rd24_field_alias_method", ALIAS_METHOD_INDEX, "50");
}

#[test]
fn a_free_call_through_a_this_alias_still_writes() {
    run_and_normalize("rd24_field_alias_free", ALIAS_FREE_INDEX, "50");
}

#[test]
fn a_method_that_only_mutates_another_field_still_writes() {
    run_and_normalize("rd24_field_read_other", READ_ONLY_FIELD_RECEIVER, "50");
}

#[test]
fn a_call_that_reassigns_the_receiver_field_is_refused() {
    assert_refused_with_e0516(SWAP_ON_FIELD);
}

#[test]
fn a_call_that_reassigns_the_receiver_through_a_this_alias_is_refused() {
    assert_refused_with_e0516(SWAP_THROUGH_ALIAS);
}

#[test]
fn a_call_that_reassigns_a_local_instance_field_is_refused() {
    assert_refused_with_e0516(SWAP_ON_A_LOCAL_INSTANCE);
}

#[test]
fn a_receiver_field_rebind_reached_through_a_helper_is_refused() {
    assert_refused_with_e0516(SWAP_REACHED_THROUGH_HELPER);
}

#[test]
fn a_parameter_that_writes_the_receiver_field_is_refused() {
    assert_refused_with_e0516(PARAMETER_RECEIVER_WRITING_THE_FIELD);
}

#[test]
fn a_parameter_that_writes_nothing_still_writes_the_receiver() {
    run_and_normalize(
        "rd24_field_param_pure",
        PARAMETER_RECEIVER_WRITING_NOTHING,
        "50",
    );
}

#[test]
fn the_three_repros_keep_the_write_in_the_generated_rust() {
    for (label, source) in [
        ("method", METHOD_CALL_IN_INDEX),
        ("free", FREE_CALL_IN_INDEX),
        ("getter", GETTER_IN_INDEX),
    ] {
        let rust = rust_of(source);
        let norm: String = rust.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            norm.contains("__ts_aot_array_set"),
            "{label}: an accepted index write must call the runtime setter; got:\n{norm}"
        );
        assert!(
            !norm.contains("E0516"),
            "{label}: the accepted write must not mention the refusal code"
        );
    }
}
