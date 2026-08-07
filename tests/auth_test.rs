mod common;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use {{crate_name}}::{
    AppState,
    db::Pinger,
    deepseek::{DeepSeekClient, DeepSeekConfig},
    storage::ObjectStore,
};
use serde_json::json;
use tower::ServiceExt;

use common::{TEST_AUDIENCE, TestKey, jwks_provider, now_ts, token};

struct StubPinger(bool);

#[async_trait]
impl Pinger for StubPinger {
    async fn ping(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.0, "数据库不可用");
        Ok(())
    }
}

struct StubStore(bool);

#[async_trait]
impl ObjectStore for StubStore {
    async fn put(&self, _: &str, _: &[u8], _: &str) -> anyhow::Result<()> {
        Ok(())
    }
    async fn get(&self, _: &str) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(None)
    }
    async fn delete(&self, _: &str) -> anyhow::Result<()> {
        Ok(())
    }
    async fn presign_download(&self, _: &str, _: Duration) -> anyhow::Result<String> {
        Ok(String::new())
    }
    async fn check_bucket(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.0, "S3 不可用");
        Ok(())
    }
}

fn app_with(key: &TestKey, db_up: bool, s3_up: bool) -> axum::Router {
    {{crate_name}}::build_router(AppState {
        pinger: Arc::new(StubPinger(db_up)),
        auth: Arc::new(jwks_provider(
            key,
            "https://auth.example.com/oidc",
            TEST_AUDIENCE,
        )),
        storage: Arc::new(StubStore(s3_up)),
        deepseek: Arc::new(
            DeepSeekClient::new(DeepSeekConfig {
                endpoint: "https://api.deepseek.example/chat/completions".to_string(),
                model: "deepseek-chat".to_string(),
                api_key: "test-key".to_string(),
            })
            .unwrap(),
        ),
    })
}

async fn get(
    router: axum::Router,
    path: &str,
    authorization: Option<String>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder().uri(path).method("GET");
    if let Some(value) = authorization {
        request = request.header(header::AUTHORIZATION, value);
    }
    let response = router
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

#[tokio::test]
async fn healthz_only_reports_process_liveness() {
    let key = TestKey::generate();
    let (status, body) = get(app_with(&key, false, false), "/healthz", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"status": "ok"}));
}

#[tokio::test]
async fn readyz_checks_database_and_s3() {
    let key = TestKey::generate();
    let (status, body) = get(app_with(&key, true, false), "/readyz", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["database"], "up");
    assert_eq!(body["s3"], "down");
}

#[tokio::test]
async fn openapi_only_contains_system_routes() {
    let key = TestKey::generate();
    let (status, body) = get(app_with(&key, true, true), "/openapi.json", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["paths"]["/healthz"].is_object());
    assert!(body["paths"]["/readyz"].is_object());
    assert!(body["paths"]["/api/v1/whoami"].is_object());
    assert_eq!(body["paths"].as_object().unwrap().len(), 3);
}

#[tokio::test]
async fn whoami_rejects_missing_token() {
    let key = TestKey::generate();
    let (status, body) = get(app_with(&key, true, true), "/api/v1/whoami", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "missing_token");
}

#[tokio::test]
async fn whoami_accepts_valid_token() {
    let key = TestKey::generate();
    let jwt = token(&key, &[]);
    let (status, body) = get(
        app_with(&key, true, true),
        "/api/v1/whoami",
        Some(format!("Bearer {jwt}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"sub": "user-42", "name": "张三"}));
}

#[tokio::test]
async fn whoami_rejects_expired_token() {
    let key = TestKey::generate();
    let jwt = token(&key, &[("exp", json!(now_ts() - 3600))]);
    let (status, _) = get(
        app_with(&key, true, true),
        "/api/v1/whoami",
        Some(format!("Bearer {jwt}")),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
