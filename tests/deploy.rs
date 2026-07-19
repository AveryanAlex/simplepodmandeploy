use reploy::{
    deploy::{DeployPlan, build_restart_plan},
    podman::{AutoUpdateContainer, PullOutcome},
    process::{FakeCommandRunner, RunOutput},
    systemd::restart_units,
};

fn container(name: &str, image: &str, unit: &str) -> AutoUpdateContainer {
    AutoUpdateContainer {
        id: format!("{name}-id"),
        name: name.to_string(),
        image: image.to_string(),
        image_id: format!("{name}-image-id"),
        systemd_unit: unit.to_string(),
    }
}

#[test]
fn build_restart_plan_matches_patterns_and_deduplicates_units() {
    let containers = vec![
        container(
            "api",
            "ghcr.io/averyanalex/api:main",
            "container-api.service",
        ),
        container(
            "api-sidecar",
            "ghcr.io/averyanalex/api:main",
            "container-api.service",
        ),
        container(
            "nginx",
            "docker.io/library/nginx:latest",
            "container-nginx.service",
        ),
    ];
    let pull_outcomes = vec![
        (
            "ghcr.io/averyanalex/api:main".to_string(),
            PullOutcome::Updated,
        ),
        (
            "docker.io/library/nginx:latest".to_string(),
            PullOutcome::Unchanged,
        ),
    ]
    .into_iter()
    .collect();

    let plan = build_restart_plan(&containers, &["*".to_string()], &pull_outcomes);

    assert_eq!(
        plan,
        DeployPlan {
            matched_images: vec![
                "docker.io/library/nginx:latest".to_string(),
                "ghcr.io/averyanalex/api:main".to_string(),
            ],
            pulled_images: vec!["ghcr.io/averyanalex/api:main".to_string()],
            restart_units: vec!["container-api.service".to_string()],
            restart_images: std::collections::BTreeMap::from([(
                "container-api.service".to_string(),
                std::collections::BTreeSet::from(["ghcr.io/averyanalex/api:main".to_string(),]),
            )]),
        }
    );
}

#[test]
fn build_restart_plan_ignores_non_matching_containers() {
    let containers = vec![
        container(
            "api",
            "ghcr.io/averyanalex/api:main",
            "container-api.service",
        ),
        container(
            "redis",
            "docker.io/library/redis:latest",
            "container-redis.service",
        ),
    ];
    let pull_outcomes = vec![(
        "ghcr.io/averyanalex/api:main".to_string(),
        PullOutcome::Updated,
    )]
    .into_iter()
    .collect();

    let plan = build_restart_plan(
        &containers,
        &["ghcr.io/averyanalex/*".to_string()],
        &pull_outcomes,
    );

    assert_eq!(plan.restart_units, vec!["container-api.service"]);
}

#[tokio::test]
async fn restart_units_invokes_one_systemctl_restart_command() {
    let runner = FakeCommandRunner::new(vec![RunOutput::success("", "")]);

    restart_units(
        &runner,
        &[
            "container-api.service".to_string(),
            "container-worker.service".to_string(),
        ],
    )
    .await
    .unwrap();

    assert_eq!(
        runner.commands(),
        vec![vec![
            "systemctl",
            "restart",
            "--",
            "container-api.service",
            "container-worker.service",
        ]]
    );
}
