use reploy::{
    podman::{AutoUpdateContainer, containers_from_inspect_json, pull_image},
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
        "Image": "sha256:api-image-id",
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
        "Image": "sha256:worker-image-id",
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
        "Image": "sha256:missing-image-id",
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
            image_id: "sha256:api-image-id".to_string(),
            systemd_unit: "container-api.service".to_string(),
        }]
    );
}

#[tokio::test]
async fn pull_image_returns_normalized_image_id() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success("sha256:f225cd34b293\n", "")]);

    let image_id = pull_image(&runner, "ghcr.io/averyanalex/api:main")
        .await
        .unwrap();

    assert_eq!(image_id, "f225cd34b293");
    assert_eq!(
        runner.commands(),
        vec![vec![
            "podman",
            "pull",
            "--quiet",
            "--",
            "ghcr.io/averyanalex/api:main",
        ]]
    );
}

#[tokio::test]
async fn pull_image_propagates_pull_failure() {
    let runner = FakeCommandRunner::new(vec![RunOutput {
        status: 125,
        stdout: String::new(),
        stderr: "Error: registry unavailable\n".to_string(),
    }]);

    let error = pull_image(&runner, "ghcr.io/averyanalex/api:main")
        .await
        .unwrap_err();

    assert!(error.to_string().contains("registry unavailable"));
}
