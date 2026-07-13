use reploy::{model::DeployEvent, podman::PullOutcome};

#[test]
fn deploy_event_uses_tagged_snake_case_wire_format() {
    let event = DeployEvent::PullCompleted {
        image: "ghcr.io/example/api:main".to_string(),
        outcome: PullOutcome::Updated,
        current: 1,
        total: 2,
    };

    let value = serde_json::to_value(&event).unwrap();

    assert_eq!(value["type"], "pull_completed");
    assert_eq!(value["outcome"], "updated");
    assert_eq!(serde_json::from_value::<DeployEvent>(value).unwrap(), event);
}
