mod common;

use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use qc_backend::db::Pinger;
use qc_backend::jobs::InMemoryJobQueue;
use qc_backend::repo::InMemoryRepo;
use qc_backend::storage::InMemoryStore;
use serde_json::json;
use tower::ServiceExt;

use common::{TestKey, TestToken, jwks_provider, now_ts};

struct StubPinger {
    up: bool,
}

#[async_trait]
impl Pinger for StubPinger {
    async fn ping(&self) -> anyhow::Result<()> {
        if self.up {
            Ok(())
        } else {
            Err(anyhow::anyhow!("数据库不可用"))
        }
    }
}

fn app_with(key: &TestKey, db_up: bool) -> axum::Router {
    let validator = jwks_provider(key, "https://auth.example.com/oidc", "qc-api");
    qc_backend::build_router(qc_backend::AppState {
        pinger: Arc::new(StubPinger { up: db_up }),
        auth: Arc::new(validator),
        repo: Arc::new(InMemoryRepo::default()),
        storage: Arc::new(InMemoryStore::default()),
        presign_ttl: std::time::Duration::from_secs(300),
        jobs: Arc::new(InMemoryJobQueue::default()),
    })
}

fn app_without_auth_config(key: &TestKey) -> axum::Router {
    qc_backend::build_router(qc_backend::AppState {
        pinger: Arc::new(StubPinger { up: true }),
        auth: Arc::new(jwks_provider(key, "", "")),
        repo: Arc::new(InMemoryRepo::default()),
        storage: Arc::new(InMemoryStore::default()),
        presign_ttl: std::time::Duration::from_secs(300),
        jobs: Arc::new(InMemoryJobQueue::default()),
    })
}

fn token(key: &TestKey, overrides: &[(&str, serde_json::Value)]) -> String {
    let mut claims = serde_json::json!({
        "sub": "user-42",
        "username": "zhang-san",
        "name": "张三",
        "iss": "https://auth.example.com/oidc",
        "aud": "qc-api",
        "exp": now_ts() + 3600,
    });
    for (k, v) in overrides {
        claims[k] = v.clone();
    }
    let payload = TestToken::new(&key.private_pem, claims);
    payload.encode()
}

async fn get(
    router: axum::Router,
    path: &str,
    auth_header: Option<String>,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::builder().uri(path).method("GET");
    if let Some(h) = auth_header {
        req = req.header(header::AUTHORIZATION, h);
    }
    let resp = router
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
    (status, value)
}

#[tokio::test]
async fn healthz_is_public_and_ok_when_db_up() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let (status, body) = get(router, "/healthz", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ok", "db": "up"}));
}

#[tokio::test]
async fn healthz_reports_503_when_db_down() {
    let key = TestKey::generate();
    let router = app_with(&key, false);
    let (status, body) = get(router, "/healthz", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, json!({"status": "degraded", "db": "down"}));
}

#[tokio::test]
async fn openapi_json_is_public_and_describes_api() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let (status, body) = get(router, "/openapi.json", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["openapi"], "3.1.0");
    assert!(body["paths"]["/api/v1/customers"].is_object());
    assert!(body["paths"]["/api/v1/product-models"].is_object());
    assert!(body["components"]["securitySchemes"]["bearer_auth"].is_object());
}

#[tokio::test]
async fn protected_route_rejects_missing_token() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let (status, body) = get(router, "/api/v1/whoami", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "missing_token");
}

#[tokio::test]
async fn protected_route_rejects_valid_token_when_auth_is_unconfigured() {
    let key = TestKey::generate();
    let router = app_without_auth_config(&key);
    let t = token(&key, &[]);
    let (status, body) = get(router, "/api/v1/whoami", Some(format!("Bearer {t}"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_token");
}

#[tokio::test]
async fn protected_route_rejects_garbage_token() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let (status, body) = get(
        router,
        "/api/v1/whoami",
        Some("Bearer not-a-jwt".to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_token");
}

#[tokio::test]
async fn protected_route_rejects_wrong_scheme() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let t = token(&key, &[]);
    let (status, body) = get(router, "/api/v1/whoami", Some(format!("Basic {t}"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_scheme");
}

#[tokio::test]
async fn protected_route_rejects_expired_token() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let t = token(&key, &[("exp", json!(now_ts() - 3600))]);
    let (status, body) = get(router, "/api/v1/whoami", Some(format!("Bearer {t}"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_token");
}

#[tokio::test]
async fn protected_route_rejects_wrong_issuer() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let t = token(&key, &[("iss", json!("https://evil.example.com"))]);
    let (status, _) = get(router, "/api/v1/whoami", Some(format!("Bearer {t}"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn protected_route_rejects_wrong_audience() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let t = token(&key, &[("aud", json!("other-app"))]);
    let (status, _) = get(router, "/api/v1/whoami", Some(format!("Bearer {t}"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn protected_route_rejects_token_signed_by_other_key() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let other = TestKey::generate();

    // 同 kid、同 claims，但用另一把私钥签名
    let t = token(&other, &[]);

    let (status, body) = get(router, "/api/v1/whoami", Some(format!("Bearer {t}"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_token");
}

#[tokio::test]
async fn protected_route_accepts_valid_token_and_returns_user() {
    let key = TestKey::generate();
    let router = app_with(&key, true);
    let t = token(&key, &[]);
    let (status, body) = get(router, "/api/v1/whoami", Some(format!("Bearer {t}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["sub"], "user-42");
    assert_eq!(body["name"], "张三");
}
