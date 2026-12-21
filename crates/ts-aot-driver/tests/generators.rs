use ts_aot_driver::{CompileOptions, Driver, DriverOutput, EmitStage};

mod common;

fn compile(source: &str) -> DriverOutput {
    Driver::new().compile_source(
        "test.ts",
        source,
        &CompileOptions {
            emit: EmitStage::Rust,
            module: false,
        },
    )
}

fn rust(out: &DriverOutput) -> String {
    common::normalize_rust(&out.rust_source.clone().expect("rust must be set"))
}

#[test]
fn simple_generator_compiles_and_yields() {
    let out = compile("function* gen(): i64 { yield 1; return 2; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(r.contains("yield"), "yield must survive, got:\n{r}");
    assert!(r.contains("ts_aot_runtime::Generator<i64>"), "got:\n{r}");
}

#[test]
fn generator_with_throw_keeps_generator_return_type_and_panics() {
    let out = compile("function* gen(): i64 { throw 7; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("ts_aot_runtime::Generator<i64>"),
        "a throwing generator must still return a plain Generator, got:\n{r}"
    );
    assert!(
        !r.contains("Result<ts_aot_runtime::Generator"),
        "a throwing generator must not be wrapped in Result (throw happens in next()), got:\n{r}"
    );
    assert!(
        r.contains("__ts_aot_throw"),
        "throw inside a generator must lower to a panic that propagates from next(), got:\n{r}"
    );
}

#[test]
fn async_generator_emits_async_generator_wrapper() {
    let out = compile("async function* gen(): i64 { yield 1; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("ts_aot_runtime::AsyncGenerator<i64>"),
        "async generator must return AsyncGenerator, got:\n{r}"
    );
    assert!(
        r.contains("__ts_aot_async_generator_new"),
        "async generator must use the async generator wrapper, got:\n{r}"
    );
    assert!(
        !r.contains("async fn gen"),
        "an async generator must not be emitted as an async fn, got:\n{r}"
    );
    assert!(
        r.contains("AsyncGenYield"),
        "async generator yields must be wrapped in AsyncGenYield, got:\n{r}"
    );
}

#[test]
fn sync_for_of_over_async_generator_is_rejected() {
    let out = compile(
        "async function* g(): i64 { yield 1; } \
         function run(): i64 { for (const x of g()) { } return 0; }",
    );
    let codes: Vec<&str> = out.diagnostics.errors().map(|d| d.code.as_str()).collect();
    assert!(
        codes.contains(&"E0413"),
        "for...of over an async generator must be rejected with E0413, got {codes:?}"
    );
}

#[test]
fn async_generator_next_result_value_and_done_are_lowered() {
    let out = compile(
        "async function* g(): i64 { yield 1; } \
         async function run(): bool { const y = await g().next(); return y.done; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("AsyncGenYield"),
        "the awaited next() result must be typed as AsyncGenYield, got:\n{r}"
    );
    assert!(
        r.contains("done"),
        "`.done` must lower to an AsyncGenYield field access, got:\n{r}"
    );
}

#[test]
fn for_await_over_named_async_generator_borrows_it() {
    let out = compile(
        "async function* g(): i64 { yield 1; } \
         async function run(): i64 { const it = g(); for await (const x of it) { } return 0; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("& mut it") || r.contains("&mut it"),
        "a named async generator iterable must be mutably borrowed (not moved) \
         so it stays accessible after iteration; got:\n{r}"
    );
}

#[test]
fn for_await_over_async_generator_uses_async_loop() {
    let out = compile(
        "async function* g(): i64 { yield 1; } \
         async function run(): i64 { let s: i64 = 0; for await (const x of g()) { s = s + x; } return s; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__for_await_iter"),
        "for await over an async generator must emit the async iteration loop, got:\n{r}"
    );
    assert!(
        r.contains("__ts_aot_await_value"),
        "for await must await each next() promise, got:\n{r}"
    );
}

#[test]
fn multi_yield_compiles() {
    let out = compile(
        r"
        function* gen(): i64 {
            yield 1;
            yield 2;
            return 3;
        }
        function main(): i64 {
            const g = gen();
            g.next();
            return 0;
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(r.matches("yield").count() >= 2, "two yields, got:\n{r}");
}

#[test]
fn gen_call_returns_generator_value() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; return 2; }
        function main() {
            const g = gen();
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(r.contains("__ts_aot_generator_new"), "got:\n{r}");
    assert!(r.contains("async move"), "got:\n{r}");
    assert!(r.contains("yield_"), "got:\n{r}");
}

#[test]
fn g_next_emits_direct_method_call() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; return 0; }
        function main() {
            const g = gen();
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(r.contains("next ()"), "got:\n{r}");
    assert!(
        r.contains("let mut g"),
        "mut binding for g.next(), got:\n{r}"
    );
}

#[test]
fn g_return_and_g_throw_emit_e0502() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; }
        function main(): i64 {
            const g = gen();
            g.return(5);
            g.throw(new Error());
            return 0;
        }
        ",
    );
    let e0502: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code.as_str() == "E0502")
        .collect();
    assert_eq!(
        e0502.len(),
        2,
        "expected exactly two E0502 diagnostics (one for .return, one for .throw), got: {out_diagnostics:?}",
        out_diagnostics = out.diagnostics
    );
    assert_eq!(
        e0502
            .iter()
            .filter(|d| d.message.contains(".return"))
            .count(),
        1,
        "exactly one E0502 must mention .return, got: {e0502:?}"
    );
    assert_eq!(
        e0502
            .iter()
            .filter(|d| d.message.contains(".throw"))
            .count(),
        1,
        "exactly one E0502 must mention .throw, got: {e0502:?}"
    );
}

#[test]
fn for_of_over_generator_borrows_mutably() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; yield 2; return 3; }
        function main(): i64 {
            let sum: i64 = 0;
            for (const x of gen()) {
                sum = sum + x;
            }
            return sum;
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("let mut sum : i64 = 0"),
        "for-of iterable binding `sum` must be declared as `let mut sum : i64 = 0` \
         (for-of body reassigns `sum`, so locals_mut must promote it to `mut`); got:\n{r}"
    );
    assert!(
        r.contains("& mut (gen_ (__ctx))") || r.contains("& mut gen_ (__ctx)"),
        "for-of over gen must borrow mutably, got:\n{r}"
    );
    assert!(
        r.contains("for __for_of_"),
        "for-of header must use the stable __for_of_ synth prefix, got:\n{r}"
    );
}

#[test]
fn for_of_then_next_on_same_generator_local() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; yield 2; return 3; }
        function main(): i64 {
            const g = gen();
            for (const x of g) { x; }
            g.next();
            return 0;
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("let mut g"),
        "the `g` local used by for-of must be declared as `let mut g` \
         (the for-of body borrows `g` mutably, so g must be declared mutable); got:\n{r}"
    );
    assert!(
        r.contains("& mut (g)") || r.contains("& mut g"),
        "for-of borrow, got:\n{r}"
    );
    assert!(r.contains("next ()"), "g.next() after for-of, got:\n{r}");
}

#[test]
fn const_generator_local_for_of_borrows_mutably() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; yield 2; }
        function main(): i64 {
            const g = gen();
            for (const x of g) { x; }
            return 0;
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("let mut g"),
        "the `g` const local used by for-of must be promoted to `let mut g` \
         (the for-of body borrows `g` mutably); got:\n{r}"
    );
    assert!(
        r.contains("& mut (g)") || r.contains("& mut g"),
        "got:\n{r}"
    );
}

#[test]
fn generator_body_local_kept_across_yield() {
    let out = compile(
        r"
        function* gen(): i64 {
            const x: i64 = 1;
            yield x;
            return 2;
        }
        function main() {
            const g = gen();
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("let x : i64 = 1"),
        "x must keep its binding, got:\n{r}"
    );
    assert!(r.contains("yield_ (x)"), "yield x, got:\n{r}");
}

#[test]
fn generator_params_captured_by_producer() {
    let out = compile(
        r"
        function* range(n: i64): i64 {
            yield n;
            yield n + 1;
        }
        function main() {
            const g = range(10);
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("fn range") && r.contains("n : i64"),
        "range fn sig, got:\n{r}"
    );
    assert!(r.contains("ts_aot_runtime::Generator<i64>"), "got:\n{r}");
    assert!(r.contains("yield_ (n)"), "yield n, got:\n{r}");
}

#[test]
fn yield_inside_while_loop() {
    let out = compile(
        r"
        function* gen(): i64 {
            let i: i64 = 0;
            while (i < 2) {
                yield i;
                i = i + 1;
            }
        }
        function main() {
            const g = gen();
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(r.contains("yield_ (i)"), "yield i inside while, got:\n{r}");
    assert!(r.contains("while"), "while loop, got:\n{r}");
}

#[test]
fn cross_yield_local_keeps_immutable_binding() {
    let out = compile(
        r"
        function* gen(): i64 {
            let x: i64 = 1;
            yield x;
            yield x + 1;
        }
        function main() {
            const g = gen();
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    let immutable_count = r.matches("let x : i64 = 1").count();
    let mutable_count = r.matches("let mut x : i64 = 1").count();
    assert_eq!(
        immutable_count, 1,
        "x must stay immutable across yield, got:\n{r}"
    );
    assert_eq!(
        mutable_count, 0,
        "x must NOT be mut (no reassignment), got:\n{r}"
    );
    assert!(r.contains("yield_ (x)"), "first yield, got:\n{r}");
    assert!(
        r.contains(
            "yield_ (ts_aot_runtime::__ts_aot_array_integer_element_from::<i64, i128>(((x) as \
             i128) + ((1) as i128)))"
        ),
        "second yield x+1, got:\n{r}"
    );
}

#[test]
fn void_generator_with_bare_yield() {
    let out = compile(
        r"
        function* gen(): void {
            yield;
            yield;
        }
        function main() {
            const g = gen();
            g.next();
        }
        ",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("ts_aot_runtime::Generator<()>"),
        "void generator, got:\n{r}"
    );
    assert!(r.contains("yield_ (())"), "bare yield, got:\n{r}");
    assert!(r.contains("return None"), "void completion, got:\n{r}");
}

#[test]
fn generator_source_keeps_yield_and_next() {
    let out = compile(
        r"
        function* gen(): i64 { yield 1; yield 2; return 3; }
        function main(): i64 {
            const g = gen();
            g.next();
            g.next();
            return 0;
        }
        ",
    );
    assert!(
        !out.has_errors(),
        "compile must succeed, got: {:?}",
        out.diagnostics
    );
    let r = rust(&out);
    assert!(r.contains("yield"), "yield must survive, got:\n{r}");
    assert!(r.contains("next ()"), "next() must survive, got:\n{r}");
}

#[test]
fn closure_with_try_declares_return_signal() {
    let out = compile(
        "function f(): i64 { const g: () => i64 = (): i64 => { let i: i64 = 0; while (true) { try { i = i + 1; if (i == 3) { break; } } catch (e) { } } return i; }; return g(); }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ReturnSignal"),
        "a closure whose body contains a try must declare __ReturnSignal in its own body, got:\n{r}"
    );
}

#[test]
fn async_void_fallthrough_resolves_instead_of_panicking() {
    let out = compile("async function f(): Promise<void> { const x: i64 = 1; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ts_aot_promise_resolve_value"),
        "an async `Promise<void>` body that falls through must return a resolved promise, got:\n{r}"
    );
    assert!(
        !r.contains("unreachable"),
        "an async `Promise<void>` body must not fall through to unreachable!(), got:\n{r}"
    );
}

#[test]
fn continue_inside_switch_in_for_of_uses_labeled_continue() {
    let out = compile(
        "function f(a: Array<i64>): i64 { let s: i64 = 0; for (const x of a) { switch (x) { case 2: continue; } s = s + x; } return s; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("continue '__for_of_"),
        "a `continue` inside a switch inside a for-of must be a labeled continue (Rust E0695 \
         otherwise), got:\n{r}"
    );
}

#[test]
fn async_explicit_return_wraps_value_in_resolved_promise() {
    let out = compile("async function f(): Promise<i64> { return 5; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ts_aot_promise_resolve_value"),
        "an async `Promise<i64>` explicit return must be wrapped in a resolved promise, got:\n{r}"
    );
}

#[test]
fn non_void_function_ending_in_try_emits_terminator() {
    let out = compile("function f(): i64 { try { return 1; } catch (e) { return 2; } }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("unreachable"),
        "a non-void function whose body ends in a try must get a trailing terminator so the \
         generated Rust type-checks, got:\n{r}"
    );
}

#[test]
fn throwing_closure_value_wraps_lifted_fn_in_variant() {
    let out =
        compile("function f(): i64 { const g: () => i64 = (): i64 => { throw 1; }; return 0; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__TsFnValue0::"),
        "a throwing closure used as a value must wrap its lifted fn in the fn-value enum \
         variant, got:\n{r}"
    );
    assert!(
        r.contains("__ts_aot_throw"),
        "calling a throwing closure value must unwrap the Result and rethrow, got:\n{r}"
    );
}

#[test]
fn break_inside_try_lowers_via_loop_signal() {
    let out = compile(
        "function f(): i64 { let i: i64 = 0; while (true) { try { i = i + 1; if (i == 3) { break; } } catch (e) { } } return i; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ReturnSignal::LoopBreak") && r.contains("__loop_jump"),
        "a `break` that leaves a try must lower through the try-loop escape signal so it can \
         resume at the enclosing loop, got:\n{r}"
    );
}

#[test]
fn continue_inside_try_lowers_via_loop_signal() {
    let out = compile(
        "function f(): i64 { let i: i64 = 0; while (i < 5) { try { i = i + 1; if (i == 2) { continue; } } catch (e) { } } return i; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ReturnSignal::LoopContinue"),
        "a `continue` that leaves a try must lower through the try-loop escape signal, got:\n{r}"
    );
}

#[test]
fn switch_break_uses_labeled_block() {
    let out = compile(
        "function f(): i64 { let x: i64 = 0; switch (1) { case 1: x = 7; break; } return x; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__switch_"),
        "a `switch` must lower to a labeled block so `break` exits the switch, got:\n{r}"
    );
}

#[test]
fn untyped_catch_lowers_to_any_payload_binding() {
    let out = compile("function f(): i64 { try { throw 1; } catch (e) { } return 0; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("catch_unwind") && r.contains("__ts_aot_catch_bind"),
        "an untyped `catch (e)` must lower to a catch-all binding that can hold any thrown \
         payload (e.g. a non-string `throw 1`), got:\n{r}"
    );
}

#[test]
fn untyped_catch_equality_preserves_payload_kind() {
    let out = compile(
        "function f(): i64 { try { throw 1; } catch (e) { if (e === 1) { return 1; } } return 0; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("CaughtValue") && r.contains("__ts_aot_caught_eq"),
        "an untyped catch binding must be a tag-aware `CaughtValue` compared via \
         `__ts_aot_caught_eq` so a thrown number is not stringified, got:\n{r}"
    );
}

#[test]
fn untyped_catch_copy_stays_dynamic() {
    let out = compile(
        "function f(): i64 { try { throw 1; } catch (e) { let x = e; if (x === 1) { return 1; } } return 0; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.matches("CaughtValue").count() >= 2,
        "a copy of an untyped catch binding must stay `CaughtValue`-typed so equality keeps \
         working, got:\n{r}"
    );
}

#[test]
fn untyped_catch_return_coerces_to_string() {
    let out =
        compile("function f(): string { try { throw 'x'; } catch (e) { return e; } return ''; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("to_js_string"),
        "returning an untyped catch binding where a string is expected must coerce via \
         `to_js_string`, got:\n{r}"
    );
}

#[test]
fn untyped_catch_equality_in_closure_stays_dynamic() {
    let out = compile(
        "function f(): i64 { try { throw 1; } catch (e) { const g: () => i64 = (): i64 => { if (e === 1) { return 1; } return 0; }; return g(); } return 0; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("CaughtValue") && r.contains("__ts_aot_caught_eq"),
        "a caught value captured by a closure must keep its tag-aware `CaughtValue` type so \
         equality still distinguishes numbers from strings, got:\n{r}"
    );
}

#[test]
fn async_method_call_wraps_in_run_or_poll() {
    let out = compile(
        "class C { async m(): Promise<i64> { return 1; } } async function f(c: C): Promise<i64> { return await c.m(); }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ts_aot_run_or_poll") && (r.contains("C::C__m") || r.contains("C :: C__m")),
        "an async ordinary method must stay in the async set (call wrapped in run_or_poll, \
         qualified by owner), got:\n{r}"
    );
}

#[test]
fn method_call_is_qualified_by_owner() {
    let out = compile(
        "class C { x: i64 = 7; m(): i64 { return this.x; } } function f(c: C): i64 { return c.m(); }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("C :: C__m") || r.contains("C::C__m"),
        "a method call must be qualified by its owner struct (`C::C__m`), not emitted bare, \
         got:\n{r}"
    );
}

#[test]
fn typed_catch_lowers_to_typed_downcast() {
    let out = compile("function f(): i64 { try { throw 1; } catch (e: i64) { } return 0; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("let e : i64 = match ts_aot_runtime::__ts_aot_catch_typed::<i64>")
            || r.contains("let e : i64 = match ts_aot_runtime :: __ts_aot_catch_typed :: < i64 >"),
        "an annotated `catch (e: i64)` must bind the value returned by `__ts_aot_catch_typed`, \
         got:\n{r}"
    );
    assert!(
        !r.contains("let e : ts_aot_runtime::CaughtValue")
            && !r.contains("let e : ts_aot_runtime :: CaughtValue"),
        "an annotated `catch (e: i64)` must not bind the untyped `CaughtValue`, got:\n{r}"
    );
}

#[test]
fn async_generator_caught_rejected_await_uses_raw_helper() {
    let out = compile(
        "async function* g(p: Promise<i64>): i64 { try { const v: i64 = await p; } catch (e) { } return 1; }",
    );
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ts_aot_await_value_raw"),
        "an await inside a try must use the raw helper so the user's catch catches the rejection, got:\n{r}"
    );
    assert!(
        r.contains("__ts_aot_catch_bind"),
        "the catch clause must be emitted, got:\n{r}"
    );
}

#[test]
fn async_generator_await_uses_generator_await_helper() {
    let out =
        compile("async function* g(p: Promise<i64>): i64 { const v: i64 = await p; yield v; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ts_aot_await_value_gen"),
        "async generator await must use the generator await helper so a rejected await rejects next(), got:\n{r}"
    );
}

#[test]
fn plain_async_function_await_does_not_use_generator_await_helper() {
    let out = compile("async function f(p: Promise<i64>): Promise<i64> { return await p; }");
    assert!(!out.has_errors(), "got: {:?}", out.diagnostics);
    let r = rust(&out);
    assert!(
        r.contains("__ts_aot_await_value") && !r.contains("__ts_aot_await_value_gen"),
        "a plain async function await must not use the generator await helper, got:\n{r}"
    );
}
