use std::collections::BTreeSet;

use reploy::{
    deploy::OperationExecutor,
    docker_compose::{
        ComposeContainer, ComposeProject, DockerComposeOperations, DockerComposePolicy,
        containers_from_inspect_json, list_auto_update_containers, pull_image, recreate_services,
    },
    podman::PullOutcome,
    process::{FakeCommandRunner, RunOutput},
};

const INSPECT_JSON: &str = r#"
[
  {
    "Id": "api-id",
    "Name": "/demo-api-1",
    "Image": "sha256:old-api",
    "Config": {
      "Image": "ghcr.io/example/api:main",
      "Labels": {
        "io.reploy.autoupdate": "registry",
        "com.docker.compose.project": "demo",
        "com.docker.compose.service": "api",
        "com.docker.compose.project.working_dir": "/srv/demo",
        "com.docker.compose.project.config_files": "/srv/demo/compose.yaml,/srv/demo/compose.prod.yaml",
        "com.docker.compose.project.environment_file": "/srv/demo/.env"
      }
    }
  },
  {
    "Id": "worker-id",
    "Name": "/demo-worker-1",
    "Image": "sha256:old-worker",
    "Config": {
      "Image": "ghcr.io/example/worker:main",
      "Labels": {
        "io.reploy.autoupdate": "disabled",
        "com.docker.compose.project": "demo",
        "com.docker.compose.service": "worker",
        "com.docker.compose.project.working_dir": "/srv/demo",
        "com.docker.compose.project.config_files": "/srv/demo/compose.yaml,/srv/demo/compose.prod.yaml",
        "com.docker.compose.project.environment_file": "/srv/demo/.env"
      }
    }
  },
  {
    "Id": "task-id",
    "Name": "/demo-task-run-deadbeef",
    "Image": "sha256:task",
    "Config": {
      "Image": "ghcr.io/example/task:main",
      "Labels": {
        "io.reploy.autoupdate": "registry",
        "com.docker.compose.project": "demo",
        "com.docker.compose.service": "task",
        "com.docker.compose.project.working_dir": "/srv/demo",
        "com.docker.compose.project.config_files": "/srv/demo/compose.yaml",
        "com.docker.compose.oneoff": "True"
      }
    }
  }
]
"#;

fn expected_api_container() -> ComposeContainer {
    ComposeContainer {
        id: "api-id".to_string(),
        name: "demo-api-1".to_string(),
        image: "ghcr.io/example/api:main".to_string(),
        image_id: "sha256:old-api".to_string(),
        project: ComposeProject {
            name: "demo".to_string(),
            working_dir: "/srv/demo".to_string(),
            config_files: vec![
                "/srv/demo/compose.yaml".to_string(),
                "/srv/demo/compose.prod.yaml".to_string(),
            ],
            environment_files: vec!["/srv/demo/.env".to_string()],
        },
        service: "api".to_string(),
    }
}

#[test]
fn parses_opted_in_compose_services_and_ignores_one_off_containers() {
    assert_eq!(
        containers_from_inspect_json(INSPECT_JSON, DockerComposePolicy::OptIn).unwrap(),
        vec![expected_api_container()]
    );
}

#[test]
fn opt_out_includes_unlabeled_services_and_excludes_only_exact_off() {
    let unlabeled = INSPECT_JSON.replace("        \"io.reploy.autoupdate\": \"disabled\",\n", "");
    let containers = containers_from_inspect_json(&unlabeled, DockerComposePolicy::OptOut).unwrap();

    assert_eq!(containers.len(), 2);
    assert_eq!(containers[0].service, "api");
    assert_eq!(containers[1].service, "worker");

    let explicitly_off = unlabeled.replacen(
        "        \"com.docker.compose.project\": \"demo\",\n        \"com.docker.compose.service\": \"worker\"",
        "        \"io.reploy.autoupdate\": \"off\",\n        \"com.docker.compose.project\": \"demo\",\n        \"com.docker.compose.service\": \"worker\"",
        1,
    );
    let containers =
        containers_from_inspect_json(&explicitly_off, DockerComposePolicy::OptOut).unwrap();

    assert_eq!(containers, vec![expected_api_container()]);
}

#[test]
fn scaled_service_replicas_are_deduplicated_by_project_and_service() {
    let replica = r#",{
      "Id": "api-replica-id",
      "Name": "/demo-api-2",
      "Image": "sha256:old-api",
      "Config": {
        "Image": "ghcr.io/example/api:main",
        "Labels": {
          "io.reploy.autoupdate": "registry",
          "com.docker.compose.project": "demo",
          "com.docker.compose.service": "api",
          "com.docker.compose.project.working_dir": "/srv/demo",
          "com.docker.compose.project.config_files": "/srv/demo/compose.yaml,/srv/demo/compose.prod.yaml",
          "com.docker.compose.project.environment_file": "/srv/demo/.env"
        }
      }
    }]"#;
    let json = INSPECT_JSON
        .trim_end()
        .strip_suffix(']')
        .unwrap()
        .to_string()
        + replica;

    let containers = containers_from_inspect_json(&json, DockerComposePolicy::OptIn).unwrap();

    assert_eq!(containers.len(), 1);
    assert_eq!(containers[0].project.name, "demo");
    assert_eq!(containers[0].service, "api");
}

#[test]
fn opted_in_container_requires_canonical_compose_metadata() {
    let json = r#"[{
      "Id": "broken-id",
      "Name": "/broken",
      "Image": "sha256:broken",
      "Config": {
        "Image": "example/broken:latest",
        "Labels": {"io.reploy.autoupdate": "registry"}
      }
    }]"#;

    let error = containers_from_inspect_json(json, DockerComposePolicy::OptIn)
        .unwrap_err()
        .to_string();

    assert!(error.contains("com.docker.compose.project"));
    assert!(error.contains("broken-id"));
}

#[tokio::test]
async fn discovers_running_opted_in_compose_containers_with_ps_and_inspect() {
    let runner = FakeCommandRunner::new(vec![
        RunOutput::success("api-id\n", ""),
        RunOutput::success(INSPECT_JSON, ""),
    ]);

    let containers = list_auto_update_containers(&runner, DockerComposePolicy::OptIn)
        .await
        .unwrap();

    assert_eq!(containers, vec![expected_api_container()]);
    assert_eq!(
        runner.commands(),
        vec![
            vec![
                "docker",
                "ps",
                "--filter",
                "label=io.reploy.autoupdate=registry",
                "--filter",
                "label=com.docker.compose.project",
                "--format",
                "{{.ID}}",
            ],
            vec!["docker", "inspect", "--", "api-id"],
        ]
    );
}

#[tokio::test]
async fn opt_out_discovery_does_not_filter_on_the_reploy_label() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success("", "")]);

    let containers = list_auto_update_containers(&runner, DockerComposePolicy::OptOut)
        .await
        .unwrap();

    assert!(containers.is_empty());
    assert_eq!(
        runner.commands(),
        vec![vec![
            "docker",
            "ps",
            "--filter",
            "label=com.docker.compose.project",
            "--format",
            "{{.ID}}",
        ]]
    );
}

#[tokio::test]
async fn pull_compares_image_ids_instead_of_parsing_docker_pull_text() {
    let runner = FakeCommandRunner::new(vec![
        RunOutput::success("sha256:old\n", ""),
        RunOutput::success("unstructured progress output\n", ""),
        RunOutput::success("sha256:new\n", ""),
    ]);

    let outcome = pull_image(&runner, "ghcr.io/example/api:main")
        .await
        .unwrap();

    assert_eq!(outcome, PullOutcome::Updated);
    assert_eq!(
        runner.commands(),
        vec![
            vec![
                "docker",
                "image",
                "inspect",
                "--format",
                "{{.Id}}",
                "--",
                "ghcr.io/example/api:main",
            ],
            vec!["docker", "pull", "--", "ghcr.io/example/api:main"],
            vec![
                "docker",
                "image",
                "inspect",
                "--format",
                "{{.Id}}",
                "--",
                "ghcr.io/example/api:main",
            ],
        ]
    );
}

#[tokio::test]
async fn operations_return_the_pulled_image_id() {
    let runner = FakeCommandRunner::new(vec![
        RunOutput::success("api-id\n", ""),
        RunOutput::success(INSPECT_JSON, ""),
        RunOutput::success("sha256:new\n", ""),
        RunOutput::success("image is already current\n", ""),
        RunOutput::success("sha256:new\n", ""),
    ]);
    let operations = DockerComposeOperations::with_runner(runner);
    operations.list_containers().await.unwrap();

    let image_id = operations.pull("ghcr.io/example/api:main").await.unwrap();

    assert_eq!(image_id, "sha256:new");
}

#[tokio::test]
async fn compose_up_waits_and_keeps_dependency_handling_enabled() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success("", "")]);
    let services = BTreeSet::from(["api".to_string(), "worker".to_string()]);

    recreate_services(&runner, &expected_api_container().project, &services)
        .await
        .unwrap();

    let commands = runner.commands();
    assert_eq!(commands.len(), 1);
    assert_eq!(
        commands[0],
        vec![
            "docker",
            "compose",
            "--project-name",
            "demo",
            "--project-directory",
            "/srv/demo",
            "--env-file",
            "/srv/demo/.env",
            "-f",
            "/srv/demo/compose.yaml",
            "-f",
            "/srv/demo/compose.prod.yaml",
            "up",
            "-d",
            "--wait",
            "--no-build",
            "--pull",
            "never",
            "--force-recreate",
            "--",
            "api",
            "worker",
        ]
    );
    assert!(!commands[0].iter().any(|arg| arg == "--no-deps"));
}

#[tokio::test]
async fn compose_up_separates_option_like_service_names() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success("", "")]);
    let services = BTreeSet::from(["--dry-run".to_string()]);

    recreate_services(&runner, &expected_api_container().project, &services)
        .await
        .unwrap();

    assert!(runner.commands()[0].ends_with(&["--".to_string(), "--dry-run".to_string()]));
}

#[tokio::test]
async fn operations_group_updated_services_into_one_compose_project_command() {
    let two_services_json = INSPECT_JSON.replace(
        "\"io.reploy.autoupdate\": \"disabled\"",
        "\"io.reploy.autoupdate\": \"registry\"",
    );
    let runner = FakeCommandRunner::new(vec![
        RunOutput::success("api-id\nworker-id\n", ""),
        RunOutput::success(two_services_json, ""),
        RunOutput::success("", ""),
    ]);
    let operations = DockerComposeOperations::with_runner(runner.clone());

    let containers = operations.list_containers().await.unwrap();
    let targets: Vec<String> = containers
        .iter()
        .map(|container| container.systemd_unit.clone())
        .collect();
    operations.restart(&targets).await.unwrap();

    let commands = runner.commands();
    assert_eq!(commands.len(), 3);
    assert_eq!(commands[2][0..2], ["docker", "compose"]);
    assert!(commands[2].ends_with(&["api".to_string(), "worker".to_string()]));
}
