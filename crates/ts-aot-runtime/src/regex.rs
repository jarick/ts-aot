use crate::host::__ts_aot_throw;
use crate::string::JsString;

#[derive(Clone)]
pub struct RegExpHandle {
    regex: regress::Regex,
    source: String,
    flags: String,
    unicode: bool,
}

impl RegExpHandle {
    pub(crate) fn new(pattern: &str, flags: &str) -> Result<Self, regress::Error> {
        let compiled = build_flags(flags);
        let unicode = compiled.unicode;
        let regex = if unicode {
            regress::Regex::with_flags(pattern, compiled)?
        } else {
            regress::Regex::from_unicode(pattern.encode_utf16().map(u32::from), compiled)?
        };
        Ok(Self {
            regex,
            source: normalize_source(pattern),
            flags: canonical_flags(flags),
            unicode,
        })
    }

    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    #[must_use]
    pub fn flags(&self) -> &str {
        &self.flags
    }

    fn find_match(&self, units: &[u16]) -> Option<regress::Match> {
        if self.unicode {
            self.regex.find_from_utf16(units, 0).next()
        } else {
            self.regex.find_from_ucs2(units, 0).next()
        }
    }

    #[must_use]
    pub fn find_stateless(&self, text: &JsString) -> Option<JsString> {
        let units = text.to_vec();
        let found = self.find_match(&units)?;
        Some(JsString::from(&units[found.range()]))
    }

    #[must_use]
    pub fn is_match_stateless(&self, text: &JsString) -> bool {
        let units = text.to_vec();
        self.find_match(&units).is_some()
    }
}

const FLAG_ORDER: [char; 8] = ['d', 'g', 'i', 'm', 's', 'u', 'v', 'y'];

fn canonical_flags(flags: &str) -> String {
    let mut out = String::with_capacity(flags.len());
    for flag in FLAG_ORDER {
        if flags.contains(flag) {
            out.push(flag);
        }
    }
    out
}

fn normalize_source(pattern: &str) -> String {
    if pattern.is_empty() {
        return "(?:)".to_owned();
    }
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    let mut in_class = false;
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push('\\');
            match chars.next() {
                Some('\n') => out.push('n'),
                Some('\r') => out.push('r'),
                Some('\u{2028}') => out.push_str("u2028"),
                Some('\u{2029}') => out.push_str("u2029"),
                Some(next) => out.push(next),
                None => {}
            }
            continue;
        }
        if in_class {
            if ch == ']' {
                in_class = false;
            }
            match ch {
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                other => out.push(other),
            }
            continue;
        }
        match ch {
            '[' => {
                in_class = true;
                out.push(ch);
            }
            '/' => out.push_str("\\/"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            other => out.push(other),
        }
    }
    out
}

fn build_flags(flags: &str) -> regress::Flags {
    let mut compiled = regress::Flags::default();
    for ch in flags.chars() {
        match ch {
            'i' => compiled.icase = true,
            'm' => compiled.multiline = true,
            's' => compiled.dot_all = true,
            'u' => compiled.unicode = true,
            'v' => {
                compiled.unicode = true;
                compiled.unicode_sets = true;
            }
            _ => {}
        }
    }
    compiled
}

fn validate_flags(flags: &str) -> Result<(), String> {
    let mut seen = [false; 8];
    for ch in flags.chars() {
        let slot = match ch {
            'd' => 0,
            'g' => 1,
            'i' => 2,
            'm' => 3,
            's' => 4,
            'u' => 5,
            'v' => 6,
            'y' => 7,
            _ => return Err(format!("invalid flag '{ch}'")),
        };
        if seen[slot] {
            return Err(format!("duplicate flag '{ch}'"));
        }
        seen[slot] = true;
    }
    if seen[5] && seen[6] {
        return Err("flags 'u' and 'v' are mutually exclusive".to_owned());
    }
    Ok(())
}

#[must_use]
pub fn __ts_aot_regex_new(pattern: &str, flags: &str) -> RegExpHandle {
    if validate_flags(flags).is_err() {
        __ts_aot_throw(format!(
            "SyntaxError: Invalid flags supplied to RegExp constructor '{flags}'"
        ));
    }
    match RegExpHandle::new(pattern, flags) {
        Ok(h) => h,
        Err(e) => __ts_aot_throw(format!(
            "SyntaxError: Invalid regular expression: /{}/{flags}: {e}",
            normalize_source(pattern)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_escapes_line_terminators_inside_character_classes() {
        for (pattern, expected) in [
            ("[\n]", "[\\n]"),
            ("[\r]", "[\\r]"),
            ("[\u{2028}]", "[\\u2028]"),
            ("[\u{2029}]", "[\\u2029]"),
            ("[\\n]", "[\\n]"),
            ("[/]", "[/]"),
            ("a/b", "a\\/b"),
        ] {
            let handle = __ts_aot_regex_new(pattern, "");
            assert_eq!(handle.source(), expected);
        }
    }
}
