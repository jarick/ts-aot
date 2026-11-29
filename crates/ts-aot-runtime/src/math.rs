use num_traits::ToPrimitive;

#[must_use]
pub fn __ts_aot_math_abs(x: f64) -> f64 {
    x.abs()
}

#[must_use]
pub fn __ts_aot_math_floor(x: f64) -> f64 {
    f64::floor(x)
}

#[must_use]
pub fn __ts_aot_math_ceil(x: f64) -> f64 {
    f64::ceil(x)
}

#[must_use]
pub fn __ts_aot_math_round(x: f64) -> f64 {
    if x.abs() >= 2.0_f64.powi(52) {
        return x;
    }
    if (-0.5..0.5).contains(&x) {
        if x.is_sign_negative() { -0.0 } else { 0.0 }
    } else {
        f64::floor(x + 0.5)
    }
}

#[must_use]
pub fn __ts_aot_math_trunc(x: f64) -> f64 {
    f64::trunc(x)
}

#[must_use]
pub fn __ts_aot_math_sign(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if is_f64_zero(x) {
        if x.is_sign_negative() { -0.0 } else { 0.0 }
    } else if x.is_sign_negative() {
        -1.0
    } else {
        1.0
    }
}

#[must_use]
pub fn __ts_aot_math_sqrt(x: f64) -> f64 {
    f64::sqrt(x)
}

#[must_use]
pub fn __ts_aot_math_cbrt(x: f64) -> f64 {
    f64::cbrt(x)
}

#[must_use]
pub fn __ts_aot_math_pow(base: f64, exponent: f64) -> f64 {
    if exponent == 0.0 {
        return 1.0;
    }
    if exponent.is_infinite() && base.abs().to_bits() == 1.0_f64.to_bits() {
        return f64::NAN;
    }
    f64::powf(base, exponent)
}

#[must_use]
pub fn __ts_aot_math_log(x: f64) -> f64 {
    x.ln()
}

#[must_use]
pub fn __ts_aot_math_log1p(x: f64) -> f64 {
    f64::ln_1p(x)
}

#[must_use]
pub fn __ts_aot_math_log2(x: f64) -> f64 {
    f64::log2(x)
}

#[must_use]
pub fn __ts_aot_math_log10(x: f64) -> f64 {
    f64::log10(x)
}

#[must_use]
pub fn __ts_aot_math_exp(x: f64) -> f64 {
    x.exp()
}

#[must_use]
pub fn __ts_aot_math_expm1(x: f64) -> f64 {
    f64::exp_m1(x)
}

#[must_use]
pub fn __ts_aot_math_sin(x: f64) -> f64 {
    x.sin()
}

#[must_use]
pub fn __ts_aot_math_cos(x: f64) -> f64 {
    x.cos()
}

#[must_use]
pub fn __ts_aot_math_tan(x: f64) -> f64 {
    x.tan()
}

#[must_use]
pub fn __ts_aot_math_asin(x: f64) -> f64 {
    x.asin()
}

#[must_use]
pub fn __ts_aot_math_acos(x: f64) -> f64 {
    x.acos()
}

#[must_use]
pub fn __ts_aot_math_atan(x: f64) -> f64 {
    x.atan()
}

#[must_use]
pub fn __ts_aot_math_atan2(y: f64, x: f64) -> f64 {
    f64::atan2(y, x)
}

#[must_use]
pub fn __ts_aot_math_sinh(x: f64) -> f64 {
    x.sinh()
}

#[must_use]
pub fn __ts_aot_math_cosh(x: f64) -> f64 {
    x.cosh()
}

#[must_use]
pub fn __ts_aot_math_tanh(x: f64) -> f64 {
    x.tanh()
}

#[must_use]
pub fn __ts_aot_math_asinh(x: f64) -> f64 {
    x.asinh()
}

#[must_use]
pub fn __ts_aot_math_acosh(x: f64) -> f64 {
    x.acosh()
}

#[must_use]
pub fn __ts_aot_math_atanh(x: f64) -> f64 {
    x.atanh()
}

#[must_use]
pub fn __ts_aot_math_fround(x: f64) -> f64 {
    f64::from(x.to_f32().unwrap_or(f32::NAN))
}

#[must_use]
pub fn __ts_aot_math_imul(a: f64, b: f64) -> f64 {
    f64::from(js_to_int32(a).wrapping_mul(js_to_int32(b)))
}

#[must_use]
pub fn __ts_aot_math_clz32(x: f64) -> f64 {
    f64::from(js_to_uint32(x).leading_zeros())
}

#[must_use]
pub fn __ts_aot_math_hypot(args: &[f64]) -> f64 {
    if args.iter().any(|x| x.is_infinite()) {
        return f64::INFINITY;
    }
    let mut result = 0.0_f64;
    for &x in args {
        if x.is_nan() {
            return f64::NAN;
        }
        result = result.hypot(x);
    }
    result
}

#[must_use]
pub fn __ts_aot_math_max(args: &[f64]) -> f64 {
    let mut iter = args.iter();
    let Some(&first) = iter.next() else {
        return f64::NEG_INFINITY;
    };
    if first.is_nan() {
        return f64::NAN;
    }
    let mut result = first;
    for &x in iter {
        if x.is_nan() {
            return f64::NAN;
        }
        let prev_positive = !result.is_sign_negative();
        let x_positive = !x.is_sign_negative();
        result = result.max(x);
        if result == 0.0 && (prev_positive || x_positive) {
            result = 0.0;
        }
    }
    result
}

#[must_use]
pub fn __ts_aot_math_min(args: &[f64]) -> f64 {
    let mut iter = args.iter();
    let Some(&first) = iter.next() else {
        return f64::INFINITY;
    };
    if first.is_nan() {
        return f64::NAN;
    }
    let mut result = first;
    for &x in iter {
        if x.is_nan() {
            return f64::NAN;
        }
        let prev_negative = result.is_sign_negative();
        let x_negative = x.is_sign_negative();
        result = result.min(x);
        if result == 0.0 && (prev_negative || x_negative) {
            result = -0.0;
        }
    }
    result
}

#[must_use]
pub fn __ts_aot_math_random() -> f64 {
    fastrand::f64()
}

fn is_f64_zero(x: f64) -> bool {
    let bits = x.to_bits();
    bits == 0 || bits == 0x8000_0000_0000_0000
}

fn js_to_int32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    let wrapped = x.trunc().rem_euclid(4_294_967_296.0);
    let signed = if wrapped >= 2_147_483_648.0 {
        wrapped - 4_294_967_296.0
    } else {
        wrapped
    };
    signed.to_i32().unwrap_or(0)
}

fn js_to_uint32(x: f64) -> u32 {
    if !x.is_finite() {
        return 0;
    }
    x.trunc().rem_euclid(4_294_967_296.0).to_u32().unwrap_or(0)
}
