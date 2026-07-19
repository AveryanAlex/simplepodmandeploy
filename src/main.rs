use std::{
    io::{self, IsTerminal},
    time::Instant,
};

use anyhow::{Result, anyhow, bail};
use axum::serve;
use clap::Parser;
use reploy::{
    auth::{JwtSettings, issue_token},
    cli::{
        Backend, Cli, Command as CliCommand, DockerComposePolicy, ServeArgs, TriggerArgs,
        TriggerMode,
    },
    deploy::{DeployCoordinator, DeployExecutor, RealDeployExecutor, ShellOperations},
    docker_compose::DockerComposeOperations,
    model::{DeployRequest, DeployResponse, DeployStatus},
    output::{EventRenderer, ResolvedOutputMode, resolve_output_mode},
    server::build_router,
    socket::{
        SocketRequest, run_socket_server, submit_socket_request, submit_socket_stream_request,
    },
};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();

    match cli.command {
        CliCommand::Serve(args) => {
            if args.disable_http && args.disable_socket {
                return Err(anyhow!("at least one listener must be enabled"));
            }
            let jwt = jwt_settings_for_serve(
                !args.disable_http,
                std::env::var("REPLOY_JWT_SECRET").ok(),
            )?;

            match args.backend {
                Backend::Podman => {
                    let executor = RealDeployExecutor::new(ShellOperations::new());
                    run_server(args, jwt, executor).await
                }
                Backend::DockerCompose => {
                    let policy = args.docker_compose_policy;
                    let executor =
                        RealDeployExecutor::new(DockerComposeOperations::with_policy(policy));
                    run_server(args, jwt, executor).await
                }
            }
        }
        CliCommand::Trigger(args) => run_trigger(args).await,
        CliCommand::Token(args) => {
            let jwt = jwt_settings_for_token(std::env::var("REPLOY_JWT_SECRET").ok())?;
            let token = issue_token(&jwt, args.images, args.expires_in)?;
            println!("{token}");
            Ok(())
        }
    }
}

fn jwt_settings_for_serve(
    http_enabled: bool,
    secret: Option<String>,
) -> Result<Option<JwtSettings>> {
    if !http_enabled {
        return Ok(None);
    }

    let secret = secret
        .ok_or_else(|| anyhow!("REPLOY_JWT_SECRET is required for serve when HTTP is enabled"))?;
    Ok(Some(JwtSettings::try_new(secret)?))
}

fn jwt_settings_for_token(secret: Option<String>) -> Result<JwtSettings> {
    let secret = secret.ok_or_else(|| anyhow!("REPLOY_JWT_SECRET is required for token"))?;
    Ok(JwtSettings::try_new(secret)?)
}

async fn run_trigger(args: TriggerArgs) -> Result<()> {
    let TriggerArgs {
        images,
        backend,
        docker_compose_policy,
        socket_path,
        mode: trigger_mode,
        no_wait,
        output,
        no_stream,
    } = args;
    let request = DeployRequest { images };
    let started = Instant::now();
    let output = resolve_output_mode(output, io::stderr().is_terminal());
    let stream = !no_wait && !no_stream && output != ResolvedOutputMode::Json;

    let response = if stream {
        match trigger_mode {
            TriggerMode::Socket => {
                run_socket_stream(&socket_path, request, output, started).await?
            }
            TriggerMode::Auto => {
                match submit_socket_stream_request(
                    &socket_path,
                    SocketRequest {
                        deploy: request.clone(),
                        wait: true,
                        stream: true,
                    },
                )
                .await
                {
                    Ok(events) => render_socket_events(events, output, started).await?,
                    Err(_) => {
                        run_direct_stream(request, backend, docker_compose_policy, output, started)
                            .await?
                    }
                }
            }
            TriggerMode::Direct => {
                run_direct_stream(request, backend, docker_compose_policy, output, started).await?
            }
        }
    } else {
        let wait = !no_wait;
        let response = match trigger_mode {
            TriggerMode::Socket => {
                submit_socket_request(
                    &socket_path,
                    SocketRequest {
                        deploy: request,
                        wait,
                        stream: false,
                    },
                )
                .await?
            }
            TriggerMode::Auto => {
                match submit_socket_request(
                    &socket_path,
                    SocketRequest {
                        deploy: request.clone(),
                        wait,
                        stream: false,
                    },
                )
                .await
                {
                    Ok(response) => response,
                    Err(_) => run_direct_response(request, backend, docker_compose_policy).await?,
                }
            }
            TriggerMode::Direct => {
                run_direct_response(request, backend, docker_compose_policy).await?
            }
        };
        render_response(&response, output, started)?;
        response
    };

    ensure_deploy_succeeded(&response)
}

async fn run_socket_stream(
    socket_path: &std::path::Path,
    request: DeployRequest,
    output: ResolvedOutputMode,
    started: Instant,
) -> Result<DeployResponse> {
    let events = submit_socket_stream_request(
        socket_path,
        SocketRequest {
            deploy: request,
            wait: true,
            stream: true,
        },
    )
    .await?;
    render_socket_events(events, output, started).await
}

async fn render_socket_events(
    mut events: tokio::sync::mpsc::UnboundedReceiver<
        std::result::Result<reploy::model::DeployEvent, String>,
    >,
    output: ResolvedOutputMode,
    started: Instant,
) -> Result<DeployResponse> {
    let mut renderer = EventRenderer::with_started(output, io::stderr(), started);
    let mut terminal = None;
    while let Some(event) = events.recv().await {
        let event = event.map_err(anyhow::Error::msg)?;
        if let Some(response) = renderer.render_event(&event)? {
            terminal = Some(response);
        }
    }
    terminal.ok_or_else(|| anyhow!("socket progress stream ended without a terminal response"))
}

async fn run_server<E>(args: ServeArgs, jwt: Option<JwtSettings>, executor: E) -> Result<()>
where
    E: DeployExecutor,
{
    let coordinator = DeployCoordinator::new(executor);

    let mut tasks = Vec::new();
    if !args.disable_http {
        let jwt = jwt.ok_or_else(|| anyhow!("JWT settings missing for enabled HTTP listener"))?;
        let app = build_router(jwt, coordinator.clone());
        let listener = TcpListener::bind(args.http_addr).await?;
        tasks.push(tokio::spawn(async move {
            serve(listener, app).await.map_err(anyhow::Error::from)
        }));
    }
    if !args.disable_socket {
        tasks.push(tokio::spawn(run_socket_server(
            args.socket_path,
            coordinator,
        )));
    }

    tokio::select! {
        _ = tokio::signal::ctrl_c() => Ok(()),
        result = async {
            for task in tasks {
                task.await??;
            }
            Ok::<(), anyhow::Error>(())
        } => result,
    }
}

async fn run_direct_response(
    request: DeployRequest,
    backend: Backend,
    docker_compose_policy: DockerComposePolicy,
) -> Result<DeployResponse> {
    match backend {
        Backend::Podman => {
            run_direct_response_with_executor(
                request,
                RealDeployExecutor::new(ShellOperations::new()),
            )
            .await
        }
        Backend::DockerCompose => {
            let operations = DockerComposeOperations::with_policy(docker_compose_policy);
            run_direct_response_with_executor(request, RealDeployExecutor::new(operations)).await
        }
    }
}

async fn run_direct_response_with_executor<E>(
    request: DeployRequest,
    executor: E,
) -> Result<DeployResponse>
where
    E: DeployExecutor,
{
    let coordinator = DeployCoordinator::new(executor);
    coordinator.submit(request, true).await
}

async fn run_direct_stream(
    request: DeployRequest,
    backend: Backend,
    docker_compose_policy: DockerComposePolicy,
    output: ResolvedOutputMode,
    started: Instant,
) -> Result<DeployResponse> {
    match backend {
        Backend::Podman => {
            run_direct_stream_with_executor(
                request,
                RealDeployExecutor::new(ShellOperations::new()),
                output,
                started,
            )
            .await
        }
        Backend::DockerCompose => {
            let operations = DockerComposeOperations::with_policy(docker_compose_policy);
            run_direct_stream_with_executor(
                request,
                RealDeployExecutor::new(operations),
                output,
                started,
            )
            .await
        }
    }
}

async fn run_direct_stream_with_executor<E>(
    request: DeployRequest,
    executor: E,
    output: ResolvedOutputMode,
    started: Instant,
) -> Result<DeployResponse>
where
    E: DeployExecutor,
{
    let coordinator = DeployCoordinator::new(executor);
    let mut events = coordinator.subscribe(request).await?;
    let mut renderer = EventRenderer::with_started(output, io::stderr(), started);
    let mut terminal = None;
    while let Some(event) = events.recv().await {
        if let Some(response) = renderer.render_event(&event)? {
            terminal = Some(response);
        }
    }
    terminal.ok_or_else(|| anyhow!("direct progress stream ended without a terminal response"))
}

fn render_response(
    response: &DeployResponse,
    output: ResolvedOutputMode,
    started: Instant,
) -> Result<()> {
    if output == ResolvedOutputMode::Json {
        EventRenderer::with_started(output, io::stdout(), started)
            .render_immediate_response(response)?;
    } else {
        EventRenderer::with_started(output, io::stderr(), started)
            .render_immediate_response(response)?;
    }
    Ok(())
}

fn ensure_deploy_succeeded(response: &DeployResponse) -> Result<()> {
    if response.status == DeployStatus::Failed {
        bail!(response.message.clone());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{jwt_settings_for_serve, jwt_settings_for_token};

    #[test]
    fn socket_only_serve_does_not_require_jwt_secret() {
        assert!(jwt_settings_for_serve(false, None).unwrap().is_none());
    }

    #[test]
    fn http_serve_requires_jwt_secret() {
        let error = jwt_settings_for_serve(true, None).unwrap_err();

        assert!(error.to_string().contains("when HTTP is enabled"));
    }

    #[test]
    fn http_serve_rejects_empty_jwt_secret() {
        let error = jwt_settings_for_serve(true, Some("   ".to_string())).unwrap_err();

        assert!(error.to_string().contains("must not be empty"));
    }

    #[test]
    fn http_serve_rejects_short_jwt_secret() {
        let error = jwt_settings_for_serve(true, Some("short-secret".to_string())).unwrap_err();

        assert!(error.to_string().contains("at least 32 bytes"));
    }

    #[test]
    fn token_still_requires_jwt_secret() {
        let error = jwt_settings_for_token(None).unwrap_err();

        assert!(error.to_string().contains("required for token"));
    }
}
