//! Pure scoring mathematics (docs/PLAN.md §5). No I/O, fully unit-tested.
//!
//! Built-in comparisons pass or fail (output_score 1.0 / 0.0). The time
//! curve: ≤ target → 1.0; target..limit → linear decay 1.0 → 0.25;
//! beyond limit → the run is killed and contributes 0.0.

use std::collections::BTreeMap;

/// Normalize text: CRLF/CR tolerant, trailing whitespace per line stripped,
/// trailing empty lines dropped. Interior lines are compared exactly
/// (leading whitespace is preserved after the trailing-strip).
pub fn normalize_text(s: &str) -> String {
    let mut lines: Vec<&str> = s.lines().collect();
    // strip trailing whitespace per line
    let mut normalized = Vec::with_capacity(lines.len());
    for l in lines.drain(..) {
        normalized.push(l.trim_end().to_string());
    }
    // drop trailing empty lines
    let mut end = normalized.len();
    while end > 0 && normalized[end - 1].is_empty() {
        end -= 1;
    }
    normalized.truncate(end);
    normalized.join("\n")
}

/// exact (whitespace-normalized) match.
pub fn exact_match(expected: &str, actual: &str) -> bool {
    normalize_text(expected) == normalize_text(actual)
}

/// unordered lines match: normalize, drop empty lines, sort, compare.
pub fn unordered_lines_match(expected: &str, actual: &str) -> bool {
    let mut e: Vec<String> = normalize_text(expected)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.to_string())
        .collect();
    let mut a: Vec<String> = normalize_text(actual)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.to_string())
        .collect();
    e.sort();
    a.sort();
    e == a
}

/// numeric tolerance: split both sides into whitespace-separated tokens;
/// the token counts must match and each pair must parse as a finite float
/// within |tolerance| of the expected value (absolute tolerance).
pub fn numeric_tolerance_match(expected: &str, actual: &str, tolerance: f64) -> bool {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return false;
    }
    let e: Vec<&str> = expected.split_ascii_whitespace().collect();
    let a: Vec<&str> = actual.split_ascii_whitespace().collect();
    if e.len() != a.len() {
        return false;
    }
    for (tok_e, tok_a) in e.iter().zip(a.iter()) {
        let expected_v: f64 = match tok_e.parse() {
            Ok(v) => v,
            Err(_) => return false,
        };
        let actual_v: f64 = match tok_a.parse() {
            Ok(v) => v,
            Err(_) => return false,
        };
        if !actual_v.is_finite() || !expected_v.is_finite() {
            return false;
        }
        if (actual_v - expected_v).abs() > tolerance {
            return false;
        }
    }
    true
}

/// Time factor (docs/PLAN.md §5): ≤ target → 1.0; target..limit → linear
/// decay to 0.25 at limit; beyond limit → 0.0 (run killed by the worker).
pub fn time_factor(time_ms: u64, target_ms: u64, limit_ms: u64) -> f64 {
    if target_ms == 0 {
        return 1.0;
    }
    if time_ms <= target_ms {
        return 1.0;
    }
    if limit_ms <= target_ms {
        // Degenerate window: only the target itself is allowed.
        return if time_ms <= limit_ms { 1.0 } else { 0.0 };
    }
    if time_ms > limit_ms {
        return 0.0;
    }
    let span = (limit_ms - target_ms) as f64;
    let elapsed = (time_ms - target_ms) as f64;
    1.0 - 0.75 * (elapsed / span)
}

/// Subtask score (0..1): output × time factor (memory gate applied by the
/// caller — memory failure zeroes the score regardless of the other axes).
pub fn subtask_score(output_score: f64, time_factor: f64) -> f64 {
    output_score.clamp(0.0, 1.0) * time_factor.clamp(0.0, 1.0)
}

/// Aggregate percentage (0..100) over graded subtasks: weighted average of
/// per-subtask scores (each 0..100), e.g. 100 = perfect.
///
/// `parts` is (weight, score_0_to_100) per graded subtask; `weights_sum` is
/// `Σ weight`. Example subtasks must already be excluded by the caller.
pub fn aggregate_pct(parts: &[(f64, f64)]) -> f64 {
    let weight_sum: f64 = parts.iter().map(|(w, _)| w).sum();
    if weight_sum <= 0.0 {
        return 0.0;
    }
    let weighted: f64 = parts.iter().map(|(w, s)| w * s).sum();
    (weighted / weight_sum).clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_collapses_crlf_and_trailing_ws() {
        assert_eq!(normalize_text("a  \nb\rc\r\n"), "a\nb\rc");
        assert_eq!(normalize_text("\n\n\n"), "");
    }

    #[test]
    fn exact_matches_across_whitespace_noise() {
        assert!(exact_match("a\nb\n", "a\nb\n\n\n"));
        assert!(!exact_match("a\nb", "a\nc"));
        assert!(!exact_match("a b", "a\nb"));
    }

    #[test]
    fn unordered_matches_regardless_of_line_order() {
        assert!(unordered_lines_match("c\nb\n", "b\nc\n"));
        assert!(unordered_lines_match("b\na\n", "a\nb\n\n"));
        assert!(!unordered_lines_match("b\nc\n", "b\nd\n"));
    }

    #[test]
    fn numeric_tolerance_accepts_close_values() {
        assert!(numeric_tolerance_match("3.141", "3.1415", 0.001));
        assert!(!numeric_tolerance_match("3.141", "3.145", 0.001));
        assert!(numeric_tolerance_match("1 2 3", "1.0 2.0 3.0", 0.001));
        assert!(!numeric_tolerance_match("1 2", "1 2 3", 0.5));
        assert!(!numeric_tolerance_match("x", "1.0", 0.5));
        assert!(!numeric_tolerance_match("1", "nan", 0.5));
    }

    #[test]
    fn time_factor_curve() {
        assert_eq!(time_factor(100, 100, 1000), 1.0); // at target
        assert_eq!(time_factor(0, 100, 1000), 1.0);
        assert_eq!(time_factor(1000, 100, 1000), 0.25); // at limit
                                                        // halfway target..limit: 1.0 - 0.75 * (halfway span)
        let mid = time_factor(550, 100, 1000);
        assert!((mid - 0.625).abs() < 1e-9);
        assert_eq!(time_factor(1001, 100, 1000), 0.0); // beyond limit
        assert_eq!(time_factor(100, 0, 100), 1.0); // degenerate target
    }

    #[test]
    fn aggregate_is_weighted_mean_of_100_scale_scores() {
        let parts = [(1.0, 100.0), (3.0, 0.0)];
        assert!((aggregate_pct(&parts) - 25.0).abs() < 1e-9);
        assert_eq!(aggregate_pct(&[]), 0.0);
    }
}

/// Normalize file bytes: line endings become `\n` (CRLF and lone CR both
/// collapse). Trailing bytes are otherwise kept as-is.
pub fn normalize_file_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                // Drop \r and an immediately following \n.
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                out.push(b'\n');
            }
            b'\n' => {
                out.push(b'\n');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Compare two in-memory file maps (relative path → normalized content).
/// Returns Ok(()) on match, or Err with a human-readable diff summary
/// (non-sensitive: only paths and byte counts, never content).
pub fn file_diff_match(
    expected: &BTreeMap<String, Vec<u8>>,
    actual: &BTreeMap<String, Vec<u8>>,
) -> Result<(), String> {
    let exp_paths: std::collections::BTreeSet<&str> = expected.keys().map(|s| s.as_str()).collect();
    let act_paths: std::collections::BTreeSet<&str> = actual.keys().map(|s| s.as_str()).collect();
    if exp_paths != act_paths {
        let missing: Vec<&str> = exp_paths.difference(&act_paths).copied().collect();
        let extra: Vec<&str> = act_paths.difference(&exp_paths).copied().collect();
        let mut parts = Vec::new();
        if !missing.is_empty() {
            parts.push(format!("missing: {}", missing.join(", ")));
        }
        if !extra.is_empty() {
            parts.push(format!("unexpected: {}", extra.join(", ")));
        }
        return Err(parts.join("; "));
    }
    for (path, exp_bytes) in expected {
        if normalize_file_bytes(exp_bytes) != normalize_file_bytes(&actual[path]) {
            return Err(format!("content mismatch: {path}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod file_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn map(kvs: Vec<(&str, &str)>) -> BTreeMap<String, Vec<u8>> {
        kvs.into_iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn normalize_handles_crlf_and_lone_cr() {
        assert_eq!(normalize_file_bytes(b"a\r\nb\rc\n"), b"a\nb\nc\n");
        assert_eq!(normalize_file_bytes(b"no endings"), b"no endings");
    }

    #[test]
    fn diff_matches_across_line_ending_differences() {
        let e = map(vec![("a.txt", "hello\nworld\n")]);
        let a = map(vec![("a.txt", "hello\r\nworld\r")]);
        assert!(file_diff_match(&e, &a).is_ok());
    }

    #[test]
    fn diff_reports_missing_and_extra() {
        let e = map(vec![("a.txt", "x"), ("b.txt", "y")]);
        let a = map(vec![("a.txt", "x"), ("c.txt", "z")]);
        let err = file_diff_match(&e, &a).unwrap_err();
        assert!(err.contains("missing: b.txt"));
        assert!(err.contains("unexpected: c.txt"));
    }

    #[test]
    fn diff_reports_content_mismatch() {
        let e = map(vec![("a", "abc")]);
        let a = map(vec![("a", "abd")]);
        let err = file_diff_match(&e, &a).unwrap_err();
        assert!(err.contains("content mismatch"));
    }
}
