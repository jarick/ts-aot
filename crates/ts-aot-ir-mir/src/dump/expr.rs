use super::Dumper;
use super::dump_sym;

use crate::body::{
    BinaryOp, ConstValue, MirBody, MirExpr, MirPlace, MirPlaceBase, MirStmt, RuntimeOp, UnaryOp,
};

pub(crate) fn dump_body(body: &MirBody, d: &mut Dumper) {
    d.push();
    d.line("locals: [");
    d.push();
    for local in &body.locals {
        d.line(&format!(
            "{}: {}{} = {}",
            dump_sym(&local.name, d),
            if local.mutable { "var " } else { "" },
            local.ty.raw(),
            local.id.raw(),
        ));
    }
    if body.locals.is_empty() {
        d.line("");
    }
    d.pop();
    d.line("]");
    d.line("block: {");
    d.push();
    if body.block.is_empty() {
        d.line("");
    }
    for stmt in &body.block.stmts {
        dump_stmt(stmt, d);
    }
    d.pop();
    d.line("}");
    d.pop();
}

pub(crate) fn dump_stmt(stmt: &MirStmt, d: &mut Dumper) {
    match stmt {
        MirStmt::Let {
            local,
            ty,
            init,
            mutable,
        } => {
            d.write(&format!(
                "let {}{}: {}",
                if *mutable { "mut " } else { "" },
                local.raw(),
                ty.raw()
            ));
            if let Some(init) = init {
                d.write(" = ");
                dump_expr_inline(init, d);
                d.write("\n");
            } else {
                d.write("\n");
            }
        }
        MirStmt::LetInfer { local, init } => {
            d.write(&format!("letinfer {}", local.raw()));
            d.write(" = ");
            dump_expr_inline(init, d);
            d.write("\n");
        }
        MirStmt::Assign { target, value } => {
            d.write("assign ");
            dump_place(target, d);
            d.write(" = ");
            dump_expr_inline(value, d);
            d.write("\n");
        }
        MirStmt::Expr(e) => {
            d.write("expr ");
            dump_expr_inline(e, d);
            d.write("\n");
        }
        MirStmt::Return(None) => d.line("return"),
        MirStmt::Return(Some(e)) => {
            d.write("return ");
            dump_expr_inline(e, d);
            d.write("\n");
        }
        MirStmt::ReturnResultErr { error, err_ty } => {
            d.write("return_result_err(");
            dump_expr_inline(error, d);
            d.write(&format!(", {})", err_ty.raw()));
            d.write("\n");
        }
        MirStmt::Throw { error, error_ty } => {
            d.write("throw(");
            dump_expr_inline(error, d);
            d.write(&format!(", {})", error_ty.raw()));
            d.write("\n");
        }
        MirStmt::If {
            cond,
            then_block,
            else_block,
        } => {
            d.write("if (");
            dump_expr_inline(cond, d);
            d.write(") {\n");
            d.push();
            for s in &then_block.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            d.line("}");
            if let Some(else_block) = else_block {
                d.line("else {");
                d.push();
                for s in &else_block.stmts {
                    dump_stmt(s, d);
                }
                d.pop();
                d.line("}");
            }
        }
        MirStmt::While { cond, body } => {
            d.write("while (");
            dump_expr_inline(cond, d);
            d.write(") {\n");
            d.push();
            for s in &body.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            d.line("}");
        }
        MirStmt::DoWhile { body, cond } => {
            d.line("do {");
            d.push();
            for s in &body.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            d.write("} while (");
            dump_expr_inline(cond, d);
            d.write(")\n");
        }
        MirStmt::ForOf {
            item,
            iterable,
            iter_ty,
            body,
        } => {
            d.write(&format!("for {} of (", item.raw()));
            dump_expr_inline(iterable, d);
            d.write(&format!("):T#{} {{\n", iter_ty.raw()));
            d.push();
            for s in &body.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            d.line("}");
        }
        MirStmt::ForAwaitOf {
            item,
            iterable,
            iter_ty,
            body,
        } => {
            d.write(&format!("for_await {} of (", item.raw()));
            dump_expr_inline(iterable, d);
            d.write(&format!("):T#{} {{\n", iter_ty.raw()));
            d.push();
            for s in &body.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            d.line("}");
        }
        MirStmt::ForIn { key, object, body } => {
            d.write(&format!("for {} in ", key.raw()));
            dump_expr_inline(object, d);
            d.write(" {\n");
            d.push();
            for s in &body.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            d.line("}");
        }
        MirStmt::Break => d.line("break"),
        MirStmt::Continue => d.line("continue"),
        MirStmt::Runtime {
            op,
            args,
            dest,
            ty,
            target_ty,
        } => {
            d.write(&format!("runtime {}(", fmt_op(*op)));
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    d.write(", ");
                }
                dump_expr_inline(arg, d);
            }
            let is_generic_runtime_op =
                matches!(op, RuntimeOp::JsonParse | RuntimeOp::JsonStringify);
            if is_generic_runtime_op {
                let target = target_ty.unwrap_or(*ty);
                d.write(&format!(") -> T#{}", target.raw()));
            } else {
                d.write(&format!(") -> {}", ty.raw()));
            }
            if let Some(d2) = dest {
                d.write(&format!(" dest=local({})", d2.raw()));
            }
            d.write("\n");
        }
        MirStmt::Switch {
            disc,
            cases,
            default,
        } => {
            d.write("switch (");
            dump_expr_inline(disc, d);
            d.write(") {\n");
            d.push();
            for case in cases {
                d.write("case ");
                match &case.value {
                    ConstValue::Int(v) => d.write(&format!("{}:", v)),
                    ConstValue::Float(v) => d.write(&format!("{v:?}:")),
                    ConstValue::String(s) => d.write(&format!("{:?}:", s.as_str())),
                }
                d.write("\n");
                d.push();
                for s in &case.body.stmts {
                    dump_stmt(s, d);
                }
                d.pop();
            }
            if let Some(def) = default {
                d.line("default:");
                d.push();
                for s in &def.stmts {
                    dump_stmt(s, d);
                }
                d.pop();
            }
            d.pop();
            d.line("}");
        }
        MirStmt::Try {
            body,
            catch_param,
            catch,
            finally,
        } => {
            d.line("try {");
            d.push();
            for s in &body.stmts {
                dump_stmt(s, d);
            }
            d.pop();
            match (catch, catch_param) {
                (Some(catch_block), Some(param)) => {
                    d.line(&format!("}} catch (local({})) {{", param.raw()));
                    d.push();
                    for s in &catch_block.stmts {
                        dump_stmt(s, d);
                    }
                    d.pop();
                }
                (Some(catch_block), None) => {
                    d.line("} catch {");
                    d.push();
                    for s in &catch_block.stmts {
                        dump_stmt(s, d);
                    }
                    d.pop();
                }
                (None, _) => {}
            }
            if let Some(fin) = finally {
                d.line("} finally {");
                d.push();
                for s in &fin.stmts {
                    dump_stmt(s, d);
                }
                d.pop();
            }
            d.line("}");
        }
    }
}

pub(crate) fn dump_place(place: &MirPlace, d: &mut Dumper) {
    match place {
        MirPlace::Local { id } => d.write(&format!("local({})", id.raw())),
        MirPlace::Global(sym) => d.write(&dump_sym(sym, d)),
        MirPlace::Field { base, field, ty } => {
            d.write("field(");
            dump_place_base(base, d);
            d.write(&format!(".{}:{})", field.raw(), ty.raw()));
        }
        MirPlace::Index { base, index, ty } => {
            d.write("index(");
            dump_expr_inline(base, d);
            d.write("[");
            dump_expr_inline(index, d);
            d.write(&format!("]:{})", ty.raw()));
        }
    }
}

fn dump_place_base(base: &MirPlaceBase, d: &mut Dumper) {
    match base {
        MirPlaceBase::Local(id) => d.write(&format!("local({})", id.raw())),
        MirPlaceBase::Global(sym) => d.write(&dump_sym(sym, d)),
        MirPlaceBase::Field { base, field, .. } => {
            dump_place_base(base, d);
            d.write(&format!(".{}", field.raw()));
        }
        MirPlaceBase::Index { base, index, ty } => {
            d.write("index(");
            dump_expr_inline(base, d);
            d.write("[");
            dump_expr_inline(index, d);
            d.write(&format!("]:{})", ty.raw()));
        }
        MirPlaceBase::Chain { base, ty } => {
            d.write("chain(");
            dump_expr_inline(base, d);
            d.write(&format!("):{}", ty.raw()));
        }
    }
}

pub(crate) fn dump_expr_inline(expr: &MirExpr, d: &mut Dumper) {
    match expr {
        MirExpr::Unit => d.write("()"),
        MirExpr::Bool(v) => d.write(if *v { "true" } else { "false" }),
        MirExpr::Int { value, ty } => d.write(&format!("{}(:{})", value, ty.raw())),
        MirExpr::Float { value, ty } => d.write(&format!("{}(:{})", value, ty.raw())),
        MirExpr::String { id, ty } => d.write(&format!("string({:?})(:{})", id, ty.raw())),
        MirExpr::Null { ty } => d.write(&format!("null(:{})", ty.raw())),
        MirExpr::Local(id) => d.write(&format!("local({})", id.raw())),
        MirExpr::Global(sym) => d.write(&dump_sym(sym, d)),
        MirExpr::Field { base, field, ty } => {
            dump_expr_inline(base, d);
            d.write(&format!(".{}:{}", field.raw(), ty.raw()));
        }
        MirExpr::Index { base, index, ty } => {
            dump_expr_inline(base, d);
            d.write("[");
            dump_expr_inline(index, d);
            d.write(&format!("]:{}", ty.raw()));
        }
        MirExpr::Call { callee, args, ty } => {
            d.write(&format!("call fn({})(", callee.raw()));
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    d.write(", ");
                }
                dump_expr_inline(arg, d);
            }
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::IndirectCall { callee, args, ty } => {
            d.write("indirect_call(");
            dump_expr_inline(callee, d);
            d.write(")(");
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    d.write(", ");
                }
                dump_expr_inline(arg, d);
            }
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::StructLiteral {
            struct_id,
            fields,
            ty,
        } => {
            d.write(&format!("struct({}){{", struct_id.raw()));
            for (i, (fid, val)) in fields.iter().enumerate() {
                if i > 0 {
                    d.write(", ");
                }
                d.write(&format!("{}:", fid.raw()));
                dump_expr_inline(val, d);
            }
            d.write(&format!("}}:{}", ty.raw()));
        }
        MirExpr::ResultOk { value, ty } => {
            d.write("ok(");
            dump_expr_inline(value, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Propagate { expr, ty } => {
            d.write("propagate(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::ResultErr { error, ty } => {
            d.write("err(");
            dump_expr_inline(error, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Binary {
            op,
            left,
            right,
            ty,
        } => {
            d.write("(");
            dump_expr_inline(left, d);
            d.write(&format!(" {} ", fmt_bin_op(*op)));
            dump_expr_inline(right, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Unary { op, expr, ty } => {
            d.write(fmt_unary(*op));
            d.write("(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Await { expr, ty } => {
            d.write("await(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Yield { expr, ty } => {
            d.write("yield(");
            if let Some(e) = expr {
                dump_expr_inline(e, d);
            } else {
                d.write("()");
            }
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::OptionalChain { base, ty } => {
            d.write("opt(");
            dump_expr_inline(base, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::IsSome { expr, ty } => {
            d.write("is_some(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::UnwrapOptional { expr, ty } => {
            d.write("unwrap(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::TypeOf { expr, ty } => {
            d.write("typeof(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Cast { expr, ty } => {
            d.write("cast(");
            dump_expr_inline(expr, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::TemplateStringsArray { cooked, ty } => {
            d.write("tplstrings(cooked=[");
            for (i, p) in cooked.iter().enumerate() {
                if i > 0 {
                    d.write(", ");
                }
                d.write(&format!("{:?}", p.as_str()));
            }
            d.write(&format!("]):{}", ty.raw()));
        }
        MirExpr::RegExp { pattern, flags, ty } => {
            d.write(&format!("regexp({:?}, {:?}):{}", pattern, flags, ty.raw()));
        }
        MirExpr::BigInt { value, ty } => {
            d.write(&format!("bigint({:?}):{}", value, ty.raw()));
        }
        MirExpr::Import { source, ty } => {
            d.write("import(");
            dump_expr_inline(source, d);
            d.write(&format!("):{}", ty.raw()));
        }
        MirExpr::Closure {
            params,
            captures,
            ret_ty,
            ..
        } => {
            d.write(&format!(
                "closure(params={}, captures={}, ret_ty={})",
                params.len(),
                captures.len(),
                ret_ty.raw()
            ));
        }
    }
}

fn fmt_bin_op(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Mod => "%",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::StrictEq => "===",
        BinaryOp::StrictNe => "!==",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
        BinaryOp::BitAnd => "&",
        BinaryOp::BitOr => "|",
        BinaryOp::BitXor => "^",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
        BinaryOp::Usr => ">>>",
        BinaryOp::Pow => "**",
    }
}

fn fmt_op(op: RuntimeOp) -> &'static str {
    match op {
        RuntimeOp::StringConcat => "string_concat",
        RuntimeOp::StringEquals => "string_equals",
        RuntimeOp::StringLen => "string_len",
        RuntimeOp::StringIndexOf => "string_index_of",
        RuntimeOp::StringCharAt => "string_char_at",
        RuntimeOp::StringCharCodeAt => "string_char_code_at",
        RuntimeOp::StringCodePointAt => "string_code_point_at",
        RuntimeOp::StringSubstring => "string_substring",
        RuntimeOp::StringSlice => "string_slice",
        RuntimeOp::StringNormalize => "string_normalize",
        RuntimeOp::StringToUpperCase => "string_to_upper_case",
        RuntimeOp::StringToLowerCase => "string_to_lower_case",
        RuntimeOp::StringToLocaleUpperCase => "string_to_locale_upper_case",
        RuntimeOp::StringToLocaleLowerCase => "string_to_locale_lower_case",
        RuntimeOp::StringFromCharCode => "string_from_char_code",
        RuntimeOp::StringFromCodePoint => "string_from_code_point",
        RuntimeOp::ArrayCreate => "array_create",
        RuntimeOp::ArrayCreateWithLen => "array_create_with_len",
        RuntimeOp::ArrayGet => "array_get",
        RuntimeOp::ArraySet => "array_set",
        RuntimeOp::ArrayLen => "array_len",
        RuntimeOp::ArrayPush => "array_push",
        RuntimeOp::ArrayFrom => "array_from",
        RuntimeOp::ArrayFromString => "array_from_string",
        RuntimeOp::ArrayFromMapped => "array_from_mapped",
        RuntimeOp::ArrayFromLengthMapped => "array_from_length_mapped",
        RuntimeOp::MapGet => "map_get",
        RuntimeOp::MapSet => "map_set",
        RuntimeOp::ResultOk => "result_ok",
        RuntimeOp::ResultErr => "result_err",
        RuntimeOp::ResultUnwrapOk => "result_unwrap_ok",
        RuntimeOp::PromiseCreate => "promise_create",
        RuntimeOp::PromiseResolve => "promise_resolve",
        RuntimeOp::PromiseAll => "promise_all",
        RuntimeOp::PromiseRace => "promise_race",
        RuntimeOp::PromiseAllSettled => "promise_all_settled",
        RuntimeOp::PromiseAny => "promise_any",
        RuntimeOp::PromiseResolveStatic => "promise_resolve_static",
        RuntimeOp::PromiseRejectStatic => "promise_reject_static",
        RuntimeOp::PromiseThenInstance => "promise_then_instance",
        RuntimeOp::PromiseCatchInstance => "promise_catch_instance",
        RuntimeOp::PromiseFinallyInstance => "promise_finally_instance",
        RuntimeOp::TypeOf => {
            unreachable!("TypeOf is not a MirStmt::Runtime; it's a MirExpr::TypeOf")
        }
        RuntimeOp::OpIn => "op_in",
        RuntimeOp::OpInstanceof => "op_instanceof",
        RuntimeOp::HostConsoleLog => "host_console_log",
        RuntimeOp::ThrowTypeError => "throw_type_error",
        RuntimeOp::MathSqrt => "math_sqrt",
        RuntimeOp::MathAbs => "math_abs",
        RuntimeOp::MathFloor => "math_floor",
        RuntimeOp::MathCeil => "math_ceil",
        RuntimeOp::MathRound => "math_round",
        RuntimeOp::MathTrunc => "math_trunc",
        RuntimeOp::MathSign => "math_sign",
        RuntimeOp::MathPow => "math_pow",
        RuntimeOp::MathLog => "math_log",
        RuntimeOp::MathExp => "math_exp",
        RuntimeOp::MathSin => "math_sin",
        RuntimeOp::MathCos => "math_cos",
        RuntimeOp::MathTan => "math_tan",
        RuntimeOp::MathAsin => "math_asin",
        RuntimeOp::MathAcos => "math_acos",
        RuntimeOp::MathAtan => "math_atan",
        RuntimeOp::MathAtan2 => "math_atan2",
        RuntimeOp::MathMax => "math_max",
        RuntimeOp::MathMin => "math_min",
        RuntimeOp::MathRandom => "math_random",
        RuntimeOp::MathCbrt => "math_cbrt",
        RuntimeOp::MathExpm1 => "math_expm1",
        RuntimeOp::MathLog1p => "math_log1p",
        RuntimeOp::MathLog2 => "math_log2",
        RuntimeOp::MathLog10 => "math_log10",
        RuntimeOp::MathFround => "math_fround",
        RuntimeOp::MathImul => "math_imul",
        RuntimeOp::MathClz32 => "math_clz32",
        RuntimeOp::MathHypot => "math_hypot",
        RuntimeOp::MathSinh => "math_sinh",
        RuntimeOp::MathCosh => "math_cosh",
        RuntimeOp::MathTanh => "math_tanh",
        RuntimeOp::MathAsinh => "math_asinh",
        RuntimeOp::MathAcosh => "math_acosh",
        RuntimeOp::MathAtanh => "math_atanh",
        RuntimeOp::ObjectKeys => "object_keys",
        RuntimeOp::ObjectIs => "object_is",
        RuntimeOp::ArrayOwnKeys => "array_own_keys",
        RuntimeOp::ArrayIsArray => "array_is_array",
        RuntimeOp::ArrayIsArrayFalse => "array_is_array_false",
        RuntimeOp::DateNow => "date_now",
        RuntimeOp::DateNewFromMs => "date_new_from_ms",
        RuntimeOp::DateParse => "date_parse",
        RuntimeOp::DateValueOf => "date_value_of",
        RuntimeOp::DateGetTime => "date_get_time",
        RuntimeOp::DateGetFullYear => "date_get_full_year",
        RuntimeOp::DateGetMonth => "date_get_month",
        RuntimeOp::DateGetDate => "date_get_date",
        RuntimeOp::DateGetHours => "date_get_hours",
        RuntimeOp::DateGetMinutes => "date_get_minutes",
        RuntimeOp::DateGetSeconds => "date_get_seconds",
        RuntimeOp::DateGetMilliseconds => "date_get_milliseconds",
        RuntimeOp::DateToIsoString => "date_to_iso_string",
        RuntimeOp::DateIsInvalid => "date_is_invalid",
        RuntimeOp::JsonParse => "json_parse",
        RuntimeOp::JsonParseString => "json_parse_string",
        RuntimeOp::JsonStringify => "json_stringify",
        RuntimeOp::JsonStringifyString => "json_stringify_string",
        RuntimeOp::SymbolNew => "symbol_new",
        RuntimeOp::SymbolFor => "symbol_for",
        RuntimeOp::SymbolKeyFor => "symbol_key_for",
        RuntimeOp::ArrayBufferNew => "array_buffer_new",
        RuntimeOp::ArrayBufferSlice => "array_buffer_slice",
        RuntimeOp::TypedArrayNew => "typed_array_new",
        RuntimeOp::WeakMapNew => "weak_map_new",
        RuntimeOp::WeakMapSet => "weak_map_set",
        RuntimeOp::WeakMapGet => "weak_map_get",
        RuntimeOp::WeakMapHas => "weak_map_has",
        RuntimeOp::WeakMapDelete => "weak_map_delete",
        RuntimeOp::WeakMapClear => "weak_map_clear",
        RuntimeOp::WeakSetNew => "weak_set_new",
        RuntimeOp::WeakSetAdd => "weak_set_add",
        RuntimeOp::WeakSetHas => "weak_set_has",
        RuntimeOp::WeakSetDelete => "weak_set_delete",
        RuntimeOp::WeakRefNew => "weak_ref_new",
        RuntimeOp::WeakRefDeref => "weak_ref_deref",
        RuntimeOp::ArrayGetOrDefault => "array_get_or_default",
        RuntimeOp::ArrayGetOptional => "array_get_optional",
        RuntimeOp::ArrayConcat => "array_concat",
        RuntimeOp::ArrayHole => "array_hole",
        RuntimeOp::GeneratorNext => "generator_next",
        RuntimeOp::BigIntNew => "bigint_new",
        RuntimeOp::BigIntFromNumber => "bigint_from_number",
        RuntimeOp::BigIntAdd => "bigint_add",
        RuntimeOp::BigIntSub => "bigint_sub",
        RuntimeOp::BigIntMul => "bigint_mul",
        RuntimeOp::BigIntDiv => "bigint_div",
        RuntimeOp::BigIntRem => "bigint_rem",
        RuntimeOp::BigIntNeg => "bigint_neg",
        RuntimeOp::BigIntNot => "bigint_not",
        RuntimeOp::BigIntAnd => "bigint_and",
        RuntimeOp::BigIntOr => "bigint_or",
        RuntimeOp::BigIntXor => "bigint_xor",
        RuntimeOp::BigIntShl => "bigint_shl",
        RuntimeOp::BigIntShr => "bigint_shr",
        RuntimeOp::BigIntPow => "bigint_pow",
        RuntimeOp::BigIntLt => "bigint_lt",
        RuntimeOp::BigIntLe => "bigint_le",
        RuntimeOp::BigIntGt => "bigint_gt",
        RuntimeOp::BigIntGe => "bigint_ge",
        RuntimeOp::BigIntEq => "bigint_eq",
        RuntimeOp::BigIntNeq => "bigint_neq",
        RuntimeOp::BigIntToString => "bigint_to_string",
        RuntimeOp::BigIntToNumber => "bigint_to_number",
        RuntimeOp::BigIntAsIntN => "bigint_as_int_n",
        RuntimeOp::BigIntAsUintN => "bigint_as_uint_n",
        RuntimeOp::BigIntInvalidBits => "bigint_invalid_bits",
        RuntimeOp::NumberToString => "number_to_string",
        RuntimeOp::NumberToFixed => "number_to_fixed",
        RuntimeOp::NumberToExponential => "number_to_exponential",
        RuntimeOp::NumberToPrecision => "number_to_precision",
        RuntimeOp::ArraySlice => "array_slice",
        RuntimeOp::ArrayIndexOf => "array_index_of",
        RuntimeOp::ArraySetLen => "array_set_len",
        RuntimeOp::StringToNumber => "string_to_number",
    }
}

fn fmt_unary(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Neg => "-",
        UnaryOp::Not => "!",
        UnaryOp::BitNot => "~",
    }
}
