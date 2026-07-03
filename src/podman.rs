use anyhow::Result;
use serde::Deserialize;

use crate::process::{CommandRunner, FakeCommandRunner};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoUpdateContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub systemd_unit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullOutcome {
    Updated,
    Unchanged,
}

#[derive(Debug, Deserialize)]
struct InspectContainer {
    #[serde(rename = "Id")]
    id: String,
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "ImageName")]
    image_name: String,
    #[serde(rename = "Config")]
    config: InspectConfig,
}

#[derive(Debug, Deserialize)]
struct InspectConfig {
    #[serde(rename = "Labels", default)]
    labels: std::collections::BTreeMap<String, String>,
    #[serde(rename = "Env", default)]
    env: Vec<String>,
}

pub fn containers_from_inspect_json(json: &str) -> Result<Vec<AutoUpdateContainer>> {
    let inspected: Vec<InspectContainer> = serde_json::from_str(json)?;
    Ok(inspected
        .into_iter()
        .filter_map(to_auto_update_container)
        .collect())
}

fn to_auto_update_container(container: InspectContainer) -> Option<AutoUpdateContainer> {
    if container.config.labels.get("io.containers.autoupdate")? != "registry" {
        return None;
    }

    let systemd_unit = container
        .config
        .env
        .iter()
        .find_map(|entry| entry.strip_prefix("PODMAN_SYSTEMD_UNIT="))?
        .to_string();

    Some(AutoUpdateContainer {
        id: container.id,
        name: container.name,
        image: container.image_name,
        systemd_unit,
    })
}

pub async fn list_auto_update_containers(
    runner: &CommandRunner,
) -> Result<Vec<AutoUpdateContainer>> {
    let ps = runner
        .run("podman", ["ps", "--format", "{{.ID}}"])
        .await?
        .ensure_success("podman ps")?;

    let ids: Vec<&str> = ps
        .stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut args = vec!["inspect".to_string()];
    args.extend(ids.into_iter().map(ToString::to_string));
    let inspect = runner
        .run("podman", args)
        .await?
        .ensure_success("podman inspect")?;

    containers_from_inspect_json(&inspect.stdout)
}

pub async fn pull_image(runner: &FakeCommandRunner, image: &str) -> Result<PullOutcome> {
    classify_pull_output(
        &runner
            .run("podman", ["pull", image])
            .await?
            .ensure_success("podman pull")?
            .stdout,
    )
}

pub async fn pull_image_real(runner: &CommandRunner, image: &str) -> Result<PullOutcome> {
    classify_pull_output(
        &runner
            .run("podman", ["pull", image])
            .await?
            .ensure_success("podman pull")?
            .stdout,
    )
}

fn classify_pull_output(stdout: &str) -> Result<PullOutcome> {
    let lower = stdout.to_ascii_lowercase();
    if lower.contains("image is up to date") || lower.contains("skipped: image is already present")
    {
        Ok(PullOutcome::Unchanged)
    } else {
        Ok(PullOutcome::Updated)
    }
}
