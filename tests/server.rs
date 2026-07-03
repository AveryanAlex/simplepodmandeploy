use std::time::Duration;

use async_trait::async_trait;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use simplepodmandeploy::{
    auth::{JwtSettings, issue_token},
    deploy::{DeployCoordinator, DeployExecution, DeployExecutor, DeployJob, PulledDeploy},
    server::build_router,
};
use tower::ServiceExt;

#[derive(Clone)]
struct SuccessExecutor;

#[async_trait]
impl DeployExecutor for SuccessExecutor {
    async fn pull_phase(&self, job: DeployJob) -> anyhow::Result<PulledDeploy> {
        Ok(PulledDeploy {
            requested_images: job.images,
            matched_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            pulled_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            restart_units: vec!["container-api.service".to_string()],
        })
    }

    async fn restart_phase(&self, pulled: PulledDeploy) -> anyhow::Result<DeployExecution> {
        Ok(DeployExecution {
            requested_images: pulled.requested_images,
            matched_images: pulled.matched_images,
            pulled_images: pulled.pulled_images,
            restarted_units: pulled.restart_units,
        })
    }
}

#[tokio::test]
async fn deploy_endpoint_accepts_authorized_request() {
    let settings = JwtSettings::new("secret".to_string());
    let token = issue_token(
        &settings,
        vec!["ghcr.io/averyanalex/*".to_string()],
        Duration::from_secs(60),
    )
    .unwrap();
    let coordinator = DeployCoordinator::new(SuccessExecutor);
    let app = build_router(settings, coordinator);

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/deploy")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"images":["ghcr.io/averyanalex/api:main"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn deploy_endpoint_rejects_missing_token() {
    let settings = JwtSettings::new("secret".to_string());
    let coordinator = DeployCoordinator::new(SuccessExecutor);
    let app = build_router(settings, coordinator);

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/deploy")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"images":["ghcr.io/averyanalex/api:main"]}"#))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn deploy_endpoint_rejects_image_not_allowed_by_token() {
    let settings = JwtSettings::new("secret".to_string());
    let token = issue_token(
        &settings,
        vec!["ghcr.io/averyanalex/*".to_string()],
        Duration::from_secs(60),
    )
    .unwrap();
    let coordinator = DeployCoordinator::new(SuccessExecutor);
    let app = build_router(settings, coordinator);

    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/deploy")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"images":["docker.io/library/nginx:latest"]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
