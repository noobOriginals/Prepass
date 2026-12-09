//! Storage glue for the API (Phase 16).
//!
//! The language→extension map and the submission key layout live here —
//! they are API domain policy (mirroring the worker's language registry,
//! `apps/worker/src/languages.rs`). The key contract itself (validation +
//! resolution) and the filesystem driver moved to the `prepass-storage`
//! crate: [`prepass_storage::LocalDriver`] implements the `Storage` trait,
//! and `AppState` holds one driver built from `STORAGE_DIR` (see
//! `state.rs`). An S3-compatible driver is planned — `STORAGE_DRIVER`
//! accepts only `local` until then (fail-fast at config load, see
//! `config.rs`).

use uuid::Uuid;

/// Extension allowed for the statement's language. The upload must match the
/// statement language so the worker stages the file under the right name.
/// One extension per language (Phase 12: `.rs`, `.c`, `.go` added) — mirrors
/// the worker's language registry (`apps/worker/src/languages.rs`).
pub fn extension_for(language: crate::models::Language) -> &'static str {
    match language {
        crate::models::Language::Python => "py",
        crate::models::Language::Cpp => "cpp",
        crate::models::Language::Java => "java",
        crate::models::Language::Rust => "rs",
        crate::models::Language::C => "c",
        crate::models::Language::Go => "go",
    }
}

/// Build the storage key for a submission's source file. The key is stored
/// in `submissions.source_file` and resolved under `STORAGE_DIR` by the
/// worker through the shared `prepass_storage` key contract.
pub fn storage_key(submission_id: Uuid, language: crate::models::Language) -> String {
    format!(
        "submissions/{submission_id}/source.{}",
        extension_for(language)
    )
}
