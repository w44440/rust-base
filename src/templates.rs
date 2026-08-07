use axum::{
    Json, Router,
    body::Bytes,
    extract::{Multipart, Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::{
    AppState,
    api::ApiError,
    repo::{
        DetectionItem, DetectionItemInput, RepoError, TemplateFile, TemplateParseSuggestion,
        TemplateVersion,
    },
    storage::{PREFIX_TEMPLATES, now_secs, sha256_hex},
};

pub(crate) const XLSX_MIME: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// 模板版本级操作路由，挂在 `/api/v1/templates/{id}/...`。
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{id}", get(get_one))
        .route("/{id}/file", get(download))
        .route("/{id}/product-model", post(set_product_model))
        .route("/{id}/activate", post(activate))
        .route("/{id}/parse", post(queue_parse))
        .route("/{id}/parse-suggestion", get(parse_suggestion))
        .route("/{id}/items", get(list_items).post(create_item))
        .route(
            "/{id}/items/{item_id}",
            axum::routing::put(update_item).delete(delete_item),
        )
}

/// 产品型号列表，可用 `?q=` 按规范化名称搜索。
#[utoipa::path(
    get, path = "/api/v1/product-models", tag = "产品型号",
    params(("q" = Option<String>, Query, description = "按规范化名称搜索")),
    responses((status = 200, body = [crate::repo::ProductModel]))
)]
pub async fn list_product_models(
    State(state): State<AppState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Vec<crate::repo::ProductModel>>, ApiError> {
    Ok(Json(
        state
            .repo
            .list_product_models(query.get("q").map(String::as_str))
            .await?,
    ))
}

/// 单版本详情（含产品型号与状态），供确认阶段查看。
#[utoipa::path(
    get, path = "/api/v1/templates/{id}", tag = "报告模板",
    params(("id" = i64, Path, description = "模板 ID")),
    responses((status = 200, body = TemplateVersion), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TemplateVersion>, ApiError> {
    Ok(Json(state.repo.get_template(id).await?.ok_or_else(
        || ApiError::from(RepoError::not_found(format!("模板 {id}"))),
    )?))
}

/// 上传接口挂在客户路由下，需要 multipart 的 `file` 字段。
#[utoipa::path(
    post, path = "/api/v1/customers/{customer_id}/templates", tag = "报告模板",
    params(("customer_id" = i64, Path, description = "客户 ID")),
    request_body(content = crate::openapi::UploadTemplateRequest, content_type = "multipart/form-data"),
    responses((status = 201, body = TemplateVersion), (status = 400, body = crate::openapi::ApiErrorResponse), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn upload(
    State(state): State<AppState>,
    Path(customer_id): Path<i64>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<TemplateVersion>), ApiError> {
    let mut filename = None;
    let mut media_type = None;
    let mut file: Option<Bytes> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() == Some("file") {
            filename = field.file_name().map(str::to_string);
            media_type = field.content_type().map(str::to_string);
            if !filename
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .ends_with(".xlsx")
            {
                return Err(ApiError::bad_request("仅接受 .xlsx 文件"));
            }
            let mut data = Vec::new();
            let mut field = field;
            while let Some(chunk) = field
                .chunk()
                .await
                .map_err(|e| ApiError::bad_request(e.to_string()))?
            {
                if data.len() + chunk.len() > 20 * 1024 * 1024 {
                    return Err(ApiError::bad_request("模板文件不能超过 20 MB"));
                }
                data.extend_from_slice(&chunk);
            }
            file = Some(Bytes::from(data));
        }
    }
    let (Some(filename), Some(file)) = (filename, file) else {
        return Err(ApiError::bad_request("缺少 file 字段"));
    };
    let media_type = media_type
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| XLSX_MIME.to_string());
    // 先写对象存储再登记元数据；登记失败时尽力清理，避免引用不存在的对象。
    let object_key = format!("{PREFIX_TEMPLATES}{}", uuid::Uuid::new_v4());
    state
        .storage
        .put(&object_key, &file, &media_type)
        .await
        .map_err(ApiError::internal)?;
    let meta = TemplateFile {
        checksum_sha256: sha256_hex(&file),
        size_bytes: file.len() as i64,
        filename,
        media_type,
        object_key,
    };
    match state.repo.upload_template(customer_id, &meta).await {
        Ok(template) => {
            state
                .jobs
                .enqueue(
                    "parse_template",
                    serde_json::json!({"template_id": template.id}),
                    Some(&template.id.to_string()),
                    3,
                )
                .await
                .map_err(ApiError::internal)?;
            Ok((StatusCode::CREATED, Json(template)))
        }
        Err(e) => {
            if let Err(cleanup) = state.storage.delete(&meta.object_key).await {
                tracing::warn!(error = %cleanup, key = %meta.object_key, "清理孤儿模板对象失败");
            }
            Err(e.into())
        }
    }
}

/// 返回异步解析建议；解析失败时仍可直接使用检测项核对 API 完成配置。
#[utoipa::path(
    get, path = "/api/v1/templates/{id}/parse-suggestion", tag = "模板解析",
    params(("id" = i64, Path)),
    responses((status = 200, body = TemplateParseSuggestion), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn parse_suggestion(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TemplateParseSuggestion>, ApiError> {
    Ok(Json(
        state.repo.get_parse_suggestion(id).await?.ok_or_else(|| {
            ApiError::from(RepoError::not_found(format!("模板 {id} 尚无解析结果")))
        })?,
    ))
}

/// 幂等地创建或复用模板解析任务。
#[utoipa::path(
    post, path = "/api/v1/templates/{id}/parse", tag = "模板解析",
    params(("id" = i64, Path)),
    responses((status = 202), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn queue_parse(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state
        .repo
        .template_file(id)
        .await?
        .ok_or_else(|| ApiError::from(RepoError::not_found(format!("模板 {id}"))))?;
    state
        .jobs
        .enqueue(
            "parse_template",
            serde_json::json!({"template_id": id}),
            Some(&id.to_string()),
            3,
        )
        .await
        .map_err(ApiError::internal)?;
    Ok(StatusCode::ACCEPTED)
}

/// 该客户模板版本列表。
#[utoipa::path(
    get, path = "/api/v1/customers/{customer_id}/templates", tag = "报告模板",
    params(("customer_id" = i64, Path, description = "客户 ID")),
    responses((status = 200, body = [TemplateVersion]), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn list(
    State(state): State<AppState>,
    Path(customer_id): Path<i64>,
) -> Result<Json<Vec<TemplateVersion>>, ApiError> {
    Ok(Json(state.repo.list_versions(customer_id).await?))
}

/// 短时下载地址：URL、到期时间与文件元数据。
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct DownloadUrl {
    pub(crate) url: String,
    pub(crate) expires_at: i64,
    pub(crate) filename: String,
    pub(crate) media_type: String,
    pub(crate) size_bytes: i64,
}

/// 签发 Excel 原件的短时下载 URL；对象不公开，须先通过 API 鉴权。
#[utoipa::path(
    get, path = "/api/v1/templates/{id}/file", tag = "报告模板",
    params(("id" = i64, Path, description = "模板 ID")),
    responses((status = 200, body = DownloadUrl), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn download(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<DownloadUrl>, ApiError> {
    let meta = state
        .repo
        .template_file(id)
        .await?
        .ok_or_else(|| ApiError::from(RepoError::not_found(format!("模板 {id}"))))?;
    let url = state
        .storage
        .presign_download(&meta.object_key, state.presign_ttl)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(DownloadUrl {
        url,
        expires_at: now_secs() + state.presign_ttl.as_secs() as i64,
        filename: meta.filename,
        media_type: meta.media_type,
        size_bytes: meta.size_bytes,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct ProductModelPayload {
    name: String,
}

/// 确认阶段查看与修改产品型号：按 (客户, 型号名) 复用记录。
#[utoipa::path(
    post, path = "/api/v1/templates/{id}/product-model", tag = "报告模板",
    params(("id" = i64, Path, description = "模板 ID")),
    request_body = ProductModelPayload,
    responses((status = 200, body = TemplateVersion), (status = 404, body = crate::openapi::ApiErrorResponse), (status = 409, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn set_product_model(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<ProductModelPayload>,
) -> Result<Json<TemplateVersion>, ApiError> {
    Ok(Json(state.repo.set_product_model(id, &payload.name).await?))
}

/// 将待确认版本置为已生效。
#[utoipa::path(
    post, path = "/api/v1/templates/{id}/activate", tag = "报告模板",
    params(("id" = i64, Path, description = "模板 ID")),
    responses((status = 200, body = TemplateVersion), (status = 404, body = crate::openapi::ApiErrorResponse), (status = 409, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn activate(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TemplateVersion>, ApiError> {
    Ok(Json(state.repo.activate(id).await?))
}

#[utoipa::path(get, path = "/api/v1/templates/{id}/items", tag = "模板检测项", params(("id" = i64, Path)), responses((status = 200, body = [DetectionItem])))]
pub(crate) async fn list_items(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<DetectionItem>>, ApiError> {
    Ok(Json(state.repo.list_items(id).await?))
}

#[utoipa::path(post, path = "/api/v1/templates/{id}/items", tag = "模板检测项", params(("id" = i64, Path)), request_body = DetectionItemInput, responses((status = 201, body = DetectionItem), (status = 409, body = crate::openapi::ApiErrorResponse)))]
pub(crate) async fn create_item(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(item): Json<DetectionItemInput>,
) -> Result<(StatusCode, Json<DetectionItem>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(state.repo.create_item(id, &item).await?),
    ))
}

#[utoipa::path(put, path = "/api/v1/templates/{id}/items/{item_id}", tag = "模板检测项", params(("id" = i64, Path), ("item_id" = i64, Path)), request_body = DetectionItemInput, responses((status = 200, body = DetectionItem), (status = 409, body = crate::openapi::ApiErrorResponse)))]
pub(crate) async fn update_item(
    State(state): State<AppState>,
    Path((_id, item_id)): Path<(i64, i64)>,
    Json(item): Json<DetectionItemInput>,
) -> Result<Json<DetectionItem>, ApiError> {
    Ok(Json(state.repo.update_item(item_id, &item).await?))
}

#[utoipa::path(delete, path = "/api/v1/templates/{id}/items/{item_id}", tag = "模板检测项", params(("id" = i64, Path), ("item_id" = i64, Path)), responses((status = 204)))]
pub(crate) async fn delete_item(
    State(state): State<AppState>,
    Path((_id, item_id)): Path<(i64, i64)>,
) -> Result<StatusCode, ApiError> {
    state.repo.delete_item(item_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
