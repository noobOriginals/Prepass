//! Local-disk storage for uploaded source files.
//!
//! The submission row stores a relative storage key (e.g.
//! `submissions/<id>/source.py`); the API writes the bytes there and the
//! worker reads them back through the same `STORAGE_DIR`. Keys are validated
//! to be strictly relative — no absolute paths, no traversal — before any
//! filesystem operation.

use std::path::{Component, Path, PathBuf};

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

/// Build the storage key for a submission's source file.
pub fn storage_key(submission_id: Uuid, language: crate::models::Language) -> String {
    format!(
        "submissions/{submission_id}/source.{}",
        extension_for(language)
    )
}

/// Validate a storage key is relative and contains no traversal, and resolve
/// it under `storage_dir`. The resolved path must stay inside the root.
pub fn resolve_key(storage_dir: &str, key: &str) -> Result<PathBuf, String> {
    if key.is_empty() {
        return Err("empty storage key".to_string());
    }
    let p = Path::new(key);
    if p.is_absolute() {
        return Err(format!("storage key must be relative: {key}"));
    }
    for component in p.components() {
        match component {
            Component::Normal(_) => {}
            _ => return Err(format!("storage key must not contain traversal: {key}")),
        }
    }
    // Normalize the root to an absolute path so it is comparable with the
    // resolved path even when `storage_dir` is relative. Components were
    // already validated above, so the joined path is guaranteed in-root.
    let root = PathBuf::from(storage_dir);
    let root = if root.is_absolute() {
        root
    } else {
        let cwd = std::env::current_dir().map_err(|e| format!("resolve storage root: {e}"))?;
        cwd.join(root)
    };
    let resolved = root.join(p);
    if !resolved.starts_with(&root) {
        return Err(format!("storage key escapes the storage root: {key}"));
    }
    Ok(resolved)
}

/// Write `bytes` to `key` under `storage_dir` (creating parent dirs). Writes
/// to a temporary sibling first, then renames — a crashed upload never leaves
/// a truncated source file behind.
pub async fn write_source_file(dir: &str, key: &str, bytes: &[u8]) -> Result<(), String> {
    let path = resolve_key(dir, key)?;
    let parent = path
        .parent()
        .ok_or_else(|| "storage key has no parent".to_string())?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| format!("create storage dir: {e}"))?;

    let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), Uuid::new_v4()));
    tokio::fs::write(&tmp, bytes)
        .await
        .map_err(|e| format!("write source file: {e}"))?;
    tokio::fs::rename(&tmp, &path)
        .await
        .map_err(|e| format!("finalize source file: {e}"))?;
    Ok(())
}
