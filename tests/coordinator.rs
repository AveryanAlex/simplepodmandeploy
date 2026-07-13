use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use reploy::{
    deploy::{DeployCoordinator, DeployExecution, DeployExecutor, DeployJob, PulledDeploy},
    model::{DeployRequest, DeployStatus},
};

#[derive(Debug, Clone)]
struct RecordingExecutor {
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    restart_calls: Arc<Mutex<usize>>,
    delay: Duration,
}

impl RecordingExecutor {
    fn new(delay: Duration) -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
            restart_calls: Arc::new(Mutex::new(0)),
            delay,
        }
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }

    fn restart_count(&self) -> usize {
        *self.restart_calls.lock().unwrap()
    }
}

#[async_trait::async_trait]
impl DeployExecutor for RecordingExecutor {
    async fn pull_phase(&self, job: DeployJob) -> anyhow::Result<PulledDeploy> {
        tokio::time::sleep(self.delay).await;
        self.calls.lock().unwrap().push(job.images.clone());
        Ok(PulledDeploy {
            requested_images: job.images,
            matched_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            pulled_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            restart_units: vec!["container-api.service".to_string()],
        })
    }

    async fn restart_phase(&self, pulled: PulledDeploy) -> anyhow::Result<DeployExecution> {
        *self.restart_calls.lock().unwrap() += 1;
        Ok(DeployExecution {
            requested_images: pulled.requested_images,
            matched_images: pulled.matched_images,
            pulled_images: pulled.pulled_images,
            restarted_units: pulled.restart_units,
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
async fn coordinator_stream_sends_queued_and_terminal_events() {
    let executor = RecordingExecutor::new(Duration::from_millis(1));
    let coordinator = DeployCoordinator::new(executor);

    let mut events = coordinator
        .subscribe(DeployRequest {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        })
        .await
        .unwrap();

    assert!(matches!(
        events.recv().await.unwrap(),
        reploy::model::DeployEvent::Queued { requested_images }
            if requested_images == vec!["ghcr.io/averyanalex/*"]
    ));
    assert!(matches!(
        events.recv().await.unwrap(),
        reploy::model::DeployEvent::Completed { response }
            if response.status == DeployStatus::Completed
    ));
    assert!(events.recv().await.is_none());
}

#[tokio::test]
async fn dropping_progress_receiver_does_not_cancel_deployment() {
    let executor = RecordingExecutor::new(Duration::from_millis(10));
    let coordinator = DeployCoordinator::new(executor.clone());

    let events = coordinator
        .subscribe(DeployRequest {
            images: vec!["ghcr.io/averyanalex/*".to_string()],
        })
        .await
        .unwrap();
    drop(events);

    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(executor.calls().len(), 1);
    assert_eq!(executor.restart_count(), 1);
}

#[tokio::test]
async fn coordinator_merges_requests_that_arrive_before_restart_phase() {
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

    tokio::time::sleep(Duration::from_millis(75)).await;
    assert_eq!(
        executor.calls(),
        vec![
            vec!["ghcr.io/averyanalex/api:*".to_string()],
            vec![
                "ghcr.io/averyanalex/api:*".to_string(),
                "ghcr.io/averyanalex/worker:*".to_string(),
            ],
        ]
    );
    assert_eq!(executor.restart_count(), 1);
}
