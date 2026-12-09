//! Statement revisions (Phase 19): snapshots, the change-summary engine and
//! the write helpers used by the statement/curation handlers.
//!
//! # Model
//!
//! Every recorded version of a statement's CONTENT is one append-only
//! `statement_revisions` row (migration 0008):
//!
//!   * **Creation baseline** — `POST /api/statements` writes revision 1 in
//!     the create transaction, so the FIRST edit is diffable against the
//!     initial state. (Decision: yes to a creation baseline — without it the
//!     first edit's change summary would have no predecessor and would have
//!     to degrade; the acceptance criterion "every edit creates a revision"
//!     still holds, edits simply append revision 2, 3, …)
//!   * **Every edit appends** — the Phase 17 supersede transaction writes
//!     revision `MAX(revision_no) + 1` atomically with the edit (the unique
//!     index on (statement_id, revision_no) is the race backstop).
//!   * **Backfill** — migration 0008 snapshots every pre-existing statement
//!     as revision 1, so "every statement has at least one revision" holds
//!     uniformly.
//!
//! # Snapshot content (and what is NOT in it)
//!
//! The snapshot carries the full content the review needs: title,
//! statement_md, language, io_mode, reference_solutions + a subtasks array
//! (position, is_example, weight, io_mode override, input/expected
//! text+files, time/memory limits, comparison spec incl. tolerance and
//! evaluator source/args).
//!
//! Lifecycle fields are **deliberately excluded** (Phase 18 reviewer
//! handoff, stated explicitly per its requirement): no `status`, `category`,
//! `curation_status`, `closed_by/closed_at/closed_reason`. Revisions record
//! CONTENT edits only — unpublish/close/reopen create NO revisions, and an
//! edit made while a statement is closed persists through a reopen and shows
//! up in the content diffs. A lifecycle transition must never land in a
//! content diff. `hidden` is excluded too — it is derived
//! (`hidden = NOT is_example`, a DB constraint).
//!
//! # Hidden-data rule
//!
//! Snapshots contain hidden-subtask inputs/expected outputs — the revision
//! endpoints are author/curator-gated ONLY (same exposure class as the
//! curation review payload). No public endpoint ever reads this table.
//!
//! # Diff heuristics (documented decisions)
//!
//!   * **Markdown diff** — line-level, computed with the `similar` crate
//!     (Myers-style; hand-rolling a correct line diff for arbitrary
//!     markdown — up to the 200 KiB validation bound — is the "hairy" case
//!     the Phase 19 spec flags, so the well-maintained crate was preferred).
//!     Output is STRUCTURED (`DiffLine { kind, text }`), never rendered
//!     HTML; the frontend paints the lines.
//!   * **Subtask matching** — by POSITION within the statement. Phase 17
//!     restarts positions at 0 on every edit, so position is the stable
//!     index; content matching was rejected because content is exactly what
//!     the diff measures (a changed subtask would never match itself).
//!     Positions present only in the old revision are REMOVED, only in the
//!     new one ADDED, and positions present in both are compared
//!     field-by-field (MODIFIED when any field differs).
//!   * **Reference-solution matching** — CONTENT-AWARE (Phase 20 revisit of
//!     the Phase 19 language pairing; the Phase 19 handoff flagged it for
//!     multi-reference-solution authoring). Solutions carry no stable id,
//!     so pairing runs in two passes: (1) solutions identical on both sides
//!     (same language AND source) pair as UNCHANGED — a verbatim solution is
//!     the same solution, so reordering the list or editing other solutions
//!     can no longer mis-pair duplicates (the old first-occurrence-per-
//!     language heuristic mis-paired same-language lists: old=[A,B],
//!     new=[B] reported "changed A→B + removed B" instead of "removed A, B
//!     unchanged"); (2) the remainder pair by language (first occurrence per
//!     language) → CHANGED; unpaired new → ADDED; unpaired old → REMOVED.
//!     Stable solution identity (an id column) was the alternative and was
//!     rejected for this phase: it would need a model + migration change,
//!     and content pairing fixes the mis-pairing cases without one.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::json;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::error::ApiError;
use crate::models::{
    DiffLine, DiffLineKind, FieldChange, ReferenceSolution, ReferenceSolutionChange,
    ReferenceSolutionChangeKind, RevisionChangeSummary, RevisionSnapshot, RevisionSubtask,
    SubtaskChange, SubtaskChangeKind,
};
use crate::validation::ValidatedStatement;

// ---------------------------------------------------------------- snapshot build

/// Build the content snapshot for a validated statement (create or edit).
/// Lifecycle fields are deliberately absent — see the module docs.
pub(crate) fn build_snapshot(validated: &ValidatedStatement) -> RevisionSnapshot {
    RevisionSnapshot {
        title: validated.title.clone(),
        statement_md: validated.statement_md.clone(),
        language: validated.language,
        io_mode: validated.io_mode,
        reference_solutions: validated.reference_solutions.clone(),
        subtasks: validated
            .subtasks
            .iter()
            .map(|s| RevisionSubtask {
                position: s.position,
                is_example: s.is_example,
                weight: s.weight,
                io_mode: s.io_mode,
                input_text: s.input_text.clone(),
                input_files: s.input_files.clone(),
                expected_output: s.expected_output.clone(),
                expected_files: s.expected_files.clone(),
                time_target_ms: s.time_target_ms,
                time_limit_ms: s.time_limit_ms,
                memory_limit_mb: s.memory_limit_mb,
                comparison: s.comparison,
                tolerance: s.tolerance,
                evaluator_source: s.evaluator_source.clone(),
                evaluator_args: s.evaluator_args.clone(),
            })
            .collect(),
    }
}

// ---------------------------------------------------------------- write helpers

/// Append a revision inside the caller's transaction (atomic with the edit
/// it records). Returns the new revision number.
///
/// The number is `MAX(revision_no) + 1` computed in-SQL; the unique index
/// on (statement_id, revision_no) is the backstop for a concurrent-edit
/// race (the supersede transaction's row locks already serialize edits in
/// practice — a 23505 here surfaces as a clear 409, never corrupt data).
pub(crate) async fn insert_revision(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    statement_id: Uuid,
    author_id: Uuid,
    snapshot: &RevisionSnapshot,
) -> Result<i32, ApiError> {
    let snapshot_json = serde_json::to_value(snapshot).map_err(ApiError::internal)?;
    let revision_no: i32 = sqlx::query_scalar(
        "INSERT INTO statement_revisions (statement_id, revision_no, author_id, snapshot)
         VALUES ($1,
                 COALESCE((SELECT MAX(revision_no) FROM statement_revisions WHERE statement_id = $1), 0) + 1,
                 $2, $3)
         RETURNING revision_no",
    )
    .bind(statement_id)
    .bind(author_id)
    .bind(snapshot_json)
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(db) = &e {
            if db.code().as_deref() == Some("23505") {
                return ApiError::Conflict(
                    "the statement was edited concurrently — please retry".to_string(),
                );
            }
        }
        ApiError::internal(e)
    })?;
    Ok(revision_no)
}

// ---------------------------------------------------------------- diff engine

/// Split into lines for diffing: no trailing-newline artifacts (a trailing
/// `\n` is a terminator, not an extra empty line), `\r` stripped (line-ending
/// normalization — statement_md is trimmed at validation, so both are
/// defensive).
fn split_lines(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// Line-level markdown diff (old → new), structured: one entry per line with
/// kind added/removed/unchanged. `text` carries the line WITHOUT its trailing
/// newline (the frontend re-renders line by line). Lines are compared
/// newline-free, so appending a line does not mark the previous last line
/// (which gains a terminator) as changed.
pub fn diff_markdown(old: &str, new: &str) -> Vec<DiffLine> {
    use similar::TextDiff;

    let old_lines = split_lines(old);
    let new_lines = split_lines(new);
    let diff = TextDiff::from_slices(&old_lines, &new_lines);
    diff.iter_all_changes()
        .map(|change| {
            let kind = match change.tag() {
                similar::ChangeTag::Delete => DiffLineKind::Removed,
                similar::ChangeTag::Insert => DiffLineKind::Added,
                similar::ChangeTag::Equal => DiffLineKind::Unchanged,
            };
            DiffLine {
                kind,
                text: change.value().trim_end_matches('\r').to_string(),
            }
        })
        .collect()
}

/// Field-level comparison of two subtask snapshots. Returns one FieldChange
/// per differing field, in a stable order. `Value::Null` on either side
/// represents an SQL NULL (e.g. `tolerance` for an exact comparison).
fn subtask_field_changes(old: &RevisionSubtask, new: &RevisionSubtask) -> Vec<FieldChange> {
    let mut out = Vec::new();
    let push = |field: &str,
                old: serde_json::Value,
                new: serde_json::Value,
                out: &mut Vec<FieldChange>| {
        if old != new {
            out.push(FieldChange {
                field: field.to_string(),
                old: Some(old),
                new: Some(new),
            });
        }
    };

    push(
        "is_example",
        json!(old.is_example),
        json!(new.is_example),
        &mut out,
    );
    push("weight", json!(old.weight), json!(new.weight), &mut out);
    push("io_mode", json!(old.io_mode), json!(new.io_mode), &mut out);
    push(
        "input_text",
        json!(old.input_text),
        json!(new.input_text),
        &mut out,
    );
    push(
        "input_files",
        json!(old.input_files),
        json!(new.input_files),
        &mut out,
    );
    push(
        "expected_output",
        json!(old.expected_output),
        json!(new.expected_output),
        &mut out,
    );
    push(
        "expected_files",
        json!(old.expected_files),
        json!(new.expected_files),
        &mut out,
    );
    push(
        "time_target_ms",
        json!(old.time_target_ms),
        json!(new.time_target_ms),
        &mut out,
    );
    push(
        "time_limit_ms",
        json!(old.time_limit_ms),
        json!(new.time_limit_ms),
        &mut out,
    );
    push(
        "memory_limit_mb",
        json!(old.memory_limit_mb),
        json!(new.memory_limit_mb),
        &mut out,
    );
    push(
        "comparison",
        json!(old.comparison),
        json!(new.comparison),
        &mut out,
    );
    push(
        "tolerance",
        json!(old.tolerance),
        json!(new.tolerance),
        &mut out,
    );
    push(
        "evaluator_source",
        json!(old.evaluator_source),
        json!(new.evaluator_source),
        &mut out,
    );
    push(
        "evaluator_args",
        json!(old.evaluator_args),
        json!(new.evaluator_args),
        &mut out,
    );
    out
}

/// Subtask changes between two snapshots — matched by POSITION (see the
/// module docs for the heuristic). Ordered by position.
pub fn diff_subtasks(old: &[RevisionSubtask], new: &[RevisionSubtask]) -> Vec<SubtaskChange> {
    let positions: Vec<i32> = old
        .iter()
        .chain(new.iter())
        .map(|s| s.position)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut positions = positions;
    positions.sort_unstable();

    positions
        .into_iter()
        .filter_map(|position| {
            let o = old.iter().find(|s| s.position == position);
            let n = new.iter().find(|s| s.position == position);
            match (o, n) {
                (None, Some(_)) => Some(SubtaskChange {
                    position,
                    kind: SubtaskChangeKind::Added,
                    fields: Vec::new(),
                }),
                (Some(_), None) => Some(SubtaskChange {
                    position,
                    kind: SubtaskChangeKind::Removed,
                    fields: Vec::new(),
                }),
                (Some(o), Some(n)) => {
                    let fields = subtask_field_changes(o, n);
                    if fields.is_empty() {
                        None
                    } else {
                        Some(SubtaskChange {
                            position,
                            kind: SubtaskChangeKind::Modified,
                            fields,
                        })
                    }
                }
                (None, None) => None,
            }
        })
        .collect()
}

/// Reference-solution changes — CONTENT-AWARE pairing (Phase 20 revisit of
/// the Phase 19 heuristic; see the module docs).
///
/// Pass 1 pairs solutions that are identical on both sides (same language
/// AND source): a verbatim solution IS the same solution, so reordering the
/// list or editing other solutions no longer mis-pairs duplicates. Pass 2
/// pairs the remainder by language (first occurrence per language) →
/// changed; unpaired new → added; unpaired old → removed.
///
/// Output order: changed, added, removed.
pub fn diff_reference_solutions(
    old: &[ReferenceSolution],
    new: &[ReferenceSolution],
) -> Vec<ReferenceSolutionChange> {
    // Pass 1 — exact-content pairing (language + source). O(old × new) with
    // ≤5 solutions per side (the authoring bound), so the quadratic scan is
    // trivial and the pairing stays deterministic (first unpaired match).
    let mut paired_old = vec![false; old.len()];
    let mut paired_new = vec![false; new.len()];
    for (ni, nsol) in new.iter().enumerate() {
        for (oi, osol) in old.iter().enumerate() {
            if !paired_old[oi] && osol.language == nsol.language && osol.source == nsol.source {
                paired_old[oi] = true;
                paired_new[ni] = true;
                break;
            }
        }
    }

    // Pass 2 — the remainder pair by language (first occurrence per
    // language), the Phase 19 heuristic restricted to unpaired solutions.
    let mut queues: HashMap<crate::models::Language, VecDeque<usize>> = HashMap::new();
    for (idx, sol) in old.iter().enumerate() {
        if !paired_old[idx] {
            queues.entry(sol.language).or_default().push_back(idx);
        }
    }

    let mut changed = Vec::new();
    let mut added = Vec::new();
    for (ni, sol) in new.iter().enumerate() {
        if paired_new[ni] {
            continue; // pass 1 — verbatim, unchanged
        }
        if let Some(old_idx) = queues.get_mut(&sol.language).and_then(|q| q.pop_front()) {
            paired_old[old_idx] = true;
            changed.push(ReferenceSolutionChange {
                kind: ReferenceSolutionChangeKind::Changed,
                language: sol.language,
                old_source: Some(old[old_idx].source.clone()),
                new_source: Some(sol.source.clone()),
            });
        } else {
            added.push(ReferenceSolutionChange {
                kind: ReferenceSolutionChangeKind::Added,
                language: sol.language,
                old_source: None,
                new_source: Some(sol.source.clone()),
            });
        }
    }

    let mut removed = Vec::new();
    for (idx, sol) in old.iter().enumerate() {
        if !paired_old[idx] {
            removed.push(ReferenceSolutionChange {
                kind: ReferenceSolutionChangeKind::Removed,
                language: sol.language,
                old_source: Some(sol.source.clone()),
                new_source: None,
            });
        }
    }

    let mut out = changed;
    out.append(&mut added);
    out.append(&mut removed);
    out
}

fn plural(n: usize, singular: &str) -> String {
    if n == 1 {
        singular.to_string()
    } else {
        format!("{singular}s")
    }
}

/// The full server-computed change summary between two snapshots (the
/// headline for the list, the structured payload for the detail view).
pub fn change_summary(old: &RevisionSnapshot, new: &RevisionSnapshot) -> RevisionChangeSummary {
    let title_changed = old.title != new.title;
    let statement_md_changed = old.statement_md != new.statement_md;
    let language_changed = old.language != new.language;
    let io_mode_changed = old.io_mode != new.io_mode;

    let mut statement_field_changes = Vec::new();
    if title_changed {
        statement_field_changes.push(FieldChange {
            field: "title".to_string(),
            old: Some(json!(old.title)),
            new: Some(json!(new.title)),
        });
    }
    if language_changed {
        statement_field_changes.push(FieldChange {
            field: "language".to_string(),
            old: Some(json!(old.language)),
            new: Some(json!(new.language)),
        });
    }
    if io_mode_changed {
        statement_field_changes.push(FieldChange {
            field: "io_mode".to_string(),
            old: Some(json!(old.io_mode)),
            new: Some(json!(new.io_mode)),
        });
    }
    // statement_md is deliberately NOT in statement_field_changes — its
    // old/new would double the payload; md_diff carries it.

    let md_diff = if statement_md_changed {
        diff_markdown(&old.statement_md, &new.statement_md)
    } else {
        Vec::new()
    };

    let subtask_changes = diff_subtasks(&old.subtasks, &new.subtasks);
    let subtasks_added = subtask_changes
        .iter()
        .filter(|c| c.kind == SubtaskChangeKind::Added)
        .count();
    let subtasks_removed = subtask_changes
        .iter()
        .filter(|c| c.kind == SubtaskChangeKind::Removed)
        .count();
    let subtasks_modified = subtask_changes
        .iter()
        .filter(|c| c.kind == SubtaskChangeKind::Modified)
        .count();
    let subtask_field_changes: usize = subtask_changes.iter().map(|c| c.fields.len()).sum();

    let reference_solution_changes =
        diff_reference_solutions(&old.reference_solutions, &new.reference_solutions);
    let ref_changed = reference_solution_changes
        .iter()
        .filter(|c| c.kind == ReferenceSolutionChangeKind::Changed)
        .count();
    let ref_added = reference_solution_changes
        .iter()
        .filter(|c| c.kind == ReferenceSolutionChangeKind::Added)
        .count();
    let ref_removed = reference_solution_changes
        .iter()
        .filter(|c| c.kind == ReferenceSolutionChangeKind::Removed)
        .count();

    // Headline parts, in a stable order — e.g.
    // "1 statement field changed, 1 subtask added".
    let mut parts: Vec<String> = Vec::new();
    let statement_fields = usize::from(title_changed)
        + usize::from(statement_md_changed)
        + usize::from(language_changed)
        + usize::from(io_mode_changed);
    if statement_fields > 0 {
        parts.push(format!(
            "{statement_fields} statement {} changed",
            plural(statement_fields, "field")
        ));
    }
    if subtasks_added > 0 {
        parts.push(format!(
            "{subtasks_added} subtask{} added",
            plural(subtasks_added, "")
        ));
    }
    if subtasks_removed > 0 {
        parts.push(format!(
            "{subtasks_removed} subtask{} removed",
            plural(subtasks_removed, "")
        ));
    }
    if subtasks_modified > 0 {
        parts.push(format!(
            "{subtasks_modified} subtask{} changed",
            plural(subtasks_modified, "")
        ));
    }
    if subtask_field_changes > 0 {
        parts.push(format!(
            "{subtask_field_changes} subtask {} changed",
            plural(subtask_field_changes, "field")
        ));
    }
    if ref_changed > 0 {
        parts.push(format!(
            "{ref_changed} reference {} changed",
            plural(ref_changed, "solution")
        ));
    }
    if ref_added > 0 {
        parts.push(format!(
            "{ref_added} reference {} added",
            plural(ref_added, "solution")
        ));
    }
    if ref_removed > 0 {
        parts.push(format!(
            "{ref_removed} reference {} removed",
            plural(ref_removed, "solution")
        ));
    }

    RevisionChangeSummary {
        headline: parts.join(", "),
        title_changed,
        statement_md_changed,
        language_changed,
        io_mode_changed,
        statement_field_changes,
        md_diff,
        subtask_changes,
        subtasks_added,
        subtasks_removed,
        subtasks_modified,
        subtask_field_changes,
        reference_solution_changes,
    }
}

// Row type for reading revision snapshots back out of the DB. The snapshot
// decodes straight into the typed DTO via SqlxJson — a malformed legacy row
// fails loudly (the query errors → 500) instead of silently degrading.
#[derive(sqlx::FromRow)]
pub(crate) struct RevisionRow {
    pub revision_no: i32,
    pub author_id: Uuid,
    pub author_handle: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub snapshot: SqlxJson<RevisionSnapshot>,
}

// ---------------------------------------------------------------- unit tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ComparisonType, IoMode, Language};

    fn subtask(position: i32, is_example: bool, expected: &str) -> RevisionSubtask {
        RevisionSubtask {
            position,
            is_example,
            weight: 1.0,
            io_mode: None,
            input_text: Some(format!("in-{position}")),
            input_files: None,
            expected_output: Some(expected.to_string()),
            expected_files: None,
            time_target_ms: 100,
            time_limit_ms: 500,
            memory_limit_mb: 256,
            comparison: ComparisonType::Exact,
            tolerance: None,
            evaluator_source: None,
            evaluator_args: None,
        }
    }

    fn snapshot(md: &str, subtasks: Vec<RevisionSubtask>) -> RevisionSnapshot {
        RevisionSnapshot {
            title: "T".to_string(),
            statement_md: md.to_string(),
            language: Language::Python,
            io_mode: IoMode::Stdin,
            reference_solutions: Vec::new(),
            subtasks,
        }
    }

    #[test]
    fn markdown_diff_is_structured_added_removed_unchanged() {
        let old = "line one\nline two\nline three";
        let new = "line one\nline two changed\nline three\nline four";
        let diff = diff_markdown(old, new);

        let kinds: Vec<_> = diff.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                DiffLineKind::Unchanged,
                DiffLineKind::Removed,
                DiffLineKind::Added,
                DiffLineKind::Unchanged,
                DiffLineKind::Added,
            ]
        );
        let texts: Vec<_> = diff.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts[0], "line one");
        assert_eq!(texts[1], "line two");
        assert_eq!(texts[2], "line two changed");
        assert_eq!(texts[3], "line three");
        assert_eq!(texts[4], "line four");
        // No line carries a trailing newline.
        assert!(diff.iter().all(|l| !l.text.ends_with('\n')));
    }

    #[test]
    fn markdown_diff_edge_cases() {
        assert!(diff_markdown("", "").is_empty());
        // Removing everything → only removed lines; adding to empty → only
        // added lines.
        let removed = diff_markdown("a\nb", "");
        assert!(!removed.is_empty());
        assert!(removed.iter().all(|l| l.kind == DiffLineKind::Removed));
        let added = diff_markdown("", "a\nb");
        assert!(!added.is_empty());
        assert!(added.iter().all(|l| l.kind == DiffLineKind::Added));
        // Identical text → all unchanged.
        let same = diff_markdown("x\ny", "x\ny");
        assert!(same.iter().all(|l| l.kind == DiffLineKind::Unchanged));
        // Appending a line must not mark the previous last line as changed
        // (it only gains a terminator — lines are compared newline-free).
        let appended = diff_markdown("a\nb", "a\nb\nc");
        assert_eq!(
            appended
                .iter()
                .filter(|l| l.kind == DiffLineKind::Unchanged)
                .count(),
            2
        );
        assert_eq!(
            appended
                .iter()
                .filter(|l| l.kind == DiffLineKind::Added)
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>(),
            vec!["c"]
        );
    }

    #[test]
    fn subtasks_match_by_position_added_removed_modified() {
        let old = vec![
            subtask(0, true, "e"),
            subtask(1, false, "a"),
            subtask(2, false, "b"),
        ];

        // Edit: position 1 keeps its slot but changes expected output;
        // position 2 is replaced by new content (same position, different
        // fields → MODIFIED — position is the stable index, content moved);
        // a fourth subtask is appended → ADDED.
        let mut new = old.clone();
        new[1].expected_output = Some("a-prime".to_string());
        new[2].expected_output = Some("c".to_string());
        new.push(subtask(3, false, "d"));

        let changes = diff_subtasks(&old, &new);
        assert_eq!(changes.len(), 3);

        assert_eq!(changes[0].position, 1);
        assert_eq!(changes[0].kind, SubtaskChangeKind::Modified);
        assert_eq!(changes[0].fields.len(), 1);
        assert_eq!(changes[0].fields[0].field, "expected_output");
        assert_eq!(changes[0].fields[0].old, Some(serde_json::json!("a")));
        assert_eq!(changes[0].fields[0].new, Some(serde_json::json!("a-prime")));

        assert_eq!(changes[1].position, 2);
        assert_eq!(changes[1].kind, SubtaskChangeKind::Modified);

        assert_eq!(changes[2].position, 3);
        assert_eq!(changes[2].kind, SubtaskChangeKind::Added);
        assert!(changes[2].fields.is_empty());
    }

    #[test]
    fn subtasks_removed_and_field_level_detail() {
        let old = vec![subtask(0, true, "e"), subtask(1, false, "a")];
        let shrunk = vec![subtask(0, true, "e")];

        let changes = diff_subtasks(&old, &shrunk);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].position, 1);
        assert_eq!(changes[0].kind, SubtaskChangeKind::Removed);

        // Multiple fields on one subtask → one FieldChange per field.
        let old2 = vec![subtask(0, true, "e"), subtask(1, false, "a")];
        let mut new2 = old2.clone();
        new2[1].time_limit_ms = 900;
        new2[1].memory_limit_mb = 512;
        let changes = diff_subtasks(&old2, &new2);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].fields.len(), 2);
        assert_eq!(changes[0].fields[0].field, "time_limit_ms");
        assert_eq!(changes[0].fields[1].field, "memory_limit_mb");
    }

    #[test]
    fn reference_solutions_paired_by_language() {
        use crate::models::ReferenceSolution;
        let sol = |lang: Language, src: &str| ReferenceSolution {
            language: lang,
            source: src.to_string(),
        };

        // Changed source (same language), removed (gone), added (new).
        let old = vec![
            sol(Language::Python, "print(1)"),
            sol(Language::Cpp, "int main() {}"),
        ];
        let new = vec![
            sol(Language::Python, "print(2)"),
            sol(Language::Go, "package main"),
        ];

        let changes = diff_reference_solutions(&old, &new);
        // Order: changed, added, removed.
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].kind, ReferenceSolutionChangeKind::Changed);
        assert_eq!(changes[0].language, Language::Python);
        assert_eq!(changes[0].old_source.as_deref(), Some("print(1)"));
        assert_eq!(changes[0].new_source.as_deref(), Some("print(2)"));
        assert_eq!(changes[1].kind, ReferenceSolutionChangeKind::Added);
        assert_eq!(changes[1].language, Language::Go);
        assert_eq!(changes[2].kind, ReferenceSolutionChangeKind::Removed);
        assert_eq!(changes[2].language, Language::Cpp);

        // Identical lists → no changes.
        assert!(diff_reference_solutions(&old, &old).is_empty());
    }

    #[test]
    fn reference_solutions_duplicate_same_language_pair_by_content() {
        use crate::models::ReferenceSolution;
        let sol = |lang: Language, src: &str| ReferenceSolution {
            language: lang,
            source: src.to_string(),
        };

        // The Phase 19 mis-pairing cases (Phase 20 handoff): with
        // 0..5 authorable solutions, first-occurrence-per-language paired
        // duplicates to the WRONG slot. Content-aware pairing fixes them.

        // (1) Reorder: old=[A,B] → new=[B,A] — nothing changed.
        let old = vec![sol(Language::Python, "A"), sol(Language::Python, "B")];
        let new = vec![sol(Language::Python, "B"), sol(Language::Python, "A")];
        assert!(
            diff_reference_solutions(&old, &new).is_empty(),
            "a pure reorder must not report changes"
        );

        // (2) Removal of the FIRST solution: old=[A,B] → new=[B] — B is
        // verbatim (unchanged); only A is removed. (The old heuristic
        // reported "changed A→B + removed B".)
        let old = vec![sol(Language::Python, "A"), sol(Language::Python, "B")];
        let new = vec![sol(Language::Python, "B")];
        let changes = diff_reference_solutions(&old, &new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ReferenceSolutionChangeKind::Removed);
        assert_eq!(changes[0].old_source.as_deref(), Some("A"));

        // (3) Edit of the SECOND solution: old=[A,B] → new=[A,C] — A is
        // verbatim (unchanged); B→C is the single change.
        let old = vec![sol(Language::Python, "A"), sol(Language::Python, "B")];
        let new = vec![sol(Language::Python, "A"), sol(Language::Python, "C")];
        let changes = diff_reference_solutions(&old, &new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ReferenceSolutionChangeKind::Changed);
        assert_eq!(changes[0].old_source.as_deref(), Some("B"));
        assert_eq!(changes[0].new_source.as_deref(), Some("C"));

        // (4) Exact duplicates on both sides: old=[A,A] → new=[A] — one
        // A pairs verbatim, the other is removed.
        let old = vec![sol(Language::Python, "A"), sol(Language::Python, "A")];
        let new = vec![sol(Language::Python, "A")];
        let changes = diff_reference_solutions(&old, &new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ReferenceSolutionChangeKind::Removed);

        // (5) Mixed languages still pair per language after the content
        // pass: old=[py A, cpp X] → new=[cpp X, py B] — X verbatim,
        // A→B changed.
        let old = vec![sol(Language::Python, "A"), sol(Language::Cpp, "X")];
        let new = vec![sol(Language::Cpp, "X"), sol(Language::Python, "B")];
        let changes = diff_reference_solutions(&old, &new);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].kind, ReferenceSolutionChangeKind::Changed);
        assert_eq!(changes[0].language, Language::Python);
        assert_eq!(changes[0].old_source.as_deref(), Some("A"));
        assert_eq!(changes[0].new_source.as_deref(), Some("B"));
    }

    #[test]
    fn change_summary_counts_and_headline() {
        let old = snapshot(
            "line one\nline two",
            vec![subtask(0, true, "e"), subtask(1, false, "a")],
        );
        let mut new = old.clone();
        new.title = "T2".to_string(); // 1 statement field
        new.statement_md = "line one\nline two changed\nline three".to_string();
        new.subtasks = vec![
            subtask(0, true, "e"),
            subtask(1, false, "a-prime"),
            subtask(2, false, "c"), // added
        ];

        let summary = change_summary(&old, &new);
        assert!(summary.title_changed);
        assert!(summary.statement_md_changed);
        assert_eq!(summary.subtasks_added, 1);
        assert_eq!(summary.subtasks_removed, 0);
        assert_eq!(summary.subtasks_modified, 1);
        assert_eq!(summary.subtask_field_changes, 1);
        // "statement_md changed" counts as one statement field alongside
        // the title → 2.
        assert_eq!(summary.headline, "2 statement fields changed, 1 subtask added, 1 subtask changed, 1 subtask field changed");
        assert!(!summary.md_diff.is_empty());
        assert_eq!(summary.statement_field_changes.len(), 1); // title only (md lives in md_diff)
    }

    #[test]
    fn identical_snapshots_produce_an_empty_summary() {
        let s = snapshot("same\nmd", vec![subtask(0, true, "e")]);
        let summary = change_summary(&s, &s);
        assert_eq!(summary.headline, "");
        assert!(summary.md_diff.is_empty());
        assert!(summary.subtask_changes.is_empty());
        assert!(summary.reference_solution_changes.is_empty());
    }
}
