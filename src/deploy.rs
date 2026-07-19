use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex as StdMutex},
};

use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::{
    model::{DeployEvent, DeployRequest, DeployResponse, DeployStatus},
    patterns::image_matches_any,
    podman::{AutoUpdateContainer, PullOutcome},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployPlan {
    pub matched_images: Vec<String>,
    pub pulled_images: Vec<String>,
    pub restart_units: Vec<String>,
    pub restart_images: BTreeMap<String, BTreeSet<String>>,
}

pub fn build_restart_plan(
    containers: &[AutoUpdateContainer],
    requested_patterns: &[String],
    pull_outcomes: &BTreeMap<String, PullOutcome>,
) -> DeployPlan {
    let matching: Vec<&AutoUpdateContainer> = containers
        .iter()
        .filter(|container| image_matches_any(&container.image, requested_patterns))
        .collect();

    let matched_images: Vec<String> = matching
        .iter()
        .map(|container| container.image.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let pulled_images: Vec<String> = pull_outcomes
        .iter()
        .filter_map(|(image, outcome)| (*outcome == PullOutcome::Updated).then_some(image.clone()))
        .collect();

    let updated_images: BTreeSet<String> = pulled_images.iter().cloned().collect();
    let restart_images: BTreeMap<String, BTreeSet<String>> = matching
        .iter()
        .filter(|container| updated_images.contains(&container.image))
        .fold(BTreeMap::new(), |mut targets, container| {
            targets
                .entry(container.systemd_unit.clone())
                .or_default()
                .insert(container.image.clone());
            targets
        });
    let restart_units = restart_images.keys().cloned().collect();

    DeployPlan {
        matched_images,
        pulled_images,
        restart_units,
        restart_images,
    }
}

fn pull_outcome_for_running_containers(
    containers: &[AutoUpdateContainer],
    image: &str,
    pulled_image_id: &str,
) -> PullOutcome {
    let pulled_image_id = normalized_image_id(pulled_image_id);
    if containers.iter().any(|container| {
        container.image == image && normalized_image_id(&container.image_id) != pulled_image_id
    }) {
        PullOutcome::Updated
    } else {
        PullOutcome::Unchanged
    }
}

fn normalized_image_id(image_id: &str) -> &str {
    image_id.strip_prefix("sha256:").unwrap_or(image_id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployJob {
    pub images: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployExecution {
    pub requested_images: Vec<String>,
    pub matched_images: Vec<String>,
    pub pulled_images: Vec<String>,
    pub restarted_units: Vec<String>,
    pub restart_images: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulledDeploy {
    pub requested_images: Vec<String>,
    pub matched_images: Vec<String>,
    pub pulled_images: Vec<String>,
    pub restart_units: Vec<String>,
    pub restart_images: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct DeployProgress {
    subscribers: Arc<Vec<ProgressSubscriber>>,
    matched_images: Arc<StdMutex<Vec<String>>>,
}

#[derive(Debug, Clone)]
struct ProgressSubscriber {
    requested_patterns: Vec<String>,
    events: mpsc::UnboundedSender<DeployEvent>,
}

impl DeployProgress {
    fn new(subscribers: Vec<(Vec<String>, mpsc::UnboundedSender<DeployEvent>)>) -> Self {
        Self {
            subscribers: Arc::new(
                subscribers
                    .into_iter()
                    .map(|(requested_patterns, events)| ProgressSubscriber {
                        requested_patterns,
                        events,
                    })
                    .collect(),
            ),
            matched_images: Arc::new(StdMutex::new(Vec::new())),
        }
    }

    pub fn emit(&self, event: DeployEvent) {
        if let DeployEvent::Matched { images } = &event {
            *self.matched_images.lock().unwrap() = images.clone();
        }
        let matched_images = self.matched_images.lock().unwrap().clone();
        for subscriber in self.subscribers.iter() {
            if let Some(event) = scoped_event(
                &event,
                &subscriber.requested_patterns,
                &matched_images,
                None,
            ) {
                let _ = subscriber.events.send(event);
            }
        }
    }

    pub fn emit_restart(
        &self,
        completed: bool,
        units: &[String],
        restart_images: &BTreeMap<String, BTreeSet<String>>,
    ) {
        let event = if completed {
            DeployEvent::RestartCompleted {
                units: units.to_vec(),
            }
        } else {
            DeployEvent::Restarting {
                units: units.to_vec(),
            }
        };
        let matched_images = self.matched_images.lock().unwrap().clone();
        for subscriber in self.subscribers.iter() {
            if let Some(event) = scoped_event(
                &event,
                &subscriber.requested_patterns,
                &matched_images,
                Some(restart_images),
            ) {
                let _ = subscriber.events.send(event);
            }
        }
    }
}

fn scoped_event(
    event: &DeployEvent,
    requested_patterns: &[String],
    matched_images: &[String],
    restart_images: Option<&BTreeMap<String, BTreeSet<String>>>,
) -> Option<DeployEvent> {
    let visible_images = || {
        matched_images
            .iter()
            .filter(|image| image_matches_any(image, requested_patterns))
            .cloned()
            .collect::<Vec<_>>()
    };
    let visible_units = |units: &[String]| {
        units
            .iter()
            .filter(|unit| {
                restart_images
                    .and_then(|images| images.get(*unit))
                    .is_some_and(|images| {
                        images
                            .iter()
                            .any(|image| image_matches_any(image, requested_patterns))
                    })
            })
            .cloned()
            .collect()
    };

    match event {
        DeployEvent::Queued { requested_images } => Some(DeployEvent::Queued {
            requested_images: requested_images
                .iter()
                .filter(|image| image_matches_any(image, requested_patterns))
                .cloned()
                .collect(),
        }),
        DeployEvent::Discovering => Some(DeployEvent::Discovering),
        DeployEvent::Matched { .. } => Some(DeployEvent::Matched {
            images: visible_images(),
        }),
        DeployEvent::Pulling { image, .. } => {
            let images = visible_images();
            let current = images.iter().position(|candidate| candidate == image)? + 1;
            Some(DeployEvent::Pulling {
                image: image.clone(),
                current,
                total: images.len(),
            })
        }
        DeployEvent::PullCompleted { image, outcome, .. } => {
            let images = visible_images();
            let current = images.iter().position(|candidate| candidate == image)? + 1;
            Some(DeployEvent::PullCompleted {
                image: image.clone(),
                outcome: *outcome,
                current,
                total: images.len(),
            })
        }
        DeployEvent::Restarting { units } => Some(DeployEvent::Restarting {
            units: visible_units(units),
        }),
        DeployEvent::RestartCompleted { units } => Some(DeployEvent::RestartCompleted {
            units: visible_units(units),
        }),
        DeployEvent::Completed { response } => Some(DeployEvent::Completed {
            response: scoped_response(response, requested_patterns, restart_images),
        }),
        DeployEvent::Failed { response } => Some(DeployEvent::Failed {
            response: scoped_response(response, requested_patterns, restart_images),
        }),
    }
}

#[async_trait]
pub trait DeployExecutor: Clone + Send + Sync + 'static {
    async fn pull_phase(&self, job: DeployJob) -> Result<PulledDeploy>;
    async fn restart_phase(&self, pulled: PulledDeploy) -> Result<DeployExecution>;

    async fn pull_phase_with_progress(
        &self,
        job: DeployJob,
        _progress: DeployProgress,
    ) -> Result<PulledDeploy> {
        self.pull_phase(job).await
    }

    async fn restart_phase_with_progress(
        &self,
        pulled: PulledDeploy,
        _progress: DeployProgress,
    ) -> Result<DeployExecution> {
        self.restart_phase(pulled).await
    }

    async fn execute(&self, job: DeployJob) -> Result<DeployExecution> {
        let pulled = self.pull_phase(job).await?;
        self.restart_phase(pulled).await
    }
}

#[derive(Clone)]
pub struct DeployCoordinator<E> {
    executor: E,
    state: Arc<Mutex<CoordinatorState>>,
}

struct CoordinatorState {
    running: bool,
    queue: VecDeque<QueuedRequest>,
}

struct QueuedRequest {
    request: DeployRequest,
    waiter: Option<oneshot::Sender<Result<DeployResponse, String>>>,
    events: Option<mpsc::UnboundedSender<DeployEvent>>,
}

impl<E> DeployCoordinator<E>
where
    E: DeployExecutor,
{
    pub fn new(executor: E) -> Self {
        Self {
            executor,
            state: Arc::new(Mutex::new(CoordinatorState {
                running: false,
                queue: VecDeque::new(),
            })),
        }
    }

    pub async fn submit(&self, request: DeployRequest, wait: bool) -> Result<DeployResponse> {
        let request = request.normalized()?;
        let (tx, rx) = if wait {
            let (tx, rx) = oneshot::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };

        let mut state = self.state.lock().await;
        state.queue.push_back(QueuedRequest {
            request: request.clone(),
            waiter: tx,
            events: None,
        });
        let should_start = !state.running;
        if should_start {
            state.running = true;
        }
        drop(state);

        if should_start {
            let worker = self.clone();
            tokio::spawn(async move { worker.run_worker().await });
        }

        if let Some(rx) = rx {
            match rx.await {
                Ok(Ok(response)) => Ok(response),
                Ok(Err(message)) => Ok(failed_response(request.images, message)),
                Err(_) => Ok(failed_response(
                    request.images,
                    "deploy worker stopped before responding".to_string(),
                )),
            }
        } else {
            Ok(DeployResponse {
                status: DeployStatus::Queued,
                requested_images: request.images,
                matched_images: Vec::new(),
                pulled_images: Vec::new(),
                restarted_units: Vec::new(),
                message: "request queued".to_string(),
            })
        }
    }

    pub async fn subscribe(
        &self,
        request: DeployRequest,
    ) -> Result<mpsc::UnboundedReceiver<DeployEvent>> {
        let request = request.normalized()?;
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(DeployEvent::Queued {
            requested_images: request.images.clone(),
        });

        let mut state = self.state.lock().await;
        state.queue.push_back(QueuedRequest {
            request,
            waiter: None,
            events: Some(tx),
        });
        let should_start = !state.running;
        if should_start {
            state.running = true;
        }
        drop(state);

        if should_start {
            let worker = self.clone();
            tokio::spawn(async move { worker.run_worker().await });
        }

        Ok(rx)
    }

    async fn run_worker(self) {
        loop {
            let queued = self.drain_queue().await;
            if queued.is_empty() {
                let mut state = self.state.lock().await;
                if state.queue.is_empty() {
                    state.running = false;
                    return;
                }
                continue;
            }

            let mut all_queued = queued;
            let mut merged_images = merge_images(&all_queued);

            loop {
                let progress = DeployProgress::new(
                    all_queued
                        .iter()
                        .filter_map(|item| {
                            item.events
                                .clone()
                                .map(|events| (item.request.images.clone(), events))
                        })
                        .collect(),
                );
                let pull_result = self
                    .executor
                    .pull_phase_with_progress(
                        DeployJob {
                            images: merged_images.clone(),
                        },
                        progress.clone(),
                    )
                    .await;
                let newly_queued = self.drain_queue().await;

                if newly_queued.is_empty() {
                    let final_result = match pull_result {
                        Ok(pulled) => {
                            self.executor
                                .restart_phase_with_progress(pulled, progress)
                                .await
                        }
                        Err(err) => Err(err),
                    };
                    let final_result = match final_result {
                        Ok(execution) => FinalDeployResult::Completed(execution),
                        Err(err) => {
                            let message = format!("deploy failed: {err}");
                            tracing::error!(error = %err, "deployment failed");
                            FinalDeployResult::Failed(message)
                        }
                    };
                    for item in all_queued {
                        let response = response_for_request(&item.request, &final_result);
                        if let Some(events) = item.events {
                            let terminal = match response.status {
                                DeployStatus::Completed => DeployEvent::Completed {
                                    response: response.clone(),
                                },
                                DeployStatus::Failed => DeployEvent::Failed {
                                    response: response.clone(),
                                },
                                DeployStatus::Queued => {
                                    unreachable!("terminal deployment response cannot be queued")
                                }
                            };
                            let _ = events.send(terminal);
                        }
                        if let Some(waiter) = item.waiter {
                            let _ = waiter.send(Ok(response));
                        }
                    }
                    break;
                }

                all_queued.extend(newly_queued);
                merged_images = merge_images(&all_queued);
            }
        }
    }

    async fn drain_queue(&self) -> Vec<QueuedRequest> {
        let mut state = self.state.lock().await;
        state.queue.drain(..).collect()
    }
}

fn merge_images(queued: &[QueuedRequest]) -> Vec<String> {
    queued
        .iter()
        .flat_map(|item| item.request.images.iter().cloned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

enum FinalDeployResult {
    Completed(DeployExecution),
    Failed(String),
}

fn response_for_request(request: &DeployRequest, result: &FinalDeployResult) -> DeployResponse {
    match result {
        FinalDeployResult::Completed(execution) => DeployResponse {
            status: DeployStatus::Completed,
            requested_images: request.images.clone(),
            matched_images: execution
                .matched_images
                .iter()
                .filter(|image| image_matches_any(image, &request.images))
                .cloned()
                .collect(),
            pulled_images: execution
                .pulled_images
                .iter()
                .filter(|image| image_matches_any(image, &request.images))
                .cloned()
                .collect(),
            restarted_units: execution
                .restarted_units
                .iter()
                .filter(|unit| {
                    execution.restart_images.get(*unit).is_some_and(|images| {
                        images
                            .iter()
                            .any(|image| image_matches_any(image, &request.images))
                    })
                })
                .cloned()
                .collect(),
            message: "deploy completed".to_string(),
        },
        FinalDeployResult::Failed(message) => {
            failed_response(request.images.clone(), message.clone())
        }
    }
}

fn scoped_response(
    response: &DeployResponse,
    requested_patterns: &[String],
    restart_images: Option<&BTreeMap<String, BTreeSet<String>>>,
) -> DeployResponse {
    DeployResponse {
        status: response.status,
        requested_images: response
            .requested_images
            .iter()
            .filter(|image| image_matches_any(image, requested_patterns))
            .cloned()
            .collect(),
        matched_images: response
            .matched_images
            .iter()
            .filter(|image| image_matches_any(image, requested_patterns))
            .cloned()
            .collect(),
        pulled_images: response
            .pulled_images
            .iter()
            .filter(|image| image_matches_any(image, requested_patterns))
            .cloned()
            .collect(),
        restarted_units: response
            .restarted_units
            .iter()
            .filter(|unit| {
                restart_images
                    .and_then(|images| images.get(*unit))
                    .is_some_and(|images| {
                        images
                            .iter()
                            .any(|image| image_matches_any(image, requested_patterns))
                    })
            })
            .cloned()
            .collect(),
        message: response.message.clone(),
    }
}

fn failed_response(requested_images: Vec<String>, message: String) -> DeployResponse {
    DeployResponse {
        status: DeployStatus::Failed,
        requested_images,
        matched_images: Vec::new(),
        pulled_images: Vec::new(),
        restarted_units: Vec::new(),
        message,
    }
}

#[async_trait]
pub trait OperationExecutor: Clone + Send + Sync + 'static {
    async fn list_containers(&self) -> Result<Vec<AutoUpdateContainer>>;
    async fn pull(&self, image: &str) -> Result<String>;
    async fn restart(&self, units: &[String]) -> Result<()>;
}

#[derive(Debug, Clone)]
pub struct RealDeployExecutor<O> {
    ops: O,
}

impl<O> RealDeployExecutor<O> {
    pub fn new(ops: O) -> Self {
        Self { ops }
    }
}

#[async_trait]
impl<O> DeployExecutor for RealDeployExecutor<O>
where
    O: OperationExecutor,
{
    async fn pull_phase(&self, job: DeployJob) -> Result<PulledDeploy> {
        self.pull_phase_with_progress(job, DeployProgress::default())
            .await
    }

    async fn restart_phase(&self, pulled: PulledDeploy) -> Result<DeployExecution> {
        self.restart_phase_with_progress(pulled, DeployProgress::default())
            .await
    }

    async fn pull_phase_with_progress(
        &self,
        job: DeployJob,
        progress: DeployProgress,
    ) -> Result<PulledDeploy> {
        progress.emit(DeployEvent::Discovering);
        let containers = self.ops.list_containers().await?;
        let matching_images: Vec<String> = containers
            .iter()
            .filter(|container| image_matches_any(&container.image, &job.images))
            .map(|container| container.image.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        progress.emit(DeployEvent::Matched {
            images: matching_images.clone(),
        });

        let mut outcomes = BTreeMap::new();
        let total = matching_images.len();
        for (index, image) in matching_images.iter().enumerate() {
            let current = index + 1;
            progress.emit(DeployEvent::Pulling {
                image: image.clone(),
                current,
                total,
            });
            let pulled_image_id = self.ops.pull(image).await?;
            let outcome = pull_outcome_for_running_containers(&containers, image, &pulled_image_id);
            progress.emit(DeployEvent::PullCompleted {
                image: image.clone(),
                outcome,
                current,
                total,
            });
            outcomes.insert(image.clone(), outcome);
        }

        let plan = build_restart_plan(&containers, &job.images, &outcomes);
        Ok(PulledDeploy {
            requested_images: job.images,
            matched_images: plan.matched_images,
            pulled_images: plan.pulled_images,
            restart_units: plan.restart_units,
            restart_images: plan.restart_images,
        })
    }

    async fn restart_phase_with_progress(
        &self,
        pulled: PulledDeploy,
        progress: DeployProgress,
    ) -> Result<DeployExecution> {
        progress.emit_restart(false, &pulled.restart_units, &pulled.restart_images);
        self.ops.restart(&pulled.restart_units).await?;
        progress.emit_restart(true, &pulled.restart_units, &pulled.restart_images);
        Ok(DeployExecution {
            requested_images: pulled.requested_images,
            matched_images: pulled.matched_images,
            pulled_images: pulled.pulled_images,
            restarted_units: pulled.restart_units,
            restart_images: pulled.restart_images,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct ShellOperations {
    runner: crate::process::CommandRunner,
}

impl ShellOperations {
    pub fn new() -> Self {
        Self {
            runner: crate::process::CommandRunner,
        }
    }
}

#[async_trait]
impl OperationExecutor for ShellOperations {
    async fn list_containers(&self) -> Result<Vec<AutoUpdateContainer>> {
        crate::podman::list_auto_update_containers(&self.runner).await
    }

    async fn pull(&self, image: &str) -> Result<String> {
        crate::podman::pull_image_real(&self.runner, image).await
    }

    async fn restart(&self, units: &[String]) -> Result<()> {
        crate::systemd::restart_units_real(&self.runner, units).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_events_are_scoped_to_each_subscriber() {
        let (api_tx, mut api_rx) = mpsc::unbounded_channel();
        let (worker_tx, mut worker_rx) = mpsc::unbounded_channel();
        let progress = DeployProgress::new(vec![
            (vec!["ghcr.io/example/api:*".to_string()], api_tx),
            (vec!["ghcr.io/example/worker:*".to_string()], worker_tx),
        ]);
        let images = vec![
            "ghcr.io/example/api:main".to_string(),
            "ghcr.io/example/worker:main".to_string(),
        ];

        progress.emit(DeployEvent::Matched {
            images: images.clone(),
        });
        assert!(matches!(
            api_rx.try_recv().unwrap(),
            DeployEvent::Matched { images }
                if images == vec!["ghcr.io/example/api:main"]
        ));
        assert!(matches!(
            worker_rx.try_recv().unwrap(),
            DeployEvent::Matched { images }
                if images == vec!["ghcr.io/example/worker:main"]
        ));

        progress.emit(DeployEvent::Pulling {
            image: "ghcr.io/example/worker:main".to_string(),
            current: 2,
            total: 2,
        });
        assert!(api_rx.try_recv().is_err());
        assert!(matches!(
            worker_rx.try_recv().unwrap(),
            DeployEvent::Pulling {
                image,
                current: 1,
                total: 1,
            } if image == "ghcr.io/example/worker:main"
        ));

        let restart_images = BTreeMap::from([
            (
                "container-api.service".to_string(),
                BTreeSet::from(["ghcr.io/example/api:main".to_string()]),
            ),
            (
                "container-worker.service".to_string(),
                BTreeSet::from(["ghcr.io/example/worker:main".to_string()]),
            ),
        ]);
        let units = restart_images.keys().cloned().collect::<Vec<_>>();
        progress.emit_restart(false, &units, &restart_images);

        assert!(matches!(
            api_rx.try_recv().unwrap(),
            DeployEvent::Restarting { units }
                if units == vec!["container-api.service"]
        ));
        assert!(matches!(
            worker_rx.try_recv().unwrap(),
            DeployEvent::Restarting { units }
                if units == vec!["container-worker.service"]
        ));
    }
}
