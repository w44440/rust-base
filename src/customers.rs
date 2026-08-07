use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use serde::Deserialize;

use crate::{AppState, api::ApiError, repo::Customer};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/{id}", patch(rename).delete(remove))
        .route(
            "/{id}/templates",
            get(crate::templates::list).post(crate::templates::upload),
        )
        .route(
            "/{id}/template-workbooks",
            post(crate::workbooks::upload_workbook),
        )
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct CustomerPayload {
    name: String,
}

#[utoipa::path(
    get, path = "/api/v1/customers", tag = "客户",
    responses((status = 200, body = [Customer]), (status = 401, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn list(State(state): State<AppState>) -> Result<Json<Vec<Customer>>, ApiError> {
    Ok(Json(state.repo.list_customers().await?))
}

#[utoipa::path(
    post, path = "/api/v1/customers", tag = "客户",
    request_body = CustomerPayload,
    responses((status = 201, body = Customer), (status = 409, body = crate::openapi::ApiErrorResponse), (status = 401, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn create(
    State(state): State<AppState>,
    Json(payload): Json<CustomerPayload>,
) -> Result<(StatusCode, Json<Customer>), ApiError> {
    let customer = state.repo.create_customer(&payload.name).await?;
    Ok((StatusCode::CREATED, Json(customer)))
}

#[utoipa::path(
    patch, path = "/api/v1/customers/{id}", tag = "客户",
    params(("id" = i64, Path, description = "客户 ID")),
    request_body = CustomerPayload,
    responses((status = 200, body = Customer), (status = 404, body = crate::openapi::ApiErrorResponse), (status = 409, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn rename(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<CustomerPayload>,
) -> Result<Json<Customer>, ApiError> {
    Ok(Json(state.repo.rename_customer(id, &payload.name).await?))
}

#[utoipa::path(
    delete, path = "/api/v1/customers/{id}", tag = "客户",
    params(("id" = i64, Path, description = "客户 ID")),
    responses((status = 204), (status = 404, body = crate::openapi::ApiErrorResponse), (status = 409, body = crate::openapi::ApiErrorResponse))
)]
pub(crate) async fn remove(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.repo.delete_customer(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
