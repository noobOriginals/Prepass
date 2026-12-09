//! Phase 8 API tests: health/readiness, security headers, static SPA
//! serving and the /api JSON catch-all.

mod common;

use common::TestDb;

use axum::http::{Method, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use prepass_api::config::Config;
use prepass_api::state::AppState;
use serde_json::Value;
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

async fn get(app: Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let request = axum::http::Request::builder()
        .method(Method::GET)
        .uri(uri)
        .body(axum::body::Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let hdrs = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, hdrs, bytes)
}

// ------------------------------------------------------------------ health

#[tokio::test]
async fn health_is_open_and_ready() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let state = AppState::new(db.pool.clone(), base_config(&db, None));

    let (status, _body_headers, body) = get(prepass_api::router(state.clone()), "/health").await;
    assert_eq!(status, StatusCode::OK, "liveness must be open");
    assert_eq!(String::from_utf8_lossy(&body), "ok");

    let (status, _h, body) = get(prepass_api::router(state), "/health/ready").await;
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(status, StatusCode::OK, "readiness when the DB is up");
    assert_eq!(body["status"], "ok");
    assert_eq!(body["checks"]["database"], "ok");

    db.cleanup().await;
}

// ----------------------------------------------------------- security headers

#[tokio::test]
async fn security_headers_are_set_on_every_response() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let state = AppState::new(db.pool.clone(), base_config(&db, None));

    for uri in ["/health", "/api/statements"] {
        let (status, headers, _body) = get(prepass_api::router(state.clone()), uri).await;
        let csp = headers
            .get("content-security-policy")
            .map(|v| v.to_str().unwrap_or_default().to_string())
            .unwrap_or_default();
        assert!(
            headers.get("x-content-type-options").is_some(),
            "missing x-content-type-options on {uri}"
        );
        assert!(
            headers.get("x-frame-options").is_some(),
            "missing x-frame-options on {uri}"
        );
        assert!(
            headers.get("referrer-policy").is_some(),
            "missing referrer-policy on {uri}"
        );
        assert!(
            headers.get("permissions-policy").is_some(),
            "missing permissions-policy on {uri}"
        );
        assert!(
            headers.get("cross-origin-opener-policy").is_some(),
            "missing cross-origin-opener-policy on {uri}"
        );
        assert!(
            csp.contains("default-src 'self'"),
            "missing CSP default-src: {csp}"
        );
        assert!(
            csp.contains("frame-ancestors 'none'"),
            "missing CSP frame-ancestors: {csp}"
        );
        assert!(
            csp.contains("object-src 'none'"),
            "missing CSP object-src: {csp}"
        );
        assert_eq!(
            status,
            StatusCode::OK,
            "{uri} should not be an error for headers check"
        );
    }

    db.cleanup().await;
}

// ------------------------------------------------------ /api JSON catch-all

#[tokio::test]
async fn unknown_api_paths_answer_json_404() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let state = AppState::new(db.pool.clone(), base_config(&db, None));

    let (status, _headers, body) = get(
        prepass_api::router(state),
        "/api/definitely-not-a-real-route",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"]["code"], "not_found");

    db.cleanup().await;
}

// ------------------------------------------------------ static SPA serving

#[tokio::test]
async fn static_spa_is_served_with_client_side_fallback() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };

    // Build a tiny fake SPA build: index.html + an asset.
    let dir = std::env::temp_dir().join(format!(
        "prepass-spa-test-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(dir.join("_app/immutable/assets")).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><html><body>PREPASS-SPA-BOOT</body></html>",
    )
    .unwrap();
    std::fs::write(dir.join("_app/immutable/assets/0.css"), "body{color:red}").unwrap();

    let static_dir = dir.to_string_lossy().to_string();
    let state = AppState::new(db.pool.clone(), base_config(&db, Some(&static_dir)));
    let app = prepass_api::router(state);

    // `/` serves the real index.html.
    let (status, _h, body) = get(app.clone(), "/").await;
    assert_eq!(status, StatusCode::OK);
    let html = String::from_utf8_lossy(&body);
    assert!(
        html.contains("PREPASS-SPA-BOOT"),
        "expected SPA index.html: {html}"
    );

    // A client-side route falls back to index.html (200).
    let (status, _h, body) = get(app.clone(), "/statements/some-slug").await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("PREPASS-SPA-BOOT"));

    // A real asset is served, not the SPA fallback.
    let (status, asset_headers, body) = get(app.clone(), "/_app/immutable/assets/0.css").await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body).contains("color:red"));
    assert!(
        asset_headers.get("content-security-policy").is_some(),
        "security headers must cover static assets too"
    );

    // /api paths are still JSON even with the static dir set.
    let (status, _h, _b) = get(app, "/api/definitely-not-a-real-route").await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    std::fs::remove_dir_all(&dir).ok();
    db.cleanup().await;
}

// ------------------------------------------------------------ no static dir

#[tokio::test]
async fn unmatched_non_api_paths_404_when_no_static_dir() {
    let Some(db) = TestDb::new().await else {
        eprintln!("skipping: DATABASE_URL is not set or unreachable");
        return;
    };
    let state = AppState::new(db.pool.clone(), base_config(&db, None));

    let (status, _h, body) = get(prepass_api::router(state), "/totally-unmatched").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"]["code"], "not_found");

    db.cleanup().await;
}
