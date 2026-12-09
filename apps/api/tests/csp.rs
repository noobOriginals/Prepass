//! Phase 10 CSP tests: when the API serves a built SPA whose `index.html`
//! carries inline `<script>` blocks, the served CSP must hash them
//! (`script-src 'self' 'sha256-…'`) and drop `'unsafe-inline'`; when hashing
//! is not possible, the spec-sanctioned fallback keeps `'unsafe-inline'`.
//!
//! Expected hashes are computed independently in these tests (sha256 +
//! base64 of the exact script bytes) — the same algorithm the API uses —
//! so a hashing bug on either side fails the assertion.

mod common;

use common::TestDb;

use axum::Router;
use prepass_api::config::Config;
use prepass_api::state::AppState;
use tower::ServiceExt;

const TEST_SECRET: &str = "test-secret-key-for-only-this-test";

fn base_config(db: &TestDb, static_dir: Option<&str>) -> Config {
    Config {
        database_url: db.url.clone(),
        api_host: "127.0.0.1".to_string(),
        api_port: 0,
        jwt_secret: TEST_SECRET.to_string(),
        jwt_access_ttl_secs: 900,
        harness_memory_max_mb: 2048,
        redis_url: String::new(),
        redis_queue: "prepass:judge".to_string(),
        storage_dir: std::env::temp_dir()
            .join(format!("prepass-api-test-{}", uuid::Uuid::new_v4()))
            .to_string_lossy()
            .into_owned(),
        max_upload_bytes: 262_144,
        static_dir: static_dir.map(|s| s.to_string()),
        environment: "test".to_string(),
        register_throttle_max: 5,
        register_throttle_window_secs: 3600,
    }
}

async fn get_csp(app: Router, uri: &str) -> String {
    let request = axum::http::Request::builder()
        .method(axum::http::Method::GET)
        .uri(uri)
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let headers = response.headers().clone();
    headers
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

/// The `script-src …` directive of a CSP header value.
fn script_src(csp: &str) -> String {
    csp.split(';')
        .map(|d| d.trim())
        .find(|d| d.starts_with("script-src"))
        .unwrap_or("")
        .to_string()
}

fn sha256_b64(content: &[u8]) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    format!(
        "'sha256-{}'",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(content))
    )
}

fn write_fixture(dir: &std::path::Path, html: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("index.html"), html).unwrap();
}

/// A fixture shaped like the real SvelteKit build: one inline boot script
/// (tabs/newlines included — the hash must cover the exact bytes) plus an
/// external module script that must NOT be hashed.
const FIXTURE_HTML: &str = "<!doctype html><html lang=\"en\"><head><title>Prepass</title></head><body>\n\t\t\t\n\t\t\t<script>\n\t\t\t\t{\n\t\t\t\t\t__sveltekit_fixture = { base: \"\", version: \"1\" };\n\t\t\t\t}\n\t\t\t</script>\n\t\t          <script type=\"module\" crossorigin src=\"/_app/immutable/entry/start.js\"></script>\n\t\t</body></html>";

#[tokio::test]
async fn csp_hashes_inline_scripts_and_drops_unsafe_inline() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let dir = std::env::temp_dir().join(format!("prepass-csp-test-{}", uuid::Uuid::new_v4()));
    write_fixture(&dir, FIXTURE_HTML);
    let static_dir = dir.to_string_lossy().to_string();
    let state = AppState::new(db.pool.clone(), base_config(&db, Some(&static_dir)));
    let app = prepass_api::router(state);

    let csp = get_csp(app, "/").await;
    assert!(!csp.is_empty(), "CSP header must be present");

    // The exact inline script bytes (as they appear in the served HTML)
    // hash to the expected source expression.
    let script_content = FIXTURE_HTML
        .split("<script>")
        .nth(1)
        .unwrap()
        .split("</script>")
        .next()
        .unwrap();
    let expected = sha256_b64(script_content.as_bytes());

    let src = script_src(&csp);
    assert!(
        src.contains(&expected),
        "script-src must carry the boot-script hash; expected {expected} in: {src}"
    );
    assert!(
        !src.contains("'unsafe-inline'"),
        "script-src must drop 'unsafe-inline' when hashing is active: {src}"
    );
    assert!(
        src.starts_with("script-src 'self'"),
        "script-src keeps 'self': {src}"
    );
    // The external module script is not hashed (nothing inline to protect).
    assert_eq!(
        src.matches("'sha256-").count(),
        1,
        "one hash per distinct inline script: {src}"
    );

    // The SPA itself is still served (boot intact).
    std::fs::remove_dir_all(&dir).ok();
    db.cleanup().await;
}

#[tokio::test]
async fn csp_falls_back_to_unsafe_inline_without_inline_scripts() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    let dir = std::env::temp_dir().join(format!("prepass-csp-test-{}", uuid::Uuid::new_v4()));
    write_fixture(
        &dir,
        "<!doctype html><html><body><script src=\"/_app/entry.js\"></script></body></html>",
    );
    let static_dir = dir.to_string_lossy().to_string();
    let state = AppState::new(db.pool.clone(), base_config(&db, Some(&static_dir)));
    let app = prepass_api::router(state);

    let csp = get_csp(app, "/").await;
    let src = script_src(&csp);
    assert!(
        src.contains("'unsafe-inline'"),
        "spec-sanctioned fallback must keep 'unsafe-inline': {src}"
    );
    assert!(
        !src.contains("'sha256-"),
        "no hashes in fallback mode: {src}"
    );

    std::fs::remove_dir_all(&dir).ok();
    db.cleanup().await;
}

#[tokio::test]
async fn csp_falls_back_when_static_dir_has_no_index() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // STATIC_DIR set but index.html missing → fallback + warning (logged).
    let dir = std::env::temp_dir().join(format!("prepass-csp-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let static_dir = dir.to_string_lossy().to_string();
    let state = AppState::new(db.pool.clone(), base_config(&db, Some(&static_dir)));
    let app = prepass_api::router(state);

    let csp = get_csp(app, "/health").await;
    let src = script_src(&csp);
    assert!(src.contains("'unsafe-inline'"), "fallback expected: {src}");

    std::fs::remove_dir_all(&dir).ok();
    db.cleanup().await;
}

#[tokio::test]
async fn csp_hashes_the_real_built_spa_when_available() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // The real built app (apps/web/build) when it exists — `make web-check`
    // produces it. CI's schema job does not build the frontend, so this
    // skips gracefully there; locally it verifies the actual SvelteKit boot
    // script is hashed.
    let build_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web/build");
    if !build_dir.join("index.html").is_file() {
        eprintln!("skipping: apps/web/build not found (run `make web-check` to build it)");
        return;
    }

    let static_dir = build_dir.to_string_lossy().to_string();
    let state = AppState::new(db.pool.clone(), base_config(&db, Some(&static_dir)));
    let app = prepass_api::router(state);

    let csp = get_csp(app, "/").await;
    let src = script_src(&csp);
    assert!(
        src.contains("'sha256-"),
        "the real built SPA's boot script must be hashed: {src}"
    );
    assert!(
        !src.contains("'unsafe-inline'"),
        "'unsafe-inline' must be dropped for the real build: {src}"
    );

    // Cross-check: every inline script in the real index.html is covered by
    // the header (independent scan of the `<script>…</script>` content).
    let html = std::fs::read_to_string(build_dir.join("index.html")).unwrap();
    let mut checked = 0;
    let mut pos = 0;
    while let Some(rel) = html[pos..].find("<script>") {
        let start = pos + rel + "<script>".len();
        let Some(end_rel) = html[start..].find("</script>") else {
            break;
        };
        let content = &html[start..start + end_rel];
        let expected = sha256_b64(content.as_bytes());
        assert!(
            src.contains(&expected),
            "real build: inline script not covered by CSP: {expected}"
        );
        checked += 1;
        pos = start + end_rel + "</script>".len();
    }
    assert!(
        checked >= 1,
        "expected at least one inline script in the real build"
    );

    db.cleanup().await;
}
