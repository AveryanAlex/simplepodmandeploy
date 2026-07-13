use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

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
    pulls: BTreeMap<String, String>,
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
                "api-new-image-id".to_string(),
            ),
            (
                "ghcr.io/averyanalex/worker:main".to_string(),
                "worker-image-id".to_string(),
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

    async fn pull(&self, image: &str) -> anyhow::Result<String> {
        self.pulls
            .get(image)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing fake pull result for {image}"))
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
        image_id: format!("{name}-image-id"),
        systemd_unit: unit.to_string(),
    }
}

#[tokio::test]
async fn real_executor_restarts_only_when_running_image_differs_from_pulled_image() {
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
                "api-new-image-id".to_string(),
            ),
            (
                "ghcr.io/averyanalex/worker:main".to_string(),
                "worker-image-id".to_string(),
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

#[derive(Clone)]
struct PartialFailureOps {
    containers: Vec<AutoUpdateContainer>,
    restarted: Arc<Mutex<Vec<Vec<String>>>>,
}

#[async_trait]
impl OperationExecutor for PartialFailureOps {
    async fn list_containers(&self) -> anyhow::Result<Vec<AutoUpdateContainer>> {
        Ok(self.containers.clone())
    }

    async fn pull(&self, image: &str) -> anyhow::Result<String> {
        if image.ends_with("worker:main") {
            anyhow::bail!("worker pull failed");
        }
        Ok("api-new-image-id".to_string())
    }

    async fn restart(&self, units: &[String]) -> anyhow::Result<()> {
        self.restarted.lock().unwrap().push(units.to_vec());
        Ok(())
    }
}

#[tokio::test]
async fn real_executor_does_not_restart_any_units_after_a_partial_pull_failure() {
    let restarted = Arc::new(Mutex::new(Vec::new()));
    let executor = reploy::deploy::RealDeployExecutor::new(PartialFailureOps {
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
        restarted: restarted.clone(),
    });

    let error = executor
        .execute(DeployJob {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        })
        .await
        .unwrap_err();

    assert!(error.to_string().contains("worker pull failed"));
    assert!(restarted.lock().unwrap().is_empty());
}
