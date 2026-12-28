use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};
use ts_aot_test_support::{check_generated_crate, run_generated_crate, run_generated_crate_output};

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

fn node_output(label: &str, source: &str) -> std::process::Output {
    let counter = NODE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "ts_aot_rd89_node_{}_{}_{}",
        std::process::id(),
        label,
        counter
    ));
    std::fs::create_dir_all(&dir).expect("create the node fixture directory");
    let _directory = NodeFixtureDirectory(dir.clone());
    let file = dir.join("fixture.ts");
    std::fs::write(&file, format!("{source}\nconsole.log(got());\n"))
        .expect("write the node fixture");
    std::process::Command::new("node")
        .arg("--experimental-strip-types")
        .arg(&file)
        .output()
        .expect("run node --experimental-strip-types")
}

fn sync_main(package: &str) -> String {
    format!(
        "use ts_aot_runtime::{{Bump, Ctx, Host}};\n\nstruct NoHost;\nimpl Host for NoHost {{}}\n\n\
         fn main() {{\n    let host = NoHost;\n    let bump = Bump::new();\n    \
         let ctx = Ctx {{ arena: &bump, host: &host }};\n    \
         println!(\"{{}}\", {package}::got(&ctx).to_std_string_lossy());\n}}\n"
    )
}

fn string_matrix_source() -> String {
    let cases = [
        ("len_astral", "(\"😀\".length).toString()"),
        ("len_mixed", "s.length.toString()"),
        ("char_at", "s.charAt(0) + s.charAt(2)"),
        (
            "char_code_at",
            "s.charCodeAt(1).toString() + \",\" + s.charCodeAt(2).toString()",
        ),
        ("code_point_at", "s.codePointAt(1).toString()"),
        ("substring", "s.substring(1, 3)"),
        ("slice", "s.slice(1, 3) + \",\" + s.slice(-3, -1)"),
        (
            "index_of",
            "s.indexOf(\"😀\").toString() + \",\" + s.indexOf(\"b\").toString()",
        ),
        ("concat", "s + \"!\""),
        ("template", "`${s}|${1 + 1}`"),
        (
            "equality",
            "(\"a\" + \"b\") === \"ab\" ? \"true\" : \"false\"",
        ),
        ("object_key", "objectKeyHit()"),
        ("json", "JSON.stringify(jt)"),
        ("json_opt_some", "JSON.stringify(opt)"),
        ("json_opt_none", "JSON.stringify(none)"),
        ("for_of", "forOfChars()"),
        ("escape", "\"\\u{1F600}\""),
    ];
    let mut body = String::new();
    for (index, (label, expression)) in cases.iter().enumerate() {
        writeln!(
            body,
            "  out = out + \"s{index}|{label}|\" + ({expression}) + \"\\n\";"
        )
        .expect("write to String");
    }
    format!(
        "function objectKeyHit(): string {{\n\
         \x20 const o = {{ \"ab\": \"hit\", \"cd\": \"v\" }};\n\
         \x20 return o.ab + \",\" + o.cd;\n\
         }}\n\
         function forOfChars(): string {{\n\
         \x20 let chars: string = \"\";\n\
         \x20 for (const ch of \"x😀y\") {{ chars = chars + ch + \".\"; }}\n\
         \x20 return chars;\n\
         }}\n\
         export function got(): string {{\n\
         \x20 let out: string = \"\";\n\
         \x20 const s: string = \"a😀b\";\n\
         \x20 const jt: string = \"😀\\n\\\"\";\n\
         \x20 const opt: string | null = \"hi\";\n\
         \x20 const none: string | null = null;\n\
         {body}  return out;\n\
         }}\n"
    )
}

fn unicode_matrix_source() -> String {
    let cases = [
        ("upper_ascii", "\"abc\".toUpperCase()"),
        ("upper_sharp_s", "\"ß\".toUpperCase()"),
        ("lower_dotted_i", "\"İ\".toLowerCase()"),
        ("lower_capital_sharp_s", "\"ẞ\".toLowerCase()"),
        ("nfc", "\"e\\u0301\".normalize(\"NFC\")"),
        ("nfd", "\"\\u00e9\".normalize(\"NFD\")"),
        ("nfkc", "\"ﬁ\".normalize(\"NFKC\")"),
        ("nfkd", "\"ﬁ\".normalize(\"NFKD\")"),
        ("normalize_default", "\"e\\u0301\".normalize()"),
        ("locale_upper_tr", "\"i\".toLocaleUpperCase(\"tr\")"),
        ("locale_lower_tr", "\"I\".toLocaleLowerCase(\"tr\")"),
        ("locale_upper_az", "\"i\".toLocaleUpperCase(\"az\")"),
        ("locale_upper_default", "\"i\".toLocaleUpperCase()"),
        (
            "locale_upper_unknown",
            "\"i\".toLocaleUpperCase(\"invalid\")",
        ),
        ("locale_upper_en", "\"i\".toLocaleUpperCase(\"en-US\")"),
    ];
    let mut body = String::new();
    for (index, (label, expression)) in cases.iter().enumerate() {
        writeln!(
            body,
            "  out = out + \"u{index}|{label}|\" + ({expression}) + \"\\n\";"
        )
        .expect("write to String");
    }
    format!(
        "export function got(): string {{\n\
         \x20 let out: string = \"\";\n\
         {body}  return out;\n\
         }}\n"
    )
}

#[test]
fn string_matrix_matches_node() {
    let source = string_matrix_source();
    let node = node_output("rd89_string", &source);
    assert!(
        node.status.success(),
        "the node oracle must evaluate the matrix:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
    let output = compile(&source);
    assert!(
        !output.has_errors(),
        "the matrix must compile through the full pipeline; got {:?}",
        output.diagnostics
    );
    let rust = output
        .rust_source
        .expect("emit-crate must populate rust_source");
    for helper in [
        "__ts_aot_string_concat",
        "__ts_aot_string_len",
        "__ts_aot_string_char_at",
        "__ts_aot_string_char_code_at",
        "__ts_aot_string_code_point_at",
        "__ts_aot_string_substring_utf16",
        "__ts_aot_string_slice_utf16",
        "__ts_aot_string_index_of",
        "__ts_aot_array_from_string",
        "__ts_aot_json_stringify_string",
    ] {
        assert!(
            rust.contains(helper),
            "the matrix must call {helper}; got:\n{rust}"
        );
    }
    check_generated_crate("rd89_string", &rust);
    let stdout = run_generated_crate("rd89_string", &rust, &sync_main("rd89_string"));
    assert_eq!(
        stdout.trim(),
        node_text,
        "the generated crate must print what node prints"
    );
}

#[test]
fn unicode_matrix_matches_node() {
    let source = unicode_matrix_source();
    let node = node_output("rd89_unicode", &source);
    assert!(
        node.status.success(),
        "the node oracle must evaluate the matrix:\n{}",
        String::from_utf8_lossy(&node.stderr)
    );
    let node_text = String::from_utf8_lossy(&node.stdout).trim().to_owned();
    let output = compile(&source);
    assert!(
        !output.has_errors(),
        "the matrix must compile through the full pipeline; got {:?}",
        output.diagnostics
    );
    let rust = output
        .rust_source
        .expect("emit-crate must populate rust_source");
    for helper in [
        "__ts_aot_string_normalize",
        "__ts_aot_string_to_upper_case",
        "__ts_aot_string_to_lower_case",
        "__ts_aot_string_to_locale_upper_case",
        "__ts_aot_string_to_locale_lower_case",
    ] {
        assert!(
            rust.contains(helper),
            "the matrix must call {helper}; got:\n{rust}"
        );
    }
    check_generated_crate("rd89_unicode", &rust);
    let stdout = run_generated_crate("rd89_unicode", &rust, &sync_main("rd89_unicode"));
    assert_eq!(
        stdout.trim(),
        node_text,
        "the generated crate must print what node prints"
    );
}

#[test]
fn invalid_normalization_form_aborts_like_node() {
    for (index, form) in ["BAD", "", "nfc"].into_iter().enumerate() {
        let label = format!("rd89_norm_bad_{index}");
        let source =
            format!("export function got(): string {{ return \"abc\".normalize(\"{form}\"); }}");
        let node = node_output(&label, &source);
        assert!(
            !node.status.success(),
            "{label}: node must reject the invalid normalization form"
        );
        let node_stderr = String::from_utf8_lossy(&node.stderr);
        let message = "RangeError: The normalization form should be one of NFC, NFD, NFKC, NFKD.";
        assert!(
            node_stderr.contains(message),
            "{label}: node must report {message:?};\n{node_stderr}"
        );
        let output = compile(&source);
        assert!(
            !output.has_errors(),
            "{label}: the source must compile; got {:?}",
            output.diagnostics
        );
        let rust = output
            .rust_source
            .expect("emit-crate must populate rust_source");
        check_generated_crate(&label, &rust);
        let generated = run_generated_crate_output(&label, &rust, &sync_main(&label));
        assert!(
            !generated.status.success(),
            "{label}: the generated crate must abort"
        );
        let stderr = String::from_utf8_lossy(&generated.stderr);
        assert!(
            stderr.contains(message),
            "{label}: the abort must report {message:?};\n{stderr}"
        );
    }
}

#[test]
fn invalid_locale_aborts_like_node() {
    for (index, locale) in ["", "en_US", "123"].into_iter().enumerate() {
        let label = format!("rd89_locale_bad_{index}");
        let source = format!(
            "export function got(): string {{ return \"i\".toLocaleUpperCase(\"{locale}\"); }}"
        );
        let node = node_output(&label, &source);
        assert!(
            !node.status.success(),
            "{label}: node must reject the invalid locale"
        );
        let node_stderr = String::from_utf8_lossy(&node.stderr);
        let message = format!("RangeError: Invalid language tag: {locale}");
        assert!(
            node_stderr.contains(&message),
            "{label}: node must report {message:?};\n{node_stderr}"
        );
        let output = compile(&source);
        assert!(
            !output.has_errors(),
            "{label}: the source must compile; got {:?}",
            output.diagnostics
        );
        let rust = output
            .rust_source
            .expect("emit-crate must populate rust_source");
        check_generated_crate(&label, &rust);
        let generated = run_generated_crate_output(&label, &rust, &sync_main(&label));
        assert!(
            !generated.status.success(),
            "{label}: the generated crate must abort"
        );
        let stderr = String::from_utf8_lossy(&generated.stderr);
        assert!(
            stderr.contains(&message),
            "{label}: the abort must report {message:?};\n{stderr}"
        );
    }
}
