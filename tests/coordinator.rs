use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use simplepodmandeploy::{
    deploy::{DeployCoordinator, DeployExecution, DeployExecutor, DeployJob},
    model::{DeployRequest, DeployStatus},
};

#[derive(Debug, Clone)]
struct RecordingExecutor {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    delay: Duration,
}

impl RecordingExecutor {
    fn new(delay: Duration) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            delay,
        }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl DeployExecutor for RecordingExecutor {
    async fn execute(&self, job: DeployJob) -> anyhow::Result<DeployExecution> {
        tokio::time::sleep(self.delay).await;
        self.calls.lock().unwrap().push(job.images.clone());
        Ok(DeployExecution {
            requested_images: job.images,
            matched_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            pulled_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            restarted_units: vec!["container-api.service".to_string()],
        })
    }
}

#[tokio::test]
async fn coordinator_runs_single_request_to_completion() {
    let executor = RecordingExecutor::new(Duration::from_millis(1));
    let coordinator = DeployCoordinator::new(executor.clone());

    let response = coordinator
        .submit(
            DeployRequest {
                images: vec!["ghcr.io/averyanalex/*".to_string()],
            },
            true,
        )
        .await
        .unwrap();

    assert_eq!(response.status, DeployStatus::Completed);
    assert_eq!(response.restarted_units, vec!["container-api.service"]);
    assert_eq!(
        executor.calls(),
        vec![vec!["ghcr.io/averyanalex/*".to_string()]]
    );
}

#[tokio::test]
async fn coordinator_queues_no_wait_request() {
    let executor = RecordingExecutor::new(Duration::from_millis(25));
    let coordinator = DeployCoordinator::new(executor.clone());

    let response = coordinator
        .submit(
            DeployRequest {
                images: vec!["ghcr.io/averyanalex/*".to_string()],
            },
            false,
        )
        .await
        .unwrap();

    assert_eq!(response.status, DeployStatus::Queued);
    tokio::time::sleep(Duration::from_millis(75)).await;
    assert_eq!(executor.calls().len(), 1);
}

#[tokio::test]
async fn coordinator_merges_requests_while_busy() {
    let executor = RecordingExecutor::new(Duration::from_millis(50));
    let coordinator = DeployCoordinator::new(executor.clone());

    let first = coordinator.clone();
    let first_task = tokio::spawn(async move {
        first
            .submit(
                DeployRequest {
                    images: vec!["ghcr.io/averyanalex/api:*".to_string()],
                },
                true,
            )
            .await
            .unwrap()
    });

    tokio::time::sleep(Duration::from_millis(5)).await;

    let second = coordinator
        .submit(
            DeployRequest {
                images: vec!["ghcr.io/averyanalex/worker:*".to_string()],
            },
            false,
        )
        .await
        .unwrap();

    assert_eq!(second.status, DeployStatus::Queued);
    let first_response = first_task.await.unwrap();
    assert_eq!(first_response.status, DeployStatus::Completed);

    tokio::time::sleep(Duration::from_millis(125)).await;
    assert_eq!(
        executor.calls(),
        vec![
            vec!["ghcr.io/averyanalex/api:*".to_string()],
            vec!["ghcr.io/averyanalex/worker:*".to_string()],
        ]
    );
}
