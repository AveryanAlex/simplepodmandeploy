use reploy::{
    podman::{AutoUpdateContainer, PullOutcome, containers_from_inspect_json, pull_image},
    process::{FakeCommandRunner, RunOutput},
};

#[test]
fn parses_auto_update_containers_with_systemd_units() {
    let json = r#"
    [
      {
        "Id": "abc123",
        "Name": "api",
        "ImageName": "ghcr.io/averyanalex/api:main",
        "Config": {
          "Labels": {
            "io.containers.autoupdate": "registry",
            "PODMAN_SYSTEMD_UNIT": "container-api.service"
          },
          "Env": ["PODMAN_SYSTEMD_UNIT=wrong.service", "OTHER=value"]
        }
      },
      {
        "Id": "def456",
        "Name": "worker",
        "ImageName": "ghcr.io/averyanalex/worker:main",
        "Config": {
          "Labels": {
            "io.containers.autoupdate": "local",
            "PODMAN_SYSTEMD_UNIT": "container-worker.service"
          },
          "Env": ["PODMAN_SYSTEMD_UNIT=container-worker.service"]
        }
      },
      {
        "Id": "ghi789",
        "Name": "missing-unit",
        "ImageName": "ghcr.io/averyanalex/missing:main",
        "Config": {
          "Labels": { "io.containers.autoupdate": "registry" },
          "Env": ["PODMAN_SYSTEMD_UNIT=container-missing.service"]
        }
      }
    ]
    "#;

    let containers = containers_from_inspect_json(json).unwrap();

    assert_eq!(
        containers,
        vec![AutoUpdateContainer {
            id: "abc123".to_string(),
            name: "api".to_string(),
            image: "ghcr.io/averyanalex/api:main".to_string(),
            systemd_unit: "container-api.service".to_string(),
        }]
    );
}

#[tokio::test]
async fn pull_image_reports_updated_when_output_says_newer_image() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success(
        "Trying to pull ghcr.io/averyanalex/api:main...\nWriting manifest to image destination\n",
        "",
    )]);

    let outcome = pull_image(&runner, "ghcr.io/averyanalex/api:main")
        .await
        .unwrap();

    assert_eq!(outcome, PullOutcome::Updated);
    assert_eq!(
        runner.commands(),
        vec![vec!["podman", "pull", "ghcr.io/averyanalex/api:main"]]
    );
}

#[tokio::test]
async fn pull_image_reports_unchanged_when_image_is_current() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success(
        "Trying to pull docker.io/library/nginx:latest...\nImage is up to date\n",
        "",
    )]);

    let outcome = pull_image(&runner, "docker.io/library/nginx:latest")
        .await
        .unwrap();

    assert_eq!(outcome, PullOutcome::Unchanged);
}
