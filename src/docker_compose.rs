use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use clap::ValueEnum;
use serde::Deserialize;

use crate::{
    deploy::OperationExecutor,
    podman::{AutoUpdateContainer, PullOutcome},
    process::{CommandRunner, FakeCommandRunner, RunOutput},
};

pub const AUTO_UPDATE_LABEL: &str = "io.reploy.autoupdate";
pub const AUTO_UPDATE_REGISTRY: &str = "registry";
pub const AUTO_UPDATE_OFF: &str = "off";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DockerComposePolicy {
    /// Update only services labeled io.reploy.autoupdate=registry.
    #[default]
    OptIn,
    /// Update every Compose service except those labeled io.reploy.autoupdate=off.
    OptOut,
}

const COMPOSE_PROJECT_LABEL: &str = "com.docker.compose.project";
const COMPOSE_SERVICE_LABEL: &str = "com.docker.compose.service";
const COMPOSE_WORKING_DIR_LABEL: &str = "com.docker.compose.project.working_dir";
const COMPOSE_CONFIG_FILES_LABEL: &str = "com.docker.compose.project.config_files";
const COMPOSE_ENVIRONMENT_FILE_LABEL: &str = "com.docker.compose.project.environment_file";
const COMPOSE_ONEOFF_LABEL: &str = "com.docker.compose.oneoff";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ComposeProject {
    pub name: String,
    pub working_dir: String,
    pub config_files: Vec<String>,
    pub environment_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub image_id: String,
    pub project: ComposeProject,
    pub service: String,
}

impl ComposeContainer {
    /// A stable, human-readable key used by the existing deploy executor's restart-target field.
    pub fn restart_target(&self) -> String {
        format!(
            "compose:{}:{}/{}",
            self.project.working_dir, self.project.name, self.service
        )
    }
}

#[derive(Debug, Deserialize)]
struct InspectContainer {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Image")]
    image_id: String,
    #[serde(rename = "Config")]
    config: InspectConfig,
}

#[derive(Debug, Deserialize)]
struct InspectConfig {
    #[serde(rename = "Image")]
    image: String,
    #[serde(rename = "Labels", default)]
    labels: Option<BTreeMap<String, String>>,
}

pub fn containers_from_inspect_json(
    json: &str,
    policy: DockerComposePolicy,
) -> Result<Vec<ComposeContainer>> {
    let inspected: Vec<InspectContainer> = serde_json::from_str(json)?;
    let containers: Vec<ComposeContainer> = inspected
        .into_iter()
        .filter_map(|container| match to_compose_container(container, policy) {
            Ok(Some(container)) => Some(Ok(container)),
            Ok(None) => None,
            Err(err) => Some(Err(err)),
        })
        .collect::<Result<_>>()?;

    // A scaled service has multiple running containers, but Compose must receive the service
    // exactly once. The canonical project metadata distinguishes same-named projects elsewhere.
    Ok(containers
        .into_iter()
        .map(|container| {
            (
                (container.project.clone(), container.service.clone()),
                container,
            )
        })
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect())
}

fn to_compose_container(
    container: InspectContainer,
    policy: DockerComposePolicy,
) -> Result<Option<ComposeContainer>> {
    let labels = container.config.labels.unwrap_or_default();
    let eligible = match policy {
        DockerComposePolicy::OptIn => {
            labels.get(AUTO_UPDATE_LABEL).map(String::as_str) == Some(AUTO_UPDATE_REGISTRY)
        }
        DockerComposePolicy::OptOut => {
            labels.get(AUTO_UPDATE_LABEL).map(String::as_str) != Some(AUTO_UPDATE_OFF)
        }
    };
    if !eligible {
        return Ok(None);
    }
    if labels
        .get(COMPOSE_ONEOFF_LABEL)
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        return Ok(None);
    }

    let project_name = required_label(&labels, COMPOSE_PROJECT_LABEL, &container.id)?;
    let service = required_label(&labels, COMPOSE_SERVICE_LABEL, &container.id)?;
    let working_dir = required_label(&labels, COMPOSE_WORKING_DIR_LABEL, &container.id)?;
    let config_files = split_paths(required_label(
        &labels,
        COMPOSE_CONFIG_FILES_LABEL,
        &container.id,
    )?);
    if config_files.is_empty() {
        return Err(anyhow!(
            "Docker container {} has an empty {COMPOSE_CONFIG_FILES_LABEL} label",
            container.id
        ));
    }

    let environment_files = labels
        .get(COMPOSE_ENVIRONMENT_FILE_LABEL)
        .map(|value| split_paths(value))
        .unwrap_or_default();

    Ok(Some(ComposeContainer {
        id: container.id,
        name: container.name.trim_start_matches('/').to_string(),
        image: container.config.image,
        image_id: container.image_id,
        project: ComposeProject {
            name: project_name.to_string(),
            working_dir: working_dir.to_string(),
            config_files,
            environment_files,
        },
        service: service.to_string(),
    }))
}

fn required_label<'a>(
    labels: &'a BTreeMap<String, String>,
    label: &str,
    container_id: &str,
) -> Result<&'a str> {
    labels
        .get(label)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow!("Docker container {container_id} is missing Compose label {label}"))
}

fn split_paths(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(ToString::to_string)
        .collect()
}

#[async_trait]
pub trait DockerCommandRunner: Clone + Send + Sync + 'static {
    async fn run_command(&self, program: &str, args: Vec<String>) -> Result<RunOutput>;
}

#[async_trait]
impl DockerCommandRunner for CommandRunner {
    async fn run_command(&self, program: &str, args: Vec<String>) -> Result<RunOutput> {
        self.run(program, args).await
    }
}

#[async_trait]
impl DockerCommandRunner for FakeCommandRunner {
    async fn run_command(&self, program: &str, args: Vec<String>) -> Result<RunOutput> {
        self.run(program, args).await
    }
}

pub async fn list_auto_update_containers<R>(
    runner: &R,
    policy: DockerComposePolicy,
) -> Result<Vec<ComposeContainer>>
where
    R: DockerCommandRunner,
{
    let mut ps_args = vec!["ps".to_string()];
    if policy == DockerComposePolicy::OptIn {
        ps_args.extend([
            "--filter".to_string(),
            format!("label={AUTO_UPDATE_LABEL}={AUTO_UPDATE_REGISTRY}"),
        ]);
    }
    ps_args.extend([
        "--filter".to_string(),
        format!("label={COMPOSE_PROJECT_LABEL}"),
        "--format".to_string(),
        "{{.ID}}".to_string(),
    ]);

    let ps = runner
        .run_command("docker", ps_args)
        .await?
        .ensure_success("docker ps")?;

    let ids: Vec<String> = ps
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToString::to_string)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut args = vec!["inspect".to_string()];
    args.extend(ids);
    let inspect = runner
        .run_command("docker", args)
        .await?
        .ensure_success("docker inspect")?;

    containers_from_inspect_json(&inspect.stdout, policy)
}

pub async fn pull_image<R>(runner: &R, image: &str) -> Result<PullOutcome>
where
    R: DockerCommandRunner,
{
    let (before, after) = pull_and_inspect_image(runner, image).await?;

    Ok(if before.as_deref() == Some(after.as_str()) {
        PullOutcome::Unchanged
    } else {
        PullOutcome::Updated
    })
}

async fn pull_and_inspect_image<R>(runner: &R, image: &str) -> Result<(Option<String>, String)>
where
    R: DockerCommandRunner,
{
    let before = inspect_image_id(runner, image, true).await?;

    runner
        .run_command("docker", vec!["pull".to_string(), image.to_string()])
        .await?
        .ensure_success("docker pull")?;

    let after = inspect_image_id(runner, image, false)
        .await?
        .expect("required Docker image inspection returned no image ID");
    Ok((before, after))
}

async fn inspect_image_id<R>(runner: &R, image: &str, allow_missing: bool) -> Result<Option<String>>
where
    R: DockerCommandRunner,
{
    let output = runner
        .run_command(
            "docker",
            vec![
                "image".to_string(),
                "inspect".to_string(),
                "--format".to_string(),
                "{{.Id}}".to_string(),
                image.to_string(),
            ],
        )
        .await?;

    if output.status != 0 {
        if allow_missing && output.stderr.to_ascii_lowercase().contains("no such image") {
            return Ok(None);
        }
        return Err(anyhow!(
            "docker image inspect exited with status {}: {}",
            output.status,
            output.stderr.trim()
        ));
    }

    let id = output.stdout.trim();
    if id.is_empty() {
        return Err(anyhow!("docker image inspect returned an empty image ID"));
    }
    Ok(Some(id.to_string()))
}

pub async fn recreate_services<R>(
    runner: &R,
    project: &ComposeProject,
    services: &BTreeSet<String>,
) -> Result<()>
where
    R: DockerCommandRunner,
{
    if services.is_empty() {
        return Ok(());
    }

    let mut args = vec![
        "compose".to_string(),
        "--project-name".to_string(),
        project.name.clone(),
        "--project-directory".to_string(),
        project.working_dir.clone(),
    ];
    for environment_file in &project.environment_files {
        args.push("--env-file".to_string());
        args.push(environment_file.clone());
    }
    for config_file in &project.config_files {
        args.push("-f".to_string());
        args.push(config_file.clone());
    }
    args.extend([
        "up".to_string(),
        "-d".to_string(),
        "--wait".to_string(),
        "--no-build".to_string(),
        "--pull".to_string(),
        "never".to_string(),
        "--force-recreate".to_string(),
    ]);
    args.extend(services.iter().cloned());

    runner
        .run_command("docker", args)
        .await?
        .ensure_success("docker compose up")?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct DockerComposeOperations<R = CommandRunner> {
    runner: R,
    policy: DockerComposePolicy,
    targets: Arc<Mutex<BTreeMap<String, ComposeContainer>>>,
    running_image_ids: Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>,
}

impl DockerComposeOperations<CommandRunner> {
    pub fn new() -> Self {
        Self::with_policy(DockerComposePolicy::OptIn)
    }

    pub fn with_policy(policy: DockerComposePolicy) -> Self {
        Self::with_runner_and_policy(CommandRunner, policy)
    }
}

impl Default for DockerComposeOperations<CommandRunner> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R> DockerComposeOperations<R> {
    pub fn with_runner(runner: R) -> Self {
        Self::with_runner_and_policy(runner, DockerComposePolicy::OptIn)
    }

    pub fn with_runner_and_policy(runner: R, policy: DockerComposePolicy) -> Self {
        Self {
            runner,
            policy,
            targets: Arc::new(Mutex::new(BTreeMap::new())),
            running_image_ids: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }
}

#[async_trait]
impl<R> OperationExecutor for DockerComposeOperations<R>
where
    R: DockerCommandRunner,
{
    async fn list_containers(&self) -> Result<Vec<AutoUpdateContainer>> {
        let containers = list_auto_update_containers(&self.runner, self.policy).await?;
        let mut running_image_ids: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for container in &containers {
            running_image_ids
                .entry(container.image.clone())
                .or_default()
                .insert(container.image_id.clone());
        }
        let targets = containers
            .iter()
            .map(|container| (container.restart_target(), container.clone()))
            .collect();
        *self.targets.lock().unwrap() = targets;
        *self.running_image_ids.lock().unwrap() = running_image_ids;

        Ok(containers
            .into_iter()
            .map(|container| {
                let restart_target = container.restart_target();
                AutoUpdateContainer {
                    id: container.id,
                    name: container.name,
                    image: container.image,
                    systemd_unit: restart_target,
                }
            })
            .collect())
    }

    async fn pull(&self, image: &str) -> Result<PullOutcome> {
        let running_ids = self
            .running_image_ids
            .lock()
            .unwrap()
            .get(image)
            .cloned()
            .with_context(|| format!("running image IDs for {image:?} were not discovered"))?;
        let (_before, after) = pull_and_inspect_image(&self.runner, image).await?;

        Ok(if running_ids.len() == 1 && running_ids.contains(&after) {
            PullOutcome::Unchanged
        } else {
            PullOutcome::Updated
        })
    }

    async fn restart(&self, targets: &[String]) -> Result<()> {
        let grouped = {
            let known_targets = self.targets.lock().unwrap();
            let mut grouped: BTreeMap<ComposeProject, BTreeSet<String>> = BTreeMap::new();
            for target in targets {
                let container = known_targets.get(target).with_context(|| {
                    format!("Compose restart target {target:?} was not found in the last discovery")
                })?;
                grouped
                    .entry(container.project.clone())
                    .or_default()
                    .insert(container.service.clone());
            }
            grouped
        };

        for (project, services) in grouped {
            recreate_services(&self.runner, &project, &services).await?;
        }
        Ok(())
    }
}
