use icu_casemap::CaseMapper;
use icu_locale_core::Locale;
use icu_normalizer::{ComposingNormalizer, DecomposingNormalizer};

use crate::host::__ts_aot_throw;
use crate::string::JsString;

const NORMALIZE_FORMS: &str =
    "RangeError: The normalization form should be one of NFC, NFD, NFKC, NFKD.";

#[must_use]
pub fn __ts_aot_string_normalize(value: &JsString, form: &JsString) -> JsString {
    let form = form.to_std_string_lossy();
    match form.as_str() {
        "NFC" => value.map_valid_segments(|segment| {
            ComposingNormalizer::new_nfc()
                .normalize(&segment)
                .into_owned()
        }),
        "NFD" => value.map_valid_segments(|segment| {
            DecomposingNormalizer::new_nfd()
                .normalize(&segment)
                .into_owned()
        }),
        "NFKC" => value.map_valid_segments(|segment| {
            ComposingNormalizer::new_nfkc()
                .normalize(&segment)
                .into_owned()
        }),
        "NFKD" => value.map_valid_segments(|segment| {
            DecomposingNormalizer::new_nfkd()
                .normalize(&segment)
                .into_owned()
        }),
        _ => __ts_aot_throw(NORMALIZE_FORMS.to_owned()),
    }
}

#[must_use]
pub fn __ts_aot_string_to_upper_case(value: &JsString) -> JsString {
    let language = Locale::UNKNOWN.id;
    let mapper = CaseMapper::new();
    value.map_valid_segments(|segment| mapper.uppercase_to_string(&segment, &language).into_owned())
}

#[must_use]
pub fn __ts_aot_string_to_lower_case(value: &JsString) -> JsString {
    let language = Locale::UNKNOWN.id;
    let mapper = CaseMapper::new();
    value.map_valid_segments(|segment| mapper.lowercase_to_string(&segment, &language).into_owned())
}

#[must_use]
pub fn __ts_aot_string_to_locale_upper_case(value: &JsString, locale: &JsString) -> JsString {
    let language = locale_language(locale);
    let mapper = CaseMapper::new();
    value.map_valid_segments(|segment| mapper.uppercase_to_string(&segment, &language).into_owned())
}

#[must_use]
pub fn __ts_aot_string_to_locale_lower_case(value: &JsString, locale: &JsString) -> JsString {
    let language = locale_language(locale);
    let mapper = CaseMapper::new();
    value.map_valid_segments(|segment| mapper.lowercase_to_string(&segment, &language).into_owned())
}

fn locale_language(locale: &JsString) -> icu_locale_core::LanguageIdentifier {
    let text = locale.to_std_string_lossy();
    if let Err(lowercase) = validate_locale_structure(&text) {
        let display = if lowercase {
            text.to_ascii_lowercase()
        } else {
            text
        };
        __ts_aot_throw(format!("RangeError: Invalid language tag: {display}"));
    }
    if let Ok(parsed) = Locale::try_from_str(&text) {
        parsed.id
    } else {
        let language = text.split('-').next().unwrap_or_default();
        if matches!(language.len(), 5..=8) && is_ascii_alpha(language) {
            Locale::UNKNOWN.id
        } else {
            __ts_aot_throw(format!("RangeError: Invalid language tag: {text}"))
        }
    }
}

fn is_ascii_alnum(part: &str) -> bool {
    part.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn is_ascii_alpha(part: &str) -> bool {
    part.bytes().all(|byte| byte.is_ascii_alphabetic())
}

fn validate_locale_structure(text: &str) -> Result<(), bool> {
    if text.is_empty() {
        return Err(false);
    }
    let parts: Vec<&str> = text.split('-').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || !is_ascii_alnum(part))
    {
        return Err(false);
    }
    let language = parts[0];
    let language_ok = matches!(language.len(), 2..=3 | 5..=8) && is_ascii_alpha(language);
    if !language_ok {
        return Err(false);
    }
    let mut extension_seen = [false; 26];
    let mut script_seen = false;
    let mut region_seen = false;
    let mut variants: Vec<&str> = Vec::new();
    let mut extension_order_seen = false;
    let mut index = 1usize;
    while index < parts.len() {
        let part = parts[index];
        index += 1;
        if part.len() == 1 {
            let singleton = part.as_bytes()[0];
            if singleton.eq_ignore_ascii_case(&b'x') {
                if index >= parts.len() {
                    return Err(true);
                }
                while index < parts.len() {
                    let subtag = parts[index];
                    index += 1;
                    if !(1..=8).contains(&subtag.len()) || !is_ascii_alnum(subtag) {
                        return Err(true);
                    }
                }
                break;
            }
            if !singleton.is_ascii_alphabetic() {
                return Err(true);
            }
            let slot = usize::from(singleton.to_ascii_lowercase() - b'a');
            if extension_seen[slot] {
                return Err(true);
            }
            extension_seen[slot] = true;
            extension_order_seen = true;
            let start = index;
            while index < parts.len() && parts[index].len() >= 2 && parts[index].len() <= 8 {
                if !is_ascii_alnum(parts[index]) {
                    break;
                }
                index += 1;
            }
            if index == start {
                return Err(true);
            }
            continue;
        }
        if part.len() == 4 && is_ascii_alpha(part) {
            if script_seen || region_seen || !variants.is_empty() || extension_order_seen {
                return Err(false);
            }
            script_seen = true;
            continue;
        }
        if (part.len() == 2 && is_ascii_alpha(part))
            || (part.len() == 3 && part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            if region_seen || !variants.is_empty() || extension_order_seen {
                return Err(false);
            }
            region_seen = true;
            continue;
        }
        if (5..=8).contains(&part.len()) && is_ascii_alnum(part)
            || part.len() == 4 && is_ascii_alnum(part) && part.as_bytes()[0].is_ascii_digit()
        {
            if extension_order_seen {
                return Err(false);
            }
            if variants
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(part))
            {
                return Err(true);
            }
            variants.push(part);
            continue;
        }
        return Err(false);
    }
    Ok(())
}
