# Working agreement for automated agents

These rules are mandatory for every automated agent (and human) working in this
repository. They exist because unmanaged scratch space already reached 41 GB.

## 1. Scratch space is a per-agent directory, and you delete it

* Create exactly one scratch root: `.tmp-<name>/` at the repository root.
* Put every build artefact inside it:
  * `CARGO_TARGET_DIR=<repo>/.tmp-<name>/t`
  * `TEMP` and `TMP` inside `.tmp-<name>/`
  * probe outputs, reports, extracted samples, backups
* **Before you finish, delete `.tmp-<name>/` and verify it is gone**
  (`Test-Path .tmp-<name>` must be `False`, or `ls .tmp-<name>` must fail).
* Never leave a cargo `target` directory behind: a single debug target is
  ~1.5 GB and a release target is ~8 GB. `probe-target` alone once reached
  22 GB.
* If your task takes longer than one round, clean up before reporting; do not
  rely on the next agent.

## 2. `.tmp-harness/` is shared infrastructure, not scratch

It holds the differential probe (`probe.py`, `build.ps1`) and the test262 shim
tooling (`gen_shim.py`, `inject_extra_shim.py`, `annotate_params.py`,
`quick.py`, `refine_skip.py`). Use it, never delete it, never rebuild cargo
targets into it, and never edit its cached binaries (`t-cur`, `t-base`,
`t-rel*`) unless the task is about the harness itself.

## 3. Never run `cargo build --release` unless the task asks for it

Release builds are ~1-2 minutes each and ~8 GB of target. Debug
`cargo check` plus targeted `cargo test --test <name>` is enough for
development. Full test suites and full corpus measurements are the parent
agent's job, at the end.

## 4. No code comments, no debug leftovers

The project deliberately carries no comments in Rust sources or tests; a commit
removed them once already. Never add `//`, `///` or `/* */`, and never leave
`eprintln!`, `probe_*`, `&& false` or temporary `return;` behind.

## 5. No git writes

Agents must not run `git commit`, `git add`, `git checkout`, `git restore`,
`git stash` or any other state-changing git command. Work in the working tree
only. `git status` / `git diff` are fine.

## 6. Preserve line endings

`crates/ts-aot-frontend/src/decl.rs` is stored with CRLF in the index; the rest
of the sources use LF. Do not rewrite a file with different line endings. Check
with `git diff --stat <file>` against
`git diff --ignore-cr-at-eol --stat <file>` - the numbers must match.

`cargo fmt --all` rewrites `decl.rs` with LF line endings, so after running it
you must convert that one file back to CRLF before finishing (every line must
end with CRLF, and the check above must still match).

## 7. The test262 corpus has exactly one writer

`tests/harness-out/` holds 23 655 generated files and the injection scripts
(`inject_extra_shim.py`, `annotate_params.py`) rewrite all of them; that
rewrite is not atomic. Only the agent explicitly designated by the parent may
run those scripts or write into the corpus at all. Every other agent treats
`tests/harness-out/` and `tests/harness-out-excluded/` as read-only, and does
not even run the injectors "just to check". Reading files and running
`.tmp-harness/probe.py` (with your own `--report`) is fine; do not run two
heavy corpus measurements at the same time.

Order matters: after any `inject_extra_shim.py --refresh` run
`annotate_params.py`, then `annotate_locals.py` (idempotent). The parameter
annotator treats `for await (let x of e)` as a parameter list and appends the
type to the whole header, which is a syntax error; the local annotator repairs
those 33 files.

Two directories hold tests that are deliberately **not** part of the
statistics, and nothing may move files out of them back into the corpus:

* `tests/harness-out-excluded/` - tests that need a dynamic layer
  (`eval`, `with`, `new Proxy`, `Proxy.revocable`, the `Function` constructor);
  maintained by `.tmp-harness/refine_skip.py`.
* `tests/harness-out-nonapplicable/` - tests that can never compile as
  TypeScript: `negative: phase: parse` cases (the compiler is expected to
  reject them) and TS incompatibilities such as a `set` accessor with an
  initializer; maintained by `.tmp-harness/exclude_nonapplicable.py`.

## 8. Measure with the current binary

A stale cached binary reports diagnostics that the working tree no longer
produces. Before claiming "this is impossible in principle", rebuild the probe
binary from the current tree (`probe.py` does it into `.tmp-harness/t-cur`) and
re-check; state in the report which binary produced the numbers.

## 9. Never leave the tree uncompilable

Every edit batch must end with `cargo check --locked --workspace` = 0. Do not
report, pause or hand over while the workspace is red: five agents share this
working tree, and one syntax error blocks everybody else's tests. If you must
stop mid-change, revert your own incomplete hunk first.

## 10. Temporary directories in tests

`ts-aot-test-support` creates crates under `std::env::temp_dir()`. On this
machine that directory is not writable, so cargo tests fail with
`PermissionDenied` unless `TEMP`/`TMP` point inside the repository (see rule 1).

## 11. Weak builtins are strong; FinalizationRegistry is not supported

`WeakRef`, `WeakMap`, and `WeakSet` are implemented with strong semantics: no
collection is observed, the target lives for the enclosing arena/request, and
`WeakRef.prototype.deref()` always returns the target. `FinalizationRegistry`
does not exist in this target; referencing it as a value, as a type, or with
`new` is refused with the `E0500` unsupported-feature diagnostic.
