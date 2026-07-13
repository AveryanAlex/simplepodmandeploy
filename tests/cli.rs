use std::{path::PathBuf, time::Duration};

use clap::{CommandFactory, Parser};
use reploy::cli::{
    Backend, Cli, Command, DEFAULT_SOCKET_PATH, DockerComposePolicy, OutputMode, TriggerMode,
};

#[test]
fn clap_definition_is_valid() {
    Cli::command().debug_assert();
}

#[test]
fn parses_serve_defaults() {
    let cli = Cli::parse_from(["reploy", "serve"]);

    let Command::Serve(args) = cli.command else {
        panic!("expected serve command");
    };

    assert_eq!(args.backend, Backend::Podman);
    assert_eq!(args.docker_compose_policy, DockerComposePolicy::OptIn);
    assert_eq!(args.http_addr.to_string(), "127.0.0.1:8080");
    assert_eq!(args.socket_path, PathBuf::from(DEFAULT_SOCKET_PATH));
    assert!(!args.disable_http);
    assert!(!args.disable_socket);
}

#[test]
fn parses_trigger_images_and_defaults() {
    let cli = Cli::parse_from([
        "reploy",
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
    assert_eq!(args.backend, Backend::Podman);
    assert_eq!(args.docker_compose_policy, DockerComposePolicy::OptIn);
    assert_eq!(args.socket_path, PathBuf::from(DEFAULT_SOCKET_PATH));
    assert_eq!(args.mode, TriggerMode::Auto);
    assert!(!args.no_wait);
    assert_eq!(args.output, OutputMode::Auto);
    assert!(!args.no_stream);
}

#[test]
fn parses_docker_compose_backend_for_serve() {
    let cli = Cli::parse_from(["reploy", "serve", "--backend", "docker-compose"]);

    let Command::Serve(args) = cli.command else {
        panic!("expected serve command");
    };

    assert_eq!(args.backend, Backend::DockerCompose);
}

#[test]
fn parses_docker_compose_backend_for_trigger() {
    let cli = Cli::parse_from([
        "reploy",
        "trigger",
        "--image",
        "*",
        "--backend",
        "docker-compose",
    ]);

    let Command::Trigger(args) = cli.command else {
        panic!("expected trigger command");
    };

    assert_eq!(args.backend, Backend::DockerCompose);
}

#[test]
fn parses_docker_compose_opt_out_policy_for_serve() {
    let cli = Cli::parse_from(["reploy", "serve", "--docker-compose-policy", "opt-out"]);

    let Command::Serve(args) = cli.command else {
        panic!("expected serve command");
    };

    assert_eq!(args.docker_compose_policy, DockerComposePolicy::OptOut);
}

#[test]
fn parses_docker_compose_opt_out_policy_for_trigger() {
    let cli = Cli::parse_from([
        "reploy",
        "trigger",
        "--image",
        "*",
        "--docker-compose-policy",
        "opt-out",
    ]);

    let Command::Trigger(args) = cli.command else {
        panic!("expected trigger command");
    };

    assert_eq!(args.docker_compose_policy, DockerComposePolicy::OptOut);
}

#[test]
fn backend_uses_reploy_backend_environment_variable() {
    let command = Cli::command();

    for subcommand_name in ["serve", "trigger"] {
        let subcommand = command
            .get_subcommands()
            .find(|subcommand| subcommand.get_name() == subcommand_name)
            .unwrap_or_else(|| panic!("missing {subcommand_name} subcommand"));
        let backend = subcommand
            .get_arguments()
            .find(|argument| argument.get_id() == "backend")
            .unwrap_or_else(|| panic!("missing --backend on {subcommand_name}"));

        assert_eq!(
            backend.get_env(),
            Some(std::ffi::OsStr::new("REPLOY_BACKEND"))
        );
    }
}

#[test]
fn docker_compose_policy_uses_environment_variable() {
    let command = Cli::command();

    for subcommand_name in ["serve", "trigger"] {
        let subcommand = command
            .get_subcommands()
            .find(|subcommand| subcommand.get_name() == subcommand_name)
            .unwrap_or_else(|| panic!("missing {subcommand_name} subcommand"));
        let policy = subcommand
            .get_arguments()
            .find(|argument| argument.get_id() == "docker_compose_policy")
            .unwrap_or_else(|| panic!("missing --docker-compose-policy on {subcommand_name}"));

        assert_eq!(
            policy.get_env(),
            Some(std::ffi::OsStr::new("REPLOY_DOCKER_COMPOSE_POLICY"))
        );
    }
}

#[test]
fn trigger_requires_at_least_one_image() {
    let err = Cli::try_parse_from(["reploy", "trigger"]).unwrap_err();

    assert_eq!(err.kind(), clap::error::ErrorKind::MissingRequiredArgument);
}

#[test]
fn parses_direct_trigger_mode_and_no_wait() {
    let cli = Cli::parse_from([
        "reploy",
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
fn parses_trigger_output_mode() {
    let cli = Cli::parse_from(["reploy", "trigger", "--image", "*", "--output", "json"]);

    let Command::Trigger(args) = cli.command else {
        panic!("expected trigger command");
    };

    assert_eq!(args.output, OutputMode::Json);
}

#[test]
fn parses_trigger_no_stream() {
    let cli = Cli::parse_from(["reploy", "trigger", "--image", "*", "--no-stream"]);

    let Command::Trigger(args) = cli.command else {
        panic!("expected trigger command");
    };

    assert!(args.no_stream);
}

#[test]
fn parses_token_defaults_to_one_year() {
    let cli = Cli::parse_from(["reploy", "token", "--image", "ghcr.io/averyanalex/*"]);

    let Command::Token(args) = cli.command else {
        panic!("expected token command");
    };

    assert_eq!(args.images, vec!["ghcr.io/averyanalex/*".to_string()]);
    assert_eq!(args.expires_in, Duration::from_secs(365 * 24 * 60 * 60));
}
