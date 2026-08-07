use std::{sync::Arc, time::Duration};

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
    jobs::JobQueue,
    repo::Repo,
    storage::ObjectStore,
};

#[derive(Clone)]
pub struct AppState {
    pub pinger: Arc<dyn Pinger>,
    pub auth: Arc<TokenValidator>,
    pub repo: Arc<dyn Repo>,
    pub storage: Arc<dyn ObjectStore>,
    /// 下载地址的预签名有效期。
    pub presign_ttl: Duration,
    pub jobs: Arc<dyn JobQueue>,
}

pub fn build_router(state: AppState) -> Router {
    // /api/v1 整层挂认证中间件，新增 API 路由自动受保护，无需逐 handler 处理。
    let api = Router::new()
        .route("/whoami", get(whoami))
        .route(
            "/product-models",
            get(crate::templates::list_product_models),
        )
        .nest("/customers", crate::customers::router())
        .nest("/templates", crate::templates::router())
        .nest("/template-workbooks", crate::workbooks::router())
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/healthz", get(healthz))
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

/// 公开提供给 AI、代码生成器和前端读取的 OpenAPI JSON 合约。
async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(crate::openapi::ApiDoc::openapi())
}

/// 健康检查：探活不要求认证，容器编排与负载均衡直接调用。
#[utoipa::path(
    get, path = "/healthz", tag = "系统",
    responses((status = 200, body = crate::openapi::HealthResponse), (status = 503, body = crate::openapi::HealthResponse))
)]
pub(crate) async fn healthz(State(state): State<AppState>) -> Response {
    match state.pinger.ping().await {
        Ok(()) => (StatusCode::OK, Json(json!({ "status": "ok", "db": "up" }))).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "数据库健康检查失败");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "status": "degraded", "db": "down" })),
            )
                .into_response()
        }
    }
}

/// 受保护接口示例：认证中间件校验通过后从请求扩展取得用户身份。
#[utoipa::path(
    get, path = "/api/v1/whoami", tag = "系统",
    security(("bearer_auth" = [])),
    responses((status = 200, body = crate::openapi::WhoAmIResponse), (status = 401, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn whoami(Extension(user): Extension<AuthUser>) -> Json<serde_json::Value> {
    Json(json!({
        "sub": user.sub,
        "name": user.display_name(),
    }))
}
