use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};

use crate::process::{CommandRunner, FakeCommandRunner, RunOutput};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoUpdateContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub systemd_unit: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

    let systemd_unit = container.config.labels.get("PODMAN_SYSTEMD_UNIT")?.clone();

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
    let before = inspected_image_id(
        runner
            .run("podman", ["image", "inspect", "--format", "{{.Id}}", image])
            .await?,
    )?;
    let after = runner.run("podman", ["pull", "--quiet", image]).await?;

    classify_pull_ids(before, after)
}

pub async fn pull_image_real(runner: &CommandRunner, image: &str) -> Result<PullOutcome> {
    let before = inspected_image_id(
        runner
            .run("podman", ["image", "inspect", "--format", "{{.Id}}", image])
            .await?,
    )?;
    let after = runner.run("podman", ["pull", "--quiet", image]).await?;

    classify_pull_ids(before, after)
}

fn classify_pull_ids(before: Option<String>, after: RunOutput) -> Result<PullOutcome> {
    let after = after.ensure_success("podman pull")?;
    let after = parse_image_id(&after.stdout, "podman pull")?;

    Ok(match before {
        Some(before) if before == after => PullOutcome::Unchanged,
        _ => PullOutcome::Updated,
    })
}

fn inspected_image_id(output: RunOutput) -> Result<Option<String>> {
    if output.status != 0 {
        if output
            .stderr
            .to_ascii_lowercase()
            .contains("image not known")
        {
            return Ok(None);
        }

        return Err(anyhow!(
            "podman image inspect exited with status {}: {}",
            output.status,
            output.stderr.trim()
        ));
    }

    parse_image_id(&output.stdout, "podman image inspect").map(Some)
}

fn parse_image_id(stdout: &str, command: &str) -> Result<String> {
    let mut lines = stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let id = lines
        .next()
        .ok_or_else(|| anyhow!("{command} returned an empty image ID"))?;
    if lines.next().is_some() {
        return Err(anyhow!("{command} returned multiple image IDs"));
    }

    Ok(id.strip_prefix("sha256:").unwrap_or(id).to_string())
}
