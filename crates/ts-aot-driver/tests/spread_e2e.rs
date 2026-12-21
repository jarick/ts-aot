use ts_aot_driver::{CompileOptions, Driver, DriverOutput};

mod common;

fn compile(src: &str) -> DriverOutput {
    let opts = CompileOptions {
        module: false,
        ..CompileOptions::default()
    };
    Driver::new().compile_source("test.ts", src, &opts)
}

#[test]
fn e2e_array_spread_emits_concat_call() {
    let out = compile(
        r"
        function f(a: i64[]): i64[] {
            return [...a, 1];
        }
        ",
    );
    assert!(!out.has_errors(), "must compile; got {:?}", out.diagnostics);
    let rust = out.rust_source.clone().expect("emit");
    let rust = common::normalize_rust(&rust);
    assert!(
        rust.contains("__ts_aot_array_concat"),
        "spread must lower to __ts_aot_array_concat, got:\n{rust}"
    );
    assert!(
        rust.contains("::<"),
        "concat must be monomorphized with turbofish, got:\n{rust}"
    );
}

fn split_top_level_operands(inner: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, c) in inner.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(inner[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(inner[start..].trim());
    out
}

#[test]
fn e2e_array_spread_with_multiple_sources_preserves_operand_sequence() {
    let out = compile(
        r"
        function f(a: i64[], b: i64[]): i64[] {
            return [0, ...a, 1, ...b, 2];
        }
        ",
    );
    assert!(!out.has_errors(), "must compile; got {:?}", out.diagnostics);
    let rust = out.rust_source.clone().expect("emit");
    let rust = common::normalize_rust(&rust);
    let call_marker = "__ts_aot_array_concat::<i64>(";
    let call_start = rust.find(call_marker).expect("concat call must be present");
    let after = &rust[call_start + call_marker.len()..];
    let after = after
        .split("in __ctx . arena ;")
        .nth(1)
        .expect("concat must build a bumpalo vec");
    let inner_end = after.find(']').expect("concat call must terminate with ]");
    let inner = &after[..inner_end];
    let inner = inner.trim_start();
    let operands = split_top_level_operands(inner);
    let named_temps: Vec<&str> = operands
        .iter()
        .map(|op| {
            let op = op.strip_suffix(" . clone ()").unwrap_or(op);
            let op = op
                .strip_prefix("ts_aot_runtime::__ts_aot_array_copy (__ctx, & ")
                .and_then(|rest| rest.strip_suffix(')'))
                .unwrap_or(op);
            if op.starts_with("__tmp") { "__tmp" } else { op }
        })
        .collect();
    assert_eq!(
        named_temps,
        vec!["__tmp", "a", "__tmp", "b", "__tmp"],
        "[0, ...a, 1, ...b, 2] must lower to [temp (literal 0), a (spread), temp (literal 1), b (spread), temp (literal 2)] in source order, got:\n{rust}"
    );
}

#[test]
fn e2e_array_without_spread_uses_array_create() {
    let out = compile(
        r"
        function f(): i64[] {
            return [1, 2, 3];
        }
        ",
    );
    assert!(!out.has_errors(), "must compile; got {:?}", out.diagnostics);
    let rust = out.rust_source.clone().expect("emit");
    let rust = common::normalize_rust(&rust);
    assert!(
        rust.contains("__ts_aot_array_create"),
        "plain literal must lower to __ts_aot_array_create, got:\n{rust}"
    );
    assert!(
        !rust.contains("__ts_aot_array_concat"),
        "plain literal must NOT use concat, got:\n{rust}"
    );
}
