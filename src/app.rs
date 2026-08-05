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

use crate::{
    auth::{AuthUser, TokenValidator, require_auth},
    db::Pinger,
    repo::Repo,
};

#[derive(Clone)]
pub struct AppState {
    pub pinger: Arc<dyn Pinger>,
    pub auth: Arc<TokenValidator>,
    pub repo: Arc<dyn Repo>,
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
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO))
                .on_failure(DefaultOnFailure::new().level(Level::ERROR)),
        )
        .with_state(state)
}

/// 健康检查：探活不要求认证，容器编排与负载均衡直接调用。
async fn healthz(State(state): State<AppState>) -> Response {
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
async fn whoami(Extension(user): Extension<AuthUser>) -> Json<serde_json::Value> {
    Json(json!({
        "sub": user.sub,
        "name": user.display_name(),
    }))
}
