//! Phase 33: first-run content seeding — integration tests for the
//! `seed-content` engine (`prepass_api::seed_content`, driven by the
//! `seed-content` binary).
//!
//! Covers the acceptance contract:
//!   * the eight statements land PUBLISHED + curated + approved, authored by
//!     the seeded admin, with their subtasks (exactly one example, the rest
//!     hidden, all `is_current`), reference solutions, tag links and the
//!     revision-1 baseline;
//!   * every seeded statement passes the STORED-statement quality lint with
//!     ZERO findings — the publish gate's own engine — so the statements
//!     publish cleanly;
//!   * the official "Starter pack" collection (public + official, owned by
//!     the admin) contains all eight in order;
//!   * IDEMPOTENCY BY SLUG: a second run is a no-op (everything skipped, no
//!     duplicate rows anywhere, the collection reused);
//!   * the admin seed is a prerequisite (missing admin → a clear error);
//!   * a title taken by another statement skips just that statement (the
//!     duplicate-title lint would block it anyway);
//!   * the seeded content's PUBLIC surfaces (browse / detail / collections /
//!     tags) never carry hidden-subtask data, reference solutions or
//!     evaluator sources (the hidden-data rule — a value-level scan of the
//!     seeded statements' own hidden inputs/expected outputs/references);
//!   * a slug squatted by a user statement is skipped AND never leaks: the
//!     collection references the squatted row (the documented stance), but a
//!     DRAFT squatter stays invisible through the public collection + detail
//!     endpoints (the Phase 26 published+open filter).
//!
//! They are skipped with a warning when `DATABASE_URL` is unset or
//! unreachable.

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
    Router,
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

mod common;
use common::TestDb;

use prepass_api::config::Config;
use prepass_api::lint::lint_stored_statement;
use prepass_api::seed_content::{
    seed_content, SeedContentError, StatementOutcomeKind, COLLECTION_SLUG, STATEMENTS,
};
use prepass_api::state::AppState;

const ADMIN_EMAIL: &str = "seed-content-admin@example.com";

fn app_state(db: &TestDb) -> AppState {
    let config = Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: "test-secret-key-for-only-this-test".to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-api-test-{}", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .into_owned(),
        max_upload_bytes: 262_144,
        static_dir: None,
        environment: "development".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    };
    AppState::new(db.pool.clone(), config)
}

/// Insert the seeded admin the way the Phase 1 `seed` binary would (the
/// engine only needs the user row — the password hash is irrelevant here).
async fn insert_admin(pool: &sqlx::PgPool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO users (email, password_hash, handle, role)
         VALUES ($1, 'not-a-real-argon2-hash', 'seedcontentadmin', 'admin')
         RETURNING id",
    )
    .bind(ADMIN_EMAIL)
    .fetch_one(pool)
    .await
    .expect("failed to insert the test admin")
}

async fn statement_count(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM statements")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn subtask_count(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM subtasks")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn tag_link_count(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM statement_tags")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn revision_count(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM statement_revisions")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn collection_item_count(pool: &sqlx::PgPool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM collection_items")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn seeds_every_statement_published_with_subtasks_tags_and_revision() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_id = insert_admin(&db.pool).await;

    let report = seed_content(&db.pool, ADMIN_EMAIL, 2048)
        .await
        .expect("seed_content failed");

    // --- the report: everything inserted, the collection created ---
    assert_eq!(report.admin_id, admin_id);
    assert_eq!(report.statements.len(), STATEMENTS.len());
    assert!(
        report
            .statements
            .iter()
            .all(|s| s.kind == StatementOutcomeKind::Inserted),
        "expected every statement inserted: {:?}",
        report.statements
    );
    assert!(
        report.statements.iter().all(|s| s.warnings.is_empty()),
        "the shipped content must lint clean (no warnings either): {:?}",
        report.statements
    );
    assert!(report.collection.created);
    assert_eq!(report.collection.slug, COLLECTION_SLUG);
    assert_eq!(report.collection.items_added, STATEMENTS.len());
    assert_eq!(report.collection.items_total, STATEMENTS.len());

    // --- the statements: published, curated, approved, admin-authored ---
    for def in STATEMENTS {
        let row: Option<(Uuid, String, String, String, Option<i16>, serde_json::Value)> =
            sqlx::query_as(
                "SELECT id, slug, title, language::text, difficulty, reference_solutions
             FROM statements WHERE slug = $1",
            )
            .bind(def.slug)
            .fetch_optional(&db.pool)
            .await
            .unwrap();
        let (id, slug, title, language, difficulty, refs) = row.expect("statement missing");
        assert_eq!(slug, def.slug);
        assert_eq!(title, def.title);
        assert_eq!(language, def.language.as_str());
        assert!(
            difficulty.is_some_and(|d| (1..=5).contains(&d)),
            "{}: difficulty must be set within 1..=5",
            def.slug
        );
        assert_eq!(difficulty.unwrap(), def.difficulty);
        assert_eq!(
            refs.as_array().map(|a| a.len()),
            Some(def.reference_solutions.len())
        );
        for (lang, _) in def.reference_solutions {
            assert_eq!(
                *lang.as_str(),
                language,
                "{}: the reference language must match the statement language",
                def.slug
            );
        }

        let lifecycle: (String, String, String, Uuid) = sqlx::query_as(
            "SELECT status::text, category::text, curation_status::text, author_id
             FROM statements WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(lifecycle.0, "published", "{} must be published", def.slug);
        assert_eq!(lifecycle.1, "curated", "{} must be curated", def.slug);
        assert_eq!(
            lifecycle.2, "approved",
            "{} must be curator-approved",
            def.slug
        );
        assert_eq!(lifecycle.3, admin_id, "{} must be admin-authored", def.slug);

        // --- the subtasks: exactly the defined set, one example, current ---
        let subtasks: Vec<(i32, bool, bool, bool)> = sqlx::query_as(
            "SELECT position, is_example, hidden, is_current
             FROM subtasks WHERE statement_id = $1 ORDER BY position",
        )
        .bind(id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
        assert_eq!(
            subtasks.len(),
            def.subtasks.len(),
            "{}: subtask count",
            def.slug
        );
        assert_eq!(
            subtasks.iter().filter(|s| s.1).count(),
            1,
            "{}: exactly one example subtask",
            def.slug
        );
        for (position, is_example, hidden, is_current) in &subtasks {
            assert!(*is_current, "{}: seeded subtasks are all current", def.slug);
            assert_eq!(
                *hidden, !*is_example,
                "{}: hidden = NOT is_example",
                def.slug
            );
            let _ = position;
        }
        // The example is the FIRST definition subtask (position 0).
        assert!(subtasks[0].1, "{}: position 0 is the example", def.slug);

        // --- the tag links: exactly the defined tag names ---
        let tags: Vec<String> = sqlx::query_scalar(
            "SELECT t.name FROM statement_tags st JOIN tags t ON t.id = st.tag_id
             WHERE st.statement_id = $1 ORDER BY t.name",
        )
        .bind(id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
        let mut expected: Vec<&str> = def.tags.to_vec();
        expected.sort_unstable();
        let mut actual: Vec<&str> = tags.iter().map(|t| t.as_str()).collect();
        actual.sort_unstable();
        assert_eq!(actual, expected, "{}: tag links", def.slug);

        // --- the Phase 19 creation baseline ---
        let revisions: Vec<(i32, Uuid)> = sqlx::query_as(
            "SELECT revision_no, author_id FROM statement_revisions
             WHERE statement_id = $1 ORDER BY revision_no",
        )
        .bind(id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
        assert_eq!(
            revisions,
            vec![(1, admin_id)],
            "{}: exactly the revision-1 baseline",
            def.slug
        );
    }

    // --- the official Starter pack collection ---
    let (collection_id, is_official, visibility, owner): (Uuid, bool, String, Uuid) =
        sqlx::query_as(
            "SELECT id, is_official, visibility::text, owner_id FROM collections
             WHERE slug = $1",
        )
        .bind(COLLECTION_SLUG)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(is_official, "the Starter pack is official");
    assert_eq!(visibility, "public");
    assert_eq!(owner, admin_id, "the Starter pack is admin-owned");

    // The items: all eight, in definition order (positions 0..n-1).
    let items: Vec<(i32, String)> = sqlx::query_as(
        "SELECT ci.position, s.slug FROM collection_items ci
         JOIN statements s ON s.id = ci.statement_id
         WHERE ci.collection_id = $1 ORDER BY ci.position, ci.id",
    )
    .bind(collection_id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    let expected_slugs: Vec<&str> = STATEMENTS.iter().map(|d| d.slug).collect();
    assert_eq!(items.len(), expected_slugs.len());
    for (i, (position, slug)) in items.iter().enumerate() {
        assert_eq!(*position as usize, i, "items are dense + ordered");
        assert_eq!(slug, expected_slugs[i], "item {i} is the next definition");
    }

    // --- THE PUBLISH GATE: every stored statement lints with ZERO findings
    // (the same engine the publish endpoint runs — errors OR warnings) ---
    let state = app_state(&db);
    for def in STATEMENTS {
        let id: Uuid = sqlx::query_scalar("SELECT id FROM statements WHERE slug = $1")
            .bind(def.slug)
            .fetch_one(&db.pool)
            .await
            .unwrap();
        let findings = lint_stored_statement(&state, id).await.unwrap();
        assert!(
            findings.is_empty(),
            "{}: the stored statement must lint clean, got {findings:?}",
            def.slug
        );
    }

    db.cleanup().await;
}

#[tokio::test]
async fn re_running_is_a_no_op_by_slug() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    insert_admin(&db.pool).await;

    let first = seed_content(&db.pool, ADMIN_EMAIL, 2048)
        .await
        .expect("first seed failed");
    assert_eq!(first.inserted(), STATEMENTS.len());

    let before = (
        statement_count(&db.pool).await,
        subtask_count(&db.pool).await,
        tag_link_count(&db.pool).await,
        revision_count(&db.pool).await,
        collection_item_count(&db.pool).await,
    );

    let second = seed_content(&db.pool, ADMIN_EMAIL, 2048)
        .await
        .expect("second seed failed");

    // Everything skipped — nothing duplicated, nothing overwritten.
    assert!(
        second
            .statements
            .iter()
            .all(|s| s.kind == StatementOutcomeKind::AlreadySeeded),
        "a re-run must skip every seeded statement: {:?}",
        second.statements
    );
    assert!(!second.collection.created, "the collection is reused");
    assert_eq!(second.collection.items_added, 0);
    assert_eq!(second.collection.items_total, STATEMENTS.len());

    let after = (
        statement_count(&db.pool).await,
        subtask_count(&db.pool).await,
        tag_link_count(&db.pool).await,
        revision_count(&db.pool).await,
        collection_item_count(&db.pool).await,
    );
    assert_eq!(before, after, "a re-run must not change any row count");
    assert_eq!(before.0, STATEMENTS.len() as i64);

    db.cleanup().await;
}

#[tokio::test]
async fn missing_admin_is_a_clear_error() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    // No admin seeded — the engine must refuse with the documented error
    // (never a silent fallback author).
    let err = seed_content(&db.pool, "nobody@example.com", 2048)
        .await
        .expect_err("seeding without an admin must fail");
    assert!(
        matches!(err, SeedContentError::AdminNotFound { .. }),
        "expected AdminNotFound, got {err:?}"
    );
    assert_eq!(statement_count(&db.pool).await, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn a_taken_title_skips_only_that_statement() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_id = insert_admin(&db.pool).await;

    // A user statement squatting the second definition's title under a
    // DIFFERENT slug (the slug check passes; the Phase 20 duplicate-title
    // lint would block publishing the seed's copy).
    let squatter_title = STATEMENTS[1].title;
    sqlx::query(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ('title-squatter', $1, 'x', 'python', 'stdin', $2)",
    )
    .bind(squatter_title)
    .bind(admin_id)
    .execute(&db.pool)
    .await
    .unwrap();

    let report = seed_content(&db.pool, ADMIN_EMAIL, 2048)
        .await
        .expect("seed failed");

    let outcomes: Vec<(&str, StatementOutcomeKind)> =
        report.statements.iter().map(|s| (s.slug, s.kind)).collect();
    assert_eq!(
        outcomes[1],
        (STATEMENTS[1].slug, StatementOutcomeKind::TitleTaken),
        "the title-squatted statement must be skipped: {outcomes:?}"
    );
    assert!(
        outcomes
            .iter()
            .filter(|(_, kind)| *kind == StatementOutcomeKind::Inserted)
            .count()
            == STATEMENTS.len() - 1,
        "every other statement must still seed: {outcomes:?}"
    );
    // The collection holds the seven that exist (the squatted one has no
    // seeded row to reference).
    assert_eq!(report.collection.items_total, STATEMENTS.len() - 1);
    assert_eq!(statement_count(&db.pool).await, STATEMENTS.len() as i64);

    db.cleanup().await;
}

// ---------------------------------------------------------------- the public
// surfaces (the hidden-data rule) + the slug-squat stance — the reviewer's
// additions: the seed inserts via direct SQL, so the leak rule + the
// collection's visibility filter are pinned HERE for the seeded content.

fn router(db: &TestDb) -> Router {
    prepass_api::router(app_state(db))
}

/// GET a URI unauthenticated; returns (status, raw body text).
async fn get_text(app: Router, uri: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// The JSON-escaped form of a fragment — the shape it would take inside a
/// JSON response body (newlines as `\n`, quotes escaped). Scanning for this
/// catches the fragment wherever it is serialized, multi-line included.
fn json_escaped(fragment: &str) -> String {
    serde_json::to_string(fragment).unwrap()
}

/// Every string a public response must NEVER carry for the seeded content:
/// the hidden subtasks' inputs/expected outputs, the reference solutions'
/// sources and the evaluator sources (the example subtask + the statement
/// markdown are public BY DESIGN and are not collected here).
fn forbidden_fragments() -> Vec<String> {
    let mut out = Vec::new();
    for def in STATEMENTS {
        for sub in def.subtasks.iter().filter(|s| !s.is_example) {
            for fragment in [
                sub.input_text.unwrap_or(""),
                sub.expected_output.unwrap_or(""),
            ] {
                if !fragment.is_empty() {
                    out.push(fragment.to_string());
                }
            }
            for files in [sub.input_files, sub.expected_files] {
                for (_, content) in files.unwrap_or(&[]) {
                    out.push(content.to_string());
                }
            }
            if let Some(evaluator) = sub.evaluator_source {
                out.push(evaluator.to_string());
            }
        }
        for (_, source) in def.reference_solutions {
            out.push(source.to_string());
        }
    }
    out
}

/// Recursive scan: the private KEY SET must not ride any public surface of
/// the seeded content (the leak pin — value-level checks live in the test
/// itself; the example subtask's input/expected keys are public by design,
/// so they are NOT in this list).
fn assert_no_private_keys(value: &Value, where_: &str) {
    const FORBIDDEN: &[&str] = &[
        "reference_solutions",
        "evaluator_source",
        "generator_source",
        "generator_args",
        "password_hash",
        "email",
    ];
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                assert!(
                    !FORBIDDEN.contains(&key.as_str()),
                    "{where_}: private key {key} must never ride a public surface"
                );
                assert_no_private_keys(child, where_);
            }
        }
        Value::Array(items) => {
            for item in items {
                assert_no_private_keys(item, where_);
            }
        }
        _ => {}
    }
}

#[tokio::test]
async fn public_surfaces_never_carry_hidden_or_reference_data() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    insert_admin(&db.pool).await;
    seed_content(&db.pool, ADMIN_EMAIL, 2048)
        .await
        .expect("seed failed");

    let app = router(&db);
    let fragments = forbidden_fragments();
    assert!(
        !fragments.is_empty(),
        "the scan must have something to check"
    );

    // The public surfaces of the seeded content: browse, every statement
    // detail, the collections list + the Starter pack, the tags list + one
    // tag page. All UNAUTHENTICATED — what a visitor sees.
    let mut uris: Vec<String> = vec![
        "/api/statements?per_page=100",
        "/api/collections",
        "/api/tags",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for def in STATEMENTS {
        uris.push(format!("/api/statements/{}", def.slug));
    }
    uris.push(format!("/api/collections/{COLLECTION_SLUG}"));
    uris.push("/api/tags/beginner".to_string());

    for uri in &uris {
        let (status, body) = get_text(app.clone(), uri).await;
        assert_eq!(status, StatusCode::OK, "{uri} must be public");
        // The VALUE-level rule: no hidden-subtask input/expected output, no
        // reference-solution source, no evaluator source — anywhere in the
        // raw body (JSON-escaped form, multi-line included).
        for fragment in &fragments {
            assert!(
                !body.contains(&json_escaped(fragment)),
                "{uri} leaks a hidden/reference fragment: {}",
                fragment.chars().take(60).collect::<String>()
            );
        }
        // The KEY-level rule: the private key set never rides the response.
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        assert_no_private_keys(&parsed, uri);
    }

    // Sanity (the scan is not vacuous): the EXAMPLE is public — its expected
    // output renders on the statement detail.
    let (_status, hello_detail) = get_text(app, "/api/statements/hello-prepass").await;
    assert!(
        hello_detail.contains("Hello, World!"),
        "the example subtask must stay visible (the hidden-data rule must not over-block)"
    );

    db.cleanup().await;
}

#[tokio::test]
async fn a_squatted_slug_is_skipped_and_a_draft_squatter_never_leaks() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let admin_id = insert_admin(&db.pool).await;

    // A user statement squatting the FIRST definition's slug — DRAFT status,
    // a distinct title (so the skip comes from the slug check, not the
    // duplicate-title lint). The seed must skip it AND the collection must
    // never surface it while it is a draft.
    let squatted_slug = STATEMENTS[0].slug;
    let squatter_title = "My own private hello";
    let squatter_id: Uuid = sqlx::query_scalar(
        "INSERT INTO statements (slug, title, statement_md, language, io_mode, author_id)
         VALUES ($1, $2, 'x', 'python', 'stdin', $3)
         RETURNING id",
    )
    .bind(squatted_slug)
    .bind(squatter_title)
    .bind(admin_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let report = seed_content(&db.pool, ADMIN_EMAIL, 2048)
        .await
        .expect("seed failed");

    // The stance (pinned): the squatted slug is LEFT ALONE (AlreadySeeded) —
    // the seed never inserts over it, and the collection references the
    // EXISTING row (the documented skip-if-exists behavior).
    assert_eq!(
        report.statements[0].kind,
        StatementOutcomeKind::AlreadySeeded,
        "a squatted slug must skip: {:?}",
        report.statements
    );
    let seeded_titles: Vec<String> =
        sqlx::query_scalar("SELECT title FROM statements WHERE slug = $1")
            .bind(squatted_slug)
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        seeded_titles,
        vec![squatter_title.to_string()],
        "the squatter must survive untouched (no seeded row inserted over it)"
    );

    // The collection references the squatted row (the documented stance —
    // 8 items at the DB level).
    let referenced: Option<Uuid> = sqlx::query_scalar(
        "SELECT ci.statement_id FROM collection_items ci
         JOIN collections c ON c.id = ci.collection_id
         WHERE c.slug = $1 AND ci.statement_id = $2",
    )
    .bind(COLLECTION_SLUG)
    .bind(squatter_id)
    .fetch_optional(&db.pool)
    .await
    .unwrap();
    assert!(
        referenced.is_some(),
        "the collection references the pre-existing row for the slug"
    );

    // ...but the DRAFT squatter never LEAKS through the public surfaces:
    // the collection's items list + item_count carry the Phase 26
    // published+open filter, and the detail endpoint 404s a draft.
    let app = router(&db);
    let (status, body) =
        get_text(app.clone(), &format!("/api/collections/{COLLECTION_SLUG}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains(squatter_title),
        "a draft squatter must not surface through the public collection"
    );
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        parsed["item_count"].as_i64(),
        Some(STATEMENTS.len() as i64 - 1),
        "item_count counts only the visible items (the draft is excluded)"
    );

    let (status, _) = get_text(app, &format!("/api/statements/{squatted_slug}")).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the draft squatter must 404 on the public detail endpoint"
    );

    db.cleanup().await;
}
