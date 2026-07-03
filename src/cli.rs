use std::{net::SocketAddr, path::PathBuf, time::Duration};

use clap::{Args, Parser, Subcommand, ValueEnum};

pub const DEFAULT_HTTP_ADDR: &str = "127.0.0.1:8080";
pub const DEFAULT_SOCKET_PATH: &str = "/run/simplepodmandeploy.sock";
pub const DEFAULT_TOKEN_TTL: &str = "365d";

#[derive(Debug, Clone, Parser, PartialEq, Eq)]
#[command(name = "simplepodmandeploy")]
#[command(about = "Webhook and CLI deployer for root-owned Podman containers", long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Subcommand, PartialEq, Eq)]
pub enum Command {
    /// Run the HTTP webhook server and optional local Unix socket listener.
    Serve(ServeArgs),
    /// Trigger an update through the local server socket or directly as a standalone utility.
    Trigger(TriggerArgs),
    /// Issue a JWT token with allowed image patterns.
    Token(TokenArgs),
}

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct ServeArgs {
    /// HTTP bind address for JWT-protected webhooks.
    #[arg(long, env = "SPD_HTTP_ADDR", default_value = DEFAULT_HTTP_ADDR)]
    pub http_addr: SocketAddr,

    /// Unix socket path for trusted local trigger requests.
    #[arg(long, env = "SPD_SOCKET_PATH", default_value = DEFAULT_SOCKET_PATH)]
    pub socket_path: PathBuf,

    /// Disable the HTTP listener.
    #[arg(long, env = "SPD_DISABLE_HTTP", default_value_t = false)]
    pub disable_http: bool,

    /// Disable the unauthenticated local Unix socket listener.
    #[arg(long, env = "SPD_DISABLE_SOCKET", default_value_t = false)]
    pub disable_socket: bool,
}

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct TriggerArgs {
    /// Image patterns to update. Supports exact references and wildcard patterns such as '*'
    /// and 'ghcr.io/averyanalex/*'.
    #[arg(short = 'i', long = "image", required = true, num_args = 1..)]
    pub images: Vec<String>,

    /// Unix socket path used by --mode auto or --mode socket.
    #[arg(long, env = "SPD_SOCKET_PATH", default_value = DEFAULT_SOCKET_PATH)]
    pub socket_path: PathBuf,

    /// Trigger strategy: try socket then direct, require socket, or execute directly.
    #[arg(long, value_enum, default_value_t = TriggerMode::Auto)]
    pub mode: TriggerMode,

    /// Queue the request and return without waiting for completion when using the socket server.
    #[arg(long, default_value_t = false)]
    pub no_wait: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TriggerMode {
    /// Try the local Unix socket first; if it is unavailable, run the update directly.
    Auto,
    /// Send the request to the local Unix socket and fail if the server is unavailable.
    Socket,
    /// Run the update directly in this process without coordinating with a server.
    Direct,
}

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct TokenArgs {
    /// Image patterns this token is allowed to request.
    #[arg(short = 'i', long = "image", required = true, num_args = 1..)]
    pub images: Vec<String>,

    /// Token lifetime, parsed as a human duration such as '24h', '30d', or '365d'.
    #[arg(long = "expires-in", value_parser = parse_duration, default_value = DEFAULT_TOKEN_TTL)]
    pub expires_in: Duration,
}

fn parse_duration(value: &str) -> Result<Duration, String> {
    humantime::parse_duration(value).map_err(|err| err.to_string())
}
