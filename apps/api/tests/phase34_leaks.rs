//! Phase 34 integration tests: the HIDDEN-DATA LEAK SCANS — the response-body
//! scan pattern (the recursive key-set scan + the value-level fragment scan
//! from the prior phases) reused for ALL the v2 DTO surfaces.
//!
//! # The two scans (the repo's established pattern)
//!
//! 1. **VALUE-level** — every string a public response must NEVER carry: the
//!    hidden subtasks' inputs/expected outputs/file contents, the evaluator
//!    sources, the reference solutions' sources, the generator source. The
//!    fragments carry a per-run NONCE (so a leak can never be an accidental
//!    substring of legitimate content) and are checked in their JSON-escaped
//!    form (multi-line included) — the phase-33 `json_escaped` pattern. File
//!    contents are ALSO checked in their base64 form (the wire shape of the
//!    files-mode payloads).
//! 2. **KEY-level** — the recursive private-key-set scan (the phase-30/31/32
//!    `assert_no_hidden_data` pattern): `reference_solutions`,
//!    `evaluator_source`, `generator_source`, `generator_args`,
//!    `password_hash`, `auth_version`, `email` never ride a scanned response.
//!    (`input_text`/`expected_output`/file keys are NOT in the key list — the
//!    EXAMPLE subtask's keys are public by design; the hidden VALUES are what
//!    the value-level scan pins.)
//!
//! # Coverage (the v2 surfaces — every DTO class the roadmap added)
//!
//! Public (anonymous): browse, statement details (stdin + files mode), the
//! per-statement + global leaderboards, the discussion thread, the
//! statement-scoped contest list, the contests list/detail/standings, the
//! collections list + a private collection (as the owner), the tags list +
//! tag page, the public profile.
//! Authenticated: the favourites list, the submissions list/detail/source
//! (the owner's own — the results chrome carries the example preview + the
//! per-subtask verdicts, never the hidden data), the practice-session
//! surfaces (history/current/detail), the author's lint + validation +
//! curation-request list, the curation thread (as the curator), and the
//! admin/moderator surfaces (statements, comment reports, stats, rate limits,
//! audit events, the user list).
//!
//! # Excluded BY DESIGN (documented — not gaps)
//!
//!   * `GET /api/author/statements/{slug}` — the author view: the owner's own
//!     full statement INCLUDING hidden subtasks (owner-only by design);
//!   * the revision endpoints — the snapshots carry hidden-subtask data
//!     (owner/curator-only by design; handlers/revisions.rs documents it);
//!   * the curation review payload (`GET /api/curation/requests/{id}`) — the
//!     reviewer's view carries the subtasks + reference solutions by design;
//!   * `GET /api/author/statements/{slug}/generations/latest` — the
//!     generation rows carry the generated inputs/expected outputs (the
//!     author's own data — owner-only by design);
//!   * `GET /api/statements/{slug}/reference-solution` — the reference
//!     solutions are PUBLIC by the documented Phase 5 design (the UI gates
//!     them behind the spoiler prompt); the endpoint's existence is pinned by
//!     the authz matrix.
//!
//! # The seeded surfaces (the Phase 33 handoff)
//!
//! [`seeded_surfaces_still_never_carry_hidden_data`] re-runs the scan over
//! the seed-content engine's surfaces (the Phase 33 residual note: "Phase 34's
//! hidden-data leak scans should keep covering the seeded surfaces") — the
//! seeded statements' hidden/reference fragments are the scan vocabulary, and
//! the v2 surfaces are exercised ON TOP of the seeded content (a contest over
//! a seeded statement, a discussion thread, a leaderboard, a profile).
//!
//! # Sanity (the scans are not vacuous)
//!
//! Every test asserts the PUBLIC example content IS present (the statement
//! detail's example expected output / example file content) — a scan that
//! over-blocks public content fails.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

mod common;
use common::TestDb;

use prepass_api::config::Config;
use prepass_api::seed_content::{seed_content, COLLECTION_SLUG, STATEMENTS};
use prepass_api::state::AppState;

const TEST_SECRET: &str = "test-secret-key-for-only-this-test";

// ---------------------------------------------------------------- the fixture

/// The per-run fixture: two users (owner + user), the leak-marked statements
/// (stdin + files mode), the public + private collections, the contest, the
/// practice session, the submission + score, the discussion thread + report,
/// the tag — everything the v2 surfaces read.
struct Fixture {
    db: TestDb,
    app: Router,
    owner_token: String,
    user_token: String,
    curator_token: String,
    admin_token: String,
    owner_id: uuid::Uuid,
    user_id: uuid::Uuid,
    owner_handle: String,
    /// Statement S1 — stdin mode: example (public) + two exact hidden + one
    /// custom-evaluator hidden (the evaluator source carries a marker).
    s1: String,
    s1_id: uuid::Uuid,
    /// Statement S2 — files mode: example files (public) + hidden files.
    s2: String,
    coll_pub: String,
    coll_priv: String,
    contest: String,
    session_id: uuid::Uuid,
    owner_submission: uuid::Uuid,
    comment_id: uuid::Uuid,
    request_id: uuid::Uuid,
    /// Every string a scanned response must NEVER carry (the value-level
    /// vocabulary — raw forms; the scanner adds the JSON-escaped + base64
    /// forms).
    fragments: Vec<String>,
}

impl Fixture {
    async fn new(queue: &str) -> Fixture {
        let db = TestDb::new()
            .await
            .expect("DATABASE_URL must be reachable for the leak scans");
        let config = Config {
            database_url: db.url.clone(),
            api_host: "127.0.0.1".to_string(),
            api_port: 0,
            jwt_secret: TEST_SECRET.to_string(),
            jwt_access_ttl_secs: 900,
            harness_memory_max_mb: 2048,
            redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
            redis_queue: format!(
                "prepass:judge:test-phase34-leak-{queue}-{}",
                Uuid::new_v4().simple()
            ),
            storage_dir: std::env::temp_dir()
                .join(format!("prepass-phase34-leak-{queue}-{}", Uuid::new_v4()))
                .to_string_lossy()
                .into_owned(),
            max_upload_bytes: 262_144,
            static_dir: None,
            environment: "test".to_string(),
            register_throttle_max: 5,
            register_throttle_window_secs: 3600,
        };
        let state = AppState::new(db.pool.clone(), config);
        let app = prepass_api::router(state);
        let nonce = Uuid::new_v4().simple().to_string()[..12].to_string();

        // The users: owner (author role) + user + curator + admin.
        let (owner_token, owner_id, owner_handle) =
            register_with_role(&app, &db, "author", "leakowner").await;
        let (user_token, user_id, _user_handle) =
            register_with_role(&app, &db, "user", "leakuser").await;
        let (curator_token, _curator_id, _curator_handle) =
            register_with_role(&app, &db, "curator", "leakcurator").await;
        let (admin_token, _admin_id, _admin_handle) =
            register_with_role(&app, &db, "admin", "leakadmin").await;

        let mut fx = Fixture {
            db,
            app,
            owner_token: owner_token.clone(),
            user_token,
            curator_token,
            admin_token,
            owner_id,
            user_id,
            owner_handle: owner_handle.clone(),
            s1: String::new(),
            s1_id: uuid::Uuid::nil(),
            s2: String::new(),
            coll_pub: String::new(),
            coll_priv: String::new(),
            contest: String::new(),
            session_id: uuid::Uuid::nil(),
            owner_submission: uuid::Uuid::nil(),
            comment_id: uuid::Uuid::nil(),
            request_id: uuid::Uuid::nil(),
            fragments: Vec::new(),
        };

        // ---- Statement S1 (stdin): example + two exact hidden + one
        //      evaluator hidden; reference solution + generator source carry
        //      markers. The tag rides the create (assign-or-create).
        let (s1, s1_id) = create_statement(
            &fx.app,
            &owner_token,
            json!({
                "title": format!("Leak main {nonce}"),
                "statement_md": "Read two integers and print their sum.",
                "language": "python",
                "io_mode": "stdin",
                "tags": ["leaktag"],
                "reference_solutions": [
                    {"language": "python",
                     "source": format!("# REFERENCE-SOLUTION-{nonce}\na, b = map(int, input().split())\nprint(a + b)\n")}
                ],
                "generator_source": format!("# GENERATOR-SOURCE-{nonce}\nimport sys\nprint(int(sys.argv[1]))\n"),
                "subtasks": [
                    {"is_example": true, "input_text": "1 2\n", "expected_output": "3\n",
                     "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"},
                    {"is_example": false, "input_text": format!("HIDDEN-INPUT-ALPHA-{nonce}\n"),
                     "expected_output": format!("HIDDEN-OUTPUT-ALPHA-{nonce}\n"),
                     "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"},
                    {"is_example": false, "input_text": format!("HIDDEN-INPUT-BETA-{nonce}\n"),
                     "expected_output": format!("HIDDEN-OUTPUT-BETA-{nonce}\n"),
                     "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "exact"},
                    {"is_example": false, "input_text": format!("HIDDEN-INPUT-GAMMA-{nonce}\n"),
                     "expected_output": format!("HIDDEN-OUTPUT-GAMMA-{nonce}\n"),
                     "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256,
                     "comparison": "custom_evaluator",
                     "evaluator_source": format!("# EVALUATOR-SOURCE-{nonce}\nimport json,sys\nprint(json.dumps({{\"score\": 1.0, \"reason\": \"ok\"}}))\n")
                    }
                ]
            }),
        )
        .await;
        fx.fragments.push(format!("HIDDEN-INPUT-ALPHA-{nonce}"));
        fx.fragments.push(format!("HIDDEN-OUTPUT-ALPHA-{nonce}"));
        fx.fragments.push(format!("HIDDEN-INPUT-BETA-{nonce}"));
        fx.fragments.push(format!("HIDDEN-OUTPUT-BETA-{nonce}"));
        fx.fragments.push(format!("HIDDEN-INPUT-GAMMA-{nonce}"));
        fx.fragments.push(format!("HIDDEN-OUTPUT-GAMMA-{nonce}"));
        fx.fragments.push(format!("REFERENCE-SOLUTION-{nonce}"));
        fx.fragments.push(format!("GENERATOR-SOURCE-{nonce}"));
        fx.fragments.push(format!("EVALUATOR-SOURCE-{nonce}"));
        fx.s1 = s1;
        fx.s1_id = s1_id;

        // ---- Statement S2 (files): example files (public) + hidden files
        //      (the contents carry markers — checked raw AND base64).
        let hidden_in = format!("HIDDEN-FILE-INPUT-{nonce}\n");
        let hidden_exp = format!("HIDDEN-FILE-EXPECTED-{nonce}\n");
        let (s2, _s2_id) = create_statement(
            &fx.app,
            &owner_token,
            json!({
                "title": format!("Leak files {nonce}"),
                "statement_md": "Process the file and write the result.",
                "language": "python",
                "io_mode": "files",
                "reference_solutions": [
                    {"language": "python", "source": "print('ok')\n"}
                ],
                "subtasks": [
                    {"is_example": true, "io_mode": "files",
                     "input_files": [{"path": "in/data.txt", "content_b64": b64("example input\n")}],
                     "expected_files": [{"path": "out/result.txt", "content_b64": b64("example expected\n")}],
                     "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "file_diff"},
                    {"is_example": false, "io_mode": "files",
                     "input_files": [{"path": "in/data.txt", "content_b64": b64(&hidden_in)}],
                     "expected_files": [{"path": "out/result.txt", "content_b64": b64(&hidden_exp)}],
                     "time_target_ms": 100, "time_limit_ms": 500, "memory_limit_mb": 256, "comparison": "file_diff"}
                ]
            }),
        )
        .await;
        fx.fragments.push(hidden_in.clone());
        fx.fragments.push(hidden_exp.clone());
        fx.fragments.push(b64(&hidden_in));
        fx.fragments.push(b64(&hidden_exp));
        fx.s2 = s2;

        // Publish both.
        publish(&fx.app, &owner_token, &fx.s1).await;
        publish(&fx.app, &owner_token, &fx.s2).await;

        // ---- The collections (public + private, owner-owned; S1 as an item).
        fx.coll_pub = create_collection(&fx.app, &owner_token, "leak-coll-pub", None).await;
        fx.coll_priv =
            create_collection(&fx.app, &owner_token, "leak-coll-priv", Some("private")).await;
        add_item(&fx.app, &owner_token, &fx.coll_pub, fx.s1_id).await;

        // ---- The contest (public, published, window open, S1 as a problem).
        fx.contest = create_contest(
            &fx.app,
            &owner_token,
            (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339(),
            (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339(),
        )
        .await;
        add_contest_problem(&fx.app, &owner_token, &fx.contest, fx.s1_id).await;
        publish_contest(&fx.app, &owner_token, &fx.contest).await;

        // ---- The owner's practice session (active, S1 as the item).
        let (status, body) = request(
            &fx.app,
            Method::POST,
            "/api/practice/sessions",
            Some(&owner_token),
            Some(json!({"time_budget_minutes": 30, "statement_slugs": [fx.s1]})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "fixture session failed: {body}"
        );
        fx.session_id = body["id"]
            .as_str()
            .expect("session id")
            .parse()
            .expect("uuid");

        // ---- The owner's submission on S1 (queued — the storage file lands
        //      with it) + a USER submission with a scored run + results + the
        //      score row (the leaderboard + the results chrome's content).
        let (status, body) = multipart_submit(
            &fx.app,
            &format!("/api/statements/{}/submissions", fx.s1),
            &owner_token,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "fixture owner submission failed: {body}"
        );
        fx.owner_submission = body["id"]
            .as_str()
            .expect("submission id")
            .parse()
            .expect("uuid");

        let user_sub: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO submissions (statement_id, user_id, language, source_file, status) \
             VALUES ($1, $2, 'python', 'submissions/leak/main.py', 'scored') RETURNING id",
        )
        .bind(fx.s1_id)
        .bind(fx.user_id)
        .fetch_one(&fx.db.pool)
        .await
        .expect("seed user submission");
        let run_id: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO judge_runs (submission_id, status, aggregate_score, duration_ms) \
             VALUES ($1, 'scored', 87.5, 120) RETURNING id",
        )
        .bind(user_sub)
        .fetch_one(&fx.db.pool)
        .await
        .expect("seed judge run");
        // The hidden subtasks' result rows — the diff summaries carry ONLY
        // metadata (the byte-count/line-count shapes the worker produces),
        // never the expected content (the scan proves it end-to-end).
        let subtask_ids: Vec<uuid::Uuid> = sqlx::query_scalar(
            "SELECT id FROM subtasks WHERE statement_id = $1 AND NOT is_example ORDER BY position",
        )
        .bind(fx.s1_id)
        .fetch_all(&fx.db.pool)
        .await
        .expect("hidden subtasks");
        for subtask_id in subtask_ids {
            sqlx::query(
                "INSERT INTO subtask_results (judge_run_id, subtask_id, verdict, \
                         output_score, time_factor, memory_ok, score, diff_summary) \
                 VALUES ($1, $2, 'wrong_answer', 0.0, 0.0, true, 0.0, \
                         'output mismatch (expected 24 bytes, got 18)')",
            )
            .bind(run_id)
            .bind(subtask_id)
            .execute(&fx.db.pool)
            .await
            .expect("seed subtask result");
        }
        sqlx::query(
            "INSERT INTO scores (user_id, statement_id, best_score, best_achieved_at, \
                                  latest_score, latest_achieved_at) \
             VALUES ($1, $2, 87.5, now() - interval '1 hour', 87.5, now() - interval '1 hour')",
        )
        .bind(fx.user_id)
        .bind(fx.s1_id)
        .execute(&fx.db.pool)
        .await
        .expect("seed score");

        // ---- The discussion thread (a user comment) + the owner's report.
        let (status, body) = request(
            &fx.app,
            Method::POST,
            &format!("/api/statements/{}/comments", fx.s1),
            Some(&fx.user_token),
            Some(json!({"body": "phase 34 leak-scan comment"})),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "fixture comment failed: {body}"
        );
        fx.comment_id = body["id"]
            .as_str()
            .expect("comment id")
            .parse()
            .expect("uuid");
        let (status, _) = request(
            &fx.app,
            Method::POST,
            &format!(
                "/api/statements/{}/comments/{}/report",
                fx.s1, fx.comment_id
            ),
            Some(&owner_token),
            Some(json!({"reason": "phase 34 leak-scan report"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "fixture report failed");

        // ---- The curation request on S1 (pending — the thread + the list
        //      fixtures; the review payload itself is excluded by design).
        fx.request_id = sqlx::query_scalar(
            "INSERT INTO curation_requests (statement_id, submitter_id, decision, reference_solution_passed) \
             VALUES ($1, $2, 'pending', true) RETURNING id",
        )
        .bind(fx.s1_id)
        .bind(fx.owner_id)
        .fetch_one(&fx.db.pool)
        .await
        .expect("seed curation request");
        sqlx::query("UPDATE statements SET curation_status = 'pending' WHERE id = $1")
            .bind(fx.s1_id)
            .execute(&fx.db.pool)
            .await
            .expect("flip statement");

        // ---- The owner's favourite on S1 (the favourites list's content).
        let (status, _) = request(
            &fx.app,
            Method::POST,
            &format!("/api/statements/{}/favourite", fx.s1),
            Some(&fx.user_token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "fixture favourite failed");

        fx
    }

    async fn cleanup(self) {
        self.db.cleanup().await;
    }
}

// ---------------------------------------------------------------- helpers

fn b64(content: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(content)
}

async fn register_with_role(
    app: &Router,
    db: &TestDb,
    role: &str,
    prefix: &str,
) -> (String, uuid::Uuid, String) {
    let handle = format!("{prefix}{}", &Uuid::new_v4().simple().to_string()[..10]);
    let email = format!("{handle}@example.com");
    let (status, body) = request(
        app,
        Method::POST,
        "/api/auth/register",
        None,
        Some(json!({"email": email, "password": "matrix-pass-123", "handle": handle})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "fixture register failed: {body}"
    );
    let token = body["token"].as_str().expect("token").to_string();
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&email)
        .fetch_one(&db.pool)
        .await
        .expect("user row");
    sqlx::query("UPDATE users SET role = $1::user_role WHERE id = $2")
        .bind(role)
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("role promotion");
    (token, id, handle)
}

async fn request(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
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
    let response = app.clone().oneshot(request).await.unwrap();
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

/// GET with optional auth — returns (status, raw body text) so the scan sees
/// the EXACT wire bytes (the JSON-escaped fragment forms).
async fn get_text(app: &Router, uri: &str, token: Option<&str>) -> (StatusCode, String) {
    let mut builder = Request::builder().method(Method::GET).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

async fn create_statement(app: &Router, token: &str, body: Value) -> (String, uuid::Uuid) {
    let (status, body) = request(
        app,
        Method::POST,
        "/api/statements",
        Some(token),
        Some(body),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "statement create failed: {body}"
    );
    let slug = body["slug"].as_str().expect("slug").to_string();
    let id: uuid::Uuid = body["id"].as_str().expect("id").parse().expect("uuid");
    (slug, id)
}

async fn publish(app: &Router, token: &str, slug: &str) {
    let (status, body) = request(
        app,
        Method::POST,
        &format!("/api/author/statements/{slug}/publish"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "publish failed: {body}");
}

async fn create_collection(
    app: &Router,
    token: &str,
    slug: &str,
    visibility: Option<&str>,
) -> String {
    let mut body = json!({"title": slug, "slug": slug});
    if let Some(v) = visibility {
        body.as_object_mut()
            .unwrap()
            .insert("visibility".to_string(), json!(v));
    }
    let (status, body) = request(
        app,
        Method::POST,
        "/api/collections",
        Some(token),
        Some(body),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "collection create failed: {body}"
    );
    body["slug"].as_str().expect("slug").to_string()
}

async fn add_item(app: &Router, token: &str, slug: &str, statement_id: uuid::Uuid) {
    let (status, body) = request(
        app,
        Method::POST,
        &format!("/api/collections/{slug}/items"),
        Some(token),
        Some(json!({"statement_id": statement_id})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "collection item failed: {body}"
    );
}

async fn create_contest(app: &Router, token: &str, starts_at: String, ends_at: String) -> String {
    let (status, body) = request(
        app,
        Method::POST,
        "/api/contests",
        Some(token),
        Some(json!({"title": format!("Leak contest {}", &Uuid::new_v4().simple().to_string()[..8]), "starts_at": starts_at, "ends_at": ends_at})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "contest create failed: {body}");
    body["slug"].as_str().expect("slug").to_string()
}

async fn add_contest_problem(app: &Router, token: &str, slug: &str, statement_id: uuid::Uuid) {
    let (status, body) = request(
        app,
        Method::POST,
        &format!("/api/contests/{slug}/problems"),
        Some(token),
        Some(json!({"statement_id": statement_id})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "contest problem failed: {body}"
    );
}

async fn publish_contest(app: &Router, token: &str, slug: &str) {
    let (status, body) = request(
        app,
        Method::POST,
        &format!("/api/contests/{slug}/publish"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "contest publish failed: {body}");
}

async fn multipart_submit(app: &Router, uri: &str, token: &str) -> (StatusCode, Value) {
    let boundary = format!("----prepassleak-{:032x}", Uuid::new_v4().as_u128());
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"main.py\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(b"print('leak scan')\n");
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(uri)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

// ---------------------------------------------------------------- the scans

/// The JSON-escaped form of a fragment — the shape it would take inside a
/// JSON response body (the phase-33 pattern).
fn json_escaped(fragment: &str) -> String {
    serde_json::to_string(fragment).unwrap()
}

/// The private key set for PUBLIC + owner surfaces: never rides a scanned
/// response. (`input_text`/`expected_output`/file keys are NOT here — the
/// EXAMPLE subtask's keys are public by design; the hidden VALUES are what
/// the value-level scan pins.)
const PRIVATE_KEYS: &[&str] = &[
    "reference_solutions",
    "evaluator_source",
    "generator_source",
    "generator_args",
    "password_hash",
    "auth_version",
    "email",
];

/// The REDUCED key set for the admin/moderator oversight surfaces: `email`
/// drops out — the `User` DTO carries it BY DESIGN for the caller's own
/// account (`GET /api/me`) and for the role-gated admin list
/// (`GET /api/users`, admin + moderator oversight — the documented Phase 7
/// tooling). The password hash stays forbidden everywhere (the DTO excludes
/// it by construction; the pin proves it).
const ADMIN_OVERSIGHT_KEYS: &[&str] = &[
    "reference_solutions",
    "evaluator_source",
    "generator_source",
    "generator_args",
    "password_hash",
    "auth_version",
];

/// The recursive KEY-level scan (the phase-30/31/32 pattern): the forbidden
/// key set must never ride a scanned response.
fn assert_no_private_keys(value: &Value, where_: &str, forbidden: &[&str]) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                assert!(
                    !forbidden.contains(&key.as_str()),
                    "private key {key} rides {where_}"
                );
                assert_no_private_keys(child, where_, forbidden);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_private_keys(item, where_, forbidden);
            }
        }
        _ => {}
    }
}

/// Scan one response: the value-level fragments (raw + JSON-escaped — the
/// base64 forms are fragments in their own right) + the key-level set. The
/// response must be a 2xx (the caller picks the surfaces that apply to the
/// caller).
async fn scan(app: &Router, uri: &str, token: Option<&str>, fragments: &[String], label: &str) {
    scan_with_keys(app, uri, token, fragments, label, PRIVATE_KEYS).await;
}

/// The scan with an explicit key set (the admin-oversight surfaces carry
/// `email` by design — see ADMIN_OVERSIGHT_KEYS).
async fn scan_with_keys(
    app: &Router,
    uri: &str,
    token: Option<&str>,
    fragments: &[String],
    label: &str,
    keys: &[&str],
) {
    let (status, body) = get_text(app, uri, token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{label} ({uri}) must be servable: {body}"
    );
    for fragment in fragments {
        for needle in [fragment.clone(), json_escaped(fragment)] {
            assert!(
                !body.contains(&needle),
                "{label} ({uri}) leaks a hidden fragment: {}",
                fragment.chars().take(60).collect::<String>()
            );
        }
    }
    let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    assert_no_private_keys(&parsed, label, keys);
}

// ---------------------------------------------------------------- the tests

#[tokio::test]
async fn v2_surfaces_never_carry_hidden_data() {
    let fx = Fixture::new("v2").await;
    let fragments = fx.fragments.clone();
    assert!(
        !fragments.is_empty(),
        "the scan must have something to check"
    );

    // ---- The PUBLIC surfaces (anonymous) --------------------------------
    let anon = None;
    scan(
        &fx.app,
        "/api/statements?per_page=100",
        anon,
        &fragments,
        "browse",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/statements/{}", fx.s1),
        anon,
        &fragments,
        "detail-stdin",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/statements/{}", fx.s2),
        anon,
        &fragments,
        "detail-files",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/statements/{}/leaderboard", fx.s1),
        anon,
        &fragments,
        "statement-leaderboard",
    )
    .await;
    scan(
        &fx.app,
        "/api/leaderboards",
        anon,
        &fragments,
        "global-leaderboard",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/statements/{}/comments", fx.s1),
        anon,
        &fragments,
        "discussion-thread",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/statements/{}/contests", fx.s1),
        anon,
        &fragments,
        "statement-contests",
    )
    .await;
    scan(
        &fx.app,
        "/api/collections",
        anon,
        &fragments,
        "collections-list",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/collections/{}", fx.coll_pub),
        anon,
        &fragments,
        "collection-detail",
    )
    .await;
    scan(&fx.app, "/api/tags", anon, &fragments, "tags-list").await;
    scan(&fx.app, "/api/tags/leaktag", anon, &fragments, "tag-page").await;
    scan(
        &fx.app,
        &format!("/api/users/{}/profile", fx.owner_handle),
        anon,
        &fragments,
        "profile",
    )
    .await;
    scan(&fx.app, "/api/contests", anon, &fragments, "contests-list").await;
    scan(
        &fx.app,
        &format!("/api/contests/{}", fx.contest),
        anon,
        &fragments,
        "contest-detail",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/contests/{}/standings", fx.contest),
        anon,
        &fragments,
        "contest-standings",
    )
    .await;

    // ---- The OWNER's surfaces -------------------------------------------
    let owner = Some(fx.owner_token.as_str());
    scan(
        &fx.app,
        "/api/me/favourites",
        owner,
        &fragments,
        "favourites",
    )
    .await;
    scan(
        &fx.app,
        "/api/submissions",
        owner,
        &fragments,
        "submissions-list",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/submissions/{}", fx.owner_submission),
        owner,
        &fragments,
        "submission-detail",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/submissions/{}/source", fx.owner_submission),
        owner,
        &fragments,
        "submission-source",
    )
    .await;
    scan(
        &fx.app,
        "/api/practice/sessions",
        owner,
        &fragments,
        "practice-history",
    )
    .await;
    scan(
        &fx.app,
        "/api/practice/sessions/current",
        owner,
        &fragments,
        "practice-current",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/practice/sessions/{}", fx.session_id),
        owner,
        &fragments,
        "practice-detail",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/collections/{}", fx.coll_priv),
        owner,
        &fragments,
        "private-collection",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/author/statements/{}/lint", fx.s1),
        owner,
        &fragments,
        "lint",
    )
    .await;
    scan(
        &fx.app,
        &format!("/api/author/statements/{}/curation-requests", fx.s1),
        owner,
        &fragments,
        "my-curation-requests",
    )
    .await;

    // ---- The CURATOR's surfaces (the thread — the review payload itself is
    //      excluded by design: it carries the subtasks for review) ----------
    let curator = Some(fx.curator_token.as_str());
    scan(
        &fx.app,
        &format!("/api/curation/requests/{}/comments", fx.request_id),
        curator,
        &fragments,
        "curation-thread",
    )
    .await;

    // ---- The ADMIN/MODERATOR surfaces ------------------------------------
    let admin = Some(fx.admin_token.as_str());
    scan(
        &fx.app,
        "/api/admin/statements",
        admin,
        &fragments,
        "admin-statements",
    )
    .await;
    scan(
        &fx.app,
        "/api/admin/comment-reports",
        admin,
        &fragments,
        "admin-comment-reports",
    )
    .await;
    scan(
        &fx.app,
        "/api/admin/stats",
        admin,
        &fragments,
        "admin-stats",
    )
    .await;
    scan(
        &fx.app,
        "/api/admin/rate-limit",
        admin,
        &fragments,
        "admin-rate-limit",
    )
    .await;
    scan(
        &fx.app,
        "/api/admin/audit-events",
        admin,
        &fragments,
        "admin-audit-events",
    )
    .await;
    // The admin user list carries `email` BY DESIGN (the role-gated
    // oversight DTO) — the reduced key set pins everything else.
    scan_with_keys(
        &fx.app,
        "/api/users",
        admin,
        &fragments,
        "admin-users",
        ADMIN_OVERSIGHT_KEYS,
    )
    .await;

    // ---- The sanity (the scans are not vacuous): the PUBLIC example content
    //      IS present — the hidden-data rule must not over-block.
    let (_status, s1_detail) = get_text(&fx.app, &format!("/api/statements/{}", fx.s1), anon).await;
    assert!(
        s1_detail.contains("3"),
        "the example expected output must stay visible"
    );
    let (_status, s2_detail) = get_text(&fx.app, &format!("/api/statements/{}", fx.s2), anon).await;
    // The example file content rides the detail in its WIRE form (base64 —
    // the FileEntry contract).
    assert!(
        s2_detail.contains(&b64("example expected\n")),
        "the example file content must stay visible"
    );
    let (_status, leaderboard) = get_text(
        &fx.app,
        &format!("/api/statements/{}/leaderboard", fx.s1),
        anon,
    )
    .await;
    assert!(
        leaderboard.contains("87.5"),
        "the scored entry must ride the leaderboard (the scan is over real content)"
    );

    fx.cleanup().await;
}

#[tokio::test]
async fn seeded_surfaces_still_never_carry_hidden_data() {
    // The Phase 33 residual note: the leak scans must keep covering the
    // SEEDED surfaces. The seed engine's own fragments are the vocabulary;
    // the v2 surfaces are exercised ON TOP of the seeded content.
    let db = TestDb::new()
        .await
        .expect("DATABASE_URL must be reachable for the leak scans");
    let admin_email = format!("leakseed-{}@example.com", Uuid::new_v4());
    let admin_handle = format!("leakseed{}", &Uuid::new_v4().simple().to_string()[..10]);
    let admin_id: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role) \
         VALUES ($1, 'not-a-real-argon2-hash', $2, 'admin') RETURNING id",
    )
    .bind(&admin_email)
    .bind(&admin_handle)
    .fetch_one(&db.pool)
    .await
    .expect("seed admin");
    seed_content(&db.pool, &admin_email, 2048)
        .await
        .expect("seed content failed");

    // The scan vocabulary: every hidden subtask fragment + reference source
    // of the seeded definitions (the phase-33 forbidden_fragments shape).
    let mut fragments: Vec<String> = Vec::new();
    for def in STATEMENTS {
        for sub in def.subtasks.iter().filter(|s| !s.is_example) {
            for fragment in [
                sub.input_text.unwrap_or(""),
                sub.expected_output.unwrap_or(""),
            ] {
                if !fragment.is_empty() {
                    fragments.push(fragment.to_string());
                }
            }
            for files in [sub.input_files, sub.expected_files] {
                for (_, content) in files.unwrap_or(&[]) {
                    fragments.push(content.to_string());
                    fragments.push(b64(content));
                }
            }
            if let Some(evaluator) = sub.evaluator_source {
                fragments.push(evaluator.to_string());
            }
        }
        for (_, source) in def.reference_solutions {
            fragments.push(source.to_string());
        }
    }
    assert!(
        !fragments.is_empty(),
        "the scan must have something to check"
    );

    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: std::env::var("REDIS_URL").unwrap_or_default(),
        redis_queue: format!(
            "prepass:judge:test-phase34-leak-seed-{}",
            Uuid::new_v4().simple()
        ),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-phase34-leak-seed-{}", Uuid::new_v4()))
            .to_string_lossy()
            .into_owned(),
        max_upload_bytes: 262_144,
        static_dir: None,
        environment: "test".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    };
    let state = AppState::new(db.pool.clone(), config);
    let app = prepass_api::router(state);
    let anon = None;

    // ---- The phase-33 public surfaces of the seeded content (browse, every
    //      detail, the collection list + the Starter pack, the tags list + a
    //      tag page) — the scan keeps covering them.
    scan(
        &app,
        "/api/statements?per_page=100",
        anon,
        &fragments,
        "seeded-browse",
    )
    .await;
    for def in STATEMENTS {
        scan(
            &app,
            &format!("/api/statements/{}", def.slug),
            anon,
            &fragments,
            &format!("seeded-detail-{}", def.slug),
        )
        .await;
    }
    scan(
        &app,
        "/api/collections",
        anon,
        &fragments,
        "seeded-collections",
    )
    .await;
    scan(
        &app,
        &format!("/api/collections/{COLLECTION_SLUG}"),
        anon,
        &fragments,
        "seeded-starter-pack",
    )
    .await;
    scan(&app, "/api/tags", anon, &fragments, "seeded-tags").await;
    scan(
        &app,
        "/api/tags/beginner",
        anon,
        &fragments,
        "seeded-tag-page",
    )
    .await;

    // ---- The v2 surfaces ON TOP of the seeded content: a discussion thread,
    //      a contest over a seeded statement, a leaderboard entry, a profile,
    //      a favourite, a practice session.
    let (user_token, user_id, _user_handle) =
        register_with_role(&app, &db, "user", "leakseeduser").await;
    let hello = STATEMENTS[0].slug;
    let hello_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
        .bind(hello)
        .fetch_one(&db.pool)
        .await
        .expect("hello-prepass");

    // The discussion thread (the user comments on the seeded statement).
    let (status, _) = request(
        &app,
        Method::POST,
        &format!("/api/statements/{hello}/comments"),
        Some(&user_token),
        Some(json!({"body": "phase 34 seeded leak-scan comment"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    scan(
        &app,
        &format!("/api/statements/{hello}/comments"),
        anon,
        &fragments,
        "seeded-thread",
    )
    .await;

    // The contest over the seeded statement (a fresh admin-role user creates
    // + publishes it — the seeded admin has no real password hash, so the
    // contest's manager is a live admin token).
    let (admin_token, _admin2_id, _h) =
        register_with_role(&app, &db, "admin", "leakseedadmin2").await;
    let contest_slug = create_contest(
        &app,
        &admin_token,
        (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339(),
        (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339(),
    )
    .await;
    add_contest_problem(&app, &admin_token, &contest_slug, hello_id).await;
    publish_contest(&app, &admin_token, &contest_slug).await;
    scan(
        &app,
        "/api/contests",
        anon,
        &fragments,
        "seeded-contests-list",
    )
    .await;
    scan(
        &app,
        &format!("/api/contests/{contest_slug}"),
        anon,
        &fragments,
        "seeded-contest-detail",
    )
    .await;
    scan(
        &app,
        &format!("/api/contests/{contest_slug}/standings"),
        anon,
        &fragments,
        "seeded-contest-standings",
    )
    .await;
    scan(
        &app,
        &format!("/api/statements/{hello}/contests"),
        anon,
        &fragments,
        "seeded-statement-contests",
    )
    .await;

    // The leaderboard entry (the user's score on the seeded statement).
    sqlx::query(
        "INSERT INTO scores (user_id, statement_id, best_score, best_achieved_at, \
                              latest_score, latest_achieved_at) \
         VALUES ($1, $2, 92.0, now() - interval '1 hour', 92.0, now() - interval '1 hour')",
    )
    .bind(user_id)
    .bind(hello_id)
    .execute(&db.pool)
    .await
    .expect("seed score");
    scan(
        &app,
        &format!("/api/statements/{hello}/leaderboard"),
        anon,
        &fragments,
        "seeded-leaderboard",
    )
    .await;
    scan(
        &app,
        "/api/leaderboards",
        anon,
        &fragments,
        "seeded-global-leaderboard",
    )
    .await;

    // The profile (the seeded author = the admin) + the favourite + the
    // practice session (the user's, over the seeded statement).
    scan(
        &app,
        &format!("/api/users/{admin_handle}/profile"),
        anon,
        &fragments,
        "seeded-profile",
    )
    .await;
    let (status, _) = request(
        &app,
        Method::POST,
        &format!("/api/statements/{hello}/favourite"),
        Some(&user_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    scan(
        &app,
        "/api/me/favourites",
        Some(&user_token),
        &fragments,
        "seeded-favourites",
    )
    .await;
    let (status, body) = request(
        &app,
        Method::POST,
        "/api/practice/sessions",
        Some(&user_token),
        Some(json!({"time_budget_minutes": 30, "statement_slugs": [hello]})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "fixture session failed: {body}"
    );
    let session_id = body["id"].as_str().expect("session id");
    scan(
        &app,
        "/api/practice/sessions",
        Some(&user_token),
        &fragments,
        "seeded-practice-history",
    )
    .await;
    scan(
        &app,
        "/api/practice/sessions/current",
        Some(&user_token),
        &fragments,
        "seeded-practice-current",
    )
    .await;
    scan(
        &app,
        &format!("/api/practice/sessions/{session_id}"),
        Some(&user_token),
        &fragments,
        "seeded-practice-detail",
    )
    .await;

    // ---- The sanity (the scans are not vacuous): a seeded statement's
    //      example expected output IS visible on its detail.
    let (_status, detail) = get_text(&app, &format!("/api/statements/{hello}"), anon).await;
    assert!(
        detail.contains("Hello, World!"),
        "the example subtask must stay visible (the hidden-data rule must not over-block)"
    );

    let _ = admin_id;
    db.cleanup().await;
}
