//! Search helpers shared by the list endpoints.
//!
//! Phase 18 introduced the first `?q=` title search (the admin statement
//! list); Phase 22 reused the exact escaping for the public browse list.
//! The helper lives here so both handlers share ONE pattern — a divergence
//! would silently reopen the injection the escaping exists to prevent.

/// Escape a user-supplied string for use inside an ILIKE pattern: the LIKE
/// meta-characters (`%`, `_`) and the escape character itself (`\`) are
/// backslash-escaped, and the query pins `ESCAPE '\'`. Without this a
/// search for "100%" or "a_b" would silently match far more than intended.
pub fn escape_ilike_pattern(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_like_metacharacters_and_the_escape_char() {
        assert_eq!(escape_ilike_pattern(""), "");
        assert_eq!(escape_ilike_pattern("two sums"), "two sums");
        // `%` and `_` are LIKE meta-characters — they must lose their
        // wildcard meaning inside the pattern.
        assert_eq!(escape_ilike_pattern("100%"), "100\\%");
        assert_eq!(escape_ilike_pattern("a_b"), "a\\_b");
        // A backslash becomes two — the escape character itself is escaped,
        // so it can never eat the next character (or dangle).
        assert_eq!(escape_ilike_pattern(r"a\b"), "a\\\\b");
        // The escaping is positional: every special character is escaped
        // independently of the others.
        let escaped = escape_ilike_pattern("%_\\");
        assert_eq!(escaped.chars().count(), 6);
        assert!(escaped.starts_with(r"\%"));
        assert!(escaped.contains(r"\_"));
        assert!(escaped.ends_with(r"\\"));
    }

    #[test]
    fn multibyte_characters_pass_through_untouched() {
        // Escaping is byte-safe for UTF-8: only the three ASCII specials
        // are touched; everything else is copied char-for-char.
        assert_eq!(escape_ilike_pattern("héllo wörld 日本"), "héllo wörld 日本");
    }
}
