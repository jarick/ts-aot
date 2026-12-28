use std::collections::HashSet;

use crate::body::RuntimeOp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeFeature {
    String,
    Array,
    Map,
    Result,
    Promise,
    Scheduler,
    HostIo,
    Console,
    Math,
    Date,
    Json,
    Symbol,
    BigInt,
    ArrayBuffer,
    TypedArray,
    Generator,
    WeakMap,
    WeakSet,
    WeakRef,
}

impl RuntimeFeature {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Array => "array",
            Self::Map => "map",
            Self::Result => "result",
            Self::Promise => "promise",
            Self::Scheduler => "scheduler",
            Self::HostIo => "host_io",
            Self::Console => "console",
            Self::Math => "math",
            Self::Date => "date",
            Self::Json => "json",
            Self::Symbol => "symbol",
            Self::BigInt => "bigint",
            Self::ArrayBuffer => "array_buffer",
            Self::TypedArray => "typed_array",
            Self::Generator => "generator",
            Self::WeakMap => "weak_map",
            Self::WeakSet => "weak_set",
            Self::WeakRef => "weak_ref",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeRequirements {
    needs_runtime: bool,
    features: HashSet<RuntimeFeature>,
}

impl RuntimeRequirements {
    #[must_use]
    pub fn needs_runtime(&self) -> bool {
        self.needs_runtime
    }

    #[must_use]
    pub fn needs(&self, feature: RuntimeFeature) -> bool {
        self.features.contains(&feature)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.needs_runtime && self.features.is_empty()
    }

    pub fn features(&self) -> impl Iterator<Item = RuntimeFeature> + '_ {
        self.features.iter().copied()
    }

    pub fn require(&mut self, op: RuntimeOp) {
        self.needs_runtime = true;
        for feature in features_for(op) {
            self.features.insert(*feature);
        }
    }

    pub fn merge(&mut self, other: &RuntimeRequirements) {
        self.needs_runtime |= other.needs_runtime;
        self.features.extend(other.features());
    }
}

fn features_for(op: RuntimeOp) -> &'static [RuntimeFeature] {
    use RuntimeFeature::{
        Array, ArrayBuffer, BigInt, Console, Date, Generator, HostIo, Json, Map, Math, Promise,
        Result as ResultFeat, Scheduler, String as StringFeat, Symbol, TypedArray, WeakMap,
        WeakRef, WeakSet,
    };
    match op {
        RuntimeOp::StringConcat
        | RuntimeOp::StringEquals
        | RuntimeOp::StringLen
        | RuntimeOp::StringIndexOf
        | RuntimeOp::StringCharAt
        | RuntimeOp::StringCharCodeAt
        | RuntimeOp::StringCodePointAt
        | RuntimeOp::StringSubstring
        | RuntimeOp::StringSlice
        | RuntimeOp::StringNormalize
        | RuntimeOp::StringToUpperCase
        | RuntimeOp::StringToLowerCase
        | RuntimeOp::StringToLocaleUpperCase
        | RuntimeOp::StringToLocaleLowerCase
        | RuntimeOp::StringFromCharCode
        | RuntimeOp::StringFromCodePoint
        | RuntimeOp::StringToNumber => &[StringFeat],
        RuntimeOp::ArrayCreate
        | RuntimeOp::ArrayCreateWithLen
        | RuntimeOp::ArrayGet
        | RuntimeOp::ArraySet
        | RuntimeOp::ArrayLen
        | RuntimeOp::ArraySetLen
        | RuntimeOp::ArrayPush
        | RuntimeOp::ArrayFrom
        | RuntimeOp::ArrayFromString
        | RuntimeOp::ArrayFromMapped
        | RuntimeOp::ArrayFromLengthMapped => &[Array],
        RuntimeOp::MapGet | RuntimeOp::MapSet => &[Map],
        RuntimeOp::ResultOk | RuntimeOp::ResultErr | RuntimeOp::ResultUnwrapOk => &[ResultFeat],
        RuntimeOp::PromiseCreate
        | RuntimeOp::PromiseResolve
        | RuntimeOp::PromiseAll
        | RuntimeOp::PromiseRace
        | RuntimeOp::PromiseAllSettled
        | RuntimeOp::PromiseAny
        | RuntimeOp::PromiseResolveStatic
        | RuntimeOp::PromiseRejectStatic
        | RuntimeOp::PromiseThenInstance
        | RuntimeOp::PromiseCatchInstance
        | RuntimeOp::PromiseFinallyInstance => &[Promise, Scheduler],
        RuntimeOp::HostConsoleLog => &[HostIo, Console],
        RuntimeOp::MathSqrt
        | RuntimeOp::MathAbs
        | RuntimeOp::MathFloor
        | RuntimeOp::MathCeil
        | RuntimeOp::MathRound
        | RuntimeOp::MathTrunc
        | RuntimeOp::MathSign
        | RuntimeOp::MathPow
        | RuntimeOp::MathLog
        | RuntimeOp::MathExp
        | RuntimeOp::MathSin
        | RuntimeOp::MathCos
        | RuntimeOp::MathTan
        | RuntimeOp::MathAsin
        | RuntimeOp::MathAcos
        | RuntimeOp::MathAtan
        | RuntimeOp::MathAtan2
        | RuntimeOp::MathMax
        | RuntimeOp::MathMin
        | RuntimeOp::MathRandom
        | RuntimeOp::MathCbrt
        | RuntimeOp::MathExpm1
        | RuntimeOp::MathLog1p
        | RuntimeOp::MathLog2
        | RuntimeOp::MathLog10
        | RuntimeOp::MathFround
        | RuntimeOp::MathImul
        | RuntimeOp::MathClz32
        | RuntimeOp::MathHypot
        | RuntimeOp::MathSinh
        | RuntimeOp::MathCosh
        | RuntimeOp::MathTanh
        | RuntimeOp::MathAsinh
        | RuntimeOp::MathAcosh
        | RuntimeOp::MathAtanh => &[Math],
        RuntimeOp::OpIn | RuntimeOp::OpInstanceof => &[],
        RuntimeOp::ObjectKeys
        | RuntimeOp::ObjectIs
        | RuntimeOp::ArrayOwnKeys
        | RuntimeOp::ArrayIsArray
        | RuntimeOp::ArrayIsArrayFalse => &[],
        RuntimeOp::TypeOf => {
            unreachable!("TypeOf is handled by MirExpr::TypeOf + emit_typeof, not MirStmt::Runtime")
        }
        RuntimeOp::DateNow
        | RuntimeOp::DateNewFromMs
        | RuntimeOp::DateParse
        | RuntimeOp::DateValueOf
        | RuntimeOp::DateGetTime
        | RuntimeOp::DateGetFullYear
        | RuntimeOp::DateGetMonth
        | RuntimeOp::DateGetDate
        | RuntimeOp::DateGetHours
        | RuntimeOp::DateGetMinutes
        | RuntimeOp::DateGetSeconds
        | RuntimeOp::DateGetMilliseconds
        | RuntimeOp::DateToIsoString
        | RuntimeOp::DateIsInvalid => &[Date],
        RuntimeOp::JsonParse
        | RuntimeOp::JsonParseString
        | RuntimeOp::JsonStringify
        | RuntimeOp::JsonStringifyString => &[Json],
        RuntimeOp::SymbolNew | RuntimeOp::SymbolFor | RuntimeOp::SymbolKeyFor => &[Symbol],
        RuntimeOp::BigIntNew
        | RuntimeOp::BigIntFromNumber
        | RuntimeOp::BigIntAdd
        | RuntimeOp::BigIntSub
        | RuntimeOp::BigIntMul
        | RuntimeOp::BigIntDiv
        | RuntimeOp::BigIntRem
        | RuntimeOp::BigIntNeg
        | RuntimeOp::BigIntNot
        | RuntimeOp::BigIntAnd
        | RuntimeOp::BigIntOr
        | RuntimeOp::BigIntXor
        | RuntimeOp::BigIntShl
        | RuntimeOp::BigIntShr
        | RuntimeOp::BigIntPow
        | RuntimeOp::BigIntLt
        | RuntimeOp::BigIntLe
        | RuntimeOp::BigIntGt
        | RuntimeOp::BigIntGe
        | RuntimeOp::BigIntEq
        | RuntimeOp::BigIntNeq
        | RuntimeOp::BigIntToString
        | RuntimeOp::BigIntToNumber
        | RuntimeOp::BigIntAsIntN
        | RuntimeOp::BigIntAsUintN
        | RuntimeOp::BigIntInvalidBits => &[BigInt],
        RuntimeOp::ArrayBufferNew | RuntimeOp::ArrayBufferSlice => &[ArrayBuffer],
        RuntimeOp::TypedArrayNew => &[TypedArray],
        RuntimeOp::WeakMapNew
        | RuntimeOp::WeakMapSet
        | RuntimeOp::WeakMapGet
        | RuntimeOp::WeakMapHas
        | RuntimeOp::WeakMapDelete
        | RuntimeOp::WeakMapClear => &[WeakMap],
        RuntimeOp::WeakSetNew
        | RuntimeOp::WeakSetAdd
        | RuntimeOp::WeakSetHas
        | RuntimeOp::WeakSetDelete => &[WeakSet],
        RuntimeOp::WeakRefNew | RuntimeOp::WeakRefDeref => &[WeakRef],
        RuntimeOp::NumberToString
        | RuntimeOp::NumberToFixed
        | RuntimeOp::NumberToExponential
        | RuntimeOp::NumberToPrecision => &[StringFeat],
        RuntimeOp::ArraySlice | RuntimeOp::ArrayIndexOf => &[Array],
        RuntimeOp::ThrowTypeError => &[],
        RuntimeOp::ArrayGetOrDefault | RuntimeOp::ArrayGetOptional => &[Array],
        RuntimeOp::ArrayConcat => &[Array],
        RuntimeOp::ArrayHole => &[Array],
        RuntimeOp::GeneratorNext => &[Generator],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_has_no_requirements() {
        let r = RuntimeRequirements::default();
        assert!(!r.needs_runtime());
        assert!(!r.needs(RuntimeFeature::String));
        assert!(!r.needs(RuntimeFeature::Array));
        assert!(!r.needs(RuntimeFeature::Map));
        assert!(!r.needs(RuntimeFeature::Result));
        assert!(!r.needs(RuntimeFeature::Promise));
        assert!(!r.needs(RuntimeFeature::Scheduler));
        assert!(!r.needs(RuntimeFeature::HostIo));
        assert!(!r.needs(RuntimeFeature::Console));
        assert!(!r.needs(RuntimeFeature::Math));
        assert!(r.is_empty());
    }

    #[test]
    fn require_string_op_sets_string_and_runtime() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::StringConcat);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::String));
        assert!(!r.needs(RuntimeFeature::Array));
        assert!(!r.needs(RuntimeFeature::Math));
    }

    #[test]
    fn require_array_op_sets_array_and_runtime() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::ArrayCreate);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::Array));
        assert!(!r.needs(RuntimeFeature::String));
    }

    #[test]
    fn require_promise_op_sets_promise_and_scheduler() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::PromiseCreate);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::Promise));
        assert!(r.needs(RuntimeFeature::Scheduler));
    }

    #[test]
    fn require_host_console_log_sets_host_io_and_console() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::HostConsoleLog);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::HostIo));
        assert!(r.needs(RuntimeFeature::Console));
        assert!(!r.needs(RuntimeFeature::Math));
    }

    #[test]
    fn require_math_sqrt_sets_math_only() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::MathSqrt);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::Math));
        assert!(!r.needs(RuntimeFeature::String));
        assert!(!r.needs(RuntimeFeature::Console));
    }

    #[test]
    fn require_generator_next_sets_generator_only() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::GeneratorNext);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::Generator));
        assert!(!r.needs(RuntimeFeature::String));
        assert!(!r.needs(RuntimeFeature::Array));
        assert!(!r.needs(RuntimeFeature::Math));
    }

    #[test]
    fn multiple_requires_accumulate() {
        let mut r = RuntimeRequirements::default();
        r.require(RuntimeOp::StringConcat);
        r.require(RuntimeOp::ArrayGet);
        r.require(RuntimeOp::MathSqrt);
        assert!(r.needs_runtime());
        assert!(r.needs(RuntimeFeature::String));
        assert!(r.needs(RuntimeFeature::Array));
        assert!(r.needs(RuntimeFeature::Math));
    }

    #[test]
    fn merge_combines_two_requirements() {
        let mut a = RuntimeRequirements::default();
        a.require(RuntimeOp::StringConcat);
        let mut b = RuntimeRequirements::default();
        b.require(RuntimeOp::ArrayCreate);
        a.merge(&b);
        assert!(a.needs(RuntimeFeature::String));
        assert!(a.needs(RuntimeFeature::Array));
    }
}
