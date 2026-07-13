use std::collections::BTreeMap;

use async_trait::async_trait;
use reploy::{
    deploy::{
        DeployCoordinator, DeployExecution, DeployExecutor, DeployJob, OperationExecutor,
        PulledDeploy,
    },
    model::{DeployEvent, DeployRequest, DeployStatus},
    podman::{AutoUpdateContainer, PullOutcome},
};

#[derive(Clone)]
struct FakeOps {
    containers: Vec<AutoUpdateContainer>,
    pulls: BTreeMap<String, PullOutcome>,
}

#[tokio::test]
async fn real_executor_reports_granular_progress() {
    let ops = FakeOps {
        containers: vec![
            container(
                "api",
                "ghcr.io/averyanalex/api:main",
                "container-api.service",
            ),
            container(
                "worker",
                "ghcr.io/averyanalex/worker:main",
                "container-worker.service",
            ),
        ],
        pulls: vec![
            (
                "ghcr.io/averyanalex/api:main".to_string(),
                PullOutcome::Updated,
            ),
            (
                "ghcr.io/averyanalex/worker:main".to_string(),
                PullOutcome::Unchanged,
            ),
        ]
        .into_iter()
        .collect(),
    };
    let coordinator = DeployCoordinator::new(reploy::deploy::RealDeployExecutor::new(ops));
    let mut events = coordinator
        .subscribe(DeployRequest {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        })
        .await
        .unwrap();
    let mut collected = Vec::new();
    while let Some(event) = events.recv().await {
        collected.push(event);
    }

    assert_eq!(
        collected,
        vec![
            DeployEvent::Queued {
                requested_images: vec!["ghcr.io/averyanalex/*".to_string()],
            },
            DeployEvent::Discovering,
            DeployEvent::Matched {
                images: vec![
                    "ghcr.io/averyanalex/api:main".to_string(),
                    "ghcr.io/averyanalex/worker:main".to_string(),
                ],
            },
            DeployEvent::Pulling {
                image: "ghcr.io/averyanalex/api:main".to_string(),
                current: 1,
                total: 2,
            },
            DeployEvent::PullCompleted {
                image: "ghcr.io/averyanalex/api:main".to_string(),
                outcome: PullOutcome::Updated,
                current: 1,
                total: 2,
            },
            DeployEvent::Pulling {
                image: "ghcr.io/averyanalex/worker:main".to_string(),
                current: 2,
                total: 2,
            },
            DeployEvent::PullCompleted {
                image: "ghcr.io/averyanalex/worker:main".to_string(),
                outcome: PullOutcome::Unchanged,
                current: 2,
                total: 2,
            },
            DeployEvent::Restarting {
                units: vec!["container-api.service".to_string()],
            },
            DeployEvent::RestartCompleted {
                units: vec!["container-api.service".to_string()],
            },
            DeployEvent::Completed {
                response: reploy::model::DeployResponse {
                    status: DeployStatus::Completed,
                    requested_images: vec!["ghcr.io/averyanalex/*".to_string()],
                    matched_images: vec![
                        "ghcr.io/averyanalex/api:main".to_string(),
                        "ghcr.io/averyanalex/worker:main".to_string(),
                    ],
                    pulled_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
                    restarted_units: vec!["container-api.service".to_string()],
                    message: "deploy completed".to_string(),
                },
            },
        ]
    );
}

#[async_trait]
impl OperationExecutor for FakeOps {
    async fn list_containers(&self) -> anyhow::Result<Vec<AutoUpdateContainer>> {
        Ok(self.containers.clone())
    }

    async fn pull(&self, image: &str) -> anyhow::Result<PullOutcome> {
        Ok(*self.pulls.get(image).unwrap_or(&PullOutcome::Unchanged))
    }

    async fn restart(&self, _units: &[String]) -> anyhow::Result<()> {
        Ok(())
    }
}

fn container(name: &str, image: &str, unit: &str) -> AutoUpdateContainer {
    AutoUpdateContainer {
        id: format!("{name}-id"),
        name: name.to_string(),
        image: image.to_string(),
        systemd_unit: unit.to_string(),
    }
}

#[tokio::test]
async fn real_executor_pulls_matching_images_and_restarts_updated_units() {
    let ops = FakeOps {
        containers: vec![
            container(
                "api",
                "ghcr.io/averyanalex/api:main",
                "container-api.service",
            ),
            container(
                "worker",
                "ghcr.io/averyanalex/worker:main",
                "container-worker.service",
            ),
            container(
                "nginx",
                "docker.io/library/nginx:latest",
                "container-nginx.service",
            ),
        ],
        pulls: vec![
            (
                "ghcr.io/averyanalex/api:main".to_string(),
                PullOutcome::Updated,
            ),
            (
                "ghcr.io/averyanalex/worker:main".to_string(),
                PullOutcome::Unchanged,
            ),
        ]
        .into_iter()
        .collect(),
    };
    let executor = reploy::deploy::RealDeployExecutor::new(ops);

    let pulled: PulledDeploy = executor
        .pull_phase(DeployJob {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        })
        .await
        .unwrap();
    let result: DeployExecution = executor.restart_phase(pulled).await.unwrap();

    assert_eq!(result.requested_images, vec!["ghcr.io/averyanalex/*"]);
    assert_eq!(
        result.matched_images,
        vec![
            "ghcr.io/averyanalex/api:main".to_string(),
            "ghcr.io/averyanalex/worker:main".to_string(),
        ]
    );
    assert_eq!(result.pulled_images, vec!["ghcr.io/averyanalex/api:main"]);
    assert_eq!(result.restarted_units, vec!["container-api.service"]);
}
