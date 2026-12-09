//! Prepass storage abstraction (Phase 16).
//!
//! Uploaded source files live under a storage root addressed by **relative
//! keys** (e.g. `submissions/<id>/source.py`) — the database stores the key,
//! never an absolute path. This crate owns that key contract (validation +
//! resolution, [`resolve_key`]) and the [`Storage`] trait every driver
//! implements.
//!
//! The only driver today is [`LocalDriver`] (local disk, atomic
//! write-then-rename — the logic that lived in `apps/api/src/storage.rs`
//! before Phase 16, moved here unchanged). An S3-compatible driver is
//! planned; until it lands [`validate_driver`] accepts nothing but
//! `local` — callers fail fast at config load instead of silently running
//! an unimplemented backend.

mod local;

pub use local::LocalDriver;

use std::path::{Component, Path, PathBuf};

/// The only storage driver implemented so far (see [`LocalDriver`]).
pub const DRIVER_LOCAL: &str = "local";

/// Validate a `STORAGE_DRIVER` value.
///
/// Only `local` is implemented; every other value is a configuration error
/// callers must surface **at startup** — never a silent fallback. The
/// S3-compatible driver is planned (docs/DEPLOY.md); the message points
/// operators there. Trimming mirrors the worker's `SANDBOX_RUNTIME`
/// validation style.
pub fn validate_driver(value: &str) -> Result<&'static str, String> {
    match value.trim() {
        DRIVER_LOCAL => Ok(DRIVER_LOCAL),
        other => Err(format!(
            "STORAGE_DRIVER must be 'local' (got {other:?}) — \
             only 'local' is implemented; S3-compatible driver is planned — \
             see docs/DEPLOY.md"
        )),
    }
}

/// Storage failure.
///
/// The `Display` strings are deliberately the exact messages the
/// pre-Phase-16 code produced: the API wraps them into
/// `could not store source file: …` and the worker into
/// `JudgeError::Source` — keeping them byte-identical is part of the
/// behavior-identical refactor bar.
#[derive(Debug)]
pub enum StorageError {
    /// The key was rejected before any filesystem operation. The payload is
    /// the full message.
    InvalidKey(String),
    /// A filesystem operation failed. `op` names it, matching the old
    /// message prefixes (`create storage dir`, `write source file`, …).
    Io {
        op: &'static str,
        source: std::io::Error,
    },
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidKey(msg) => f.write_str(msg),
            Self::Io { op, source } => write!(f, "{op}: {source}"),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidKey(_) => None,
            Self::Io { source, .. } => Some(source),
        }
    }
}

/// A key/value store for uploaded sources. Implementations: [`LocalDriver`].
///
/// Return-position `impl Future + Send` in trait (stable Rust, no
/// `async-trait` dependency — keeping this crate at ~zero new deps). The
/// explicit `Send` bound is deliberate: judging is concurrent, and an S3
/// driver's futures must stay spawnable. The trait is intentionally NOT
/// used as `dyn Storage` yet: with a single driver the API holds the
/// concrete [`LocalDriver`]. When the S3 driver lands, the selection point
/// becomes an enum (or boxed futures) — the method surface below is the
/// contract both drivers implement.
pub trait Storage: Send + Sync {
    /// Write `bytes` under `key` (creating parent directories).
    /// Implementations must be atomic: a crash mid-write must never leave a
    /// truncated object at `key`.
    fn write_key(
        &self,
        key: &str,
        bytes: &[u8],
    ) -> impl std::future::Future<Output = Result<(), StorageError>> + Send;

    /// Read the full contents stored under `key`.
    fn read_key(
        &self,
        key: &str,
    ) -> impl std::future::Future<Output = Result<Vec<u8>, StorageError>> + Send;
}

/// Validate a storage key is relative and contains no traversal, and resolve
/// it under `root`. The resolved path must stay inside the root.
///
/// This is the single key contract for the whole system: the API writes
/// through [`LocalDriver`], and the worker resolves submission keys through
/// it before reading. `root` is used as given — [`LocalDriver::new`]
/// normalizes a relative dir against the cwd once at construction, while
/// the worker's free-function path keeps the raw `STORAGE_DIR` join
/// semantics it has always had.
pub fn resolve_key(root: &Path, key: &str) -> Result<PathBuf, StorageError> {
    if key.is_empty() {
        return Err(StorageError::InvalidKey("empty storage key".to_string()));
    }
    let p = Path::new(key);
    if p.is_absolute() {
        return Err(StorageError::InvalidKey(format!(
            "storage key must be relative: {key}"
        )));
    }
    for component in p.components() {
        match component {
            Component::Normal(_) => {}
            _ => {
                return Err(StorageError::InvalidKey(format!(
                    "storage key must not contain traversal: {key}"
                )))
            }
        }
    }
    // Components were validated above, so the joined path is guaranteed
    // in-root; the starts_with check is defense-in-depth (kept from the
    // pre-Phase-16 implementation).
    let resolved = root.join(p);
    if !resolved.starts_with(root) {
        return Err(StorageError::InvalidKey(format!(
            "storage key escapes the storage root: {key}"
        )));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_validation_accepts_only_local() {
        assert_eq!(validate_driver("local").unwrap(), "local");
        // Trimming mirrors the SANDBOX_RUNTIME validation style.
        assert!(validate_driver(" local ").is_ok());
        assert!(validate_driver("LOCAL").is_err());
        assert!(validate_driver("s3").is_err());
        assert!(validate_driver("S3").is_err());
        assert!(validate_driver("gcs").is_err());
        assert!(validate_driver("").is_err());
        assert!(validate_driver("local/local").is_err());
    }

    #[test]
    fn driver_validation_message_points_at_the_plan() {
        let err = validate_driver("s3").unwrap_err();
        assert!(
            err.contains("only 'local' is implemented"),
            "message must name the implemented set: {err}"
        );
        assert!(
            err.contains("S3-compatible driver is planned"),
            "message must point at the plan: {err}"
        );
        assert!(
            err.contains("docs/DEPLOY.md"),
            "message must point at the deploy docs: {err}"
        );
    }

    #[test]
    fn resolve_key_accepts_normal_relative_keys() {
        let root = Path::new("/srv/prepass/sources");
        assert_eq!(
            resolve_key(root, "submissions/abc/source.py").unwrap(),
            Path::new("/srv/prepass/sources/submissions/abc/source.py")
        );
        // Interior `.` components are normalized away by Path::components —
        // accepted, and the resolution stays clean.
        assert_eq!(
            resolve_key(root, "a/./b").unwrap(),
            Path::new("/srv/prepass/sources/a/b")
        );
        // A relative root resolves component-wise (no cwd involved here —
        // normalization is LocalDriver::new's job).
        assert_eq!(
            resolve_key(Path::new("./var/sources"), "a/b").unwrap(),
            Path::new("./var/sources/a/b")
        );
    }

    #[test]
    fn resolve_key_rejects_empty_absolute_and_traversal() {
        let root = Path::new("/srv/prepass/sources");

        let err = resolve_key(root, "").unwrap_err();
        assert_eq!(err.to_string(), "empty storage key");

        let err = resolve_key(root, "/etc/passwd").unwrap_err();
        assert_eq!(err.to_string(), "storage key must be relative: /etc/passwd");

        // Every traversal shape the old validator rejected stays rejected —
        // exact messages included (behavior-identical refactor bar).
        for key in [
            "../x",
            "a/../b",
            "a/../../b",
            "submissions/../../etc",
            "./x",
        ] {
            let err = resolve_key(root, key).unwrap_err();
            assert_eq!(
                err.to_string(),
                format!("storage key must not contain traversal: {key}")
            );
        }
    }

    #[test]
    fn storage_error_display_matches_the_legacy_messages() {
        // InvalidKey payloads are the legacy strings verbatim.
        let e = StorageError::InvalidKey("empty storage key".to_string());
        assert_eq!(e.to_string(), "empty storage key");

        // Io renders as "<op>: <io error>" — the legacy prefixes.
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "nope");
        let e = StorageError::Io {
            op: "create storage dir",
            source: io,
        };
        assert_eq!(e.to_string(), "create storage dir: nope");
        assert!(std::error::Error::source(&e).is_some());
        assert!(std::error::Error::source(&StorageError::InvalidKey("x".into())).is_none());
    }
}
