use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch},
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
}

#[derive(Deserialize)]
pub struct CustomerPayload {
    name: String,
}

async fn list(State(state): State<AppState>) -> Result<Json<Vec<Customer>>, ApiError> {
    Ok(Json(state.repo.list_customers().await?))
}

async fn create(
    State(state): State<AppState>,
    Json(payload): Json<CustomerPayload>,
) -> Result<(StatusCode, Json<Customer>), ApiError> {
    let customer = state.repo.create_customer(&payload.name).await?;
    Ok((StatusCode::CREATED, Json(customer)))
}

async fn rename(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<CustomerPayload>,
) -> Result<Json<Customer>, ApiError> {
    Ok(Json(state.repo.rename_customer(id, &payload.name).await?))
}

async fn remove(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    state.repo.delete_customer(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
