use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::State,
    http::StatusCode,
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use tower_http::trace::{DefaultMakeSpan, DefaultOnFailure, DefaultOnResponse, TraceLayer};
use tracing::Level;
use utoipa::OpenApi;

use crate::{
    auth::{AuthUser, TokenValidator, require_auth},
    db::Pinger,
    deepseek::DeepSeekClient,
    storage::ObjectStore,
};

#[derive(Clone)]
pub struct AppState {
    pub pinger: Arc<dyn Pinger>,
    pub auth: Arc<TokenValidator>,
    pub storage: Arc<dyn ObjectStore>,
    pub deepseek: Arc<DeepSeekClient>,
}

pub fn build_router(state: AppState) -> Router {
    let api = Router::new()
        .route("/whoami", get(whoami))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/openapi.json", get(openapi_json))
        .nest("/api/v1", api)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO))
                .on_failure(DefaultOnFailure::new().level(Level::ERROR)),
        )
        .with_state(state)
}

async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(crate::openapi::ApiDoc::openapi())
}

#[utoipa::path(
    get, path = "/healthz", tag = "系统",
    responses((status = 200, body = crate::openapi::HealthResponse))
)]
pub(crate) async fn healthz() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

#[utoipa::path(
    get, path = "/readyz", tag = "系统",
    responses(
        (status = 200, body = crate::openapi::ReadinessResponse),
        (status = 503, body = crate::openapi::ReadinessResponse)
    )
)]
pub(crate) async fn readyz(State(state): State<AppState>) -> Response {
    let (database, s3) = tokio::join!(state.pinger.ping(), state.storage.check_bucket());
    let db_status = if database.is_ok() { "up" } else { "down" };
    let s3_status = if s3.is_ok() { "up" } else { "down" };

    if let Err(error) = database {
        tracing::error!(%error, "数据库就绪检查失败");
    }
    if let Err(error) = s3 {
        tracing::error!(%error, "S3 就绪检查失败");
    }

    let status = if db_status == "up" && s3_status == "up" {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(json!({
            "status": if status == StatusCode::OK { "ready" } else { "not_ready" },
            "database": db_status,
            "s3": s3_status,
        })),
    )
        .into_response()
}

#[utoipa::path(
    get, path = "/api/v1/whoami", tag = "系统",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, body = crate::openapi::WhoAmIResponse),
        (status = 401, body = crate::openapi::ApiErrorResponse)
    )
)]
pub(crate) async fn whoami(Extension(user): Extension<AuthUser>) -> Json<serde_json::Value> {
    Json(json!({
        "sub": user.sub,
        "name": user.display_name(),
    }))
}
