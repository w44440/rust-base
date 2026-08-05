use axum::{
    Json, Router,
    body::Bytes,
    extract::{Multipart, Path, Query, State},
    http::{
        StatusCode,
        header::{CONTENT_DISPOSITION, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use std::collections::HashMap;

use crate::{
    AppState,
    api::ApiError,
    repo::{RepoError, TemplateVersion},
};

const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// 模板版本级操作路由，挂在 `/api/v1/templates/{id}/...`。
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{id}", get(get_one))
        .route("/{id}/file", get(download))
        .route("/{id}/product-model", post(set_product_model))
        .route("/{id}/activate", post(activate))
}

/// 产品型号列表，可用 `?q=` 按规范化名称搜索。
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
async fn get_one(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TemplateVersion>, ApiError> {
    Ok(Json(state.repo.get_template(id).await?.ok_or_else(
        || ApiError::from(RepoError::not_found(format!("模板 {id}"))),
    )?))
}

/// 上传接口挂在客户路由下，需要 multipart 的 `file` 字段。
pub async fn upload(
    State(state): State<AppState>,
    Path(customer_id): Path<i64>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<TemplateVersion>), ApiError> {
    let mut filename = None;
    let mut file: Option<Bytes> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() == Some("file") {
            filename = field.file_name().map(str::to_string);
            file = Some(
                field
                    .bytes()
                    .await
                    .map_err(|e| ApiError::bad_request(e.to_string()))?,
            );
        }
    }
    let (Some(filename), Some(file)) = (filename, file) else {
        return Err(ApiError::bad_request("缺少 file 字段"));
    };
    let template = state
        .repo
        .upload_template(customer_id, &filename, &file)
        .await?;
    Ok((StatusCode::CREATED, Json(template)))
}

/// 该客户模板版本列表。
pub async fn list(
    State(state): State<AppState>,
    Path(customer_id): Path<i64>,
) -> Result<Json<Vec<TemplateVersion>>, ApiError> {
    Ok(Json(state.repo.list_versions(customer_id).await?))
}

/// 下载 Excel 原件：原文返回，文件名保持上传时的名字。
async fn download(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let excel = state
        .repo
        .download(id)
        .await?
        .ok_or_else(|| ApiError::from(RepoError::not_found(format!("模板 {id}"))))?;
    Ok((
        StatusCode::OK,
        [(CONTENT_TYPE, XLSX_MIME)],
        [(
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{}\"", excel.filename),
        )],
        excel.content,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct ProductModelPayload {
    name: String,
}

/// 确认阶段查看与修改产品型号：按 (客户, 型号名) 复用记录。
async fn set_product_model(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<ProductModelPayload>,
) -> Result<Json<TemplateVersion>, ApiError> {
    Ok(Json(state.repo.set_product_model(id, &payload.name).await?))
}

/// 将待确认版本置为已生效。
async fn activate(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<TemplateVersion>, ApiError> {
    Ok(Json(state.repo.activate(id).await?))
}
