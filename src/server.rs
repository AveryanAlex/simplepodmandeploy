use std::{convert::Infallible, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::post,
};
use serde_json::json;
use tokio_stream::{StreamExt, wrappers::UnboundedReceiverStream};

use crate::{
    auth::{JwtSettings, verify_token},
    deploy::{DeployCoordinator, DeployExecutor},
    model::{DeployEvent, DeployRequest, DeployStatus},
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

    if accepts_event_stream(&headers) {
        return match state.coordinator.subscribe(request).await {
            Ok(events) => event_stream_response(events),
            Err(err) => error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
        };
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

fn accepts_event_stream(headers: &HeaderMap) -> bool {
    let mut event_stream_quality: Option<f32> = None;
    let mut json_quality = 0.0_f32;

    for value in headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
    {
        let mut parts = value.split(';');
        let media_type = parts.next().unwrap_or_default().trim();
        let quality = parts
            .filter_map(|parameter| parameter.trim().split_once('='))
            .find(|(name, _)| name.trim().eq_ignore_ascii_case("q"))
            .map(|(_, value)| {
                value
                    .trim()
                    .trim_matches('"')
                    .parse::<f32>()
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0)
            })
            .unwrap_or(1.0);

        if media_type.eq_ignore_ascii_case("text/event-stream") {
            event_stream_quality = Some(event_stream_quality.unwrap_or(0.0).max(quality));
        } else if media_type.eq_ignore_ascii_case("application/json")
            || media_type.eq_ignore_ascii_case("application/*")
            || media_type == "*/*"
        {
            json_quality = json_quality.max(quality);
        }
    }

    event_stream_quality.is_some_and(|quality| quality > 0.0 && quality >= json_quality)
}

fn event_stream_response(events: tokio::sync::mpsc::UnboundedReceiver<DeployEvent>) -> Response {
    let stream = UnboundedReceiverStream::new(events).map(|event| {
        let event_type = event.event_type();
        let data = serde_json::to_string(&event).expect("DeployEvent must serialize");
        Ok::<_, Infallible>(Event::default().event(event_type).data(data))
    });
    let mut response = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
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
