use ts_aot_runtime::{__ts_aot_regex_new, JsString};

#[test]
fn regexp_handle_new_compiles_simple_pattern() {
    let h = __ts_aot_regex_new("foo", "");
    assert_eq!(h.source(), "foo");
}

#[test]
fn regexp_handle_new_preserves_pattern_chars() {
    let h = __ts_aot_regex_new("[a-z]+", "i");
    assert!(h.source().contains("a-z"));
}

#[test]
fn regexp_handle_new_no_flags_works() {
    let _h = __ts_aot_regex_new("test", "");
}

#[test]
fn regexp_handle_is_cloneable() {
    let h = __ts_aot_regex_new("foo", "");
    let _h2 = h.clone();
}

#[test]
fn regexp_handle_new_accepts_multiline_flag() {
    let h = __ts_aot_regex_new("^foo", "m");
    let _ = h.source();
}

#[test]
fn regexp_handle_new_combines_i_s_and_m_flags() {
    let h = __ts_aot_regex_new("^foo$", "mis");
    let _ = h.source();
}

#[test]
fn regexp_handle_new_accepts_global_flag() {
    let h = __ts_aot_regex_new("foo", "g");
    assert_eq!(h.source(), "foo");
}

#[test]
fn regexp_handle_new_accepts_unicode_flag() {
    let h = __ts_aot_regex_new("foo", "u");
    assert_eq!(h.source(), "foo");
}

#[test]
fn regexp_handle_new_accepts_sticky_flag() {
    let h = __ts_aot_regex_new("foo", "y");
    assert_eq!(h.source(), "foo");
}

#[test]
fn regexp_handle_new_accepts_combined_g_u_y_flags() {
    let h = __ts_aot_regex_new("foo", "guy");
    assert_eq!(h.source(), "foo");
}

#[test]
#[should_panic(expected = "SyntaxError: Invalid flags supplied to RegExp constructor 'x'")]
fn regexp_handle_new_rejects_unknown_flag() {
    let _h = __ts_aot_regex_new("foo", "x");
}

#[test]
#[should_panic(expected = "SyntaxError: Invalid flags supplied to RegExp constructor 'gg'")]
fn regexp_handle_new_rejects_duplicate_global_flag() {
    let _h = __ts_aot_regex_new("foo", "gg");
}

#[test]
#[should_panic(expected = "SyntaxError: Invalid flags supplied to RegExp constructor 'ii'")]
fn regexp_handle_new_rejects_duplicate_flag() {
    let _h = __ts_aot_regex_new("foo", "ii");
}

#[test]
#[should_panic(expected = "SyntaxError")]
fn regexp_handle_new_rejects_invalid_pattern() {
    let _h = __ts_aot_regex_new("(unclosed", "");
}

fn s(text: &str) -> JsString {
    JsString::from(text)
}

fn find(pattern: &str, flags: &str, text: &str) -> Option<JsString> {
    __ts_aot_regex_new(pattern, flags).find_stateless(&s(text))
}

fn is_match(pattern: &str, flags: &str, text: &str) -> bool {
    __ts_aot_regex_new(pattern, flags).is_match_stateless(&s(text))
}

#[test]
fn regexp_handle_matches_ecmascript_groups_quantifiers_and_classes() {
    assert_eq!(find("a(b)c", "", "abcdef"), Some(s("abc")));
    assert_eq!(find("x{2,3}", "", "xxxx"), Some(s("xxx")));
    assert_eq!(find("x{2,3}", "", "x"), None);
    assert_eq!(find(r"\d+", "", "abc123def"), Some(s("123")));
    assert!(is_match(r"\d+", "", "abc123def"));
}

#[test]
fn regexp_handle_honors_i_m_and_s_flags() {
    assert_eq!(find("a", "i", "A"), Some(s("A")));
    assert_eq!(find("^a", "m", "x\na"), Some(s("a")));
    assert_eq!(find("^a", "", "x\na"), None);
    assert_eq!(find(".", "s", "\n"), Some(s("\n")));
    assert_eq!(find(".", "", "\n"), None);
}

#[test]
fn regexp_handle_supports_lookahead_and_lookbehind() {
    assert_eq!(find("a(?=b)", "", "ab"), Some(s("a")));
    assert_eq!(find("a(?=b)", "", "ac"), None);
    assert_eq!(find("(?<=a)b", "", "ab"), Some(s("b")));
    assert_eq!(find("(?<=a)b", "", "cb"), None);
    assert_eq!(find("a(?!b)", "", "ac"), Some(s("a")));
    assert_eq!(find("(?<!a)b", "", "cb"), Some(s("b")));
}

#[test]
fn regexp_handle_supports_backreferences() {
    assert_eq!(find(r"(\w)\1", "", "Frankly, Miss Piggy"), Some(s("ss")));
    assert_eq!(find(r"(\w)\1", "", "ab"), None);
}

#[test]
fn regexp_handle_supports_unicode_code_point_escapes() {
    assert_eq!(find(r"\u{1F600}", "u", "a😀b"), Some(s("😀")));
    assert!(is_match(r"^😀$", "u", "😀"));
}

#[test]
fn regexp_handle_non_unicode_dot_matches_one_code_unit() {
    let emoji = s("😀");
    let dot = __ts_aot_regex_new(".", "");
    let matched = dot
        .find_stateless(&emoji)
        .expect("dot must match the high surrogate");
    assert_eq!(matched.to_vec(), vec![0xD83D]);
    assert_eq!(matched.len(), 1);
    assert!(dot.is_match_stateless(&emoji));
}

#[test]
fn regexp_handle_non_unicode_literal_matches_surrogate_pair() {
    assert_eq!(find("😀", "", "a😀b"), Some(s("😀")));
}

#[test]
fn regexp_handle_unicode_dot_matches_astral_code_point() {
    let emoji = s("😀");
    let dot = __ts_aot_regex_new(".", "u");
    assert_eq!(dot.find_stateless(&emoji), Some(emoji.clone()));
    assert_eq!(emoji.len(), 2);
    assert!(dot.is_match_stateless(&emoji));
}

#[test]
fn regexp_handle_matches_lone_surrogate_input() {
    let lone = JsString::from(&[0xD800u16][..]);
    let dot = __ts_aot_regex_new(".", "");
    assert_eq!(dot.find_stateless(&lone), Some(lone.clone()));
    assert!(dot.is_match_stateless(&lone));
    let escaped = __ts_aot_regex_new(r"\uD800", "");
    assert_eq!(escaped.find_stateless(&lone), Some(lone));
}

#[test]
fn regexp_handle_accepts_d_and_v_flags() {
    let has_indices = __ts_aot_regex_new("a", "d");
    assert_eq!(has_indices.flags(), "d");
    assert_eq!(has_indices.find_stateless(&s("a")), Some(s("a")));
    let sets = __ts_aot_regex_new("[[a][b]]", "v");
    assert_eq!(sets.flags(), "v");
    assert_eq!(sets.find_stateless(&s("b")), Some(s("b")));
}

#[test]
fn regexp_handle_canonicalizes_flags_like_node() {
    assert_eq!(__ts_aot_regex_new("x", "guy").flags(), "guy");
    assert_eq!(__ts_aot_regex_new("x", "y").flags(), "y");
    assert_eq!(__ts_aot_regex_new("x", "g").flags(), "g");
    assert_eq!(__ts_aot_regex_new("x", "mi").flags(), "im");
    assert_eq!(__ts_aot_regex_new("x", "mis").flags(), "ims");
    assert_eq!(__ts_aot_regex_new("x", "ig").flags(), "gi");
    assert_eq!(__ts_aot_regex_new("x", "yu").flags(), "uy");
    assert_eq!(__ts_aot_regex_new("x", "dgimsuy").flags(), "dgimsuy");
}

#[test]
fn regexp_handle_normalizes_source_like_node() {
    assert_eq!(__ts_aot_regex_new("a/b", "").source(), "a\\/b");
    assert_eq!(__ts_aot_regex_new(r"a\/b", "").source(), "a\\/b");
    assert_eq!(__ts_aot_regex_new("[a/b]", "").source(), "[a/b]");
    assert_eq!(__ts_aot_regex_new("", "").source(), "(?:)");
    assert_eq!(__ts_aot_regex_new("a\nb", "").source(), "a\\nb");
    assert_eq!(__ts_aot_regex_new("a\rb", "").source(), "a\\rb");
    assert_eq!(__ts_aot_regex_new("a\u{2028}b", "").source(), "a\\u2028b");
    assert_eq!(__ts_aot_regex_new("a\u{2029}b", "").source(), "a\\u2029b");
    assert_eq!(__ts_aot_regex_new("//", "").source(), "\\/\\/");
}

#[test]
fn regexp_handle_stateless_helpers_ignore_sticky_and_global_state() {
    assert_eq!(find("a", "y", "ba"), Some(s("a")));
    assert_eq!(find("a", "g", "ba"), Some(s("a")));
    assert_eq!(find("a", "", "ba"), Some(s("a")));
    assert!(is_match("a", "y", "ba"));
}

#[test]
#[should_panic(expected = "SyntaxError: Invalid flags supplied to RegExp constructor 'dd'")]
fn regexp_handle_new_rejects_duplicate_indices_flag() {
    let _h = __ts_aot_regex_new("foo", "dd");
}

#[test]
#[should_panic(expected = "SyntaxError: Invalid flags supplied to RegExp constructor 'vv'")]
fn regexp_handle_new_rejects_duplicate_sets_flag() {
    let _h = __ts_aot_regex_new("foo", "vv");
}

#[test]
#[should_panic(expected = "SyntaxError: Invalid flags supplied to RegExp constructor 'uv'")]
fn regexp_handle_new_rejects_both_unicode_modes() {
    let _h = __ts_aot_regex_new("foo", "uv");
}
