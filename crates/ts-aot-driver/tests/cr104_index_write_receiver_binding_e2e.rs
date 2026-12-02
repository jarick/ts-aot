use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{run_generated_crate, run_generated_crate_output};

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

fn compact(rust: &str) -> String {
    rust.chars().filter(|c| !c.is_whitespace()).collect()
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

fn run_and_normalize(package: &str, source: &str, expected: &str) -> String {
    let rust = rust_of(source);
    let main = main_that_prints(package, &rust);
    let stdout = run_generated_crate(package, &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, expected,
        "`node --experimental-strip-types` v26.13.1 prints {expected} for this source, so the \
         generated crate must print {expected}; got `{printed}` with stdout:\n{stdout}"
    );
    compact(&rust)
}

fn node_prints(label: &str, source: &str) -> String {
    let dir = std::env::temp_dir().join(format!("ts_aot_cr104_{}_{}", std::process::id(), label));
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
    assert!(
        output.status.success(),
        "{label}: node --experimental-strip-types must run the fixture;\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

const CAPTURED_LOCAL_RECEIVER: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const swap = (): number => { a = b; return 0; }; \
     a[swap()] = 5; return a[0] * 10 + b[0]; }";

const GLOBAL_RECEIVER: &str = "let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     function swap(): number { a = b; return 0; } \
     export function got(): number { a[swap()] = 5; return a[0] * 10 + b[0]; }";

const OWNED_GLOBAL_RECEIVER: &str = "class C { v: number = 0; constructor(v: number) { this.v = v; } } \
     let a: C[] = [new C(0), new C(0), new C(0)]; \
     const b: C[] = [new C(7), new C(7), new C(7)]; \
     function swap(): number { a = b; return 0; } \
     export function got(): number { a[swap()] = new C(9); return a[0].v * 10 + b[0].v; }";

const CLASS_FIELD_RECEIVER: &str = "class Box { a: number[] = [0, 0, 0]; \
     b: number[] = [7, 7, 7]; \
     swap(): number { this.a = this.b; return 0; } \
     got(): number { this.a[this.swap()] = 5; return this.a[0] * 10 + this.b[0]; } } \
     export function got(): number { return new Box().got(); }";

const APPEND_ON_A_PLACE_RECEIVER: &str = "const g: number[] = [1, 2, 3]; \
     export function got(): number { g[g.length] = 5; return g.length * 100 + g[3]; }";

const INDEX_THAT_ONLY_READS: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const k = (): number => a[0]; \
     a[k()] = 9; return a[0] * 10 + a[1]; }";

const PLAIN_LOCAL_SEQUENCE_REBIND: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     a[(a = b, 0)] = 5; return a[0] * 10 + b[0]; }";

const CALL_RECEIVER_ORDER: &str = "const g: number[] = [0, 0, 0]; const order: number[] = []; \
     function recv(): number[] { order.push(1); return g; } \
     function idx(): number { order.push(2); return 0; } \
     export function got(): number { recv()[idx()] = 1; return order[0] * 10 + order[1]; }";

const COMPOUND_UPDATE_WITH_A_CALL_INDEX: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const swap = (): number => { a = b; return 0; }; \
     a[swap()] += 1; return a[0] * 10 + b[0]; }";

const COMPOUND_UPDATE_WITH_A_HOISTED_INDEX: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const swap = (): number => { a = b; return 0; }; \
     const i = swap(); a[i] += 1; return a[0] * 10 + b[0]; }";

const METHOD_CALL_IN_INDEX: &str = "class C { n(): number { return 1; } } \
     export function got(): number { const a: number[] = [1, 2, 3]; const c = new C(); \
     a[c.n()] = 5; return a[1] * 10 + a[0]; }";

const METHOD_CALL_ON_A_TEMPORARY_IN_INDEX: &str = "class C { n(): number { return 1; } } \
     export function got(): number { const a: number[] = [1, 2, 3]; \
     a[new C().n()] = 5; return a[1] * 10 + a[0]; }";

const STATIC_METHOD_CALL_IN_INDEX: &str = "class C { static n(): number { return 1; } } \
     export function got(): number { const a: number[] = [1, 2, 3]; \
     a[C.n()] = 5; return a[1] * 10 + a[0]; }";

const METHOD_THAT_REBINDS_THE_RECEIVER: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     class C { n(): number { a = b; return 0; } } \
     export function got(): number { a[new C().n()] = 5; return a[0] * 10 + b[0]; }";

const CONSTRUCTOR_THAT_REBINDS_THE_RECEIVER: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     class C { constructor() { a = b; } } \
     export function got(): number { a[(new C(), 0)] = 5; return a[0] * 10 + b[0]; }";

const CONSTRUCTOR_REBIND_THROUGH_A_CALL: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     class C { constructor() { a = b; } } \
     function f(): number { new C(); return 0; } \
     export function got(): number { a[f()] = 5; return a[0] * 10 + b[0]; }";

const GETTER_THAT_REBINDS_THE_RECEIVER: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     class C { get n(): number { a = b; return 0; } } \
     export function got(): number { a[new C().n] = 5; return a[0] * 10 + b[0]; }";

const SEQUENCE_REBIND_IN_THE_RIGHT_HAND_SIDE: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     a[0] = (a = b, 5); return a[0] * 10 + b[0]; }";

const CALL_REBIND_IN_THE_RIGHT_HAND_SIDE: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     function f(): number { a = b; return 5; } \
     export function got(): number { a[0] = f(); return a[0] * 10 + b[0]; }";

const CLOSURE_REBIND_IN_THE_RIGHT_HAND_SIDE: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     a[0] = (() => { a = b; return 5; })(); return a[0] * 10 + b[0]; }";

const CONSTRUCTOR_REBIND_IN_THE_RIGHT_HAND_SIDE: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     class C { constructor() { a = b; } } \
     export function got(): number { a[0] = (new C(), 5); return a[0] * 10 + b[0]; }";

const COMPOUND_RIGHT_HAND_SIDE_REBIND: &str = "let a: number[] = [0, 0, 0]; \
     const b: number[] = [7, 7, 7]; \
     function f(): number { a = b; return 5; } \
     export function got(): number { a[0] += f(); return a[0] * 10 + b[0]; }";

const READ_ONLY_RIGHT_HAND_SIDE_CALL: &str = "export function got(): number { \
     const a: number[] = [1, 2, 3]; const f = (): number => 4; \
     a[0] = f(); return a[0] * 10 + a[1]; }";

const HOISTED_INDEX_WITH_AN_ALIASED_REBIND: &str = "export function got(): number { \
     let a: number[] = [0, 0, 0]; const b: number[] = [7, 7, 7]; \
     const swap = (): number => { a = b; return 0; }; \
     const i = swap(); a[i] = 5; return a[0] * 10 + b[0]; }";

fn assert_refused_with_e0516(source: &str) {
    let out = compile(source);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0516"),
        "an index call that may reassign the receiver binding must be refused with E0516; got \
         {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused index update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn a_captured_local_receiver_reassigned_by_the_index_is_refused() {
    assert_refused_with_e0516(CAPTURED_LOCAL_RECEIVER);
}

#[test]
fn a_mutable_global_receiver_reassigned_by_the_index_is_refused() {
    assert_refused_with_e0516(GLOBAL_RECEIVER);
}

#[test]
fn an_owned_global_receiver_reassigned_by_the_index_is_refused() {
    assert_refused_with_e0516(OWNED_GLOBAL_RECEIVER);
}

#[test]
fn a_class_field_receiver_reassigned_by_the_index_is_refused() {
    assert_refused_with_e0516(CLASS_FIELD_RECEIVER);
}

#[test]
fn an_append_on_a_place_receiver_still_appends() {
    run_and_normalize("cr104_append_place", APPEND_ON_A_PLACE_RECEIVER, "405");
}

#[test]
fn an_index_that_only_reads_still_writes_the_receiver() {
    run_and_normalize("cr104_index_only_reads", INDEX_THAT_ONLY_READS, "19");
}

#[test]
fn a_plain_local_receiver_rebound_by_a_sequence_still_matches_node() {
    run_and_normalize(
        "cr104_plain_local_sequence",
        PLAIN_LOCAL_SEQUENCE_REBIND,
        "77",
    );
}

#[test]
fn a_call_receiver_is_still_evaluated_before_the_index() {
    run_and_normalize("cr104_call_receiver_order", CALL_RECEIVER_ORDER, "12");
}

#[test]
fn a_compound_update_whose_index_calls_is_refused() {
    let out = compile(COMPOUND_UPDATE_WITH_A_CALL_INDEX);
    let codes: Vec<&str> = out
        .diagnostics
        .errors()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(
        codes.contains(&"E0516"),
        "a compound update whose index calls a function while the receiver is a reassignable \
         place must be refused with E0516; got {codes:?} with diagnostics {:?}",
        out.diagnostics
    );
    assert!(
        out.rust_source.is_none(),
        "a refused compound update must not emit Rust; got:\n{:?}",
        out.rust_source
    );
}

#[test]
fn a_method_call_in_the_index_of_a_class_receiver_still_writes() {
    run_and_normalize("cr104_method_index", METHOD_CALL_IN_INDEX, "51");
}

#[test]
fn a_method_call_on_a_temporary_class_receiver_still_writes() {
    run_and_normalize(
        "cr104_method_temporary_index",
        METHOD_CALL_ON_A_TEMPORARY_IN_INDEX,
        "51",
    );
}

#[test]
fn a_static_method_call_in_the_index_still_writes() {
    run_and_normalize(
        "cr104_static_method_index",
        STATIC_METHOD_CALL_IN_INDEX,
        "51",
    );
}

#[test]
fn a_method_that_rebinds_the_receiver_is_refused() {
    assert_refused_with_e0516(METHOD_THAT_REBINDS_THE_RECEIVER);
}

#[test]
fn a_constructor_that_rebinds_the_receiver_is_refused() {
    assert_refused_with_e0516(CONSTRUCTOR_THAT_REBINDS_THE_RECEIVER);
}

#[test]
fn a_constructor_rebind_reached_through_a_call_is_refused() {
    assert_refused_with_e0516(CONSTRUCTOR_REBIND_THROUGH_A_CALL);
}

#[test]
fn a_getter_that_rebinds_the_receiver_is_refused() {
    assert_refused_with_e0516(GETTER_THAT_REBINDS_THE_RECEIVER);
}

#[test]
fn a_sequence_rebind_in_the_right_hand_side_is_refused() {
    assert_refused_with_e0516(SEQUENCE_REBIND_IN_THE_RIGHT_HAND_SIDE);
}

#[test]
fn a_call_that_rebinds_the_receiver_in_the_right_hand_side_is_refused() {
    assert_refused_with_e0516(CALL_REBIND_IN_THE_RIGHT_HAND_SIDE);
}

#[test]
fn a_closure_that_rebinds_the_receiver_in_the_right_hand_side_is_refused() {
    assert_refused_with_e0516(CLOSURE_REBIND_IN_THE_RIGHT_HAND_SIDE);
}

#[test]
fn a_constructor_that_rebinds_the_receiver_in_the_right_hand_side_is_refused() {
    assert_refused_with_e0516(CONSTRUCTOR_REBIND_IN_THE_RIGHT_HAND_SIDE);
}

#[test]
fn a_compound_update_whose_right_hand_side_rebinds_the_receiver_is_refused() {
    assert_refused_with_e0516(COMPOUND_RIGHT_HAND_SIDE_REBIND);
}

#[test]
fn a_read_only_call_in_the_right_hand_side_still_writes() {
    run_and_normalize("cr104_read_only_rhs", READ_ONLY_RIGHT_HAND_SIDE_CALL, "42");
}

#[test]
fn a_compound_update_with_a_hoisted_index_pins_node_88_and_the_crate_87() {
    assert_eq!(
        node_prints("cr104_hoisted_oracle", COMPOUND_UPDATE_WITH_A_HOISTED_INDEX),
        "88",
        "the node oracle for this fixture is 88: `a = b` shares one array in JavaScript, so the \
         hoisted `a[i] += 1` writes the shared array and both `a[0]` and `b[0]` read 8"
    );
    let rust = rust_of(COMPOUND_UPDATE_WITH_A_HOISTED_INDEX);
    let main = main_that_prints("cr104_compound_hoisted_index", &rust);
    let stdout = run_generated_crate("cr104_compound_hoisted_index", &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, "87",
        "this AOT target copies an array on assignment, so after `a = b` the crate's `a` is a copy \
         of `b` and the hoisted `a[i] += 1` leaves `b[0]` at 7; node reaches 88 through the array \
         alias this target cannot represent, so the crate prints 87; got `{printed}` with \
         stdout:\n{stdout}"
    );
}

#[test]
fn a_hoisted_index_that_rebinds_an_aliased_array_pins_node_55_and_the_crate_57() {
    assert_eq!(
        node_prints(
            "cr104_hoisted_alias_oracle",
            HOISTED_INDEX_WITH_AN_ALIASED_REBIND
        ),
        "55",
        "the node oracle is 55: `a = b` shares one array in JavaScript, so `a[0] = 5` also writes \
         `b[0]`"
    );
    let rust = rust_of(HOISTED_INDEX_WITH_AN_ALIASED_REBIND);
    let main = main_that_prints("cr104_hoisted_alias", &rust);
    let stdout = run_generated_crate("cr104_hoisted_alias", &rust, &main);
    let printed = stdout.lines().last().unwrap_or_default().trim().to_owned();
    assert_eq!(
        printed, "57",
        "the crate copies `b` into `a`, so `a[0] = 5` leaves `b[0]` at 7 and the crate prints 57 \
         where node prints 55; the hoisted-index workaround named by E0516 is node-faithful only \
         while no other binding observes the reassigned array; got `{printed}` with \
         stdout:\n{stdout}"
    );
}

#[test]
fn a_fractional_index_write_is_still_refused_at_runtime() {
    let source = "const g: number[] = [100, 200, 300]; \
         export function got(): number { const k: number = 1.5; g[k] = 9; return g.length; }";
    let rust = rust_of(source);
    let main = main_that_prints("cr104_fractional_write", &rust);
    let output = run_generated_crate_output("cr104_fractional_write", &rust, &main);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "a fractional array index write must abort instead of writing the wrong slot; stderr:\n{stderr}"
    );
    assert!(
        stderr.contains("is not a valid array index"),
        "the runtime refusal must name the invalid index; stderr:\n{stderr}"
    );
}
