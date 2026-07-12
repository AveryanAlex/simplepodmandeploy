use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;

use crate::{
    auth::{JwtSettings, verify_token},
    deploy::{DeployCoordinator, DeployExecutor},
    model::{DeployRequest, DeployStatus},
};

#[derive(Clone)]
struct AppState<E>
where
    E: DeployExecutor,
{
    jwt: JwtSettings,
    coordinator: DeployCoordinator<E>,
}

pub fn build_router<E>(jwt: JwtSettings, coordinator: DeployCoordinator<E>) -> Router
where
    E: DeployExecutor,
{
    Router::new()
        .route("/deploy", post(deploy::<E>))
        .with_state(AppState { jwt, coordinator })
}

async fn deploy<E>(
    State(state): State<AppState<E>>,
    headers: HeaderMap,
    Json(request): Json<DeployRequest>,
) -> Response
where
    E: DeployExecutor,
{
    let token = match bearer_token(&headers) {
        Some(token) => token,
        None => return error(StatusCode::UNAUTHORIZED, "missing bearer token"),
    };

    let claims = match verify_token(&state.jwt, token) {
        Ok(claims) => claims,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "invalid bearer token"),
    };

    let request = match request.normalized() {
        Ok(request) => request,
        Err(err) => return error(StatusCode::BAD_REQUEST, &err.to_string()),
    };

    if !claims.allows_all(&request.images) {
        return error(
            StatusCode::FORBIDDEN,
            "token is not allowed to request one or more images",
        );
    }

    match state.coordinator.submit(request, true).await {
        Ok(response) => {
            let status = match response.status {
                DeployStatus::Failed => StatusCode::INTERNAL_SERVER_ERROR,
                DeployStatus::Queued | DeployStatus::Completed => StatusCode::OK,
            };
            (status, Json(response)).into_response()
        }
        Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
