use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::{
    fs,
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
};

use crate::{
    deploy::{DeployCoordinator, DeployExecutor},
    model::{DeployRequest, DeployResponse},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocketRequest {
    pub deploy: DeployRequest,
    pub wait: bool,
}

pub fn encode_socket_request(request: &SocketRequest) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string(request)?))
}

pub fn decode_socket_request(line: &str) -> Result<SocketRequest> {
    Ok(serde_json::from_str(line.trim_end())?)
}

pub fn encode_socket_response(response: &DeployResponse) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string(response)?))
}

pub async fn run_socket_server<E>(path: PathBuf, coordinator: DeployCoordinator<E>) -> Result<()>
where
    E: DeployExecutor,
{
    if path.exists() {
        fs::remove_file(&path).await?;
    }

    let listener = UnixListener::bind(&path)?;
    loop {
        let (stream, _) = listener.accept().await?;
        let coordinator = coordinator.clone();
        tokio::spawn(async move {
            if let Err(err) = handle_socket_connection(stream, coordinator).await {
                tracing::warn!(error = %err, "socket request failed");
            }
        });
    }
}

async fn handle_socket_connection<E>(
    stream: UnixStream,
    coordinator: DeployCoordinator<E>,
) -> Result<()>
where
    E: DeployExecutor,
{
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    if let Some(line) = lines.next_line().await? {
        let request = decode_socket_request(&line)?;
        let response = coordinator.submit(request.deploy, request.wait).await?;
        writer
            .write_all(encode_socket_response(&response)?.as_bytes())
            .await?;
    }
    Ok(())
}

pub async fn submit_socket_request(path: &Path, request: SocketRequest) -> Result<DeployResponse> {
    let mut stream = UnixStream::connect(path).await?;
    stream
        .write_all(encode_socket_request(&request)?.as_bytes())
        .await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    Ok(serde_json::from_str(line.trim_end())?)
}
