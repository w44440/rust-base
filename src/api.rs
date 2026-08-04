use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

use crate::repo::RepoError;

/// API 错误响应：把持久化错误映射为稳定的 HTTP 语义。
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl From<RepoError> for ApiError {
    fn from(e: RepoError) -> Self {
        match e {
            RepoError::NotFound(msg) => Self::new(StatusCode::NOT_FOUND, msg),
            RepoError::Conflict(msg) => Self::new(StatusCode::CONFLICT, msg),
            RepoError::Other(e) => {
                tracing::error!(error = %e, "内部错误");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, "内部错误".to_string())
            }
        }
    }
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let error = match self.status {
            StatusCode::NOT_FOUND => "not_found",
            StatusCode::CONFLICT => "conflict",
            StatusCode::BAD_REQUEST => "bad_request",
            _ => "internal",
        };
        (
            self.status,
            Json(json!({ "error": error, "message": self.message })),
        )
            .into_response()
    }
}
