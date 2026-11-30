use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};

static NODE_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn p0018_message(out: &DriverOutput, label: &str) -> String {
    match out
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "P0018")
    {
        Some(diagnostic) => diagnostic.message.clone(),
        None => panic!(
            "{label}: expected a P0018 diagnostic; got {:?}",
            out.diagnostics
        ),
    }
}

fn node_number(label: &str, source: &str) -> String {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rv3_skel_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let file = dir.join("fixture.mts");
    std::fs::write(&file, format!("{source}\nconsole.log(got());\n"))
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

const PRESENT_ELEMENT_DECLARATION: &str = "function f(x: string): number { \
     var [x] = [7]; return x as number; } \
     export function got(): number { return f(\"s\"); }";

const PRESENT_ELEMENT_ASSIGNMENT: &str = "export function got(): number { \
     let y: string = \"s\"; [y] = [7]; return 1; }";

const ABSENT_ELEMENT: &str = "function f(x: number): number { \
     const arr: number[] = []; var [x] = arr; return 1; } \
     export function got(): number { return f(1); }";

const UNDEFINABLE_ELEMENT: &str = "function f(x: number): number { \
     const arr: (number | undefined)[] = [1, undefined]; var [x] = arr; return 1; } \
     export function got(): number { return f(1); }";

#[test]
fn a_present_destructured_element_reports_the_incompatible_read_and_target_types() {
    assert_eq!(
        node_number("present_declaration", PRESENT_ELEMENT_DECLARATION),
        "7",
        "node runs the one-element literal destructuring and reads 7"
    );
    let out = compile(PRESENT_ELEMENT_DECLARATION);
    let message = p0018_message(&out, "present_declaration");
    assert!(
        message.contains("element of type `number`"),
        "the refusal must name the read type of the present element; got: {message}"
    );
    assert!(
        message.contains("has type `string`"),
        "the refusal must name the target binding's type; got: {message}"
    );
    assert!(
        !message.contains("may be absent"),
        "the literal `[7]` has exactly one element, so the element cannot be absent; got: {message}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn a_present_destructuring_assignment_reports_the_incompatible_read_and_target_types() {
    assert_eq!(
        node_number("present_assignment", PRESENT_ELEMENT_ASSIGNMENT),
        "1",
        "node runs the one-element literal destructuring assignment"
    );
    let out = compile(PRESENT_ELEMENT_ASSIGNMENT);
    let message = p0018_message(&out, "present_assignment");
    assert!(
        message.contains("element has type `number`"),
        "the refusal must name the read type of the present element; got: {message}"
    );
    assert!(
        message.contains("target's type is `string`"),
        "the refusal must name the assignment target's type; got: {message}"
    );
    assert!(
        !message.contains("may be `undefined`"),
        "the literal `[7]` has exactly one element, so the element cannot be `undefined`; \
         got: {message}"
    );
    assert!(
        out.rust_source.is_none(),
        "a refused source must not emit rust; got:\n{}",
        out.rust_source.unwrap_or_default()
    );
}

#[test]
fn an_absent_or_undefinable_element_keeps_the_absent_diagnostic() {
    for (label, source) in [
        ("absent", ABSENT_ELEMENT),
        ("undefinable", UNDEFINABLE_ELEMENT),
    ] {
        assert_eq!(
            node_number(label, source),
            "1",
            "{label}: node must run the fixture"
        );
        let out = compile(source);
        let message = p0018_message(&out, label);
        assert!(
            message.contains("may be absent"),
            "{label}: the element really can be absent, so the message must say so; got: {message}"
        );
        assert!(
            !message.contains("would not compile"),
            "{label}: an absent element is not a plain type mismatch; got: {message}"
        );
        assert!(
            out.rust_source.is_none(),
            "{label}: a refused source must not emit rust; got:\n{}",
            out.rust_source.unwrap_or_default()
        );
    }
}
