use num_traits::ToPrimitive;

use crate::arena::Ctx;
use crate::host::__ts_aot_throw;

pub use boa_string::JsString;

#[must_use]
pub fn __ts_aot_string_concat(_ctx: &Ctx<'_>, a: &JsString, b: &JsString) -> JsString {
    JsString::concat(a.as_str(), b.as_str())
}

#[must_use]
pub fn __ts_aot_string_equals(a: &JsString, b: &JsString) -> bool {
    a == b
}

#[must_use]
pub fn __ts_aot_string_index_of(haystack: &JsString, needle: &JsString, from_index: i64) -> i64 {
    if from_index < 0 {
        return __ts_aot_string_index_of(haystack, needle, 0);
    }
    let start = usize::try_from(from_index)
        .unwrap_or(usize::MAX)
        .min(haystack.len());
    if needle.is_empty() {
        return i64::try_from(start).unwrap_or(-1);
    }
    if start >= haystack.len() {
        return -1;
    }
    haystack
        .index_of(needle.as_str(), start)
        .map_or(-1, |i| i64::try_from(i).unwrap_or(-1))
}

#[must_use]
pub fn __ts_aot_string_char_at(_ctx: &Ctx<'_>, s: &JsString, idx: i64) -> JsString {
    if idx < 0 {
        return JsString::from("");
    }
    let Ok(i) = usize::try_from(idx) else {
        return JsString::from("");
    };
    match s.code_unit_at(i) {
        Some(code) => JsString::from(&[code][..]),
        None => JsString::from(""),
    }
}

#[must_use]
pub fn __ts_aot_string_char_at_optional(
    _ctx: &Ctx<'_>,
    s: &JsString,
    index: f64,
) -> Option<JsString> {
    if !index.is_finite()
        || index.fract() != 0.0
        || index < 0.0
        || index >= crate::array::MAX_ARRAY_INDEX_EXCLUSIVE
    {
        return None;
    }
    let i = index.to_usize()?;
    s.code_unit_at(i).map(|code| JsString::from(&[code][..]))
}

#[must_use]
pub fn __ts_aot_string_substring_utf16(
    _ctx: &Ctx<'_>,
    s: &JsString,
    start: i64,
    end: i64,
) -> JsString {
    let len = s.len();
    let clamp = |n: i64| -> usize { usize::try_from(n.max(0)).unwrap_or(len).min(len) };
    let lo = clamp(start);
    let hi = clamp(end);
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    s.slice(lo, hi)
}

#[must_use]
pub fn __ts_aot_string_slice_utf16(_ctx: &Ctx<'_>, s: &JsString, start: i64, end: i64) -> JsString {
    let len = i64::try_from(s.len()).unwrap_or(i64::MAX);
    let clamp = |n: i64| -> usize {
        let resolved = if n < 0 {
            len.saturating_add(n).max(0)
        } else {
            n.min(len)
        };
        usize::try_from(resolved).unwrap_or(0)
    };
    let lo = clamp(start);
    let hi = clamp(end);
    if lo < hi {
        s.slice(lo, hi)
    } else {
        JsString::from("")
    }
}

#[must_use]
pub fn __ts_aot_string_char_code_at(s: &JsString, idx: i64) -> f64 {
    if idx < 0 {
        return f64::NAN;
    }
    let Ok(i) = usize::try_from(idx) else {
        return f64::NAN;
    };
    s.code_unit_at(i).map_or(f64::NAN, f64::from)
}

#[must_use]
pub fn __ts_aot_string_code_point_at(s: &JsString, idx: i64) -> Option<f64> {
    if idx < 0 {
        return None;
    }
    let Ok(i) = usize::try_from(idx) else {
        return None;
    };
    let unit = s.code_unit_at(i)?;
    if (0xD800..=0xDBFF).contains(&unit)
        && let Some(low) = s.code_unit_at(i.saturating_add(1))
        && (0xDC00..=0xDFFF).contains(&low)
    {
        let high_offset = u32::from(unit) - 0xD800;
        let low_offset = u32::from(low) - 0xDC00;
        return Some(f64::from(0x10000 + (high_offset << 10) + low_offset));
    }
    Some(f64::from(unit))
}

#[must_use]
pub fn __ts_aot_string_from_char_code(_ctx: &Ctx<'_>, codes: &[i64]) -> JsString {
    let units: Vec<u16> = codes.iter().map(|&c| i64_to_char_code_u16(c)).collect();
    JsString::from(&units[..])
}

#[must_use]
pub fn __ts_aot_string_from_code_point(_ctx: &Ctx<'_>, points: &[i64]) -> JsString {
    let mut units: Vec<u16> = Vec::with_capacity(points.len());
    for &p in points {
        if !(0..=0x10_FFFF).contains(&p) {
            __ts_aot_throw(format!("RangeError: Invalid code point {p}"));
        }
        if (0xD800..=0xDFFF).contains(&p) {
            units.push(u16::try_from(p).expect("validated surrogate range above"));
        } else {
            let as_u32 = u32::try_from(p).expect("validated in-range above");
            let c = char::from_u32(as_u32).expect("validated non-surrogate above");
            let mut buf = [0u16; 2];
            let encoded = c.encode_utf16(&mut buf);
            units.extend_from_slice(encoded);
        }
    }
    JsString::from(&units[..])
}

#[must_use]
pub fn __ts_aot_string_len(s: &JsString) -> f64 {
    f64::from(u32::try_from(s.len()).unwrap_or(u32::MAX))
}

fn i64_to_char_code_u16(c: i64) -> u16 {
    u16::try_from(c & 0xFFFF_i64).expect("0..=0xFFFF fits in u16")
}
