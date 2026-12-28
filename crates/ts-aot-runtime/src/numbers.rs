use std::cmp::Ordering;

use num_bigint::BigUint;
use num_traits::{One, ToPrimitive, Zero};
use ryu_js::Buffer;

use crate::arena::Ctx;
use crate::host::__ts_aot_throw;
use crate::string::JsString;

const MAX_RADIX_FRACTION_DIGITS: usize = 1100;

fn js_string(text: &str) -> JsString {
    JsString::from(text)
}

fn is_zero(value: f64) -> bool {
    value.to_bits().trailing_zeros() >= 63
}

fn same_float(left: f64, right: f64) -> bool {
    left.to_bits() == right.to_bits()
}

fn special(value: f64) -> Option<&'static str> {
    if value.is_nan() {
        Some("NaN")
    } else if value.is_infinite() {
        Some(if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
    } else {
        None
    }
}

fn pow_small(base: u32, exponent: i32) -> BigUint {
    let mut out = BigUint::one();
    let mut factor = BigUint::from(base);
    let mut remaining = u32::try_from(exponent.max(0)).unwrap_or(0);
    while remaining > 0 {
        if remaining & 1 == 1 {
            out *= &factor;
        }
        remaining >>= 1;
        if remaining > 0 {
            factor = &factor * &factor;
        }
    }
    out
}

fn compare_pow10(mantissa: &BigUint, exponent: i32, power: i32) -> Ordering {
    let shift_two = -exponent.min(power).min(0);
    let shift_five = -power.min(0);
    let mut left = mantissa.clone() * pow_small(2, exponent + shift_two);
    left *= pow_small(5, shift_five);
    let right = pow_small(2, power + shift_two) * pow_small(5, power + shift_five);
    left.cmp(&right)
}

fn decimal_exponent(mantissa: &BigUint, exponent: i32) -> i32 {
    let estimate =
        mantissa.to_f64().unwrap_or(1.0).log10() + f64::from(exponent) * std::f64::consts::LOG10_2;
    let mut candidate = estimate.floor().clamp(-350.0, 350.0).to_i32().unwrap_or(0);
    while compare_pow10(mantissa, exponent, candidate) == Ordering::Less {
        candidate -= 1;
    }
    while compare_pow10(mantissa, exponent, candidate + 1) != Ordering::Less {
        candidate += 1;
    }
    candidate
}

fn power_scaled(mantissa: &BigUint, exponent: i32, decimal_shift: i32) -> (BigUint, BigUint) {
    let mut numerator = mantissa.clone();
    let mut denominator = BigUint::one();
    if exponent >= 0 {
        numerator *= pow_small(2, exponent);
    } else {
        denominator *= pow_small(2, -exponent);
    }
    if decimal_shift >= 0 {
        numerator *= pow_small(10, decimal_shift);
    } else {
        denominator *= pow_small(10, -decimal_shift);
    }
    (numerator, denominator)
}

fn rounded_quotient(numerator: &BigUint, denominator: &BigUint, ties_to_even: bool) -> BigUint {
    let quotient = numerator / denominator;
    let remainder = numerator % denominator;
    let doubled = remainder << 1u32;
    let round_up = match doubled.cmp(denominator) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => !ties_to_even || quotient.bit(0),
    };
    if round_up { quotient + 1u32 } else { quotient }
}

fn significant_digits(
    mantissa: &BigUint,
    exponent: i32,
    decimal_exponent: i32,
    digits: usize,
    ties_to_even: bool,
) -> (String, i32) {
    let width = i32::try_from(digits).unwrap_or(1);
    let (numerator, denominator) = power_scaled(mantissa, exponent, width - 1 - decimal_exponent);
    let mut scaled = rounded_quotient(&numerator, &denominator, ties_to_even);
    let mut decimal_exponent = decimal_exponent;
    if scaled >= pow_small(10, width) {
        scaled /= 10u32;
        decimal_exponent += 1;
    }
    (integer_digits(&scaled, 10), decimal_exponent)
}

fn radix_digit(digit: &BigUint) -> char {
    let value: u32 = digit.try_into().unwrap_or(0);
    char::from_digit(value, 36).unwrap_or('0')
}

fn integer_digits(value: &BigUint, radix: u32) -> String {
    if value.is_zero() {
        return "0".to_owned();
    }
    let radix = BigUint::from(radix);
    let mut out = Vec::new();
    let mut current = value.clone();
    while !current.is_zero() {
        let digit = &current % &radix;
        current /= &radix;
        out.push(radix_digit(&digit));
    }
    out.reverse();
    out.into_iter().collect()
}

fn decompose(value: f64) -> (BigUint, i32) {
    let bits = value.to_bits();
    let raw_exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & 0x000f_ffff_ffff_ffff;
    if raw_exponent == 0 {
        (BigUint::from(fraction), -1074)
    } else {
        (BigUint::from(fraction | (1 << 52)), raw_exponent - 1075)
    }
}

fn at_least_pow_two(numerator: &BigUint, denominator: &BigUint, exponent: i32) -> bool {
    if exponent >= 0 {
        numerator >= &(denominator * pow_small(2, exponent))
    } else {
        &(numerator * pow_small(2, -exponent)) >= denominator
    }
}

fn binary_exponent(numerator: &BigUint, denominator: &BigUint) -> i32 {
    let mut exponent = i32::try_from(numerator.bits()).unwrap_or(0)
        - i32::try_from(denominator.bits()).unwrap_or(0);
    while !at_least_pow_two(numerator, denominator, exponent) {
        exponent -= 1;
    }
    while at_least_pow_two(numerator, denominator, exponent + 1) {
        exponent += 1;
    }
    exponent
}

fn rational_to_f64(numerator: &BigUint, denominator: &BigUint) -> f64 {
    if numerator.is_zero() {
        return 0.0;
    }
    let exponent = binary_exponent(numerator, denominator);
    let value_unit = (exponent - 52).max(-1074);
    let (scaled_numerator, scaled_denominator) = if value_unit >= 0 {
        (numerator.clone(), denominator * pow_small(2, value_unit))
    } else {
        (numerator * pow_small(2, -value_unit), denominator.clone())
    };
    let whole = pow_small(2, 52);
    let mut value_unit = value_unit;
    let mut mantissa = rounded_quotient(&scaled_numerator, &scaled_denominator, true);
    if mantissa == pow_small(2, 53) {
        mantissa.clone_from(&whole);
        value_unit += 1;
    }
    if mantissa < whole {
        return f64::from_bits(mantissa.to_u64().unwrap_or(0));
    }
    let final_exponent = value_unit + 52;
    if final_exponent > 1023 {
        return f64::INFINITY;
    }
    let fraction = (&mantissa - &whole).to_u64().unwrap_or(0);
    let biased = u64::try_from(final_exponent + 1023).unwrap_or(0) & 0x7ff;
    f64::from_bits((biased << 52) | fraction)
}

fn increment_digits(digits: &[char], radix: u32) -> Option<Vec<char>> {
    let mut out = digits.to_vec();
    let mut index = out.len();
    while index > 0 {
        index -= 1;
        let value = out[index].to_digit(36).unwrap_or(0) + 1;
        if value < radix {
            out[index] = char::from_digit(value, 36).unwrap_or('0');
            return Some(out);
        }
        out[index] = '0';
    }
    None
}

fn fraction_rounds_up(
    mantissa: &BigUint,
    exponent: i32,
    integer: &BigUint,
    fraction: &BigUint,
    denominator: &BigUint,
) -> bool {
    let mut left = mantissa.clone() * 2u32 * denominator;
    let mut right = integer * denominator * 2u32 + fraction * 2u32 + 1u32;
    if exponent >= 0 {
        left *= pow_small(2, exponent);
    } else {
        right *= pow_small(2, -exponent);
    }
    left >= right
}

fn prefix_round_trips(magnitude: f64, integer: &BigUint, digits: &[char], radix: u32) -> bool {
    let radix_big = BigUint::from(radix);
    let mut denominator = BigUint::one();
    let mut fraction = BigUint::zero();
    for digit in digits {
        denominator *= &radix_big;
        fraction *= &radix_big;
        fraction += BigUint::from(digit.to_digit(36).unwrap_or(0));
    }
    let numerator = integer * &denominator + &fraction;
    if same_float(rational_to_f64(&numerator, &denominator), magnitude) {
        return true;
    }
    increment_digits(digits, radix).is_some()
        && same_float(
            rational_to_f64(&(&numerator + 1u32), &denominator),
            magnitude,
        )
}

fn shortest_fraction(magnitude: f64, integer: &BigUint, exact: &[char], radix: u32) -> Vec<char> {
    let (mantissa, exponent) = decompose(magnitude);
    let radix_big = BigUint::from(radix);
    let leading = exact.iter().take_while(|digit| **digit == '0').count();
    let start = leading.max(1).min(exact.len().max(1));
    let mut denominator = BigUint::one();
    let mut fraction = BigUint::zero();
    for digit in &exact[..start] {
        denominator *= &radix_big;
        fraction *= &radix_big;
        fraction += BigUint::from(digit.to_digit(36).unwrap_or(0));
    }
    let mut numerator = integer * &denominator + &fraction;
    for keep in start..=exact.len() {
        if keep > start {
            denominator *= &radix_big;
            fraction *= &radix_big;
            fraction += BigUint::from(exact[keep - 1].to_digit(36).unwrap_or(0));
            numerator = integer * &denominator + &fraction;
        }
        let digits = &exact[..keep];
        let truncated_matches = same_float(rational_to_f64(&numerator, &denominator), magnitude);
        let rounded_digits = increment_digits(digits, radix);
        let rounded_matches = rounded_digits.is_some()
            && same_float(
                rational_to_f64(&(&numerator + 1u32), &denominator),
                magnitude,
            );
        if truncated_matches || rounded_matches {
            let prefer_rounded = rounded_matches
                && (!truncated_matches
                    || fraction_rounds_up(&mantissa, exponent, integer, &fraction, &denominator));
            if prefer_rounded && let Some(rounded) = rounded_digits {
                return rounded;
            }
            if truncated_matches {
                return digits.to_vec();
            }
        }
    }
    exact.to_vec()
}

fn radix_to_string(value: f64, radix: u32) -> String {
    let negative = value < 0.0;
    let magnitude = value.abs();
    let (mantissa, exponent) = decompose(magnitude);
    let (numerator, denominator) = if exponent >= 0 {
        (
            mantissa << u32::try_from(exponent).unwrap_or(0),
            BigUint::one(),
        )
    } else {
        (
            mantissa,
            BigUint::one() << u32::try_from(-exponent).unwrap_or(0),
        )
    };
    let integer = &numerator / &denominator;
    let mut remainder = &numerator % &denominator;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    out.push_str(&integer_digits(&integer, radix));
    if !remainder.is_zero() {
        let mut exact = Vec::new();
        while !remainder.is_zero() && exact.len() < MAX_RADIX_FRACTION_DIGITS {
            remainder *= radix;
            let digit = &remainder / &denominator;
            remainder %= &denominator;
            exact.push(radix_digit(&digit));
            let start = exact
                .iter()
                .take_while(|digit| **digit == '0')
                .count()
                .max(1);
            if exact.len() >= start && prefix_round_trips(magnitude, &integer, &exact, radix) {
                break;
            }
        }
        let shortest = shortest_fraction(magnitude, &integer, &exact, radix);
        if !shortest.is_empty() {
            out.push('.');
            out.extend(shortest);
        }
    }
    out
}

fn signed(text: &str, negative: bool) -> String {
    if negative {
        format!("-{text}")
    } else {
        text.to_owned()
    }
}

pub(crate) fn decimal_to_string(value: f64) -> String {
    if is_zero(value) {
        return "0".to_owned();
    }
    let mut buffer = Buffer::new();
    buffer.format(value).to_owned()
}

fn shortest_parts(value: f64) -> (String, i32) {
    if is_zero(value) {
        return ("0".to_owned(), 0);
    }
    let mut buffer = Buffer::new();
    let printed = buffer.format(value);
    let (mantissa, exponent) = match printed.split_once('e') {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().unwrap_or(0)),
        None => (printed, 0),
    };
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits = String::with_capacity(integer.len() + fraction.len());
    digits.push_str(integer);
    digits.push_str(fraction);
    let mut decimal = i32::try_from(integer.len()).unwrap_or(0) + exponent;
    let leading = digits.chars().take_while(|digit| *digit == '0').count();
    digits.drain(..leading);
    decimal -= i32::try_from(leading).unwrap_or(0);
    let trailing = digits
        .chars()
        .rev()
        .take_while(|digit| *digit == '0')
        .count();
    digits.truncate(digits.len() - trailing);
    (digits, decimal - 1)
}

#[must_use]
pub fn __ts_aot_number_to_string(_ctx: &Ctx<'_>, value: f64, radix: Option<i32>) -> JsString {
    let radix = match radix {
        None => 10,
        Some(radix) => {
            if !(2..=36).contains(&radix) {
                __ts_aot_throw(
                    "RangeError: toString() radix argument must be between 2 and 36".to_owned(),
                );
            }
            radix
        }
    };
    if radix == 10 {
        return js_string(&decimal_to_string(value));
    }
    if let Some(text) = special(value) {
        return js_string(text);
    }
    let text = radix_to_string(value, radix.unsigned_abs());
    js_string(&text)
}

#[must_use]
pub fn __ts_aot_number_to_fixed(_ctx: &Ctx<'_>, value: f64, digits: Option<i32>) -> JsString {
    let digits = match digits {
        None => 0,
        Some(digits) => {
            if !(0..=100).contains(&digits) {
                __ts_aot_throw(
                    "RangeError: toFixed() digits argument must be between 0 and 100".to_owned(),
                );
            }
            digits
        }
    };
    let digits = u8::try_from(digits).unwrap_or(0);
    let mut buffer = Buffer::new();
    let text = buffer.format_to_fixed(value, digits);
    js_string(text)
}

#[must_use]
pub fn __ts_aot_number_to_exponential(_ctx: &Ctx<'_>, value: f64, digits: Option<i32>) -> JsString {
    if let Some(text) = special(value) {
        return js_string(text);
    }
    let negative = value < 0.0;
    let magnitude = value.abs();
    let fraction = match digits {
        None => return js_string(&exponential_shortest(magnitude, negative)),
        Some(digits) => {
            if !(0..=100).contains(&digits) {
                __ts_aot_throw(
                    "RangeError: toExponential() argument must be between 0 and 100".to_owned(),
                );
            }
            usize::try_from(digits).unwrap_or(0)
        }
    };
    let (digits, exponent) = if is_zero(value) {
        ("0".repeat(fraction + 1), 0)
    } else {
        let (mantissa, binary_exponent) = decompose(magnitude);
        significant_digits(
            &mantissa,
            binary_exponent,
            decimal_exponent(&mantissa, binary_exponent),
            fraction + 1,
            false,
        )
    };
    let mantissa = if fraction == 0 {
        digits
    } else {
        format!("{}.{}", &digits[..1], &digits[1..])
    };
    let out = format!(
        "{mantissa}e{}{}",
        if exponent < 0 { '-' } else { '+' },
        exponent.unsigned_abs()
    );
    js_string(&signed(&out, negative))
}

fn exponential_shortest(magnitude: f64, negative: bool) -> String {
    let (digits, exponent) = shortest_parts(magnitude);
    let mantissa = if digits.len() > 1 {
        format!("{}.{}", &digits[..1], &digits[1..])
    } else {
        digits
    };
    let out = format!(
        "{mantissa}e{}{}",
        if exponent < 0 { '-' } else { '+' },
        exponent.unsigned_abs()
    );
    signed(&out, negative)
}

#[must_use]
pub fn __ts_aot_number_to_precision(
    _ctx: &Ctx<'_>,
    value: f64,
    precision: Option<i32>,
) -> JsString {
    if let Some(text) = special(value) {
        return js_string(text);
    }
    let precision = match precision {
        None => return js_string(&decimal_to_string(value)),
        Some(precision) => {
            if !(1..=100).contains(&precision) {
                __ts_aot_throw(
                    "RangeError: toPrecision() argument must be between 1 and 100".to_owned(),
                );
            }
            precision
        }
    };
    let keep = usize::try_from(precision).unwrap_or(1);
    if is_zero(value) {
        let text = if keep == 1 {
            "0".to_owned()
        } else {
            format!("0.{}", "0".repeat(keep - 1))
        };
        return js_string(&text);
    }
    let magnitude = value.abs();
    let (binary_mantissa, binary_exponent) = decompose(magnitude);
    let (digits, exponent) = significant_digits(
        &binary_mantissa,
        binary_exponent,
        decimal_exponent(&binary_mantissa, binary_exponent),
        keep,
        false,
    );
    let out = if exponent < -6 || exponent >= precision {
        let mantissa = if keep == 1 {
            digits.clone()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        format!(
            "{mantissa}e{}{}",
            if exponent < 0 { '-' } else { '+' },
            exponent.unsigned_abs()
        )
    } else if exponent == precision - 1 {
        digits.clone()
    } else if exponent >= 0 {
        let split = usize::try_from(exponent + 1).unwrap_or(digits.len());
        format!("{}.{}", &digits[..split], &digits[split..])
    } else {
        format!(
            "0.{}{}",
            "0".repeat(usize::try_from(-exponent - 1).unwrap_or(0)),
            digits
        )
    };
    js_string(&signed(&out, value < 0.0))
}
