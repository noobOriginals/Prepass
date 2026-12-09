//! Quality lint engine (Phase 20) — the statement-shape checks that must be
//! surfaced BEFORE publish and curation ("bad shapes must not publish /
//! submit").
//!
//! # Where it runs
//!
//!   * **Blocking on publish + curation-submit** — error-severity findings
//!     400 the request ([`crate::error::ApiError::LintRejected`], which
//!     carries the structured findings); warnings pass (documented split:
//!     errors are shapes that break the statement, warnings are quality
//!     signals).
//!   * **On demand** — `GET /api/author/statements/{slug}/lint` returns the
//!     full report (both severities).
//!   * **Client mirror** — apps/web/src/lib/lint.ts mirrors the same rules
//!     (and the same `code` vocabulary) for instant feedback in
//!     StatementForm; the server remains the authority. The one rule the
//!     client CANNOT mirror is `duplicate_title` (it needs the database).
//!
//! # Rule sources (centralized, no drift)
//!
//! The numeric bounds live in [`crate::validation`] (MAX_MD_LEN,
//! MAX_FILES_PER_SIDE, MAX_FILE_BYTES, MAX_TOTAL_FILE_BYTES, MAX_TIME_MS,
//! MAX_REFERENCE_SOLUTIONS) and the file-path rules are the shared
//! [`crate::validation::file_path_violation`] predicate — this engine checks
//! STORED statements against the same rules authoring-time validation
//! enforces, so a statement that was authored before a rule existed (or via
//! a future UI path) is still caught here. The harness memory ceiling comes
//! from config (same value authoring validation uses).
//!
//! # Reference-language rule (documented decision)
//!
//! Every reference solution's language MUST equal the statement language.
//! The current model has no multi-language allowance: the curation
//! auto-check (and the Phase 20 validation job) runs every solution through
//! the STATEMENT's language pipeline (worker `check.rs`), and curation
//! submit has rejected mismatched solutions since Phase 6. A mismatch is
//! therefore an ERROR here (it can never be checked correctly).

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use uuid::Uuid;

use crate::error::ApiError;
use crate::models::{
    ComparisonType, FileEntry, IoMode, Language, LintFinding, LintSeverity, ReferenceSolution,
};
use crate::state::AppState;
use crate::validation::{
    file_path_violation, MAX_FILES_PER_SIDE, MAX_FILE_BYTES, MAX_MD_LEN, MAX_REFERENCE_SOLUTIONS,
    MAX_TIME_MS, MAX_TOTAL_FILE_BYTES,
};

// ---------------------------------------------------------------- input

/// One subtask's lint-relevant slice (stored rows are mapped into this).
pub struct LintSubtask {
    pub position: i32,
    pub is_example: bool,
    pub weight: f64,
    pub io_mode: Option<IoMode>,
    pub input_text: Option<String>,
    pub input_files: Option<Vec<FileEntry>>,
    pub expected_output: Option<String>,
    pub expected_files: Option<Vec<FileEntry>>,
    pub time_target_ms: i32,
    pub time_limit_ms: i32,
    pub memory_limit_mb: i32,
    pub comparison: ComparisonType,
}

/// The statement slice the lint engine checks. Built from stored rows
/// ([`lint_stored_statement`]) — the client mirror builds the same shape
/// from the authoring draft.
pub struct LintInput<'a> {
    pub title: &'a str,
    pub statement_md: &'a str,
    pub language: Language,
    pub io_mode: IoMode,
    pub reference_solutions: &'a [ReferenceSolution],
    pub subtasks: &'a [LintSubtask],
    /// The harness-wide memory ceiling (config — the same bound
    /// authoring-time validation enforces).
    pub harness_memory_max_mb: i64,
    /// Resolved by the caller (DB): does ANOTHER statement carry the same
    /// title (case-insensitive exact match — see [`duplicate_title_exists`])?
    pub duplicate_title: bool,
}

// ---------------------------------------------------------------- engine

fn error(code: &str, message: impl Into<String>, position: Option<i32>) -> LintFinding {
    LintFinding {
        severity: LintSeverity::Error,
        code: code.to_string(),
        message: message.into(),
        subtask_position: position,
    }
}

fn warning(code: &str, message: impl Into<String>, position: Option<i32>) -> LintFinding {
    LintFinding {
        severity: LintSeverity::Warning,
        code: code.to_string(),
        message: message.into(),
        subtask_position: position,
    }
}

/// Run every lint rule over the input. PURE — no I/O (the DB-dependent
/// duplicate-title check is resolved by the caller into
/// [`LintInput::duplicate_title`]).
///
/// The `code` vocabulary is mirrored by the client lint engine
/// (apps/web/src/lib/lint.ts) — keep the two in sync.
pub fn lint_statement(input: &LintInput) -> Vec<LintFinding> {
    let mut findings = Vec::new();

    // ---- md bounds (the authoring bound, centralized in validation.rs) ----
    if input.statement_md.chars().count() > MAX_MD_LEN {
        findings.push(error(
            "statement_md_too_large",
            format!(
                "statement_md exceeds the {MAX_MD_LEN} character limit — shorten it before publishing"
            ),
            None,
        ));
    }

    // ---- duplicate title (caller-resolved; case-insensitive exact match) ----
    if input.duplicate_title {
        findings.push(error(
            "duplicate_title",
            "another statement already uses this title — titles must be unique (case-insensitive) so statements stay discoverable",
            None,
        ));
    }

    // ---- subtask-level rules ----
    let example_count = input.subtasks.iter().filter(|s| s.is_example).count();
    if example_count != 1 {
        findings.push(error(
            "example_count",
            format!(
                "exactly one subtask must be marked as the example (is_example = true) — found {example_count}"
            ),
            None,
        ));
    }

    for st in input.subtasks {
        let pos = st.position;
        let eff_io = st.io_mode.unwrap_or(input.io_mode);

        // -- limits coherence --
        if st.time_target_ms <= 0 || st.time_limit_ms <= 0 || st.memory_limit_mb <= 0 {
            findings.push(error(
                "subtask_nonpositive_limit",
                format!(
                    "subtask #{pos}: time_target_ms, time_limit_ms and memory_limit_mb must all be > 0"
                ),
                Some(pos),
            ));
        }
        if st.time_target_ms > st.time_limit_ms {
            findings.push(error(
                "subtask_time_coherence",
                format!(
                    "subtask #{pos}: time_target_ms ({}) must be <= time_limit_ms ({}) — the target is the score-curve knee, it cannot sit past the kill point",
                    st.time_target_ms, st.time_limit_ms
                ),
                Some(pos),
            ));
        }
        if st.time_limit_ms > MAX_TIME_MS {
            findings.push(error(
                "subtask_time_limit_too_large",
                format!("subtask #{pos}: time_limit_ms must be <= {MAX_TIME_MS} (1 hour)"),
                Some(pos),
            ));
        }
        if st.memory_limit_mb as i64 > input.harness_memory_max_mb {
            findings.push(error(
                "subtask_memory_too_large",
                format!(
                    "subtask #{pos}: memory_limit_mb ({}) exceeds the harness maximum ({})",
                    st.memory_limit_mb, input.harness_memory_max_mb
                ),
                Some(pos),
            ));
        }
        if !st.weight.is_finite() || st.weight <= 0.0 || st.weight > 100.0 {
            findings.push(error(
                "subtask_weight_out_of_bounds",
                format!("subtask #{pos}: weight must be between 0 and 100"),
                Some(pos),
            ));
        }

        // -- I/O-shape rules (mirror the authoring validation) --
        match eff_io {
            IoMode::Stdin => {
                if st.input_files.is_some() || st.expected_files.is_some() {
                    findings.push(error(
                        "stdin_files",
                        format!("subtask #{pos}: files are not allowed in stdin mode"),
                        Some(pos),
                    ));
                }
                if matches!(st.comparison, ComparisonType::FileDiff) {
                    findings.push(error(
                        "file_diff_in_stdin_mode",
                        format!("subtask #{pos}: file_diff is not valid in stdin mode"),
                        Some(pos),
                    ));
                }
            }
            IoMode::Files => {
                if st.input_text.is_some() || st.expected_output.is_some() {
                    findings.push(error(
                        "text_in_files_mode",
                        format!("subtask #{pos}: text output is not allowed in files mode"),
                        Some(pos),
                    ));
                }
                if !matches!(
                    st.comparison,
                    ComparisonType::FileDiff | ComparisonType::CustomEvaluator
                ) {
                    findings.push(error(
                        "files_comparison",
                        format!(
                            "subtask #{pos}: files mode requires file_diff or custom_evaluator comparison"
                        ),
                        Some(pos),
                    ));
                }
                lint_file_side(st.input_files.as_deref(), pos, "input_files", &mut findings);
                lint_file_side(
                    st.expected_files.as_deref(),
                    pos,
                    "expected_files",
                    &mut findings,
                );
            }
            IoMode::Both => {
                // Rejected at authoring since Phase 17; legacy rows could
                // carry it. The judge cannot stage it — fail closed.
                findings.push(error(
                    "io_mode_both",
                    format!("subtask #{pos}: io_mode 'both' is not supported"),
                    Some(pos),
                ));
            }
        }
    }

    // ---- reference solutions ----
    if input.reference_solutions.len() > MAX_REFERENCE_SOLUTIONS {
        findings.push(error(
            "too_many_reference_solutions",
            format!(
                "at most {MAX_REFERENCE_SOLUTIONS} reference solutions are allowed — found {}",
                input.reference_solutions.len()
            ),
            None,
        ));
    }
    if input.reference_solutions.is_empty() {
        findings.push(warning(
            "no_reference_solutions",
            "no reference solution yet — add at least one: validation and curation auto-check run them against every subtask",
            None,
        ));
    }
    for (i, sol) in input.reference_solutions.iter().enumerate() {
        if sol.source.trim().is_empty() {
            findings.push(error(
                "reference_solution_missing_source",
                format!(
                    "reference solution #{}: source is required (or remove the row)",
                    i + 1
                ),
                None,
            ));
        }
        if sol.language != input.language {
            findings.push(error(
                "reference_language_mismatch",
                format!(
                    "reference solution #{} uses '{}' but the statement language is '{}' — the auto-check and validation run every solution in the statement's language",
                    i + 1,
                    sol.language,
                    input.language
                ),
                None,
            ));
        }
    }
    // Exact duplicates (same language + source) — allowed by the model
    // (solutions carry no identity) but almost always a copy-paste slip.
    let mut seen: Vec<(Language, &str)> = Vec::new();
    let mut duplicated = false;
    for sol in input.reference_solutions {
        let key = (sol.language, sol.source.as_str());
        if seen.contains(&key) {
            duplicated = true;
            break;
        }
        seen.push(key);
    }
    if duplicated {
        findings.push(warning(
            "duplicate_reference_solution",
            "two reference solutions are identical (same language and source) — remove the duplicate unless it is deliberate",
            None,
        ));
    }

    findings
}

/// One side's (input_files / expected_files) payload check — mirrors
/// validation.rs `validate_file_side` as findings instead of errors.
fn lint_file_side(
    files: Option<&[FileEntry]>,
    pos: i32,
    label: &str,
    findings: &mut Vec<LintFinding>,
) {
    let Some(files) = files else {
        findings.push(error(
            "files_mode_payload",
            format!("subtask #{pos}: files mode requires {label}"),
            Some(pos),
        ));
        return;
    };
    if files.is_empty() {
        findings.push(error(
            "files_mode_payload",
            format!("subtask #{pos}: {label} must not be empty"),
            Some(pos),
        ));
        return;
    }
    if files.len() > MAX_FILES_PER_SIDE {
        findings.push(error(
            "files_count",
            format!(
                "subtask #{pos}: {label} has {} files — at most {MAX_FILES_PER_SIDE} per side",
                files.len()
            ),
            Some(pos),
        ));
    }
    let mut total_bytes: usize = 0;
    for f in files {
        if let Some(why) = file_path_violation(&f.path) {
            findings.push(error(
                "files_path",
                format!("subtask #{pos}: {label}: path '{}': {why}", f.path),
                Some(pos),
            ));
        }
        let bytes = match BASE64.decode(f.content_b64.as_bytes()) {
            Ok(b) => b,
            Err(_) => {
                findings.push(error(
                    "file_content_invalid",
                    format!(
                        "subtask #{pos}: {label}: path '{}': content_b64 is not valid base64",
                        f.path
                    ),
                    Some(pos),
                ));
                continue;
            }
        };
        if bytes.is_empty() {
            findings.push(error(
                "file_content_invalid",
                format!(
                    "subtask #{pos}: {label}: path '{}': content must not be empty",
                    f.path
                ),
                Some(pos),
            ));
            continue;
        }
        if bytes.len() > MAX_FILE_BYTES {
            findings.push(error(
                "file_too_large",
                format!(
                    "subtask #{pos}: {label}: path '{}': too large (max {MAX_FILE_BYTES} bytes)",
                    f.path
                ),
                Some(pos),
            ));
        }
        total_bytes += bytes.len();
    }
    if total_bytes > MAX_TOTAL_FILE_BYTES {
        findings.push(error(
            "files_total_too_large",
            format!("subtask #{pos}: {label}: total size must be <= {MAX_TOTAL_FILE_BYTES} bytes"),
            Some(pos),
        ));
    }
}

// ---------------------------------------------------------------- DB loader

#[derive(sqlx::FromRow)]
struct LintStatementRow {
    title: String,
    statement_md: String,
    language: Language,
    io_mode: IoMode,
    reference_solutions: serde_json::Value,
}

#[derive(sqlx::FromRow)]
struct LintSubtaskRow {
    position: i32,
    weight: f64,
    is_example: bool,
    io_mode: Option<IoMode>,
    input_text: Option<String>,
    input_files: Option<serde_json::Value>,
    expected_output: Option<String>,
    expected_files: Option<serde_json::Value>,
    time_target_ms: i32,
    time_limit_ms: i32,
    memory_limit_mb: i32,
    comparison: ComparisonType,
}

/// Does ANOTHER statement (id <> `statement_id`) carry the same title?
///
/// RULE (documented): case-INSENSITIVE EXACT match — `lower(title) =
/// lower($1)`, not ILIKE with wildcards: a title containing `%` or `_`
/// would otherwise match unrelated titles through ILIKE's pattern
/// semantics. Whitespace is NOT normalized (titles are stored trimmed by
/// authoring validation already).
pub async fn duplicate_title_exists(
    state: &AppState,
    statement_id: Uuid,
    title: &str,
) -> Result<bool, ApiError> {
    let exists: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM statements WHERE lower(title) = lower($1) AND id <> $2 LIMIT 1",
    )
    .bind(title)
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?;
    Ok(exists.is_some())
}

/// Lint the STORED statement (current subtasks) — the publish /
/// curation-submit gate and the on-demand endpoint both use this.
pub async fn lint_stored_statement(
    state: &AppState,
    statement_id: Uuid,
) -> Result<Vec<LintFinding>, ApiError> {
    let row = sqlx::query_as::<_, LintStatementRow>(
        "SELECT title, statement_md, language, io_mode, reference_solutions \
         FROM statements WHERE id = $1",
    )
    .bind(statement_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(ApiError::internal)?
    .ok_or_else(|| ApiError::NotFound("statement not found".to_string()))?;

    let subtask_rows = sqlx::query_as::<_, LintSubtaskRow>(
        "SELECT position, weight, is_example, io_mode, input_text, input_files, \
                expected_output, expected_files, time_target_ms, time_limit_ms, \
                memory_limit_mb, comparison \
         FROM subtasks WHERE statement_id = $1 AND is_current = TRUE ORDER BY position ASC",
    )
    .bind(statement_id)
    .fetch_all(&state.pool)
    .await
    .map_err(ApiError::internal)?;

    let reference_solutions: Vec<ReferenceSolution> =
        serde_json::from_value(row.reference_solutions.clone())
            .map_err(|e| ApiError::internal(format!("reference_solutions jsonb: {e}")))?;

    let subtasks: Vec<LintSubtask> = subtask_rows
        .into_iter()
        .map(|r| LintSubtask {
            position: r.position,
            is_example: r.is_example,
            weight: r.weight,
            io_mode: r.io_mode,
            input_text: r.input_text,
            input_files: r
                .input_files
                .map(|v| serde_json::from_value(v).unwrap_or_default()),
            expected_output: r.expected_output,
            expected_files: r
                .expected_files
                .map(|v| serde_json::from_value(v).unwrap_or_default()),
            time_target_ms: r.time_target_ms,
            time_limit_ms: r.time_limit_ms,
            memory_limit_mb: r.memory_limit_mb,
            comparison: r.comparison,
        })
        .collect();

    let duplicate_title = duplicate_title_exists(state, statement_id, &row.title).await?;

    let input = LintInput {
        title: &row.title,
        statement_md: &row.statement_md,
        language: row.language,
        io_mode: row.io_mode,
        reference_solutions: &reference_solutions,
        subtasks: &subtasks,
        harness_memory_max_mb: state.config.harness_memory_max_mb,
        duplicate_title,
    };
    Ok(lint_statement(&input))
}

/// The error-severity findings (the blocking subset). Warnings never block.
pub fn blocking_findings(findings: &[LintFinding]) -> Vec<LintFinding> {
    findings
        .iter()
        .filter(|f| f.severity == LintSeverity::Error)
        .cloned()
        .collect()
}

/// Reject with [`ApiError::LintRejected`] when error-severity findings
/// exist — the publish / curation-submit gate. Warnings pass.
pub fn reject_if_blocked(findings: &[LintFinding]) -> Result<(), ApiError> {
    let blocking = blocking_findings(findings);
    if blocking.is_empty() {
        Ok(())
    } else {
        Err(ApiError::LintRejected(blocking))
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn subtask(position: i32, is_example: bool) -> LintSubtask {
        LintSubtask {
            position,
            is_example,
            weight: 1.0,
            io_mode: None,
            input_text: Some("in".to_string()),
            input_files: None,
            expected_output: Some("out".to_string()),
            expected_files: None,
            time_target_ms: 100,
            time_limit_ms: 500,
            memory_limit_mb: 256,
            comparison: ComparisonType::Exact,
        }
    }

    fn input<'a>(
        title: &'a str,
        language: Language,
        io_mode: IoMode,
        solutions: &'a [ReferenceSolution],
        subtasks: &'a [LintSubtask],
        duplicate_title: bool,
    ) -> LintInput<'a> {
        LintInput {
            title,
            statement_md: "# t",
            language,
            io_mode,
            reference_solutions: solutions,
            subtasks,
            harness_memory_max_mb: 2048,
            duplicate_title,
        }
    }

    fn sol(language: Language, source: &str) -> ReferenceSolution {
        ReferenceSolution {
            language,
            source: source.to_string(),
        }
    }

    fn codes(findings: &[LintFinding]) -> Vec<&str> {
        findings.iter().map(|f| f.code.as_str()).collect()
    }

    #[test]
    fn clean_statement_has_no_findings() {
        let solutions = [sol(Language::Python, "print(1)")];
        let subtasks = [subtask(0, true), subtask(1, false)];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &solutions,
            &subtasks,
            false,
        ));
        assert!(findings.is_empty(), "unexpected: {findings:?}");
    }

    #[test]
    fn limits_coherence_findings() {
        let solutions = [sol(Language::Python, "print(1)")];
        let mut st = subtask(0, true);
        st.time_target_ms = 900; // > limit 500
        st.memory_limit_mb = 4096; // > harness 2048
        st.weight = 0.0;
        let subtasks = [st, subtask(1, false)];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &solutions,
            &subtasks,
            false,
        ));
        let c = codes(&findings);
        assert!(c.contains(&"subtask_time_coherence"));
        assert!(c.contains(&"subtask_memory_too_large"));
        assert!(c.contains(&"subtask_weight_out_of_bounds"));
        assert!(findings.iter().all(|f| f.severity == LintSeverity::Error));
    }

    #[test]
    fn example_count_and_duplicate_title_and_md_bounds() {
        let solutions = [sol(Language::Python, "print(1)")];
        // Zero examples.
        let subtasks = [subtask(0, false), subtask(1, false)];
        let big_md = "x".repeat(MAX_MD_LEN + 1);
        let mut inp = input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &solutions,
            &subtasks,
            true,
        );
        inp.statement_md = &big_md;
        let findings = lint_statement(&inp);
        let c = codes(&findings);
        assert!(c.contains(&"example_count"));
        assert!(c.contains(&"duplicate_title"));
        assert!(c.contains(&"statement_md_too_large"));
    }

    #[test]
    fn files_mode_shape_findings() {
        let solutions = [sol(Language::Python, "print(1)")];
        let mut st = subtask(0, true);
        st.io_mode = Some(IoMode::Files);
        st.comparison = ComparisonType::Exact; // wrong for files mode
        st.input_text = Some("leak".to_string()); // text in files mode
        st.input_files = None; // missing payload
        st.expected_files = Some(vec![FileEntry {
            path: "../escape".to_string(),
            content_b64: "aGk=".to_string(),
        }]);
        let subtasks = [st];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Files,
            &solutions,
            &subtasks,
            false,
        ));
        let c = codes(&findings);
        assert!(c.contains(&"files_mode_payload"));
        assert!(c.contains(&"files_comparison"));
        assert!(c.contains(&"text_in_files_mode"));
        assert!(c.contains(&"files_path"));
    }

    #[test]
    fn stdin_mode_rejects_files_and_file_diff() {
        let solutions = [sol(Language::Python, "print(1)")];
        let mut st = subtask(0, true);
        st.input_files = Some(vec![FileEntry {
            path: "a.txt".to_string(),
            content_b64: "aGk=".to_string(),
        }]);
        st.comparison = ComparisonType::FileDiff;
        let subtasks = [st];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &solutions,
            &subtasks,
            false,
        ));
        let c = codes(&findings);
        assert!(c.contains(&"stdin_files"));
        assert!(c.contains(&"file_diff_in_stdin_mode"));
    }

    #[test]
    fn reference_language_mismatch_is_an_error() {
        let solutions = [sol(Language::Cpp, "int main() {}")];
        let subtasks = [subtask(0, true), subtask(1, false)];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &solutions,
            &subtasks,
            false,
        ));
        let f = findings
            .iter()
            .find(|f| f.code == "reference_language_mismatch")
            .expect("mismatch finding");
        assert_eq!(f.severity, LintSeverity::Error);
        assert!(f.message.contains("cpp"));
        assert!(f.message.contains("python"));
    }

    #[test]
    fn reference_solution_warnings() {
        let subtasks = [subtask(0, true), subtask(1, false)];
        // No solutions → warning (not an error).
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &[],
            &subtasks,
            false,
        ));
        assert_eq!(codes(&findings), vec!["no_reference_solutions"]);
        assert_eq!(findings[0].severity, LintSeverity::Warning);

        // Exact duplicates → warning; empty source → error; >5 → error.
        let solutions = [
            sol(Language::Python, "print(1)"),
            sol(Language::Python, "print(1)"),
        ];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &solutions,
            &subtasks,
            false,
        ));
        assert!(codes(&findings).contains(&"duplicate_reference_solution"));

        let six: Vec<ReferenceSolution> = (0..6)
            .map(|i| sol(Language::Python, &format!("print({i})")))
            .collect();
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &six,
            &subtasks,
            false,
        ));
        assert!(codes(&findings).contains(&"too_many_reference_solutions"));
    }

    #[test]
    fn blocking_split_errors_block_warnings_pass() {
        let subtasks = [subtask(0, true), subtask(1, false)];
        // Warning-only → no blocking findings.
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &[],
            &subtasks,
            false,
        ));
        assert!(blocking_findings(&findings).is_empty());
        assert!(reject_if_blocked(&findings).is_ok());

        // One error → blocking.
        let mut bad = subtask(0, true);
        bad.time_target_ms = 900;
        let subtasks = [bad, subtask(1, false)];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Stdin,
            &[],
            &subtasks,
            false,
        ));
        assert_eq!(blocking_findings(&findings).len(), 1);
        assert!(reject_if_blocked(&findings).is_err());
    }

    #[test]
    fn file_size_and_count_findings() {
        let solutions = [sol(Language::Python, "print(1)")];
        let big_content = BASE64.encode(vec![0u8; MAX_FILE_BYTES + 1]);
        let mut st = subtask(0, true);
        st.io_mode = Some(IoMode::Files);
        st.comparison = ComparisonType::FileDiff;
        st.input_text = None;
        st.expected_output = None;
        st.input_files = Some(vec![FileEntry {
            path: "big.bin".to_string(),
            content_b64: big_content,
        }]);
        st.expected_files = Some(vec![FileEntry {
            path: "out.txt".to_string(),
            content_b64: "aGk=".to_string(),
        }]);
        let subtasks = [st];
        let findings = lint_statement(&input(
            "T",
            Language::Python,
            IoMode::Files,
            &solutions,
            &subtasks,
            false,
        ));
        assert!(codes(&findings).contains(&"file_too_large"));
    }

    #[test]
    fn path_rules_match_the_authoring_validation() {
        // The shared predicate — the same strings validation.rs produces.
        assert!(file_path_violation("ok/path.txt").is_none());
        assert!(file_path_violation("../escape").is_some());
        assert!(file_path_violation("/absolute").is_some());
        assert!(file_path_violation("win\\path").is_some());
        assert!(file_path_violation("empty/").is_some());
        assert!(file_path_violation("bad name.txt").is_some());
        // validate_file_path (authoring) wraps the same predicate — its
        // error message shape is pinned by the statements API tests.
    }
}
