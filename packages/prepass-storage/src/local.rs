//! The local-disk driver — the storage logic that lived in
//! `apps/api/src/storage.rs` before Phase 16, moved here unchanged: same
//! on-disk layout, same key validation, same atomic write-then-rename, same
//! error messages (see [`crate::StorageError`]).

use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::{resolve_key, Storage, StorageError};

/// Local-disk storage driver: keys are relative paths resolved under a root
/// directory (`STORAGE_DIR`).
#[derive(Debug, Clone)]
pub struct LocalDriver {
    root: PathBuf,
}

impl LocalDriver {
    /// Build a driver for `storage_dir`.
    ///
    /// A relative dir is normalized against the process cwd **once, here** —
    /// the pre-Phase-16 code normalized per call; the cwd does not change
    /// within a process, so the behavior is identical (this is the Phase 5
    /// relative-`STORAGE_DIR` fix, preserved).
    pub fn new(storage_dir: &str) -> Result<Self, StorageError> {
        let root = PathBuf::from(storage_dir);
        let root = if root.is_absolute() {
            root
        } else {
            let cwd = std::env::current_dir().map_err(|e| StorageError::Io {
                op: "resolve storage root",
                source: e,
            })?;
            cwd.join(root)
        };
        Ok(Self { root })
    }

    /// The storage root (absolute when `storage_dir` was, or was normalized
    /// against the cwd at construction).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Validate `key` and resolve it to a path under the root — the path
    /// helper for consumers that need the filesystem path directly (the
    /// worker reads sources with `std::fs` after resolving; Phase 16).
    pub fn key_path(&self, key: &str) -> Result<PathBuf, StorageError> {
        resolve_key(&self.root, key)
    }
}

impl Storage for LocalDriver {
    /// Write `bytes` to `key` under the root (creating parent dirs). Writes
    /// to a temporary sibling first, then renames — a crashed upload never
    /// leaves a truncated source file behind. (Verbatim from the
    /// pre-Phase-16 `write_source_file`.)
    async fn write_key(&self, key: &str, bytes: &[u8]) -> Result<(), StorageError> {
        let path = resolve_key(&self.root, key)?;
        let parent = path
            .parent()
            .ok_or_else(|| StorageError::InvalidKey("storage key has no parent".to_string()))?;
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| StorageError::Io {
                op: "create storage dir",
                source: e,
            })?;

        let tmp = PathBuf::from(format!("{}.tmp-{}", path.display(), Uuid::new_v4()));
        tokio::fs::write(&tmp, bytes)
            .await
            .map_err(|e| StorageError::Io {
                op: "write source file",
                source: e,
            })?;
        tokio::fs::rename(&tmp, &path)
            .await
            .map_err(|e| StorageError::Io {
                op: "finalize source file",
                source: e,
            })?;
        Ok(())
    }

    /// Read the full contents stored under `key`.
    async fn read_key(&self, key: &str) -> Result<Vec<u8>, StorageError> {
        let path = resolve_key(&self.root, key)?;
        tokio::fs::read(&path).await.map_err(|e| StorageError::Io {
            op: "read source file",
            source: e,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal single-thread runtime for the async driver tests (the crate
    /// stays at ~zero deps — no `#[tokio::test]` dev-dependency needed).
    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime")
            .block_on(future)
    }

    /// Throwaway root dir, unique per test (repo convention — see
    /// apps/api/tests/submissions.rs).
    fn tmp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("prepass-storage-test-{}-{}", tag, Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create test root");
        dir
    }

    fn driver(tag: &str) -> (LocalDriver, PathBuf) {
        let root = tmp_root(tag);
        let driver = LocalDriver::new(&root.to_string_lossy()).expect("local driver");
        assert_eq!(driver.root(), root);
        (driver, root)
    }

    #[test]
    fn write_read_roundtrip() {
        let (drv, root) = driver("roundtrip");
        let key = "submissions/0f2f/source.py";
        let bytes = b"print('hello roundtrip')\n";

        block_on(drv.write_key(key, bytes)).expect("write");
        // The on-disk layout is unchanged: <root>/<key>.
        assert!(root.join(key).is_file());

        let read = block_on(drv.read_key(key)).expect("read");
        assert_eq!(read, bytes);
        assert_eq!(read, std::fs::read(root.join(key)).unwrap());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn write_overwrites_and_creates_nested_parents() {
        let (drv, root) = driver("overwrite");
        let key = "deep/nested/key.txt";

        block_on(drv.write_key(key, b"first")).expect("first write");
        block_on(drv.write_key(key, b"second")).expect("overwrite");
        assert_eq!(block_on(drv.read_key(key)).unwrap(), b"second");
        assert!(root.join(key).is_file());

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn atomic_write_leaves_no_tmp_siblings() {
        let (drv, root) = driver("atomic");
        let key = "submissions/x/source.py";
        block_on(drv.write_key(key, b"bytes")).expect("write");

        // The write-then-rename must not leave `.tmp-*` debris behind —
        // a crashed upload never leaves a truncated source, and a clean
        // upload never leaves a partial either.
        let leftovers: Vec<_> = std::fs::read_dir(root.join("submissions").join("x"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "tmp debris left behind: {leftovers:?}"
        );

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn read_missing_key_fails_with_the_io_message() {
        let (drv, root) = driver("missing");
        let err = block_on(drv.read_key("submissions/nope/source.py")).unwrap_err();
        assert!(
            err.to_string().starts_with("read source file:"),
            "unexpected error: {err}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn key_validation_edges_reject_before_touching_the_disk() {
        let (drv, root) = driver("validation");

        // Same contract as crate::resolve_key — the driver rejects the same
        // shapes with the same messages.
        for key in ["", "/etc/passwd", "../escape", "a/../../b", "./relative"] {
            let err = block_on(drv.write_key(key, b"x")).unwrap_err();
            assert!(
                matches!(err, StorageError::InvalidKey(_)),
                "key {key:?} must be rejected as invalid, got {err:?}"
            );
        }
        // Nothing was created for any rejected key.
        let entries: Vec<_> = std::fs::read_dir(&root).unwrap().collect();
        assert!(entries.is_empty(), "rejected keys touched the disk");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn key_path_helper_resolves_under_the_root() {
        let (drv, root) = driver("keypath");
        let key = "submissions/abc/source.py";
        assert_eq!(
            drv.key_path(key).unwrap(),
            root.join("submissions/abc/source.py")
        );
        assert!(drv.key_path("../x").is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn relative_dir_normalizes_against_the_cwd_once() {
        // The Phase 5 regression (relative STORAGE_DIR failed the in-root
        // check) stays fixed: a relative dir resolves against the cwd at
        // construction and the driver works end to end.
        let cwd = std::env::current_dir().unwrap();
        let rel = format!("./var/prepass-storage-cwd-test-{}", Uuid::new_v4());
        let drv = LocalDriver::new(&rel).expect("relative driver");
        assert!(drv.root().is_absolute());
        assert!(drv.root().starts_with(cwd));

        block_on(drv.write_key("a/b.txt", b"ok")).expect("write through relative root");
        assert_eq!(block_on(drv.read_key("a/b.txt")).unwrap(), b"ok");

        std::fs::remove_dir_all(drv.root()).ok();
        // The test created the `var` parent itself — remove it when empty so
        // the test run leaves no debris in the package tree. Guarded: only a
        // directory literally named `var` that is the root's direct parent,
        // and remove_dir only succeeds on an empty dir (a shared one survives).
        if let Some(var_dir) = drv.root().parent() {
            if var_dir.file_name().map(|n| n == "var").unwrap_or(false) {
                std::fs::remove_dir(var_dir).ok();
            }
        }
    }
}
