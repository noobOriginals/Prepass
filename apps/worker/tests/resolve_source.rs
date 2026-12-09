//! `db::resolve_source_path` contract (Phase 16 reviewer addition).
//!
//! Phase 16 moved the worker's source-key resolution onto the shared
//! `prepass_storage::resolve_key` contract. The delegation is behavior-
//! identical for every key the API can ever store (canonical
//! `submissions/<uuid>/source.<ext>`), but two deliberate deviations from
//! the pre-Phase-16 worker code are pinned here so they stay deliberate:
//!
//!   1. keys with `.` components (e.g. a `./`-prefixed key) are now
//!      REJECTED — the old worker loop accepted `Component::CurDir`;
//!   2. the rejection messages name the shared contract ("storage key …")
//!      instead of the old worker wording ("source_file …").
//!
//! Both are unreachable from app-generated data (the API is the only
//! writer of `submissions.source_file` and always generates canonical
//! keys — `apps/api/src/storage.rs::storage_key`), so this is a hardening
//! of the key contract, not a behavior change for real submissions.
//!
//! The raw `STORAGE_DIR` join (NO cwd normalization — unlike the API's
//! `LocalDriver`, which normalizes once at construction) is pinned too:
//! the worker has always joined the raw dir, and the read error message
//! quotes this path.

use prepass_worker::db::resolve_source_path;

/// Canonical keys (the only shapes the API stores) resolve unchanged.
#[test]
fn canonical_keys_resolve_under_the_storage_dir() {
    let dir = "/data/sources";
    assert_eq!(
        resolve_source_path(dir, "submissions/0f2f4a2e/source.py").unwrap(),
        std::path::Path::new("/data/sources/submissions/0f2f4a2e/source.py")
    );
    // Every language extension the API can generate.
    for ext in ["py", "cpp", "java", "rs", "c", "go"] {
        let key = format!("submissions/abc/source.{ext}");
        assert_eq!(
            resolve_source_path(dir, &key).unwrap(),
            std::path::Path::new("/data/sources").join(format!("submissions/abc/source.{ext}"))
        );
    }
    // Interior `.` components normalize away (Path component semantics —
    // same as the pre-Phase-16 worker, which joined the same Path).
    assert_eq!(
        resolve_source_path(dir, "a/./b").unwrap(),
        std::path::Path::new("/data/sources/a/b")
    );
}

/// The worker keeps its historical RAW join: a relative STORAGE_DIR stays
/// relative (no cwd normalization leaked in from the API driver).
#[test]
fn relative_storage_dir_is_joined_raw_without_cwd_normalization() {
    let resolved = resolve_source_path("./var/sources", "submissions/x/source.py").unwrap();
    assert!(
        resolved.is_relative(),
        "relative STORAGE_DIR must stay relative (raw join, as pre-Phase 16): {resolved:?}"
    );
    assert_eq!(
        resolved,
        std::path::Path::new("./var/sources/submissions/x/source.py")
    );
}

/// Rejections: same validation the API applies on write — with the shared
/// contract's messages (deliberate deviation from the old worker wording).
#[test]
fn invalid_keys_are_rejected_with_the_shared_contract_messages() {
    let dir = "/data/sources";

    let err = resolve_source_path(dir, "").unwrap_err();
    assert_eq!(err, "empty storage key");

    let err = resolve_source_path(dir, "/etc/passwd").unwrap_err();
    assert_eq!(err, "storage key must be relative: /etc/passwd");

    for key in ["../escape", "a/../../b", "submissions/../../etc"] {
        let err = resolve_source_path(dir, key).unwrap_err();
        assert_eq!(
            err,
            format!("storage key must not contain traversal: {key}"),
            "unexpected message for {key:?}"
        );
    }
}

/// The one real acceptance change: `.`-component keys (a `./` prefix) were
/// accepted by the pre-Phase-16 worker loop and are rejected by the shared
/// contract. Unreachable from app-generated data (see module doc); pinned
/// so the deviation stays explicit.
#[test]
fn dot_prefixed_keys_are_now_rejected_documented_deviation() {
    let err = resolve_source_path("/data/sources", "./submissions/x/source.py").unwrap_err();
    assert_eq!(
        err,
        "storage key must not contain traversal: ./submissions/x/source.py"
    );
}
