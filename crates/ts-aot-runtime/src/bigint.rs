use std::fmt;
use std::ops::{Add, BitAnd, BitOr, BitXor, Div, Mul, Neg, Not, Rem, Sub};
use std::sync::Arc;

use num_bigint::{BigInt, Sign as BigIntSign};
use num_traits::{FromPrimitive, Num, ToPrimitive, Zero};

use crate::host::__ts_aot_throw;
use crate::numbers::decimal_to_string;

#[derive(Debug, Clone)]
pub struct BigIntHandle {
    value: Arc<BigInt>,
}

#[derive(Debug)]
pub struct BigIntSyntaxError {
    pub message: String,
}

impl BigIntSyntaxError {
    #[must_use]
    pub fn new(message: &str) -> Self {
        Self {
            message: message.to_owned(),
        }
    }
}

impl fmt::Display for BigIntSyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BigIntSyntaxError: {}", self.message)
    }
}

pub fn parse_string_integer_literal(s: &str) -> Result<BigInt, BigIntSyntaxError> {
    parse_string_integer_literal_limited(s, BIGINT_MAX_BITS)
}

fn parse_string_integer_literal_limited(s: &str, limit: u64) -> Result<BigInt, BigIntSyntaxError> {
    let trimmed = ecma_trim_whitespace(s);
    if trimmed.is_empty() {
        return Ok(BigInt::zero());
    }
    if trimmed.contains('_') {
        return Err(BigIntSyntaxError::new(&format!(
            "Cannot convert {s} to a BigInt"
        )));
    }
    let lower = trimmed.to_lowercase();
    let (sign, body, had_explicit_sign) = parse_sign(&lower);
    if had_explicit_sign {
        let parsed = parse_decimal_literal_limited(body, limit)
            .ok_or_else(|| BigIntSyntaxError::new(&format!("Cannot convert {s} to a BigInt")))?;
        return Ok(match sign {
            Sign::Positive => parsed,
            Sign::Negative => -parsed,
        });
    }
    if let Some(value) = parse_unsigned_non_decimal_literal_limited(body, limit) {
        return Ok(value);
    }
    if let Some(value) = parse_decimal_literal_limited(body, limit) {
        return Ok(value);
    }
    Err(BigIntSyntaxError::new(&format!(
        "Cannot convert {s} to a BigInt"
    )))
}

enum Sign {
    Positive,
    Negative,
}

fn parse_sign(s: &str) -> (Sign, &str, bool) {
    let bytes = s.as_bytes();
    if bytes.first() == Some(&b'+') {
        (Sign::Positive, &s[1..], true)
    } else if bytes.first() == Some(&b'-') {
        (Sign::Negative, &s[1..], true)
    } else {
        (Sign::Positive, s, false)
    }
}

fn parse_decimal_literal_limited(s: &str, limit: u64) -> Option<BigInt> {
    if s.is_empty() {
        return None;
    }
    if matches!(s.as_bytes().first(), Some(b'+' | b'-')) {
        return None;
    }
    parse_radix_limited(s, 10, limit)
}

fn parse_unsigned_non_decimal_literal_limited(s: &str, limit: u64) -> Option<BigInt> {
    let bytes = s.as_bytes();
    let (digits, radix) = if bytes.starts_with(b"0x") {
        (&s[2..], 16u32)
    } else if bytes.starts_with(b"0o") {
        (&s[2..], 8u32)
    } else if bytes.starts_with(b"0b") {
        (&s[2..], 2u32)
    } else {
        return None;
    };
    parse_radix_limited(digits, radix, limit)
}

fn bigint_digits_bit_bounds(digits: &str, radix: u32) -> (u128, u128) {
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return (0, 0);
    }
    let len = significant.len();
    let d = u128::try_from(len).unwrap_or(u128::MAX);
    match radix {
        2 => (d, d),
        8 => (3 * (d - 1) + 1, 3 * d),
        16 => (4 * (d - 1) + 1, 4 * d),
        10 => {
            const DECIMAL_LOG2_NUM: u128 = 3_321_928_094_887_362;
            const DECIMAL_LOG2_SCALE: u128 = 1_000_000_000_000_000;
            let lower = d.saturating_sub(1).saturating_mul(DECIMAL_LOG2_NUM) / DECIMAL_LOG2_SCALE;
            let upper = d.saturating_mul(DECIMAL_LOG2_NUM) / DECIMAL_LOG2_SCALE + 3;
            (lower, upper)
        }
        _ => (0, u128::MAX),
    }
}

fn parse_radix_limited(digits: &str, radix: u32, limit: u64) -> Option<BigInt> {
    if digits.is_empty() || !digits.bytes().all(|byte| (byte as char).is_digit(radix)) {
        return None;
    }
    let (lower, _) = bigint_digits_bit_bounds(digits, radix);
    if lower > u128::from(limit) {
        __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string());
    }
    let parsed = BigInt::from_str_radix(digits, radix).ok()?;
    if parsed.bits() > limit {
        __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string());
    }
    Some(parsed)
}

fn is_ecma_whitespace(c: char) -> bool {
    match c {
        '\u{FEFF}' => true,
        '\u{0085}' => false,
        _ => c.is_whitespace(),
    }
}

fn first_non_ws<I>(mut iter: I) -> Option<(usize, char)>
where
    I: Iterator<Item = (usize, char)>,
{
    iter.find(|(_, c)| !is_ecma_whitespace(*c))
}

fn ecma_trim_whitespace(s: &str) -> &str {
    let leading_end = first_non_ws(s.char_indices()).map_or(s.len(), |(i, _)| i);
    let trailing_start = first_non_ws(s.char_indices().rev()).map_or(0, |(i, c)| i + c.len_utf8());
    if leading_end > trailing_start {
        ""
    } else {
        &s[leading_end..trailing_start]
    }
}

impl BigIntHandle {
    #[must_use]
    pub fn new(value: &str) -> Self {
        match parse_string_integer_literal(value) {
            Ok(parsed) => Self {
                value: Arc::new(parsed),
            },
            Err(e) => __ts_aot_throw(e),
        }
    }

    #[must_use]
    pub fn from_bigint(value: BigInt) -> Self {
        Self {
            value: Arc::new(value),
        }
    }

    #[must_use]
    pub fn value(&self) -> &BigInt {
        &self.value
    }

    #[must_use]
    pub fn to_f64(&self) -> f64 {
        self.value.to_f64().unwrap_or(f64::NAN)
    }

    #[must_use]
    pub fn to_i64(&self) -> Option<i64> {
        self.value.to_i64()
    }
}

impl PartialEq for BigIntHandle {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl Eq for BigIntHandle {}

impl Add for BigIntHandle {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            value: Arc::new(bigint_checked(bigint_add_limited(
                self.value.as_ref(),
                rhs.value.as_ref(),
                BIGINT_MAX_BITS,
            ))),
        }
    }
}

impl Sub for BigIntHandle {
    type Output = Self;
    fn sub(self, rhs: Self) -> Self {
        Self {
            value: Arc::new(bigint_checked(bigint_sub_limited(
                self.value.as_ref(),
                rhs.value.as_ref(),
                BIGINT_MAX_BITS,
            ))),
        }
    }
}

impl Mul for BigIntHandle {
    type Output = Self;
    fn mul(self, rhs: Self) -> Self {
        Self {
            value: Arc::new(bigint_checked(bigint_mul_limited(
                self.value.as_ref(),
                rhs.value.as_ref(),
                BIGINT_MAX_BITS,
            ))),
        }
    }
}

impl Div for BigIntHandle {
    type Output = Self;
    fn div(self, rhs: Self) -> Self {
        if rhs.value.is_zero() {
            __ts_aot_throw("RangeError: Division by zero".to_string())
        }
        Self {
            value: Arc::new(self.value.as_ref() / rhs.value.as_ref()),
        }
    }
}

impl Rem for BigIntHandle {
    type Output = Self;
    fn rem(self, rhs: Self) -> Self {
        if rhs.value.is_zero() {
            __ts_aot_throw("RangeError: Division by zero".to_string())
        }
        Self {
            value: Arc::new(self.value.as_ref() % rhs.value.as_ref()),
        }
    }
}

impl Neg for BigIntHandle {
    type Output = Self;
    fn neg(self) -> Self {
        Self {
            value: Arc::new(-self.value.as_ref()),
        }
    }
}

impl BitAnd for BigIntHandle {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self {
        Self {
            value: Arc::new(self.value.as_ref() & rhs.value.as_ref()),
        }
    }
}

impl BitOr for BigIntHandle {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self {
            value: Arc::new(self.value.as_ref() | rhs.value.as_ref()),
        }
    }
}

impl BitXor for BigIntHandle {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self {
        Self {
            value: Arc::new(self.value.as_ref() ^ rhs.value.as_ref()),
        }
    }
}

impl Not for BigIntHandle {
    type Output = Self;
    fn not(self) -> Self {
        Self {
            value: Arc::new(bigint_checked(bigint_not_limited(
                self.value.as_ref(),
                BIGINT_MAX_BITS,
            ))),
        }
    }
}

#[must_use]
pub fn __ts_aot_bigint_new(value: &str) -> BigIntHandle {
    BigIntHandle::new(value)
}

#[must_use]
pub fn __ts_aot_bigint_add(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(bigint_checked(bigint_add_limited(
        lhs.value(),
        rhs.value(),
        BIGINT_MAX_BITS,
    )))
}

#[must_use]
pub fn __ts_aot_bigint_sub(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(bigint_checked(bigint_sub_limited(
        lhs.value(),
        rhs.value(),
        BIGINT_MAX_BITS,
    )))
}

#[must_use]
pub fn __ts_aot_bigint_mul(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(bigint_checked(bigint_mul_limited(
        lhs.value(),
        rhs.value(),
        BIGINT_MAX_BITS,
    )))
}

#[must_use]
pub fn __ts_aot_bigint_div(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    if rhs.value().is_zero() {
        __ts_aot_throw("RangeError: Division by zero".to_string())
    }
    BigIntHandle::from_bigint(lhs.value() / rhs.value())
}

#[must_use]
pub fn __ts_aot_bigint_rem(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    if rhs.value().is_zero() {
        __ts_aot_throw("RangeError: Division by zero".to_string())
    }
    BigIntHandle::from_bigint(lhs.value() % rhs.value())
}

#[must_use]
pub fn __ts_aot_bigint_neg(value: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(-value.value())
}

const BIGINT_MAX_BITS: u64 = 1 << 30;

fn bigint_throw_too_large() -> ! {
    __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string())
}

fn bigint_add_limited(lhs: &BigInt, rhs: &BigInt, limit: u64) -> Option<BigInt> {
    let lhs_bits = lhs.bits();
    let rhs_bits = rhs.bits();
    if lhs_bits > limit || rhs_bits > limit {
        return None;
    }
    if lhs.sign() == rhs.sign() && lhs_bits == limit && rhs_bits == limit {
        return None;
    }
    let result = lhs + rhs;
    if result.bits() > limit {
        None
    } else {
        Some(result)
    }
}

fn bigint_sub_limited(lhs: &BigInt, rhs: &BigInt, limit: u64) -> Option<BigInt> {
    let lhs_bits = lhs.bits();
    let rhs_bits = rhs.bits();
    if lhs_bits > limit || rhs_bits > limit {
        return None;
    }
    if lhs.sign() != rhs.sign() && lhs_bits == limit && rhs_bits == limit {
        return None;
    }
    let result = lhs - rhs;
    if result.bits() > limit {
        None
    } else {
        Some(result)
    }
}

fn bigint_mul_limited(lhs: &BigInt, rhs: &BigInt, limit: u64) -> Option<BigInt> {
    let lhs_bits = lhs.bits();
    let rhs_bits = rhs.bits();
    if lhs_bits > limit || rhs_bits > limit {
        return None;
    }
    if lhs.is_zero() || rhs.is_zero() {
        return Some(BigInt::zero());
    }
    let lower = lhs_bits + rhs_bits - 1;
    if lower > limit {
        return None;
    }
    let upper = lhs_bits + rhs_bits;
    if upper <= limit {
        return Some(lhs * rhs);
    }
    let result = lhs * rhs;
    if result.bits() > limit {
        None
    } else {
        Some(result)
    }
}

fn bigint_not_limited(value: &BigInt, limit: u64) -> Option<BigInt> {
    let bits = value.bits();
    if bits > limit {
        return None;
    }
    if bits < limit || value.sign() == BigIntSign::Minus {
        return Some(!value);
    }
    let result = !value;
    if result.bits() > limit {
        None
    } else {
        Some(result)
    }
}

fn bigint_checked(value: Option<BigInt>) -> BigInt {
    match value {
        Some(value) => value,
        None => bigint_throw_too_large(),
    }
}

#[must_use]
pub fn f64_to_bigint(value: f64) -> Option<BigInt> {
    if value.is_nan() || value.is_infinite() || value.fract() != 0.0 {
        return None;
    }
    BigInt::from_f64(value)
}

fn bigint_number_to_bigint(value: f64) -> BigInt {
    f64_to_bigint(value).unwrap_or_else(|| {
        __ts_aot_throw(format!(
            "RangeError: The number {} cannot be converted to a BigInt because it is not an integer",
            decimal_to_string(value)
        ))
    })
}

#[must_use]
pub fn __ts_aot_bigint_from_number(value: f64) -> BigIntHandle {
    BigIntHandle::from_bigint(bigint_number_to_bigint(value))
}

fn bigint_pow_exponent_is_odd(exponent: &BigInt) -> bool {
    !(exponent & BigInt::from(1)).is_zero()
}

#[must_use]
pub fn __ts_aot_bigint_pow(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    if rhs.value().sign() == BigIntSign::Minus {
        __ts_aot_throw("RangeError: Exponent must be positive".to_string())
    }
    if rhs.value().is_zero() {
        return BigIntHandle::from_bigint(BigInt::from(1));
    }
    let base = lhs.value();
    if base.is_zero() {
        return BigIntHandle::from_bigint(BigInt::zero());
    }
    if *base == BigInt::from(1) {
        return BigIntHandle::from_bigint(BigInt::from(1));
    }
    if *base == BigInt::from(-1) {
        let result = if bigint_pow_exponent_is_odd(rhs.value()) {
            BigInt::from(-1)
        } else {
            BigInt::from(1)
        };
        return BigIntHandle::from_bigint(result);
    }
    let Some(exponent) = rhs.value().to_u64() else {
        __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string())
    };
    let Some(value) = bigint_pow_limited(base, exponent, BIGINT_MAX_BITS) else {
        __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string())
    };
    BigIntHandle::from_bigint(value)
}

fn bigint_pow_limited(base: &BigInt, exponent: u64, limit: u64) -> Option<BigInt> {
    let bits = base.bits();
    let lower = u128::from(bits - 1) * u128::from(exponent) + 1;
    if lower > u128::from(limit) {
        return None;
    }
    let upper = u128::from(bits) * u128::from(exponent) + 1;
    if upper <= u128::from(limit) {
        return Some(base.pow(u32::try_from(exponent).ok()?));
    }
    let exponent_f64 = u32::try_from(exponent).map(f64::from).ok()?;
    let limit_f64 = u32::try_from(limit).map(f64::from).ok()?;
    let estimate = bigint_log2_estimate(base) * exponent_f64;
    if estimate > limit_f64 + 1e-3 {
        None
    } else if estimate < limit_f64 - 1e-3 {
        Some(base.pow(u32::try_from(exponent).ok()?))
    } else {
        bigint_pow_capped(base, exponent, limit)
    }
}

fn bigint_log2_estimate(base: &BigInt) -> f64 {
    let magnitude = base.magnitude();
    let bits = magnitude.bits();
    if bits <= 53 {
        return magnitude.to_f64().unwrap_or(1.0).log2();
    }
    let shift = bits - 53;
    let top = (magnitude >> usize::try_from(shift).unwrap_or(usize::MAX))
        .to_u64()
        .unwrap_or(1);
    let high = u32::try_from(top >> 32).unwrap_or(0);
    let low = u32::try_from(top & 0xFFFF_FFFF).unwrap_or(0);
    let top_f64 = f64::from(high) * 4_294_967_296.0 + f64::from(low);
    let shift_f64 = u32::try_from(shift).map_or(f64::INFINITY, f64::from);
    top_f64.log2() + shift_f64
}

fn bigint_mul_capped(lhs: &BigInt, rhs: &BigInt, limit: u64) -> Option<BigInt> {
    let bound = lhs.bits().saturating_add(rhs.bits());
    if bound > limit.saturating_add(1) {
        return None;
    }
    let product = lhs * rhs;
    if product.bits() > limit {
        None
    } else {
        Some(product)
    }
}

fn bigint_pow_capped(base: &BigInt, mut exponent: u64, limit: u64) -> Option<BigInt> {
    let mut result = BigInt::from(1);
    let mut factor = base.clone();
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = bigint_mul_capped(&result, &factor, limit)?;
        }
        exponent >>= 1;
        if exponent > 0 {
            factor = bigint_mul_capped(&factor, &factor, limit)?;
        }
    }
    Some(result)
}

#[must_use]
pub fn __ts_aot_bigint_not(value: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(bigint_checked(bigint_not_limited(
        value.value(),
        BIGINT_MAX_BITS,
    )))
}

#[must_use]
pub fn __ts_aot_bigint_lt(lhs: &BigIntHandle, rhs: &BigIntHandle) -> bool {
    lhs.value() < rhs.value()
}

#[must_use]
pub fn __ts_aot_bigint_le(lhs: &BigIntHandle, rhs: &BigIntHandle) -> bool {
    lhs.value() <= rhs.value()
}

#[must_use]
pub fn __ts_aot_bigint_gt(lhs: &BigIntHandle, rhs: &BigIntHandle) -> bool {
    lhs.value() > rhs.value()
}

#[must_use]
pub fn __ts_aot_bigint_ge(lhs: &BigIntHandle, rhs: &BigIntHandle) -> bool {
    lhs.value() >= rhs.value()
}

#[must_use]
pub fn __ts_aot_bigint_eq(lhs: &BigIntHandle, rhs: &BigIntHandle) -> bool {
    lhs.value() == rhs.value()
}

#[must_use]
pub fn __ts_aot_bigint_neq(lhs: &BigIntHandle, rhs: &BigIntHandle) -> bool {
    lhs.value() != rhs.value()
}

#[must_use]
pub fn __ts_aot_bigint_and(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(lhs.value() & rhs.value())
}

#[must_use]
pub fn __ts_aot_bigint_or(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(lhs.value() | rhs.value())
}

#[must_use]
pub fn __ts_aot_bigint_xor(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    BigIntHandle::from_bigint(lhs.value() ^ rhs.value())
}

#[derive(Clone, Copy)]
enum ShiftDir {
    Left,
    Right,
}

impl ShiftDir {
    fn reversed(self) -> Self {
        match self {
            ShiftDir::Left => ShiftDir::Right,
            ShiftDir::Right => ShiftDir::Left,
        }
    }
}

fn bigint_shift_by(lhs: &BigInt, dir: ShiftDir, count: u64) -> BigInt {
    match dir {
        ShiftDir::Left => {
            if lhs.is_zero() {
                return BigInt::zero();
            }
            if u128::from(lhs.bits()) + u128::from(count) > u128::from(BIGINT_MAX_BITS) {
                __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string())
            }
            lhs << count
        }
        ShiftDir::Right => {
            if count >= lhs.bits() {
                return if lhs.sign() == BigIntSign::Minus {
                    BigInt::from(-1)
                } else {
                    BigInt::zero()
                };
            }
            lhs >> count
        }
    }
}

fn bigint_shift_huge(lhs: &BigInt, dir: ShiftDir) -> BigInt {
    if lhs.is_zero() {
        return BigInt::zero();
    }
    match dir {
        ShiftDir::Left => __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string()),
        ShiftDir::Right => {
            if lhs.sign() == BigIntSign::Minus {
                BigInt::from(-1)
            } else {
                BigInt::zero()
            }
        }
    }
}

fn bigint_shift(lhs: &BigInt, rhs: &BigInt, original: ShiftDir) -> BigInt {
    let Some(count) = rhs.to_i64() else {
        let dir = if rhs.sign() == BigIntSign::Minus {
            original.reversed()
        } else {
            original
        };
        return bigint_shift_huge(lhs, dir);
    };
    if count < 0 {
        bigint_shift_by(lhs, original.reversed(), count.unsigned_abs())
    } else {
        bigint_shift_by(lhs, original, count.cast_unsigned())
    }
}

fn bigint_apply_shift(lhs: &BigIntHandle, rhs: &BigIntHandle, original: ShiftDir) -> BigIntHandle {
    BigIntHandle::from_bigint(bigint_shift(lhs.value(), rhs.value(), original))
}

#[must_use]
pub fn __ts_aot_bigint_shl(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    bigint_apply_shift(lhs, rhs, ShiftDir::Left)
}

#[must_use]
pub fn __ts_aot_bigint_shr(lhs: &BigIntHandle, rhs: &BigIntHandle) -> BigIntHandle {
    bigint_apply_shift(lhs, rhs, ShiftDir::Right)
}

#[must_use]
pub fn __ts_aot_bigint_to_string(value: &BigIntHandle, radix: Option<i32>) -> String {
    let radix = bigint_validated_radix(radix);
    value.value().to_str_radix(radix)
}

fn bigint_validated_radix(radix: Option<i32>) -> u32 {
    let radix = radix.unwrap_or(10);
    if !(2..=36).contains(&radix) {
        __ts_aot_throw("RangeError: toString() radix argument must be between 2 and 36".to_owned());
    }
    radix.cast_unsigned()
}

#[must_use]
pub fn __ts_aot_bigint_to_number(value: &BigIntHandle) -> f64 {
    value.to_f64()
}

const BIGINT_MAX_INDEX: f64 = 9_007_199_254_740_991.0;

fn bigint_bit_count(bits: f64) -> u64 {
    if bits.is_nan() {
        return 0;
    }
    let index = bits.trunc();
    if !index.is_finite() || index < 0.0 || index > BIGINT_MAX_INDEX {
        __ts_aot_throw(
            "RangeError: Invalid value: not (convertible to) a safe integer".to_string(),
        );
    }
    index.to_u64().unwrap_or(0)
}

fn bigint_pow_two(bits: u64) -> BigInt {
    if bits > BIGINT_MAX_BITS {
        __ts_aot_throw("RangeError: Maximum BigInt size exceeded".to_string());
    }
    BigInt::from(1) << u32::try_from(bits).unwrap_or(u32::MAX)
}

fn bigint_mod_floor(lhs: &BigInt, rhs: &BigInt) -> BigInt {
    let rem = lhs % rhs;
    if rem.sign() == BigIntSign::Minus {
        rem + rhs
    } else {
        rem
    }
}

fn bigint_as_uint_n(bits: u64, value: &BigInt) -> BigInt {
    if bits == 0 {
        return BigInt::zero();
    }
    if value.sign() != BigIntSign::Minus && value.bits() <= bits {
        return value.clone();
    }
    let modulus = bigint_pow_two(bits);
    bigint_mod_floor(value, &modulus)
}

fn bigint_as_int_n(bits: u64, value: &BigInt) -> BigInt {
    if bits == 0 {
        return BigInt::zero();
    }
    if value.bits() < bits {
        return value.clone();
    }
    let modulus = bigint_pow_two(bits);
    let modulo = bigint_mod_floor(value, &modulus);
    let half = bigint_pow_two(bits - 1);
    if modulo >= half {
        modulo - modulus
    } else {
        modulo
    }
}

#[must_use]
pub fn __ts_aot_bigint_as_int_n(bits: f64, value: &BigIntHandle) -> BigIntHandle {
    let bits = bigint_bit_count(bits);
    BigIntHandle::from_bigint(bigint_as_int_n(bits, value.value()))
}

#[must_use]
pub fn __ts_aot_bigint_as_uint_n(bits: f64, value: &BigIntHandle) -> BigIntHandle {
    let bits = bigint_bit_count(bits);
    BigIntHandle::from_bigint(bigint_as_uint_n(bits, value.value()))
}

pub fn __ts_aot_bigint_invalid_bits(kind: f64, value: f64) -> ! {
    let code = if kind.is_nan() {
        -1
    } else {
        kind.trunc().to_i64().unwrap_or(-2)
    };
    let message = match code {
        0 => "TypeError: Cannot convert a BigInt value to a number".to_owned(),
        1 => format!(
            "TypeError: Cannot convert {} to a BigInt",
            decimal_to_string(value)
        ),
        2 => "TypeError: Cannot convert undefined to a BigInt".to_owned(),
        3 => "TypeError: Cannot convert null to a BigInt".to_owned(),
        _ => "TypeError: Cannot convert a value to a BigInt".to_owned(),
    };
    __ts_aot_throw(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pow_limit_uses_the_lower_bound_for_acceptance() {
        assert_eq!(
            bigint_pow_limited(&BigInt::from(2), 40, 64),
            Some(BigInt::from(1) << 40u32)
        );
    }

    #[test]
    fn pow_limit_checks_exact_bits_when_bounds_straddle() {
        assert_eq!(
            bigint_pow_limited(&BigInt::from(3), 40, 64),
            Some(BigInt::from(3).pow(40u32))
        );
        assert_eq!(bigint_pow_limited(&BigInt::from(3), 40, 63), None);
        assert_eq!(
            bigint_pow_limited(&BigInt::from(10), 19, 64),
            Some(BigInt::from(10).pow(19u32))
        );
        assert_eq!(bigint_pow_limited(&BigInt::from(10), 19, 63), None);
    }

    #[test]
    fn pow_limit_rejects_results_above_the_limit() {
        assert_eq!(bigint_pow_limited(&BigInt::from(2), 65, 64), None);
        assert_eq!(
            bigint_pow_limited(&BigInt::from(2), 63, 64).map(|v| v.bits()),
            Some(64)
        );
    }

    fn panic_message(result: std::thread::Result<()>) -> String {
        let payload = result.expect_err("the over-limit operation must panic");
        payload
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default()
    }

    #[test]
    fn add_and_sub_limit_checks_the_boundary() {
        let max = (BigInt::from(1) << 8u32) - 1;
        assert_eq!(
            bigint_add_limited(&max, &BigInt::from(0), 8),
            Some(max.clone())
        );
        assert_eq!(bigint_add_limited(&max, &BigInt::from(1), 8), None);
        assert_eq!(
            bigint_add_limited(&(BigInt::from(1) << 7u32), &(BigInt::from(1) << 7u32), 8),
            None
        );
        assert_eq!(bigint_sub_limited(&max, &max, 8), Some(BigInt::zero()));
        assert_eq!(bigint_sub_limited(&max, &BigInt::from(-1), 8), None);
        assert_eq!(
            bigint_sub_limited(&(BigInt::from(1) << 7u32), &(BigInt::from(1) << 6u32), 8),
            Some(BigInt::from(1) << 6u32)
        );
    }

    #[test]
    fn mul_limit_checks_both_bounds() {
        assert_eq!(
            bigint_mul_limited(&BigInt::from(8), &BigInt::from(16), 8),
            Some(BigInt::from(128))
        );
        assert_eq!(
            bigint_mul_limited(&BigInt::from(16), &BigInt::from(16), 9),
            Some(BigInt::from(256))
        );
        assert_eq!(
            bigint_mul_limited(&BigInt::from(16), &BigInt::from(16), 8),
            None
        );
        assert_eq!(
            bigint_mul_limited(&BigInt::from(16), &BigInt::from(32), 9),
            None
        );
        assert_eq!(
            bigint_mul_limited(&BigInt::from(0), &(BigInt::from(1) << 100u32), 8),
            None
        );
    }

    #[test]
    fn not_limit_grows_by_at_most_one_bit() {
        assert_eq!(
            bigint_not_limited(&BigInt::from(127), 8),
            Some(BigInt::from(-128))
        );
        assert_eq!(bigint_not_limited(&BigInt::from(255), 8), None);
        assert_eq!(
            bigint_not_limited(&BigInt::from(-128), 8),
            Some(BigInt::from(127))
        );
        assert_eq!(bigint_not_limited(&BigInt::from(-256), 8), None);
    }

    #[test]
    fn parse_limit_accepts_the_boundary_and_rejects_above_it() {
        assert_eq!(
            parse_string_integer_literal_limited("18446744073709551615", 64).unwrap(),
            (BigInt::from(1) << 64u32) - 1
        );
        let message = panic_message(std::panic::catch_unwind(|| {
            let _ = parse_string_integer_literal_limited("18446744073709551616", 64);
        }));
        assert_eq!(message, "RangeError: Maximum BigInt size exceeded");
        let hex_max = format!("0x{}", "f".repeat(16));
        assert_eq!(
            parse_string_integer_literal_limited(&hex_max, 64).unwrap(),
            (BigInt::from(1) << 64u32) - 1
        );
        let hex_over = format!("0x1{}", "0".repeat(16));
        let message = panic_message(std::panic::catch_unwind(|| {
            let _ = parse_string_integer_literal_limited(&hex_over, 64);
        }));
        assert_eq!(message, "RangeError: Maximum BigInt size exceeded");
        let padded = format!("0x{}1", "0".repeat(100));
        assert_eq!(
            parse_string_integer_literal_limited(&padded, 64).unwrap(),
            BigInt::from(1)
        );
    }

    #[test]
    fn parse_limit_rejects_a_huge_string_before_allocating_it() {
        let huge = "1".repeat(1000);
        let message = panic_message(std::panic::catch_unwind(|| {
            let _ = parse_string_integer_literal_limited(&huge, 64);
        }));
        assert_eq!(message, "RangeError: Maximum BigInt size exceeded");
        let invalid = format!("{}x", "1".repeat(1000));
        assert!(
            parse_string_integer_literal_limited(&invalid, 64).is_err(),
            "a huge non-digit string must stay a syntax error instead of a size error"
        );
    }
}
