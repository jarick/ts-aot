use serde::de::DeserializeOwned;
use serde::ser::Serialize;

use boa_string::CodePoint;
use bumpalo::collections::Vec as BumpVec;

use crate::arena::Ctx;
use crate::array_handle::Array;
use crate::host::__ts_aot_throw;
use crate::string::JsString;

fn json_error(message: String) -> ! {
    __ts_aot_throw(format!("JSON.parse failed: {message}"))
}

fn json_whitespace(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0A | 0x0D)
}

fn skip_json_whitespace(units: &[u16], pos: &mut usize) {
    while *pos < units.len() && json_whitespace(units[*pos]) {
        *pos += 1;
    }
}

fn parse_hex_quad(units: &[u16], pos: &mut usize) -> Result<u16, String> {
    let mut value = 0u16;
    for _ in 0..4 {
        let unit = *units
            .get(*pos)
            .ok_or_else(|| "unexpected end of unicode escape".to_owned())?;
        *pos += 1;
        let digit = match unit {
            0x30..=0x39 => unit - 0x30,
            0x41..=0x46 => unit - 0x41 + 10,
            0x61..=0x66 => unit - 0x61 + 10,
            _ => return Err("invalid unicode escape".to_owned()),
        };
        value = (value << 4) | digit;
    }
    Ok(value)
}

fn parse_json_string_at(units: &[u16], pos: &mut usize) -> Result<Vec<u16>, String> {
    if units.get(*pos) != Some(&0x22) {
        return Err("expected a JSON string".to_owned());
    }
    *pos += 1;
    let mut out = Vec::new();
    while *pos < units.len() {
        let unit = units[*pos];
        *pos += 1;
        match unit {
            0x22 => return Ok(out),
            0x5C => {
                let escape = *units
                    .get(*pos)
                    .ok_or_else(|| "unexpected end of string escape".to_owned())?;
                *pos += 1;
                match escape {
                    0x22 => out.push(0x22),
                    0x5C => out.push(0x5C),
                    0x2F => out.push(0x2F),
                    0x62 => out.push(0x08),
                    0x66 => out.push(0x0C),
                    0x6E => out.push(0x0A),
                    0x72 => out.push(0x0D),
                    0x74 => out.push(0x09),
                    0x75 => {
                        let value = parse_hex_quad(units, pos)?;
                        out.push(value);
                    }
                    _ => return Err("invalid escape sequence".to_owned()),
                }
            }
            unit if unit < 0x20 => return Err("control character in string".to_owned()),
            other => out.push(other),
        }
    }
    Err("unterminated string".to_owned())
}

#[must_use]
pub fn __ts_aot_json_parse_string(_ctx: &Ctx<'_>, text: &JsString) -> JsString {
    let units = text.to_vec();
    let mut pos = 0usize;
    skip_json_whitespace(&units, &mut pos);
    let parsed = match parse_json_string_at(&units, &mut pos) {
        Ok(value) => value,
        Err(message) => json_error(message),
    };
    skip_json_whitespace(&units, &mut pos);
    if pos != units.len() {
        json_error("trailing characters after the string".to_owned());
    }
    JsString::from(&parsed[..])
}

#[must_use]
pub fn __ts_aot_json_parse_vec_string<'a>(ctx: &Ctx<'a>, text: &JsString) -> Array<'a, JsString> {
    let units = text.to_vec();
    let mut pos = 0usize;
    skip_json_whitespace(&units, &mut pos);
    if units.get(pos) != Some(&0x5B) {
        json_error("expected a JSON array".to_owned());
    }
    pos += 1;
    let mut values: Vec<Vec<u16>> = Vec::new();
    skip_json_whitespace(&units, &mut pos);
    if units.get(pos) == Some(&0x5D) {
        pos += 1;
    } else {
        loop {
            skip_json_whitespace(&units, &mut pos);
            let value = match parse_json_string_at(&units, &mut pos) {
                Ok(value) => value,
                Err(message) => json_error(message),
            };
            values.push(value);
            skip_json_whitespace(&units, &mut pos);
            match units.get(pos) {
                Some(&0x2C) => pos += 1,
                Some(&0x5D) => {
                    pos += 1;
                    break;
                }
                _ => json_error("expected ',' or ']' in the JSON array".to_owned()),
            }
        }
    }
    skip_json_whitespace(&units, &mut pos);
    if pos != units.len() {
        json_error("trailing characters after the array".to_owned());
    }
    Array::new(
        ctx,
        BumpVec::from_iter_in(
            values.into_iter().map(|value| JsString::from(&value[..])),
            ctx.arena,
        ),
    )
}

#[must_use]
pub fn __ts_aot_json_parse<T>(text: &JsString) -> T
where
    T: DeserializeOwned,
{
    let json_source = text.to_std_string_lossy();
    match serde_json::from_str::<T>(&json_source) {
        Ok(value) => value,
        Err(err) => __ts_aot_throw(format!("JSON.parse failed: {err}")),
    }
}

#[must_use]
pub fn __ts_aot_json_stringify_string(_ctx: &Ctx<'_>, value: &JsString) -> JsString {
    let mut out: Vec<u16> = Vec::with_capacity(value.len().saturating_add(2));
    out.push(u16::from(b'"'));
    for code_point in value.code_points() {
        match code_point {
            CodePoint::Unicode('"') => {
                out.push(u16::from(b'\\'));
                out.push(u16::from(b'"'));
            }
            CodePoint::Unicode('\\') => {
                out.push(u16::from(b'\\'));
                out.push(u16::from(b'\\'));
            }
            CodePoint::Unicode('\u{0008}') => push_short_escape(&mut out, b'b'),
            CodePoint::Unicode('\u{0009}') => push_short_escape(&mut out, b't'),
            CodePoint::Unicode('\u{000A}') => push_short_escape(&mut out, b'n'),
            CodePoint::Unicode('\u{000C}') => push_short_escape(&mut out, b'f'),
            CodePoint::Unicode('\u{000D}') => push_short_escape(&mut out, b'r'),
            CodePoint::Unicode(c) if u32::from(c) < 0x20 => {
                push_u16_escape(
                    &mut out,
                    u16::from(u8::try_from(u32::from(c)).expect("ASCII control byte fits in u8")),
                );
            }
            CodePoint::Unicode(c) => {
                let mut buffer = [0u16; 2];
                out.extend_from_slice(c.encode_utf16(&mut buffer));
            }
            CodePoint::UnpairedSurrogate(unit) => push_u16_escape(&mut out, unit),
        }
    }
    out.push(u16::from(b'"'));
    JsString::from(&out[..])
}

fn push_short_escape(out: &mut Vec<u16>, code: u8) {
    out.push(u16::from(b'\\'));
    out.push(u16::from(code));
}

fn push_u16_escape(out: &mut Vec<u16>, unit: u16) {
    out.push(u16::from(b'\\'));
    out.push(u16::from(b'u'));
    for shift in [12_u16, 8, 4, 0] {
        let digit = (unit >> shift) & 0xF;
        let ascii = if digit < 10 {
            b'0' + u8::try_from(digit).expect("digit below 10 fits in u8")
        } else {
            b'a' + u8::try_from(digit - 10).expect("digit below 16 fits in u8")
        };
        out.push(u16::from(ascii));
    }
}

#[must_use]
pub fn __ts_aot_json_stringify<T>(_ctx: &Ctx<'_>, value: &T) -> JsString
where
    T: Serialize,
{
    match serde_json::to_string(value) {
        Ok(s) => JsString::from(s),
        Err(err) => __ts_aot_throw(format!("JSON.stringify failed: {err}")),
    }
}
