use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router, middleware};

use crate::auth;
use crate::cache::Cache;
use crate::cli::{CliError, PassCli};
use crate::config::Config;
use crate::flatten::flatten_item;
use crate::refparse::SecretRef;

#[derive(Clone)]
pub struct AppState {
    pub cli: Arc<PassCli>,
    pub cache: Arc<Cache>,
    pub cfg: Arc<Config>,
    pub ready: Arc<tokio::sync::Mutex<Option<(Instant, bool)>>>,
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/get/{vault}/{item}", get(get_item))
        .route("/get/{vault}/{item}/{field}", get(get_field))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_bearer,
        ));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(readyz))
        .nest("/v1", api)
        .with_state(state)
}

const READY_PROBE_TTL: Duration = Duration::from_secs(5);

async fn readyz(State(state): State<AppState>) -> Response {
    let mut guard = state.ready.lock().await;
    let ok = match *guard {
        Some((at, ok)) if at.elapsed() < READY_PROBE_TTL => ok,
        _ => {
            let ok = match state.cli.test().await {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("readiness probe: {e}");
                    false
                }
            };
            *guard = Some((Instant::now(), ok));
            ok
        }
    };
    if ok {
        (StatusCode::OK, "ready").into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "proton session unavailable",
        )
            .into_response()
    }
}

async fn get_field(
    State(state): State<AppState>,
    Path((vault, item, field)): Path<(String, String, String)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let sref = match SecretRef::new(
        vault,
        item,
        Some(field),
        params.get("totp").map(String::as_str),
    ) {
        Ok(r) => r,
        Err(msg) => return bad_request(msg),
    };
    let uri = sref.pass_uri();
    let started = Instant::now();
    let cli = state.cli.clone();
    let fetch_uri = uri.clone();
    let result = state
        .cache
        .get_or_fetch(&format!("raw:{uri}"), move || async move {
            cli.view_field(&fetch_uri).await
        })
        .await;
    respond(&uri, started, result, "text/plain; charset=utf-8")
}

async fn get_item(
    State(state): State<AppState>,
    Path((vault, item)): Path<(String, String)>,
) -> Response {
    let sref = match SecretRef::new(vault, item, None, None) {
        Ok(r) => r,
        Err(msg) => return bad_request(msg),
    };
    let uri = sref.pass_uri();
    let started = Instant::now();
    let cli = state.cli.clone();
    let fetch_uri = uri.clone();
    let result = state
        .cache
        .get_or_fetch(&format!("map:{uri}"), move || async move {
            let doc = cli.view_item_json(&fetch_uri).await?;
            let map = flatten_item(&doc);
            serde_json::to_vec(&map)
                .map_err(|e| CliError::Failed(format!("serializing field map: {e}")))
        })
        .await;
    respond(&uri, started, result, "application/json")
}

fn respond(
    uri: &str,
    started: Instant,
    result: Result<Arc<Vec<u8>>, CliError>,
    content_type: &'static str,
) -> Response {
    let elapsed_ms = started.elapsed().as_millis();
    match result {
        Ok(bytes) => {
            tracing::info!(r#ref = %uri, status = 200, elapsed_ms, "get");
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, content_type)],
                (*bytes).clone(),
            )
                .into_response()
        }
        Err(e) => {
            let status = match &e {
                CliError::NotFound(_) => StatusCode::NOT_FOUND,
                CliError::Auth(_) => StatusCode::SERVICE_UNAVAILABLE,
                CliError::Timeout | CliError::Failed(_) => StatusCode::BAD_GATEWAY,
            };
            tracing::warn!(r#ref = %uri, status = status.as_u16(), elapsed_ms, "get failed: {e}");
            (status, Json(serde_json::json!({"error": e.to_string()}))).into_response()
        }
    }
}

fn bad_request(msg: String) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({"error": msg})),
    )
        .into_response()
}
