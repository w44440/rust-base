mod common;

use std::sync::Arc;

use axum::http::StatusCode;
use common::{send_json, send_upload, test_app, token};
use qc_backend::repo::{CandidateStatus, InMemoryRepo, Repo, TemplateCandidate, TemplateFile};
use qc_backend::storage::{InMemoryStore, ObjectStore};
use serde_json::json;

const EXCEL: &[u8] = b"PK\x03\x04fake-xlsx-content";

fn app() -> (axum::Router, common::TestKey, Arc<InMemoryStore>) {
    test_app(Arc::new(InMemoryRepo::default()))
}

async fn create_customer(router: &axum::Router, key: &common::TestKey, name: &str) -> i64 {
    let t = token(key, &[]);
    let (_, body) = send_json(
        router.clone(),
        "POST",
        "/api/v1/customers",
        Some(format!("Bearer {t}")),
        Some(json!({"name": name})),
    )
    .await;
    body["id"].as_i64().expect("创建客户成功")
}

#[tokio::test]
async fn upload_requires_auth() {
    let (router, _, _store) = app();
    let (status, body) = send_upload(
        router,
        "/api/v1/customers/1/templates",
        None,
        "模板.xlsx",
        EXCEL,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "missing_token");
}

#[tokio::test]
async fn candidate_persists_confirmed_product_model_separately_from_hint() {
    let repo = InMemoryRepo::default();
    let customer = repo.create_customer("客户A").await.expect("创建客户");
    let workbook = repo
        .create_workbook(
            customer.id,
            &TemplateFile {
                object_key: "workbooks/test".into(),
                filename: "模板.xlsx".into(),
                media_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                    .into(),
                size_bytes: 10,
                checksum_sha256: "workbook-sha".into(),
            },
        )
        .await
        .expect("创建工作簿");
    let candidate = repo
        .create_candidate(&TemplateCandidate {
            id: 0,
            workbook_id: workbook.id,
            customer_id: customer.id,
            sheet_name: "Sheet1".into(),
            ordinal: 0,
            status: CandidateStatus::Completed,
            error: None,
            product_model_hint: Some("Sheet1".into()),
            product_model_id: Some(42),
            template_id: None,
            file: TemplateFile {
                object_key: "templates/candidates/test".into(),
                filename: "模板-Sheet1.xlsx".into(),
                media_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                    .into(),
                size_bytes: 10,
                checksum_sha256: "candidate-sha".into(),
            },
        })
        .await
        .expect("创建候选");

    let stored = repo
        .get_candidate(candidate.id)
        .await
        .expect("读取候选")
        .expect("候选存在");
    assert_eq!(stored.product_model_hint.as_deref(), Some("Sheet1"));
    assert_eq!(stored.product_model_id, Some(42));
}

#[tokio::test]
async fn upload_creates_pending_without_confirmed_version() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let (status, body) = send_upload(
        router,
        &format!("/api/v1/customers/{customer_id}/templates"),
        Some(format!("Bearer {t}")),
        "模板.xlsx",
        EXCEL,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert!(body["version"].is_null());
    assert_eq!(body["status"], "pending");
    assert_eq!(body["filename"], "模板.xlsx");
    assert!(body["product_model"].is_null());
    assert!(body["id"].is_i64());
    assert!(body["created_at"].is_i64());
}

#[tokio::test]
async fn upload_does_not_assign_version_before_product_model_confirmation() {
    let (router, key, _store) = app();
    let customer_a = create_customer(&router, &key, "客户A").await;
    let customer_b = create_customer(&router, &key, "客户B").await;
    let t = token(&key, &[]);
    let path_a = format!("/api/v1/customers/{customer_a}/templates");
    let path_b = format!("/api/v1/customers/{customer_b}/templates");

    let (_, v1) = send_upload(
        router.clone(),
        &path_a,
        Some(format!("Bearer {t}")),
        "a.xlsx",
        EXCEL,
    )
    .await;
    assert!(v1["version"].is_null());
    let (_, v2) = send_upload(
        router.clone(),
        &path_a,
        Some(format!("Bearer {t}")),
        "a2.xlsx",
        EXCEL,
    )
    .await;
    assert!(v2["version"].is_null());
    let (_, v1b) = send_upload(
        router,
        &path_b,
        Some(format!("Bearer {t}")),
        "b.xlsx",
        EXCEL,
    )
    .await;
    assert!(v1b["version"].is_null());
}

#[tokio::test]
async fn upload_to_missing_customer_returns_404() {
    let (router, key, _store) = app();
    let t = token(&key, &[]);
    let (status, body) = send_upload(
        router,
        "/api/v1/customers/999/templates",
        Some(format!("Bearer {t}")),
        "模板.xlsx",
        EXCEL,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn upload_without_file_field_returns_400() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "POST",
        &format!("/api/v1/customers/{customer_id}/templates"),
        Some(format!("Bearer {t}")),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn download_issues_presigned_url_and_metadata() {
    let (router, key, store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let (_, created) = send_upload(
        router.clone(),
        &format!("/api/v1/customers/{customer_id}/templates"),
        Some(format!("Bearer {t}")),
        "模板.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();

    let before = common::now_ts();
    let (status, body) = send_json(
        router,
        "GET",
        &format!("/api/v1/templates/{id}/file"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["filename"], "模板.xlsx");
    assert_eq!(
        body["media_type"],
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    );
    assert_eq!(body["size_bytes"], EXCEL.len() as i64);
    let expires_at = body["expires_at"].as_i64().unwrap();
    assert!(expires_at > before && expires_at <= before + 300);

    // 预签名地址指向对象键，对象内容与上传字节一致。
    let url = body["url"].as_str().unwrap();
    let key_in_store = url
        .strip_prefix("mem://presigned/")
        .and_then(|rest| rest.split('?').next())
        .expect("内存存储预签名地址形态");
    assert!(key_in_store.starts_with("templates/"));
    assert_eq!(
        store.get(key_in_store).await.unwrap().as_deref(),
        Some(EXCEL)
    );
}

#[tokio::test]
async fn download_missing_template_returns_404() {
    let (router, key, _store) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "GET",
        "/api/v1/templates/999/file",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn list_versions_shows_all_versions_ascending() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, first) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v1.xlsx",
        EXCEL,
    )
    .await;
    let first_id = first["id"].as_i64().unwrap();
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{first_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号A"})),
    )
    .await;
    let (_, second) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v2.xlsx",
        EXCEL,
    )
    .await;
    let second_id = second["id"].as_i64().unwrap();
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{second_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号A"})),
    )
    .await;

    let (status, list) = send_json(router, "GET", &path, Some(format!("Bearer {t}")), None).await;
    assert_eq!(status, StatusCode::OK);
    let versions: Vec<i64> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["version"].as_i64().unwrap())
        .collect();
    assert_eq!(versions, vec![1, 2]);
}

#[tokio::test]
async fn list_versions_of_missing_customer_returns_404() {
    let (router, key, _store) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "GET",
        "/api/v1/customers/999/templates",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn set_product_model_returns_it_in_template() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();

    let (status, body) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号X-100"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["product_model"], "型号X-100");
}

#[tokio::test]
async fn set_product_model_reuses_record_for_same_customer_and_model() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, v1) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v1.xlsx",
        EXCEL,
    )
    .await;
    let (_, v2) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v2.xlsx",
        EXCEL,
    )
    .await;
    let id1 = v1["id"].as_i64().unwrap();
    let id2 = v2["id"].as_i64().unwrap();

    for id in [id1, id2] {
        let (status, body) = send_json(
            router.clone(),
            "POST",
            &format!("/api/v1/templates/{id}/product-model"),
            Some(format!("Bearer {t}")),
            Some(json!({"name": "型号X-100"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["product_model"], "型号X-100");
    }
    let (_, list) = send_json(router, "GET", &path, Some(format!("Bearer {t}")), None).await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[0]["product_model"], "型号X-100");
    assert_eq!(list[1]["product_model"], "型号X-100");
}

#[tokio::test]
async fn product_model_is_global_and_normalized() {
    let (router, key, _store) = app();
    let customer_a = create_customer(&router, &key, "客户A").await;
    let customer_b = create_customer(&router, &key, "客户B").await;
    let t = token(&key, &[]);
    let (_, first) = send_upload(
        router.clone(),
        &format!("/api/v1/customers/{customer_a}/templates"),
        Some(format!("Bearer {t}")),
        "a.xlsx",
        EXCEL,
    )
    .await;
    let (_, model) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{}/product-model", first["id"]),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "  Model   X-100  "})),
    )
    .await;
    assert_eq!(model["product_model"], "Model X-100");

    let (_, second) = send_upload(
        router.clone(),
        &format!("/api/v1/customers/{customer_b}/templates"),
        Some(format!("Bearer {t}")),
        "b.xlsx",
        EXCEL,
    )
    .await;
    let (status, _) = send_json(
        router,
        "POST",
        &format!("/api/v1/templates/{}/product-model", second["id"]),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "model x-100"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn activating_new_model_version_supersedes_old_one() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, first) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v1.xlsx",
        EXCEL,
    )
    .await;
    let first_id = first["id"].as_i64().unwrap();
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{first_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号X"})),
    )
    .await;
    add_item(&router, &key, first_id).await;
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{first_id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;

    let (_, second) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v2.xlsx",
        EXCEL,
    )
    .await;
    let second_id = second["id"].as_i64().unwrap();
    let (_, confirmed) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{second_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号X"})),
    )
    .await;
    assert_eq!(confirmed["version"], 2);
    add_item(&router, &key, second_id).await;
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{second_id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;

    let (_, old) = send_json(
        router,
        "GET",
        &format!("/api/v1/templates/{first_id}"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(old["status"], "superseded");
}

#[tokio::test]
async fn set_product_model_rejects_blank_name() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();

    let (status, _) = send_json(
        router,
        "POST",
        &format!("/api/v1/templates/{id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "  "})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn set_product_model_on_missing_template_returns_404() {
    let (router, key, _store) = app();
    let t = token(&key, &[]);
    let (status, body) = send_json(
        router,
        "POST",
        "/api/v1/templates/999/product-model",
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号X-100"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn activate_without_product_model_returns_conflict() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();

    let (status, body) = send_json(
        router,
        "POST",
        &format!("/api/v1/templates/{id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
}

async fn confirm_model(router: &axum::Router, key: &common::TestKey, id: i64) {
    let t = token(key, &[]);
    let (status, body) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号X-100"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["product_model"], "型号X-100");
    let t = token(key, &[]);
    let (status, _) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/items"),
        Some(format!("Bearer {t}")),
        Some(json!({
            "name": "尺寸",
            "value_type": "automatic",
            "lower_bound": "0",
            "upper_bound": "10",
            "sheet_name": "Sheet1",
            "cell_reference": "A1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
}

async fn add_item(router: &axum::Router, key: &common::TestKey, id: i64) {
    let t = token(key, &[]);
    let (status, _) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/items"),
        Some(format!("Bearer {t}")),
        Some(json!({"name":"尺寸","value_type":"automatic","lower_bound":"0","upper_bound":"10","sheet_name":"Sheet1","cell_reference":"A1"})),
    ).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn activate_makes_version_active() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    assert_eq!(created["status"], "pending");
    let id = created["id"].as_i64().unwrap();
    confirm_model(&router, &key, id).await;

    let (status, body) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "active");

    let (_, list) = send_json(router, "GET", &path, Some(format!("Bearer {t}")), None).await;
    assert_eq!(list.as_array().unwrap()[0]["status"], "active");
}

#[tokio::test]
async fn set_product_model_after_activate_returns_conflict() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    confirm_model(&router, &key, id).await;
    let (status, _) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send_json(
        router,
        "POST",
        &format!("/api/v1/templates/{id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号Y-200"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
}

#[tokio::test]
async fn set_product_model_after_superseded_returns_conflict() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");

    let (_, first) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v1.xlsx",
        EXCEL,
    )
    .await;
    let first_id = first["id"].as_i64().unwrap();
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{first_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号A"})),
    )
    .await;
    add_item(&router, &key, first_id).await;
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{first_id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;

    let (_, second) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "v2.xlsx",
        EXCEL,
    )
    .await;
    let second_id = second["id"].as_i64().unwrap();
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{second_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号A"})),
    )
    .await;
    add_item(&router, &key, second_id).await;
    send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{second_id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;

    let (status, body) = send_json(
        router,
        "POST",
        &format!("/api/v1/templates/{first_id}/product-model"),
        Some(format!("Bearer {t}")),
        Some(json!({"name": "型号B"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
}

#[tokio::test]
async fn activate_active_version_returns_conflict() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    confirm_model(&router, &key, id).await;

    let (status, _) = send_json(
        router.clone(),
        "POST",
        &format!("/api/v1/templates/{id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = send_json(
        router,
        "POST",
        &format!("/api/v1/templates/{id}/activate"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
}

#[tokio::test]
async fn activate_missing_template_returns_404() {
    let (router, key, _store) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "POST",
        "/api/v1/templates/999/activate",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_customer_with_templates_returns_conflict() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;

    let (status, body) = send_json(
        router,
        "DELETE",
        &format!("/api/v1/customers/{customer_id}"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict");
}

#[tokio::test]
async fn get_single_template_returns_detail() {
    let (router, key, _store) = app();
    let customer_id = create_customer(&router, &key, "客户A").await;
    let t = token(&key, &[]);
    let path = format!("/api/v1/customers/{customer_id}/templates");
    let (_, created) = send_upload(
        router.clone(),
        &path,
        Some(format!("Bearer {t}")),
        "t.xlsx",
        EXCEL,
    )
    .await;
    let id = created["id"].as_i64().unwrap();
    confirm_model(&router, &key, id).await;

    let (status, body) = send_json(
        router,
        "GET",
        &format!("/api/v1/templates/{id}"),
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], id);
    assert_eq!(body["product_model"], "型号X-100");
    assert_eq!(body["version"], 1);
}

#[tokio::test]
async fn get_missing_template_returns_404() {
    let (router, key, _store) = app();
    let t = token(&key, &[]);
    let (status, _) = send_json(
        router,
        "GET",
        "/api/v1/templates/999",
        Some(format!("Bearer {t}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
