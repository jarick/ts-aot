use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static GENERATED_CRATE_COUNTER: AtomicU64 = AtomicU64::new(0);
static GENERATED_CRATE_NONCE: OnceLock<u64> = OnceLock::new();

fn generated_crate_nonce() -> u64 {
    *GENERATED_CRATE_NONCE.get_or_init(|| {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
            });
        nanos.rotate_left(29) ^ u64::from(std::process::id())
    })
}

struct Cleanup {
    dir: PathBuf,
    target_dir: PathBuf,
    key: String,
    lib: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        reap_target_artifacts(&self.target_dir, &self.key, &self.lib);
    }
}

fn remove_entry(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

fn is_metadata_hash(hash: &str) -> bool {
    hash.len() == 16
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn metadata_hash_suffixes(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter_map(|name| name.rsplit_once('-'))
        .map(|(_, hash)| hash)
        .filter(|hash| is_metadata_hash(hash))
        .map(|hash| format!("-{hash}"))
        .collect()
}

fn reap_target_artifacts(target_dir: &Path, key: &str, lib: &str) {
    let debug = target_dir.join("debug");
    let lib_prefix = format!("lib{lib}-");
    let mut fingerprint_names: Vec<String> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(debug.join(".fingerprint")) {
        let entries: Vec<_> = entries.flatten().collect();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(key) {
                continue;
            }
            fingerprint_names.push(name);
            remove_entry(&entry.path());
        }
    }
    let suffixes = metadata_hash_suffixes(&fingerprint_names);
    for dir in [
        debug.clone(),
        debug.join("deps"),
        debug.join("build"),
        debug.join("incremental"),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let entries: Vec<_> = entries.flatten().collect();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stem = name.split('.').next().unwrap_or(&name);
            if name.starts_with(key)
                || (stem.starts_with(&lib_prefix)
                    && suffixes.iter().any(|suffix| stem.ends_with(suffix)))
            {
                remove_entry(&entry.path());
            }
        }
    }
}

const GENERATED_LIB_NAME_LIMIT: usize = 12;

fn lib_name(package: &str) -> String {
    package
        .replace('-', "_")
        .chars()
        .take(GENERATED_LIB_NAME_LIMIT)
        .collect()
}

fn generated_crate_manifest(unique: &str, package: &str, runtime: &str) -> String {
    let lib_name = lib_name(package);
    format!(
        "[package]\nname = \"{unique}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
         [lib]\nname = \"{lib_name}\"\npath = \"src/lib.rs\"\n\n\
         [workspace]\n\n[dependencies]\nts-aot-runtime = {{ path = \"{runtime}\" }}\n"
    )
}

fn generated_main_source(lib: &str, package: &str, main: &str) -> String {
    let alias = package.replace('-', "_");
    if lib == alias {
        main.to_owned()
    } else {
        let separator = if main.ends_with('\n') { "" } else { "\n" };
        format!("{main}{separator}extern crate {lib} as {alias};\n")
    }
}

fn prepare_generated_crate_dir(dir: &Path) -> PathBuf {
    let _ = std::fs::remove_dir_all(dir);
    let src = dir.join("src");
    std::fs::create_dir_all(&src).expect("create generated crate src dir");
    src
}

fn materialize_generated_crate(package: &str, rust: &str) -> (PathBuf, String, Cleanup) {
    let nonce = generated_crate_nonce();
    let counter = GENERATED_CRATE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let unique = format!("gc_{counter}_{nonce:x}_");
    let dir = std::env::temp_dir().join(format!("ts_aot_generated_crate_{unique}"));
    let target_dir = generated_crate_target_dir();
    let cleanup = Cleanup {
        dir: dir.clone(),
        target_dir,
        key: unique.clone(),
        lib: lib_name(package),
    };
    let src = prepare_generated_crate_dir(&dir);

    let runtime = concat!(env!("CARGO_MANIFEST_DIR"), "/../ts-aot-runtime").replace('\\', "/");
    let manifest = generated_crate_manifest(&unique, package, &runtime);
    std::fs::write(dir.join("Cargo.toml"), manifest).expect("write generated Cargo.toml");
    std::fs::write(src.join("lib.rs"), rust).expect("write generated lib.rs");
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"),
        dir.join("Cargo.lock"),
    )
    .expect("copy workspace Cargo.lock into the generated crate");

    (dir, unique, cleanup)
}

fn generated_crate_target_dir() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join("gc"),
        _ => std::env::temp_dir().join("ts_aot_generated_crate_target"),
    }
}

fn rustup_toolchain() -> Option<OsString> {
    if let Some(toolchain) = std::env::var_os("RUSTUP_TOOLCHAIN")
        && !toolchain.is_empty()
    {
        return Some(toolchain);
    }
    let cargo = env!("CARGO").replace('\\', "/");
    let (_, rest) = cargo.split_once("/toolchains/")?;
    let (toolchain, _) = rest.split_once('/')?;
    Some(OsString::from(toolchain))
}

fn run_cargo(dir: &Path, args: &[&str]) -> Output {
    let target_dir = generated_crate_target_dir();
    let mut command = Command::new(env!("CARGO"));
    command
        .args(args)
        .arg("--manifest-path")
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target_dir)
        .env("CARGO_INCREMENTAL", "0")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS");
    if let Some(toolchain) = rustup_toolchain() {
        command.env("RUSTUP_TOOLCHAIN", toolchain);
    }
    command.output().expect("run cargo on the generated crate")
}

fn build_generated_crate(package: &str, rust: &str) -> Output {
    let mut last = None;
    for _ in 0..2 {
        let (dir, _name, cleanup) = materialize_generated_crate(package, rust);
        let output = run_cargo(&dir, &["check"]);
        drop(cleanup);
        if output.status.success() {
            return output;
        }
        last = Some(output);
    }
    last.expect("the generated crate build ran at least once")
}

#[must_use]
pub fn run_generated_crate_output(package: &str, rust: &str, main: &str) -> Output {
    let mut last_build = None;
    for _ in 0..2 {
        let (dir, name, cleanup) = materialize_generated_crate(package, rust);
        let main = generated_main_source(&lib_name(package), package, main);
        std::fs::write(dir.join("src").join("main.rs"), main)
            .expect("write generated crate main.rs");
        let build = run_cargo(&dir, &["build", "--quiet", "--bin", &name]);
        if build.status.success() {
            let output = run_cargo(&dir, &["run", "--quiet", "--bin", &name]);
            drop(cleanup);
            return output;
        }
        drop(cleanup);
        last_build = Some(build);
    }
    last_build.expect("the generated crate build ran at least once")
}

pub fn check_generated_crate(package: &str, rust: &str) {
    let output = build_generated_crate(package, rust);
    assert!(
        output.status.success(),
        "a generated crate depending only on ts-aot-runtime must pass `cargo check`;\nstdout:\n{}stderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[must_use]
pub fn run_generated_crate(package: &str, rust: &str, main: &str) -> String {
    let output = run_generated_crate_output(package, rust, main);
    assert!(
        output.status.success(),
        "a generated crate depending only on ts-aot-runtime must build and run;\nstdout:\n{}stderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[track_caller]
pub fn assert_exact_f64(actual: f64, expected: f64) {
    assert!(
        actual.to_bits() == expected.to_bits(),
        "expected {expected} ({:#018x}), got {actual} ({:#018x})",
        expected.to_bits(),
        actual.to_bits()
    );
}

#[cfg(test)]
mod tests {
    use super::{
        GENERATED_LIB_NAME_LIMIT, assert_exact_f64, generated_crate_manifest,
        generated_crate_nonce, generated_main_source, lib_name, materialize_generated_crate,
        metadata_hash_suffixes, prepare_generated_crate_dir, reap_target_artifacts,
        run_generated_crate, run_generated_crate_output,
    };

    fn panics(f: impl FnOnce() + std::panic::UnwindSafe) -> bool {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let result = std::panic::catch_unwind(f);
        std::panic::set_hook(previous);
        result.is_err()
    }

    #[test]
    fn assert_exact_f64_compares_bit_patterns() {
        assert_exact_f64(3.5, 3.5);
        assert_exact_f64(-0.0, -0.0);
        assert_exact_f64(f64::NAN, f64::NAN);
        let nan_payload = f64::from_bits(0x7ff8_0000_0000_0001);
        assert_exact_f64(nan_payload, nan_payload);
        assert!(panics(|| assert_exact_f64(-0.0, 0.0)));
        assert!(panics(|| assert_exact_f64(f64::NAN, 1.0)));
        assert!(panics(|| assert_exact_f64(1.0, f64::NAN)));
        assert!(panics(|| assert_exact_f64(
            f64::from_bits(0x7ff8_0000_0000_0002),
            nan_payload
        )));
    }

    #[test]
    fn only_cargo_metadata_hashes_become_reaping_suffixes() {
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-0123456789abcdef".to_owned()]),
            vec!["-0123456789abcdef".to_owned()]
        );
        assert_eq!(
            metadata_hash_suffixes(&[
                "probe_1_2_-0123456789abcdef".to_owned(),
                "probe_1_2_-fedcba9876543210".to_owned(),
            ]),
            vec![
                "-0123456789abcdef".to_owned(),
                "-fedcba9876543210".to_owned(),
            ]
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-1".to_owned()]),
            Vec::<String>::new()
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-".to_owned()]),
            Vec::<String>::new()
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-0123456789ABCDEF".to_owned()]),
            Vec::<String>::new()
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-0123456789abcde".to_owned()]),
            Vec::<String>::new()
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-0123456789abcdef0".to_owned()]),
            Vec::<String>::new()
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_-0123456789abcdeg".to_owned()]),
            Vec::<String>::new()
        );
        assert_eq!(
            metadata_hash_suffixes(&["probe_1_2_0123456789abcdef".to_owned()]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_stale_generated_crate_dir_is_cleared_before_reuse() {
        let dir = std::env::temp_dir().join(format!(
            "ts_aot_generated_crate_stale_dir_probe_{}",
            std::process::id()
        ));
        let stale_src = dir.join("src");
        std::fs::create_dir_all(&stale_src).expect("create a stale generated crate src dir");
        std::fs::write(stale_src.join("main.rs"), "fn main() {}\n").expect("write stale main.rs");
        let src = prepare_generated_crate_dir(&dir);
        assert_eq!(src, stale_src);
        assert!(src.is_dir());
        assert!(!src.join("main.rs").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_generated_lib_name_is_a_rust_identifier() {
        let manifest = generated_crate_manifest("probe-name_1_2_", "probe-name", "/runtime");
        assert!(manifest.contains("[package]\nname = \"probe-name_1_2_\""));
        assert!(manifest.contains("[lib]\nname = \"probe_name\"\npath = \"src/lib.rs\""));
        assert!(!manifest.contains("name = \"probe-name\""));
        let plain = generated_crate_manifest("probe_1_2_", "probe", "/runtime");
        assert!(plain.contains("[lib]\nname = \"probe\"\npath = \"src/lib.rs\""));
    }

    #[test]
    fn the_generated_lib_name_is_bounded_for_long_labels() {
        assert_eq!(lib_name("probe"), "probe");
        assert_eq!(lib_name("probe-name"), "probe_name");
        let bounded = lib_name(&"b".repeat(200));
        assert_eq!(bounded.len(), GENERATED_LIB_NAME_LIMIT);
        assert_eq!(bounded, "b".repeat(GENERATED_LIB_NAME_LIMIT));
    }

    #[test]
    fn the_generated_main_aliases_the_short_lib_to_the_package_label() {
        let main = generated_main_source("gc_0_1_", "a_long_package_label", "fn main() {}\n");
        assert_eq!(
            main,
            "fn main() {}\nextern crate gc_0_1_ as a_long_package_label;\n"
        );
        assert_eq!(
            generated_main_source("gc_0_1_", "gc_0_1_", "fn main() {}\n"),
            "fn main() {}\n"
        );
    }

    #[test]
    fn a_hyphenated_package_label_builds_and_runs() {
        let package = "probe-name";
        let main = "fn main() { println!(\"{}\", probe_name::probe()); }\n";
        let stdout = run_generated_crate(package, "pub fn probe() -> i64 { 7 }", main);
        assert!(stdout.contains('7'), "got stdout:\n{stdout}");
    }

    #[test]
    fn a_truncated_package_label_keeps_crate_level_attributes_before_the_alias() {
        let package = "identity_probe";
        let main =
            "#![allow(dead_code)]\nfn main() { println!(\"{}\", identity_probe::probe()); }\n";
        let stdout = run_generated_crate(package, "pub fn probe() -> i64 { 7 }", main);
        assert!(stdout.contains('7'), "got stdout:\n{stdout}");
    }

    #[test]
    fn the_generated_identity_does_not_grow_with_the_package_label() {
        let short_label = "l".repeat(40);
        let long_label = "l".repeat(200);
        let (dir_a, name_a, cleanup_a) =
            materialize_generated_crate(&short_label, "pub fn probe() {}");
        let (dir_b, name_b, cleanup_b) =
            materialize_generated_crate(&long_label, "pub fn probe() {}");
        assert_ne!(name_a, name_b);
        assert!(name_a.len() <= 32, "got {name_a:?}");
        assert!(name_b.len() <= 32, "got {name_b:?}");
        assert!(!name_a.contains("llll"));
        assert!(!name_b.contains("llll"));
        drop(cleanup_a);
        drop(cleanup_b);
        assert!(!dir_a.exists());
        assert!(!dir_b.exists());
    }

    #[test]
    fn a_generated_program_reaches_the_lib_through_the_package_label() {
        let package = "a_package_label_far_longer_than_the_generated_identity";
        let main = format!("fn main() {{ println!(\"{{}}\", {package}::probe()); }}\n");
        let stdout = run_generated_crate(package, "pub fn probe() -> i64 { 7 }", &main);
        assert!(stdout.contains('7'), "got stdout:\n{stdout}");
    }

    fn unique_marker(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        std::env::temp_dir().join(format!(
            "ts_aot_side_effect_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    fn side_effect_main(marker: &std::path::Path, failing: bool) -> String {
        let path = marker.to_string_lossy().replace('\\', "\\\\");
        let tail = if failing {
            "std::process::exit(3);"
        } else {
            "println!(\"ok\");"
        };
        format!(
            "use std::io::Write as _;\n\
             fn main() {{\n\
             let mut file = std::fs::OpenOptions::new().create(true).append(true).open(\"{path}\").unwrap();\n\
             writeln!(file, \"run\").unwrap();\n\
             {tail}\n\
             }}\n"
        )
    }

    fn marker_lines(marker: &std::path::Path) -> usize {
        std::fs::read_to_string(marker).map_or(0, |text| {
            text.lines().filter(|line| !line.is_empty()).count()
        })
    }

    #[test]
    fn a_generated_program_with_a_side_effect_runs_exactly_once() {
        let marker = unique_marker("success");
        let main = side_effect_main(&marker, false);
        let stdout = run_generated_crate("side_effect_success", "pub fn probe() {}", &main);
        assert!(stdout.contains("ok"), "got stdout:\n{stdout}");
        assert_eq!(
            marker_lines(&marker),
            1,
            "a successful generated program must execute exactly once"
        );
        let _ = std::fs::remove_file(&marker);
    }

    #[test]
    fn a_failing_generated_program_is_surfaced_and_executes_exactly_once() {
        let marker = unique_marker("failure");
        let main = side_effect_main(&marker, true);
        let output = run_generated_crate_output("side_effect_failure", "pub fn probe() {}", &main);
        assert!(
            !output.status.success(),
            "a failing generated program's failure must be returned, not swallowed"
        );
        assert_eq!(
            marker_lines(&marker),
            1,
            "a failing generated program must execute exactly once"
        );
        let _ = std::fs::remove_file(&marker);
    }

    #[test]
    fn every_generated_crate_gets_a_distinct_identity() {
        let (dir_a, name_a, cleanup_a) =
            materialize_generated_crate("identity_probe", "pub fn probe() {}");
        let (dir_b, name_b, cleanup_b) =
            materialize_generated_crate("identity_probe", "pub fn probe() {}");
        assert_ne!(name_a, name_b);
        assert_ne!(dir_a, dir_b);
        assert!(dir_a.is_dir());
        assert!(dir_b.is_dir());
        drop(cleanup_a);
        drop(cleanup_b);
        assert!(!dir_a.exists());
        assert!(!dir_b.exists());
    }

    #[test]
    fn reaping_deletes_only_this_invocations_own_artifacts() {
        let target = std::env::temp_dir().join(format!(
            "ts_aot_reap_scope_probe_{}_{:x}",
            std::process::id(),
            generated_crate_nonce()
        ));
        let debug = target.join("debug");
        let deps = debug.join("deps");
        let fingerprints = debug.join(".fingerprint");
        let key = "scope_probe_label_1_1_";
        let other_key = "other";
        let lib = "scope_probe_label";
        let hash = "0123456789abcdef";
        std::fs::create_dir_all(&deps).expect("create deps");
        std::fs::create_dir_all(fingerprints.join(format!("{key}-{hash}")))
            .expect("create the fingerprint dir");
        std::fs::create_dir_all(debug.join("build").join(key)).expect("create the own build dir");
        std::fs::create_dir_all(debug.join("build").join(other_key))
            .expect("create the other build dir");
        std::fs::write(debug.join(format!("{key}probe.exe")), b"").expect("write the own exe");
        std::fs::write(deps.join(format!("lib{lib}-{hash}.rlib")), b"").expect("write own rlib");
        std::fs::write(deps.join(format!("libother_label-{hash}.rlib")), b"")
            .expect("write the other lib rlib");
        std::fs::write(deps.join(format!("{other_key}-{hash}.d")), b"")
            .expect("write the other dep-info");

        reap_target_artifacts(&target, key, lib);

        assert!(!debug.join(format!("{key}probe.exe")).exists());
        assert!(!fingerprints.join(format!("{key}-{hash}")).exists());
        assert!(!debug.join("build").join(key).exists());
        assert!(!deps.join(format!("lib{lib}-{hash}.rlib")).exists());
        assert!(debug.join("build").join(other_key).exists());
        assert!(deps.join(format!("libother_label-{hash}.rlib")).exists());
        assert!(deps.join(format!("{other_key}-{hash}.d")).exists());
        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn concurrent_generated_crates_with_the_same_label_do_not_interfere() {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    let output = run_generated_crate_output(
                        "concurrent_label",
                        "pub fn probe() {}",
                        "fn main() { println!(\"ok\"); }\n",
                    );
                    (
                        output.status.success(),
                        String::from_utf8_lossy(&output.stderr).into_owned(),
                    )
                })
            })
            .collect();
        for handle in handles {
            let (ok, stderr) = handle.join().expect("join the concurrent generated crate");
            assert!(
                ok,
                "a concurrent generated crate must build and run;\nstderr:\n{stderr}"
            );
        }
    }
}
