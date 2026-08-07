//! 工作簿上传、候选查看和模板创建流程。

use axum::{
    Json, Router,
    extract::{Multipart, Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::{
    AppState,
    api::ApiError,
    repo::{CandidatePreview, CandidateStatus, TemplateCandidate, TemplateFile, TemplateWorkbook},
    storage::{PREFIX_TEMPLATES, sha256_hex},
    workbook::{MAX_XLSX_BYTES, inspect_xlsx, preview_sheet, split_xlsx},
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{id}/candidates", get(list_candidates))
        .route("/{id}/create-templates", post(create_templates))
        .route("/candidates/{id}/preview", get(preview))
        .route("/candidates/{id}/file", get(download))
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct WorkbookUploadResponse {
    pub workbook: TemplateWorkbook,
    pub candidates: Vec<TemplateCandidate>,
}

/// 上传模板工作簿：校验并同步拆分出各非空白 Sheet 的模板候选。
#[utoipa::path(
    post, path = "/api/v1/customers/{customer_id}/template-workbooks", tag = "模板工作簿",
    params(("customer_id" = i64, Path, description = "客户 ID")),
    request_body(content = crate::openapi::UploadTemplateRequest, content_type = "multipart/form-data"),
    responses((status = 201, body = WorkbookUploadResponse), (status = 400, body = crate::openapi::ApiErrorResponse), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn upload_workbook(
    State(state): State<AppState>,
    Path(customer_id): Path<i64>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<WorkbookUploadResponse>), ApiError> {
    let mut filename = None;
    let mut bytes = Vec::new();
    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| ApiError::bad_request(e.to_string()))?
    {
        if field.name() != Some("file") {
            continue;
        }
        filename = field.file_name().map(str::to_string);
        if !filename
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .ends_with(".xlsx")
        {
            return Err(ApiError::bad_request("仅接受 .xlsx 文件"));
        }
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|e| ApiError::bad_request(e.to_string()))?
        {
            if bytes.len() + chunk.len() > MAX_XLSX_BYTES {
                return Err(ApiError::bad_request("模板文件不能超过 20 MB"));
            }
            bytes.extend_from_slice(&chunk);
        }
    }
    let filename = filename.ok_or_else(|| ApiError::bad_request("缺少 file 字段"))?;
    let info = inspect_xlsx(&bytes).map_err(|e| ApiError::bad_request(e.to_string()))?;
    let original_key = format!("workbooks/{}", uuid::Uuid::new_v4());
    state
        .storage
        .put(&original_key, &bytes, crate::templates::XLSX_MIME)
        .await
        .map_err(ApiError::internal)?;
    let workbook_file = TemplateFile {
        object_key: original_key,
        filename: filename.clone(),
        media_type: crate::templates::XLSX_MIME.to_string(),
        size_bytes: bytes.len() as i64,
        checksum_sha256: sha256_hex(&bytes),
    };
    let workbook = match state
        .repo
        .create_workbook(customer_id, &workbook_file)
        .await
    {
        Ok(value) => value,
        Err(error) => {
            let _ = state.storage.delete(&workbook_file.object_key).await;
            return Err(error.into());
        }
    };
    let mut candidates = Vec::new();
    for sheet in info.sheets.into_iter().filter(|sheet| sheet.has_content) {
        let split = split_xlsx(&bytes, &sheet).map_err(ApiError::internal)?;
        let key = format!("{PREFIX_TEMPLATES}candidates/{}", uuid::Uuid::new_v4());
        let file = TemplateFile {
            object_key: key,
            filename: format!("{}-{}.xlsx", filename.trim_end_matches(".xlsx"), sheet.name),
            media_type: crate::templates::XLSX_MIME.to_string(),
            size_bytes: split.len() as i64,
            checksum_sha256: sha256_hex(&split),
        };
        state
            .storage
            .put(&file.object_key, &split, crate::templates::XLSX_MIME)
            .await
            .map_err(ApiError::internal)?;
        let candidate = TemplateCandidate {
            id: 0,
            workbook_id: workbook.id,
            customer_id,
            sheet_name: sheet.name.clone(),
            ordinal: sheet.ordinal,
            status: CandidateStatus::Completed,
            error: None,
            product_model_hint: Some(sheet.name),
            product_model_id: None,
            template_id: None,
            file,
        };
        match state.repo.create_candidate(&candidate).await {
            Ok(value) => candidates.push(value),
            Err(error) => return Err(error.into()),
        }
    }
    Ok((
        StatusCode::CREATED,
        Json(WorkbookUploadResponse {
            workbook,
            candidates,
        }),
    ))
}

/// 模板候选列表：每个非空白 Sheet 对应一个待用户确认的候选。
#[utoipa::path(
    get, path = "/api/v1/template-workbooks/{id}/candidates", tag = "模板工作簿",
    params(("id" = i64, Path, description = "工作簿 ID")),
    responses((status = 200, body = [TemplateCandidate]), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn list_candidates(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<TemplateCandidate>>, ApiError> {
    Ok(Json(state.repo.list_candidates(id).await?))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CreateTemplatesPayload {
    candidates: Vec<CreateCandidate>,
}
#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CreateCandidate {
    candidate_id: i64,
    product_model: String,
}
#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct CreateResult {
    candidate_id: i64,
    status: String,
    template_id: Option<i64>,
    message: Option<String>,
}

/// 用户选择候选并确认产品型号，批量创建或复用报告模板；同批内型号名不得重复。
#[utoipa::path(
    post, path = "/api/v1/template-workbooks/{id}/create-templates", tag = "模板工作簿",
    params(("id" = i64, Path, description = "工作簿 ID")),
    request_body = CreateTemplatesPayload,
    responses((status = 200, body = [CreateResult]), (status = 404, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn create_templates(
    State(state): State<AppState>,
    Path(workbook_id): Path<i64>,
    Json(payload): Json<CreateTemplatesPayload>,
) -> Result<Json<Vec<CreateResult>>, ApiError> {
    let candidates = state.repo.list_candidates(workbook_id).await?;
    let mut seen = std::collections::HashSet::new();
    let mut results = Vec::new();
    for selection in payload.candidates {
        let Some(mut candidate) = candidates
            .iter()
            .find(|item| item.id == selection.candidate_id)
            .cloned()
        else {
            results.push(CreateResult {
                candidate_id: selection.candidate_id,
                status: "failed".into(),
                template_id: None,
                message: Some("候选不存在".into()),
            });
            continue;
        };
        let normalized = selection
            .product_model
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if normalized.is_empty() || !seen.insert(normalized.clone()) {
            results.push(CreateResult {
                candidate_id: candidate.id,
                status: "conflict".into(),
                template_id: None,
                message: Some("同次选择中产品型号重复或为空".into()),
            });
            continue;
        }
        if let Some(id) = candidate.template_id {
            candidate.product_model_id = state
                .repo
                .get_template(id)
                .await?
                .and_then(|template| template.product_model_id);
            state.repo.update_candidate(&candidate).await?;
            results.push(CreateResult {
                candidate_id: candidate.id,
                status: "reused".into(),
                template_id: Some(id),
                message: None,
            });
            continue;
        }
        match state
            .repo
            .confirm_candidate(candidate.id, &selection.product_model)
            .await
        {
            Ok(template) => {
                results.push(CreateResult {
                    candidate_id: candidate.id,
                    status: if candidate.template_id.is_some() {
                        "reused"
                    } else {
                        "created"
                    }
                    .into(),
                    template_id: Some(template.id),
                    message: None,
                });
            }
            Err(error) => results.push(CreateResult {
                candidate_id: candidate.id,
                status: "failed".into(),
                template_id: None,
                message: Some(error.to_string()),
            }),
        }
    }
    Ok(Json(results))
}

/// 模板候选只读预览：返回拆分文件目标 Sheet 的单元格内容与基本格式。
#[utoipa::path(
    get, path = "/api/v1/template-workbooks/candidates/{id}/preview", tag = "模板工作簿",
    params(("id" = i64, Path, description = "候选 ID")),
    responses((status = 200, body = CandidatePreview), (status = 400, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn preview(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<CandidatePreview>, ApiError> {
    let candidate = state
        .repo
        .get_candidate(id)
        .await?
        .ok_or_else(|| ApiError::bad_request("候选不存在"))?;
    let bytes = state
        .storage
        .get(&candidate.file.object_key)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError::bad_request("候选文件不存在"))?;
    let info = inspect_xlsx(&bytes).map_err(ApiError::internal)?;
    let sheet = info
        .sheets
        .iter()
        .find(|sheet| sheet.name == candidate.sheet_name)
        .ok_or_else(|| ApiError::bad_request("候选 Sheet 不存在"))?;
    Ok(Json(CandidatePreview {
        candidate_id: id,
        sheet_name: candidate.sheet_name,
        cells: preview_sheet(&bytes, sheet).map_err(ApiError::internal)?,
    }))
}

/// 签发拆分模板候选 Excel 原件的短时下载 URL。
#[utoipa::path(
    get, path = "/api/v1/template-workbooks/candidates/{id}/file", tag = "模板工作簿",
    params(("id" = i64, Path, description = "候选 ID")),
    responses((status = 200, body = crate::templates::DownloadUrl), (status = 400, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn download(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<crate::templates::DownloadUrl>, ApiError> {
    let candidate = state
        .repo
        .get_candidate(id)
        .await?
        .ok_or_else(|| ApiError::bad_request("候选不存在"))?;
    let url = state
        .storage
        .presign_download(&candidate.file.object_key, state.presign_ttl)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(crate::templates::DownloadUrl {
        url,
        expires_at: crate::storage::now_secs() + state.presign_ttl.as_secs() as i64,
        filename: candidate.file.filename,
        media_type: candidate.file.media_type,
        size_bytes: candidate.file.size_bytes,
    }))
}
