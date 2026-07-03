use anyhow::Result;
use clap::Parser;
use simplepodmandeploy::cli::{Cli, Command as CliCommand};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();

    match cli.command {
        CliCommand::Serve(args) => {
            tracing::info!(?args, "serve command parsed");
        }
        CliCommand::Trigger(args) => {
            tracing::info!(?args, "trigger command parsed");
        }
        CliCommand::Token(args) => {
            tracing::info!(?args, "token command parsed");
        }
    }

    Ok(())
}
