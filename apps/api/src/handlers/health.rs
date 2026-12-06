//! Health and readiness endpoints.
//!
//! `GET /health` — liveness: the process is up and serving (static "ok").
//! `GET /health/ready` — readiness: the API is able to serve traffic, which
//! means Postgres is reachable (the app is useless without it). Redis
//! reachability is reported as informational only: the API stays up and
//! browsable without it (submissions 503 cleanly), so a Redis blip should not
//! mark the instance unready and flap dependents.

use axum::{extract::State, http::StatusCode, Json};
use serde_json::{json, Value};

use crate::state::AppState;

pub async fn health() -> &'static str {
    "ok"
}

pub async fn ready(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let db_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.pool)
        .await
        .is_ok();

    let redis_status = ping_redis(&state.config.redis_url).await;

    let body = json!({
        "status": if db_ok { "ok" } else { "unavailable" },
        "checks": {
            "database": if db_ok { "ok" } else { "fail" },
            "redis": redis_status,
        }
    });

    if db_ok {
        (StatusCode::OK, Json(body))
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, Json(body))
    }
}

async fn ping_redis(redis_url: &str) -> &'static str {
    if redis_url.is_empty() {
        return "unconfigured";
    }
    let result = async {
        let client = redis::Client::open(redis_url).ok()?;
        let mut conn = client.get_multiplexed_async_connection().await.ok()?;
        use redis::AsyncCommands;
        conn.ping::<String>().await.ok()
    }
    .await;
    match result {
        Some(_) => "ok",
        None => "unreachable",
    }
}
