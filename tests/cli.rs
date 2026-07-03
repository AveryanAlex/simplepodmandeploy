use std::{path::PathBuf, time::Duration};

use clap::{CommandFactory, Parser};
use simplepodmandeploy::cli::{Cli, Command, DEFAULT_SOCKET_PATH, TriggerMode};

#[test]
fn clap_definition_is_valid() {
    Cli::command().debug_assert();
}

#[test]
fn parses_serve_defaults() {
    let cli = Cli::parse_from(["simplepodmandeploy", "serve"]);

    let Command::Serve(args) = cli.command else {
        panic!("expected serve command");
    };

    assert_eq!(args.http_addr.to_string(), "127.0.0.1:8080");
    assert_eq!(args.socket_path, PathBuf::from(DEFAULT_SOCKET_PATH));
    assert!(!args.disable_http);
    assert!(!args.disable_socket);
}

#[test]
fn parses_trigger_images_and_defaults() {
    let cli = Cli::parse_from([
        "simplepodmandeploy",
        "trigger",
        "--image",
        "ghcr.io/averyanalex/*",
        "--image",
        "docker.io/library/nginx:latest",
    ]);

    let Command::Trigger(args) = cli.command else {
        panic!("expected trigger command");
    };

    assert_eq!(
        args.images,
        vec![
            "ghcr.io/averyanalex/*".to_string(),
            "docker.io/library/nginx:latest".to_string(),
        ]
    );
    assert_eq!(args.socket_path, PathBuf::from(DEFAULT_SOCKET_PATH));
    assert_eq!(args.mode, TriggerMode::Auto);
    assert!(!args.no_wait);
}

#[test]
fn trigger_requires_at_least_one_image() {
    let err = Cli::try_parse_from(["simplepodmandeploy", "trigger"]).unwrap_err();

    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn parses_direct_trigger_mode_and_no_wait() {
    let cli = Cli::parse_from([
        "simplepodmandeploy",
        "trigger",
        "--image",
        "*",
        "--mode",
        "direct",
        "--no-wait",
    ]);

    let Command::Trigger(args) = cli.command else {
        panic!("expected trigger command");
    };

    assert_eq!(args.mode, TriggerMode::Direct);
    assert!(args.no_wait);
}

#[test]
fn parses_token_defaults_to_one_year() {
    let cli = Cli::parse_from([
        "simplepodmandeploy",
        "token",
        "--image",
        "ghcr.io/averyanalex/*",
    ]);

    let Command::Token(args) = cli.command else {
        panic!("expected token command");
    };

    assert_eq!(args.images, vec!["ghcr.io/averyanalex/*".to_string()]);
    assert_eq!(args.expires_in, Duration::from_secs(365 * 24 * 60 * 60));
}
