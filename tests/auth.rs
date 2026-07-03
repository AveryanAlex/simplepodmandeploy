use std::time::Duration;

use simplepodmandeploy::auth::{JwtSettings, TokenClaims, TokenError, issue_token, verify_token};

#[test]
fn issued_token_round_trips_claims() {
    let settings = JwtSettings::new("test-secret".to_string());
    let token = issue_token(
        &settings,
        vec![
            "ghcr.io/averyanalex/*".to_string(),
            "docker.io/library/nginx:*".to_string(),
        ],
        Duration::from_secs(365 * 24 * 60 * 60),
    )
    .unwrap();

    let claims = verify_token(&settings, &token).unwrap();

    assert_eq!(
        claims.images,
        vec![
            "ghcr.io/averyanalex/*".to_string(),
            "docker.io/library/nginx:*".to_string()
        ]
    );
    assert!(claims.exp > claims.iat);
}

#[test]
fn token_rejects_wrong_secret() {
    let token = issue_token(
        &JwtSettings::new("correct-secret".to_string()),
        vec!["*".to_string()],
        Duration::from_secs(60),
    )
    .unwrap();

    let err = verify_token(&JwtSettings::new("wrong-secret".to_string()), &token).unwrap_err();

    assert!(matches!(err, TokenError::Invalid(_)));
}

#[test]
fn token_rejects_empty_secret() {
    let err = JwtSettings::try_new("   ".to_string()).unwrap_err();

    assert_eq!(err.to_string(), "JWT secret must not be empty");
}

#[test]
fn token_rejects_empty_images() {
    let err = issue_token(
        &JwtSettings::new("secret".to_string()),
        vec![],
        Duration::from_secs(60),
    )
    .unwrap_err();

    assert_eq!(
        err.to_string(),
        "at least one allowed image pattern is required"
    );
}

#[test]
fn claims_validate_requested_images_against_allowed_patterns() {
    let claims = TokenClaims {
        exp: 2_000_000_000,
        iat: 1_900_000_000,
        images: vec!["ghcr.io/averyanalex/*".to_string()],
    };

    assert!(claims.allows_all(&["ghcr.io/averyanalex/api:main".to_string()]));
    assert!(!claims.allows_all(&["ghcr.io/other/api:main".to_string()]));
}
