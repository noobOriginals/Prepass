//! Revision history & diffs integration tests (Phase 19).
//!
//! Covers the acceptance bar:
//!   * every edit creates a revision (creation baseline = revision 1; edits
//!     append sequentially);
//!   * author/curator browse + diff (list + detail, authz matrix: owner OK,
//!     curator-of-record OK, stranger 404, non-reviewer curator 404,
//!     moderator 404, anonymous 401);
//!   * change-summary correctness (markdown diff structure; subtask
//!     added/removed/field-changed; reference-solution changes);
//!   * curation pinning (submit pins the current revision; the
//!     "changed since last review" indicator; legacy NULL-pinned requests
//!     carry no indicator);
//!   * snapshot content (full subtask array incl. hidden fields; lifecycle
//!     fields absent — Phase 18 handoff; hidden-data gating);
//!   * edit-while-closed creates a revision (Phase 18 note) and lifecycle
//!     transitions (unpublish/close/reopen) create NONE.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

mod common;
use common::TestDb;

use prepass_api::config::Config;
use prepass_api::state::AppState;

const TEST_SECRET: &str = "test-secret-key-for-only-this-test";

/// The test harness: the router + the DEDICATED per-harness queue key it
/// enqueues onto (Phase 17 pattern, as submissions.rs/phase22.rs). NEVER a
/// shared `prepass:judge:test` key: cargo runs the API test BINARIES
/// concurrently (and libtest runs the tests within a binary concurrently),
/// so another suite's queue DEL can land between a POST and its LRANGE —
/// a per-harness unique key kills that race class permanently.
struct TestHarness {
    router: Router,
    redis_queue: String,
}

fn app(db: &TestDb, redis_url: &str) -> TestHarness {
    // A dedicated per-harness test queue (Phase 17 pattern) — never the real
    // dev queue (prepass:judge), never another suite's test key.
    let redis_queue = format!(
        "prepass:judge:test-revisions-{}",
        uuid::Uuid::new_v4().simple()
    );
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: redis_url.to_string(),
        redis_queue: redis_queue.clone(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-revisions-test-{}", Uuid::new_v4()))
            .to_string_lossy()
            .into_owned(),
        max_upload_bytes: 262_144,
        static_dir: None,
        environment: "test".to_string(),
        register_throttle_max: 50,
        register_throttle_window_secs: 3600,
    };
    let state = AppState::new(db.pool.clone(), config);
    TestHarness {
        router: prepass_api::router(state),
        redis_queue,
    }
}

fn app_no_redis(db: &TestDb) -> TestHarness {
    app(db, "")
}

async fn request(
    app: Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()))
    };
    (status, value)
}

// ---------------------------------------------------------------- helpers

fn unique_email() -> String {
    format!("user-{}@example.com", Uuid::new_v4())
}

fn unique_handle() -> String {
    format!("user{}", &Uuid::new_v4().simple().to_string()[..12])
}

async fn register_user(db: &TestDb) -> (String, String) {
    let handle = unique_handle();
    let (status, body) = request(
        app_no_redis(db).router,
        Method::POST,
        "/api/auth/register",
        Some(json!({ "email": unique_email(), "password": "password123", "handle": handle })),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "register failed: {body}");
    (body["token"].as_str().unwrap().to_string(), handle)
}

/// Register a user and set a role directly (the role endpoint is Phase 7).
async fn register_with_role(db: &TestDb, role: &str) -> String {
    let (token, handle) = register_user(db).await;
    sqlx::query("UPDATE users SET role = $2::user_role WHERE handle = $1")
        .bind(&handle)
        .bind(role)
        .execute(&db.pool)
        .await
        .unwrap();
    token
}

/// A minimal valid stdin-mode statement body: example + 2 hidden subtasks,
/// with one Python reference solution (needed for curation submission).
fn statement_body() -> Value {
    json!({
        "title": "Echo statement",
        "statement_md": "line one\nline two\nline three",
        "language": "python",
        "io_mode": "stdin",
        "reference_solutions": [
            { "language": "python", "source": "print(input())" }
        ],
        "subtasks": [
            {
                "is_example": true,
                "input_text": "hello\n",
                "expected_output": "hello\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            },
            {
                "is_example": false,
                "input_text": "hidden-a\n",
                "expected_output": "hidden-a-out\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            },
            {
                "is_example": false,
                "input_text": "hidden-b\n",
                "expected_output": "hidden-b-out\n",
                "time_target_ms": 100,
                "time_limit_ms": 500,
                "memory_limit_mb": 256,
                "comparison": "exact"
            }
        ]
    })
}

async fn create_statement(db: &TestDb, token: &str, body: Value) -> (StatusCode, Value) {
    request(
        app_no_redis(db).router,
        Method::POST,
        "/api/statements",
        Some(body),
        Some(token),
    )
    .await
}

async fn publish_statement(db: &TestDb, token: &str, slug: &str) -> (StatusCode, Value) {
    request(
        app_no_redis(db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        None,
        Some(token),
    )
    .await
}

async fn put_statement(db: &TestDb, token: &str, slug: &str, body: Value) -> (StatusCode, Value) {
    request(
        app_no_redis(db).router,
        Method::PUT,
        &format!("/api/author/statements/{slug}"),
        Some(body),
        Some(token),
    )
    .await
}

async fn list_revisions(db: &TestDb, token: &str, slug: &str) -> (StatusCode, Value) {
    request(
        app_no_redis(db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/revisions"),
        None,
        Some(token),
    )
    .await
}

async fn get_revision(
    db: &TestDb,
    token: &str,
    slug: &str,
    n: i32,
    from: Option<i32>,
) -> (StatusCode, Value) {
    let uri = match from {
        Some(from) => format!("/api/author/statements/{slug}/revisions/{n}?from={from}"),
        None => format!("/api/author/statements/{slug}/revisions/{n}"),
    };
    request(
        app_no_redis(db).router,
        Method::GET,
        &uri,
        None,
        Some(token),
    )
    .await
}

/// Insert a curation-request row directly (skips the queue/worker — these
/// tests exercise the revision/pin plumbing, not the auto-check).
async fn insert_curation_request(
    db: &TestDb,
    statement_id: Uuid,
    submitter_id: Uuid,
    revision_no: Option<i32>,
) -> Uuid {
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO curation_requests (statement_id, submitter_id, decision, revision_no)
         VALUES ($1, $2, 'rejected', $3) RETURNING id",
    )
    .bind(statement_id)
    .bind(submitter_id)
    .bind(revision_no)
    .fetch_one(&db.pool)
    .await
    .unwrap()
}

async fn statement_id_and_author(db: &TestDb, slug: &str) -> (Uuid, Uuid) {
    sqlx::query_as::<_, (Uuid, Uuid)>("SELECT id, author_id FROM statements WHERE slug = $1")
        .bind(slug)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

// ---------------------------------------------------------------- baseline + numbering

#[tokio::test]
async fn create_writes_the_baseline_revision() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    // The list carries exactly one revision: the creation baseline (number 1,
    // no headline — nothing to diff against).
    let (status, list) = list_revisions(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let revisions = list.as_array().unwrap();
    assert_eq!(
        revisions.len(),
        1,
        "create must write the baseline revision: {list}"
    );
    assert_eq!(revisions[0]["revision_no"], 1);
    assert!(revisions[0]["change_headline"].is_null());
    assert!(revisions[0]["author_handle"].is_string());

    // Detail: full snapshot, no change summary (no predecessor).
    let (status, detail) = get_revision(&db, &token, &slug, 1, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["revision_no"], 1);
    assert!(detail["previous_revision_no"].is_null());
    assert!(detail["change_summary"].is_null());
    assert!(detail["compared_against"].is_null());
    assert_eq!(detail["snapshot"]["title"], "Echo statement");
    assert_eq!(
        detail["snapshot"]["statement_md"],
        "line one\nline two\nline three"
    );
    assert_eq!(detail["snapshot"]["language"], "python");
    assert_eq!(detail["snapshot"]["io_mode"], "stdin");

    // The snapshot carries the FULL review content — hidden subtask inputs/
    // expected outputs included (author/curator-gated endpoint by design).
    let subtasks = detail["snapshot"]["subtasks"].as_array().unwrap();
    assert_eq!(subtasks.len(), 3);
    assert_eq!(subtasks[1]["input_text"], "hidden-a\n");
    assert_eq!(subtasks[1]["expected_output"], "hidden-a-out\n");
    assert_eq!(subtasks[2]["input_text"], "hidden-b\n");

    // Lifecycle fields are NOT snapshotted (Phase 18 handoff) and `hidden`
    // is not either (derived: hidden = NOT is_example).
    let mut keys: Vec<_> = detail["snapshot"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "io_mode",
            "language",
            "reference_solutions",
            "statement_md",
            "subtasks",
            "title"
        ],
        "snapshot must carry content only — no lifecycle fields"
    );
    let mut subtask_keys: Vec<_> = subtasks[0].as_object().unwrap().keys().cloned().collect();
    subtask_keys.sort();
    assert!(!subtask_keys.contains(&"hidden".to_string()));

    db.cleanup().await;
}

#[tokio::test]
async fn every_edit_appends_a_revision_sequentially() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED, "create failed: {body}");
    let slug = body["slug"].as_str().unwrap().to_string();

    // Edit 1: change one hidden subtask's expected output (field-level).
    let mut edit1 = statement_body();
    edit1["subtasks"][1]["expected_output"] = json!("hidden-a-v2\n");
    let (status, _) = put_statement(&db, &token, &slug, edit1).await;
    assert_eq!(status, StatusCode::OK);

    // Edit 2: change the title only. PUT is a full update, so edit2 keeps
    // edit1's subtask change — otherwise the rev3-vs-rev2 diff would also
    // carry the (unintended) subtask revert.
    let mut edit2 = statement_body();
    edit2["subtasks"][1]["expected_output"] = json!("hidden-a-v2\n");
    edit2["title"] = json!("Echo statement v2");
    let (status, _) = put_statement(&db, &token, &slug, edit2.clone()).await;
    assert_eq!(status, StatusCode::OK);

    // Numbering is sequential per statement; the list is newest-first.
    let (status, list) = list_revisions(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let revisions = list.as_array().unwrap();
    assert_eq!(revisions.len(), 3, "baseline + 2 edits: {list}");
    assert_eq!(revisions[0]["revision_no"], 3);
    assert_eq!(revisions[1]["revision_no"], 2);
    assert_eq!(revisions[2]["revision_no"], 1);
    assert!(
        revisions[2]["change_headline"].is_null(),
        "revision 1 has no headline"
    );
    // Headlines are server-computed change summaries.
    assert_eq!(revisions[0]["change_headline"], "1 statement field changed");
    assert_eq!(
        revisions[1]["change_headline"],
        "1 subtask changed, 1 subtask field changed"
    );

    // Detail 3 diffs against revision 2 (the default base = previous).
    let (status, detail) = get_revision(&db, &token, &slug, 3, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["previous_revision_no"], 2);
    assert_eq!(detail["compared_against"], 2);
    let summary = &detail["change_summary"];
    assert_eq!(summary["title_changed"], true);
    assert_eq!(summary["statement_md_changed"], false);
    assert!(summary["md_diff"].as_array().unwrap().is_empty());
    assert!(summary["subtask_changes"].as_array().unwrap().is_empty());
    assert_eq!(summary["statement_field_changes"][0]["field"], "title");

    // A NO-OP save (identical content) still records a revision — the list
    // headline degrades to the explicit "No content changes" label instead
    // of a blank row (`null` stays reserved for revision 1).
    let (status, _) = put_statement(&db, &token, &slug, edit2).await;
    assert_eq!(status, StatusCode::OK);
    let (status, list) = list_revisions(&db, &token, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let revisions = list.as_array().unwrap();
    assert_eq!(revisions.len(), 4, "baseline + 3 edits: {list}");
    assert_eq!(revisions[0]["revision_no"], 4);
    assert_eq!(revisions[0]["change_headline"], "No content changes");

    db.cleanup().await;
}

// ---------------------------------------------------------------- change summary

#[tokio::test]
async fn revision_detail_change_summary_markdown_diff() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Edit: "line two" → "line two changed" + append "line four".
    let mut edit = statement_body();
    edit["statement_md"] = json!("line one\nline two changed\nline three\nline four");
    let (status, _) = put_statement(&db, &token, &slug, edit).await;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = get_revision(&db, &token, &slug, 2, None).await;
    assert_eq!(status, StatusCode::OK);
    let summary = &detail["change_summary"];
    assert_eq!(summary["statement_md_changed"], true);

    // STRUCTURED line-level diff (added/removed/unchanged — not HTML).
    let diff = summary["md_diff"].as_array().unwrap();
    let lines: Vec<(String, String)> = diff
        .iter()
        .map(|l| {
            (
                l["kind"].as_str().unwrap().to_string(),
                l["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            ("unchanged".to_string(), "line one".to_string()),
            ("removed".to_string(), "line two".to_string()),
            ("added".to_string(), "line two changed".to_string()),
            ("unchanged".to_string(), "line three".to_string()),
            ("added".to_string(), "line four".to_string()),
        ],
        "md diff must be the structured line sequence: {lines:?}"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn revision_detail_subtask_changes() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Edit: subtask@1 changes two fields; a fourth subtask is appended.
    let mut edit = statement_body();
    edit["subtasks"][1]["expected_output"] = json!("hidden-a-v2\n");
    edit["subtasks"][1]["time_limit_ms"] = json!(900);
    edit["subtasks"].as_array_mut().unwrap().push(json!({
        "is_example": false,
        "input_text": "hidden-c\n",
        "expected_output": "hidden-c-out\n",
        "time_target_ms": 100,
        "time_limit_ms": 500,
        "memory_limit_mb": 256,
        "comparison": "exact"
    }));
    let (status, _) = put_statement(&db, &token, &slug, edit).await;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = get_revision(&db, &token, &slug, 2, None).await;
    assert_eq!(status, StatusCode::OK);
    let summary = &detail["change_summary"];
    assert_eq!(summary["subtasks_added"], 1);
    assert_eq!(summary["subtasks_removed"], 0);
    assert_eq!(summary["subtasks_modified"], 1);
    assert_eq!(summary["subtask_field_changes"], 2);

    let changes = summary["subtask_changes"].as_array().unwrap();
    assert_eq!(
        changes.len(),
        2,
        "subtask@1 modified + subtask@3 added: {changes:?}"
    );

    // Position 1: kept subtask (matched BY POSITION), two field changes.
    assert_eq!(changes[0]["position"], 1);
    assert_eq!(changes[0]["kind"], "modified");
    let fields = changes[0]["fields"].as_array().unwrap();
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0]["field"], "expected_output");
    assert_eq!(fields[0]["old"], "hidden-a-out\n");
    assert_eq!(fields[0]["new"], "hidden-a-v2\n");
    assert_eq!(fields[1]["field"], "time_limit_ms");
    assert_eq!(fields[1]["old"], 500);
    assert_eq!(fields[1]["new"], 900);

    // Position 3: added (fields empty — the whole subtask moved).
    assert_eq!(changes[1]["position"], 3);
    assert_eq!(changes[1]["kind"], "added");
    assert!(changes[1]["fields"].as_array().unwrap().is_empty());

    db.cleanup().await;
}

#[tokio::test]
async fn revision_detail_subtask_removed() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Edit: drop the last hidden subtask (2 subtasks remain).
    let mut edit = statement_body();
    edit["subtasks"].as_array_mut().unwrap().pop();
    let (status, _) = put_statement(&db, &token, &slug, edit).await;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = get_revision(&db, &token, &slug, 2, None).await;
    assert_eq!(status, StatusCode::OK);
    let summary = &detail["change_summary"];
    assert_eq!(summary["subtasks_removed"], 1);
    let changes = summary["subtask_changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["position"], 2);
    assert_eq!(changes[0]["kind"], "removed");

    db.cleanup().await;
}

#[tokio::test]
async fn revision_detail_reference_solution_changes() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Edit 1: the reference solution's source changes (same language).
    let mut edit1 = statement_body();
    edit1["reference_solutions"] = json!([
        { "language": "python", "source": "print(input().strip())" }
    ]);
    let (status, _) = put_statement(&db, &token, &slug, edit1).await;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = get_revision(&db, &token, &slug, 2, None).await;
    assert_eq!(status, StatusCode::OK);
    let changes = detail["change_summary"]["reference_solution_changes"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(changes.len(), 1, "changed: {changes:?}");
    assert_eq!(changes[0]["kind"], "changed");
    assert_eq!(changes[0]["language"], "python");
    assert_eq!(changes[0]["old_source"], "print(input())");
    assert_eq!(changes[0]["new_source"], "print(input().strip())");
    assert_eq!(
        detail["change_summary"]["headline"],
        "1 reference solution changed"
    );

    // Edit 2: the solution is dropped → removed.
    let mut edit2 = statement_body();
    edit2["reference_solutions"] = json!([]);
    let (status, _) = put_statement(&db, &token, &slug, edit2).await;
    assert_eq!(status, StatusCode::OK);

    let (status, detail) = get_revision(&db, &token, &slug, 3, None).await;
    assert_eq!(status, StatusCode::OK);
    let changes = detail["change_summary"]["reference_solution_changes"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["kind"], "removed");
    assert_eq!(changes[0]["new_source"], Value::Null);

    db.cleanup().await;
}

// ---------------------------------------------------------------- authz

#[tokio::test]
async fn revision_endpoints_are_author_curator_gated() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &owner, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();
    let (statement_id, author_id) = statement_id_and_author(&db, &slug).await;

    // Anonymous → 401.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/revisions"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Stranger (plain user) → 404 (existence is not leaked).
    let (stranger, _) = register_user(&db).await;
    let (status, body) = list_revisions(&db, &stranger, &slug).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        !body.to_string().contains("hidden-a"),
        "404 body must not leak snapshot content"
    );
    let (status, _) = get_revision(&db, &stranger, &slug, 1, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Curator WITHOUT a request on this statement → 404 (not in scope).
    let curator = register_with_role(&db, "curator").await;
    let (status, _) = list_revisions(&db, &curator, &slug).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Moderator → 404 (the exposure class is hidden-subtask data:
    // author/curator gated only — moderators are not reviewers here).
    let moderator = register_with_role(&db, "moderator").await;
    let (status, _) = list_revisions(&db, &moderator, &slug).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Owner → OK (already exercised above; pinned here for the matrix).
    let (status, _) = list_revisions(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // Now the statement carries a curation request → the curator-of-record
    // scope opens: any curator/admin may browse + diff.
    insert_curation_request(&db, statement_id, author_id, Some(1)).await;

    let (status, list) = list_revisions(&db, &curator, &slug).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "curator of record must see the list: {list}"
    );
    assert!(list.as_array().unwrap().len() == 1);

    let (status, detail) = get_revision(&db, &curator, &slug, 1, None).await;
    assert_eq!(status, StatusCode::OK);
    // The snapshot (hidden data included) is served to the curator-of-record.
    assert_eq!(
        detail["snapshot"]["subtasks"][1]["input_text"],
        "hidden-a\n"
    );

    // An admin with a request in scope also passes.
    let admin = register_with_role(&db, "admin").await;
    let (status, _) = list_revisions(&db, &admin, &slug).await;
    assert_eq!(status, StatusCode::OK);

    db.cleanup().await;
}

#[tokio::test]
async fn unknown_revision_and_invalid_from() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Unknown revision → 404.
    let (status, _) = get_revision(&db, &token, &slug, 99, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get_revision(&db, &token, &slug, 0, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    db.cleanup().await;
}

// ---------------------------------------------------------------- curation pinning

#[tokio::test]
async fn curation_pins_the_current_revision_and_the_indicator_flips() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let Some(redis_url) = std::env::var("REDIS_URL").ok().filter(|s| !s.is_empty()) else {
        eprintln!("skipping: REDIS_URL is not set");
        return;
    };

    let (owner, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &owner, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // One harness for both curation submits — its per-run unique queue key
    // (Phase 17 pattern); the tests assert the REQUEST rows, not the queue.
    let h = app(&db, &redis_url);

    // Submit for curation → the request pins the CURRENT revision (1).
    let (status, body) = request(
        h.router.clone(),
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "submit failed: {body}");
    assert_eq!(body["revision_no"], 1);
    assert_eq!(body["current_revision_no"], 1);
    assert_eq!(body["has_newer_revisions"], false);

    // The curator rejects (Phase 24: at least one FAILED checklist item —
    // the structured feedback; the note is the optional extra) — the author
    // may now edit.
    let curator = register_with_role(&db, "curator").await;
    let request_id = body["id"].as_str().unwrap().to_string();
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/curation/requests/{request_id}/reject"),
        Some(json!({
            "note": "needs work",
            "checklist": {
                "clarity": { "passed": true, "note": null },
                "example_quality": { "passed": false, "note": null },
                "scorer_correctness": { "passed": null, "note": null },
                "test_coverage": { "passed": null, "note": null },
                "difficulty_fit": { "passed": null, "note": null }
            }
        })),
        Some(&curator),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "reject failed: {body}");
    // The review payload (curator detail) carries the pin + indicator too.
    assert_eq!(body["request"]["revision_no"], 1);
    assert_eq!(body["request"]["has_newer_revisions"], false);

    // Post-reject edit (pending edits are locked by Phase 17; rejected is
    // not) → revision 2. The old request now shows the indicator.
    let mut edit = statement_body();
    edit["title"] = json!("Echo statement v2");
    let (status, _) = put_statement(&db, &owner, &slug, edit).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let requests = body.as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["revision_no"], 1);
    assert_eq!(requests[0]["current_revision_no"], 2);
    assert_eq!(
        requests[0]["has_newer_revisions"], true,
        "the statement moved on since the review"
    );

    // Resubmit pins the NEW current revision → indicator false again.
    let (status, body) = request(
        h.router,
        Method::POST,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "resubmit failed: {body}");
    assert_eq!(body["revision_no"], 2);
    assert_eq!(body["current_revision_no"], 2);
    assert_eq!(body["has_newer_revisions"], false);

    // The author list now shows BOTH requests: the new one clean, the old
    // rejected one still carrying the indicator.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let requests = body.as_array().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["has_newer_revisions"], false); // newest first
    assert_eq!(requests[1]["has_newer_revisions"], true);

    // Clean the dedicated test queue so the two curation-check jobs this
    // test enqueued cannot pile up (the harness's per-run unique key).
    {
        let client = redis::Client::open(redis_url.clone()).unwrap();
        let mut conn = client.get_multiplexed_async_connection().await.unwrap();
        use redis::AsyncCommands;
        let _: () = conn.del(&h.redis_queue).await.unwrap();
    }

    db.cleanup().await;
}

#[tokio::test]
async fn legacy_request_without_a_pin_carries_no_indicator() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &owner, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();
    let (statement_id, author_id) = statement_id_and_author(&db, &slug).await;

    // A legacy request (pre-Phase-19 shape) carries no pin: NULL.
    insert_curation_request(&db, statement_id, author_id, None).await;

    // The author edits → revision 2 exists, newer than the (unpinned) request.
    let mut edit = statement_body();
    edit["title"] = json!("Echo statement v2");
    let (status, _) = put_statement(&db, &owner, &slug, edit).await;
    assert_eq!(status, StatusCode::OK);

    // Documented behavior: a NULL-pinned request shows the CURRENT revision
    // but NO indicator — with no pin there is nothing to compare against.
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/author/statements/{slug}/curation-requests"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let requests = body.as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0]["revision_no"].is_null());
    assert_eq!(requests[0]["current_revision_no"], 2);
    assert_eq!(
        requests[0]["has_newer_revisions"], false,
        "legacy NULL-pin requests must not show the indicator"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- closed statements

#[tokio::test]
async fn edit_while_closed_creates_a_revision_and_lifecycle_transitions_do_not() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &owner, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let (statement_id, _) = statement_id_and_author(&db, &slug).await;

    // A moderator closes the statement (Phase 18 tooling).
    let admin = register_with_role(&db, "admin").await;
    let (status, body) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/admin/statements/{statement_id}/close"),
        Some(json!({ "reason": "e2e close" })),
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "close failed: {body}");

    // Close created NO revision (lifecycle transitions are not content edits).
    let (status, list) = list_revisions(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);

    // Editing a CLOSED statement is allowed (Phase 18: close is a visibility
    // control, not an ownership transfer) → creates revision 2, and the diff
    // shows the edit (Phase 18 handoff: an edit-while-closed persists and
    // shows up in the diffs).
    let mut edit = statement_body();
    edit["statement_md"] = json!("line one\nline two changed\nline three");
    let (status, _) = put_statement(&db, &owner, &slug, edit).await;
    assert_eq!(status, StatusCode::OK, "edit-while-closed must be allowed");

    let (status, list) = list_revisions(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 2);

    let (status, detail) = get_revision(&db, &owner, &slug, 2, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["change_summary"]["statement_md_changed"], true);

    // Reopen (moderator) → still no new revision; the edit survives.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/admin/statements/{statement_id}/reopen"),
        None,
        Some(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, list) = list_revisions(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 2);

    // Unpublish + republish → still no new revisions.
    let (status, _) = request(
        app_no_redis(&db).router,
        Method::POST,
        &format!("/api/author/statements/{slug}/unpublish"),
        None,
        Some(&owner),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = publish_statement(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);
    let (status, list) = list_revisions(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 2);

    db.cleanup().await;
}

// ---------------------------------------------------------------- hidden-data rule

#[tokio::test]
async fn public_endpoints_never_serve_revision_snapshots() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (owner, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &owner, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();
    let (status, _) = publish_statement(&db, &owner, &slug).await;
    assert_eq!(status, StatusCode::OK);

    // The hidden subtask's unique content must not appear in ANY public
    // response (detail, browse) even though the snapshot holds it.
    let (status, detail_body) = request(
        app_no_redis(&db).router,
        Method::GET,
        &format!("/api/statements/{slug}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw = detail_body.to_string();
    assert!(
        !raw.contains("hidden-a"),
        "public detail leaked hidden input: {raw}"
    );
    assert!(
        !raw.contains("hidden-a-out"),
        "public detail leaked hidden expected output: {raw}"
    );
    assert!(
        !raw.contains("print(input())"),
        "public detail leaked the reference solution: {raw}"
    );

    let (status, browse_body) = request(
        app_no_redis(&db).router,
        Method::GET,
        "/api/statements",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let raw = browse_body.to_string();
    assert!(
        !raw.contains("hidden-a"),
        "browse leaked hidden content: {raw}"
    );
    assert!(
        !raw.contains("print(input())"),
        "browse leaked the reference solution: {raw}"
    );

    db.cleanup().await;
}

// ---------------------------------------------------------------- ?from= diffs

#[tokio::test]
async fn detail_from_param_compares_arbitrary_earlier_revisions() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let (token, _) = register_user(&db).await;
    let (status, body) = create_statement(&db, &token, statement_body()).await;
    assert_eq!(status, StatusCode::CREATED);
    let slug = body["slug"].as_str().unwrap().to_string();

    // Two edits append lines: rev2 "…\nline four", rev3 "…\nline four\nline five".
    let mut edit2 = statement_body();
    edit2["statement_md"] = json!("line one\nline two\nline three\nline four");
    let (status, _) = put_statement(&db, &token, &slug, edit2).await;
    assert_eq!(status, StatusCode::OK);
    let mut edit3 = statement_body();
    edit3["statement_md"] = json!("line one\nline two\nline three\nline four\nline five");
    let (status, _) = put_statement(&db, &token, &slug, edit3).await;
    assert_eq!(status, StatusCode::OK);

    // Default: rev 3 diffs against rev 2 (one added line).
    let (status, detail) = get_revision(&db, &token, &slug, 3, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["compared_against"], 2);
    let added = detail["change_summary"]["md_diff"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["kind"] == "added")
        .count();
    assert_eq!(added, 1);

    // ?from=1: the cumulative diff from the baseline (two added lines).
    let (status, detail) = get_revision(&db, &token, &slug, 3, Some(1)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["compared_against"], 1);
    assert_eq!(detail["previous_revision_no"], 2);
    let diff = detail["change_summary"]["md_diff"].as_array().unwrap();
    let added: Vec<&str> = diff
        .iter()
        .filter(|l| l["kind"] == "added")
        .map(|l| l["text"].as_str().unwrap())
        .collect();
    assert_eq!(added, vec!["line four", "line five"]);

    // Invalid ?from= values → 400.
    let (status, _) = get_revision(&db, &token, &slug, 3, Some(3)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get_revision(&db, &token, &slug, 3, Some(99)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = get_revision(&db, &token, &slug, 3, Some(0)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    db.cleanup().await;
}
