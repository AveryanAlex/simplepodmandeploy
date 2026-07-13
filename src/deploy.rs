use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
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
    let restart_units: Vec<String> = matching
        .into_iter()
        .filter(|container| updated_images.contains(&container.image))
        .map(|container| container.systemd_unit.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    DeployPlan {
        matched_images,
        pulled_images,
        restart_units,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PulledDeploy {
    pub requested_images: Vec<String>,
    pub matched_images: Vec<String>,
    pub pulled_images: Vec<String>,
    pub restart_units: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DeployProgress {
    subscribers: Arc<Vec<mpsc::UnboundedSender<DeployEvent>>>,
}

impl DeployProgress {
    fn new(subscribers: Vec<mpsc::UnboundedSender<DeployEvent>>) -> Self {
        Self {
            subscribers: Arc::new(subscribers),
        }
    }

    pub fn emit(&self, event: DeployEvent) {
        for subscriber in self.subscribers.iter() {
            let _ = subscriber.send(event.clone());
        }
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
                        .filter_map(|item| item.events.clone())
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
                    let response = response_for_result(merged_images, final_result);
                    for item in all_queued {
                        if let Some(events) = item.events {
                            let terminal = match &response {
                                Ok(response) if response.status == DeployStatus::Completed => {
                                    DeployEvent::Completed {
                                        response: response.clone(),
                                    }
                                }
                                Ok(response) => DeployEvent::Failed {
                                    response: response.clone(),
                                },
                                Err(message) => DeployEvent::Failed {
                                    response: failed_response(
                                        item.request.images.clone(),
                                        message.clone(),
                                    ),
                                },
                            };
                            let _ = events.send(terminal);
                        }
                        if let Some(waiter) = item.waiter {
                            let _ = waiter.send(response.clone());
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

fn response_for_result(
    requested_images: Vec<String>,
    result: Result<DeployExecution>,
) -> Result<DeployResponse, String> {
    match result {
        Ok(execution) => Ok(DeployResponse {
            status: DeployStatus::Completed,
            requested_images: execution.requested_images,
            matched_images: execution.matched_images,
            pulled_images: execution.pulled_images,
            restarted_units: execution.restarted_units,
            message: "deploy completed".to_string(),
        }),
        Err(err) => Ok(failed_response(
            requested_images,
            format!("deploy failed: {err}"),
        )),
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
        })
    }

    async fn restart_phase_with_progress(
        &self,
        pulled: PulledDeploy,
        progress: DeployProgress,
    ) -> Result<DeployExecution> {
        progress.emit(DeployEvent::Restarting {
            units: pulled.restart_units.clone(),
        });
        self.ops.restart(&pulled.restart_units).await?;
        progress.emit(DeployEvent::RestartCompleted {
            units: pulled.restart_units.clone(),
        });
        Ok(DeployExecution {
            requested_images: pulled.requested_images,
            matched_images: pulled.matched_images,
            pulled_images: pulled.pulled_images,
            restarted_units: pulled.restart_units,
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
