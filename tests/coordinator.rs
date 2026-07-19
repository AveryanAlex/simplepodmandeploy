use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};

use reploy::{
    deploy::{DeployCoordinator, DeployExecution, DeployExecutor, DeployJob, PulledDeploy},
    model::{DeployRequest, DeployStatus},
    patterns::image_matches_any,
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
        let matched_images: Vec<String> = [
            "ghcr.io/averyanalex/api:main",
            "ghcr.io/averyanalex/worker:main",
        ]
        .into_iter()
        .filter(|image| image_matches_any(image, &job.images))
        .map(ToString::to_string)
        .collect();
        let restart_images: BTreeMap<String, BTreeSet<String>> = matched_images
            .iter()
            .map(|image| {
                let service = image.rsplit('/').next().unwrap().split(':').next().unwrap();
                (
                    format!("container-{service}.service"),
                    BTreeSet::from([image.clone()]),
                )
            })
            .collect();
        Ok(PulledDeploy {
            requested_images: job.images,
            matched_images: matched_images.clone(),
            pulled_images: matched_images,
            restart_units: restart_images.keys().cloned().collect(),
            restart_images,
        })
    }

    async fn restart_phase(&self, pulled: PulledDeploy) -> anyhow::Result<DeployExecution> {
        *self.restart_calls.lock().unwrap() += 1;
        Ok(DeployExecution {
            requested_images: pulled.requested_images,
            matched_images: pulled.matched_images,
            pulled_images: pulled.pulled_images,
            restarted_units: pulled.restart_units,
            restart_images: pulled.restart_images,
        })
    }
}

#[derive(Clone)]
struct DelayedFailingExecutor;

#[async_trait::async_trait]
impl DeployExecutor for DelayedFailingExecutor {
    async fn pull_phase(&self, _job: DeployJob) -> anyhow::Result<PulledDeploy> {
        tokio::time::sleep(Duration::from_millis(50)).await;
        anyhow::bail!("sensitive registry failure detail")
    }

    async fn restart_phase(&self, _pulled: PulledDeploy) -> anyhow::Result<DeployExecution> {
        unreachable!("restart phase must not run after a pull failure")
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
    assert_eq!(
        response.restarted_units,
        vec!["container-api.service", "container-worker.service"]
    );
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

#[tokio::test]
async fn merged_responses_are_scoped_to_each_request() {
    let executor = RecordingExecutor::new(Duration::from_millis(50));
    let coordinator = DeployCoordinator::new(executor);

    let first = coordinator.clone();
    let api = tokio::spawn(async move {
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
    let worker = tokio::spawn(async move {
        coordinator
            .submit(
                DeployRequest {
                    images: vec!["ghcr.io/averyanalex/worker:*".to_string()],
                },
                true,
            )
            .await
            .unwrap()
    });

    let api = api.await.unwrap();
    let worker = worker.await.unwrap();

    assert_eq!(api.requested_images, vec!["ghcr.io/averyanalex/api:*"]);
    assert_eq!(api.matched_images, vec!["ghcr.io/averyanalex/api:main"]);
    assert_eq!(api.pulled_images, vec!["ghcr.io/averyanalex/api:main"]);
    assert_eq!(api.restarted_units, vec!["container-api.service"]);
    assert_eq!(
        worker.requested_images,
        vec!["ghcr.io/averyanalex/worker:*"]
    );
    assert_eq!(
        worker.matched_images,
        vec!["ghcr.io/averyanalex/worker:main"]
    );
    assert_eq!(
        worker.pulled_images,
        vec!["ghcr.io/averyanalex/worker:main"]
    );
    assert_eq!(worker.restarted_units, vec!["container-worker.service"]);
}

#[tokio::test]
async fn merged_failures_include_backend_error_details() {
    let coordinator = DeployCoordinator::new(DelayedFailingExecutor);

    let first = coordinator.clone();
    let api = tokio::spawn(async move {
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
    let worker = tokio::spawn(async move {
        coordinator
            .submit(
                DeployRequest {
                    images: vec!["ghcr.io/averyanalex/worker:*".to_string()],
                },
                true,
            )
            .await
            .unwrap()
    });

    for response in [api.await.unwrap(), worker.await.unwrap()] {
        assert_eq!(response.status, DeployStatus::Failed);
        assert_eq!(
            response.message,
            "deploy failed: sensitive registry failure detail"
        );
    }
}
