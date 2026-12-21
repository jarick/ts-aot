use std::any::Any;
use std::fmt;

use crate::arena::Ctx;
use crate::bigint::{__ts_aot_bigint_to_string, BigIntHandle};
use crate::promise::__ts_aot_panic_message;
use crate::string::JsString;

#[derive(Clone, Debug, PartialEq)]
pub enum CaughtValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    BigInt(BigIntHandle),
}

impl CaughtValue {
    #[must_use]
    pub fn typeof_str(&self) -> &'static str {
        match self {
            CaughtValue::Undefined => "undefined",
            CaughtValue::Null => "object",
            CaughtValue::Bool(_) => "boolean",
            CaughtValue::Number(_) => "number",
            CaughtValue::Str(_) => "string",
            CaughtValue::BigInt(_) => "bigint",
        }
    }

    #[must_use]
    pub fn is_truthy(&self) -> bool {
        match self {
            CaughtValue::Undefined | CaughtValue::Null => false,
            CaughtValue::Bool(b) => *b,
            CaughtValue::Number(n) => *n != 0.0 && !n.is_nan(),
            CaughtValue::Str(s) => !s.is_empty(),
            CaughtValue::BigInt(value) => {
                use num_traits::Zero;
                !value.value().is_zero()
            }
        }
    }

    #[must_use]
    pub fn to_js_string<'a>(&self, ctx: &Ctx<'a>) -> JsString<'a> {
        JsString::Valid(ctx.arena.alloc_str(&self.to_string()))
    }
}

impl fmt::Display for CaughtValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaughtValue::Undefined => f.write_str("undefined"),
            CaughtValue::Null => f.write_str("null"),
            CaughtValue::Bool(b) => write!(f, "{b}"),
            CaughtValue::Number(n) => f.write_str(&js_number_to_string(*n)),
            CaughtValue::Str(s) => f.write_str(s),
            CaughtValue::BigInt(value) => f.write_str(&__ts_aot_bigint_to_string(value, None)),
        }
    }
}

fn js_number_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity".to_owned()
        } else {
            "Infinity".to_owned()
        };
    }
    let negative = value.is_sign_negative();
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("Rust exponential formatting writes an exponent");
    let exponent: i32 = exponent
        .parse()
        .expect("Rust exponential formatting writes a decimal exponent");
    let digits = mantissa.replace('.', "");
    let k = i32::try_from(digits.len()).expect("a floating-point mantissa is short");
    let n = exponent + 1;
    let body = if k <= n && n <= 21 {
        let mut body = digits;
        for _ in 0..(n - k) {
            body.push('0');
        }
        body
    } else if 0 < n && n <= 21 {
        let split = usize::try_from(n).expect("0 < n <= 21 fits a usize");
        let (head, tail) = digits.split_at(split);
        format!("{head}.{tail}")
    } else if -6 < n && n <= 0 {
        let zeros = "0".repeat(usize::try_from(-n).expect("n is negative here"));
        format!("0.{zeros}{digits}")
    } else {
        let power = n - 1;
        let sign = if power < 0 { "-" } else { "+" };
        let magnitude = power.unsigned_abs();
        if k == 1 {
            format!("{digits}e{sign}{magnitude}")
        } else {
            let (head, tail) = digits.split_at(1);
            format!("{head}.{tail}e{sign}{magnitude}")
        }
    };
    if negative { format!("-{body}") } else { body }
}

macro_rules! impl_from_int {
    ($($t:ty),*) => {
        $(
            impl From<$t> for CaughtValue {
                fn from(value: $t) -> Self {
                    use num_traits::ToPrimitive;
                    CaughtValue::Number(value.to_f64().unwrap_or(f64::NAN))
                }
            }
        )*
    };
}

impl_from_int!(i8, i16, i32, i64, u8, u16, u32, u64);

impl From<f32> for CaughtValue {
    fn from(value: f32) -> Self {
        CaughtValue::Number(f64::from(value))
    }
}

impl From<f64> for CaughtValue {
    fn from(value: f64) -> Self {
        CaughtValue::Number(value)
    }
}

impl From<bool> for CaughtValue {
    fn from(value: bool) -> Self {
        CaughtValue::Bool(value)
    }
}

impl From<JsString<'_>> for CaughtValue {
    fn from(value: JsString<'_>) -> Self {
        CaughtValue::Str(value.to_string_lossy())
    }
}

impl From<&str> for CaughtValue {
    fn from(value: &str) -> Self {
        CaughtValue::Str(value.to_owned())
    }
}

impl From<String> for CaughtValue {
    fn from(value: String) -> Self {
        CaughtValue::Str(value)
    }
}

#[must_use]
pub fn __ts_aot_caught_eq<T: Into<CaughtValue>>(caught: &CaughtValue, other: T) -> bool {
    *caught == other.into()
}

#[must_use]
pub fn __ts_aot_caught_eq_dyn<T: 'static>(caught: &CaughtValue, other: &T) -> bool {
    use num_traits::ToPrimitive;
    let any = other as &dyn Any;
    let other_value = if let Some(v) = any.downcast_ref::<bool>() {
        CaughtValue::Bool(*v)
    } else if let Some(v) = any.downcast_ref::<f64>() {
        CaughtValue::Number(*v)
    } else if let Some(v) = any.downcast_ref::<f32>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<i64>() {
        CaughtValue::Number(v.to_f64().unwrap_or(f64::NAN))
    } else if let Some(v) = any.downcast_ref::<u64>() {
        CaughtValue::Number(v.to_f64().unwrap_or(f64::NAN))
    } else if let Some(v) = any.downcast_ref::<i32>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<u32>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<i16>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<u16>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<i8>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<u8>() {
        CaughtValue::Number(f64::from(*v))
    } else if let Some(v) = any.downcast_ref::<String>() {
        CaughtValue::Str(v.clone())
    } else if let Some(v) = any.downcast_ref::<&str>() {
        CaughtValue::Str((*v).to_owned())
    } else {
        return false;
    };
    *caught == other_value
}

fn caught_from_payload(payload: &(dyn Any + Send)) -> Option<CaughtValue> {
    use num_traits::ToPrimitive;
    if let Some(c) = payload.downcast_ref::<CaughtValue>() {
        return Some(c.clone());
    }
    if let Some(s) = payload.downcast_ref::<String>() {
        return Some(CaughtValue::Str(s.clone()));
    }
    if let Some(s) = payload.downcast_ref::<&str>() {
        return Some(CaughtValue::Str((*s).to_owned()));
    }
    if let Some(s) = payload.downcast_ref::<JsString<'static>>() {
        return Some(CaughtValue::Str(s.to_string_lossy()));
    }
    if let Some(value) = payload.downcast_ref::<BigIntHandle>() {
        return Some(CaughtValue::BigInt(value.clone()));
    }
    if let Some(n) = payload.downcast_ref::<i64>() {
        return Some(CaughtValue::Number(n.to_f64().unwrap_or(f64::NAN)));
    }
    if let Some(n) = payload.downcast_ref::<u64>() {
        return Some(CaughtValue::Number(n.to_f64().unwrap_or(f64::NAN)));
    }
    if let Some(n) = payload.downcast_ref::<i32>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(n) = payload.downcast_ref::<u32>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(n) = payload.downcast_ref::<i16>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(n) = payload.downcast_ref::<u16>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(n) = payload.downcast_ref::<i8>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(n) = payload.downcast_ref::<u8>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(n) = payload.downcast_ref::<f64>() {
        return Some(CaughtValue::Number(*n));
    }
    if let Some(n) = payload.downcast_ref::<f32>() {
        return Some(CaughtValue::Number(f64::from(*n)));
    }
    if let Some(b) = payload.downcast_ref::<bool>() {
        return Some(CaughtValue::Bool(*b));
    }
    if payload.downcast_ref::<()>().is_some() {
        return Some(CaughtValue::Undefined);
    }
    None
}

#[must_use]
pub fn __ts_aot_catch_bind(payload: &(dyn Any + Send)) -> CaughtValue {
    caught_from_payload(payload)
        .unwrap_or_else(|| CaughtValue::Str(__ts_aot_panic_message(payload)))
}

pub trait FromCaught: Sized {
    fn from_caught(caught: &CaughtValue) -> Option<Self>;
}

macro_rules! impl_from_caught_int {
    ($(($t:ty, $method:ident)),* $(,)?) => {
        $(
            impl FromCaught for $t {
                fn from_caught(caught: &CaughtValue) -> Option<Self> {
                    use num_traits::ToPrimitive;
                    match caught {
                        CaughtValue::Number(n) => n.$method(),
                        _ => None,
                    }
                }
            }
        )*
    };
}

impl_from_caught_int!(
    (i8, to_i8),
    (i16, to_i16),
    (i32, to_i32),
    (i64, to_i64),
    (u8, to_u8),
    (u16, to_u16),
    (u32, to_u32),
    (u64, to_u64),
    (f32, to_f32),
    (f64, to_f64),
);

impl FromCaught for bool {
    fn from_caught(caught: &CaughtValue) -> Option<Self> {
        match caught {
            CaughtValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

impl FromCaught for BigIntHandle {
    fn from_caught(caught: &CaughtValue) -> Option<Self> {
        match caught {
            CaughtValue::BigInt(value) => Some(value.clone()),
            CaughtValue::Bool(b) => Some(BigIntHandle::new(if *b { "1" } else { "0" })),
            CaughtValue::Number(n) => {
                if !n.is_finite() || n.fract() != 0.0 {
                    None
                } else {
                    Some(BigIntHandle::new(&format!("{n:.0}")))
                }
            }
            CaughtValue::Str(s) => crate::bigint::parse_string_integer_literal(s)
                .ok()
                .map(BigIntHandle::from_bigint),
            CaughtValue::Undefined | CaughtValue::Null => None,
        }
    }
}

pub fn __ts_aot_catch_string<'a>(
    ctx: &Ctx<'a>,
    payload: Box<dyn Any + Send>,
) -> Result<JsString<'a>, Box<dyn Any + Send>> {
    match payload.downcast::<CaughtValue>() {
        Ok(caught) => match &*caught {
            CaughtValue::Str(s) => Ok(JsString::Valid(ctx.arena.alloc_str(s))),
            _ => Err(caught),
        },
        Err(payload) => match caught_from_payload(&*payload) {
            Some(CaughtValue::Str(s)) => Ok(JsString::Valid(ctx.arena.alloc_str(&s))),
            _ => Err(payload),
        },
    }
}

pub fn __ts_aot_catch_typed<T: FromCaught + 'static>(
    payload: Box<dyn Any + Send>,
) -> Result<T, Box<dyn Any + Send>> {
    match payload.downcast::<T>() {
        Ok(value) => Ok(*value),
        Err(payload) => match caught_from_payload(&*payload) {
            Some(caught) => match T::from_caught(&caught) {
                Some(value) => Ok(value),
                None => Err(payload),
            },
            None => Err(payload),
        },
    }
}

fn is_js_whitespace(c: char) -> bool {
    match c {
        '\u{FEFF}' => true,
        '\u{0085}' => false,
        _ => c.is_whitespace(),
    }
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

fn radix_prefix(text: &str) -> Option<(u32, &str)> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'0' {
        return None;
    }
    match bytes[1] {
        b'x' | b'X' => Some((16, &text[2..])),
        b'o' | b'O' => Some((8, &text[2..])),
        b'b' | b'B' => Some((2, &text[2..])),
        _ => None,
    }
}

fn is_decimal_number_literal(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        i += 1;
    }
    if text.get(i..) == Some("Infinity") {
        return true;
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - frac_start;
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
        i += 1;
        if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

fn js_string_to_number(text: &str) -> f64 {
    let trimmed = js_trim(text);
    if trimmed.is_empty() {
        return 0.0;
    }
    if let Some((radix, digits)) = radix_prefix(trimmed) {
        use num_traits::{Num, ToPrimitive};
        return match num_bigint::BigInt::from_str_radix(digits, radix) {
            Ok(value) => value.to_f64().unwrap_or(f64::NAN),
            Err(_) => f64::NAN,
        };
    }
    if !is_decimal_number_literal(trimmed) {
        return f64::NAN;
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

#[must_use]
pub fn __ts_aot_caught_number(caught: &CaughtValue) -> f64 {
    match caught {
        CaughtValue::Undefined => f64::NAN,
        CaughtValue::Null => 0.0,
        CaughtValue::Bool(value) => {
            if *value {
                1.0
            } else {
                0.0
            }
        }
        CaughtValue::Number(value) => *value,
        CaughtValue::Str(text) => js_string_to_number(text),
        CaughtValue::BigInt(value) => value.to_f64(),
    }
}

#[must_use]
pub fn __ts_aot_caught_string<'a>(ctx: &Ctx<'a>, caught: &CaughtValue) -> JsString<'a> {
    caught.to_js_string(ctx)
}

#[must_use]
pub fn __ts_aot_caught_to<T: FromCaught>(caught: &CaughtValue) -> T {
    match T::from_caught(caught) {
        Some(value) => value,
        None => crate::host::__ts_aot_throw(format!(
            "TypeError: a thrown value of type `{}` cannot be used where the asserted type requires \
             a different primitive",
            caught.typeof_str()
        )),
    }
}

#[must_use]
pub fn __ts_aot_catch_refuse<T>(caught: &CaughtValue) -> T {
    crate::host::__ts_aot_throw(format!(
        "TypeError: a thrown value of type `{}` cannot be bound to a catch parameter of a different \
         type",
        caught.typeof_str()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catch_bind_preserves_primitive_payload_kind() {
        assert_eq!(
            __ts_aot_catch_bind(&7_i64),
            CaughtValue::Number(7.0),
            "a thrown number must stay a number"
        );
        assert_eq!(
            __ts_aot_catch_bind(&"boom".to_owned()),
            CaughtValue::Str("boom".to_owned()),
            "a thrown string must stay a string"
        );
        assert_eq!(
            __ts_aot_catch_bind(&true),
            CaughtValue::Bool(true),
            "a thrown boolean must stay a boolean"
        );
    }

    #[test]
    fn catch_bind_maps_a_unit_payload_to_undefined() {
        assert_eq!(__ts_aot_catch_bind(&()), CaughtValue::Undefined);
    }

    #[test]
    fn catch_typed_converts_a_payload_of_a_different_numeric_width() {
        let payload: Box<dyn Any + Send> = Box::new(7_i32);
        assert_eq!(
            __ts_aot_catch_typed::<f64>(payload).expect("an integer payload recovers as f64"),
            7.0
        );
    }

    #[test]
    fn catch_typed_rejects_a_payload_of_an_unrelated_kind() {
        let payload: Box<dyn Any + Send> = Box::new("boom".to_owned());
        assert!(
            __ts_aot_catch_typed::<f64>(payload).is_err(),
            "a string payload must not be recovered as f64"
        );
    }

    #[test]
    fn catch_bind_recovers_arena_string_payload() {
        let payload: Box<dyn Any + Send> = Box::new(JsString::Valid("boom"));
        assert_eq!(
            __ts_aot_catch_bind(&*payload),
            CaughtValue::Str("boom".to_owned()),
            "a thrown arena string (`JsString<'static>`) must recover its text, not fall back to \
             `__ts_aot_panic_message`"
        );
    }

    #[test]
    fn caught_equality_is_tag_aware() {
        let number = CaughtValue::from(1_i64);
        let string = CaughtValue::from("1");
        assert_eq!(number, number);
        assert_ne!(
            number, string,
            "`1 === 1` must not hold against the string \"1\" (no stringification)"
        );
        assert!(__ts_aot_caught_eq(&number, 1_i64));
        assert!(__ts_aot_caught_eq(&number, 1.0_f64));
        assert!(!__ts_aot_caught_eq(&number, "1"));
        assert!(__ts_aot_caught_eq(&string, "1"));
        assert!(!__ts_aot_caught_eq(&string, 1_i64));
    }

    #[test]
    fn caught_typeof_and_stringification() {
        assert_eq!(CaughtValue::from(1_i64).typeof_str(), "number");
        assert_eq!(CaughtValue::from("x").typeof_str(), "string");
        assert_eq!(CaughtValue::from(true).typeof_str(), "boolean");
        assert_eq!(CaughtValue::from(1_i64).to_string(), "1");
        assert_eq!(CaughtValue::from("x").to_string(), "x");
    }

    #[test]
    fn caught_number_stringification_follows_javascript() {
        assert_eq!(CaughtValue::Number(-0.0).to_string(), "0");
        assert_eq!(CaughtValue::Number(1e21).to_string(), "1e+21");
        assert_eq!(CaughtValue::Number(1e-7).to_string(), "1e-7");
        assert_eq!(CaughtValue::Number(1e-6).to_string(), "0.000001");
        assert_eq!(CaughtValue::Number(0.5).to_string(), "0.5");
        assert_eq!(CaughtValue::Number(100.0).to_string(), "100");
        assert_eq!(CaughtValue::Number(-1.5).to_string(), "-1.5");
        assert_eq!(CaughtValue::Number(-1e-7).to_string(), "-1e-7");
        assert_eq!(CaughtValue::Number(123.456).to_string(), "123.456");
        assert_eq!(
            CaughtValue::Number(1e20).to_string(),
            "100000000000000000000"
        );
        assert_eq!(CaughtValue::Number(f64::NAN).to_string(), "NaN");
        assert_eq!(CaughtValue::Number(f64::INFINITY).to_string(), "Infinity");
        assert_eq!(
            CaughtValue::Number(f64::NEG_INFINITY).to_string(),
            "-Infinity"
        );
    }

    #[test]
    fn caught_number_conversion_follows_javascript() {
        let number = |text: &str| __ts_aot_caught_number(&CaughtValue::Str(text.to_owned()));
        assert_eq!(__ts_aot_caught_number(&CaughtValue::Null), 0.0);
        assert!(__ts_aot_caught_number(&CaughtValue::Undefined).is_nan());
        assert_eq!(__ts_aot_caught_number(&CaughtValue::Bool(true)), 1.0);
        assert_eq!(__ts_aot_caught_number(&CaughtValue::Bool(false)), 0.0);
        assert_eq!(number("0x10"), 16.0);
        assert_eq!(number("0X10"), 16.0);
        assert_eq!(number("0b101"), 5.0);
        assert_eq!(number("0o17"), 15.0);
        assert_eq!(number("1e3"), 1000.0);
        assert_eq!(number(""), 0.0);
        assert_eq!(number("  \t\n"), 0.0);
        assert_eq!(number("\u{FEFF}"), 0.0);
        assert_eq!(number(" 12 "), 12.0);
        assert_eq!(number("+5"), 5.0);
        assert_eq!(number("-5"), -5.0);
        assert_eq!(number("5."), 5.0);
        assert_eq!(number(".5"), 0.5);
        assert_eq!(number("Infinity"), f64::INFINITY);
        assert_eq!(number("-Infinity"), f64::NEG_INFINITY);
        assert_eq!(number("0x1fffffffffffff"), 9_007_199_254_740_991.0);
        assert_eq!(
            number(&format!("0x{}", "f".repeat(40))),
            1.461_501_637_330_903e48
        );
        assert!(number("12px").is_nan());
        assert!(number("-0x10").is_nan());
        assert!(number("infinity").is_nan());
        assert!(number("1e").is_nan());
        assert!(number("0x").is_nan());
        assert!(number("nan").is_nan());
        assert!(number("\u{0085}").is_nan());
        let negative_zero = number("-0");
        assert!(negative_zero == 0.0 && negative_zero.is_sign_negative());
    }

    #[test]
    fn catch_bind_preserves_a_thrown_bigint() {
        let payload = BigIntHandle::new("1");
        assert_eq!(
            __ts_aot_catch_bind(&payload),
            CaughtValue::BigInt(BigIntHandle::new("1")),
            "a thrown bigint must recover its value, not fall back to `__ts_aot_panic_message`"
        );
        let caught = CaughtValue::BigInt(BigIntHandle::new("1"));
        assert_eq!(caught.to_string(), "1");
        assert_eq!(caught.typeof_str(), "bigint");
        assert!(caught.is_truthy());
        assert!(!CaughtValue::BigInt(BigIntHandle::new("0")).is_truthy());
        assert_eq!(__ts_aot_caught_number(&caught), 1.0);
    }

    #[test]
    fn a_bigint_catch_binding_converts_like_javascript() {
        assert_eq!(
            __ts_aot_caught_to::<BigIntHandle>(&CaughtValue::from(true)),
            BigIntHandle::new("1")
        );
        assert_eq!(
            __ts_aot_caught_to::<BigIntHandle>(&CaughtValue::Str("0x10".to_owned())),
            BigIntHandle::new("16")
        );
        assert_eq!(
            __ts_aot_caught_to::<BigIntHandle>(&CaughtValue::Number(1e30)),
            BigIntHandle::new("1000000000000000019884624838656")
        );
        assert!(
            BigIntHandle::from_caught(&CaughtValue::Number(1.5)).is_none(),
            "a fractional number has no bigint value"
        );
        assert_eq!(
            __ts_aot_catch_typed::<BigIntHandle>(Box::new(CaughtValue::Number(5.0)))
                .expect("an integral number recovers as a bigint"),
            BigIntHandle::new("5")
        );
        assert!(
            __ts_aot_catch_typed::<BigIntHandle>(Box::new(CaughtValue::Number(5.5))).is_err(),
            "a fractional number has no bigint value"
        );
    }

    #[test]
    fn caught_dyn_equality_matches_primitives() {
        assert!(__ts_aot_caught_eq_dyn(&CaughtValue::from(1_i64), &1_i64));
        assert!(__ts_aot_caught_eq_dyn(&CaughtValue::from(1_i64), &1.0_f64));
        assert!(!__ts_aot_caught_eq_dyn(&CaughtValue::from(1_i64), &"1"));
        assert!(__ts_aot_caught_eq_dyn(&CaughtValue::from("x"), &"x"));
        assert!(__ts_aot_caught_eq_dyn(&CaughtValue::from(true), &true));
        assert!(
            !__ts_aot_caught_eq_dyn(&CaughtValue::from(1_i64), &()),
            "an unsupported payload type must not spuriously equal a caught number"
        );
    }

    #[test]
    fn catch_bind_preserves_rethrown_caught_value() {
        let rethrown = CaughtValue::from(7_i64);
        assert_eq!(
            __ts_aot_catch_bind(&rethrown),
            rethrown,
            "a rethrown `CaughtValue` payload must be preserved (cloned), not stringified"
        );
        let rethrown_str = CaughtValue::from("boom");
        assert_eq!(__ts_aot_catch_bind(&rethrown_str), rethrown_str);
    }

    #[test]
    fn catch_bind_handles_extended_integer_payloads() {
        assert_eq!(__ts_aot_catch_bind(&5_u32), CaughtValue::Number(5.0));
        assert_eq!(__ts_aot_catch_bind(&5_u16), CaughtValue::Number(5.0));
        assert_eq!(__ts_aot_catch_bind(&5_u8), CaughtValue::Number(5.0));
        assert_eq!(__ts_aot_catch_bind(&5_i16), CaughtValue::Number(5.0));
        assert_eq!(__ts_aot_catch_bind(&5_i8), CaughtValue::Number(5.0));
        assert_eq!(__ts_aot_catch_bind(&5_u64), CaughtValue::Number(5.0));
    }

    struct NoHost;
    impl crate::arena::Host for NoHost {}

    #[test]
    fn catch_typed_recovers_from_caught_value() {
        let payload: Box<dyn Any + Send> = Box::new(CaughtValue::from(7_i64));
        assert_eq!(
            __ts_aot_catch_typed::<i64>(payload).expect("number recovers as i64"),
            7
        );
        let payload: Box<dyn Any + Send> = Box::new(42_i64);
        assert_eq!(
            __ts_aot_catch_typed::<i64>(payload).expect("a direct i64 payload still downcasts"),
            42
        );
        let host = NoHost;
        crate::arena::run_in_arena(&host, |ctx| {
            let payload: Box<dyn Any + Send> = Box::new(CaughtValue::from(7_i64));
            assert!(
                __ts_aot_catch_string(ctx, payload).is_err(),
                "an incompatible typed catch must keep the mismatch (Err) behavior"
            );
            let payload: Box<dyn Any + Send> = Box::new(CaughtValue::from("x"));
            assert_eq!(
                __ts_aot_catch_string(ctx, payload)
                    .expect("string recovers as JsString")
                    .to_string_lossy(),
                "x"
            );
        });
    }

    #[test]
    fn catch_typed_string_recovers_raw_arena_string_payload() {
        let host = NoHost;
        crate::arena::run_in_arena(&host, |ctx| {
            let payload: Box<dyn Any + Send> = Box::new(JsString::Valid("boom"));
            assert_eq!(
                __ts_aot_catch_string(ctx, payload)
                    .expect("a typed string catch must recover a raw arena string payload")
                    .to_string_lossy(),
                "boom"
            );
        });
    }

    #[test]
    fn catch_string_recovers_a_bigint_payload_through_the_fallback() {
        let host = NoHost;
        crate::arena::run_in_arena(&host, |ctx| {
            let payload: Box<dyn Any + Send> = Box::new(BigIntHandle::new("1"));
            let rejected =
                __ts_aot_catch_string(ctx, payload).expect_err("a bigint is not a string");
            let caught = __ts_aot_catch_bind(&*rejected);
            assert_eq!(__ts_aot_caught_string(ctx, &caught).to_string_lossy(), "1");
        });
    }

    #[test]
    fn a_bigint_panic_payload_reports_its_decimal_text() {
        let payload: Box<dyn Any + Send> = Box::new(BigIntHandle::new("-12"));
        assert_eq!(
            crate::promise::__ts_aot_panic_message(&*payload),
            "-12",
            "an uncaught bigint must report its value, not `uncaught error`"
        );
    }

    #[test]
    fn catch_typed_numeric_conversion_semantics() {
        let payload: Box<dyn Any + Send> = Box::new(CaughtValue::Number(7.9_f64));
        assert_eq!(
            __ts_aot_catch_typed::<i64>(payload).expect("an in-range number recovers as i64"),
            7,
            "integer recovery truncates toward zero"
        );
        let payload: Box<dyn Any + Send> = Box::new(CaughtValue::Number(300.0_f64));
        assert!(
            __ts_aot_catch_typed::<u8>(payload).is_err(),
            "an out-of-range integer recovery is a mismatch (Err), not a wraparound"
        );
        let payload: Box<dyn Any + Send> = Box::new(CaughtValue::Number(1.5_f64));
        assert_eq!(
            __ts_aot_catch_typed::<f32>(payload)
                .expect("number narrows to f32")
                .to_bits(),
            1.5_f32.to_bits()
        );
        let payload: Box<dyn Any + Send> = Box::new(CaughtValue::Number(1.5_f64));
        assert_eq!(
            __ts_aot_catch_typed::<f64>(payload)
                .expect("number stays f64")
                .to_bits(),
            1.5_f64.to_bits()
        );
    }
}
