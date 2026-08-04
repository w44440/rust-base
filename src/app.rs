use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use tower_http::trace::TraceLayer;

use crate::{
    auth::{AuthUser, TokenValidator},
    db::Pinger,
};

#[derive(Clone)]
pub struct AppState {
    pub pinger: Arc<dyn Pinger>,
    pub auth: Arc<TokenValidator>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/api/v1/whoami", get(whoami))
        .layer(TraceLayer::new_for_http())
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

/// 受保护接口示例：携带有效 Logto token 才能访问，返回用户身份。
async fn whoami(user: AuthUser) -> Json<serde_json::Value> {
    Json(json!({
        "sub": user.sub,
        "name": user.display_name(),
    }))
}
