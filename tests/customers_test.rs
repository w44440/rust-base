mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use common::{send_json, test_app, token};
use qc_backend::repo::InMemoryRepo;
use serde_json::json;

fn app() -> (axum::Router, common::TestKey) {
    let (router, key, _) = test_app(Arc::new(InMemoryRepo::default()));
    (router, key)
}

#[tokio::test]
async fn create_customer_requires_auth() {
    let (router, _) = app();
    let (status, body) = send_json(
        router,
        "POST",
        "/api/v1/customers",
        None,
        Some(json!({"name": "客户A"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "missing_token");
}

#[tokio::test]
async fn create_and_list_customers() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (status, body) = send_json(
        router.clone(),
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户A"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["name"], "客户A");
    let id = body["id"].as_i64().expect("创建返回客户 id");
    assert!(body["created_at"].is_i64());

    let (status, list) = send_json(
        router,
        "GET",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("列表").len(), 1);
    assert_eq!(list[0]["id"], id);
    assert_eq!(list[0]["name"], "客户A");
}

#[tokio::test]
async fn create_customer_rejects_duplicate_name() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router.clone(),
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户A"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = send_json(
        router,
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户A"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["message"].as_str().is_some());
}

#[tokio::test]
async fn create_customer_rejects_blank_name() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "  "})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn rename_customer() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (_, created) = send_json(
        router.clone(),
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户A"})),
    )
    .await;
    let id = created["id"].as_i64().unwrap();

    let (status, body) = send_json(
        router.clone(),
        "PATCH",
        &format!("/api/v1/customers/{id}"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户B"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "客户B");

    let (_, list) = send_json(
        router,
        "GET",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "客户B");
}

#[tokio::test]
async fn rename_customer_rejects_duplicate_name() {
    let (router, key) = app();
    let t = token(&key, &[]);
    for name in ["客户A", "客户B"] {
        let (status, _) = send_json(
            router.clone(),
            "POST",
            "/api/v1/customers",
            Some(format!("Bearer {t}")),
            Some(json!({"name": name})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (_, list) = send_json(
        router.clone(),
        "GET",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    let id_a = list.as_array().unwrap()[0]["id"].as_i64().unwrap();
    let id_b = list.as_array().unwrap()[1]["id"].as_i64().unwrap();

    let (status, _) = send_json(
        router.clone(),
        "PATCH",
        &format!("/api/v1/customers/{id_a}"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户B"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, body) = send_json(
        router,
        "PATCH",
        &format!("/api/v1/customers/{id_b}"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户B"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "客户B");
}

#[tokio::test]
async fn delete_customer() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (_, created) = send_json(
        router.clone(),
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户A"})),
    )
    .await;
    let id = created["id"].as_i64().unwrap();

    let (status, _) = send_json(
        router.clone(),
        "DELETE",
        &format!("/api/v1/customers/{id}"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _) = send_json(
        router,
        "GET",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn delete_missing_customer_returns_404() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (status, body) = send_json(
        router,
        "DELETE",
        "/api/v1/customers/999",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn rename_missing_customer_returns_404() {
    let (router, key) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "PATCH",
        "/api/v1/customers/999",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "客户X"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
