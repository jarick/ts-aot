use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::run_generated_crate_output;

#[derive(Debug, Clone, Copy)]
enum CrateOutcome {
    Prints(&'static str),
    Aborts(&'static str),
    Refused(&'static str),
    FailsToBuild(&'static str),
}

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct NodeFixture(std::path::PathBuf);

impl Drop for NodeFixture {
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

fn node_prints(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_m12_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _fixture = NodeFixture(dir.clone());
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

fn pin(label: &str, source: &str, node_expected: &str, outcome: CrateOutcome) {
    let node = node_prints(label, source);
    assert_eq!(
        node, node_expected,
        "{label}: the node oracle must stay {node_expected:?}; node printed {node:?}"
    );
    let compiled = compile(source);
    match outcome {
        CrateOutcome::Refused(code) => {
            let codes: Vec<&str> = compiled
                .diagnostics
                .errors()
                .map(|diagnostic| diagnostic.code.as_str())
                .collect();
            assert!(
                codes.contains(&code),
                "{label}: node prints {node:?}, so the frontend must keep refusing this shape with \
                 {code} instead of emitting a divergent representation; got {codes:?} with \
                 diagnostics {:?}",
                compiled.diagnostics
            );
            assert!(
                compiled.rust_source.is_none(),
                "{label}: a refused shape must not emit Rust"
            );
        }
        CrateOutcome::Prints(expected)
        | CrateOutcome::Aborts(expected)
        | CrateOutcome::FailsToBuild(expected) => {
            let rust = compiled.rust_source.unwrap_or_else(|| {
                panic!(
                    "{label}: the shape must still compile into Rust; got {:?}",
                    compiled.diagnostics
                )
            });
            let package = format!("{label}_pkg");
            let main = main_that_prints(&package, &rust);
            let output = run_generated_crate_output(&package, &rust, &main);
            let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            match (outcome, output.status.success()) {
                (CrateOutcome::Prints(_), true) => {
                    let printed = stdout.trim();
                    assert_eq!(
                        printed, expected,
                        "{label}: node prints {node:?} and the crate is pinned at {expected:?}; got \
                         {printed:?}"
                    );
                }
                (CrateOutcome::Aborts(_), false) => {
                    assert!(
                        stderr.contains(expected),
                        "{label}: node prints {node:?}, so the crate is pinned to abort with \
                         {expected:?}; stderr:\n{stderr}"
                    );
                }
                (CrateOutcome::FailsToBuild(_), false) => {
                    assert!(
                        stderr.contains(expected),
                        "{label}: node prints {node:?} and the generated crate is pinned to fail \
                         building with {expected:?}; stderr:\n{stderr}"
                    );
                }
                _ => panic!(
                    "{label}: the pinned outcome {outcome:?} does not match the crate's status; \
                     stdout:\n{stdout}\nstderr:\n{stderr}"
                ),
            }
        }
    }
}

const ALIAS_LOCAL: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const t = a; a[0] = 9; return t[0]; }";

const PARAM_WRITE: &str = "function f(x: number[]): void { x[0] = 9; } \
     export function got(): number { const a: number[] = [1, 2, 3]; f(a); return a[0]; }";

const CLASS_FIELD_PUSH_ALIAS: &str = "class Box { a: number[] = [1, 2, 3]; \
     m(): number { const t: number[] = this.a; t.push(9); return this.a[t.length - 1]; } } \
     export function got(): number { return new Box().m(); }";

const EMPTY_READ: &str = "export function got(): number { const a: number[] = []; return a[0]; }";

const ALIAS_PUSH_LENGTH: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const b = a; b.push(4); return a.length; }";

const NESTED_ALIAS: &str = "export function got(): number { \
     const m: number[][] = [[1], [2]]; const r = m[0]; m[0][0] = 9; return r[0]; }";

const PARAM_ALIAS_PAIR: &str = "function f(x: number[], y: number[]): number { x[0] = 9; return y[0]; } \
     export function got(): number { const a: number[] = [1, 2, 3]; return f(a, a); }";

const TWO_FIELDS: &str = "class Pair { x: number[]; y: number[]; \
     constructor() { const a: number[] = [1, 2, 3]; this.x = a; this.y = a; } \
     m(): number { this.x[0] = 9; return this.y[0]; } } \
     export function got(): number { return new Pair().m(); }";

const EMPTY_LITERAL_INDEX: &str = "export function got(): number { return [][0]; }";

const READ_PAST_END: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; return a[5]; }";

const NEGATIVE_INDEX: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; return a[-1]; }";

const FRACTIONAL_INDEX: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; return a[1.5]; }";

#[test]
fn a_local_alias_shares_the_array_in_node_and_copies_it_in_the_crate() {
    pin(
        "m12_alias_local",
        ALIAS_LOCAL,
        "9",
        CrateOutcome::Prints("1"),
    );
}

#[test]
fn a_parameter_write_is_visible_at_the_call_site_in_node_and_lost_in_the_crate() {
    pin(
        "m12_param_write",
        PARAM_WRITE,
        "9",
        CrateOutcome::Prints("1"),
    );
}

#[test]
fn a_class_field_push_through_an_alias_is_a_range_error_in_the_crate() {
    pin(
        "m12_class_field_push_alias",
        CLASS_FIELD_PUSH_ALIAS,
        "9",
        CrateOutcome::Aborts("RangeError: the AOT array cannot read index 3 while its length is 3"),
    );
}

#[test]
fn reading_index_zero_of_an_empty_array_is_undefined_in_node_and_a_range_error_in_the_crate() {
    pin(
        "m12_empty_read",
        EMPTY_READ,
        "undefined",
        CrateOutcome::Aborts("RangeError: the AOT array cannot read index 0 while its length is 0"),
    );
}

#[test]
fn a_push_through_an_alias_lengthens_the_original_in_node_and_not_in_the_crate() {
    pin(
        "m12_alias_push_length",
        ALIAS_PUSH_LENGTH,
        "4",
        CrateOutcome::Prints("3"),
    );
}

#[test]
fn a_nested_alias_shares_the_inner_array_in_node_and_copies_it_in_the_crate() {
    pin(
        "m12_nested_alias",
        NESTED_ALIAS,
        "9",
        CrateOutcome::Prints("1"),
    );
}

#[test]
fn two_parameters_aliasing_one_array_share_it_in_node_and_copy_it_in_the_crate() {
    pin(
        "m12_param_alias_pair",
        PARAM_ALIAS_PAIR,
        "9",
        CrateOutcome::Prints("1"),
    );
}

#[test]
fn two_fields_holding_one_array_share_it_in_node_and_each_copy_it_in_the_crate() {
    pin("m12_two_fields", TWO_FIELDS, "9", CrateOutcome::Prints("1"));
}

#[test]
fn indexing_an_empty_array_literal_is_undefined_in_node_and_does_not_build_in_the_crate() {
    pin(
        "m12_empty_literal_index",
        EMPTY_LITERAL_INDEX,
        "undefined",
        CrateOutcome::FailsToBuild("cannot index into a value of type `()`"),
    );
}

#[test]
fn an_index_past_the_end_of_a_three_element_array_is_a_range_error_in_the_crate() {
    pin(
        "m12_read_past_end",
        READ_PAST_END,
        "undefined",
        CrateOutcome::Aborts("RangeError: the AOT array cannot read index 5 while its length is 3"),
    );
}

#[test]
fn a_negative_index_is_undefined_in_node_and_refused_with_e0424() {
    pin(
        "m12_negative_index",
        NEGATIVE_INDEX,
        "undefined",
        CrateOutcome::Refused("E0424"),
    );
}

#[test]
fn a_fractional_index_is_undefined_in_node_and_refused_with_e0424() {
    pin(
        "m12_fractional_index",
        FRACTIONAL_INDEX,
        "undefined",
        CrateOutcome::Refused("E0424"),
    );
}
