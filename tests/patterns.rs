use simplepodmandeploy::{
    model::DeployRequest,
    patterns::{filter_allowed_patterns, image_matches_any},
};

#[test]
fn deploy_request_rejects_empty_images() {
    let request = DeployRequest { images: vec![] };

    let err = request.validate().unwrap_err();

    assert_eq!(err.to_string(), "at least one image pattern is required");
}

#[test]
fn deploy_request_trims_and_rejects_blank_images() {
    let request = DeployRequest {
        images: vec![
            " ghcr.io/averyanalex/app:latest ".to_string(),
            " ".to_string(),
        ],
    };

    let err = request.validate().unwrap_err();

    assert_eq!(err.to_string(), "image pattern must not be blank");
}

#[test]
fn deploy_request_normalizes_trimmed_images() {
    let request = DeployRequest {
        images: vec![" ghcr.io/averyanalex/app:latest ".to_string()],
    };

    let normalized = request.normalized().unwrap();

    assert_eq!(normalized.images, vec!["ghcr.io/averyanalex/app:latest"]);
}

#[test]
fn exact_pattern_matches_only_exact_image() {
    assert!(image_matches_any(
        "docker.io/library/nginx:latest",
        &["docker.io/library/nginx:latest".to_string()]
    ));
    assert!(!image_matches_any(
        "docker.io/library/nginx:1.27",
        &["docker.io/library/nginx:latest".to_string()]
    ));
}

#[test]
fn wildcard_star_matches_everything() {
    assert!(image_matches_any(
        "quay.io/podman/hello:latest",
        &["*".to_string()]
    ));
}

#[test]
fn wildcard_prefix_matches_org_images() {
    assert!(image_matches_any(
        "ghcr.io/averyanalex/app:main",
        &["ghcr.io/averyanalex/*".to_string()]
    ));
    assert!(!image_matches_any(
        "ghcr.io/other/app:main",
        &["ghcr.io/averyanalex/*".to_string()]
    ));
}

#[test]
fn wildcard_middle_matches_tag_family() {
    assert!(image_matches_any(
        "ghcr.io/averyanalex/api:prod-20260703",
        &["ghcr.io/averyanalex/*:prod-*".to_string()]
    ));
    assert!(!image_matches_any(
        "ghcr.io/averyanalex/api:dev-20260703",
        &["ghcr.io/averyanalex/*:prod-*".to_string()]
    ));
}

#[test]
fn allowed_patterns_filter_requested_images() {
    let allowed = vec![
        "ghcr.io/averyanalex/*".to_string(),
        "docker.io/library/nginx:*".to_string(),
    ];
    let requested = vec![
        "ghcr.io/averyanalex/api:main".to_string(),
        "docker.io/library/redis:latest".to_string(),
        "docker.io/library/nginx:latest".to_string(),
    ];

    let filtered = filter_allowed_patterns(&requested, &allowed);

    assert_eq!(
        filtered,
        vec![
            "ghcr.io/averyanalex/api:main".to_string(),
            "docker.io/library/nginx:latest".to_string(),
        ]
    );
}
