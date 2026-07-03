use anyhow::{Result, anyhow};
use axum::serve;
use clap::Parser;
use simplepodmandeploy::{
    auth::{JwtSettings, issue_token},
    cli::{Cli, Command as CliCommand, TriggerMode},
    deploy::{DeployCoordinator, RealDeployExecutor, ShellOperations},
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
            let secret = std::env::var("SPD_JWT_SECRET")
                .map_err(|_| anyhow!("SPD_JWT_SECRET is required for serve"))?;
            let jwt = JwtSettings::try_new(secret)?;
            let executor = RealDeployExecutor::new(ShellOperations::new());
            let coordinator = DeployCoordinator::new(executor);

            if args.disable_http && args.disable_socket {
                return Err(anyhow!("at least one listener must be enabled"));
            }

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
        CliCommand::Trigger(args) => {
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
                        Err(_) => run_direct(request).await,
                    }
                }
                TriggerMode::Direct => run_direct(request).await,
            }
        }
        CliCommand::Token(args) => {
            let secret = std::env::var("SPD_JWT_SECRET")
                .map_err(|_| anyhow!("SPD_JWT_SECRET is required for token"))?;
            let token = issue_token(&JwtSettings::try_new(secret)?, args.images, args.expires_in)?;
            println!("{token}");
            Ok(())
        }
    }
}

async fn run_direct(request: DeployRequest) -> Result<()> {
    let executor = RealDeployExecutor::new(ShellOperations::new());
    let coordinator = DeployCoordinator::new(executor);
    let response = coordinator.submit(request, true).await?;
    println!("{}", serde_json::to_string_pretty(&response)?);
    Ok(())
}
