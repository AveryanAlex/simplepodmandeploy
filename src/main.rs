use anyhow::{Result, anyhow};
use axum::serve;
use clap::Parser;
use reploy::{
    auth::{JwtSettings, issue_token},
    cli::{Backend, Cli, Command as CliCommand, DockerComposePolicy, ServeArgs, TriggerMode},
    deploy::{DeployCoordinator, DeployExecutor, RealDeployExecutor, ShellOperations},
    docker_compose::DockerComposeOperations,
    model::DeployRequest,
    server::build_router,
    socket::{SocketRequest, run_socket_server, submit_socket_request},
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
            let secret = std::env::var("REPLOY_JWT_SECRET")
                .map_err(|_| anyhow!("REPLOY_JWT_SECRET is required for serve"))?;
            let jwt = JwtSettings::try_new(secret)?;

            if args.disable_http && args.disable_socket {
                return Err(anyhow!("at least one listener must be enabled"));
            }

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
        CliCommand::Trigger(args) => {
            let backend = args.backend;
            let docker_compose_policy = args.docker_compose_policy;
            let request = DeployRequest {
                images: args.images,
            };
            let wait = !args.no_wait;
            match args.mode {
                TriggerMode::Socket => {
                    let response = submit_socket_request(
                        &args.socket_path,
                        SocketRequest {
                            deploy: request,
                            wait,
                        },
                    )
                    .await?;
                    println!("{}", serde_json::to_string_pretty(&response)?);
                    Ok(())
                }
                TriggerMode::Auto => {
                    match submit_socket_request(
                        &args.socket_path,
                        SocketRequest {
                            deploy: request.clone(),
                            wait,
                        },
                    )
                    .await
                    {
                        Ok(response) => {
                            println!("{}", serde_json::to_string_pretty(&response)?);
                            Ok(())
                        }
                        Err(_) => run_direct(request, backend, docker_compose_policy).await,
                    }
                }
                TriggerMode::Direct => run_direct(request, backend, docker_compose_policy).await,
            }
        }
        CliCommand::Token(args) => {
            let secret = std::env::var("REPLOY_JWT_SECRET")
                .map_err(|_| anyhow!("REPLOY_JWT_SECRET is required for token"))?;
            let token = issue_token(&JwtSettings::try_new(secret)?, args.images, args.expires_in)?;
            println!("{token}");
            Ok(())
        }
    }
}

async fn run_server<E>(args: ServeArgs, jwt: JwtSettings, executor: E) -> Result<()>
where
    E: DeployExecutor,
{
    let coordinator = DeployCoordinator::new(executor);

    let mut tasks = Vec::new();
    if !args.disable_http {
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

async fn run_direct(
    request: DeployRequest,
    backend: Backend,
    docker_compose_policy: DockerComposePolicy,
) -> Result<()> {
    match backend {
        Backend::Podman => {
            run_direct_with_executor(request, RealDeployExecutor::new(ShellOperations::new())).await
        }
        Backend::DockerCompose => {
            let operations = DockerComposeOperations::with_policy(docker_compose_policy);
            run_direct_with_executor(request, RealDeployExecutor::new(operations)).await
        }
    }
}

async fn run_direct_with_executor<E>(request: DeployRequest, executor: E) -> Result<()>
where
    E: DeployExecutor,
{
    let coordinator = DeployCoordinator::new(executor);
    let response = coordinator.submit(request, true).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}
